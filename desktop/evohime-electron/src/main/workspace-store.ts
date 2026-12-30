import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { createHash, randomUUID } from 'node:crypto'

import type { PermissionMode } from '@shared/api'

import { isAbsolutePath, normalizePath } from './path-utils'

/**
 * Persisted workspace preference of the shell (plan 0, stage 3, slice 1).
 *
 * This is a UI preference, not agent state: it records which workspace the user
 * last picked and a bounded list of recent ones. Core stays the authority for
 * workspace scope and re-validates the path on every command that uses it.
 *
 * The file is owned by the Electron shell and is kept separate from Core-owned
 * state so local workspace identifiers remain stable across restarts.
 */

export const MAX_RECENT_WORKSPACES = 10
export const MAX_PATH_CHARS = 1_024
export const STORE_VERSION = 1

/** A preference pointer to a Core-validated immutable workspace set, not a grant. */
export interface ReferenceFolder {
  readonly rootId: string
  readonly path: string
}
export interface ProjectReferenceSet {
  readonly setId: string
  readonly version: number
  readonly contentHash: string
  readonly references: readonly ReferenceFolder[]
}

function parseReferenceSet(value: unknown): ProjectReferenceSet | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const { setId, version, contentHash, references } = record
  if (typeof setId !== 'string' || !/^project-[a-zA-Z0-9._-]{1,120}$/.test(setId)
    || typeof version !== 'number' || !Number.isSafeInteger(version) || version < 1
    || typeof contentHash !== 'string' || !/^[0-9a-f]{64}$/.test(contentHash)
    || !Array.isArray(references) || references.length > 7) return undefined
  const result: ReferenceFolder[] = []
  for (const reference of references) {
    if (typeof reference !== 'object' || reference === null) return undefined
    const path = normalizeWorkspacePath(reference.path)
    if (typeof reference.rootId !== 'string' || !/^ref-[a-zA-Z0-9._-]{1,124}$/.test(reference.rootId)
      || path === null || result.some(item => item.rootId === reference.rootId || samePath(item.path, path))) return undefined
    result.push({rootId: reference.rootId, path})
  }
  return {setId, version, contentHash, references: result}
}

/** A correlated Core registration receipt; never a permission grant. */
export interface CoreProjectBinding {
  readonly projectId: string
  readonly title: string
  readonly version: number
  readonly identityDigest: string
}

/** Stable identity uses the same path namespace as Core project_scope_id. */
export function shellProjectId(path: string): string {
  return 'shell-project-' + createHash('sha256').update(path.toLowerCase().replace(/\\/g, '/'), 'utf8').digest('hex')
}

function parseCoreProjectBinding(value: unknown, path: string): CoreProjectBinding | undefined {
  if (!value || typeof value !== 'object') return undefined
  const { projectId, title, version, identityDigest } = value as Record<string, unknown>
  if (projectId !== shellProjectId(path) || typeof title !== 'string' || !title.trim() || title.length > 120
    || typeof version !== 'number' || !Number.isSafeInteger(version) || version < 1
    || typeof identityDigest !== 'string' || !/^[0-9a-f]{64}$/.test(identityDigest)) return undefined
  return { projectId, title, version, identityDigest }
}

// The policy stamp is a main-process-only consistency fence, not a grant.
// A new lineage on a lost/corrupt store prevents reuse of an old epoch.
interface SourceWritePolicyClock { readonly lineage: string; readonly epoch: number }
interface SourceWritePolicyStamp { readonly epoch: number; readonly digest: string }

/** Closed owner policy attestation for a future narrowly scoped write capability. */
export interface SourceWritePolicySnapshot {
  readonly projectId: string
  readonly projectVersion: number
  readonly identityDigest: string
  readonly ownerPolicyEpoch: number
  readonly ownerPolicyLineage: string
  readonly ownerPolicyDigest: string
  readonly permissionMode: 'full'
}

