import { copyFile, mkdir, readFile, rename, unlink, writeFile } from 'node:fs/promises'
import { constants } from 'node:fs'
import { randomUUID } from 'node:crypto'
import { dirname, join } from 'node:path'

import {
  HIVE_SYSTEM_CHAT_ID,
  HIVE_SYSTEM_WORKSPACE_ID,
  PROVIDER_KINDS,
  PROVIDER_PROFILE_IDS,
  type ChatIsolationMode,
  type ChatMessage,
  type ChatRecord,
  type ChatSessionSettings,
  type ChatSummary,
  type PermissionMode,
  type ProviderKind,
  type ProviderProfileId,
  type WorkbenchPresentation
} from '@shared/api'

export { HIVE_SYSTEM_CHAT_ID }

import { normalizeWorkspacePath } from './workspace-store'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '@shared/personal-chat'

/**
 * Conversations of the shell, grouped by workspace.
 *
 * A chat is a UI grouping, not agent state: it remembers which tasks were run
 * from it and what the user typed, so reopening it shows the conversation
 * again. Core stays the authority for the tasks themselves and re-validates
 * every command; nothing here grants access to anything.
 */

export const MAX_CHATS_PER_WORKSPACE = 100
export const MAX_MESSAGES_PER_CHAT = 500
export const MAX_PROMPT_CHARS = 4_096
export const MAX_TITLE_CHARS = 80
const STORE_VERSION = 1
const WORKBENCH_STORE_VERSION = 1

interface StoredDocument {
  readonly chats: readonly ChatRecord[]
}

/**
 * Local projection of a child already accepted by the trusted Core dispatcher.
 * All identifiers and the exact prompt come from that dispatcher; this is not
 * an IPC/model input or proof of a permission grant.
 */
export interface DelegatedChatSeed {
  readonly chatId: string
  readonly workspacePath: string
  readonly taskId: string
  readonly clientMessageId: string
  readonly prompt: string
}

function validDelegatedId(value: string): boolean {
  return typeof value === 'string' && /^[A-Za-z0-9._:/-]{1,128}$/.test(value)
}

const EMPTY: StoredDocument = { chats: [] }
const DEFAULT_WORKBENCH: WorkbenchPresentation = { activeTab: 'tasks', splitRatio: 0.5, collapsed: false }

export type ChatStoreErrorKind = 'read-failed' | 'corrupt' | 'write-failed'

export class ChatStoreError extends Error {
  constructor(
    readonly kind: ChatStoreErrorKind,
    message: string,
    readonly recoveryPath?: string
  ) {
    super(message)
    this.name = 'ChatStoreError'
  }
}

/** First line of the prompt, bounded — enough to recognise a chat in a list. */
export function titleFromPrompt(prompt: string): string {
  const line = prompt.trim().split('\n')[0]?.trim() ?? ''
  if (line.length === 0) return 'Без названия'
  return line.length > MAX_TITLE_CHARS ? `${line.slice(0, MAX_TITLE_CHARS)}…` : line
}

export class ChatStore {
  private cached: StoredDocument | undefined
  private loadPromise: Promise<StoredDocument> | undefined
  private mutationQueue: Promise<void> = Promise.resolve()
  private writeQueue: Promise<void> = Promise.resolve()

  constructor(
    private readonly filePath: string,
    private readonly now: () => number = Date.now,
    private readonly newId: () => string = () => globalThis.crypto.randomUUID()
  ) {}

  static defaultPath(dataDirectory: string): string {
    return join(dataDirectory, 'shell', 'chats.json')
  }

  /** Chats of one workspace, or standalone chats, most recently used first. */
  async list(workspacePath: string | null, includeArchived = false): Promise<ChatSummary[]> {
    const normalized = normalizeChatWorkspacePath(workspacePath)
    if (normalized === undefined) return []
    return (await this.read())
      .chats.filter((chat) => samePath(chat.workspacePath, normalized) && (includeArchived || !chat.archived))
      .sort((left, right) => right.updatedMs - left.updatedMs)
      .map(summarize)
  }

