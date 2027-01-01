import { randomUUID } from 'node:crypto'
import { readProjectInstructions, saveProjectInstructions } from './project-settings'
import { realpathSync, statSync } from 'node:fs'
import { privateNativeChatContextMatches } from './native-chat-context'

import { dialog, type BrowserWindow } from 'electron'

import type { AppLocale, PermissionMode, ProjectSettingsDraft, WorkspaceOption, WorkspaceSelection } from '@shared/api'

import { normalizeWorkspacePath, shellProjectId, type CoreProjectBinding, type ProjectReferenceSet, type ReferenceFolder, type SourceWritePolicySnapshot, MAX_RECENT_WORKSPACES, WorkspaceStore } from './workspace-store'
import { dirname, isAbsolute, relative, sep } from 'node:path'

export interface ConfigureProjectRequest {
  readonly setId: string
  readonly expectedVersion: number
  readonly idempotencyKey: string
  readonly name: string
  readonly primaryPath: string
  readonly expectedHash: string | null
  readonly references: readonly ReferenceFolder[]
}
export type ConfigureProject = (request: ConfigureProjectRequest) => Promise<ProjectReferenceSet>

export interface RegisterProjectRequest {
  readonly projectId: string
  readonly expectedVersion: number
  readonly title: string
  readonly workspacePath: string
}
export type RegisterProject = (request: RegisterProjectRequest) => Promise<CoreProjectBinding>

export interface OwnerProjectCreateLease {
  readonly connectionId: string
  readonly grantRevision: number
  readonly operationId: string
  readonly requestDigest: string
  readonly pathIntent: string
  readonly projectName: string
  readonly generation: string
  readonly lease: string
  readonly expiresAt: number
  readonly state: 'leased' | 'core_registered'
  readonly authorityKind?: 'approved_root' | 'exact_folder'
  readonly rootAuthorizationId?: string
  readonly rootRevision?: number
  readonly canonicalRootPath?: string
  readonly rootDirectoryIdentity?: string
  readonly workspacePath?: string
  readonly canonicalPath?: string
  readonly directoryIdentity?: string
  readonly projectId?: string
  readonly projectTitle?: string
  readonly projectVersion?: number
  readonly identityDigest?: string
}

export interface OwnerProjectCreateCommitRequest {
  readonly connectionId: string
  readonly grantRevision: number
  readonly operationId: string
  readonly requestDigest: string
  readonly generation: string
  readonly lease: string
  readonly workspacePath: string
  readonly canonicalPath?: string
  readonly directoryIdentity?: string
  readonly rootAuthorizationId?: string
  readonly rootRevision?: number
}

export interface OwnerProjectCreateReceipt extends CoreProjectBinding {
  readonly workspacePath?: string
  readonly canonicalPath: string
  readonly directoryIdentity: string
}

export type OwnerProjectCreateCommit = (request: OwnerProjectCreateCommitRequest) => Promise<OwnerProjectCreateReceipt | null>

export type OwnerProjectCreateResult =
  | { readonly outcome: 'registered'; readonly binding: CoreProjectBinding; readonly workspacePath: string; readonly canonicalPath: string; readonly directoryIdentity: string }
  | { readonly outcome: 'owner_path_unavailable' | 'project_conflict' }


interface ProjectDraftState {
  token: string
  path: string
  canonicalPrimary: string
  ownerDirectoryIdentity: string
  create: boolean
  selectOnSave: boolean
  createdAt: number
  references: ReferenceFolder[]
  referenceSet: ProjectReferenceSet | undefined
  configSetId: string
  configKey: string
}


/**
 * Workspace picker service (plan 0, stage 3, slice 1).
 *
 * The renderer never touches the filesystem: it asks the main process to open
 * the native folder dialog and to remember the choice. Availability of a
 * remembered directory is reported so the UI can show an explicit failure state
 * instead of silently pointing at a workspace that no longer exists.
 */

export interface WorkspaceServiceOptions {
  readonly store: WorkspaceStore
  /** Injected in tests; production opens the OS folder dialog. */
  readonly chooseDirectory?: () => Promise<string | null>
  readonly isDirectory?: (path: string) => boolean
}

function ownerDirectoryIdentity(path: string): string | null {
  try {
    const metadata = statSync(path, { bigint: true })
    if (!metadata.isDirectory() || metadata.ino === 0n || metadata.birthtimeNs <= 0n) return null
    if (process.platform === 'win32') {
      const fileHigh = (metadata.ino >> 32n) & 0xffffffffn
      const fileLow = metadata.ino & 0xffffffffn
      const creation = metadata.birthtimeNs / 100n + 116444736000000000n
      const creationHigh = (creation >> 32n) & 0xffffffffn
      const creationLow = creation & 0xffffffffn
      return `windows:${metadata.dev}:${fileHigh}:${fileLow}:${creationHigh}:${creationLow}`
    }
    const seconds = metadata.birthtimeNs / 1_000_000_000n
    const nanos = metadata.birthtimeNs % 1_000_000_000n
    return `unix:${metadata.dev}:${metadata.ino}:${seconds}:${nanos}`
  } catch {
    return null
  }
}

