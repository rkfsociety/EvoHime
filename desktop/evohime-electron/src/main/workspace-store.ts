import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { createHash } from 'node:crypto'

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

export interface WorkspaceEntry {
  readonly path: string
  readonly lastUsedMs: number
  readonly name?: string
  readonly permissionMode?: PermissionMode
  readonly referenceSet?: ProjectReferenceSet
  readonly coreProject?: CoreProjectBinding
  readonly coreProjectVerified?: boolean
}

export interface WorkspaceState {
  readonly selected: string | null
  readonly recent: readonly WorkspaceEntry[]
  readonly standalonePermissionMode?: PermissionMode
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
  select(path: string | null): WorkspaceState {
    if (path === null) {
      const next = { ...this.read(), selected: null }
      this.write(next)
      return next
    }
    const normalized = normalizeWorkspacePath(path)
    if (normalized === null) {
      return this.read()
    }
    const current = this.read()
    const previous = current.recent.find((entry) => samePath(entry.path, normalized))
    const others = current.recent.filter((entry) => !samePath(entry.path, normalized))
    const next: WorkspaceState = {
      ...current,
      selected: normalized,
      recent: [
        {
          path: normalized,
          lastUsedMs: this.now(),
          ...(previous?.name ? { name: previous.name } : {}),
          ...(previous?.referenceSet ? { referenceSet: previous.referenceSet } : {}),
          ...(previous?.coreProject ? { coreProject: previous.coreProject, coreProjectVerified: previous.coreProjectVerified === true } : {}),
          ...(previous?.permissionMode === undefined
            ? {}
            : { permissionMode: previous.permissionMode })
        },
        ...others
      ].slice(0, MAX_RECENT_WORKSPACES)
    }
    this.write(next)
    return next
  }

  setName(path: string, name: string): WorkspaceState {
    const current = this.read()
    const recent = current.recent.map(entry => samePath(entry.path, path) ? { ...entry, name: name.trim() } : entry)
    const next = { ...current, recent }
    this.write(next)
    return next
  }

  /** Persists the verified config and name together after the correlated Core receipt. */
  saveProjectEntry(path: string, name: string, select: boolean, referenceSet?: ProjectReferenceSet): WorkspaceState {
    const current = this.read()
    const previous = current.recent.find(entry => samePath(entry.path, path))
    const entry: WorkspaceEntry = {
      path, lastUsedMs: this.now(), name: name.trim(),
      ...(previous?.permissionMode ? { permissionMode: previous.permissionMode } : {}),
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
      ? { ...entry, coreProject: parsed, coreProjectVerified: true } : entry)
    this.write({ ...current, recent }, true)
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
      samePath(entry.path, normalized) ? { ...entry, permissionMode: mode } : entry
    )
    const next: WorkspaceState = { ...current, recent }
    this.write(next)
    return next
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
      recent.push({
        path,
        lastUsedMs: Number.isFinite(lastUsedMs) ? lastUsedMs : 0,
        ...(typeof entry['name'] === 'string' && entry['name'].length <= 120 ? { name: entry['name'] } : {}),
        ...(referenceSet ? { referenceSet } : {}),
        ...(coreProject ? { coreProject, coreProjectVerified: entry['coreProjectVerified'] === true && coreProject.title === entry['name'] } : {}),
        ...(permissionMode === 'ask' || permissionMode === 'read_only' || permissionMode === 'full'
          ? { permissionMode }
          : {})
      })
      if (recent.length >= MAX_RECENT_WORKSPACES) {
        break
      }
    }
    const selected = normalizeWorkspacePath(record['selected'])
    const standalone = record['standalonePermissionMode']
    return {
      ...(standalone === 'ask' || standalone === 'read_only' || standalone === 'full' ? { standalonePermissionMode: standalone } : {}),
      selected: selected && recent.some((entry) => samePath(entry.path, selected)) ? selected : null,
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
      if (strict) throw error
    }
  }
}