  /** Chats of every workspace plus standalone chats, most recently used first. */
  async listAll(includeArchived = false): Promise<ChatSummary[]> {
    return (await this.read())
      .chats
      .filter((chat) => includeArchived || !chat.archived)
      .sort((left, right) => right.updatedMs - left.updatedMs)
      .map(summarize)
  }

  async create(workspacePath: string | null): Promise<ChatRecord | null> {
    const normalized = normalizeChatWorkspacePath(workspacePath)
    if (normalized === undefined) return null
    const stamp = this.now()
    const chat: ChatRecord = {
      id: this.newId(),
      workspacePath: normalized,
      title: 'Новый чат',
      createdMs: stamp,
      updatedMs: stamp,
      taskIds: [],
      messages: []
      , workbenchPresentation: DEFAULT_WORKBENCH
    }
    await this.mutate(async () => {
      const current = (await this.read()).chats
      const siblings = current.filter((item) => item.id !== PERSONAL_CHAT_ID && samePath(item.workspacePath, normalized))
      // Oldest chats of this workspace fall off rather than growing without end.
      const dropped =
        siblings.length >= MAX_CHATS_PER_WORKSPACE
          ? new Set(
              [...siblings]
                .sort((left, right) => left.updatedMs - right.updatedMs)
                .slice(0, siblings.length - MAX_CHATS_PER_WORKSPACE + 1)
                .map((item) => item.id)
            )
          : new Set<string>()
      await this.write({ chats: [chat, ...current.filter((item) => !dropped.has(item.id))] })
    })
    return chat
  }

  /**
   * Materializes the independent work conversation and its first message in one
   * atomic store mutation. Intended only for a trusted Core dispatch receipt;
   * deliberately not exposed through shell-bridge or any model tool.
   *
   * Exact replay returns the current chat (including later messages/settings)
   * without changing it. A conflicting identity or a full retention bucket
   * fails closed, leaving existing conversations and their data untouched.
   * Core remains authoritative for task execution and durable dispatch.
   */
  async materializeDelegatedChat(seed: DelegatedChatSeed): Promise<ChatRecord | null> {
    const { chatId, taskId, clientMessageId, prompt } = seed
    const workspacePath = normalizeWorkspacePath(seed.workspacePath)
    if (!workspacePath || !validDelegatedId(chatId) || !validDelegatedId(taskId)
      || !validDelegatedId(clientMessageId) || chatId === PERSONAL_CHAT_ID || chatId === HIVE_SYSTEM_CHAT_ID
      || typeof prompt !== 'string' || prompt.trim().length === 0 || prompt.length > MAX_PROMPT_CHARS
      || prompt.includes('\0')) return null

    return this.mutate(async () => {
      const current = (await this.read()).chats
      const matches = current.filter(chat => chat.id === chatId)
      if (matches.length > 1) return null
      // Never rebind a Core task or client message to a different local chat.
      const collision = current.some(chat => chat.id !== chatId && (
        chat.taskIds.includes(taskId)
        || chat.messages.some(message => message.taskId === taskId || message.clientMessageId === clientMessageId)
      ))
      if (collision) return null

      const existing = matches[0]
      if (existing) {
        const messages = existing.messages.filter(message => message.taskId === taskId || message.clientMessageId === clientMessageId)
        // The existing seed must still be verifiable. If retention removed the
        // seed, or an identifier was reused, do not append another copy.
        if (existing.workspacePath !== workspacePath || !existing.taskIds.includes(taskId) || messages.length !== 1) return null
        const first = messages[0]
        if (!first || existing.messages[0] !== first || existing.taskIds[0] !== taskId
          || first.taskId !== taskId || first.clientMessageId !== clientMessageId || first.prompt !== prompt) return null
        return existing
      }

      // Unlike ordinary UI chat creation, recovery of a dispatched child
      // must not silently evict an unrelated conversation to make space.
      const siblings = current.filter(chat => chat.id !== PERSONAL_CHAT_ID && samePath(chat.workspacePath, workspacePath))
      if (siblings.length >= MAX_CHATS_PER_WORKSPACE) return null

      const atMs = this.now()
      const chat: ChatRecord = {
        id: chatId,
        workspacePath,
        title: titleFromPrompt(prompt),
        createdMs: atMs,
        updatedMs: atMs,
        taskIds: [taskId],
        messages: [{ taskId, clientMessageId, prompt, atMs }],
        workbenchPresentation: DEFAULT_WORKBENCH,
        // UI preference only. Core's independently confirmed dispatch binding
        // must enforce read-only even when other chats have full access.
        session: { permissionMode: 'read_only' }
      }
      await this.write({ chats: [chat, ...current] })
      return chat
    })
  }

