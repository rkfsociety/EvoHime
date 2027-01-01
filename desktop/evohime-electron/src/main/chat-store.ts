import { copyFile, mkdir, readFile, rename, unlink, writeFile } from 'node:fs/promises'
import { constants } from 'node:fs'
import { createHash, randomUUID } from 'node:crypto'
import { dirname, join } from 'node:path'

import {
  HIVE_SYSTEM_CHAT_ID,
  HIVE_SYSTEM_WORKSPACE_ID,
  PROVIDER_KINDS,
  PROVIDER_PROFILE_IDS,
  type AutomationChatMode,
  type ChatIsolationMode,
  type ChatMessage,
  type ChatProviderMode,
  type ChatRecord,
  type ChatSessionSettings,
  type ChatSummary,
  type PermissionMode,
  type ProviderProfileId,
  type WorkbenchPresentation
} from '@shared/api'

export { HIVE_SYSTEM_CHAT_ID }

import { normalizeWorkspacePath, shellProjectId } from './workspace-store'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '@shared/personal-chat'
import { parseSelectedOrdinaryModeV2Reservation, parseSelectedOrdinaryReservation, selectedOrdinaryModeV2Session, selectedOrdinarySession,
  type OwnerWritePolicyReceipt, type SelectedOrdinaryModeV2Reservation, type SelectedOrdinaryReservation } from './selected-ordinary-seed'
import { privateNativeChatContextMatches } from './native-chat-context'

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
  /** Main-private. Never part of ChatRecord, ChatSummary or renderer IPC. */
  readonly disposableOrdinarySeeds?: readonly DisposableOrdinarySeed[]
  readonly disposableDeletionTombstones?: readonly DisposableDeletionTombstone[]
  readonly signedOrdinaryLineages?: readonly SignedOrdinaryLineage[]
  /** Main-private selected read-only reservation; never authority for legacy lifecycle or legacy followup. */
  readonly selectedOrdinaryReservations?: readonly SelectedSeedReservation[]
  /** Main-private v2 receipt; kept separate so legacy read-only markers stay unchanged. */
  readonly selectedOrdinaryModeV2Reservations?: readonly SelectedModeV2SeedReservation[]
  /** Main-private reconciliation keys only; never stores bearer leases. */
  readonly ownerEffectReceipts?: readonly OwnerEffectReceipt[]
}
export interface OwnerRoutePin {readonly owner_route:string;readonly owner_route_identity:string}
export type OwnerAdmissionOutcome='admitted'|'rejected'|'unknown'|{readonly outcome:'admitted';readonly ownerRoutePin:OwnerRoutePin}
type OwnerEffectAuthority=DisposableOrdinarySeedTarget&SelectedOrdinaryModeV2Reservation&{
  readonly operationId:string;readonly ownerWritePolicy:OwnerWritePolicyReceipt;readonly ownerRoutePin:OwnerRoutePin
}
interface OwnerEffectReceipt extends OwnerEffectAuthority {
  readonly effectId:string;readonly requestDigest:string;readonly coreInstanceId:string
}

/** Exact admission receipt authority supplied only by the trusted owner lease. */
export interface OrdinarySeedAuthority {
  readonly connectionId: string
  readonly grantRevision: number
  readonly projectId: string
  readonly projectVersion: number
  readonly identityDigest: string
  readonly promptDigest: string
}
export interface DisposableOrdinarySeedTarget extends OrdinarySeedAuthority {
  readonly chatId: string
  readonly taskId: string
  readonly clientMessageId: string
  readonly workspacePath: string
}
interface DisposableOrdinarySeed extends DisposableOrdinarySeedTarget {
  readonly createdMs: number
  readonly archived: boolean
}
type SelectedSeedReservation = DisposableOrdinarySeedTarget & SelectedOrdinaryReservation
type SelectedModeV2SeedReservation = DisposableOrdinarySeedTarget & SelectedOrdinaryModeV2Reservation & { readonly operationId: string; readonly ownerWritePolicy?: OwnerWritePolicyReceipt; readonly ownerRoutePin?: OwnerRoutePin }
type SignedLineageSeed = DisposableOrdinarySeed | SelectedSeedReservation
interface SignedOrdinaryLineage { readonly seed:SignedLineageSeed; readonly chatDigest:string }
interface DisposableDeletionTombstone extends DisposableOrdinarySeed { readonly operationId:string; readonly deletionGeneration:string }
const MAX_DELETION_TOMBSTONES=4096
export interface OrdinaryChatLifecycleState {
  readonly archived: boolean
  readonly taskIds: readonly string[]
  /** Main-private. Valid only inside the exact mutation queue callback. */
  readonly setArchived: (archived: boolean) => Promise<boolean>
  readonly deleteFromList: (operationId:string,generation:string) => Promise<void>
}
const OWNER_UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const OWNER_DIGEST = /^[0-9a-f]{64}$/
function ownerId(value: unknown, prefix: string): value is string {
  return typeof value === 'string' && value.startsWith(prefix) && OWNER_UUID.test(value.slice(prefix.length))
}
function positive(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0
}
/** Recognize only exact owner-ordinary identities; ordinary UI IDs stay unchanged. */
export function ownerOrdinaryChatIds(...identifiers: readonly string[]): readonly string[] {
  const result = new Set<string>()
  for (const id of identifiers) {
    const follow=/^local-assistant-(?:task|message)-followup-([0-9a-f-]{36})-([0-9a-f-]{36})$/.exec(id)
    if(follow&&OWNER_UUID.test(follow[1]!)&&OWNER_UUID.test(follow[2]!))result.add('local-assistant-chat-'+follow[1])
    for (const prefix of ['local-assistant-chat-', 'local-assistant-task-', 'local-assistant-message-', 'local-assistant-task-selected-', 'local-assistant-message-selected-']) {
      if (ownerId(id, prefix)) result.add('local-assistant-chat-' + id.slice(prefix.length))
    }
  }
  return [...result]
}
function validOrdinaryTarget(value: unknown, selected: boolean): value is DisposableOrdinarySeedTarget {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false
  const x = value as Record<string, unknown>
  const chatId = typeof x.chatId === 'string' ? x.chatId : ''
  const suffix = chatId.startsWith('local-assistant-chat-') ? chatId.slice('local-assistant-chat-'.length) : chatId
  const canonicalChatId = OWNER_UUID.test(suffix) && (selected
    ? chatId === `local-assistant-chat-${suffix}`
    : chatId === suffix || chatId === `local-assistant-chat-${suffix}`)
  return ownerId(x.connectionId, 'local-assistant-') && positive(x.grantRevision)
    && typeof x.projectId === 'string' && /^shell-project-[0-9a-f]{64}$/.test(x.projectId)
    && positive(x.projectVersion) && typeof x.identityDigest === 'string' && OWNER_DIGEST.test(x.identityDigest)
    && typeof x.promptDigest === 'string' && OWNER_DIGEST.test(x.promptDigest)
    && canonicalChatId && x.taskId === `local-assistant-task${selected ? '-selected' : ''}-${suffix}`
    && x.clientMessageId === `local-assistant-message${selected ? '-selected' : ''}-${suffix}`
    && typeof x.workspacePath === 'string' && normalizeWorkspacePath(x.workspacePath) === x.workspacePath
    && shellProjectId(x.workspacePath) === x.projectId
}
function validDisposableTarget(value: unknown): value is DisposableOrdinarySeedTarget {
  return validOrdinaryTarget(value,false)
}
function sameDisposableTarget(a: DisposableOrdinarySeedTarget, b: DisposableOrdinarySeedTarget): boolean {
  return a.connectionId === b.connectionId && a.grantRevision === b.grantRevision && a.projectId === b.projectId
    && a.projectVersion === b.projectVersion && a.identityDigest === b.identityDigest && a.promptDigest === b.promptDigest
    && a.chatId === b.chatId && a.taskId === b.taskId && a.clientMessageId === b.clientMessageId
    && samePath(a.workspacePath, b.workspacePath)
}
function onlyReadOnly(session: unknown): boolean {
  return !!session && typeof session === 'object' && !Array.isArray(session)
    && Object.keys(session).length === 1 && (session as Record<string, unknown>).permissionMode === 'read_only'
}
function defaultPresentation(value: unknown): boolean {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return false
  const x = value as Record<string, unknown>
  return Object.keys(x).length === 3 && x.activeTab === 'tasks' && x.splitRatio === 0.5 && x.collapsed === false
}
function exactDisposableChat(seed: DisposableOrdinarySeed, chat: ChatRecord): boolean {
  const message = chat.messages[0]
  return chat.id === seed.chatId && samePath(chat.workspacePath, seed.workspacePath)
    && chat.createdMs === seed.createdMs && chat.updatedMs === seed.createdMs && (chat.archived === true) === seed.archived
    && !chat.automationScheduleId && !chat.automationRunId
    && chat.taskIds.length === 1 && chat.taskIds[0] === seed.taskId
    && chat.messages.length === 1 && !!message && message.taskId === seed.taskId && message.clientMessageId === seed.clientMessageId
    && message.atMs === seed.createdMs && createHash('sha256').update(message.prompt, 'utf8').digest('hex') === seed.promptDigest
    && (chat.title === titleFromPrompt(message.prompt) || chat.title === titleFromPrompt(message.prompt).slice(0, MAX_TITLE_CHARS))
    && onlyReadOnly(chat.session) && defaultPresentation(chat.workbenchPresentation)
}
function privateSelectedSeed(value: unknown): SelectedSeedReservation | null {
  if (!validOrdinaryTarget(value,true)) return null
  const x = value as unknown as Record<string, unknown>
  if (Object.keys(x).length !== 12) return null
  const selection = parseSelectedOrdinaryReservation(x.settings,x.settingsDigest)
  if (!selection) return null
  return {...value,...selection}
}