function parsePolicyClock(value: unknown): SourceWritePolicyClock | undefined {
  if (!value || typeof value !== 'object') return undefined
  const {lineage, epoch} = value as Record<string, unknown>
  if (typeof lineage !== 'string' || !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(lineage)
    || typeof epoch !== 'number' || !Number.isSafeInteger(epoch) || epoch < 1) return undefined
  return {lineage, epoch}
}

function sourceWriteSnapshot(entry: WorkspaceEntry, clock: SourceWritePolicyClock, epoch: number): SourceWritePolicySnapshot | undefined {
  const binding = entry.coreProject
  if (entry.permissionMode !== 'full' || !entry.coreProjectVerified || !binding || binding.title !== entry.name
    || !Number.isSafeInteger(epoch) || epoch < 1 || epoch > clock.epoch) return undefined
  const digest = createHash('sha256').update([
    'eva-local-assistant-source-write-policy-v1', clock.lineage, String(epoch),
    binding.projectId, String(binding.version), binding.identityDigest, 'full', 'primary-root:write,edit'
  ].join('\0'), 'utf8').digest('hex')
  return {
    projectId: binding.projectId, projectVersion: binding.version, identityDigest: binding.identityDigest,
    ownerPolicyEpoch: epoch, ownerPolicyLineage: clock.lineage, ownerPolicyDigest: digest, permissionMode: 'full'
  }
}

function parsePolicyStamp(value: unknown, entry: WorkspaceEntry, clock?: SourceWritePolicyClock): SourceWritePolicyStamp | undefined {
  if (!clock || !value || typeof value !== 'object') return undefined
  const {epoch, digest} = value as Record<string, unknown>
  if (typeof epoch !== 'number' || typeof digest !== 'string'
    || sourceWriteSnapshot(entry, clock, epoch)?.ownerPolicyDigest !== digest) return undefined
  return {epoch, digest}
}

export interface WorkspaceEntry {
  readonly path: string
  readonly lastUsedMs: number
  readonly name?: string
  readonly ownerDirectoryIdentity?: string
  readonly permissionMode?: PermissionMode
  readonly referenceSet?: ProjectReferenceSet
  readonly coreProject?: CoreProjectBinding
  readonly coreProjectVerified?: boolean
  readonly sourceWritePolicyStamp?: SourceWritePolicyStamp | undefined
}

export interface WorkspaceState {
  readonly selected: string | null
  readonly recent: readonly WorkspaceEntry[]
  readonly standalonePermissionMode?: PermissionMode
  readonly sourceWritePolicyClock?: SourceWritePolicyClock
}

const EMPTY: WorkspaceState = { selected: null, recent: [] }

/**
 * Accepts an absolute local path only. A relative path, a path with a NUL byte
 * or an unbounded one is refused before it reaches the store or Core.
 */
export function normalizeWorkspacePath(value: unknown): string | null {
  if (typeof value !== 'string') {
    return null
  }
  const trimmed = value.trim()
  if (
    trimmed.length === 0 ||
    trimmed.length > MAX_PATH_CHARS ||
    trimmed.includes('\0') ||
    !isAbsolutePath(trimmed)
  ) {
    return null
  }
  const normalized = normalizePath(trimmed)
  return normalized.length <= MAX_PATH_CHARS ? normalized : null
}

function samePath(left: string, right: string): boolean {
  // Windows paths are case-insensitive; comparing raw strings would let one
  // workspace appear twice in the recent list.
  return left.toLowerCase() === right.toLowerCase()
}

export class WorkspaceStore {
  constructor(
    private readonly filePath: string,
    private readonly now: () => number = Date.now
  ) {}

  static defaultPath(dataDirectory: string): string {
    return join(dataDirectory, 'shell', 'workspaces.json')
  }

  read(): WorkspaceState {
    let raw: string
    try {
      raw = readFileSync(this.filePath, 'utf8')
    } catch {
      return EMPTY
    }
    return this.parse(raw)
  }