  /**
   * Persist the actual ordinary chat before acknowledging an owner lease.
   * Keep the mutation queue locked through admission: no eviction, deletion
   * or user mutation can invalidate the reservation before Core claims it.
   * An ambiguous reply keeps the seed rather than deleting a possibly
   * admitted conversation. A definite Core rejection removes only this seed.
   */
  async withOrdinaryReservation(
    seed: DelegatedChatSeed,
    acknowledge: () => Promise<'admitted' | 'rejected' | 'unknown'>
  ): Promise<'admitted' | 'rejected' | 'unknown' | 'chat_capacity' | 'reservation_failed'> {
    const { chatId, taskId, clientMessageId, prompt } = seed
    const workspacePath = normalizeChatWorkspacePath(seed.workspacePath)
    if (!workspacePath || !/^local-assistant-chat-[0-9a-f-]{36}$/.test(chatId)
      || taskId !== chatId.replace('local-assistant-chat-', 'local-assistant-task-')
      || clientMessageId !== chatId.replace('local-assistant-chat-', 'local-assistant-message-')
      || !prompt.trim() || prompt.length > MAX_PROMPT_CHARS || prompt.includes('\0')) return 'reservation_failed'
    return this.mutate(async () => {
      const current = (await this.read()).chats
      if (current.some(chat => chat.id === chatId || chat.taskIds.includes(taskId)
        || chat.messages.some(message => message.taskId === taskId || message.clientMessageId === clientMessageId))) return 'reservation_failed'
      if (current.filter(chat => chat.id !== PERSONAL_CHAT_ID && samePath(chat.workspacePath, workspacePath)).length >= MAX_CHATS_PER_WORKSPACE) return 'chat_capacity'
      const atMs = this.now()
      const chat: ChatRecord = {
        id: chatId, workspacePath, title: titleFromPrompt(prompt), createdMs: atMs, updatedMs: atMs,
        taskIds: [taskId], messages: [{ taskId, clientMessageId, prompt, atMs }],
        workbenchPresentation: DEFAULT_WORKBENCH, session: { permissionMode: 'read_only' }
      }
      await this.write({ chats: [chat, ...current] })
      let outcome: 'admitted' | 'rejected' | 'unknown'
      try { outcome = await acknowledge() } catch { outcome = 'unknown' }
      if (outcome === 'rejected') await this.write({ chats: current })
      return outcome
    })
  }

