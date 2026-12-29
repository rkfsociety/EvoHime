import { randomUUID } from 'node:crypto'
import { readProjectInstructions, saveProjectInstructions } from './project-settings'
import { realpathSync, statSync } from 'node:fs'

import { dialog, type BrowserWindow } from 'electron'

import type { PermissionMode, ProjectSettingsDraft, WorkspaceOption, WorkspaceSelection } from '@shared/api'

import { normalizeWorkspacePath, shellProjectId, type CoreProjectBinding, type ProjectReferenceSet, type ReferenceFolder, type SourceWritePolicySnapshot, WorkspaceStore } from './workspace-store'
import { isAbsolute, relative, sep } from 'node:path'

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


interface ProjectDraftState {
  token: string
  path: string
  canonicalPrimary: string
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

export class WorkspaceService {
  private draft: ProjectDraftState | null = null
  private editing = false
  private membershipReserved = false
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
    this.store.select(normalized)
    return { cancelled: false, selection: this.decorate() }
  }

  /** Opening the settings form does not select or persist a project. */
  async projectDraft(path?: string): Promise<ProjectSettingsDraft | null> {
    if (this.editing || this.membershipReserved) throw new Error('project-settings-busy')
    this.draft = null
    const normalized = normalizeWorkspacePath(path ?? await this.chooseDirectory())
    if (!normalized || !this.isDirectory(normalized)) return null
    const entry = this.store.read().recent.find(item => item.path.toLowerCase() === normalized.toLowerCase())
    if (path !== undefined && !entry) throw new Error('unknown-workspace')
    const value = readProjectInstructions(normalized)
    const token = randomUUID()
    this.draft = { token, path: normalized, canonicalPrimary: realpathSync(normalized), create: !entry, selectOnSave: path === undefined, createdAt: Date.now(), references: [...(entry?.referenceSet?.references ?? [])], referenceSet: entry?.referenceSet, configSetId: entry?.referenceSet?.setId ?? 'project-' + randomUUID(), configKey: randomUUID() }
    return { token, path: normalized, name: entry?.name ?? normalized.split(/[\\/]/).filter(Boolean).at(-1) ?? normalized, ...value, references: this.draft.references }
  }

  private requireDraft(token: string): ProjectDraftState {
    if (!this.draft || this.draft.token !== token || Date.now() - this.draft.createdAt > 30 * 60_000 || this.editing || this.membershipReserved) throw new Error('invalid-project-settings')
    return this.draft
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
        this.store.saveProjectEntry(path, name, selectOnSave, referenceSet)
      }
      try {
        saveProjectInstructions(path, instructions, revision)
      } catch (error) {
        if (change) throw new Error('folders-saved-instructions-not-saved')
        throw error
      }
      this.store.saveProjectEntry(path, name, selectOnSave, referenceSet)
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
    reserve: (path: string) => Promise<T>
  ): Promise<T | null> {
    if (this.editing || this.membershipReserved) return null
    const entries = this.store.read().recent.filter(item => item.coreProject?.projectId === projectId)
    if (entries.length !== 1) return null
    const entry = entries[0]!
    const binding = this.registeredProject(entry.path)
    if (!binding || binding.projectId !== projectId || binding.version !== version || binding.identityDigest !== identityDigest) return null
    this.membershipReserved = true
    try { return await reserve(entry.path) }
    finally { this.membershipReserved = false }
  }

  /** Main-process-only policy attestation under the same membership lock.
   * The caller may prepare only after explicit fingerprint + project consent.
   * No renderer or external operation currently invokes this prerequisite.
   * Core must revalidate exact project identity and CAS in the eventual owner
   * handler; this local receipt is never an execution grant. */
  async withSourceWritePolicy<T>(
    projectId: string, version: number, identityDigest: string, prepare: boolean,
    attest: (policy: SourceWritePolicySnapshot) => Promise<T>
  ): Promise<T | null> {
    return await this.withRegisteredMembership(projectId, version, identityDigest, async path => {
      const policy = prepare ? this.store.prepareSourceWritePolicy(path) : this.store.sourceWritePolicy(path)
      if (!policy || policy.projectId !== projectId || policy.projectVersion !== version
        || policy.identityDigest !== identityDigest) return null
      return await attest(policy)
    })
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