  /** Records `path` as the current selection and moves it to the front. */
  select(path: string | null, ownerDirectoryIdentity?: string | null): WorkspaceState {
    if (path === null) {
      const next = { ...this.read(), selected: null }
      this.write(next)
      return next
    }
    const normalized = normalizeWorkspacePath(path)
    if (normalized === null || (ownerDirectoryIdentity !== undefined && ownerDirectoryIdentity !== null
      && !/^(?:windows:\d+:\d+:\d+:\d+:\d+|unix:\d+:\d+:\d+:\d+)$/.test(ownerDirectoryIdentity))) {
      return this.read()
    }
    const current = this.read()
    const previous = current.recent.find((entry) => samePath(entry.path, normalized))
    const rememberedIdentity = ownerDirectoryIdentity === undefined
      ? previous?.ownerDirectoryIdentity
      : ownerDirectoryIdentity ?? undefined
    const others = current.recent.filter((entry) => !samePath(entry.path, normalized))
    const next: WorkspaceState = {
      ...current,
      selected: normalized,
      recent: [
        {
          path: normalized,
          lastUsedMs: this.now(),
          ...(previous?.name ? { name: previous.name } : {}),
          ...(rememberedIdentity
            ? { ownerDirectoryIdentity: rememberedIdentity }
            : {}),
          ...(previous?.referenceSet ? { referenceSet: previous.referenceSet } : {}),
          ...(previous?.coreProject ? { coreProject: previous.coreProject, coreProjectVerified: previous.coreProjectVerified === true } : {}),
          ...(previous?.permissionMode === undefined
            ? {}
            : { permissionMode: previous.permissionMode }),
          ...(previous?.sourceWritePolicyStamp ? { sourceWritePolicyStamp: previous.sourceWritePolicyStamp } : {})
        },
        ...others
      ].slice(0, MAX_RECENT_WORKSPACES)
    }
    this.write(next)
    return next
  }

  /** Records a path after an explicit owner chooser without evicting a
   * remembered workspace when the bounded list is full. */
  selectOwnerConfirmed(path: string, ownerDirectoryIdentity: string): boolean {
    const normalized = normalizeWorkspacePath(path)
    if (!normalized || !/^(?:windows:\d+:\d+:\d+:\d+:\d+|unix:\d+:\d+:\d+:\d+)$/.test(ownerDirectoryIdentity)) return false
    const current = this.read()
    if (!current.recent.some(entry => samePath(entry.path, normalized)) && current.recent.length >= MAX_RECENT_WORKSPACES) return false
    this.select(normalized, ownerDirectoryIdentity)
    return this.read().recent.some(entry => samePath(entry.path, normalized))
  }

  setName(path: string, name: string): WorkspaceState {
    const current = this.read()
    const recent = current.recent.map(entry => samePath(entry.path, path) && entry.name !== name.trim()
      ? { ...entry, name: name.trim(), sourceWritePolicyStamp: undefined } : entry)
    const next = { ...current, recent }
    this.write(next)
    return next
  }

  /** Persists the verified config and name together after the correlated Core receipt. */
  saveProjectEntry(path: string, name: string, select: boolean, referenceSet?: ProjectReferenceSet, ownerDirectoryIdentity?: string): WorkspaceState {
    const current = this.read()
    const previous = current.recent.find(entry => samePath(entry.path, path))
    const directoryIdentity = ownerDirectoryIdentity ?? previous?.ownerDirectoryIdentity
    const entry: WorkspaceEntry = {
      path, lastUsedMs: this.now(), name: name.trim(),
      ...(previous?.permissionMode ? { permissionMode: previous.permissionMode } : {}),
      ...(directoryIdentity ? { ownerDirectoryIdentity: directoryIdentity } : {}),
      ...(referenceSet ? { referenceSet } : {}),
      ...(previous?.coreProject ? { coreProject: previous.coreProject, coreProjectVerified: false } : {})
    }
    const recent = !select && previous
      ? current.recent.map(item => samePath(item.path, path) ? entry : item)
      : [entry, ...current.recent.filter(item => !samePath(item.path, path))].slice(0, MAX_RECENT_WORKSPACES)
    const next = {...current, selected: select ? path : current.selected, recent}
    this.write(next, true)
    return next
  }