  async open(chatId: string): Promise<ChatRecord | null> {
    const existing = (await this.read()).chats.find((chat) => chat.id === chatId) ?? null
    if (existing) return existing
    if (chatId === PERSONAL_CHAT_ID) {
      return this.mutate(async () => {
        const current = (await this.read()).chats
        const found = current.find(chat => chat.id === PERSONAL_CHAT_ID)
        if (found) return found
        const stamp = this.now()
        const personal: ChatRecord = {
          id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE,
          createdMs: stamp, updatedMs: stamp, taskIds: [], messages: [],
          workbenchPresentation: DEFAULT_WORKBENCH
        }
        await this.write({ chats: [personal, ...current] })
        return personal
      })
    }
    if (chatId !== HIVE_SYSTEM_CHAT_ID) return null
    return this.mutate(async () => {
      const current = (await this.read()).chats
      const found = current.find((chat) => chat.id === HIVE_SYSTEM_CHAT_ID)
      if (found) return found
      const stamp = this.now()
      const hiveChat: ChatRecord = {
        id: HIVE_SYSTEM_CHAT_ID,
        workspacePath: HIVE_SYSTEM_WORKSPACE_ID,
        title: 'Чат Улья',
        createdMs: stamp,
        updatedMs: stamp,
        taskIds: [],
        messages: [],
        workbenchPresentation: DEFAULT_WORKBENCH
      }
      await this.write({ chats: [hiveChat, ...current] })
      return hiveChat
    })
  }

  /** Records a prompt and the task it started, naming the chat on first use. */
  async appendPrompt(chatId: string, taskId: string, prompt: string, clientMessageId?: string): Promise<ChatRecord | null> {
    const text = prompt.trim().slice(0, MAX_PROMPT_CHARS)
    if (text.length === 0) return null
    return this.mutate(async () => {
      let current = (await this.read()).chats
      let chat = current.find((item) => item.id === chatId)
      if (!chat && chatId === HIVE_SYSTEM_CHAT_ID) {
        const stamp = this.now()
        chat = {
          id: HIVE_SYSTEM_CHAT_ID,
          workspacePath: HIVE_SYSTEM_WORKSPACE_ID,
          title: 'Чат Улья',
          createdMs: stamp,
          updatedMs: stamp,
          taskIds: [],
          messages: [],
          workbenchPresentation: DEFAULT_WORKBENCH
        }
        current = [chat, ...current]
      }
      if (!chat) return null
      const message: ChatMessage = {
        taskId,
        clientMessageId: clientMessageId?.slice(0, 128) || taskId,
        prompt: text,
        atMs: this.now()
      }
      const next: ChatRecord = {
        ...chat,
        title: chat.id === HIVE_SYSTEM_CHAT_ID || chat.id === PERSONAL_CHAT_ID ? chat.title : (chat.messages.length === 0 ? titleFromPrompt(text) : chat.title),
        updatedMs: message.atMs,
        taskIds: [...new Set([...chat.taskIds, taskId])].slice(-MAX_MESSAGES_PER_CHAT),
        messages: [...chat.messages, message].slice(-MAX_MESSAGES_PER_CHAT)
      }
      await this.write({ chats: current.map((item) => (item.id === chatId ? next : item)) })
      return next
    })
  }

  /** Creates one chat for a scheduled run, or returns the existing one. */
  async createAutomationChat(workspacePath: string | null, scheduleId: string, runId: string, prompt: string): Promise<ChatRecord | null> {
    const normalized = normalizeChatWorkspacePath(workspacePath)
    const text = prompt.trim().slice(0, MAX_PROMPT_CHARS)
    if (normalized === undefined || scheduleId.trim().length === 0 || runId.trim().length === 0 || text.length === 0) return null
    return this.mutate(async () => {
      const current = (await this.read()).chats
      const existing = current.find((chat) => chat.automationRunId === runId)
      if (existing) return existing
      const stamp = this.now()
      const chat: ChatRecord = {
        id: `automation:${runId}`,
        workspacePath: normalized,
        title: `Автозадача · ${titleFromPrompt(text)}`,
        createdMs: stamp,
        updatedMs: stamp,
        taskIds: [runId],
        messages: [{ taskId: runId, clientMessageId: runId, prompt: text, atMs: stamp }],
        workbenchPresentation: DEFAULT_WORKBENCH,
        automationScheduleId: scheduleId,
        automationRunId: runId
      }
      await this.write({ chats: [chat, ...current] })
      return chat
    })
  }

