import { randomUUID } from 'node:crypto'
import { readProjectInstructions, saveProjectInstructions } from './project-settings'
import { statSync } from 'node:fs'

import { dialog, type BrowserWindow } from 'electron'

import type { PermissionMode, WorkspaceOption, WorkspaceSelection } from '@shared/api'

import { normalizeWorkspacePath, WorkspaceStore } from './workspace-store'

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
  private draft: { token: string; path: string; create: boolean; selectOnSave: boolean; createdAt: number } | null = null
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
    this.store.select(normalized)
    return { cancelled: false, selection: this.decorate() }
  }

  /** Opening the settings form does not select or persist a project. */
  async projectDraft(path?: string): Promise<{ token: string; path: string; name: string; instructions: string; revision: string } | null> {
    this.draft = null
    const normalized = normalizeWorkspacePath(path ?? await this.chooseDirectory())
    if (!normalized || !this.isDirectory(normalized)) return null
    const entry = this.store.read().recent.find(item => item.path.toLowerCase() === normalized.toLowerCase())
    if (path !== undefined && !entry) throw new Error('unknown-workspace')
    const value = readProjectInstructions(normalized)
    const token = randomUUID()
    this.draft = { token, path: normalized, create: !entry, selectOnSave: path === undefined, createdAt: Date.now() }
    return { token, path: normalized, name: entry?.name ?? normalized.split(/[\\/]/).filter(Boolean).at(-1) ?? normalized, ...value }
  }

  saveProject(token: string, name: string, instructions: string, revision: string): WorkspaceSelection {
    if (!this.draft || this.draft.token !== token || Date.now() - this.draft.createdAt > 30 * 60_000 || !name.trim() || name.trim().length > 120 || name.includes('\0')) throw new Error('invalid-project-settings')
    const { path, create, selectOnSave } = this.draft
    if (!this.isDirectory(path) || (!create && !this.store.read().recent.some(item => item.path.toLowerCase() === path.toLowerCase()))) throw new Error('unknown-workspace')
    saveProjectInstructions(path, instructions, revision)
    if (selectOnSave) this.store.select(path)
    this.store.setName(path, name)
    this.draft = null
    return this.decorate()
  }

  /** Selects a workspace the shell already remembers. */
  select(path: string | null): WorkspaceSelection | 'unknown-workspace' {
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
    this.store.forget(path)
    return this.decorate()
  }

  setPermissionMode(mode: PermissionMode): WorkspaceSelection {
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