  /** Previous revision for retry/CAS only, not a usable grant/selection. */
  coreProjectBinding(path: string): CoreProjectBinding | undefined {
    return this.read().recent.find(entry => samePath(entry.path, path))?.coreProject
  }

  /** Persist only a validated response for the still-current explicit project. */
  saveCoreProjectBinding(path: string, binding: CoreProjectBinding): void {
    const current = this.read()
    const previous = current.recent.find(entry => samePath(entry.path, path))
    const parsed = parseCoreProjectBinding(binding, path)
    if (!previous || !parsed || previous.name !== binding.title
      || (previous.coreProject && (binding.version < previous.coreProject.version
        || (binding.version === previous.coreProject.version && binding.identityDigest !== previous.coreProject.identityDigest)))) {
      throw new Error('project-registration-rejected')
    }
    const recent = current.recent.map(entry => samePath(entry.path, path)
      ? { ...entry, coreProject: parsed, coreProjectVerified: true,
        sourceWritePolicyStamp: entry.coreProjectVerified && entry.coreProject?.version === parsed.version
          && entry.coreProject?.identityDigest === parsed.identityDigest ? entry.sourceWritePolicyStamp : undefined } : entry)
    this.write({ ...current, recent }, true)
  }

  /** Atomically saves a newly created project's exact name and Core receipt
   * without moving or evicting any remembered workspace. */
  saveOwnerCreatedProject(path: string, name: string, binding: CoreProjectBinding, approvedRootDirectoryIdentity?: string): CoreProjectBinding {
    const normalized = normalizeWorkspacePath(path)
    const current = this.read()
    const index = normalized ? current.recent.findIndex(entry => samePath(entry.path, normalized)) : -1
    if (!normalized || (index < 0 && (!approvedRootDirectoryIdentity || current.recent.length >= MAX_RECENT_WORKSPACES))
      || (approvedRootDirectoryIdentity!==undefined&&!/^(?:windows:\d+:\d+:\d+:\d+:\d+|unix:\d+:\d+:\d+:\d+)$/.test(approvedRootDirectoryIdentity))
      || !name.trim() || name.trim() !== name || name.length > 120) {
      throw new Error('project-registration-rejected')
    }
    const previous = index < 0 ? undefined : current.recent[index]
    const parsed = parseCoreProjectBinding(binding, normalized)
    if (!parsed || binding.title !== name || (previous?.name && previous.name !== name)
      || (approvedRootDirectoryIdentity&&previous?.ownerDirectoryIdentity&&previous.ownerDirectoryIdentity!==approvedRootDirectoryIdentity)
      || (previous?.coreProject && (previous.coreProject.projectId !== parsed.projectId
        || previous.coreProject.version !== parsed.version
        || previous.coreProject.identityDigest !== parsed.identityDigest))) {
      throw new Error('project-registration-rejected')
    }
    const recent = [...current.recent]
    const entry: WorkspaceEntry = { ...(previous ?? {path:normalized,lastUsedMs:this.now()}), name, coreProject: parsed, coreProjectVerified: true, sourceWritePolicyStamp: undefined,
      ...(approvedRootDirectoryIdentity?{ownerDirectoryIdentity:approvedRootDirectoryIdentity}:{}) }
    if(index<0)recent.push(entry)
    else recent[index]=entry
    this.write({ ...current, recent }, true)
    const readback = this.read().recent.find(entry => samePath(entry.path, normalized))?.coreProject
    if (!readback || readback.projectId !== parsed.projectId || readback.title !== parsed.title
      || readback.version !== parsed.version || readback.identityDigest !== parsed.identityDigest) {
      throw new Error('project-registration-readback-failed')
    }
    return readback
  }

  /** Usable only following an exact receipt; launch must revalidate in Core. */
  registeredProject(path: string): CoreProjectBinding | undefined {
    const entry = this.read().recent.find(item => samePath(item.path, path))
    return entry?.coreProjectVerified && entry.coreProject?.title === entry.name ? entry.coreProject : undefined
  }