  async renameChat(chatId: string, title: string): Promise<ChatRecord | null> {
    if (chatId === PERSONAL_CHAT_ID) return null
    const trimmed = title.trim().slice(0, MAX_TITLE_CHARS)
    if (trimmed.length === 0) return null
    return this.mutate(async () => {
      const current = (await this.read()).chats
      const existing = current.find((chat) => chat.id === chatId)
      if (!existing) return null
      const next: ChatRecord = { ...existing, title: trimmed }
      await this.write({ chats: current.map((chat) => (chat.id === chatId ? next : chat)) })
      return next
    })
  }

  async setArchived(chatId: string, archived: boolean): Promise<ChatRecord | null> {
    if (chatId === PERSONAL_CHAT_ID) return null
    return this.mutate(async () => {
      const current = (await this.read()).chats
      const existing = current.find((chat) => chat.id === chatId)
      if (!existing) return null
      const next: ChatRecord = archived
        ? { ...existing, archived: true }
        : (() => {
            const { archived: _omitted, ...rest } = existing
            return rest
          })()
      await this.write({ chats: current.map((chat) => (chat.id === chatId ? next : chat)) })
      return next
    })
  }

  async remove(chatId: string): Promise<void> {
    // Generic sidebar removal is not a history-erasure operation in Core.
    if (chatId === PERSONAL_CHAT_ID) throw new ChatStoreError('write-failed', 'Личный чат Евы нельзя удалить через меню обычных чатов.')
    await this.mutate(async () => {
      const current = (await this.read()).chats
      await this.write({ chats: current.filter((chat) => chat.id !== chatId) })
    })
  }

  async getWorkbenchPresentation(chatId: string): Promise<WorkbenchPresentation> {
    return (await this.open(chatId))?.workbenchPresentation ?? DEFAULT_WORKBENCH
  }

  async saveWorkbenchPresentation(chatId: string, value: WorkbenchPresentation): Promise<WorkbenchPresentation> {
    return this.mutate(async () => {
      const current = (await this.read()).chats
      const chat = current.find((item) => item.id === chatId)
      if (!chat) return DEFAULT_WORKBENCH
      const presentation: WorkbenchPresentation = {
        activeTab: ['files', 'diff', 'tasks', 'terminal', 'browser', 'usage'].includes(value.activeTab) ? value.activeTab : 'tasks',
        splitRatio: Number.isFinite(value.splitRatio) ? Math.min(0.8, Math.max(0.2, value.splitRatio)) : 0.5,
        collapsed: Boolean(value.collapsed)
      }
      if (
        chat.workbenchPresentation.activeTab === presentation.activeTab &&
        chat.workbenchPresentation.splitRatio === presentation.splitRatio &&
        chat.workbenchPresentation.collapsed === presentation.collapsed
      ) {
        return presentation
      }
      const chats = current.map((item) =>
        item.id === chatId ? { ...item, workbenchPresentation: presentation } : item
      )
      await this.writeWorkbenchPresentations(chats)
      this.cached = { chats }
      return presentation
    })
  }

  async saveSessionSettings(chatId: string, value: ChatSessionSettings): Promise<ChatRecord | null> {
    return this.mutate(async () => {
      const current = (await this.read()).chats
      const existing = current.find((item) => item.id === chatId)
      if (!existing) return null
      const session = normalizeSessionSettings(value)
      const updated: ChatRecord = session ? { ...existing, session } : {
        id: existing.id,
        workspacePath: existing.workspacePath,
        title: existing.title,
        createdMs: existing.createdMs,
        updatedMs: existing.updatedMs,
        taskIds: existing.taskIds,
        messages: existing.messages,
        workbenchPresentation: existing.workbenchPresentation
      }
      const chats = current.map((item) => (item.id === chatId ? updated : item))
      await this.write({ chats })
      return updated
    })
  }