function exactSelectedSeed(seed: SelectedSeedReservation, chat: ChatRecord): boolean {
  const message = chat.messages[0]
  const session = chat.session
  const expected = selectedOrdinarySession(seed.settings)
  return chat.id === seed.chatId && samePath(chat.workspacePath,seed.workspacePath)
    && !chat.archived && !chat.automationScheduleId && !chat.automationRunId
    && chat.taskIds.length === 1 && chat.taskIds[0] === seed.taskId
    && chat.messages.length === 1 && message?.taskId === seed.taskId && message.clientMessageId === seed.clientMessageId
    && createHash('sha256').update(message.prompt,'utf8').digest('hex') === seed.promptDigest
    && !!session && Object.keys(session).length === Object.keys(expected).length
    && session.provider === expected.provider && session.profileId === expected.profileId && session.model === expected.model
    && session.permissionMode === expected.permissionMode && session.isolationMode === expected.isolationMode
}

function privateSelectedModeV2Seed(value: unknown): SelectedModeV2SeedReservation | null {
  if (!validOrdinaryTarget(value,true)) return null
  const x = value as unknown as Record<string, unknown>
  const selection = parseSelectedOrdinaryModeV2Reservation(x.settings,x.settingsDigest)
  if (!selection) return null
  if (typeof x.operationId !== 'string' || !OWNER_UUID.test(x.operationId)) return null
  const expectedKeys = selection.settings.permission_mode === 'full' ? 14+(Object.hasOwn(x,'ownerRoutePin')?1:0) : 13
  if (Object.keys(x).length !== expectedKeys) return null
  let ownerWritePolicy: OwnerWritePolicyReceipt | undefined
  let ownerRoutePin: OwnerRoutePin | undefined
  if (selection.settings.permission_mode === 'full') {
    const policy = x.ownerWritePolicy
    if (!policy || typeof policy !== 'object' || Array.isArray(policy)) return null
    const p = policy as Record<string, unknown>
    if (Object.keys(p).length !== 9 || p.project_id!==x.projectId||p.project_version!==x.projectVersion
      ||p.identity_digest!==x.identityDigest||!positive(p.owner_policy_epoch)
      ||typeof p.owner_policy_lineage!=='string'||!/^([0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12})$/.test(p.owner_policy_lineage)
      ||typeof p.owner_policy_digest!=='string'||!OWNER_DIGEST.test(p.owner_policy_digest)||p.permission_mode!=='full'
      ||!positive(p.policy_revision)||!positive(p.write_revision)) return null
    ownerWritePolicy = p as unknown as OwnerWritePolicyReceipt
    if(Object.hasOwn(x,'ownerRoutePin')) {
      const route=x.ownerRoutePin
      if(!route||typeof route!=='object'||Array.isArray(route))return null
      const pin=route as Record<string,unknown>
      if(Object.keys(pin).length!==2||typeof pin.owner_route!=='string'||!pin.owner_route||pin.owner_route.length>128
        ||typeof pin.owner_route_identity!=='string'||!OWNER_DIGEST.test(pin.owner_route_identity))return null
      ownerRoutePin={owner_route:pin.owner_route,owner_route_identity:pin.owner_route_identity}
    }
  } else if (Object.hasOwn(x,'ownerWritePolicy')||Object.hasOwn(x,'ownerRoutePin')) return null
  return {...value,...selection,...(ownerWritePolicy ? {ownerWritePolicy} : {}),...(ownerRoutePin?{ownerRoutePin}:{})} as SelectedModeV2SeedReservation
}

function privateOwnerEffectReceipt(value:unknown):OwnerEffectReceipt|null {
  if(!value||typeof value!=='object'||Array.isArray(value))return null
  const x=value as Record<string,unknown>
  if(Object.keys(x).length!==18||typeof x.effectId!=='string'||!OWNER_UUID.test(x.effectId)
    ||typeof x.requestDigest!=='string'||!OWNER_DIGEST.test(x.requestDigest)
    ||typeof x.coreInstanceId!=='string'||!x.coreInstanceId||x.coreInstanceId.length>128)return null
  const {effectId,requestDigest,coreInstanceId,...authority}=x
  const selected=privateSelectedModeV2Seed(authority)
  if(!selected||selected.settings.permission_mode!=='full'||!selected.ownerWritePolicy||!selected.ownerRoutePin)return null
  return {...selected,effectId,requestDigest,coreInstanceId} as OwnerEffectReceipt
}

function exactSelectedModeV2Seed(seed: SelectedModeV2SeedReservation, chat: ChatRecord): boolean {
  const message = chat.messages[0]
  const expected = selectedOrdinaryModeV2Session(seed.settings)
  return chat.id === seed.chatId && samePath(chat.workspacePath,seed.workspacePath)
    && !chat.archived && !chat.automationScheduleId && !chat.automationRunId
    && chat.taskIds.length === 1 && chat.taskIds[0] === seed.taskId
    && chat.messages.length === 1 && message?.taskId === seed.taskId && message.clientMessageId === seed.clientMessageId
    && createHash('sha256').update(message.prompt,'utf8').digest('hex') === seed.promptDigest
    && !!chat.session && Object.keys(chat.session).length === Object.keys(expected).length
    && chat.session.provider === expected.provider && chat.session.profileId === expected.profileId
    && chat.session.model === expected.model && chat.session.permissionMode === undefined
    && chat.session.isolationMode === expected.isolationMode && chat.session.reasoningEffort === expected.reasoningEffort
    && (seed.settings.permission_mode === 'full' ? !!seed.ownerWritePolicy : seed.ownerWritePolicy === undefined)
}

function sameOwnerEffectAuthority(a:SelectedModeV2SeedReservation,b:OwnerEffectAuthority):boolean {
  return a.connectionId===b.connectionId&&a.grantRevision===b.grantRevision&&a.projectId===b.projectId
    &&a.projectVersion===b.projectVersion&&a.identityDigest===b.identityDigest&&a.promptDigest===b.promptDigest
    &&a.chatId===b.chatId&&a.taskId===b.taskId&&a.clientMessageId===b.clientMessageId&&a.workspacePath===b.workspacePath
    &&a.operationId===b.operationId&&a.settingsDigest===b.settingsDigest&&JSON.stringify(a.settings)===JSON.stringify(b.settings)
    &&!!a.ownerWritePolicy&&Object.keys(b.ownerWritePolicy).every(key=>a.ownerWritePolicy?.[key as keyof OwnerWritePolicyReceipt]===b.ownerWritePolicy[key as keyof OwnerWritePolicyReceipt])
    &&a.ownerRoutePin?.owner_route===b.ownerRoutePin.owner_route&&a.ownerRoutePin?.owner_route_identity===b.ownerRoutePin.owner_route_identity
}