export function ownerSafeLocalPath(path: string, platform = process.platform): boolean {
  if (platform !== 'win32') return path.startsWith('/') && !path.startsWith('//')
  const normalized = path.replace(/\//g, '\\')
  const parts = normalized.split('\\')
  return /^[a-zA-Z]:\\/.test(normalized)
    && !normalized.includes('\\?\\')
    && !normalized.includes('\\.\\')
    && parts.slice(1).every(part => !part.includes(':'))
}

function ownerCanonicalPath(path: string): string | null {
  if (process.platform !== 'win32') return normalizeWorkspacePath(path)
  if (path.startsWith('\\\\?\\UNC\\')) return null
  const plain = path.startsWith('\\\\?\\') ? path.slice(4) : path
  return ownerSafeLocalPath(plain) ? normalizeWorkspacePath(plain) : null
}

export class WorkspaceService {
  private draft: ProjectDraftState | null = null
  private editing = false
  private membershipReserved = false
  private draftReservationToken: string | null = null
  private readonly store: WorkspaceStore
  private readonly chooseDirectory: () => Promise<string | null>
  private readonly isDirectory: (path: string) => boolean

  constructor(options: WorkspaceServiceOptions) {
    this.store = options.store
    this.chooseDirectory = options.chooseDirectory ?? defaultChooseDirectory
    this.isDirectory = options.isDirectory ?? defaultIsDirectory
  }

  list(): WorkspaceSelection {
    return this.decorate()
  }

  /**
   * Opens the native folder dialog. A cancelled dialog leaves the persisted
   * selection untouched.
   */
  async pick(): Promise<{ cancelled: boolean; selection: WorkspaceSelection }> {
    const chosen = await this.chooseDirectory()
    const normalized = normalizeWorkspacePath(chosen)
    if (normalized === null) {
      return { cancelled: true, selection: this.decorate() }
    }
    if (this.membershipReserved || this.editing) return { cancelled: true, selection: this.decorate() }
    try {
      const canonical = ownerCanonicalPath(realpathSync(normalized))
      const identity = canonical ? ownerDirectoryIdentity(realpathSync(normalized)) : null
      if (canonical && identity) {
        if (!this.store.selectOwnerConfirmed(canonical, identity)) return { cancelled: true, selection: this.decorate() }
        return { cancelled: false, selection: this.decorate() }
      }
    } catch { /* preserve ordinary workspace selection without owner-create authority */ }
    this.store.select(normalized, null)
    return { cancelled: false, selection: this.decorate() }
  }

  /** Opening the settings form does not select or persist a project. */
  async projectDraft(path?: string): Promise<ProjectSettingsDraft | null> {
    if (this.editing || this.membershipReserved) throw new Error('project-settings-busy')
    this.draft = null
    const normalized = normalizeWorkspacePath(path ?? await this.chooseDirectory())
    if (!normalized || !this.isDirectory(normalized)) return null
    const canonicalPrimary = realpathSync(normalized)
    const directoryIdentity = ownerDirectoryIdentity(canonicalPrimary)
    if (!directoryIdentity) return null
    const entry = this.store.read().recent.find(item => item.path.toLowerCase() === normalized.toLowerCase())
    if (path !== undefined && !entry) throw new Error('unknown-workspace')
    const value = readProjectInstructions(normalized)
    const token = randomUUID()
    this.draft = { token, path: normalized, canonicalPrimary, ownerDirectoryIdentity:directoryIdentity, create: !entry, selectOnSave: path === undefined, createdAt: Date.now(), references: [...(entry?.referenceSet?.references ?? [])], referenceSet: entry?.referenceSet, configSetId: entry?.referenceSet?.setId ?? 'project-' + randomUUID(), configKey: randomUUID() }
    return { token, path: normalized, name: entry?.name ?? normalized.split(/[\\/]/).filter(Boolean).at(-1) ?? normalized, ...value, references: this.draft.references }
  }

  private requireDraft(token: string): ProjectDraftState {
    if (!this.draft || this.draft.token !== token || Date.now() - this.draft.createdAt > 30 * 60_000 || this.editing
      || (this.membershipReserved && this.draftReservationToken !== token)) throw new Error('invalid-project-settings')
    return this.draft
  }

  /** Hold exact registered membership across a settings save that can change
   * Core registration, references, or project policy. */
  async withRegisteredProjectDraft<T>(token:string,save:(binding:CoreProjectBinding|undefined,path:string)=>Promise<T>):Promise<T> {
    const draft=this.draft
    if(!draft||draft.token!==token||Date.now()-draft.createdAt>30*60_000||this.editing||this.membershipReserved)
      throw new Error('invalid-project-settings')
    const binding=this.store.coreProjectBinding(draft.path)
    if(binding) {
      const current=this.registeredProject(draft.path)
      if(!current||current.projectId!==binding.projectId||current.version!==binding.version||current.identityDigest!==binding.identityDigest
        ||realpathSync(draft.path)!==draft.canonicalPrimary)throw new Error('unknown-workspace')
    }
    this.membershipReserved=true
    this.draftReservationToken=token
    try { return await save(binding,draft.path) }
    finally { this.draftReservationToken=null;this.membershipReserved=false }
  }

  /** Only the native chooser can stage additional folders. The renderer cannot
   * submit an arbitrary path or a write/execute grant. */
  async addReference(token: string): Promise<readonly ReferenceFolder[]> {
    const draft = this.requireDraft(token)
    if (draft.references.length >= 7) throw new Error('too-many-project-folders')
    this.editing = true
    try {
      const chosen = await this.chooseDirectory()
      if (chosen === null) return draft.references
      const path = normalizeWorkspacePath(realpathSync(chosen))
      if (!path || !this.isDirectory(path) || this.draft !== draft) throw new Error('unknown-workspace')
      if (realpathSync(draft.path) !== draft.canonicalPrimary) throw new Error('unknown-workspace')
      const primary = draft.canonicalPrimary
      const overlaps = (a: string, b: string): boolean => {
        const rel = relative(a, b)
        return rel === '' || (!isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep))
      }
      if ([primary, ...draft.references.map(reference => reference.path)].some(other => overlaps(other, path) || overlaps(path, other))) throw new Error('overlapping-project-folders')
      draft.references = [...draft.references, {rootId: 'ref-' + randomUUID(), path}]
      return draft.references
    } finally { this.editing = false }
  }

  removeReference(token: string, rootId: string): readonly ReferenceFolder[] {
    const draft = this.requireDraft(token)
    if (!draft.references.some(reference => reference.rootId === rootId)) throw new Error('unknown-reference-folder')
    draft.references = draft.references.filter(reference => reference.rootId !== rootId)
    return draft.references
  }

  async saveProject(token: string, name: string, instructions: string, revision: string, configure?: ConfigureProject, register?: RegisterProject): Promise<WorkspaceSelection> {
    const draft = this.requireDraft(token)
    if (!name.trim() || name.trim().length > 120 || name.includes('\0')) throw new Error('invalid-project-settings')
    const { path, create, selectOnSave } = draft
    if (!this.isDirectory(path) || (!create && !this.store.read().recent.some(item => item.path.toLowerCase() === path.toLowerCase()))) throw new Error('unknown-workspace')
    if (realpathSync(path) !== draft.canonicalPrimary) throw new Error('unknown-workspace')
    if (readProjectInstructions(path).revision !== revision) throw new Error('rule_changed')
    this.editing = true
    try {
      let referenceSet = draft.referenceSet
      const change = JSON.stringify(draft.references) !== JSON.stringify(referenceSet?.references ?? [])
      if (change) {
        if (!configure) throw new Error('reference-settings-unavailable')
        // Reconfirm the canonical paths in main before sending to Core.
        const primaryPath = draft.canonicalPrimary
        for (const reference of draft.references) {
          if (normalizeWorkspacePath(realpathSync(reference.path)) !== reference.path) throw new Error('reference-path-changed')
        }
        referenceSet = await configure({
          setId: draft.configSetId, expectedVersion: referenceSet?.version ?? 0,
          idempotencyKey: draft.configKey, name: name.trim(), primaryPath,
          expectedHash: referenceSet?.contentHash ?? null, references: draft.references
        })
        draft.referenceSet = referenceSet
        draft.configKey = randomUUID()
        // The Core config is already committed. Persist its exact receipt
        // immediately, even if a concurrent instruction edit is detected.
        this.store.saveProjectEntry(path, name, selectOnSave, referenceSet, draft.ownerDirectoryIdentity)
      }
      try {
        saveProjectInstructions(path, instructions, revision)
      } catch (error) {
        if (change) throw new Error('folders-saved-instructions-not-saved')
        throw error
      }
      this.store.saveProjectEntry(path, name, selectOnSave, referenceSet, draft.ownerDirectoryIdentity)
      // Only a successful explicit settings Save may register the directory.
      // Old/incompatible Core can still save ordinary settings. No receipt
      // means no usable delegation target; retain the earlier CAS revision.
      if (register) {
        try {
          if (realpathSync(path) !== draft.canonicalPrimary) throw new Error('unknown-workspace')
          const previous = this.store.coreProjectBinding(path)
          const binding = await register({
            projectId: shellProjectId(path), expectedVersion: previous?.version ?? 0,
            title: name.trim(), workspacePath: path
          })
          if (realpathSync(path) !== draft.canonicalPrimary) throw new Error('unknown-workspace')
          this.store.saveCoreProjectBinding(path, binding)
        } catch { /* settings saved but registration is not verified */ }
      }
      this.draft = null
      return this.decorate()
    } finally { this.editing = false }
  }

  /**
   * Upgrade explicitly named/saved projects from older Shell versions without
   * reopening their settings or touching project files. This is native
   * metadata registration, not a permission grant. Only current remembered
   * directories without a prior binding are eligible. A locally unverified
   * existing binding (e.g. after a rename) still needs an explicit Save.
   */
  async registerRememberedProjects(register: RegisterProject, connected: () => boolean): Promise<number> {
    let count = 0
    const remembered = this.store.read().recent.filter(entry => entry.name && !entry.coreProject)
    for (const candidate of remembered) {
      if (!connected() || this.editing || this.membershipReserved || this.draft) break
      const entry = this.store.read().recent.find(item => item.path === candidate.path)
      if (!entry || entry.name !== candidate.name || entry.coreProject || !entry.name?.trim()
        || entry.name !== entry.name.trim() || !this.isDirectory(entry.path)) continue
      this.membershipReserved = true
      try {
        const canonical = realpathSync(entry.path)
        // Do not silently adopt a legacy junction/symlink whose original
        // target was never recorded by the old Shell.
        if (normalizeWorkspacePath(canonical)?.toLowerCase() !== entry.path.toLowerCase()) continue
        const binding = await register({ projectId: shellProjectId(entry.path), expectedVersion: 0,
          title: entry.name, workspacePath: entry.path })
        if (!connected() || realpathSync(entry.path) !== canonical) continue
        const current = this.store.read().recent.find(item => item.path === entry.path)
        if (!current || current.name !== entry.name || current.coreProject) continue
        this.store.saveCoreProjectBinding(entry.path, binding)
        count += 1
      } catch {
        // An unknown or rejected receipt stays unregistered; no grant is
        // manufactured and no retry is attempted on the same connection.
      } finally { this.membershipReserved = false }
    }
    return count
  }

  /** Root choice is separate from project membership and never selects or remembers a workspace. */
  async chooseOwnerProjectRoot(fingerprint:string,locale:AppLocale,isCurrent:()=>boolean):Promise<{path:string;directoryIdentity:string}|null> {
    if(this.membershipReserved||this.editing||this.draft||!isCurrent())return null
    this.membershipReserved=true
    try {
      const chosen=await this.chooseDirectory()
      if(!chosen||!isCurrent())return null
      const lexical=ownerCanonicalPath(chosen),resolved=ownerCanonicalPath(realpathSync(chosen))
      if(!lexical||!resolved||lexical!==resolved)return null
      const directoryIdentity=ownerDirectoryIdentity(resolved)
      if(!directoryIdentity)return null
      const en=locale==='en'
      const decision=await dialog.showMessageBox({type:'warning',buttons:en?['Cancel','Allow this root']:['Отмена','Разрешить эту папку'],
        defaultId:0,cancelId:0,title:en?'Authorize project creation root?':'Разрешить папку создания проектов?',
        message:en?'Allow the connected assistant to create projects inside this exact root?':'Разрешить подключённому ассистенту создавать проекты внутри этой папки?',
        detail:en?`Root: ${resolved}\nConnection fingerprint: ${fingerprint}\nOnly existing direct child folders of this root; no new folders, no other directories, no automatic selection.`:
          `Папка: ${resolved}\nОтпечаток подключения: ${fingerprint}\nТолько существующие непосредственные вложенные папки; без создания папок, доступа к другим папкам и автоматического выбора проекта.`})
      if(decision.response!==1||!isCurrent()||ownerCanonicalPath(realpathSync(chosen))!==resolved||ownerDirectoryIdentity(resolved)!==directoryIdentity)return null
      return {path:resolved,directoryIdentity}
    } catch {return null}
    finally {this.membershipReserved=false}
  }

  /** Lexical and store-only preflight. The Core opens and validates the existing child; no child FS probes before its durable receipt. */
  private approvedRootTarget(lease:OwnerProjectCreateLease):string|null {
    if(lease.authorityKind!=='approved_root'||!lease.rootAuthorizationId||!lease.rootRevision
      ||!lease.canonicalRootPath||!lease.rootDirectoryIdentity)return null
    const path=normalizeWorkspacePath(lease.pathIntent),root=ownerCanonicalPath(lease.canonicalRootPath)
    if(!path||!root||!ownerSafeLocalPath(path)||dirname(path)!==root)return null
    const child=relative(root,path)
    if(!child||isAbsolute(child)||child==='..'||child.startsWith('..'+sep)||child.includes(sep)||child.includes('/')||child.includes('\\'))return null
    return path
  }

  private async registerApprovedRootProject(lease:OwnerProjectCreateLease,commit:OwnerProjectCreateCommit,isCurrent:()=>boolean):Promise<OwnerProjectCreateResult|null> {
    const path=this.approvedRootTarget(lease),name=lease.projectName
    const {rootAuthorizationId,rootRevision}=lease
    if(!path||!rootAuthorizationId||!rootRevision||!name.trim()||name.trim()!==name||name.length>120||name.includes('\0')
      ||this.editing||this.membershipReserved||this.draft||!isCurrent())return {outcome:'owner_path_unavailable'}
    this.membershipReserved=true
    try {
      const list=this.store.read().recent
      const previous=list.find(item=>item.path.toLowerCase()===path.toLowerCase())
      if((!previous&&list.length>=MAX_RECENT_WORKSPACES)||previous?.coreProject||(previous?.name&&previous.name!==name))
        return {outcome:'project_conflict'}
      // Send only the signed intent and the exact durable root pin. Core owns all child path/native checks.
      const receipt=await commit({connectionId:lease.connectionId,grantRevision:lease.grantRevision,operationId:lease.operationId,
        requestDigest:lease.requestDigest,generation:lease.generation,lease:lease.lease,workspacePath:lease.pathIntent,
        rootAuthorizationId,rootRevision})
      if(!receipt||!isCurrent())return null
      return this.installApprovedRootReceipt(lease,receipt,isCurrent)
    } catch {return null}
    finally {this.membershipReserved=false}
  }

  private installApprovedRootReceipt(lease:OwnerProjectCreateLease,receipt:OwnerProjectCreateReceipt,isCurrent:()=>boolean):OwnerProjectCreateResult|null {
    const path=this.approvedRootTarget(lease)
    if(!this.membershipReserved||!path||!receipt.workspacePath||!isCurrent()
      ||normalizeWorkspacePath(receipt.workspacePath)!==path||receipt.title!==lease.projectName
      ||receipt.projectId!==shellProjectId(path)||!receipt.directoryIdentity||!receipt.canonicalPath)return null
    const canonical=ownerCanonicalPath(realpathSync(path)),root=ownerCanonicalPath(realpathSync(lease.canonicalRootPath!))
    if(!canonical||canonical!==ownerCanonicalPath(receipt.canonicalPath)||!root||root!==ownerCanonicalPath(lease.canonicalRootPath!)
      ||ownerDirectoryIdentity(root)!==lease.rootDirectoryIdentity||ownerDirectoryIdentity(canonical)!==receipt.directoryIdentity
      ||dirname(canonical)!==root||relative(root,canonical)!==relative(root,path)||!isCurrent())return null
    const binding:CoreProjectBinding={projectId:receipt.projectId,title:receipt.title,version:receipt.version,identityDigest:receipt.identityDigest}
    this.store.saveOwnerCreatedProject(path,receipt.title,binding,receipt.directoryIdentity)
    const verified=this.registeredProject(path)
    if(!verified||verified.projectId!==binding.projectId||verified.title!==binding.title||verified.version!==binding.version
      ||verified.identityDigest!==binding.identityDigest||!isCurrent())return null
    return {outcome:'registered',binding,workspacePath:path,canonicalPath:receipt.canonicalPath,directoryIdentity:receipt.directoryIdentity}
  }

  /**
   * Registers one exact path already remembered from the owner's native
   * workspace picker. An external path remains intent: it cannot add a path to
   * the store, and junction/symlink aliases are rejected. The caller holds the
   * Core owner lease and supplies its freshness check through the registration.
   */
  async registerOwnerConfirmedProject(
    lease: OwnerProjectCreateLease,
    commit: OwnerProjectCreateCommit,
    isCurrent: () => boolean
  ): Promise<OwnerProjectCreateResult | null> {
    if(lease.authorityKind==='approved_root')return this.registerApprovedRootProject(lease,commit,isCurrent)
    const normalized = normalizeWorkspacePath(lease.pathIntent)
    const name = lease.projectName
    if (!normalized || !ownerSafeLocalPath(normalized) || !name.trim() || name.trim() !== name
      || name.length > 120 || name.includes('\0') || this.editing || this.membershipReserved || this.draft
      || !isCurrent()) {
      return { outcome: 'owner_path_unavailable' }
    }
    const initial = this.store.read().recent.find(item => item.path.toLowerCase() === normalized.toLowerCase())
    if (!initial?.ownerDirectoryIdentity || !isCurrent() || !this.isDirectory(initial.path)) return { outcome: 'owner_path_unavailable' }
    if (initial.name && initial.name !== name) return { outcome: 'project_conflict' }
    // A leased create cannot rename, adopt, or replace any extant Core binding.
    if (initial.coreProject) return { outcome: 'project_conflict' }
    this.membershipReserved = true
    try {
      const canonical = realpathSync(initial.path)
      const canonicalPath = ownerCanonicalPath(canonical)
      if (!canonicalPath || canonicalPath.toLowerCase() !== initial.path.toLowerCase()
        || ownerDirectoryIdentity(canonical) !== initial.ownerDirectoryIdentity || !isCurrent()) {
        return { outcome: 'owner_path_unavailable' }
      }
      const directoryIdentity = ownerDirectoryIdentity(canonical)
      if (!directoryIdentity) return { outcome: 'owner_path_unavailable' }
      const receipt = await commit({
        connectionId: lease.connectionId,
        grantRevision: lease.grantRevision,
        operationId: lease.operationId,
        requestDigest: lease.requestDigest,
        generation: lease.generation,
        lease: lease.lease,
        workspacePath: initial.path,
        canonicalPath,
        directoryIdentity
      })
      if (!receipt || !isCurrent() || ownerCanonicalPath(realpathSync(initial.path))?.toLowerCase() !== canonicalPath.toLowerCase()
        || ownerDirectoryIdentity(canonical) !== directoryIdentity) return null
      if (receipt.title !== name || receipt.canonicalPath.toLowerCase() !== canonicalPath.toLowerCase()
        || receipt.directoryIdentity !== directoryIdentity || receipt.projectId !== shellProjectId(initial.path)) return null
      const current = this.store.read().recent.find(item => item.path.toLowerCase() === initial.path.toLowerCase())
      if (!current || current.name !== initial.name || current.coreProject) return null
      const binding: CoreProjectBinding = { projectId: receipt.projectId, title: receipt.title, version: receipt.version, identityDigest: receipt.identityDigest }
      this.store.saveOwnerCreatedProject(initial.path, name, binding)
      if (ownerCanonicalPath(realpathSync(initial.path))?.toLowerCase() !== canonicalPath.toLowerCase()
        || ownerDirectoryIdentity(canonical) !== directoryIdentity || !isCurrent()) return null
      const verified = this.registeredProject(initial.path)
      if (!verified || verified.projectId !== receipt.projectId || verified.title !== receipt.title
        || verified.version !== receipt.version || verified.identityDigest !== receipt.identityDigest) return null
      return { outcome: 'registered', binding, workspacePath:initial.path, canonicalPath:receipt.canonicalPath, directoryIdentity:receipt.directoryIdentity }
    } catch {
      // A timeout after Core's transaction is reconciled from its durable
      // `core_registered` receipt; never call the generic registration path.
      return null
    } finally {
      this.membershipReserved = false
    }
  }

  /** Reconciles an already committed Core receipt into the same existing
   * owner entry. It never calls Core registration or changes a project name. */
  async reconcileOwnerProjectReceipt(lease: OwnerProjectCreateLease, isCurrent: () => boolean): Promise<OwnerProjectCreateResult | null> {
    if(lease.authorityKind==='approved_root'){
      if(lease.state!=='core_registered'||!lease.workspacePath||!lease.canonicalPath||!lease.directoryIdentity||!lease.projectId
        ||!lease.projectTitle||!lease.projectVersion||!lease.identityDigest||this.editing||this.membershipReserved||this.draft||!isCurrent())return null
      this.membershipReserved=true
      try{return this.installApprovedRootReceipt(lease,{workspacePath:lease.workspacePath,canonicalPath:lease.canonicalPath,
        directoryIdentity:lease.directoryIdentity,projectId:lease.projectId,title:lease.projectTitle,version:lease.projectVersion,identityDigest:lease.identityDigest},isCurrent)}
      catch{return null}finally{this.membershipReserved=false}
    }
    if (lease.state !== 'core_registered' || !lease.workspacePath || !lease.canonicalPath || !lease.directoryIdentity
      || !lease.projectId || !lease.projectTitle || !lease.projectVersion || !lease.identityDigest
      || !isCurrent() || !ownerSafeLocalPath(lease.workspacePath)) return null
    const path = normalizeWorkspacePath(lease.workspacePath)
    if (!path) return null
    const initial = this.store.read().recent.find(item => item.path.toLowerCase() === path.toLowerCase())
      if (!initial?.ownerDirectoryIdentity || initial.ownerDirectoryIdentity !== lease.directoryIdentity
        || !this.isDirectory(initial.path) || (initial.name && initial.name !== lease.projectTitle)) return null
    this.membershipReserved = true
    try {
      const canonical = ownerCanonicalPath(realpathSync(initial.path))
      if (!canonical || canonical.toLowerCase() !== lease.canonicalPath.toLowerCase()
        || ownerDirectoryIdentity(realpathSync(initial.path)) !== lease.directoryIdentity || !isCurrent()) return null
      const binding: CoreProjectBinding = { projectId: lease.projectId, title: lease.projectTitle,
        version: lease.projectVersion, identityDigest: lease.identityDigest }
      this.store.saveOwnerCreatedProject(initial.path, lease.projectTitle, binding)
      const verified = this.registeredProject(initial.path)
      if (!verified || verified.projectId !== binding.projectId || verified.title !== binding.title
        || verified.version !== binding.version || verified.identityDigest !== binding.identityDigest) return null
      return { outcome: 'registered', binding, workspacePath:initial.path, canonicalPath:lease.canonicalPath, directoryIdentity:lease.directoryIdentity }
    } catch {
      return null
    } finally {
      this.membershipReserved = false
    }
  }

  /** The contextual delegation picker may use verified registered projects only.
   * Core must revalidate the identity digest at prepare/confirm/launch. */
  registeredProject(path: string): CoreProjectBinding | undefined {
    return this.isDirectory(path) ? this.store.registeredProject(path) : undefined
  }

  registeredProjectById(id: string): CoreProjectBinding | undefined {
    const entry = this.store.read().recent.find(item => item.coreProject?.projectId === id)
    return entry ? this.registeredProject(entry.path) : undefined
  }

  /**
   * Owner-main-process only: pin current sidebar membership during the short
   * Core admission lease. A forgotten/changed/evicted project is never a
   * valid target, even if a stale native Core registration still exists.
   */
  async withRegisteredMembership<T>(
    projectId: string, version: number, identityDigest: string,
    reserve: (path: string, permissionMode: PermissionMode) => Promise<T>,
    signedMode?: PermissionMode
  ): Promise<T | null> {
    if (this.editing || this.membershipReserved) return null
    const entries = this.store.read().recent.filter(item => item.coreProject?.projectId === projectId)
    if (entries.length !== 1) return null
    const entry = entries[0]!
    const binding = this.registeredProject(entry.path)
    if (!binding || binding.projectId !== projectId || binding.version !== version || binding.identityDigest !== identityDigest) return null
    this.membershipReserved = true
    try {
      // The UI defaults to ask. Signed elevated requests require a stored project choice.
      if (signedMode !== undefined) {
        const mode = entry.permissionMode
        if (signedMode === 'read_only') return await reserve(entry.path, 'read_only')
        if (signedMode === 'ask' && (mode === 'ask' || mode === 'full')) return await reserve(entry.path, 'ask')
        if (signedMode === 'full' && mode === 'full') return await reserve(entry.path, 'full')
        return null
      }
      return await reserve(entry.path, this.store.getPermissionMode(entry.path))
    }
    finally { this.membershipReserved = false }
  }

  /** Main-only lease for one deterministic private chat root; it never adds a
   * recent workspace or project registration. */
  async withPrivateNativeChatContext<T>(chatId: string, path: string,
    reserve: (path: string, permissionMode: PermissionMode) => Promise<T>): Promise<T | null> {
    if (this.editing || this.membershipReserved || !privateNativeChatContextMatches(chatId, path)) return null
    this.membershipReserved = true
    try { return await reserve(path, this.store.getStandalonePermissionMode()) }
    finally { this.membershipReserved = false }
  }

  /** Main-process-only policy attestation under the same membership lock.
   * The caller may prepare only after explicit fingerprint + project consent.
   * No renderer or external operation currently invokes this prerequisite.
   * Core must revalidate exact project identity and CAS in the eventual owner
   * handler; this local receipt is never an execution grant. */
  async withSourceWritePolicy<T>(
    projectId: string, version: number, identityDigest: string, prepare: boolean,
    attest: (policy: SourceWritePolicySnapshot, path: string) => Promise<T>
  ): Promise<T | null> {
    return await this.withRegisteredMembership(projectId, version, identityDigest, async path => {
      const policy = prepare ? this.store.prepareSourceWritePolicy(path) : this.store.sourceWritePolicy(path)
      if (!policy || policy.projectId !== projectId || policy.projectVersion !== version
        || policy.identityDigest !== identityDigest) return null
      return await attest(policy, path)
    })
  }

  /** Current closed policy stamp for owner main-process invalidation while a
   * registered membership reservation is already held. */
  currentSourceWritePolicy(path:string):SourceWritePolicySnapshot|undefined {
    return this.store.sourceWritePolicy(path)
  }

  /** Called by owner admission only after native explicit consent under membership lock. */
  prepareSourceWritePolicyWhileReserved(path:string):SourceWritePolicySnapshot|undefined {
    if(!this.membershipReserved||!this.registeredProject(path)||this.store.getPermissionMode(path)!=='full')return undefined
    return this.store.prepareSourceWritePolicy(path)
  }

  /** Compare Core's wire paths only after binding the operation to current
   * registered membership. Win32 verbatim prefixes and case aliases collapse
   * through this service's existing local canonical-path rules. */
  registeredRootMatches(projectId:string,version:number,identityDigest:string,registeredPath:string,
    candidatePath:string,candidateRoot:string):boolean {
    if(!this.membershipReserved||!candidatePath||!candidateRoot)return false
    try {
      const binding=this.registeredProject(registeredPath)
      const expectedLexical=ownerCanonicalPath(registeredPath)
      const candidateLexical=ownerCanonicalPath(candidatePath)
      if(!binding||binding.projectId!==projectId||binding.version!==version||binding.identityDigest!==identityDigest
        ||!expectedLexical||!candidateLexical||expectedLexical.toLowerCase()!==candidateLexical.toLowerCase())return false
      const expectedRoot=ownerCanonicalPath(realpathSync(registeredPath))
      const candidateCanonical=ownerCanonicalPath(realpathSync(candidateLexical))
      const wireRoot=ownerCanonicalPath(candidateRoot)
      return !!expectedRoot&&!!candidateCanonical&&!!wireRoot&&expectedRoot.toLowerCase()===candidateCanonical.toLowerCase()
        &&expectedRoot.toLowerCase()===wireRoot.toLowerCase()
    } catch { return false }
  }

  /** A task receives only a saved, Core-confirmed selection, never renderer paths. */
  taskReferenceSelection(path: string): {setId: string; version: number; contentHash: string; referenceRootIds: string[]} | undefined {
    const set = this.store.referenceSet(path)
    if (!set || set.references.length === 0) return undefined
    return {setId: set.setId, version: set.version, contentHash: set.contentHash, referenceRootIds: set.references.map(reference => reference.rootId)}
  }

  /** Selects a workspace the shell already remembers. */
  select(path: string | null): WorkspaceSelection | 'unknown-workspace' {
    if (this.membershipReserved) return 'unknown-workspace'
    if (path === null) {
      this.store.select(null)
      return this.decorate()
    }
    const normalized = normalizeWorkspacePath(path)
    if (normalized === null) {
      return 'unknown-workspace'
    }
    const known = this.store
      .read()
      .recent.some((entry) => entry.path.toLowerCase() === normalized.toLowerCase())
    if (!known) {
      // A path the user never picked cannot be selected through this command;
      // adding one always goes through the native dialog.
      return 'unknown-workspace'
    }
    this.store.select(normalized)
    return this.decorate()
  }

  forget(path: string): WorkspaceSelection {
    if (this.membershipReserved) throw new Error('project-settings-busy')
    if ((this.store.referenceSet(path)?.references.length ?? 0) > 0) throw new Error('remove-reference-folders-first')
    this.store.forget(path)
    return this.decorate()
  }

  /** Owner bridge mutation committed while withRegisteredMembership holds the
   * same lock that fences ordinary task and file effects. */
  forgetRegisteredWhileReserved(path:string):WorkspaceSelection {
    if(!this.membershipReserved||!this.registeredProject(path))throw new Error('project-settings-busy')
    if((this.store.referenceSet(path)?.references.length??0)>0)throw new Error('remove-reference-folders-first')
    this.store.forget(path)
    return this.decorate()
  }

  setPermissionModeRegisteredWhileReserved(path:string,mode:PermissionMode):WorkspaceSelection {
    if(!this.membershipReserved||!this.registeredProject(path))throw new Error('project-settings-busy')
    this.store.setPermissionMode(path,mode)
    return this.decorate()
  }

  setPermissionMode(mode: PermissionMode): WorkspaceSelection {
    if (this.membershipReserved) throw new Error('project-settings-busy')
    const selected = this.store.read().selected
    if (selected !== null) this.store.setPermissionMode(selected, mode)
    else this.store.setStandalonePermissionMode(mode)
    return this.decorate()
  }

  /** Returns the persisted mode for a task's workspace before it is queued. */
  permissionMode(path: string | null): PermissionMode {
    return path === null ? this.store.getStandalonePermissionMode() : this.store.getPermissionMode(path)
  }

  private decorate(): WorkspaceSelection {
    const state = this.store.read()
    const options: WorkspaceOption[] = state.recent.map((entry) => ({
      path: entry.path,
      available: this.isDirectory(entry.path),
      lastUsedMs: entry.lastUsedMs,
      ...(entry.name ? { name: entry.name } : {}),
      ...(entry.coreProjectVerified && entry.coreProject && entry.coreProject.title === entry.name && this.isDirectory(entry.path)
        ? { delegationProjectId: entry.coreProject.projectId } : {}),
      ...(entry.permissionMode === undefined ? {} : { permissionMode: entry.permissionMode })
    }))
    const selectedEntry = state.selected === null
      ? undefined
      : state.recent.find((entry) => entry.path.toLowerCase() === state.selected?.toLowerCase())
    return {
      selected: state.selected,
      options,
      permissionMode: state.selected === null ? state.standalonePermissionMode ?? 'ask' : selectedEntry?.permissionMode ?? 'ask'
    }
  }
}

async function defaultChooseDirectory(): Promise<string | null> {
  const result = await dialog.showOpenDialog({
    title: 'Выбери рабочую папку',
    properties: ['openDirectory', 'createDirectory']
  })
  return result.canceled ? null : (result.filePaths[0] ?? null)
}

function defaultIsDirectory(path: string): boolean {
  try {
    return statSync(path).isDirectory()
  } catch {
    return false
  }
}

/** Binds the dialog to the shell window so it opens modal to it. */
export function windowChooser(window: BrowserWindow): () => Promise<string | null> {
  return async () => {
    const result = await dialog.showOpenDialog(window, {
      title: 'Выбери рабочую папку',
      properties: ['openDirectory', 'createDirectory']
    })
    return result.canceled ? null : (result.filePaths[0] ?? null)
  }
}