  /** Drops every chat of a workspace the user stopped tracking. */
  async removeWorkspace(workspacePath: string): Promise<void> {
    const normalized = normalizeWorkspacePath(workspacePath)
    if (normalized === null) return
    await this.mutate(async () => {
      const current = (await this.read()).chats
      await this.write({ chats: current.filter((chat) => !samePath(chat.workspacePath, normalized)) })
    })
  }

  private mutate<T>(operation: () => Promise<T>): Promise<T> {
    const result = this.mutationQueue.then(operation)
    this.mutationQueue = result.then(() => undefined, () => undefined)
    return result
  }

  private read(): Promise<StoredDocument> {
    // The shell owns one store instance, so disk state is loaded once and all
    // subsequent reads use the in-memory snapshot.
    if (this.cached) return Promise.resolve(this.cached)
    if (!this.loadPromise) {
      this.loadPromise = this.readFromDisk().then(
        (document) => {
          this.cached = document
          return document
        },
        (error: unknown) => {
          this.loadPromise = undefined
          throw error
        }
      )
    }
    return this.loadPromise
  }

  private async readFromDisk(): Promise<StoredDocument> {
    let raw: string
    try {
      raw = await readFile(this.filePath, 'utf8')
    } catch (error: unknown) {
      if (isNodeError(error) && error.code === 'ENOENT') return EMPTY
      throw new ChatStoreError('read-failed', 'Unable to read the chat store.')
    }
    let parsed: unknown
    try {
      parsed = JSON.parse(raw)
    } catch {
      throw await this.corruptFileError()
    }
    if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
      throw await this.corruptFileError()
    }
    const list = (parsed as Record<string, unknown>)['chats']
    if (!Array.isArray(list)) throw await this.corruptFileError()
    const chats: ChatRecord[] = []
    for (const item of list) {
      const chat = parseChat(item)
      if (chat) chats.push(chat)
    }
    const workbenchPresentations = await this.readWorkbenchPresentations()
    if (!workbenchPresentations) return { chats }
    return {
      chats: chats.map((chat) => ({
        ...chat,
        workbenchPresentation: workbenchPresentations[chat.id] ?? chat.workbenchPresentation
      }))
    }
  }

  private async readWorkbenchPresentations(): Promise<Record<string, WorkbenchPresentation> | null> {
    const filePath = this.workbenchFilePath()
    let raw: string
    try {
      raw = await readFile(filePath, 'utf8')
    } catch (error: unknown) {
      if (isNodeError(error) && error.code === 'ENOENT') return null
      throw new ChatStoreError('read-failed', 'Unable to read Workbench presentation settings.')
    }
    try {
      const parsed: unknown = JSON.parse(raw)
      if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) throw new Error('invalid document')
      const record = parsed as Record<string, unknown>
      const entries = record['presentations']
      if (
        record['version'] !== WORKBENCH_STORE_VERSION ||
        typeof entries !== 'object' ||
        entries === null ||
        Array.isArray(entries)
      ) {
        throw new Error('invalid document')
      }
      const presentations = Object.create(null) as Record<string, WorkbenchPresentation>
      for (const [chatId, value] of Object.entries(entries)) {
        presentations[chatId] = parseWorkbenchPresentation(value)
      }
      return presentations
    } catch {
      throw await this.corruptFileError(filePath)
    }
  }

  private write(document: StoredDocument): Promise<void> {
    // Publish the new snapshot only after the atomic replacement succeeds.
    // A rejected write must not make an unsaved mutation visible to later reads.
    const operation = this.writeQueue.then(async () => {
      await this.writeOnce(document)
      this.cached = document
    })
    this.writeQueue = operation.catch(() => undefined)
    return operation
  }

  private async writeOnce(document: StoredDocument): Promise<void> {
    const temporary = `${this.filePath}.${randomUUID()}.tmp`
    try {
      await mkdir(dirname(this.filePath), { recursive: true })
      await writeFile(temporary, JSON.stringify({ version: STORE_VERSION, ...document }), 'utf8')
      await rename(temporary, this.filePath)
    } catch {
      await unlink(temporary).catch(() => undefined)
      throw new ChatStoreError('write-failed', 'Unable to write the chat store.')
    }
  }

  private async writeWorkbenchPresentations(chats: readonly ChatRecord[]): Promise<void> {
    const presentations = Object.fromEntries(chats.map((chat) => [chat.id, chat.workbenchPresentation]))
    const filePath = this.workbenchFilePath()
    const temporary = `${filePath}.${randomUUID()}.tmp`
    try {
      await mkdir(dirname(filePath), { recursive: true })
      await writeFile(temporary, JSON.stringify({ version: WORKBENCH_STORE_VERSION, presentations }), 'utf8')
      await rename(temporary, filePath)
    } catch {
      await unlink(temporary).catch(() => undefined)
      throw new ChatStoreError('write-failed', 'Unable to write Workbench presentation settings.')
    }
  }

  private workbenchFilePath(): string {
    return `${this.filePath}.workbench.json`
  }

  private async corruptFileError(filePath = this.filePath): Promise<ChatStoreError> {
    const recoveryPath = `${filePath}.corrupt-${this.now()}-${randomUUID()}`
    try {
      await copyFile(filePath, recoveryPath, constants.COPYFILE_EXCL)
      return new ChatStoreError('corrupt', 'The chat store is corrupt.', recoveryPath)
    } catch {
      return new ChatStoreError('corrupt', 'The chat store is corrupt.')
    }
  }
}