function privateSeed(value: unknown): DisposableOrdinarySeed | null {
  if (!validDisposableTarget(value)) return null
  const x = value as unknown as Record<string, unknown>
  const keys = ['connectionId','grantRevision','projectId','projectVersion','identityDigest','promptDigest',
    'chatId','taskId','clientMessageId','workspacePath','createdMs','archived']
  if (Object.keys(x).length !== keys.length || !keys.every(key=>Object.prototype.hasOwnProperty.call(x,key))
    || !positive(x.createdMs) || typeof x.archived!=='boolean') return null
  return {...value, createdMs:x.createdMs, archived:x.archived}
}
/** Fingerprint the complete persisted chat state while the mutation lock is held. */
export function nativeChatRevision(chat: ChatRecord): string {
  return createHash('sha256').update(JSON.stringify(chat), 'utf8').digest('hex')
}

/** Parsing a forgiving legacy ChatRecord must not turn malformed extra turns
 * or metadata into a supposedly untouched seed after a restart. */
function signedChatDigest(chat:ChatRecord):string {
  return createHash('sha256').update(JSON.stringify([chat.id,chat.workspacePath,chat.title.slice(0,MAX_TITLE_CHARS),chat.createdMs,chat.updatedMs,
    chat.taskIds,chat.messages.map(m=>[m.taskId,m.clientMessageId,m.prompt,m.atMs]),chat.archived===true,
    chat.session,chat.workbenchPresentation,chat.automationScheduleId??null,chat.automationRunId??null]),'utf8').digest('hex')
}
function exactSelectedSession(seed:SelectedSeedReservation, session:unknown):boolean {
  if(!session||typeof session!=='object'||Array.isArray(session))return false
  const actual=session as Record<string,unknown>,expected=selectedOrdinarySession(seed.settings)
  return Object.keys(actual).length===Object.keys(expected).length
    && Object.entries(expected).every(([key,value])=>actual[key]===value)
}
function exactSignedLineage(lineage:SignedOrdinaryLineage,chat:ChatRecord):boolean {
  const seed=lineage.seed,first=chat.messages[0]
  const selected='settings' in seed
  return chat.id===seed.chatId&&samePath(chat.workspacePath,seed.workspacePath)&&!chat.archived&&!chat.automationScheduleId&&!chat.automationRunId
    &&(selected?exactSelectedSession(seed,chat.session):onlyReadOnly(chat.session))&&defaultPresentation(chat.workbenchPresentation)&&!!first
    &&chat.createdMs===(selected?first.atMs:seed.createdMs)
    &&first.taskId===seed.taskId&&first.clientMessageId===seed.clientMessageId&&first.atMs===chat.createdMs
    &&createHash('sha256').update(first.prompt,'utf8').digest('hex')===seed.promptDigest
    &&chat.taskIds.length===chat.messages.length&&chat.taskIds.every((id,i)=>id===chat.messages[i]?.taskId)
    &&signedChatDigest(chat)===lineage.chatDigest
}
function exactRawDisposableChat(seed: DisposableOrdinarySeed, raw: unknown): boolean {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return false
  const x = raw as Record<string, unknown>
  const keys = ['id','workspacePath','title','createdMs','updatedMs','taskIds','messages','workbenchPresentation','session',...(seed.archived?['archived']:[])]
  if (Object.keys(x).length !== keys.length || !keys.every(key=>Object.prototype.hasOwnProperty.call(x,key))
    || x.id !== seed.chatId || x.workspacePath !== seed.workspacePath || x.createdMs !== seed.createdMs || x.updatedMs !== seed.createdMs
    || (x.archived===true)!==seed.archived
    || !Array.isArray(x.taskIds) || x.taskIds.length !== 1 || x.taskIds[0] !== seed.taskId
    || !Array.isArray(x.messages) || x.messages.length !== 1 || !onlyReadOnly(x.session) || !defaultPresentation(x.workbenchPresentation)) return false
  const row: unknown = x.messages[0]
  if (!row || typeof row !== 'object' || Array.isArray(row)) return false
  const message = row as Record<string, unknown>
  return Object.keys(message).length === 4 && message.taskId === seed.taskId && message.clientMessageId === seed.clientMessageId
    && message.atMs === seed.createdMs && typeof message.prompt === 'string' && message.prompt.length <= MAX_PROMPT_CHARS
    && createHash('sha256').update(message.prompt,'utf8').digest('hex') === seed.promptDigest
    && (x.title === titleFromPrompt(message.prompt) || x.title === titleFromPrompt(message.prompt).slice(0, MAX_TITLE_CHARS))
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
  readonly privateContextChatId?: string
}