  referenceSet(path: string): ProjectReferenceSet | undefined {
    return this.read().recent.find(entry => samePath(entry.path, path))?.referenceSet
  }

  /** Standalone access is an explicit user preference, never inherited from a project. */
  getStandalonePermissionMode(): PermissionMode {
    return this.read().standalonePermissionMode ?? 'ask'
  }

  setStandalonePermissionMode(mode: PermissionMode): WorkspaceState {
    const current = this.read()
    if (!['ask', 'read_only', 'full'].includes(mode)) return current
    const next = { ...current, standalonePermissionMode: mode }
    this.write(next)
    return next
  }

  getPermissionMode(path: string): PermissionMode {
    const normalized = normalizeWorkspacePath(path)
    if (normalized === null) return 'ask'
    return this.read().recent.find((entry) => samePath(entry.path, normalized))?.permissionMode ?? 'ask'
  }

  setPermissionMode(path: string, mode: PermissionMode): WorkspaceState {
    const normalized = normalizeWorkspacePath(path)
    const current = this.read()
    if (normalized === null || !['ask', 'read_only', 'full'].includes(mode)) return current
    const recent = current.recent.map((entry) =>
      samePath(entry.path, normalized) && entry.permissionMode !== mode
        ? { ...entry, permissionMode: mode, sourceWritePolicyStamp: undefined } : entry
    )
    const next: WorkspaceState = { ...current, recent }
    this.write(next)
    return next
  }

  /** Current exact main-process snapshot. Does not mint an epoch or grant.
   * Missing, malformed, forgotten, remapped or non-full entries fail closed. */
  sourceWritePolicy(path: string): SourceWritePolicySnapshot | undefined {
    const current = this.read()
    const entry = current.recent.find(item => samePath(item.path, path))
    const clock = current.sourceWritePolicyClock
    const stamp = entry?.sourceWritePolicyStamp
    if (!entry || !clock || !stamp) return undefined
    const snapshot = sourceWriteSnapshot(entry, clock, stamp.epoch)
    return snapshot?.ownerPolicyDigest === stamp.digest ? snapshot : undefined
  }

  /** Called only by trusted owner main after explicit capability consent.
   * A stamp is not an entitlement. Core still validates consent, current
   * membership, parent grant and CAS revision before recording a grant.
   * This helper is not wired to a renderer or external invocation. */
  prepareSourceWritePolicy(path: string): SourceWritePolicySnapshot | undefined {
    const current = this.read()
    const entry = current.recent.find(item => samePath(item.path, path))
    if (!entry || entry.permissionMode !== 'full' || !entry.coreProjectVerified
      || !entry.coreProject || entry.coreProject.title !== entry.name) return undefined
    const old = this.sourceWritePolicy(path)
    if (old) return old
    const epoch = (current.sourceWritePolicyClock?.epoch ?? 0) + 1
    if (!Number.isSafeInteger(epoch) || epoch < 1) return undefined
    const clock = {lineage: current.sourceWritePolicyClock?.lineage ?? randomUUID(), epoch}
    const snapshot = sourceWriteSnapshot(entry, clock, epoch)
    if (!snapshot) return undefined
    const recent = current.recent.map(item => samePath(item.path, path)
      ? {...item, sourceWritePolicyStamp: {epoch, digest: snapshot.ownerPolicyDigest}} : item)
    this.write({...current, sourceWritePolicyClock: clock, recent}, true)
    const persisted = this.sourceWritePolicy(path)
    return persisted?.ownerPolicyDigest === snapshot.ownerPolicyDigest ? persisted : undefined
  }

  /** Drops one workspace from the list, clearing the selection if it was it. */
  forget(path: string): WorkspaceState {
    const normalized = normalizeWorkspacePath(path)
    const current = this.read()
    if (normalized === null) {
      return current
    }
    const recent = current.recent.filter((entry) => !samePath(entry.path, normalized))
    const selected =
      current.selected && samePath(current.selected, normalized) ? null : current.selected
    const next: WorkspaceState = { ...current, selected, recent }
    this.write(next)
    return next
  }