function isNodeError(value: unknown): value is NodeJS.ErrnoException {
  return value instanceof Error && 'code' in value
}

function summarize(chat: ChatRecord): ChatSummary {
  return {
    id: chat.id,
    workspacePath: chat.workspacePath,
    title: chat.title,
    updatedMs: chat.updatedMs,
    messageCount: chat.messages.length,
    ...(chat.archived ? { archived: true } : {}),
    ...(chat.session ? { session: chat.session } : {}),
    ...(chat.automationScheduleId ? { automationScheduleId: chat.automationScheduleId } : {}),
    ...(chat.automationRunId ? { automationRunId: chat.automationRunId } : {})
  }
}

function parseChat(value: unknown): ChatRecord | null {
  if (typeof value !== 'object' || value === null) return null
  const record = value as Record<string, unknown>
  const id = typeof record['id'] === 'string' ? record['id'] : ''
  const workspacePath = normalizeChatWorkspacePath(record['workspacePath'])
  if (id.length === 0 || workspacePath === undefined) return null
  const messages: ChatMessage[] = []
  for (const item of Array.isArray(record['messages']) ? record['messages'] : []) {
    if (typeof item !== 'object' || item === null) continue
    const message = item as Record<string, unknown>
    const prompt = typeof message['prompt'] === 'string' ? message['prompt'] : ''
    const taskId = typeof message['taskId'] === 'string' ? message['taskId'] : ''
    if (prompt.length === 0 || taskId.length === 0) continue
    messages.push({
      taskId,
      clientMessageId:
        typeof message['clientMessageId'] === 'string' && message['clientMessageId'].length > 0
          ? message['clientMessageId'].slice(0, 128)
          : taskId,
      prompt: prompt.slice(0, MAX_PROMPT_CHARS),
      atMs: numeric(message['atMs'])
    })
    if (messages.length >= MAX_MESSAGES_PER_CHAT) break
  }
  const taskIds = Array.isArray(record['taskIds'])
    ? record['taskIds'].filter((item): item is string => typeof item === 'string')
    : []
  const session = parseSessionSettings(record['session'])
  return {
    id,
    workspacePath: id === PERSONAL_CHAT_ID ? null : workspacePath,
    title: id === PERSONAL_CHAT_ID ? PERSONAL_CHAT_TITLE :
      typeof record['title'] === 'string' && record['title'].length > 0
        ? record['title'].slice(0, MAX_TITLE_CHARS)
        : 'Без названия',
    createdMs: numeric(record['createdMs']),
    updatedMs: numeric(record['updatedMs']),
    taskIds: taskIds.slice(-MAX_MESSAGES_PER_CHAT),
    messages,
    workbenchPresentation: parseWorkbenchPresentation(record['workbenchPresentation']),
    ...(record['archived'] === true && id !== PERSONAL_CHAT_ID ? { archived: true } : {}),
    ...(session !== undefined ? { session } : {}),
    ...(typeof record['automationScheduleId'] === 'string' ? { automationScheduleId: record['automationScheduleId'].slice(0, 256) } : {}),
    ...(typeof record['automationRunId'] === 'string' ? { automationRunId: record['automationRunId'].slice(0, 256) } : {})
  }
}