function matchesChatWorkspace(chat: ChatRecord, workspacePath: string, privateContextChatId?: string): boolean {
  return samePath(chat.workspacePath, workspacePath) ||
    (privateContextChatId === chat.id && chat.workspacePath === null && privateNativeChatContextMatches(chat.id, workspacePath))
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
    acknowledge: () => Promise<OwnerAdmissionOutcome>,
    authority?: OrdinarySeedAuthority,
    selected?: SelectedOrdinaryReservation,
    selectedModeV2?: SelectedOrdinaryModeV2Reservation & {readonly operationId:string},
    ownerWritePolicy?: OwnerWritePolicyReceipt
  ): Promise<'admitted' | 'rejected' | 'unknown' | 'chat_capacity' | 'reservation_failed'> {
    const { chatId, taskId, clientMessageId, prompt } = seed
    const workspacePath = normalizeChatWorkspacePath(seed.workspacePath)
    const selectedTask = !!selected || !!selectedModeV2
    if (!workspacePath || (selectedTask ? !ownerId(chatId,'local-assistant-chat-') : !/^local-assistant-chat-[0-9a-f-]{36}$/.test(chatId))
      || taskId !== chatId.replace('local-assistant-chat-', selectedTask ? 'local-assistant-task-selected-' : 'local-assistant-task-')
      || clientMessageId !== chatId.replace('local-assistant-chat-', selectedTask ? 'local-assistant-message-selected-' : 'local-assistant-message-')
      || !prompt.trim() || prompt.length > MAX_PROMPT_CHARS || prompt.includes('\0')) return 'reservation_failed'
    if (selected && selectedModeV2) return 'reservation_failed'
    const selectedMarker = selected && authority
      ? privateSelectedSeed({...authority,chatId,taskId,clientMessageId,workspacePath,...selected}) : null
    if (selected && !selectedMarker) return 'reservation_failed'
    const selectedModeV2Marker = selectedModeV2 && authority
      ? privateSelectedModeV2Seed({...authority,chatId,taskId,clientMessageId,workspacePath,...selectedModeV2,...(ownerWritePolicy ? {ownerWritePolicy} : {})}) : null
    if (selectedModeV2 && (!selectedModeV2Marker || (selectedModeV2.settings.permission_mode === 'full') !== !!ownerWritePolicy)) return 'reservation_failed'
    return this.mutate(async () => {
      const doc=await this.read()
      const current=doc.chats
      if(doc.disposableDeletionTombstones?.some(t=>t.chatId===chatId||t.taskId===taskId||t.clientMessageId===clientMessageId))return 'reservation_failed'
      if (current.some(chat => chat.id === chatId || chat.taskIds.includes(taskId)
        || chat.messages.some(message => message.taskId === taskId || message.clientMessageId === clientMessageId))) return 'reservation_failed'
      if (current.filter(chat => chat.id !== PERSONAL_CHAT_ID && samePath(chat.workspacePath, workspacePath)).length >= MAX_CHATS_PER_WORKSPACE) return 'chat_capacity'
      const atMs = this.now()
      const chat: ChatRecord = {
        id: chatId, workspacePath, title: titleFromPrompt(prompt), createdMs: atMs, updatedMs: atMs,
        taskIds: [taskId], messages: [{ taskId, clientMessageId, prompt, atMs }],
        workbenchPresentation: DEFAULT_WORKBENCH, session: selectedModeV2Marker ? selectedOrdinaryModeV2Session(selectedModeV2Marker.settings)
          : selectedMarker ? selectedOrdinarySession(selectedMarker.settings) : { permissionMode: 'read_only' }
      }
      if (selectedMarker && !exactSelectedSeed(selectedMarker,chat)) return 'reservation_failed'
      if (selectedModeV2Marker && !exactSelectedModeV2Seed(selectedModeV2Marker,chat)) return 'reservation_failed'
      await this.write({ chats: [chat, ...current] }, [], undefined, undefined, undefined, selectedMarker ?? undefined, selectedModeV2Marker ?? undefined)
      let outcome: 'admitted' | 'rejected' | 'unknown'
      try {
        const ack=await acknowledge()
        outcome=typeof ack==='string'?ack:ack.outcome
        if(selectedModeV2Marker?.settings.permission_mode==='full'&&outcome==='admitted') {
          if(typeof ack==='string')return 'unknown'
          const confirmed=privateSelectedModeV2Seed({...selectedModeV2Marker,ownerRoutePin:ack.ownerRoutePin})
          if(!confirmed?.ownerRoutePin)return 'unknown'
          // Pin only after an exact acknowledged owner admission, still under the chat mutation queue.
          try {await this.write({chats:[chat,...current]},[],undefined,undefined,undefined,undefined,confirmed)}
          catch {return 'unknown'}
        }
      } catch { outcome = 'unknown' }
      if (outcome === 'rejected') await this.write({ chats: current })
      if (outcome === 'admitted' && authority && !selectedMarker) {
        const disposable = {...authority, chatId, taskId, clientMessageId, workspacePath, createdMs:atMs, archived:false}
        if (privateSeed(disposable) && exactDisposableChat(disposable,chat)) {
          // Admission is already durable in Core. A failed marker write must
          // not manufacture a rejection or delete the admitted chat. Missing
          // marker simply makes future lifecycle operations unavailable.
          try { await this.write({chats:[chat,...current]}, [], disposable) } catch { /* fail closed */ }
        }
      }
      return outcome
    })
  }

  /** Main-private; callers must hold exact Core lifecycle authorization
   * and renderer readiness before any mutation. Local proof alone is not
   * consent or evidence of terminal/inactive execution. The marker and chat
   * archived bit change in the same atomic document replacement.
   * Reconciliation uses read-only disk observation after this queue drains. */
  async withDisposableOrdinarySeed<T>(
    target: DisposableOrdinarySeedTarget,
    inspect: (state: OrdinaryChatLifecycleState) => Promise<T>,
    observationOnly = false
  ): Promise<T | null> {
    if (!validDisposableTarget(target)) return null
    return this.mutate(async()=>{
      await this.writeQueue
      // Drain any in-flight initial load before a fresh reconciliation read;
      // an older cached-load promise must not overwrite the observed disk state.
      const loaded=await this.read()
      const document=observationOnly ? await this.readFromDisk() : loaded
      if (observationOnly) this.cached=document
      const matches=document.disposableOrdinarySeeds?.filter(seed=>sameDisposableTarget(seed,target))??[]
      const chats=document.chats.filter(chat=>chat.id===target.chatId)
      if (matches.length!==1 || chats.length!==1 || !exactDisposableChat(matches[0]!,chats[0]!)) return null
      // An unexpected collision in another chat is not an untouched seed.
      if (document.chats.some(chat=>chat.id!==target.chatId && (chat.taskIds.includes(target.taskId)
        || chat.messages.some(message=>message.taskId===target.taskId || message.clientMessageId===target.clientMessageId)))) return null
      const seed=matches[0]!, current=chats[0]!
      let live=true, applied=false
      let pendingWrite:Promise<boolean|void>|undefined
      const setArchived=(archived:boolean):Promise<boolean>=>{
        // An escaped callback or a repeated mutation is never legal.
        if (!live || applied || observationOnly || typeof archived!=='boolean') return Promise.reject(new ChatStoreError('write-failed','Lifecycle mutation unavailable.'))
        applied=true
        if(archived===seed.archived) return Promise.resolve(archived)
        const next:ChatRecord=archived ? {...current,archived:true} : (()=>{const {archived:_omitted,...rest}=current;return rest})()
        pendingWrite=(async()=>{
          await this.write({chats:document.chats.map(chat=>chat.id===target.chatId?next:chat)},[],{...seed,archived})
          const persisted=this.cached?.disposableOrdinarySeeds?.find(item=>sameDisposableTarget(item,seed))
          if (!persisted||persisted.archived!==archived) throw new ChatStoreError('write-failed','Lifecycle marker unavailable after write.')
          return archived
        })()
        // The queue remains held even if a future trusted caller neglects to
        // await its own mutation; no unhandled rejection is left behind.
        void pendingWrite.catch(()=>undefined)
        return pendingWrite as Promise<boolean>
      }
      const deleteFromList=(operationId:string,generation:string):Promise<void>=>{
        if(!live||applied||observationOnly||!OWNER_UUID.test(operationId)||!OWNER_UUID.test(generation)||document.disposableDeletionTombstones?.some(t=>t.operationId===operationId)||(document.disposableDeletionTombstones?.length??0)>=MAX_DELETION_TOMBSTONES) return Promise.reject(new ChatStoreError('write-failed','Lifecycle deletion unavailable.'))
        applied=true
        const tombstone={...seed,operationId,deletionGeneration:generation}
        const write=this.write({chats:document.chats.filter(chat=>chat.id!==seed.chatId)},[seed.chatId],undefined,tombstone)
        pendingWrite=write
        void write.catch(()=>undefined)
        return write
      }
      try { return await inspect({archived:seed.archived,taskIds:current.taskIds,setArchived,deleteFromList}) }
      finally {live=false;if(pendingWrite)await pendingWrite}
    })
  }

  /** Main-private archive path for a previously existing, exact project chat.
   * Legacy/special reservations and automation chats remain on their own guarded paths. */
  async withExistingOrdinaryChat<T>(target:DisposableOrdinarySeedTarget,
    inspect:(state:OrdinaryChatLifecycleState)=>Promise<T>,observationOnly=false):Promise<T|null>{
    if(!validOrdinaryTarget(target,false))return null
    return this.mutate(async()=>{
      await this.writeQueue
      const loaded=await this.read()
      const document=observationOnly?await this.readFromDisk():loaded
      if(observationOnly)this.cached=document
      const rows=document.chats.filter(chat=>chat.id===target.chatId)
      const chat=rows[0]
      if(rows.length!==1||!chat||!matchesChatWorkspace(chat,target.workspacePath)||chat.automationRunId||chat.automationScheduleId
        ||document.disposableOrdinarySeeds?.some(seed=>seed.chatId===target.chatId)
        ||document.disposableDeletionTombstones?.some(seed=>seed.chatId===target.chatId)
        ||document.signedOrdinaryLineages?.some(lineage=>lineage.seed.chatId===target.chatId)
        ||document.selectedOrdinaryReservations?.some(seed=>seed.chatId===target.chatId)
        ||document.selectedOrdinaryModeV2Reservations?.some(seed=>seed.chatId===target.chatId)
        ||document.chats.some(other=>other.id!==target.chatId&&(other.taskIds.includes(target.taskId)
          ||other.messages.some(message=>message.taskId===target.taskId||message.clientMessageId===target.clientMessageId))))return null
      let live=true,applied=false,pendingWrite:Promise<boolean|void>|undefined
      const setArchived=(archived:boolean):Promise<boolean>=>{
        if(!live||applied||observationOnly||typeof archived!=='boolean')return Promise.reject(new ChatStoreError('write-failed','Lifecycle mutation unavailable.'))
        applied=true
        if(archived===(chat.archived===true))return Promise.resolve(archived)
        const next:ChatRecord=archived?{...chat,archived:true}:(()=>{const {archived:_omitted,...rest}=chat;return rest})()
        pendingWrite=(async()=>{await this.write({chats:document.chats.map(row=>row.id===target.chatId?next:row)});return archived})()
        void pendingWrite.catch(()=>undefined)
        return pendingWrite as Promise<boolean>
      }
      try{return await inspect({archived:chat.archived===true,taskIds:chat.taskIds,setArchived,
        deleteFromList:()=>Promise.reject(new ChatStoreError('write-failed','Lifecycle deletion unavailable.'))})}
      finally{live=false;if(pendingWrite)await pendingWrite}
    })
  }

  /** Read-only exact historical delete proof after queue drain. No replay. */
  async withDisposableDeletionObservation<T>(target:DisposableOrdinarySeedTarget,operationId:string,observe:()=>Promise<T>):Promise<T|null>{
    if(!validDisposableTarget(target)||!OWNER_UUID.test(operationId))return null
    return this.mutate(async()=>{
      await this.writeQueue
      await this.read()
      const doc=await this.readFromDisk()
      this.cached=doc
      const matches=doc.disposableDeletionTombstones?.filter(t=>t.operationId===operationId&&sameDisposableTarget(t,target))??[]
      if(matches.length!==1||doc.chats.some(c=>c.id===target.chatId||c.taskIds.includes(target.taskId)||c.messages.some(m=>m.taskId===target.taskId||m.clientMessageId===target.clientMessageId)))return null
      return observe()
    })
  }

  /** For historical owner reconciliation when the exact marker/project is no
   * longer available. This proves only that local mutation/write queues are
   * drained; the caller must report unavailable, not a historical outcome. */
  async withOrdinaryMutationDrain<T>(inspect:()=>Promise<T>):Promise<T> {
    return this.mutate(async()=>{await this.writeQueue;return inspect()})
  }

  /** For exact renderer-owned apparent starts/recovery/goal requests. A
   * disposable marker is durably retired before dispatch, including rejected
   * or uncertain starts; no late append can restore it. No marker may be
   * granted by any renderer command. */
  async withOrdinaryManualMutation<T>(ids: readonly string[], dispatch: () => T): Promise<T> {
    return this.mutate(async()=>{
      const document=await this.read()
      if (document.disposableDeletionTombstones?.some(seed=>ids.includes(seed.chatId))||document.disposableOrdinarySeeds?.some(seed=>ids.includes(seed.chatId)&&seed.archived)) {
        // The user can explicitly unarchive through the normal owner UI;
        // never launch or resume from an archived disposable conversation.
        throw new ChatStoreError('write-failed','Archived ordinary chat.')
      }
      if (document.disposableOrdinarySeeds?.some(seed=>ids.includes(seed.chatId))||document.signedOrdinaryLineages?.some(l=>ids.includes(l.seed.chatId))
        || document.selectedOrdinaryReservations?.some(seed=>ids.includes(seed.chatId))
        || document.selectedOrdinaryModeV2Reservations?.some(seed=>ids.includes(seed.chatId))) {
        await this.write({chats:document.chats},ids)
      }
      return dispatch()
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

  /** Main-private authority snapshot for owner effect reconciliation. The
   * public ChatRecord never carries this grant or policy receipt. */
  async ownerEffectAuthorities(): Promise<readonly OwnerEffectAuthority[]> {
    const document=await this.read()
    return (document.selectedOrdinaryModeV2Reservations??[])
      .filter((seed):seed is OwnerEffectAuthority=>seed.settings.permission_mode==='full'&&!!seed.ownerWritePolicy&&!!seed.ownerRoutePin
        && document.chats.filter(chat=>exactSelectedModeV2Seed(seed,chat)).length===1)
  }

  async ownerEffectReceipts():Promise<readonly OwnerEffectReceipt[]> {
    const document=await this.read()
    return document.ownerEffectReceipts??[]
  }

  async rememberOwnerEffectReceipt(receipt:OwnerEffectReceipt):Promise<boolean> {
    const parsed=privateOwnerEffectReceipt(receipt)
    if(!parsed)return false
    return await this.mutate(async()=>{
      const document=await this.read()
      const marker=document.selectedOrdinaryModeV2Reservations?.find(seed=>seed.chatId===parsed.chatId)
      const chat=document.chats.find(row=>row.id===parsed.chatId)
      if(!marker||!chat||!exactSelectedModeV2Seed(marker,chat)||!sameOwnerEffectAuthority(marker,parsed))return false
      const rows=document.ownerEffectReceipts??[]
      const existing=rows.find(row=>row.effectId===parsed.effectId)
      if(existing)return existing.requestDigest===parsed.requestDigest&&sameOwnerEffectAuthority(existing,parsed)
      if(rows.length>=256)return false
      await this.write({...document,ownerEffectReceipts:[...rows,parsed]})
      const persisted=this.cached?.ownerEffectReceipts?.find(row=>row.effectId===parsed.effectId)
      return !!persisted&&persisted.requestDigest===parsed.requestDigest&&sameOwnerEffectAuthority(persisted,parsed)
    })
  }

  async forgetOwnerEffectReceipt(effectId:string):Promise<void> {
    await this.mutate(async()=>{
      const document=await this.read()
      await this.write({...document,ownerEffectReceipts:(document.ownerEffectReceipts??[]).filter(row=>row.effectId!==effectId)})
    })
  }

  /** Owner FIFO submission stores the same message identity before native enqueue.
   * Keep the chat mutation lock until the exact durable queue receipt is known. */
  async withQueuedOrdinaryMessage<T>(seed: DelegatedChatSeed & {nativeExecution?:'antigravity_native_v1'}, acknowledge: (chat:ChatRecord, isCurrent:()=>Promise<boolean>) => Promise<{value:T; rejected:boolean}>): Promise<T | null> {
    const {chatId,taskId,clientMessageId,prompt}=seed
    const text=prompt.trim().slice(0,MAX_PROMPT_CHARS)
    if(!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(chatId)||!text||!taskId||!clientMessageId||ownerOrdinaryChatIds(chatId,taskId,clientMessageId).length>0)return null
    return this.mutate(async()=>{
      const current=(await this.read()).chats
      const chat=current.find(item=>item.id===chatId)
      if(!chat||chat.archived||chat.automationRunId||(seed.nativeExecution&&chat.automationScheduleId)||!matchesChatWorkspace(chat,seed.workspacePath,seed.privateContextChatId))return null
      const message=chat.messages.find(item=>item.taskId===taskId||item.clientMessageId===clientMessageId)
      if(message&&(message.taskId!==taskId||message.clientMessageId!==clientMessageId||message.prompt!==text||message.nativeExecution!==seed.nativeExecution))return null
      if(current.some(item=>item.id!==chatId&&(item.taskIds.includes(taskId)||item.messages.some(m=>m.clientMessageId===clientMessageId))))return null
      let savedChat=chat
      if(!message){
        if(chat.messages.length>=MAX_MESSAGES_PER_CHAT)return null // never evict a pending message
        const atMs=this.now()
        const next:ChatRecord={...chat,title:chat.messages.length===0?titleFromPrompt(text):chat.title,
          updatedMs:atMs,taskIds:[...chat.taskIds,taskId],messages:[...chat.messages,{taskId,clientMessageId,prompt:text,atMs,...(seed.nativeExecution?{nativeExecution:seed.nativeExecution}:{})}]}
        await this.write({chats:current.map(item=>item.id===chatId?next:item)})
        savedChat=next
      }
      const revision=seed.nativeExecution?nativeChatRevision(savedChat):null
      const isCurrent=async()=>{
        const matches=(await this.read()).chats.filter(item=>item.id===chatId)
        const currentChat=matches[0]
        return revision!==null&&matches.length===1&&!!currentChat&&!currentChat.archived&&!currentChat.automationRunId&&!currentChat.automationScheduleId
          &&matchesChatWorkspace(currentChat,seed.workspacePath,seed.privateContextChatId)&&nativeChatRevision(currentChat)===revision
      }
      const result=await acknowledge(savedChat,isCurrent)
      if(result.rejected&&!message)await this.write({chats:current})
      return result.value
    })
  }

  /** Signed FIFO reservation. Main alone appends the exact signed turn, after
   * matching original admission lineage and configuration, under one queue.
   * A lost reply keeps the seed and permits exact replay only. */
  async withSignedQueueAdmission<T>(input:{connectionId:string;grantRevision:number;projectId:string;projectVersion:number;identityDigest:string;chatId:string;originTaskId:string;taskId:string;clientMessageId:string;workspacePath:string;goal:string;promptDigest:string;expectedModel?:string},validate:(chat:ChatRecord)=>Promise<boolean>,ack:()=>Promise<T>):Promise<T|null>{
    const suffix=input.chatId.slice('local-assistant-chat-'.length),prefix='local-assistant-task-followup-'+suffix+'-'
    const selected=input.originTaskId==='local-assistant-task-selected-'+suffix
    if(selected!==(input.expectedModel!==undefined))return null
    if(!ownerId(input.chatId,'local-assistant-chat-')||!input.taskId.startsWith(prefix)||!OWNER_UUID.test(input.taskId.slice(prefix.length))
      ||input.clientMessageId!==input.taskId.replace('local-assistant-task-','local-assistant-message-')||(input.originTaskId!=='local-assistant-task-'+suffix&&!selected)
      ||!input.goal.trim()||input.goal.length>MAX_PROMPT_CHARS||input.goal.includes('\0')||createHash('sha256').update(input.goal,'utf8').digest('hex')!==input.promptDigest)return null
    return this.mutate(async()=>{
      const doc=await this.read(),rows=doc.chats.filter(c=>c.id===input.chatId)
      if(rows.length!==1)return null
      const chat=rows[0]!,old=doc.signedOrdinaryLineages?.find(l=>l.seed.chatId===chat.id)
      const marker=selected ? doc.selectedOrdinaryReservations?.find(l=>l.chatId===chat.id)
        : doc.disposableOrdinarySeeds?.find(l=>l.chatId===chat.id)
      const seed=old?.seed??marker
      if(!seed||('settings' in seed)!==selected
        ||('settings' in seed&&seed.settings.model!==input.expectedModel)
        ||seed.connectionId!==input.connectionId||seed.grantRevision!==input.grantRevision||seed.projectId!==input.projectId
        ||seed.projectVersion!==input.projectVersion||seed.identityDigest!==input.identityDigest||seed.taskId!==input.originTaskId||!samePath(seed.workspacePath,input.workspacePath)
        ||(old?!exactSignedLineage(old,chat):!marker||('settings' in marker
          ? !exactSelectedSeed(marker,chat)||!defaultPresentation(chat.workbenchPresentation)||chat.updatedMs!==chat.createdMs||chat.messages[0]?.atMs!==chat.createdMs
          : !exactDisposableChat(marker,chat)))||chat.archived)return null
      const prior=chat.messages.filter(m=>m.taskId===input.taskId||m.clientMessageId===input.clientMessageId)
      if(prior.length>1||prior.length===1&&(prior[0]!.taskId!==input.taskId||prior[0]!.clientMessageId!==input.clientMessageId||prior[0]!.prompt!==input.goal))return null
      if(doc.chats.some(c=>c.id!==chat.id&&(c.taskIds.includes(input.taskId)||c.messages.some(m=>m.clientMessageId===input.clientMessageId))))return null
      if(!await validate(chat))return null
      if(prior.length===0){
        if(chat.messages.length>=MAX_MESSAGES_PER_CHAT)return null
        const atMs=this.now(),next:ChatRecord={...chat,updatedMs:atMs,taskIds:[...chat.taskIds,input.taskId],messages:[...chat.messages,{taskId:input.taskId,clientMessageId:input.clientMessageId,prompt:input.goal,atMs}]}
        await this.write({chats:doc.chats.map(c=>c.id===chat.id?next:c)},[chat.id],undefined,undefined,{seed,chatDigest:signedChatDigest(next)})
      }
      return ack()
    })
  }

  /** Owner-dequeue reservation. No prompt or permission is mutated here. */
  async withOrdinaryQueueAdmission<T>(chatId:string,taskId:string,clientMessageId:string,workspacePath:string,reserve:(chat:ChatRecord)=>Promise<T>,privateContextChatId?:string):Promise<T|null>{
    if(!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(chatId)||ownerOrdinaryChatIds(chatId,taskId,clientMessageId).length>0)return null
    return this.mutate(async()=>{
      const chat=(await this.read()).chats.find(item=>item.id===chatId)
      if(!chat||chat.archived||chat.automationRunId||!matchesChatWorkspace(chat,workspacePath,privateContextChatId)||
         !chat.messages.some(message=>message.taskId===taskId&&message.clientMessageId===clientMessageId))return null
      return reserve(chat)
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
      const key=clientMessageId?.slice(0,128)||taskId
      const previous=chat.messages.find(message=>message.taskId===taskId||message.clientMessageId===key)
      if(previous)return previous.taskId===taskId&&previous.clientMessageId===key&&previous.prompt===text?chat:null
      const message: ChatMessage = {
        taskId,
        clientMessageId: key,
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
      await this.write({ chats: current.map((item) => (item.id === chatId ? next : item)) }, [chatId])
      return next
    })
  }

  /** Creates a per-run journal or adds one task-scoped turn to its shared journal. */
  async createAutomationChat(
    workspacePath: string | null,
    scheduleId: string,
    runId: string,
    prompt: string,
    chatMode: AutomationChatMode = 'new_per_run'
  ): Promise<ChatRecord | null> {
    const normalized = normalizeChatWorkspacePath(workspacePath)
    const text = prompt.trim().slice(0, MAX_PROMPT_CHARS)
    if (normalized === undefined || normalized === null || scheduleId.trim().length === 0 || runId.trim().length === 0 || text.length === 0
      || (chatMode !== 'new_per_run' && chatMode !== 'shared')) return null
    return this.mutate(async () => {
      const current = (await this.read()).chats
      // A schedule ID is already bound to its project; a different run ID
      // cannot use the same schedule to materialize a chat in another project.
      if (current.some((chat) => chat.automationScheduleId === scheduleId && !samePath(chat.workspacePath, normalized))) return null
      const runOwner = current.find((chat) => chat.automationRunId === runId || chat.messages.some((message) => message.taskId === runId))
      if (runOwner) {
        if (!sameAutomationBinding(runOwner, normalized, scheduleId, chatMode)) return null
        const message = runOwner.messages.find((item) => item.taskId === runId)
        if (!message?.automationPromptPending) return runOwner
        const next: ChatRecord = {
          ...runOwner,
          ...(runOwner.messages.length === 1 ? { title: `Автозадача · ${titleFromPrompt(text)}` } : {}),
          updatedMs: this.now(),
          messages: runOwner.messages.map((item) => {
            if (item.taskId !== runId) return item
            const { automationPromptPending, ...rest } = item
            return automationPromptPending ? { ...rest, prompt: text } : item
          })
        }
        await this.write({ chats: current.map((item) => item.id === runOwner.id ? next : item) }, [runOwner.id])
        return next
      }
      const existing = chatMode === 'shared'
        ? current.find((chat) => chat.automationScheduleId === scheduleId && samePath(chat.workspacePath, normalized)
          && (chat.automationChatMode ?? 'new_per_run') === 'shared')
        : undefined
      if (existing) {
        if (existing.messages.length >= MAX_MESSAGES_PER_CHAT) return null
        const stamp = this.now()
        const message: ChatMessage = { taskId: runId, clientMessageId: runId, prompt: text, atMs: stamp }
        const next: ChatRecord = {
          ...existing,
          updatedMs: stamp,
          taskIds: [...new Set([...existing.taskIds, runId])].slice(-MAX_MESSAGES_PER_CHAT),
          messages: [...existing.messages, message].slice(-MAX_MESSAGES_PER_CHAT)
        }
        await this.write({ chats: current.map((item) => item.id === existing.id ? next : item) }, [existing.id])
        return next
      }
      const id = automationChatId(normalized, scheduleId, runId, chatMode)
      if (current.some((chat) => chat.id === id)) return null
      const stamp = this.now()
      const chat: ChatRecord = {
        id,
        workspacePath: normalized,
        title: `Автозадача · ${titleFromPrompt(text)}`,
        createdMs: stamp,
        updatedMs: stamp,
        taskIds: [runId],
        messages: [{ taskId: runId, clientMessageId: runId, prompt: text, atMs: stamp }],
        workbenchPresentation: DEFAULT_WORKBENCH,
        automationScheduleId: scheduleId,
        automationRunId: runId,
        automationChatMode: chatMode
      }
      await this.write({ chats: [chat, ...current] })
      return chat
    })
  }

  /** Atomically persists the first terminal result against its exact task and scope. */
  async completeAutomationChat(
    workspacePath: string | null,
    scheduleId: string,
    runId: string,
    chatMode: AutomationChatMode,
    outcome: 'succeeded' | 'failed' | 'cancelled' | 'blocked',
    errorCode?: string,
    prompt?: string
  ): Promise<ChatRecord | null> {
    const normalized = normalizeChatWorkspacePath(workspacePath)
    if (scheduleId.trim().length === 0 || runId.trim().length === 0 || normalized === undefined || normalized === null
      || (chatMode !== 'new_per_run' && chatMode !== 'shared')) return null
    const authoritativePrompt = typeof prompt === 'string' ? prompt.trim().slice(0, MAX_PROMPT_CHARS) : ''
    const placeholder = authoritativePrompt || `Запуск расписания ${scheduleId}`
    const safeError = typeof errorCode === 'string' && /^[A-Za-z0-9._-]{1,128}$/.test(errorCode) ? errorCode : ''
    const terminal: NonNullable<ChatMessage['automationOutcome']> = { outcome, ...(safeError ? { errorCode: safeError } : {}) }
    return this.mutate(async () => {
      const current = (await this.read()).chats
      if (current.some((item) => item.automationScheduleId === scheduleId && !samePath(item.workspacePath, normalized))) return null
      const runOwner = current.find((item) => item.automationRunId === runId || item.messages.some((message) => message.taskId === runId))
      if (runOwner && !sameAutomationBinding(runOwner, normalized, scheduleId, chatMode)) return null
      let chat = runOwner
      if (!chat && chatMode === 'shared') {
        chat = current.find((item) => item.automationScheduleId === scheduleId && samePath(item.workspacePath, normalized)
          && (item.automationChatMode ?? 'new_per_run') === 'shared')
      }
      if (!chat) {
        const id = automationChatId(normalized, scheduleId, runId, chatMode)
        if (current.some((item) => item.id === id)) return null
        const stamp = this.now()
        const prompt = placeholder
        chat = {
          id,
          workspacePath: normalized,
          title: `Автозадача · ${titleFromPrompt(prompt)}`,
          createdMs: stamp,
          updatedMs: stamp,
          taskIds: [runId],
          messages: [{ taskId: runId, clientMessageId: runId, prompt, atMs: stamp, ...(!authoritativePrompt ? { automationPromptPending: true } : {}) }],
          workbenchPresentation: DEFAULT_WORKBENCH,
          automationScheduleId: scheduleId,
          automationRunId: runId,
          automationChatMode: chatMode
        }
      }
      const existingMessage = chat.messages.find((message) => message.taskId === runId)
      if (existingMessage?.automationOutcome) return chat
      if (!existingMessage && chat.messages.length >= MAX_MESSAGES_PER_CHAT) return null
      const stamp = this.now()
      const message: ChatMessage = existingMessage
        ? { ...existingMessage, automationOutcome: terminal }
        : { taskId: runId, clientMessageId: runId, prompt: placeholder, atMs: stamp, automationOutcome: terminal, ...(!authoritativePrompt ? { automationPromptPending: true } : {}) }
      const messages = existingMessage
        ? chat.messages.map((item) => item.taskId === runId ? message : item)
        : [...chat.messages, message].slice(-MAX_MESSAGES_PER_CHAT)
      const next: ChatRecord = {
        ...chat,
        updatedMs: stamp,
        taskIds: [...new Set([...chat.taskIds, runId])].slice(-MAX_MESSAGES_PER_CHAT),
        messages
      }
      const chats = current.some((item) => item.id === chat!.id)
        ? current.map((item) => item.id === chat!.id ? next : item)
        : [next, ...current]
      await this.write({ chats }, [chat.id])
      return next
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
      await this.write({ chats: current.map((chat) => (chat.id === chatId ? next : chat)) }, [chatId])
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
      await this.write({ chats: current.map((chat) => (chat.id === chatId ? next : chat)) }, [chatId])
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
      // Presentation has its own sidecar. Retire a marker in the primary
      // document before changing UI metadata; a sidecar failure cannot leave
      // a previously touched chat eligible after restart.
      if ((await this.read()).disposableOrdinarySeeds?.some(seed=>seed.chatId===chatId)||(await this.read()).signedOrdinaryLineages?.some(l=>l.seed.chatId===chatId)) {
        await this.write({chats:current},[chatId])
      }
      await this.writeWorkbenchPresentations(chats)
      this.cached = {...this.cached, chats}
      return presentation
    })
  }

  async saveSessionSettings(chatId: string, value: ChatSessionSettings): Promise<ChatRecord | null> {
    return this.mutate(async () => {
      const document = await this.read()
      // Owner admitted chats derive access from the private Core receipt. A
      // renderer session write would otherwise retire that receipt and forge
      // the public permission label.
      if (ownerOrdinaryChatIds(chatId).length > 0
        || document.selectedOrdinaryReservations?.some(seed=>seed.chatId===chatId)
        || document.selectedOrdinaryModeV2Reservations?.some(seed=>seed.chatId===chatId)) return null
      const current = document.chats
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
      await this.write({ chats }, [chatId])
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
    const merged = workbenchPresentations ? chats.map(chat=>({...chat,
      workbenchPresentation:workbenchPresentations[chat.id]??chat.workbenchPresentation})) : chats
    const parsedDocument = parsed as Record<string, unknown>
    const rawSeeds = parsedDocument.version === STORE_VERSION && Array.isArray(parsedDocument.disposableOrdinarySeeds)
      && parsedDocument.disposableOrdinarySeeds.length <= list.length ? parsedDocument.disposableOrdinarySeeds : []
    const seeds: DisposableOrdinarySeed[] = []
    const seen = new Set<string>()
    const duplicates = new Set<string>()
    for (const item of rawSeeds) {
      const markerId=item && typeof item==='object'?(item as Record<string,unknown>).chatId:null
      if (typeof markerId==='string') {
        if (seen.has(markerId)) {duplicates.add(markerId);continue}
        seen.add(markerId)
      }
      const seed=privateSeed(item)
      if (!seed) continue
      const rows=merged.filter(chat=>chat.id===seed.chatId)
      const rawRows=list.filter((row:unknown)=>typeof row==='object'&&row!==null&&(row as Record<string,unknown>).id===seed.chatId)
      if (rows.length!==1 || rawRows.length!==1 || !exactDisposableChat(seed,rows[0]!) || !exactRawDisposableChat(seed,rawRows[0])) continue
      seeds.push(seed)
    }
    const valid=seeds.filter(seed=>!duplicates.has(seed.chatId))
    const tombstones:DisposableDeletionTombstone[]=[]
    const rawTombstones=parsedDocument.version===STORE_VERSION&&Array.isArray(parsedDocument.disposableDeletionTombstones)&&parsedDocument.disposableDeletionTombstones.length<=MAX_DELETION_TOMBSTONES?parsedDocument.disposableDeletionTombstones:[]
    for(const raw of rawTombstones){
      if(!raw||typeof raw!=='object'||Array.isArray(raw))continue
      const {operationId,deletionGeneration,...other}=raw as Record<string,unknown>
      const seed=privateSeed(other)
      if(!seed||typeof operationId!=='string'||!OWNER_UUID.test(operationId)||typeof deletionGeneration!=='string'||!OWNER_UUID.test(deletionGeneration)||list.some((row:unknown)=>row&&typeof row==='object'&&(row as Record<string,unknown>).id===seed.chatId))continue
      tombstones.push({...seed,operationId,deletionGeneration})
    }
    const unique=tombstones.filter(t=>tombstones.filter(other=>other.chatId===t.chatId||other.operationId===t.operationId).length===1)
    const lineages:SignedOrdinaryLineage[]=[]
    const rawLineages=parsedDocument.version===STORE_VERSION&&Array.isArray(parsedDocument.signedOrdinaryLineages)&&parsedDocument.signedOrdinaryLineages.length<=list.length?parsedDocument.signedOrdinaryLineages:[]
    for(const entry of rawLineages){
      if(!entry||typeof entry!=='object'||Array.isArray(entry)||Object.keys(entry).length!==2)continue
      const seed=privateSelectedSeed(entry.seed)??privateSeed(entry.seed),digest=entry.chatDigest
      if(!seed||typeof digest!=='string'||!OWNER_DIGEST.test(digest))continue
      const l={seed,chatDigest:digest},rows=merged.filter(c=>c.id===seed.chatId)
      const rawRows=list.filter((row:unknown)=>row&&typeof row==='object'&&(row as Record<string,unknown>).id===seed.chatId)
      const raw=rawRows[0] as Record<string,unknown>|undefined
      if(rows.length===1&&rawRows.length===1&&raw&&Object.keys(raw).length===9
        &&Array.isArray(raw.messages)&&raw.messages.length===rows[0]!.messages.length
        &&raw.messages.every((m:unknown,i:number)=>m&&typeof m==='object'&&Object.keys(m).length===4&&
          (m as Record<string,unknown>).taskId===rows[0]!.messages[i]?.taskId&&(m as Record<string,unknown>).clientMessageId===rows[0]!.messages[i]?.clientMessageId
          &&(m as Record<string,unknown>).prompt===rows[0]!.messages[i]?.prompt&&(m as Record<string,unknown>).atMs===rows[0]!.messages[i]?.atMs)
        &&Array.isArray(raw.taskIds)&&raw.taskIds.length===rows[0]!.taskIds.length&&raw.taskIds.every((id:unknown,i:number)=>id===rows[0]!.taskIds[i])
        &&('settings' in seed?exactSelectedSession(seed,raw.session):onlyReadOnly(raw.session))
        &&defaultPresentation(raw.workbenchPresentation)&&exactSignedLineage(l,rows[0]!))lineages.push(l)
    }
    const uniqueLineages=lineages.filter(l=>lineages.filter(other=>other.seed.chatId===l.seed.chatId).length===1)
    const rawSelected = parsedDocument.version === STORE_VERSION && Array.isArray(parsedDocument.selectedOrdinaryReservations)
      && parsedDocument.selectedOrdinaryReservations.length <= list.length ? parsedDocument.selectedOrdinaryReservations : []
    const selectedRows = rawSelected.map(privateSelectedSeed).filter((seed):seed is SelectedSeedReservation => seed !== null)
    const selected = selectedRows.filter(seed => selectedRows.filter(other => other.chatId === seed.chatId).length === 1
      && merged.filter(chat => exactSelectedSeed(seed,chat)).length === 1)
    const rawModeV2 = parsedDocument.version === STORE_VERSION && Array.isArray(parsedDocument.selectedOrdinaryModeV2Reservations)
      && parsedDocument.selectedOrdinaryModeV2Reservations.length <= list.length ? parsedDocument.selectedOrdinaryModeV2Reservations : []
    const modeV2Rows = rawModeV2.map(privateSelectedModeV2Seed).filter((seed):seed is SelectedModeV2SeedReservation => seed !== null)
    const modeV2 = modeV2Rows.filter(seed => modeV2Rows.filter(other => other.chatId === seed.chatId).length === 1
      && merged.filter(chat => exactSelectedModeV2Seed(seed,chat)).length === 1)
    const rawEffectReceipts=parsedDocument.version===STORE_VERSION&&Array.isArray(parsedDocument.ownerEffectReceipts)
      &&parsedDocument.ownerEffectReceipts.length<=256?parsedDocument.ownerEffectReceipts:[]
    const effectRows=rawEffectReceipts.map(privateOwnerEffectReceipt).filter((item):item is OwnerEffectReceipt=>item!==null)
    const ownerEffectReceipts=effectRows.filter(item=>effectRows.filter(other=>other.effectId===item.effectId).length===1)
    return {chats:merged,...(selected.length?{selectedOrdinaryReservations:selected}:{}),...(modeV2.length?{selectedOrdinaryModeV2Reservations:modeV2}:{}),
      ...(ownerEffectReceipts.length?{ownerEffectReceipts}:{}),
      ...(uniqueLineages.length?{signedOrdinaryLineages:uniqueLineages}:{}),...(valid.length?{disposableOrdinarySeeds:valid}:{}),...(unique.length?{disposableDeletionTombstones:unique}:{})}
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

  private write(document: StoredDocument, retired: readonly string[] = [], added?: DisposableOrdinarySeed, deleted?:DisposableDeletionTombstone,
    lineage?:SignedOrdinaryLineage, selected?:SelectedSeedReservation, selectedModeV2?:SelectedModeV2SeedReservation): Promise<void> {
    // Publish the new snapshot only after the atomic replacement succeeds.
    // A rejected write must not make an unsaved mutation visible to later reads.
    const operation = this.writeQueue.then(async () => {
      const old=this.cached?.disposableOrdinarySeeds??[]
      const candidates=[...old.filter(seed=>!retired.includes(seed.chatId)&&seed.chatId!==added?.chatId),...(added?[added]:[])]
      const valid=candidates.filter(seed=>{
        const matches=document.chats.filter(chat=>chat.id===seed.chatId)
        return matches.length===1 && exactDisposableChat(seed,matches[0]!)
      })
      const tombstones=[...(this.cached?.disposableDeletionTombstones??[]),...(deleted?[deleted]:[])]
      const lineages=[...(this.cached?.signedOrdinaryLineages??[]).filter(l=>!retired.includes(l.seed.chatId)&&l.seed.chatId!==lineage?.seed.chatId),...(lineage?[lineage]:[])].filter(l=>document.chats.filter(c=>exactSignedLineage(l,c)).length===1)
      const selectedReservations=[...(this.cached?.selectedOrdinaryReservations??[]).filter(seed=>!retired.includes(seed.chatId)&&seed.chatId!==selected?.chatId),
        ...(selected?[selected]:[])].filter(seed=>document.chats.filter(chat=>exactSelectedSeed(seed,chat)).length===1)
      const selectedModeV2Reservations=[...(this.cached?.selectedOrdinaryModeV2Reservations??[]).filter(seed=>!retired.includes(seed.chatId)&&seed.chatId!==selectedModeV2?.chatId),
        ...(selectedModeV2?[selectedModeV2]:[])].filter(seed=>document.chats.filter(chat=>exactSelectedModeV2Seed(seed,chat)).length===1)
      const ownerEffectReceipts=document.ownerEffectReceipts??this.cached?.ownerEffectReceipts??[]
      const normalized:StoredDocument={chats:document.chats,...(selectedReservations.length?{selectedOrdinaryReservations:selectedReservations}:{}),
        ...(selectedModeV2Reservations.length?{selectedOrdinaryModeV2Reservations:selectedModeV2Reservations}:{}),
        ...(ownerEffectReceipts.length?{ownerEffectReceipts}:{}),...(lineages.length?{signedOrdinaryLineages:lineages}:{}),
        ...(valid.length?{disposableOrdinarySeeds:valid}:{}),...(tombstones.length?{disposableDeletionTombstones:tombstones}:{})}
      await this.writeOnce(normalized)
      this.cached = normalized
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
    ...(chat.automationRunId ? { automationRunId: chat.automationRunId } : {}),
    ...(chat.automationChatMode ? { automationChatMode: chat.automationChatMode } : {})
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
    const rawOutcome = message['automationOutcome']
    const outcomeRecord = typeof rawOutcome === 'object' && rawOutcome !== null && !Array.isArray(rawOutcome)
      ? rawOutcome as Record<string, unknown>
      : null
    const automationOutcome = outcomeRecord &&
      (outcomeRecord['outcome'] === 'succeeded' || outcomeRecord['outcome'] === 'failed' ||
        outcomeRecord['outcome'] === 'cancelled' || outcomeRecord['outcome'] === 'blocked')
      ? {
        outcome: outcomeRecord['outcome'],
        ...(typeof outcomeRecord['errorCode'] === 'string' && /^[A-Za-z0-9._-]{1,128}$/.test(outcomeRecord['errorCode'])
          ? { errorCode: outcomeRecord['errorCode'] }
          : {})
      } as ChatMessage['automationOutcome']
      : undefined
    messages.push({
      taskId,
      clientMessageId:
        typeof message['clientMessageId'] === 'string' && message['clientMessageId'].length > 0
          ? message['clientMessageId'].slice(0, 128)
          : taskId,
      prompt: prompt.slice(0, MAX_PROMPT_CHARS),
      atMs: numeric(message['atMs']),
      ...(message['nativeExecution']==='antigravity_native_v1'?{nativeExecution:'antigravity_native_v1' as const}:{}),
      ...(automationOutcome ? { automationOutcome } : {}),
      ...(automationOutcome && message['automationPromptPending'] === true ? { automationPromptPending: true } : {})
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
    ...(typeof record['automationRunId'] === 'string' ? { automationRunId: record['automationRunId'].slice(0, 256) } : {}),
    ...(record['automationChatMode'] === 'new_per_run' || record['automationChatMode'] === 'shared'
      ? { automationChatMode: record['automationChatMode'] }
      : {})
  }
}

function normalizeSessionSettings(value: ChatSessionSettings): ChatSessionSettings | undefined {
  return parseSessionSettings(value)
}

function parseSessionSettings(value: unknown): ChatSessionSettings | undefined {
  if (typeof value !== 'object' || value === null) return undefined
  const record = value as Record<string, unknown>
  const provider =
    typeof record['provider'] === 'string' && (record['provider'] === 'codex_cli' || (PROVIDER_KINDS as readonly string[]).includes(record['provider']))
      ? (record['provider'] as ChatProviderMode)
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

function sameAutomationBinding(chat: ChatRecord, workspacePath: string | null, scheduleId: string, mode: AutomationChatMode): boolean {
  return chat.automationScheduleId === scheduleId && samePath(chat.workspacePath, workspacePath)
    && (chat.automationChatMode ?? 'new_per_run') === mode
}

function automationChatId(workspacePath: string | null, scheduleId: string, runId: string, mode: AutomationChatMode): string {
  if (mode === 'new_per_run') return `automation:${runId}`
  const digest = createHash('sha256').update(`${scheduleId}\0${workspacePath ?? ''}`, 'utf8').digest('hex').slice(0, 24)
  return `automation:shared:${digest}`
}