  private parse(raw: string): WorkspaceState {
    let document: unknown
    try {
      document = JSON.parse(raw)
    } catch {
      // A corrupt preference file must not take the shell down; the user simply
      // starts from an empty list.
      return EMPTY
    }
    if (typeof document !== 'object' || document === null) {
      return EMPTY
    }
    const record = document as Record<string, unknown>
    // Legacy workspace preferences remain readable, but a capability stamp
    // must use exactly the schema that defines its policy semantics.
    const clock = record['version'] === STORE_VERSION
      ? parsePolicyClock(record['sourceWritePolicyClock']) : undefined
    const recent: WorkspaceEntry[] = []
    for (const item of Array.isArray(record['recent']) ? record['recent'] : []) {
      if (typeof item !== 'object' || item === null) {
        continue
      }
      const entry = item as Record<string, unknown>
      const path = normalizeWorkspacePath(entry['path'])
      if (path === null || recent.some((known) => samePath(known.path, path))) {
        continue
      }
      const lastUsedMs = typeof entry['lastUsedMs'] === 'number' ? entry['lastUsedMs'] : 0
      const permissionMode = entry['permissionMode']
      const referenceSet = parseReferenceSet(entry['referenceSet'])
      const coreProject = parseCoreProjectBinding(entry['coreProject'], path)
      const ownerDirectoryIdentity = typeof entry['ownerDirectoryIdentity'] === 'string'
        && /^(?:windows:\d+:\d+:\d+:\d+:\d+|unix:\d+:\d+:\d+:\d+)$/.test(entry['ownerDirectoryIdentity'])
        ? entry['ownerDirectoryIdentity'] : undefined
      const parsedEntry: WorkspaceEntry = {
        path,
        lastUsedMs: Number.isFinite(lastUsedMs) ? lastUsedMs : 0,
        ...(typeof entry['name'] === 'string' && entry['name'].length <= 120 ? { name: entry['name'] } : {}),
        ...(ownerDirectoryIdentity ? { ownerDirectoryIdentity } : {}),
        ...(referenceSet ? { referenceSet } : {}),
        ...(coreProject ? { coreProject, coreProjectVerified: entry['coreProjectVerified'] === true && coreProject.title === entry['name'] } : {}),
        ...(permissionMode === 'ask' || permissionMode === 'read_only' || permissionMode === 'full'
          ? { permissionMode }
          : {})
      }
      const stamp = parsePolicyStamp(entry['sourceWritePolicyStamp'], parsedEntry, clock)
      recent.push(stamp ? {...parsedEntry, sourceWritePolicyStamp: stamp} : parsedEntry)
      if (recent.length >= MAX_RECENT_WORKSPACES) {
        break
      }
    }
    const selected = normalizeWorkspacePath(record['selected'])
    const standalone = record['standalonePermissionMode']
    return {
      ...(standalone === 'ask' || standalone === 'read_only' || standalone === 'full' ? { standalonePermissionMode: standalone } : {}),
      selected: selected && recent.some((entry) => samePath(entry.path, selected)) ? selected : null,
      ...(clock ? {sourceWritePolicyClock: clock} : {}),
      recent
    }
  }

  private write(state: WorkspaceState, strict = false): void {
    const document = { version: STORE_VERSION, ...state }
    const temporary = `${this.filePath}.${this.now()}.tmp`
    try {
      mkdirSync(dirname(this.filePath), { recursive: true })
      writeFileSync(temporary, JSON.stringify(document), 'utf8')
      // Rename is atomic on the same volume, so a crash never leaves a half
      // written preference file behind.
      renameSync(temporary, this.filePath)
    } catch (error) {
      rmSync(temporary, { force: true })
      // A policy-bearing preference must never report a successful change
      // while an old epoch remains persisted. Ordinary legacy behavior stays.
      if (strict || state.sourceWritePolicyClock !== undefined) throw error
    }
  }
}