function normalizeSessionSettings(value: ChatSessionSettings): ChatSessionSettings | undefined {
  return parseSessionSettings(value)
}

function parseSessionSettings(value: unknown): ChatSessionSettings | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const provider =
    typeof record['provider'] === 'string' && (PROVIDER_KINDS as readonly string[]).includes(record['provider'])
      ? (record['provider'] as ProviderKind)
      : undefined
  const profileId =
    provider === 'openai_compatible' &&
    typeof record['profileId'] === 'string' &&
    (PROVIDER_PROFILE_IDS as readonly string[]).includes(record['profileId'])
      ? (record['profileId'] as ProviderProfileId)
      : undefined
  const model =
    typeof record['model'] === 'string' && record['model'].trim().length > 0
      ? record['model'].trim().slice(0, 128)
      : undefined
  const permissionMode =
    record['permissionMode'] === 'read_only' ||
    record['permissionMode'] === 'ask' ||
    record['permissionMode'] === 'full'
      ? (record['permissionMode'] as PermissionMode)
      : undefined
  const isolationMode =
    record['isolationMode'] === 'shared_workspace' || record['isolationMode'] === 'isolated_worktree'
      ? (record['isolationMode'] as ChatIsolationMode)
      : undefined
  const reasoningEffort =
    record['reasoningEffort'] === 'auto' ||
    record['reasoningEffort'] === 'off' ||
    record['reasoningEffort'] === 'low' ||
    record['reasoningEffort'] === 'medium' ||
    record['reasoningEffort'] === 'high' || record['reasoningEffort'] === 'xhigh' || record['reasoningEffort'] === 'max'
      ? record['reasoningEffort']
      : undefined
  if (!provider && !profileId && !model && !permissionMode && !isolationMode && !reasoningEffort) return undefined
  return {
    ...(provider ? { provider } : {}),
    ...(profileId ? { profileId } : {}),
    ...(model ? { model } : {}),
    ...(permissionMode ? { permissionMode } : {}),
    ...(isolationMode ? { isolationMode } : {}),
    ...(reasoningEffort ? { reasoningEffort } : {})
  }
}

function parseWorkbenchPresentation(value: unknown): WorkbenchPresentation {
  if (typeof value !== 'object' || value === null) return DEFAULT_WORKBENCH
  const record = value as Record<string, unknown>
  return {
    activeTab: typeof record['activeTab'] === 'string' && ['files', 'diff', 'tasks', 'terminal', 'browser', 'usage'].includes(record['activeTab']) ? record['activeTab'] : 'tasks',
    splitRatio: typeof record['splitRatio'] === 'number' && Number.isFinite(record['splitRatio']) ? Math.min(0.8, Math.max(0.2, record['splitRatio'])) : 0.5,
    collapsed: record['collapsed'] === true
  }
}

function numeric(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0
}

function normalizeChatWorkspacePath(value: unknown): string | null | undefined {
  if (value === null) return null
  return normalizeWorkspacePath(value) ?? undefined
}

function samePath(left: string | null, right: string | null): boolean {
  if (left === null || right === null) return left === right
  // Windows paths are case-insensitive; raw comparison would split one
  // workspace into two.
  return left.toLowerCase() === right.toLowerCase()
}
