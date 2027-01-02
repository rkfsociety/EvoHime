import { EvaCompanion, evaMood } from './EvaCompanion'
import type { ThemeStyle } from './appearance'
import { formatTime, translate, useAppLocale } from './i18n'
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'

import { HIVE_SYSTEM_CHAT_ID, PROVIDER_PROFILE_IDS, type ChatIsolationMode, type ChatMessage, type ChatProviderMode, type ChatRecord, type ChatSessionSettings, type ChatThinkingLevel, type ConnectionState, type ConversationEventProjection, type CoreEvent, type PermissionMode, type ProviderProfileId } from '@shared/api'

import { useShellApi } from './shell-api'
import { ModelPicker } from './ModelPicker'
import { nativePilotPayload, nativePilotSupported, nativePrivateChatContextSupported } from './native-pilot'
import { ThinkingEffortPicker } from './ThinkingEffortPicker'
import { HomeScreen, HomeSuggestions } from './HomeScreen'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '@shared/personal-chat'
import { delegationDraft, PersonalProjectDelegationDialog } from './PersonalProjectDelegationDialog'
import { ActivityLine } from './ActivityLine'
import { AgentExecutionDetails } from './AgentExecutionDetails'
import { buildTranscript } from './transcript'
import { TypewriterMarkdown } from './TypewriterMarkdown'
import './chat-work-progress.css'
import { RecoveryBanner } from './RecoveryBanner'
import { PermissionModePicker } from './PermissionModePicker'
import { IsolationModePicker } from './IsolationModePicker'
import { RoutingStatus } from './RoutingStatus'
import { ChatProviderPicker, chatProviderOptionKey, parseChatProviderOptionKey } from './ChatProviderPicker'
import { useProviderState } from './provider-state'
import { PROVIDER_PROFILE_LABELS } from './provider-labels'
import { LiteRouterChatQuota } from './LiteRouterAccount'
import { PinnedGoalBar } from './PinnedGoalBar'
import { HumanChatQuestions } from './HumanWorkItemsPanel'
import { UiIcon } from './UiIcon'
import './chat-history-navigation.css'
import './chat-hydration.css'
import { collectResolvedApprovalIds } from './approval-state'
import {
  addOptimisticMessage,
  applyInitialConversationHistory,
  applyConversationEvents,
  conversationEvents,
  conversationEventsToCoreEvents,
  createConversationProjection,
  markOptimisticFailed,
  markOptimisticRetry,
  prependConversationEvents,
  resumeAtRetainedBoundary,
  type OptimisticConversationMessage,
  type ConversationProjectionState
} from './conversation-projection'

const CONNECTED_STATES: readonly ConnectionState[] = ['connected', 'replaying', 'resyncing']
const MAX_RENDERED_ITEMS = 80
const TIMELINE_WINDOW_OVERSCAN = 16
const TIMELINE_ITEM_HEIGHT_ESTIMATE_PX = 72
const TIMELINE_BOTTOM_THRESHOLD_PX = 48
const MAX_COMPOSER_HEIGHT_PX = 200
/** Mirrors the shell/Core limit for one staged attachment. */
const MAX_COMPOSER_ATTACHMENT_BYTES = 64 * 1024 * 1024
const CHAT_PROVIDER_STORAGE_KEY = 'evohime.chat-provider-mode'
const CHAT_THINKING_STORAGE_KEY = 'evohime.chat-thinking-level'
const ORDINARY_QUEUE_CAPABILITY = 'ordinary_chat_turn_queue'
const QUEUE_UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
type QueueStatus = 'queued' | 'paused' | 'confirming' | 'unconfirmed' | 'unavailable'
type QueueReceipt = 'queued' | 'dispatch_unknown' | 'dispatched' | 'settled'
type LocalQueueReceipt = QueueReceipt | 'unconfirmed' | 'rejected'
function definitiveQueueRejection(code: string): boolean {
  return ['invalid-payload','workspace-unavailable','not-connected','queue-full','protocol-error'].includes(code)
}

/** A durable queue entry is not an executing task. Only the exact later
 * acceptance/start or terminal event changes that turn's queue status. */
export function ordinaryQueueStatuses(events: readonly ConversationEventProjection[], receipts: ReadonlyMap<string, LocalQueueReceipt>): ReadonlyMap<string, QueueStatus> {
  const statuses = new Map<string, QueueStatus>()
  for (const [id, receipt] of receipts) statuses.set(id, receipt === 'queued' ? 'queued' : receipt === 'unconfirmed' ? 'unconfirmed' : receipt === 'rejected' ? 'unavailable' : 'confirming')
  for (const event of events) {
    if (!QUEUE_UUID.test(event.taskId)) continue
    const payload = event.payload as Record<string, unknown> | null
    if (event.kind === 'task_queued' && payload?.['state'] === 'queued') {
      if (!statuses.has(event.taskId) || statuses.get(event.taskId) === 'paused' || statuses.get(event.taskId) === 'unconfirmed') statuses.set(event.taskId, 'queued')
    } else if (event.kind === 'task_queue_paused' && payload?.['state'] === 'paused') {
      if (statuses.get(event.taskId) !== 'confirming') statuses.set(event.taskId, 'paused')
    } else if (event.kind === 'task_failed' && payload?.['state'] === 'queue_dispatch_unavailable') {
      statuses.set(event.taskId, 'unavailable')
    } else if (['user_message_accepted','task_started','assistant_message_started','task_completed','task_failed','task_stopped'].includes(event.kind)) {
      statuses.delete(event.taskId)
    }
  }
  return statuses
}
function queueReceipt(value: unknown): QueueReceipt | null {
  const result = value as Record<string, unknown> | null
  if (result?.['accepted'] !== true || result['queued'] !== true) return null
  const state = result['queueState']
  return state === 'queued' || state === 'dispatch_unknown' || state === 'dispatched' || state === 'settled' ? state : null
}
function ordinaryQueueChat(chat: ChatRecord | null, chatId: string | null, workspace: string | null): boolean {
  return !!chat && chatId !== null && QUEUE_UUID.test(chatId) && chat.id === chatId && workspace !== null
    && chat.workspacePath !== null && chat.workspacePath.toLowerCase() === workspace.toLowerCase()
    && !chat.archived && !chat.automationScheduleId && !chat.automationRunId
}

function loadChatThinkingLevel(): ChatThinkingLevel {
  const stored = window.localStorage.getItem(CHAT_THINKING_STORAGE_KEY)
  return stored === 'off' || stored === 'low' || stored === 'medium' || stored === 'high'
    || stored === 'xhigh' || stored === 'max' || stored === 'auto' ? stored : 'auto'
}

function chatIsolationStorageKey(workspace: string): string {
  return `evohime.chat-isolation-mode.${workspace.toLowerCase()}`
}

function loadChatIsolationMode(workspace: string | null): ChatIsolationMode {
  return workspace !== null && window.localStorage.getItem(chatIsolationStorageKey(workspace)) === 'isolated_worktree'
    ? 'isolated_worktree'
    : 'shared_workspace'
}
const attachmentPreviewCache = new Map<string, string>()

type SignedTurnPhase = 'queued' | 'paused' | 'admitted' | 'running' | 'terminal' | 'unavailable'
interface SignedChatTurnState {
  readonly activeTaskId: string | null
  readonly pendingTaskId: string | null
  readonly queue: ReadonlyMap<string, QueueStatus>
  readonly hasTerminal: boolean
}

function signedSeedTask(chatId: string | null): string | null {
  if (!chatId?.startsWith('local-assistant-chat-')) return null
  const suffix = chatId.slice('local-assistant-chat-'.length)
  return QUEUE_UUID.test(suffix) ? 'local-assistant-task-' + suffix : null
}
function belongsToSignedChat(chatId: string, taskId: string): boolean {
  const seed = signedSeedTask(chatId)
  if (seed === null) return false
  if (taskId === seed || taskId === seed.replace('local-assistant-task-','local-assistant-task-selected-')) return true
  const prefix = 'local-assistant-task-followup-' + chatId.slice('local-assistant-chat-'.length) + '-'
  return taskId.startsWith(prefix) && QUEUE_UUID.test(taskId.slice(prefix.length))
}

/** Select an executing signed turn only from that conversation's exact durable
 * lifecycle, not from another runtime event or the last message's task id.
 * Selected seeds use a distinct exact id; only legacy seeds can use the older Core fallback. */
export function signedChatTurnState(chatId: string | null, log: ConversationProjectionState | null, events: readonly CoreEvent[]): SignedChatTurnState {
  const turns = new Map<string, SignedTurnPhase>()
  const queue = new Map<string, QueueStatus>()
  const seed = signedSeedTask(chatId)
  if (chatId === null || seed === null) return {activeTaskId:null,pendingTaskId:null,queue,hasTerminal:false}
  if (log?.conversationId === chatId) for (const event of conversationEvents(log)) {
    if (event.conversationId !== chatId || event.persistenceClass !== 'durable' || !belongsToSignedChat(chatId,event.taskId)) continue
    const payload = event.payload as Record<string, unknown> | null
    const previous = turns.get(event.taskId)
    if (previous === 'terminal' || previous === 'unavailable') continue
    if (event.kind === 'task_queued' && payload?.['state'] === 'queued') turns.set(event.taskId,'queued')
    else if (event.kind === 'task_queue_paused' && payload?.['state'] === 'paused') turns.set(event.taskId,'paused')
    else if (event.kind === 'user_message_accepted' && previous !== 'running') turns.set(event.taskId,'admitted')
    else if (event.kind === 'task_started') turns.set(event.taskId,'running')
    else if (event.kind === 'task_failed' && payload?.['state'] === 'queue_dispatch_unavailable') turns.set(event.taskId,'unavailable')
    else if (['task_completed','task_failed','task_stopped'].includes(event.kind)) turns.set(event.taskId,'terminal')
  }
  // Legacy Core may not yet have hydrated the durable seed lifecycle. Only
  // the exact original seed is eligible for this fallback; never a followup.
  if (!turns.has(seed) && !turns.has(seed.replace('local-assistant-task-','local-assistant-task-selected-')) && ![...turns.entries()].some(([id,phase]) => id !== seed && phase === 'running')) {
    const seedEvents = events.filter(event => event.taskId === seed)
    if (seedEvents.some(event => ['task.completed','task.failed','task.stopped'].includes(event.eventType))) turns.set(seed,'terminal')
    else if (seedEvents.some(event => event.eventType === 'task.started')) turns.set(seed,'running')
  }
  const active = [...turns].filter(([,phase])=>phase === 'running')
  let pendingTaskId: string | null = null
  for (const [id, phase] of turns) {
    if (phase === 'queued' || phase === 'paused' || phase === 'admitted') {
      queue.set(id, phase === 'admitted' ? 'confirming' : phase)
      pendingTaskId ??= id
    } else if (phase === 'unavailable') queue.set(id,'unavailable')
  }
  // Multiple executing turns violate the FIFO contract. Do not select one
  // arbitrarily or expose a stop control for an unproven active turn.
  return {activeTaskId: active.length === 1 ? active[0]![0] : null, pendingTaskId, queue,
    hasTerminal: [...turns.values()].some(phase => phase === 'terminal' || phase === 'unavailable')}
}

interface AssistantModelBinding {
  readonly model: string
  readonly provider: string | null
  readonly providerMetadata: boolean
  readonly phase: 'request' | 'response'
}

const ASSISTANT_PROVIDER_KIND_LABELS: Readonly<Record<string, string>> = {
  literouter: 'LiteRouter', openai_responses: 'OpenAI Responses', ollama: 'Ollama', codex_cli: 'Codex CLI'
}
function assistantModelLabel(model: string): string {
  return model === 'qwen/qwen4-35b' ? 'Qwen 4 35B' : model
}

function resolvedAssistantModel(
  taskId: string | null, chatId: string | null, log: ConversationProjectionState | null, events: readonly CoreEvent[]
): AssistantModelBinding | null {
  if (taskId === null || chatId === null || !belongsToSignedChat(chatId, taskId)) return null
  const safeIdentifier = (value: unknown): string | null =>
    typeof value === 'string' && /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$/.test(value)
      && !value.includes('://') && !/^(?:sk-|key-|token-)/i.test(value) ? value : null
  const parse = (payload: unknown): AssistantModelBinding | null => {
    if (!payload || typeof payload !== 'object' || Array.isArray(payload)) return null
    const record = payload as Record<string, unknown>
    const phase = record.phase === 'request' || record.phase === 'codex_step' ? 'request'
      : record.phase === 'response' || record.phase === 'codex_step_result' ? 'response' : null
    if (phase === null) return null
    const model = safeIdentifier(record.model)
    if (model === null) return null
    // A trace's route changes meaning between request (transport kind) and
    // response (internal gateway route ID). Neither is a vendor display label.
    // New Core sends separate secret-free provider/profile metadata.
    const profile = PROVIDER_PROFILE_IDS.find(item => item === record.provider_profile_id)
    const kind = safeIdentifier(record.provider_kind)
    const provider = profile ? PROVIDER_PROFILE_LABELS[profile]
      : kind && Object.prototype.hasOwnProperty.call(ASSISTANT_PROVIDER_KIND_LABELS, kind) ? ASSISTANT_PROVIDER_KIND_LABELS[kind]! : null
    return { model, provider, providerMetadata: profile !== undefined || kind !== null, phase }
  }
  const bindings: AssistantModelBinding[] = []
  // Prefer the current Core epoch's exact-task trace. The event buffer is
  // newest first; ignore old epochs and unrelated tasks.
  const runtime = events.filter(event => event.taskId === taskId && event.eventType === 'model.trace')
  const current = runtime[0]
  if (current) for (const event of runtime) {
    if (event.coreInstanceId !== current.coreInstanceId || event.sessionEpoch !== current.sessionEpoch) continue
    try {
      const payload = JSON.parse(event.payload) as Record<string, unknown>
      const binding = parse(payload.ModelTrace ?? payload)
      if (binding) bindings.push(binding)
    } catch { /* Invalid metadata is not a resolved binding. */ }
  }
  if (log?.conversationId === chatId) for (const event of [...conversationEvents(log)].reverse()) {
    if (event.conversationId !== chatId || event.taskId !== taskId || event.kind !== 'model_trace') continue
    const binding = parse(event.payload)
    if (binding) bindings.push(binding)
  }
  // An intermediate request must not replace the last successful response.
  // With older Core, model-only evidence remains useful without inventing a
  // provider label from an internal route.
  const latest = bindings.find(binding => binding.phase === 'response') ?? bindings[0]
  if (!latest) return null
  if (latest.providerMetadata) return latest
  const sameModel = bindings.find(binding => binding.phase === latest.phase && binding.model === latest.model && binding.providerMetadata)
  return sameModel ?? latest
}

function retainAssistantModel(previous: AssistantModelBinding | null, next: AssistantModelBinding | null): AssistantModelBinding | null {
  if (!next) return previous
  if (previous?.phase === 'response' && next.phase === 'request') return previous
  if (previous?.model === next.model && previous.providerMetadata && !next.providerMetadata) return { ...next, provider:previous.provider, providerMetadata:true }
  return next
}


/**
 * Storage key for the model remembered for one composer route.
 *
 * The vendor profile belongs to the key: DeepSeek, Rout and OpenAI share the
 * OpenAI-compatible transport but never the same model ids.
 */
function chatModelStorageKey(provider: ChatProviderMode, profileId?: ProviderProfileId | null): string {
  return `evohime.chat-model.${chatProviderOptionKey(provider, profileId)}`
}

interface ComposerAttachment {
  readonly name: string
  readonly relativePath: string
  readonly previewUrl?: string
}

type AgentEntry = Extract<ReturnType<typeof buildTranscript>['entries'][number], { kind: 'agent' }>

type TimelineItemDescriptor =
  | { readonly key: string; readonly kind: 'progress'; readonly entries: readonly AgentEntry[]; readonly taskId: string }
  | { readonly key: string; readonly kind: 'user'; readonly message: ChatMessage; readonly delivery: OptimisticConversationMessage | null; readonly queueStatus: QueueStatus | null; readonly hasJournal: boolean }
  | {
      readonly key: string
      readonly kind: 'transcript'
      readonly entry: ReturnType<typeof buildTranscript>['entries'][number]
      readonly keySuffix: string
      readonly taskId?: string | undefined

    }

interface TaskEventIndexCache {
  readonly scope: string
  readonly events: readonly CoreEvent[]
  readonly byTask: ReadonlyMap<string, readonly CoreEvent[]>
}

function updateTaskEventIndex(
  events: readonly CoreEvent[],
  scope: string,
  previous: TaskEventIndexCache | null
): TaskEventIndexCache {
  if (previous?.scope === scope) {
    if (previous.events === events) return previous

    const appendOlderStart = previous.events.length
    if (
      previous.events.length > 0
      && events.length > appendOlderStart
      && events[0] === previous.events[0]
      && events[appendOlderStart - 1] === previous.events[appendOlderStart - 1]
    ) {
      const byTask = new Map(previous.byTask)
      const addedByTask = new Map<string, CoreEvent[]>()
      for (const event of events.slice(appendOlderStart)) {
        const added = addedByTask.get(event.taskId)
        if (added) added.push(event)
        else addedByTask.set(event.taskId, [event])
      }
      for (const [taskId, added] of addedByTask) {
        byTask.set(taskId, [...(byTask.get(taskId) ?? []), ...added])
      }
      return { scope, events, byTask }
    }

    const previousHead = previous.events[0]
    const newEventsEnd = previousHead ? events.findIndex((event) => event === previousHead) : -1
    if (newEventsEnd > 0) {
      const retainedPreviousCount = Math.min(previous.events.length, events.length - newEventsEnd)
      const retainedPreviousTail = previous.events[retainedPreviousCount - 1]
      if (retainedPreviousTail && events.at(-1) === retainedPreviousTail) {
        const byTask = new Map(previous.byTask)
        const droppedByTask = new Map<string, Set<CoreEvent>>()
        for (const event of previous.events.slice(retainedPreviousCount)) {
          const dropped = droppedByTask.get(event.taskId)
          if (dropped) dropped.add(event)
          else droppedByTask.set(event.taskId, new Set([event]))
        }
        for (const [taskId, dropped] of droppedByTask) {
          const retained = (byTask.get(taskId) ?? []).filter((event) => !dropped.has(event))
          if (retained.length > 0) byTask.set(taskId, retained)
          else byTask.delete(taskId)
        }

        const addedByTask = new Map<string, CoreEvent[]>()
        for (let index = newEventsEnd - 1; index >= 0; index -= 1) {
          const event = events[index]
          if (!event) continue
          const added = addedByTask.get(event.taskId)
          if (added) added.unshift(event)
          else addedByTask.set(event.taskId, [event])
        }
        for (const [taskId, added] of addedByTask) {
          byTask.set(taskId, [...added, ...(byTask.get(taskId) ?? [])])
        }
        return { scope, events, byTask }
      }
    }
  }

  const byTask = new Map<string, CoreEvent[]>()
  for (const event of events) {
    const grouped = byTask.get(event.taskId)
    if (grouped) grouped.push(event)
    else byTask.set(event.taskId, [event])
  }
  return { scope, events, byTask }
}

function buildCoreEventKey(event: CoreEvent): string | null {
  if (!Number.isSafeInteger(event.sequenceId) || event.sequenceId <= 0) return null
  return `${event.coreInstanceId ?? 'legacy'}:${event.sessionEpoch ?? 0}:${event.sequenceId}:${event.taskId}:${event.eventType}`
}

export interface TaskTimelineProps {
  readonly connection: ConnectionState
  readonly companionAppearance?: ThemeStyle
  /** True once Core has been connected at least once in this shell session. */
  readonly everConnected?: boolean
  readonly events: readonly CoreEvent[]
  /**
   * Workspace owned by the shell. It arrives as a prop rather than being read
   * once on mount, so picking a folder in the sidebar unlocks the composer
   * immediately.
   */
  readonly workspace: string | null
  /** Open conversation; null means the user has not picked one yet. */
  readonly chatId: string | null
  /** Told when a prompt changed a chat, so the sidebar reloads its list. */
  readonly onChatTouched: () => void
  /** A chat created from the composer becomes the open one. */
  readonly onChatOpened: (chatId: string) => void
  readonly onDelegatedChatOpened?: (chatId: string, workspacePath: string) => void
  readonly onReportError?: (taskId: string) => void
  readonly onContextSelection?: (selection: {chatId:string|null; workspace:string|null; model:string|null}) => void
  /** A presentation-only guard: never exposes the actual composer draft. */
  readonly onUiNavigationSafetyChange?: (safety: { readonly chatId: string | null; readonly workspace: string | null; readonly safe: boolean; readonly draftBusy: boolean }) => void
  readonly identityName: string | null
  readonly pendingApprovals?: number
  readonly onOpenApprovals?: () => void
  readonly chatRevision: number
  readonly resolvedApprovalIds?: readonly string[]
  readonly onApprovalResolved?: (approvalId: string) => void
}

export function TaskTimeline({
  connection,
  companionAppearance,
  everConnected = true,
  events,
  workspace,
  chatId,
  onChatTouched,
  onChatOpened,
  onDelegatedChatOpened,
  onContextSelection,
  onUiNavigationSafetyChange,
  onReportError,
  identityName,
  chatRevision,
  pendingApprovals = 0,
  onOpenApprovals,
  resolvedApprovalIds = [],
  onApprovalResolved
}: TaskTimelineProps): React.JSX.Element {
  const api = useShellApi()
  const locale = useAppLocale()
  const [chat, setChat] = useState<ChatRecord | null>(null)
  const chatScope = JSON.stringify([workspace, chatId])
  const activeChatScope = useRef(chatScope)
  const chatScopeGeneration = useRef(0)
  const [chatOpenError, setChatOpenError] = useState<string | null>(null)
  const [chatOpenRetry, setChatOpenRetry] = useState(0)
  const [delegationSource, setDelegationSource] = useState<{taskId:string;objective:string}|null>(null)
  useEffect(() => { setDelegationSource(null) }, [chatId])
  const [prompt, setPrompt] = useState('')
  const [attachments, setAttachments] = useState<readonly ComposerAttachment[]>([])
  const [sentAttachments, setSentAttachments] = useState<readonly ComposerAttachment[]>([])
  const [previewRevision, setPreviewRevision] = useState(0)
  const [stagingAttachments, setStagingAttachments] = useState(false)
  const [webSearchEnabled, setWebSearchEnabled] = useState(false)
  const [goalMode, setGoalMode] = useState(false)
  const drafts = useRef(new Map<string, { prompt: string; attachments: readonly ComposerAttachment[]; goalMode: boolean; webSearchEnabled: boolean }>())
  const draftSnapshot = useRef({ prompt, attachments, goalMode, webSearchEnabled })
  useLayoutEffect(() => {
    if (activeChatScope.current === chatScope) draftSnapshot.current = { prompt, attachments, goalMode, webSearchEnabled }
  }, [chatScope, prompt, attachments, goalMode, webSearchEnabled])
  const [toolsMenuOpen, setToolsMenuOpen] = useState(false)
  const [composerNotice, setComposerNotice] = useState<string | null>(null)
  const [taskId, setTaskId] = useState<string | null>(null)
  const [startingTaskId, setStartingTaskId] = useState<string | null>(null)
  const [stopRequested, setStopRequested] = useState(false)
  const [sentPrompt, setSentPrompt] = useState<string | null>(null)
  const [sentPromptAtMs, setSentPromptAtMs] = useState<number | null>(null)
  const [commandError, setCommandError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [queueCapability, setQueueCapability] = useState(false)
  const [nativeCapability,setNativeCapability]=useState(false)
  const [nativePrivateContextCapability,setNativePrivateContextCapability]=useState(false)
  const [activeWorkspacePermission,setActiveWorkspacePermission]=useState<PermissionMode|null>(null)
  const [nativePilotScope,setNativePilotScope]=useState<string|null>(null)
  const nativePilotSelected=nativePilotScope===chatScope
  const nativeAttempts=useRef(new Set<string>())
  const [queueReceipts, setQueueReceipts] = useState<ReadonlyMap<string, LocalQueueReceipt>>(() => new Map())
  const queueAttempts = useRef(new Set<string>())
  const queueSubmitInFlight = useRef<symbol | null>(null)
  const [queueBusy, setQueueBusy] = useState(false)
  useEffect(() => {
    setQueueCapability(false)
    setNativeCapability(false)
    setNativePrivateContextCapability(false)
    setActiveWorkspacePermission(null)
    if (!api || connection !== 'connected') return
    let live = true
    const apply = (state: { connection?: unknown; capabilities?: unknown }) => {
      if(!live)return
      const caps=state?.connection==='connected'&&Array.isArray(state.capabilities)?state.capabilities:[]
      setQueueCapability(caps.includes(ORDINARY_QUEUE_CAPABILITY))
      setNativeCapability(nativePilotSupported(caps))
      setNativePrivateContextCapability(nativePrivateChatContextSupported(caps))
    }
    void api.invoke('shell.getState', {}).then(result => { if (result.ok) apply(result.value) }).catch(() => undefined)
    void api.invoke('workspace.list', {}).then(result => {
      if (live && result.ok) {
        const mode=result.value.permissionMode
        setActiveWorkspacePermission(mode==='full'||mode==='ask'||mode==='read_only'?mode:null)
      }
    }).catch(() => undefined)
    const unsubscribe = api.subscribe(event => { if (event.kind === 'state') apply(event.state) })
    return () => { live = false; unsubscribe() }
  }, [api, connection, workspace])
  const loadedNavigationChat = chatId === null || (chat !== null && chat.id === chatId
    && (chat.workspacePath === workspace || (chat.workspacePath !== null && workspace !== null
      && chat.workspacePath.toLowerCase() === workspace.toLowerCase())))
  const hasHiddenComposerDraft = [...drafts.current.values()].some((draft) =>
    draft.prompt.length > 0 || draft.attachments.length > 0 || draft.goalMode || draft.webSearchEnabled)
  const composerDraftBusy = prompt.length > 0 || attachments.length > 0 || goalMode || webSearchEnabled || hasHiddenComposerDraft
  const uiNavigationSafe = loadedNavigationChat && !composerDraftBusy
    && !stagingAttachments && !goalMode && !webSearchEnabled && !toolsMenuOpen && !busy && !queueBusy && startingTaskId === null
    && delegationSource === null && !nativePilotSelected
  useLayoutEffect(() => {
    onUiNavigationSafetyChange?.({ chatId, workspace, safe: uiNavigationSafe, draftBusy: composerDraftBusy })
  }, [chatId, workspace, uiNavigationSafe, composerDraftBusy, onUiNavigationSafetyChange])
  const { summary: providerSummary, apply: applyProviderSummary } = useProviderState()
  const [providerMode, setProviderMode] = useState<ChatProviderMode>(() => (
    parseChatProviderOptionKey(window.localStorage.getItem(CHAT_PROVIDER_STORAGE_KEY))?.provider ?? 'literouter'
  ))
  const [chatProfileId, setChatProfileId] = useState<ProviderProfileId | null>(() => (
    parseChatProviderOptionKey(window.localStorage.getItem(CHAT_PROVIDER_STORAGE_KEY))?.profileId ?? null
  ))
  const [chatModel, setChatModel] = useState(() => {
    const stored = window.localStorage.getItem(CHAT_PROVIDER_STORAGE_KEY)
    const initialKey = parseChatProviderOptionKey(stored)
    const initialProvider = initialKey?.provider ?? 'literouter'
    return window.localStorage.getItem(chatModelStorageKey(initialProvider, initialKey?.profileId)) ?? ''
  })
  const [chatIsolationMode, setChatIsolationMode] = useState<ChatIsolationMode>(() => loadChatIsolationMode(workspace))
  const [chatThinkingLevel, setChatThinkingLevel] = useState<ChatThinkingLevel>(loadChatThinkingLevel)
  const [copiedMessageId, setCopiedMessageId] = useState<string | null>(null)
  const [conversationLog, setConversationLog] = useState<ConversationProjectionState | null>(null)
  // A signed-owned test chat remains read-only. A terminal seed event is not
  // proof that no followup may be admitted or queued. Local ordinary work uses
  // an ordinary UUID chat, unless an authoritative native ownership retirement
  // protocol is explicitly provided in a later version.
  const assistantTaskLocked = chatId?.startsWith('local-assistant-chat-') === true
  const signedTurn = useMemo(() => signedChatTurnState(chatId, conversationLog, events), [chatId, conversationLog, events])
  const assistantTaskId = signedTurn.activeTaskId
  const assistantModelObservation = useMemo(() => assistantTaskLocked ? resolvedAssistantModel(assistantTaskId, chatId, conversationLog, events) : null, [assistantTaskLocked, assistantTaskId, chatId, conversationLog, events])
  const assistantModelCache = useRef<{ chatId: string | null; taskId: string | null; value: AssistantModelBinding | null }>({ chatId:null, taskId:null, value:null })
  const previousAssistantModel = assistantModelCache.current.chatId === chatId && assistantModelCache.current.taskId === assistantTaskId
    ? assistantModelCache.current.value : null
  const assistantModel = assistantTaskLocked && assistantTaskId !== null ? retainAssistantModel(previousAssistantModel, assistantModelObservation) : null
  assistantModelCache.current = { chatId, taskId:assistantTaskId, value:assistantModel }
  const [loadingOlderHistory, setLoadingOlderHistory] = useState(false)
  const promptRef = useRef<HTMLTextAreaElement | null>(null)
  const fileInputRef = useRef<HTMLInputElement | null>(null)
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const loadingOlderHistoryRef = useRef<symbol | null>(null)
  const pendingHistoryJumpRef = useRef<{ key: string; scope: string } | null>(null)
  const historyJumpScrollTopRef = useRef<number | null>(null)
  const [historyJumpRevision, setHistoryJumpRevision] = useState(0)
  const [timelineWindowStart, setTimelineWindowStart] = useState(0)
  const followLiveRef = useRef(true)
  const scrollSnapshots = useRef(new Map<string, { top: number; follow: boolean; start: number }>())
  const restoreScroll = useRef<{ top: number; follow: boolean; start: number } | null>(null)
  const previousTimelineRef = useRef<{ firstKey: string | null; length: number; scrollHeight: number }>({
    firstKey: null,
    length: 0,
    scrollHeight: 0
  })
  const entryTimes = useRef(new Map<string, number>())
  const transcriptCacheRef = useRef<{
    chatId: string | null
    tasks: Map<string, { signature: string; transcript: ReturnType<typeof buildTranscript> }>
  }>({ chatId, tasks: new Map() })
  const taskEventIndexRef = useRef<TaskEventIndexCache | null>(null)
  const cancelRequestedTaskId = useRef<string | null>(null)
  const eventCursorRef = useRef<{ firstKey: string | null; length: number }>({
    firstKey: null,
    length: 0
  })
  const subscriptionCursorRef = useRef<string | null>(null)
  const previousConnectionRef = useRef<ConnectionState>(connection)
  const conversationLogRef = useRef<ConversationProjectionState | null>(null)

  useEffect(() => {
    // Only apply persisted session fields when a real chat record is loaded.
    // Clearing chatModel while `chat` is transiently null (for example during
    // first-message chat creation or chat reload) caused ModelPicker to
    // overwrite the user's chosen model with the first model in the catalog.
    if (!chat) return
    if (chat.session?.provider) {
      setProviderMode(chat.session.provider)
      setChatProfileId(chat.session.provider === 'openai_compatible' ? (chat.session.profileId ?? null) : null)
    }
    if (chat.session?.model) {
      setChatModel(chat.session.model)
    }
    if (chat.session?.isolationMode) {
      setChatIsolationMode(chat.session.isolationMode)
    }
    if (chat.session?.reasoningEffort) {
      setChatThinkingLevel(chat.session.reasoningEffort)
    }
  }, [chat?.id, chat?.session?.isolationMode, chat?.session?.model, chat?.session?.profileId, chat?.session?.provider, chat?.session?.reasoningEffort])

  useEffect(() => {
    // The composer owns its model selection. A previous chat record may still
    // be in flight, so never associate its model with another chat.
    const loaded = chatId === null || chat?.id === chatId
    onContextSelection?.({chatId,workspace,model:loaded ? (assistantTaskLocked ? assistantModel?.model ?? null : chatModel.length > 0 ? chatModel : null) : null})
  }, [chatId, chat?.id, chatModel, workspace, onContextSelection, assistantTaskLocked, assistantModel?.model])

  const persistChatSession = useCallback(
    (patch: Partial<ChatSessionSettings>) => {
      const provider = patch.provider ?? providerMode
      const profileId = patch.provider === undefined
        ? chatProfileId
        : (patch.profileId ?? null)
      const nextSession: ChatSessionSettings = {
        provider,
        ...(provider === 'openai_compatible' && profileId ? { profileId } : {}),
        ...(chatModel.length > 0 ? { model: chatModel } : {}),
        ...(workspace !== null && chatIsolationMode ? { isolationMode: chatIsolationMode } : {}),
        ...(chatThinkingLevel ? { reasoningEffort: chatThinkingLevel } : {}),
        ...patch
      }
      if (!api || !chatId) return
      const generation = chatScopeGeneration.current
      void api.invoke('chat.saveSessionSettings', { chatId, session: nextSession }).then((outcome) => {
        if (chatScopeGeneration.current === generation && activeChatScope.current === JSON.stringify([workspace, chatId]) && outcome.ok && outcome.value?.id === chatId) setChat(outcome.value)
      })
    },
    [api, chatId, chatIsolationMode, chatModel, chatProfileId, chatThinkingLevel, providerMode, workspace]
  )

  // Mirrors the shell-side rule: only a route with a stored key becomes the
  // active API profile. The vendor profile is part of the question, because
  // three keys can share the OpenAI-compatible transport.
  const routeConfigured = useCallback(
    (mode: ChatProviderMode, profileId?: ProviderProfileId | null): boolean => {
      if (mode === 'codex_cli') return true
      if (mode === 'openai_compatible' && profileId) {
        const profile = providerSummary?.compatibleProfiles?.[profileId]
          ?? (providerSummary?.provider === 'openai_compatible' && providerSummary.profileId === profileId
            ? providerSummary.profiles.openai_compatible
            : undefined)
        return profile?.configured === true
      }
      return providerSummary?.profiles?.[mode]?.configured === true
    },
    [providerSummary]
  )

  const handleChatProviderChange = useCallback(
    (next: ChatProviderMode, nextProfileId?: ProviderProfileId) => {
      const profileId = next === 'openai_compatible' ? (nextProfileId ?? null) : null
      setProviderMode(next)
      setChatProfileId(profileId)
      window.localStorage.setItem(CHAT_PROVIDER_STORAGE_KEY, chatProviderOptionKey(next, profileId))
      const stored = next === 'codex_cli'
        ? null
        : window.localStorage.getItem(chatModelStorageKey(next, profileId))
      const profileModel = next === 'openai_compatible'
        ? (profileId ? providerSummary?.compatibleProfiles?.[profileId]?.model : undefined)
          ?? providerSummary?.profiles?.openai_compatible?.model
        : next !== 'codex_cli'
          ? providerSummary?.profiles?.[next]?.model
          : undefined
      const remembered = stored ?? profileModel ?? ''
      setChatModel(remembered)
      setComposerNotice(null)
      // The picker offers configured routes only, so this also handles a chat
      // restored from disk whose route lost its key in the meantime.
      if (next !== 'codex_cli' && api && routeConfigured(next, profileId)) {
        void api.invoke('provider.select', {
          provider: next,
          ...(profileId ? { profileId } : {})
        }).then((outcome) => {
          if (outcome.ok) applyProviderSummary(outcome.value.summary)
        })
      }
      persistChatSession({ provider: next, model: remembered, ...(profileId ? { profileId } : {}) })
    },
    [api, applyProviderSummary, persistChatSession, routeConfigured, providerSummary?.compatibleProfiles, providerSummary?.profiles]
  )

  const handleChatModelChange = useCallback(
    (nextModel: string) => {
      setChatModel(nextModel)
      if (nextModel.length > 0 && providerMode !== 'codex_cli') {
        window.localStorage.setItem(chatModelStorageKey(providerMode, chatProfileId), nextModel)
        if (api && routeConfigured(providerMode, chatProfileId)) {
          // Core persists the selection for its active route. A route still
          // waiting for a key has no active counterpart there.
          void api.invoke('core.selectModel', { model: nextModel })
        }
      }
      persistChatSession({ model: nextModel })
    },
    [api, chatProfileId, persistChatSession, providerMode, routeConfigured]
  )

  const handleChatIsolationChange = useCallback(
    (nextIsolation: ChatIsolationMode) => {
      setChatIsolationMode(nextIsolation)
      if (workspace !== null) window.localStorage.setItem(chatIsolationStorageKey(workspace), nextIsolation)
      persistChatSession({ isolationMode: nextIsolation })
    },
    [persistChatSession, workspace]
  )

  const handleChatThinkingChange = useCallback(
    (nextLevel: ChatThinkingLevel) => {
      setChatThinkingLevel(nextLevel)
      window.localStorage.setItem(CHAT_THINKING_STORAGE_KEY, nextLevel)
      persistChatSession({ reasoningEffort: nextLevel })
    },
    [persistChatSession]
  )

  const setConversationProjection = useCallback((updater: (current: ConversationProjectionState | null) => ConversationProjectionState | null) => {
    setConversationLog((current) => {
      const next = updater(current)
      conversationLogRef.current = next
      return next
    })
  }, [])

  useLayoutEffect(() => {
    // Restore only the exact destination's draft and view state before paint.
    if (activeChatScope.current !== chatScope) {
      drafts.current.set(activeChatScope.current, draftSnapshot.current)
      if (drafts.current.size > 64) drafts.current.delete(drafts.current.keys().next().value!)
      const draft = drafts.current.get(chatScope)
      setPrompt(draft?.prompt ?? '')
      setAttachments(draft?.attachments ?? [])
      setGoalMode(draft?.goalMode ?? false)
      setWebSearchEnabled(draft?.webSearchEnabled ?? false)
      restoreScroll.current = scrollSnapshots.current.get(chatScope) ?? null
      activeChatScope.current = chatScope
      chatScopeGeneration.current += 1
    }
    // Chat-local transient state must not leak into another conversation.
    // Without this reset an empty chat still rendered the previous prompt and
    // task because both were kept outside the persisted ChatRecord.
    setChat(current => current?.id === chatId ? current : null)
    setChatOpenError(null)
    setChatIsolationMode(loadChatIsolationMode(workspace))
    setSentAttachments([])
    setStagingAttachments(false)
    setBusy(false)
    setQueueReceipts(new Map())
    queueAttempts.current.clear()
    setNativePilotScope(null)
    queueSubmitInFlight.current = null
    setQueueBusy(false)
    setLoadingOlderHistory(false)
    loadingOlderHistoryRef.current = null
    setToolsMenuOpen(false)
    setComposerNotice(null)
    setTaskId(null)
    setStartingTaskId(null)
    setStopRequested(false)
    cancelRequestedTaskId.current = null
    setSentPrompt(null)
    setSentPromptAtMs(null)
    setCommandError(null)
    setTimelineWindowStart(restoreScroll.current?.start ?? 0)
    pendingHistoryJumpRef.current = null
    historyJumpScrollTopRef.current = null
    followLiveRef.current = restoreScroll.current?.follow ?? true
    previousTimelineRef.current = { firstKey: null, length: 0, scrollHeight: 0 }
    eventCursorRef.current.firstKey = null
    eventCursorRef.current.length = 0
    subscriptionCursorRef.current = null
    const nextConversationLog = chatId === null
      ? null
      : conversationLogRef.current?.conversationId === chatId
        ? conversationLogRef.current
        : createConversationProjection(chatId)
    conversationLogRef.current = nextConversationLog
    setConversationLog(nextConversationLog)

    if (!api || chatId === null) {
      return
    }

    let cancelled = false
    void api.invoke('chat.open', { chatId }).then((outcome) => {
      // A fast second click may complete before the first open request. Never
      // let an older response restore a previously selected chat.
      if (cancelled || activeChatScope.current !== chatScope) return
      if (outcome.ok && outcome.value?.id === chatId && (outcome.value.workspacePath === workspace || (outcome.value.workspacePath !== null && workspace !== null && outcome.value.workspacePath.toLowerCase() === workspace.toLowerCase()))) setChat(outcome.value)
      else setChatOpenError(outcome.ok ? 'Чат не найден в выбранном проекте.' : outcome.message)
    }).catch(() => {
      if (!cancelled && activeChatScope.current === chatScope) setChatOpenError('Не удалось открыть чат.')
    })
    void api.invoke('core.getConversationEvents', {
      conversationId: chatId,
      limit: 200
    })

    return () => {
      cancelled = true
    }
  }, [api, chatId, workspace, chatScope, chatOpenRetry])

  useEffect(() => {
    const previous = previousConnectionRef.current
    const resumed = !CONNECTED_STATES.includes(previous) && CONNECTED_STATES.includes(connection)
    previousConnectionRef.current = connection
    if (!resumed) return
    eventCursorRef.current.firstKey = null
    eventCursorRef.current.length = 0
    subscriptionCursorRef.current = null
  }, [connection])

  useEffect(() => {
    if (chatId === null) return

    const newEvents: CoreEvent[] = []
    const eventCursor = eventCursorRef.current
    const firstKey = events[0] ? buildCoreEventKey(events[0]) : null
    if (eventCursor.firstKey === null) {
      newEvents.push(...events)
    } else if (firstKey === eventCursor.firstKey && events.length > eventCursor.length) {
      // The test/replay path can append events while the live App prepends
      // them. Both paths have a stable old boundary, so only inspect the new
      // suffix here.
      newEvents.push(...events.slice(eventCursor.length))
    } else if (firstKey !== eventCursor.firstKey) {
      // App prepends new events. Stop at the first known boundary instead of
      // walking the retained global history.
      for (const event of events) {
        const key = buildCoreEventKey(event)
        if (key !== null && key === eventCursor.firstKey) {
          break
        }
        newEvents.push(event)
      }
      // The app retains only a bounded live window. If the old boundary fell
      // out of it, process that bounded window and rely on Core projection
      // sequence/idempotency checks for replay safety.
    }
    eventCursor.firstKey = firstKey
    eventCursor.length = events.length

    const pageEnvelopes: Array<{ event: CoreEvent; page: NonNullable<CoreEvent['conversationEventLog']> }> = []
    for (const event of newEvents) {
      const page = event.conversationEventLog
      if (page == null || page.conversationId !== chatId) continue
      pageEnvelopes.push({ event, page })
    }
    if (pageEnvelopes.length === 0) return

    const newest = pageEnvelopes[0]
    const cacheKey = newest
      ? `${newest.event.coreInstanceId ?? 'legacy'}:${newest.event.sessionEpoch ?? 0}:${newest.page.schemaVersion ?? 0}`
      : ''
    const pages = pageEnvelopes
      .filter(({ event, page }) => `${event.coreInstanceId ?? 'legacy'}:${event.sessionEpoch ?? 0}:${page.schemaVersion ?? 0}` === cacheKey)
      .map(({ page }) => page)
      .reverse()
    let next = conversationLogRef.current !== null && conversationLogRef.current.conversationId === chatId && conversationLogRef.current.cacheKey === cacheKey
      ? conversationLogRef.current
      : createConversationProjection(chatId, cacheKey)
    for (const page of pages) {
      if (page.errorCode === 'cursor_expired') {
        next = { ...next, sync: { state: 'cursor-expired', earliestAvailableSequence: page.earliestAvailableSequence } }
        continue
      }
      if (page.errorCode === 'idempotency_conflict') {
        next = { ...next, sync: { state: 'conflict', sequence: next.lastSequence + 1 } }
        continue
      }
      if (page.errorCode.length > 0) {
        next = { ...next, optimistic: next.optimistic.map((message) => ({ ...message, status: 'failed' as const })) }
        continue
      }
      if (next.sync.state === 'cursor-expired' && page.events[0]?.sequence === page.earliestAvailableSequence) {
        next = resumeAtRetainedBoundary(next, page.earliestAvailableSequence)
      }
      const knownEvents = conversationEvents(next)
      const isOlderPage = knownEvents.length > 0 && page.events.length > 0
        && page.events.every((event) => event.sequence < (knownEvents[0]?.sequence ?? Number.MAX_SAFE_INTEGER))
      if (isOlderPage) {
        next = prependConversationEvents(next, page.events)
      } else if (page.operation === 'live' || page.operation === 'subscribed') {
        next = applyConversationEvents(next, page.events)
      } else if (next.historyEvents.length === 0 && next.liveEvents.length === 0) {
        next = applyInitialConversationHistory(next, page.events)
      } else {
        next = applyConversationEvents(next, page.events)
      }
    }
    conversationLogRef.current = next
    setConversationLog(next)
  }, [chatId, connection, events])

  useEffect(() => {
    if (chatId === null || !api || !CONNECTED_STATES.includes(connection)) return
    const current = conversationLogRef.current
    const afterSequence = current?.sync.state === 'gap'
      ? current.lastSequence
      : current?.sync.state === 'cursor-expired'
        ? Math.max(0, current.sync.earliestAvailableSequence - 1)
        : current?.lastSequence ?? 0
    const subscriptionKey = `${chatId}:${connection}`
    if (subscriptionCursorRef.current === subscriptionKey) return
    subscriptionCursorRef.current = subscriptionKey
    void api.invoke('core.subscribeConversationEvents', {
      conversationId: chatId,
      afterSequence,
      limit: 200
    })
  }, [api, chatId, connection])

  useEffect(() => {
    if (!api || chatId === null || !conversationLog) return
    const afterSequence = conversationLog.sync.state === 'gap'
      ? conversationLog.lastSequence
      : conversationLog.sync.state === 'cursor-expired'
        ? Math.max(0, conversationLog.sync.earliestAvailableSequence - 1)
        : null
    if (afterSequence === null) return
    void api.invoke('core.getConversationEvents', {
      conversationId: chatId,
      afterSequence,
      limit: 200
    })
  }, [api, chatId, conversationLog])

  const loadOlderHistory = useCallback(() => {
    if (!api || chatId === null || conversationLog?.conversationId !== chatId || activeChatScope.current !== chatScope || loadingOlderHistory || loadingOlderHistoryRef.current !== null) return
    const beforeSequence = conversationEvents(conversationLog)[0]?.sequence
    if (beforeSequence === undefined || beforeSequence <= 1) return
    const request = Symbol('older-history-page')
    loadingOlderHistoryRef.current = request
    setLoadingOlderHistory(true)
    void api.invoke('core.getConversationEvents', {
      conversationId: chatId,
      beforeSequence,
      limit: 200
    }).finally(() => {
      if (loadingOlderHistoryRef.current !== request) return
      loadingOlderHistoryRef.current = null
      setLoadingOlderHistory(false)
    })
  }, [api, chatId, chatScope, conversationLog, loadingOlderHistory])

  useLayoutEffect(() => {
    const textarea = promptRef.current
    if (!textarea) return
    // Reset first so deleting text shrinks the field as well as adding text
    // grows it. The CSS max-height remains the final safety limit.
    textarea.style.height = 'auto'
    const contentHeight = Math.max(textarea.scrollHeight, 24)
    textarea.style.height = `${Math.min(contentHeight, MAX_COMPOSER_HEIGHT_PX)}px`
    textarea.style.overflowY = contentHeight > MAX_COMPOSER_HEIGHT_PX ? 'auto' : 'hidden'
  }, [prompt])

  // A chat shows only its own tasks; before the first prompt only the task
  // just started from here belongs to it.
  const projectedConversationEvents = useMemo(() => {
    if (conversationLog === null) return []
    const rows = conversationEvents(conversationLog)
    return assistantTaskLocked && chatId !== null ? rows.filter(event => event.conversationId === chatId && belongsToSignedChat(chatId,event.taskId)) : rows
  }, [conversationLog?.historyEvents, conversationLog?.liveEvents, assistantTaskLocked, chatId])

  const taskEvents = useMemo(() => {
    const known = new Set(chat?.taskIds ?? [])
    if (taskId) known.add(taskId)
    if (projectedConversationEvents.length) {
      const projected = conversationEventsToCoreEvents(projectedConversationEvents)
      if (projected.length > 0) return [...projected].reverse()
    }
    return events
      .filter((event) => event.taskId.length > 0 && known.has(event.taskId)
        && (!assistantTaskLocked || chatId !== null && belongsToSignedChat(chatId,event.taskId)))
  }, [chat?.taskIds, events, projectedConversationEvents, taskId, assistantTaskLocked, chatId])

  const queueScope = ordinaryQueueChat(chat, chatId, workspace)
  const privateNativeChatScope = !!chat && chatId !== null && chat.id === chatId && chat.workspacePath === null
    && chatId !== PERSONAL_CHAT_ID && chatId !== HIVE_SYSTEM_CHAT_ID && !chat.archived
    && !chat.automationScheduleId && !chat.automationRunId && chat.session?.isolationMode !== 'isolated_worktree'
  const privateNativeChatStart = workspace === null && chatId === null
  const projectNativeChatStart = workspace !== null && chatId === null
  const queueStatuses = useMemo(() => assistantTaskLocked ? signedTurn.queue : queueScope || privateNativeChatScope
    ? ordinaryQueueStatuses(projectedConversationEvents, queueReceipts) : new Map<string, QueueStatus>(),
  [assistantTaskLocked, signedTurn.queue, queueScope, privateNativeChatScope, projectedConversationEvents, queueReceipts])
  const eligibleQueueChat = queueCapability && connection === 'connected'
    && (queueScope || nativePilotSelected && activeWorkspacePermission === 'full'
      && (projectNativeChatStart && nativeCapability && chatIsolationMode === 'shared_workspace'
        || nativePrivateContextCapability && (privateNativeChatScope || privateNativeChatStart)))

  const taskEventScope = JSON.stringify([
    chatId,
    projectedConversationEvents.length > 0,
    [...new Set([...(chat?.taskIds ?? []), ...(taskId ? [taskId] : [])])].sort()
  ])
  const taskEventsByTask = useMemo(() => {
    const nextIndex = updateTaskEventIndex(taskEvents, taskEventScope, taskEventIndexRef.current)
    taskEventIndexRef.current = nextIndex
    return nextIndex.byTask
  }, [taskEventScope, taskEvents])

  // `taskId` is transient renderer state. After a reconnect or a renderer
  // reload Core may already be working while the component has not restored
  // that state yet. Recover the newest non-terminal task from Core events so
  // the stop control cannot disappear while work is still running.
  const inferredRunningTaskId = useMemo(() => {
    const terminal = new Set<string>()
    const activeEventTypes = new Set(['task.started', 'task.queued', 'task.running', 'tool.started', 'agent.message.delta', 'approval.required'])
    for (const event of taskEvents) {
      if (event.taskId.length === 0) continue
      if (event.eventType === 'task.completed' || event.eventType === 'task.failed' || event.eventType === 'task.stopped') {
        terminal.add(event.taskId)
        continue
      }
      if (activeEventTypes.has(event.eventType) && !terminal.has(event.taskId) && !queueStatuses.has(event.taskId)) return event.taskId
    }
    return null
  }, [taskEvents, queueStatuses])

  const selectedTaskTerminal = taskId !== null && taskEvents.some(event => event.taskId === taskId
    && ['task.completed','task.failed','task.stopped'].includes(event.eventType))
  const queueAware = queueScope && (queueCapability || queueStatuses.size > 0)
  const activeTaskId = assistantTaskLocked ? signedTurn.activeTaskId : queueAware ? (startingTaskId ?? (taskId !== null && !selectedTaskTerminal && !queueStatuses.has(taskId) ? taskId : inferredRunningTaskId ?? taskId)) : taskId ?? startingTaskId ?? inferredRunningTaskId
  const eventTaskId = queueAware || assistantTaskLocked ? activeTaskId : taskId
  const activeTaskEvents = useMemo(
    () => eventTaskId === null ? (assistantTaskLocked ? [] : taskEvents) : taskEvents.filter(event => event.taskId === eventTaskId),
    [taskEvents, eventTaskId, assistantTaskLocked]
  )
  const lastActiveTask = useRef<string | null>(null)
  useEffect(() => {
    if ((queueAware || assistantTaskLocked) && lastActiveTask.current !== activeTaskId) {
      lastActiveTask.current = activeTaskId
      setStopRequested(false)
      if (cancelRequestedTaskId.current !== activeTaskId) cancelRequestedTaskId.current = null
    }
  }, [activeTaskId, queueAware, assistantTaskLocked])

  if (transcriptCacheRef.current.chatId !== chatId) {
    transcriptCacheRef.current = { chatId, tasks: new Map() }
  }

  const transcriptForTask = useCallback((id: string, taskEventsForMessage: readonly CoreEvent[]) => {
    const signature = `${taskEventsForMessage.length}:${taskEventsForMessage[0]?.sequenceId ?? ''}:${taskEventsForMessage.at(-1)?.sequenceId ?? ''}`
    const cached = transcriptCacheRef.current.tasks.get(id)
    if (cached?.signature === signature) return cached.transcript
    const base = buildTranscript(taskEventsForMessage)
    transcriptCacheRef.current.tasks.set(id, { signature, transcript: base })
    return base
  }, [])

  const { entries, approval, finished } = useMemo(
    () => {
      if (activeTaskId !== null) {
        return transcriptForTask(activeTaskId, activeTaskEvents.filter((event) => event.taskId === activeTaskId))
      }
      const base = buildTranscript(activeTaskEvents)
      return base
    },
    [activeTaskEvents, activeTaskId, transcriptForTask]
  )
  const resolvedApprovals = useMemo(
    () => collectResolvedApprovalIds(activeTaskEvents, resolvedApprovalIds),
    [activeTaskEvents, resolvedApprovalIds]
  )
  const visibleApproval = approval && !resolvedApprovals.has(approval.approvalId) ? approval : null

  const conversation = useMemo(() => {
    const authoritativeMessages = projectedConversationEvents
      .filter((event) => event.kind === 'user_message_accepted')
      .map((event): ChatMessage => ({
        taskId: event.taskId,
        clientMessageId: event.clientMessageId,
        prompt: payloadText(event.payload, 'content'),
        atMs: event.timestampMs
      }))
      .filter((message) => message.prompt.length > 0)
    const messages = [...(authoritativeMessages.length > 0 ? authoritativeMessages : chat?.messages ?? [])]
    // Queue admission has no user_message_accepted yet. Retain the exact
    // locally persisted prompt by task id without fabricating Core acceptance.
    if (authoritativeMessages.length > 0) for (const message of chat?.messages ?? []) {
      const signedHistory = assistantTaskLocked && chatId !== null && belongsToSignedChat(chatId,message.taskId)
      if ((queueStatuses.has(message.taskId) || signedHistory) && !messages.some(existing => existing.taskId === message.taskId || (!!message.clientMessageId && existing.clientMessageId === message.clientMessageId))) messages.push(message)
    }
    for (const optimistic of conversationLog?.optimistic ?? []) {
      // Legacy persisted messages may not have a clientMessageId yet. The
      // renderer allocated taskId before sending, so the same task is also
      // an authoritative match; never render a second turn for it.
      if (!messages.some((message) => message.clientMessageId === optimistic.clientMessageId || message.taskId === optimistic.taskId)) {
        messages.push({
          taskId: optimistic.taskId,
          clientMessageId: optimistic.clientMessageId,
          prompt: optimistic.content,
          atMs: Date.now()
        })
      }
    }
    // Native admission is durable before the preview append. A crash or failed
    // write must not hide a retained queue item or make exact native resume impossible.
    for (const [id, status] of queueStatuses) {
      if (status === 'unconfirmed' || messages.some(message => message.taskId === id)) continue
      const metadata = projectedConversationEvents.find(event => event.taskId === id && (event.kind === 'task_queued' || event.kind === 'task_queue_paused'))
      if (metadata) messages.push({taskId:id,prompt:'',atMs:metadata.timestampMs})
    }
    if (sentPrompt !== null && taskId !== null && !messages.some((message) => message.taskId === taskId)) {
      messages.push({ taskId, prompt: sentPrompt, atMs: sentPromptAtMs ?? Date.now() })
    }
    if (assistantTaskLocked) messages.sort((a,b) => a.atMs-b.atMs)
    const retainedTasks = new Set(messages.map((message) => message.taskId))
    for (const cachedTaskId of transcriptCacheRef.current.tasks.keys()) {
      if (!retainedTasks.has(cachedTaskId)) transcriptCacheRef.current.tasks.delete(cachedTaskId)
    }
    return messages.map((message) => {
      const taskEventsForMessage = taskEventsByTask.get(message.taskId) ?? []
      return {
        message,
        queueStatus: queueStatuses.get(message.taskId) ?? null,
        delivery: conversationLog?.optimistic.find(
          (item) => item.clientMessageId === message.clientMessageId
        ) ?? null,
        transcript: transcriptForTask(message.taskId, taskEventsForMessage)
      }
    })
  }, [chatId, chat?.messages, conversationLog?.optimistic, projectedConversationEvents, sentPrompt, sentPromptAtMs, taskId, taskEvents, taskEventsByTask, transcriptForTask, queueStatuses, assistantTaskLocked])

  useEffect(() => {
    if (!api || !workspace) return
    let cancelled = false
    void (async () => {
      const attachmentPaths = conversation
        .flatMap(({ message }) => attachmentCardsFromPrompt(message.prompt))
        .filter((attachment) => attachment.relativePath.startsWith('uploads/composer/'))
        .filter((attachment) => isImageAttachmentPath(attachment.relativePath))
        .filter((attachment) => !attachmentPreviewCache.has(attachment.relativePath))
        .slice(0, 24)
      for (const attachment of attachmentPaths) {
        const outcome = await api.invoke('workspace.readAttachmentPreview', {
          workspacePath: workspace,
          relativePath: attachment.relativePath
        })
        if (!cancelled && outcome.ok) {
          const blob = dataUrlToBlob(outcome.value.dataUrl)
          const previewUrl = await createAttachmentThumbnail(blob)
          if (previewUrl && !cancelled) {
            attachmentPreviewCache.set(attachment.relativePath, previewUrl)
            setPreviewRevision((current) => current + 1)
          }
        }
      }
    })()
    return () => { cancelled = true }
  }, [api, conversation, workspace])

  const retryMessage = useCallback(async (clientMessageId: string) => {
    if (!api || !conversationLog || assistantTaskLocked) return
    const message = conversationLog.optimistic.find((item) => item.clientMessageId === clientMessageId)
    if (!message) return
    if(nativePilotSelected||nativeAttempts.current.has(message.taskId)||chat?.messages.some(item=>item.taskId===message.taskId&&item.nativeExecution==='antigravity_native_v1')){
      setCommandError(locale==='en'?'Native turns are not retried through the ordinary provider. Submit a new one-shot request explicitly.':'Нативный запрос нельзя повторить через обычного провайдера. Создайте новый разовый запрос явно.')
      return
    }
    setConversationProjection((current) => current ? markOptimisticRetry(current, clientMessageId) : current)
    setCommandError(null)
    const outcome = await api.invoke('core.startTask', {
      taskId: message.taskId,
      prompt: message.content,
      workspacePath: workspace ?? '',
      conversationId: conversationLog.conversationId,
      clientMessageId,
      preferredRouteHint: conversationLog.conversationId === HIVE_SYSTEM_CHAT_ID ? 'hive' : (providerMode === 'codex_cli' ? 'codex_cli' : 'cloud'),
      executionKind: conversationLog.conversationId === HIVE_SYSTEM_CHAT_ID ? 'dialogue' : (providerMode === 'codex_cli' ? 'coding' : 'dialogue'),
      ...(providerMode !== 'codex_cli' ? { provider: providerMode } : {}),
      ...(providerMode === 'openai_compatible' && chatProfileId ? { profileId: chatProfileId } : {}),
      ...(chatModel.length > 0 ? { model: chatModel } : {}),
      ...(workspace !== null && chatIsolationMode === 'isolated_worktree' ? { isolationMode: chatIsolationMode } : {}),
      ...(chatThinkingLevel !== 'auto' ? { reasoningEffort: chatThinkingLevel } : {})
    })
    if (!outcome.ok) {
      setConversationProjection((current) => current ? markOptimisticFailed(current, clientMessageId) : current)
      setCommandError(outcome.message)
    }
  }, [api, assistantTaskLocked, chatIsolationMode, chatModel, chatProfileId, chatThinkingLevel, conversationLog, providerMode, setConversationProjection, workspace, nativePilotSelected, chat, locale])

  const running = assistantTaskLocked ? signedTurn.activeTaskId !== null : activeTaskId !== null && !queueStatuses.has(activeTaskId) && (startingTaskId === activeTaskId || !finished)
  const hasPendingQueue = [...queueStatuses.values()].some(status => status !== 'unavailable')
  const nativeUnavailableReason = connection !== 'connected'
    ? 'Core не подключён.'
    : !queueScope && (privateNativeChatScope || privateNativeChatStart) ? !nativePrivateContextCapability
      ? 'Core не подтвердил приватный контекст обычного чата для Antigravity.'
      : activeWorkspacePermission !== 'full' ? 'Для Antigravity в безпроектном чате нужен выбранный режим доступа «Полный».'
        : busy || queueBusy || running || hasPendingQueue ? 'Дождись свободной очереди перед выбором исполнителя.'
          : undefined
    : !queueScope && !projectNativeChatStart ? chatId === null || chat === null
      ? 'Откройте или создайте обычный чат перед выбором Antigravity.'
      : 'Откройте обычный чат, сохранённый в выбранном зарегистрированном проекте.'
      : !queueCapability || !nativeCapability ? 'Core не подтвердил native owner v2 и очередь обычного чата.'
        : activeWorkspacePermission !== 'full' ? 'Для Antigravity выбери режим доступа «Полный». Каждый запрос потребует подтверждения Windows.'
        : chatIsolationMode !== 'shared_workspace' ? 'Для Antigravity нужен общий рабочий каталог.'
          : busy || queueBusy || running || hasPendingQueue ? 'Дождись свободной очереди перед выбором исполнителя.'
            : undefined
  const queueMode = eligibleQueueChat && (running || hasPendingQueue)
  const firstPendingTurn = conversation.find(turn => turn.queueStatus !== null && turn.queueStatus !== 'unavailable')
  const firstQueuedTask = firstPendingTurn?.queueStatus === 'queued' || firstPendingTurn?.queueStatus === 'paused' ? firstPendingTurn.message.taskId : null

  // Main/Core return exact durable queue admission; no optimistic row can
  // become the active task or stop target.
  const submitQueuedTurn = useCallback(async (text: string): Promise<boolean> => {
    if (!api || !eligibleQueueChat || !chatId || (!workspace && !nativePilotSelected) || queueSubmitInFlight.current !== null || busy || text.trim().length === 0) return false
    const native=nativePilotSelected
    if(native&&(!nativeCapability||workspace===null&&(!nativePrivateContextCapability||activeWorkspacePermission!=='full')
      ||chatIsolationMode!=='shared_workspace'||text.length>4096||new TextEncoder().encode(text).byteLength>8192)){
      setCommandError(locale==='en'?'Native pilot unavailable for this request. Nothing was sent.':'Нативный запуск для этого запроса недоступен. Ничего не отправлено.')
      return false
    }
    const scope = JSON.stringify([workspace, chatId])
    const generation = chatScopeGeneration.current
    const visible = () => activeChatScope.current === scope && chatScopeGeneration.current === generation
    const turn = { taskId: makeTaskId(), clientMessageId: globalThis.crypto.randomUUID() }
    if (!QUEUE_UUID.test(turn.taskId) || !QUEUE_UUID.test(turn.clientMessageId)) return false
    const token = Symbol('queue-turn')
    queueSubmitInFlight.current = token
    setQueueBusy(true)
    setCommandError(null)
    queueAttempts.current.add(turn.taskId)
    if(native){nativeAttempts.current.add(turn.taskId);setNativePilotScope(null)}
    setConversationProjection(current => addOptimisticMessage(current?.conversationId === chatId ? current : createConversationProjection(chatId),
      { ...turn, content: text, status: 'sending' }))
    let admitted = false
    try {
      const outcome = await api.invoke('core.startTask', {
        ...turn, prompt: text, workspacePath: workspace ?? '', conversationId: chatId,
        ...(native?nativePilotPayload():{
          preferredRouteHint: providerMode === 'codex_cli' ? 'codex_cli' as const : 'cloud' as const,
          executionKind: providerMode === 'codex_cli' ? 'coding' as const : 'dialogue' as const,
          ...(providerMode !== 'codex_cli' ? { provider: providerMode } : {}),
          ...(providerMode === 'openai_compatible' && chatProfileId ? { profileId: chatProfileId } : {}),
          ...(chatModel.length > 0 ? { model: chatModel } : {}),
          ...(chatIsolationMode === 'isolated_worktree' ? { isolationMode: chatIsolationMode } : {}),
          ...(chatThinkingLevel !== 'auto' ? { reasoningEffort: chatThinkingLevel } : {})
        })
      })
      const receipt = outcome.ok ? queueReceipt(outcome.value) : null
      if (!receipt) {
        if (visible()) {
          setQueueReceipts(current => new Map(current).set(turn.taskId, !outcome.ok && definitiveQueueRejection(outcome.code) ? 'rejected' : 'unconfirmed'))
          setConversationProjection(current => current?.conversationId === chatId ? markOptimisticFailed(current, turn.clientMessageId) : current)
          setCommandError(outcome.ok ? (locale === 'en' ? 'Queue admission was not confirmed. Wait for the recorded status.' : 'Постановка в очередь не подтверждена. Дождись статуса отправки.') : outcome.message)
        }
        return true // preserve stable local turn until authoritative status; never retry uncertain dispatch
      }
      admitted = true
      if (visible()) setQueueReceipts(current => new Map(current).set(turn.taskId, receipt))
      const stored = await api.invoke('chat.appendPrompt', { chatId, ...turn, prompt: text })
      if (visible()) {
        if (stored.ok && stored.value?.id === chatId) setChat(stored.value)
        else setCommandError(locale === 'en' ? 'Queued message could not be saved in the chat.' : 'Не удалось сохранить сообщение очереди в чате.')
      }
      onChatTouched()
      return true
    } catch {
      if (visible()) {
        if (!admitted) {
          setQueueReceipts(current => new Map(current).set(turn.taskId, 'unconfirmed'))
          setConversationProjection(current => current?.conversationId === chatId ? markOptimisticFailed(current, turn.clientMessageId) : current)
        }
        setCommandError(admitted ? (locale === 'en' ? 'Queued message could not be saved in the chat.' : 'Не удалось сохранить сообщение очереди в чате.') : (locale === 'en' ? 'Queue admission was not confirmed. Wait for the recorded status.' : 'Постановка в очередь не подтверждена. Дождись статуса отправки.'))
      }
      return true
    } finally {
      if (queueSubmitInFlight.current === token) {
        queueSubmitInFlight.current = null
        if (visible()) setQueueBusy(false)
      }
    }
  }, [api, eligibleQueueChat, chatId, workspace, busy, providerMode, chatProfileId, chatModel, chatIsolationMode, chatThinkingLevel, locale, setConversationProjection, onChatTouched, nativePilotSelected, nativeCapability, nativePrivateContextCapability, activeWorkspacePermission])
  // Resume the exact native frozen intent. ChatStore only keeps a bounded
  // prompt preview, so never reconstruct the task or its route from that text.
  const resumeQueuedTurn = useCallback(async (id: string) => {
    if (!api || !eligibleQueueChat || !chatId || running || busy || queueSubmitInFlight.current !== null || id !== firstQueuedTask) return
    if(nativePilotSelected||(!nativeCapability&&chat?.messages.some(message=>message.taskId===id&&message.nativeExecution==='antigravity_native_v1'))){
      setCommandError(locale==='en'?'Native queued turn is unavailable. Its frozen route will not be changed.':'Нативная задача в очереди недоступна. Закреплённый маршрут не будет изменён.')
      return
    }
    const scope = JSON.stringify([workspace, chatId])
    const generation = chatScopeGeneration.current
    const token = Symbol('queue-resume')
    queueSubmitInFlight.current = token
    setQueueBusy(true)
    setCommandError(null)
    try {
      const outcome = await api.invoke('chat.resumeQueuedTurn', {chatId, taskId:id})
      if (activeChatScope.current === scope && chatScopeGeneration.current === generation && (!outcome.ok || !outcome.value.accepted)) {
        setCommandError(outcome.ok ? (locale === 'en' ? 'Resume was not confirmed.' : 'Возобновление не подтверждено.') : outcome.message)
      }
    } catch {
      if (activeChatScope.current === scope && chatScopeGeneration.current === generation) setCommandError(locale === 'en' ? 'Resume was not confirmed.' : 'Возобновление не подтверждено.')
    } finally {
      if (queueSubmitInFlight.current === token) {
        queueSubmitInFlight.current = null
        if (activeChatScope.current === scope && chatScopeGeneration.current === generation) setQueueBusy(false)
      }
    }
  }, [api, eligibleQueueChat, chatId, workspace, running, busy, firstQueuedTask, locale, nativePilotSelected, nativeCapability, chat])
  // Journal is a view of the existing scoped transcript, not a second event stream.
  const journalScope = JSON.stringify([workspace, chatId, activeTaskId])
  const [journalSelection, setJournalSelection] = useState<{ scope: string; taskId: string; open: boolean } | null>(null)
  const defaultJournalTaskId = running ? activeTaskId : conversation.at(-1)?.message.taskId ?? activeTaskId ?? taskEvents[0]?.taskId ?? null
  const selectedJournalTaskId = journalSelection?.scope === journalScope && conversation.some(turn => turn.message.taskId === journalSelection.taskId)
    ? journalSelection.taskId : defaultJournalTaskId
  const journalEntries = conversation.find(turn => turn.message.taskId === selectedJournalTaskId)?.transcript.entries
    ?? (selectedJournalTaskId === activeTaskId || conversation.length === 0 ? entries : [])
  const journalCalls = journalEntries.flatMap(entry => entry.kind === 'activity' ? entry.calls : [])
  const journalEvents = selectedJournalTaskId === null ? [] : taskEventsByTask.get(selectedJournalTaskId) ?? []
  const journalRunning = running && selectedJournalTaskId === activeTaskId
  const hasJournal = selectedJournalTaskId !== null && (journalCalls.length > 0 || journalEvents.length > 0 || journalRunning)
  const journalOpen = journalSelection?.scope === journalScope && journalSelection.taskId === selectedJournalTaskId && journalSelection.open
  const setJournalOpen = useCallback((open: boolean) => {
    if (selectedJournalTaskId !== null) setJournalSelection({ scope: journalScope, taskId: selectedJournalTaskId, open })
  }, [journalScope, selectedJournalTaskId])

  const timelineItems = useMemo<TimelineItemDescriptor[]>(() => {
    const taskItems = (transcript: ReturnType<typeof buildTranscript>, id: string): TimelineItemDescriptor[] => {
      const taskEntries = transcript.entries
      // The compact journal beside Eva is the only live work indicator.
      // Keep public narration in the scoped transcript until that task
      // actually ends; a provisional CI result is not the final answer.
      const lastOutcome = taskEntries.reduce<ReturnType<typeof buildTranscript>['entries'][number] | undefined>(
        (last, entry) => entry.kind === 'result' || entry.kind === 'stopped' ? entry : last,
        undefined
      )
      const showProgress = transcript.finished && !(lastOutcome?.kind === 'result' && lastOutcome.terminalStatus === 'waiting_for_ci')
      const progress = showProgress ? taskEntries.filter((entry): entry is AgentEntry => entry.kind === 'agent') : []
      const items: TimelineItemDescriptor[] = []
      let progressInserted = false
      for (const entry of taskEntries) {
        if (entry.kind === 'activity' || entry.kind === 'agent') continue
        if (!progressInserted && progress.length > 0 && entry === lastOutcome) {
          items.push({ key: `progress-${id}`, kind: 'progress', entries: progress, taskId: id })
          progressInserted = true
        }
        const keySuffix = id
        items.push({ key: `${entry.kind}-${entry.id}-${keySuffix}`, kind: 'transcript', entry, keySuffix, taskId: id })
      }
      // Completed legacy tasks can lack a separate final text; never discard
      // their recorded narration just because no result bubble was emitted.
      if (!progressInserted && progress.length > 0) items.push({ key: `progress-${id}`, kind: 'progress', entries: progress, taskId: id })
      return items
    }
    if (conversation.length > 0) {
      return conversation.flatMap(({ message, transcript, delivery, queueStatus }): TimelineItemDescriptor[] => {
        const messageId = `user-${message.taskId}-${message.atMs}`
        return [
          { key: messageId, kind: 'user', message, delivery, queueStatus, hasJournal: transcript.entries.some(entry => entry.kind === 'activity') || (taskEventsByTask.get(message.taskId)?.length ?? 0) > 0 },
          ...taskItems(transcript, message.taskId)
        ]
      })
    }
    if (activeTaskId !== null) return taskItems({ entries, finished, approval }, activeTaskId)
    return [...taskEventsByTask].reverse().flatMap(([id, scopedEvents]) => taskItems(transcriptForTask(id, scopedEvents), id))
  }, [conversation, entries, finished, approval, taskEventsByTask, activeTaskId, transcriptForTask])

  // Only newly-received public content may animate. Initial/backfilled history,
  // reconnects and virtualized remounts never replay a completed animation.
  const typingScope = JSON.stringify([workspace, chatId])
  const typingReceipts = useRef<{scope: string; max: number; ready: boolean; starts: Map<number, number>}>({scope: '', max: -1, ready: false, starts: new Map()})
  const typingStarted = useMemo(() => {
    const current = typingReceipts.current
    const max = taskEvents.reduce((highest, event) => Math.max(highest, event.sequenceId), -1)
    const ready = conversationLog?.historyReady === true || (!projectedConversationEvents.length && taskId !== null)
    if (current.scope !== typingScope || !current.ready) {
      typingReceipts.current = {scope: typingScope, max, ready, starts: new Map()}
      return typingReceipts.current.starts
    }
    const starts = new Map(current.starts)
    const now = Date.now()
    const liveSequences = new Set(conversationLog?.liveEvents.map(event => event.sequence) ?? [])
    for (const event of taskEvents) {
      if (event.sequenceId <= current.max || connection !== 'connected') continue
      if (event.eventType !== 'task.completed') continue
      if (liveSequences.has(event.sequenceId) || (!projectedConversationEvents.length && event.taskId === taskId)) {
        starts.set(event.sequenceId, now)
      }
    }
    for (const [sequence, started] of starts) if (now - started > 1600) starts.delete(sequence)
    typingReceipts.current = {scope: typingScope, max: Math.max(current.max, max), ready, starts}
    return starts
  }, [typingScope, taskEvents, projectedConversationEvents.length, conversationLog?.liveEvents, conversationLog?.historyReady, connection, taskId])
  const followTyping = useCallback(() => {
    if (followLiveRef.current && scrollRef.current) scrollRef.current.scrollTop = scrollRef.current.scrollHeight
  }, [])

  const timelineItemKeys = useMemo(
    () => timelineItems.map((item) => item.key),
    [timelineItems]
  )
  const historyScope = JSON.stringify([workspace, chatId])
  // Index only the user turns already present in the scoped history. The
  // virtual message window stays bounded; markers contain no transcript DOM.
  const historyMarkers = useMemo(() => timelineItems.flatMap((item, index) => {
    if (item.kind !== 'user') return []
    const text = displayUserPrompt(item.message.prompt).replace(/\s+/g, ' ').trim()
    const preview = text.length > 100 ? `${text.slice(0, 100)}…` : text
    return [{ key: item.key, index, time: formatTime(item.message.atMs), preview }]
  }), [locale, timelineItems])
  const maxTimelineWindowStart = Math.max(0, timelineItems.length - MAX_RENDERED_ITEMS)
  const renderedTimelineStart = Math.min(timelineWindowStart, maxTimelineWindowStart)
  const renderedTimelineDescriptors = timelineItems.slice(renderedTimelineStart, renderedTimelineStart + MAX_RENDERED_ITEMS)
  const acceptedPersonalTasks = useMemo(() => new Set(
    chatId === PERSONAL_CHAT_ID && conversationLog?.conversationId === PERSONAL_CHAT_ID
      ? projectedConversationEvents.filter(event => event.kind === 'user_message_accepted').map(event => event.taskId)
      : []
  ), [chatId, conversationLog?.conversationId, projectedConversationEvents])
  const finalizedPersonalAnswers = useMemo(() => {
    const completed = new Set<string>()
    for (const event of projectedConversationEvents) {
      if (event.kind === 'task_completed') {
        const payload = event.payload as Record<string,unknown>|null
        const status = payload?.['terminal_status'] ?? payload?.['status']
        if (status === undefined || status === null || status === 'success' || status === 'completed') completed.add(event.taskId)
        else completed.delete(event.taskId)
      } else if (event.kind === 'task_failed' || event.kind === 'task_stopped') completed.delete(event.taskId)
    }
    const answers = new Map<string,string>()
    for (const event of projectedConversationEvents) {
      if (event.kind !== 'assistant_message_finalized' || !acceptedPersonalTasks.has(event.taskId) || !completed.has(event.taskId)) continue
      const content = (event.payload as Record<string,unknown>|null)?.['content']
      if (typeof content === 'string' && content.trim()) answers.set(event.taskId,content)
    }
    return answers
  }, [projectedConversationEvents,acceptedPersonalTasks])
  // A streamed final reply may have no separate result bubble. Attach the
  // action once to the last visible text fragment of that exact completed turn.
  const delegationAnswerAnchors = useMemo(() => {
    const anchors = new Map<string,{key:string;draft:string}>()
    for (const item of timelineItems) {

      if (item.kind !== 'transcript' || !item.taskId || !finalizedPersonalAnswers.has(item.taskId)) continue
      if (item.entry.kind === 'result' && !item.entry.failed && (item.entry.terminalStatus === undefined || item.entry.terminalStatus === 'success')) {
        anchors.set(item.taskId,{key:item.key,draft:delegationDraft(item.entry.text)})
      }
    }
    return anchors
  }, [timelineItems,finalizedPersonalAnswers])
  const renderedTimelineItems = useMemo(
    () => renderedTimelineDescriptors.map(item => {
      if (item.kind === 'progress') return (
        <li key={item.key} className="message message--work-progress">
          <details className="chat-work-progress">
            <summary>{translate('Ход работы')} <span>({item.entries.length})</span></summary>
            <ul className="chat-work-progress__entries">
              {item.entries.map(entry => renderTranscriptEntry(
                entry, item.taskId, entryTimes, copiedMessageId, setCopiedMessageId,
                undefined, true
              ))}
            </ul>
          </details>
        </li>
      )
      if (item.kind === 'transcript') {
        return renderTranscriptEntry(
          item.entry,
          item.keySuffix,
          entryTimes,
          copiedMessageId,
          setCopiedMessageId,
          item.taskId && onReportError ? () => onReportError(item.taskId!) : undefined,
          false,
          item.taskId && delegationAnswerAnchors.get(item.taskId)?.key===item.key && CONNECTED_STATES.includes(connection)
            ? selected => setDelegationSource({taskId:item.taskId!,objective:selected ? delegationDraft(selected) : delegationAnswerAnchors.get(item.taskId!)?.draft ?? ''})
            : undefined,
          item.entry.kind === 'result' && item.entry.terminalStatus !== 'waiting_for_ci'
            ? typingStarted.get(Number(item.entry.id)) : undefined,
          followTyping
        )
      }
      const messageId = item.key
      const { message, delivery } = item
      const messageAttachments = message.prompt === sentPrompt ? sentAttachments : attachmentCardsFromPrompt(message.prompt)
      const visiblePrompt = displayUserPrompt(message.prompt) || (messageAttachments.length > 0 ? translate('Прикреплённые файлы') : '')
      return (
        <li key={messageId} className="message message--user" data-history-message-key={messageId}>
          {messageAttachments.length > 0 ? <AttachmentCards attachments={messageAttachments} /> : null}
          {visiblePrompt ? <div className="message__bubble">{visiblePrompt}</div> : item.queueStatus ? <div className="message__bubble">{locale === 'en' ? 'Queued task · message preview unavailable' : 'Задача из очереди · текст сообщения недоступен'}</div> : null}
          {item.queueStatus ? <small className="message__delivery" role="status">
            {item.queueStatus === 'queued' ? (locale === 'en' ? 'Queued' : 'В очереди')
              : item.queueStatus === 'paused' ? (locale === 'en' ? 'Queue paused' : 'Очередь приостановлена')
              : item.queueStatus === 'confirming' ? (locale === 'en' ? 'Awaiting dispatch confirmation' : 'Ожидает подтверждения запуска')
              : item.queueStatus === 'unconfirmed' ? (locale === 'en' ? 'Queue admission unconfirmed' : 'Постановка в очередь не подтверждена')
              : (locale === 'en' ? 'Queue dispatch unavailable' : 'Не удалось запустить из очереди')}
            {message.taskId === firstQueuedTask && !running && eligibleQueueChat ? (
              <button type="button" disabled={queueBusy || busy} onClick={() => void resumeQueuedTurn(message.taskId)}>
                {locale === 'en' ? 'Resume queued task' : 'Возобновить задачу из очереди'}</button>
            ) : null}
          </small> : delivery ? (
            <small className="message__delivery" role="status">
              {translate(delivery.status === 'sending' ? translate("Отправляется…") : null)}
              {translate(delivery.status === 'retry' ? translate("Повторная отправка…") : null)}
              {delivery.status === 'failed' ? (
                <button type="button" disabled={assistantTaskLocked || queueMode || queueBusy || busy || nativePilotSelected || message.nativeExecution==='antigravity_native_v1' || nativeAttempts.current.has(message.taskId) || queueAttempts.current.has(message.taskId)}
                  onClick={() => { if (!queueMode && !queueAttempts.current.has(message.taskId)) void retryMessage(delivery.clientMessageId) }}>
                  {translate("Повторить отправку")}</button>
              ) : null}
            </small>
          ) : null}
          {item.hasJournal && message.taskId !== defaultJournalTaskId ? (
            <button type="button" className="message__journal-link"
              onClick={() => setJournalSelection({ scope: journalScope, taskId: message.taskId, open: true })}>
              {translate('Журнал действий')}
            </button>
          ) : null}
          {acceptedPersonalTasks.has(message.taskId) && !delivery ? (
            <button type="button" className="message__journal-link" disabled={!CONNECTED_STATES.includes(connection)}
              onClick={() => setDelegationSource({taskId:message.taskId,objective:delegationDraft(displayUserPrompt(message.prompt))})}>{translate('Передать в проект')}</button>
          ) : null}
          {visiblePrompt ? <MessageActions
            id={messageId}
            text={visiblePrompt}
            atMs={message.atMs}
            copied={copiedMessageId === messageId}
            onCopy={setCopiedMessageId}
          /> : null}
        </li>
      )
    }),
    [copiedMessageId, entryTimes, previewRevision, renderedTimelineDescriptors, renderedTimelineStart, timelineItems, retryMessage, sentAttachments, sentPrompt, defaultJournalTaskId, journalScope, onReportError, acceptedPersonalTasks, delegationAnswerAnchors, connection, typingStarted, followTyping, locale, firstQueuedTask, running, eligibleQueueChat, queueBusy, busy, queueMode, resumeQueuedTurn, assistantTaskLocked]
  )

  const handleTimelineScroll = useCallback((event: React.UIEvent<HTMLDivElement>) => {
    const element = event.currentTarget
    // Do not feed a measured jump back through the approximate window
    // estimator, which can move a tall target out of the rendered range.
    if (pendingHistoryJumpRef.current) return
    const jumpedTo = historyJumpScrollTopRef.current
    historyJumpScrollTopRef.current = null
    if (jumpedTo !== null && Math.abs(element.scrollTop - jumpedTo) <= 1) return
    if (element.scrollTop <= 96) loadOlderHistory()
    const maxStart = Math.max(0, timelineItems.length - MAX_RENDERED_ITEMS)
    const estimatedFirstVisible = Math.floor(element.scrollTop / TIMELINE_ITEM_HEIGHT_ESTIMATE_PX)
    setTimelineWindowStart(Math.min(
      maxStart,
      Math.max(0, estimatedFirstVisible - TIMELINE_WINDOW_OVERSCAN)
    ))
    followLiveRef.current = element.scrollHeight - element.scrollTop - element.clientHeight <= TIMELINE_BOTTOM_THRESHOLD_PX
    scrollSnapshots.current.set(chatScope, { top: element.scrollTop, follow: followLiveRef.current, start: Math.min(maxStart, Math.max(0, estimatedFirstVisible - TIMELINE_WINDOW_OVERSCAN)) })
    if (scrollSnapshots.current.size > 64) scrollSnapshots.current.delete(scrollSnapshots.current.keys().next().value!)
  }, [chatScope, loadOlderHistory, timelineItems.length])

  useLayoutEffect(() => {
    const element = scrollRef.current
    const firstKey = timelineItemKeys[0] ?? null
    const previous = previousTimelineRef.current
    if (element && timelineItems.length > 0 && loadedNavigationChat) {
      const restored = restoreScroll.current
      if (restored) {
        restoreScroll.current = null
        followLiveRef.current = restored.follow
        setTimelineWindowStart(restored.follow ? maxTimelineWindowStart : Math.min(maxTimelineWindowStart, restored.start))
        element.scrollTop = restored.follow ? element.scrollHeight : restored.top
        previousTimelineRef.current = { firstKey, length: timelineItems.length, scrollHeight: element.scrollHeight }
        return
      }
      const previousFirstIndex = previous.firstKey === null ? -1 : timelineItemKeys.indexOf(previous.firstKey)
      const prependedCount = previous.firstKey !== null && previousFirstIndex >= 0
        ? previousFirstIndex
        : previous.firstKey !== null ? Math.max(0, timelineItems.length - previous.length) : 0
      if (pendingHistoryJumpRef.current?.scope === historyScope) {
        // The layout effect below restores the selected turn after rendering.
      } else if (prependedCount > 0) {
        setTimelineWindowStart((start) => Math.min(maxTimelineWindowStart, start + prependedCount))
        element.scrollTop += Math.max(0, element.scrollHeight - previous.scrollHeight)
      } else if (previous.length === 0 || followLiveRef.current) {
        setTimelineWindowStart(maxTimelineWindowStart)
        element.scrollTop = element.scrollHeight
      }
      previousTimelineRef.current = { firstKey, length: timelineItems.length, scrollHeight: element.scrollHeight }
    } else {
      previousTimelineRef.current = { firstKey, length: timelineItems.length, scrollHeight: element?.scrollHeight ?? 0 }
    }
  }, [historyScope, loadedNavigationChat, maxTimelineWindowStart, timelineItemKeys, timelineItems.length])

  const jumpToHistoryMessage = useCallback((key: string) => {
    const index = timelineItemKeys.indexOf(key)
    if (index < 0) return
    followLiveRef.current = false
    pendingHistoryJumpRef.current = { key, scope: historyScope }
    setTimelineWindowStart(Math.min(maxTimelineWindowStart, Math.max(0, index - TIMELINE_WINDOW_OVERSCAN)))
    setHistoryJumpRevision((revision) => revision + 1)
  }, [historyScope, maxTimelineWindowStart, timelineItemKeys])

  useLayoutEffect(() => {
    const pending = pendingHistoryJumpRef.current
    const element = scrollRef.current
    if (!pending || !element) return
    const index = timelineItemKeys.indexOf(pending.key)
    if (pending.scope !== historyScope || index < 0) {
      pendingHistoryJumpRef.current = null
      return
    }
    const target = Array.from(element.querySelectorAll<HTMLElement>('[data-history-message-key]'))
      .find((message) => message.dataset.historyMessageKey === pending.key)
    if (!target) {
      // An older page may have been prepended while the window was changing.
      // Re-resolve the stable key against the new index, not its old ordinal.
      const start = Math.min(maxTimelineWindowStart, Math.max(0, index - TIMELINE_WINDOW_OVERSCAN))
      if (start !== renderedTimelineStart) setTimelineWindowStart(start)
      else pendingHistoryJumpRef.current = null
      return
    }
    const top = element.scrollTop + target.getBoundingClientRect().top - element.getBoundingClientRect().top - 8
    element.scrollTop = Math.max(0, top)
    historyJumpScrollTopRef.current = element.scrollTop
    pendingHistoryJumpRef.current = null
    followLiveRef.current = false
  }, [historyJumpRevision, historyScope, maxTimelineWindowStart, renderedTimelineStart, timelineItemKeys])

  const launchTask = useCallback(async (text: string, goalId?: string, chatIdOverride?: string): Promise<boolean> => {
    if (!api || assistantTaskLocked || text.trim().length === 0 || queueSubmitInFlight.current !== null || (nativePilotSelected && goalId) || (goalId && (running || hasPendingQueue || queueBusy))) return false
    const originScope = JSON.stringify([workspace, chatId])
    const originGeneration = chatScopeGeneration.current
    let targetScope = originScope
    const visible = () => (activeChatScope.current === originScope && chatScopeGeneration.current === originGeneration)
      || (targetScope !== originScope && activeChatScope.current === targetScope && chatScopeGeneration.current === originGeneration + 1)
    const nextTaskId = makeTaskId()
    const clientMessageId = globalThis.crypto.randomUUID()
    cancelRequestedTaskId.current = null
    const expectQueue = queueCapability && connection === 'connected'
      && (workspace !== null && (chatId === null || ordinaryQueueChat(chat, chatId, workspace))
        || nativePilotSelected && workspace === null && (chatId === null || privateNativeChatScope))
    setTaskId(expectQueue ? null : nextTaskId)
    setStartingTaskId(expectQueue ? null : nextTaskId)
    setStopRequested(false)
    setBusy(true)
    setCommandError(null)

    // Typing is the intent to start a conversation, so the first prompt of a
    // session creates the chat instead of demanding it be made first.
    let targetChatId = chatIdOverride ?? chatId
    if (targetChatId === null) {
      const created = await api.invoke('chat.create', { workspacePath: workspace })
      if (!created.ok) {
        if (visible()) {
          setTaskId(null)
          setStartingTaskId(null)
          setBusy(false)
          setCommandError(created.message)
        }
        return false
      }
      targetChatId = created.value.id
      targetScope = JSON.stringify([workspace, targetChatId])
      let initialChat = created.value
      const initialSession: ChatSessionSettings = {
        provider: providerMode,
        ...(providerMode === 'openai_compatible' && chatProfileId ? { profileId: chatProfileId } : {}),
        ...(chatModel.length > 0 ? { model: chatModel } : {}),
        ...(workspace !== null && chatIsolationMode ? { isolationMode: chatIsolationMode } : {}),
        ...(chatThinkingLevel ? { reasoningEffort: chatThinkingLevel } : {})
      }
      const savedSession = await api.invoke('chat.saveSessionSettings', {
        chatId: targetChatId,
        session: initialSession
      })
      if (savedSession.ok && savedSession.value) initialChat = savedSession.value
      if (visible()) {
        setChat(initialChat)
        onChatOpened(targetChatId)
      }
    }

    if (visible()) setConversationProjection((current) => addOptimisticMessage(
      current?.conversationId === targetChatId ? current : createConversationProjection(targetChatId),
      { clientMessageId, taskId: nextTaskId, content: text, status: 'sending' }
    ))

    // Preserve the native intent even if admission is rejected or unconfirmed.
    // A retry must never send this turn through the ordinary provider.
    if (nativePilotSelected) nativeAttempts.current.add(nextTaskId)
    const outcome = await api.invoke('core.startTask', {
      taskId: nextTaskId,
      prompt: text,
      workspacePath: workspace ?? '',
      conversationId: targetChatId,
      clientMessageId,
      ...(nativePilotSelected ? nativePilotPayload() : {
        preferredRouteHint: targetChatId === HIVE_SYSTEM_CHAT_ID ? 'hive' as const : (providerMode === 'codex_cli' ? 'codex_cli' as const : 'cloud' as const),
        executionKind: targetChatId === HIVE_SYSTEM_CHAT_ID ? 'dialogue' as const : (providerMode === 'codex_cli' ? 'coding' as const : 'dialogue' as const),
        ...(providerMode !== 'codex_cli' ? { provider: providerMode } : {}),
        ...(providerMode === 'openai_compatible' && chatProfileId ? { profileId: chatProfileId } : {}),
        ...(chatModel.length > 0 ? { model: chatModel } : {}),
        ...(workspace !== null && chatIsolationMode === 'isolated_worktree' ? { isolationMode: chatIsolationMode } : {}),
        ...(chatThinkingLevel !== 'auto' ? { reasoningEffort: chatThinkingLevel } : {})
      }),
      ...(goalId ? { goalId } : {})
    })
    if (visible() && !expectQueue) setBusy(false)
    if (!outcome.ok) {
      if (visible()) {
        setBusy(false)
        setTaskId(null)
        setStartingTaskId(null)
        setStopRequested(false)
        cancelRequestedTaskId.current = null
        if (expectQueue) {
          queueAttempts.current.add(nextTaskId)
          setQueueReceipts(current => new Map(current).set(nextTaskId, definitiveQueueRejection(outcome.code) ? 'rejected' : 'unconfirmed'))
        }
        setConversationProjection((current) => current?.conversationId === targetChatId ? markOptimisticFailed(current, clientMessageId) : current)
        setCommandError(outcome.message)
      }
      return expectQueue
    }
    const receipt = queueReceipt(outcome.value)
    if (expectQueue && !receipt) {
      if (visible()) {
        setBusy(false)
        setStartingTaskId(null)
        setTaskId(null)
        queueAttempts.current.add(nextTaskId)
        setQueueReceipts(current => new Map(current).set(nextTaskId, 'unconfirmed'))
        setConversationProjection(current => current?.conversationId === targetChatId ? markOptimisticFailed(current, clientMessageId) : current)
        setCommandError(locale === 'en' ? 'Queue admission was not confirmed. Wait for the recorded status.' : 'Постановка в очередь не подтверждена. Дождись статуса отправки.')
      }
      return true
    }
    if (visible()) {
      setStartingTaskId(null)
      setTaskId(receipt ? null : nextTaskId)
      if (receipt) setQueueReceipts(current => new Map(current).set(nextTaskId, receipt))
      setSentPrompt(text)
      setSentPromptAtMs(Date.now())
      setSentAttachments(attachments)
      setComposerNotice(null)
    }
    const stored = await api.invoke('chat.appendPrompt', {
      chatId: targetChatId,
      taskId: nextTaskId,
      clientMessageId,
      prompt: text
    })
    if (visible()) {
      if (expectQueue) setBusy(false)
      if (stored.ok && stored.value?.id === targetChatId) setChat(stored.value)
    }
    onChatTouched()
    if (!receipt && cancelRequestedTaskId.current === nextTaskId) {
      await api.invoke('core.stopTask', { taskId: nextTaskId })
    }
    return true
  }, [api, assistantTaskLocked, chatId, chatIsolationMode, chatModel, chatProfileId, chatThinkingLevel, onChatOpened, onChatTouched, providerMode, setConversationProjection, workspace, queueCapability, connection, chat, locale, running, hasPendingQueue, queueBusy, nativePilotSelected])

  const start = useCallback(async () => {
    if (!api || assistantTaskLocked || (prompt.trim().length === 0 && (attachments.length === 0 || goalMode))) return
    const originScope = JSON.stringify([workspace, chatId])
    const rawPrompt = prompt.trim()
    const parsedGoal = parseGoalSlashCommand(rawPrompt)
    if(nativePilotSelected&&(!nativeCapability||!eligibleQueueChat||nativeUnavailableReason!==undefined||running||hasPendingQueue||queueBusy||busy||goalMode||parsedGoal.isGoalCommand||attachments.length>0||webSearchEnabled||!rawPrompt||rawPrompt.length>4096||new TextEncoder().encode(rawPrompt).byteLength>8192)){
      setCommandError(locale==='en'?'Native pilot requires an idle ordinary chat and one plain prompt. Nothing was sent.':'Для нативного запуска нужен свободный обычный чат и один текстовый запрос. Ничего не отправлено.')
      return
    }
    if (nativePilotSelected && chatId === null) {
      const submitted = await launchTask(rawPrompt)
      if (submitted) {
        const savedDraft = drafts.current.get(originScope)
        if (savedDraft?.prompt === prompt) drafts.current.delete(originScope)
        if (activeChatScope.current === originScope && draftSnapshot.current.prompt === prompt) setPrompt('')
      }
      return
    }
    if (queueMode || (eligibleQueueChat && !goalMode && !parsedGoal.isGoalCommand && attachments.length === 0 && !webSearchEnabled)) {
      if (goalMode || parsedGoal.isGoalCommand || attachments.length > 0 || webSearchEnabled || !rawPrompt) return
      const submitted = await submitQueuedTurn(rawPrompt)
      if (submitted) {
        const savedDraft = drafts.current.get(originScope)
        if (savedDraft?.prompt === prompt) drafts.current.delete(originScope)
        if (activeChatScope.current === originScope && draftSnapshot.current.prompt === prompt) setPrompt('')
      }
      return
    }
    if (running || hasPendingQueue || queueBusy || busy) return
    if (parsedGoal.isGoalCommand) {
      if (parsedGoal.objective.length === 0) {
        setComposerNotice('Укажи цель после /goal, например: /goal починить тесты')
        return
      }
      if (!workspace) {
        setComposerNotice('Сначала выбери проект, чтобы поставить цель.')
        return
      }
    }
    const effectivePrompt = parsedGoal.isGoalCommand ? parsedGoal.objective : rawPrompt
    const text = composeTaskPrompt(effectivePrompt, attachments, webSearchEnabled)
    let goalId: string | undefined
    let targetChatId = chatId ?? undefined
    if ((parsedGoal.isGoalCommand || goalMode) && workspace) {
      setBusy(true)
      setCommandError(null)
      if (!targetChatId) {
        const createdChat = await api.invoke('chat.create', { workspacePath: workspace })
        if (!createdChat.ok) {
          setBusy(false)
          setCommandError(createdChat.message)
          return
        }
        targetChatId = createdChat.value.id
        if (activeChatScope.current !== originScope) return
        setChat(createdChat.value)
        onChatOpened(targetChatId)
      }
      const createdGoalId = `goal-${makeTaskId()}`
      const created = await api.invoke('core.createGoal', {
        goalId: createdGoalId,
        workspacePath: workspace,
        chatId: targetChatId,
        objective: effectivePrompt,
        successCriteria: [{ id: 'criterion-1', kind: 'manual', statement: 'Цель полностью выполнена и проверена.' }],
        continuationBudget: 12,
        idempotencyKey: `goal:create:${createdGoalId}`
      })
      if (!created.ok) {
        setBusy(false)
        setCommandError(created.message)
        return
      }
      goalId = createdGoalId
    }
    const launched = await launchTask(text, goalId, targetChatId)
    if (!launched) return
    const savedDraft = drafts.current.get(originScope)
    if (savedDraft?.prompt === prompt) drafts.current.delete(originScope)
    if (activeChatScope.current !== originScope && (targetChatId === undefined || activeChatScope.current !== JSON.stringify([workspace, targetChatId]))) return
    setPrompt('')
    setAttachments([])
    setWebSearchEnabled(false)
    if (goalMode) setGoalMode(false)
  }, [api, assistantTaskLocked, attachments, chatId, goalMode, launchTask, onChatOpened, prompt, webSearchEnabled, workspace, queueMode, eligibleQueueChat, submitQueuedTurn, running, hasPendingQueue, queueBusy, busy, nativePilotSelected, nativeCapability, nativeUnavailableReason, locale])

  const selectFiles = useCallback((files: readonly File[]) => {
    if (assistantTaskLocked || queueMode || files.length === 0) return
    const attachmentScope = JSON.stringify([workspace, chatId])
    const root = workspace
    if (!root) {
      setComposerNotice('Сначала выбери проект, чтобы прикрепить файл.')
      return
    }
    setStagingAttachments(true)
    void (async () => {
      try {
        const selected: ComposerAttachment[] = []
        const external: File[] = []
        for (const file of files) {
          const absolutePath = api?.pathForFile?.(file) ?? ''
          const relativePath = absolutePath.length > 0 ? relativeWorkspacePath(root, absolutePath) : null
          if (relativePath) {
            if (!selected.some((item) => item.relativePath.toLowerCase() === relativePath.toLowerCase())) {
              const previewUrl = await imagePreviewUrl(file)
              selected.push({ name: file.name, relativePath, ...(previewUrl ? { previewUrl } : {}) })
              if (previewUrl) attachmentPreviewCache.set(relativePath, previewUrl)
            }
          } else {
            // A file outside the project cannot be read by Core tools, so its
            // bytes are staged under `.evohime/uploads` and referenced from there.
            external.push(file)
          }
        }
        const rejected: string[] = []
        if (external.length > 0) {
          if (!api) {
            for (const file of external) rejected.push(file.name)
          } else {
            const uploads: { name: string; data: Uint8Array }[] = []
            for (const file of external) {
              if (file.size > MAX_COMPOSER_ATTACHMENT_BYTES) {
                rejected.push(file.name)
                continue
              }
              try {
                uploads.push({ name: file.name, data: new Uint8Array(await file.arrayBuffer()) })
              } catch {
                rejected.push(file.name)
              }
            }
            for (let offset = 0; offset < uploads.length; offset += 32) {
              const chunk = uploads.slice(offset, offset + 32)
              const outcome = await api.invoke('workspace.stageAttachments', { workspacePath: root, files: chunk })
              if (outcome.ok) {
                for (const attachment of outcome.value.attachments) {
                  const source = external.find((file) => file.name === attachment.name)
                  const previewUrl = source ? await imagePreviewUrl(source) : undefined
                  selected.push({ name: attachment.name, relativePath: attachment.relativePath, ...(previewUrl ? { previewUrl } : {}) })
                  if (previewUrl) attachmentPreviewCache.set(attachment.relativePath, previewUrl)
                }
                for (const item of outcome.value.rejected) rejected.push(item.name)
              } else {
                for (const upload of chunk) rejected.push(upload.name)
              }
            }
          }
        }
        if (activeChatScope.current !== attachmentScope) return
        if (selected.length > 0) {
          setAttachments((current) => {
            const next = [...current]
            for (const item of selected) {
              if (!next.some((existing) => existing.relativePath.toLowerCase() === item.relativePath.toLowerCase())) next.push(item)
            }
            return next
          })
        }
        setComposerNotice(rejected.length > 0 ? `${translate('Не удалось прикрепить файлы:')} ${rejected.join(', ')}` : null)
      } finally {
        if (activeChatScope.current === attachmentScope) setStagingAttachments(false)
      }
    })()
  }, [api, assistantTaskLocked, workspace, chatId, queueMode])

  const stop = useCallback(async () => {
    if (!api || !activeTaskId) return
    cancelRequestedTaskId.current = activeTaskId
    setStopRequested(true)
    setBusy(true)
    const outcome = await api.invoke('core.stopTask', { taskId: activeTaskId })
    setBusy(false)
    if (!outcome.ok) setCommandError(outcome.message)
  }, [activeTaskId, api])

  const resolveApproval = useCallback(
    async (granted: boolean, cancel = false) => {
      if (!api || !approval) return
      setBusy(true)
      try {
        const outcome = await api.invoke('core.resolveApproval', {
          approvalId: approval.approvalId,
          granted,
          idempotencyKey: `approval:${approval.approvalId}:${granted ? 'grant' : cancel ? 'cancel' : 'reject'}`,
          ...(granted ? {} : { rejectionReason: cancel ? 'cancelled_by_user' : 'rejected_by_user' }),
          cancel
        })
        if (!outcome.ok) setCommandError(outcome.message)
        else onApprovalResolved?.(approval.approvalId)
      } catch {
        setCommandError('Не удалось отправить решение в Core; запрос остаётся ожидающим.')
      } finally {
        setBusy(false)
      }
    },
    [api, approval, onApprovalResolved]
  )

  const personalChat = chatId === PERSONAL_CHAT_ID
  const connected = CONNECTED_STATES.includes(connection)
  const canQueue = queueMode && !assistantTaskLocked && !nativePilotSelected && !stopRequested && !busy && !queueBusy && !stagingAttachments && !goalMode && !webSearchEnabled && attachments.length === 0 && prompt.trim().length > 0 && !parseGoalSlashCommand(prompt).isGoalCommand
  const canStart = connected && !assistantTaskLocked && !busy && !queueBusy && !stagingAttachments && (canQueue || (!running && !hasPendingQueue && (prompt.trim().length > 0 || attachments.length > 0 && !goalMode)))
  // Use real queue admission eligibility, not just draft text, to decide which
  // action is safe. An inadmissible draft must never hide the active stop action.
  const composerStops = running && !canQueue
  const composerActionLabel = composerStops ? translate('Остановить задачу')
    : queueMode ? (locale === 'en' ? 'Queue task' : 'Добавить задачу в очередь') : translate('Запустить задачу')
  const composerActionHint = composerStops ? (stopRequested ? translate('Остановка задачи') : composerActionLabel)
    : `${composerActionLabel} · Enter ${translate('— отправить ·')} Shift + Enter ${translate('— новая строка ·')} Ctrl + V ${translate('— вставить файлы')}`
  // Запрос разрешения может прийти раньше любой другой записи ленты.
  const empty =
    entries.length === 0 && sentPrompt === null && visibleApproval === null && conversation.length === 0
  const scopedHistory = chatId === null ? chat === null : chat?.id === chatId || conversationLog?.conversationId === chatId
  const showHome = chatId === null && empty
  const showHistoryMarkers = !empty && scopedHistory && historyMarkers.length > 0
  const beforeSequence = projectedConversationEvents[0]?.sequence
  const hasOlderHistory = scopedHistory && beforeSequence !== undefined && beforeSequence > 1

  if (activeChatScope.current !== chatScope || (chatId !== null && !loadedNavigationChat)) {
    return <section className="chat chat--loading" aria-label={translate("Ход задачи")} aria-busy={activeChatScope.current !== chatScope || !chatOpenError}>
      <div className="chat-history-viewport"><div className="chat__scroll">
        <p role={activeChatScope.current === chatScope && chatOpenError ? 'alert' : 'status'}>{activeChatScope.current === chatScope && chatOpenError ? chatOpenError : translate('Загрузка чата…')}</p>
        {activeChatScope.current === chatScope && chatOpenError ? <button type="button" onClick={() => setChatOpenRetry(value => value + 1)}>{translate('Повторить')}</button> : null}
      </div></div>
      <div className="composer" aria-hidden="true" inert><div className="composer__content"><textarea disabled className="chat__loading-composer" placeholder={translate('Загрузка чата…')}/></div></div>
    </section>
  }

  return (
    <section className={`chat${showHome ? ' chat--empty' : ''}`} aria-label={translate("Ход задачи")}>
      {personalChat && delegationSource !== null && <PersonalProjectDelegationDialog key={delegationSource.taskId}
        sourceTaskId={delegationSource.taskId} initialObjective={delegationSource.objective} onClose={() => setDelegationSource(null)} onChatCreated={onChatTouched}
        {...(onDelegatedChatOpened ? {onOpenChat:onDelegatedChatOpened} : {})} />}
      <RecoveryBanner
        connection={connection}
        events={taskEvents}
        onOpenTask={() => {}}
        onPrepareContinuation={(previousTaskId) => {
          setPrompt(previous => (previous ? previous + '\n\n' : '') + `Продолжи задачу ${previousTaskId} с места остановки. Проверь уже выполненные действия и текущее состояние файлов. Не повторяй выполненные внешние действия. Используй выбранный режим доступа и запроси необходимые разрешения.
`)
          setComposerNotice('Проверь режим доступа и текст продолжения перед отправкой.')
          promptRef.current?.focus()
        }}
        showOpenTask={false}
      />
      <RoutingStatus events={taskEvents} connection={connection} everConnected={everConnected} />
      {conversationLog?.historyReady && conversationLog.sync.state === 'gap' ? (
        <p role="alert" className="shell__reason">{translate("История неполна, восстанавливаю пропущенные события…")}</p>
      ) : null}
      {conversationLog?.sync.state === 'conflict' ? (
        <p role="alert" className="shell__reason">{translate("Обнаружен конфликт последовательности истории.")}</p>
      ) : null}
      {conversationLog?.sync.state === 'cursor-expired' ? (
        <p role="alert" className="shell__reason">{translate("Старая часть истории свёрнута; загружаю доступный диапазон…")}</p>
      ) : null}
      <div className={`chat-history-viewport${empty ? ' chat-history-viewport--empty' : ''}${showHistoryMarkers ? ' chat-history-viewport--marked' : ''}`}>
      <div ref={scrollRef} className="chat__scroll" onScroll={handleTimelineScroll}>
        {showHome ? (
          <>
            <HomeScreen
              pendingApprovals={pendingApprovals}
              onOpenApprovals={onOpenApprovals}
              workspace={workspace}
              personalChat={personalChat}
              identityName={identityName}
              onOpenChat={onChatOpened}
              onPickSuggestion={setPrompt}
              suggestionsPlacement="after-composer"
              revision={chatRevision}
            />
          </>
        ) : empty ? (
          personalChat ? <div className="chat__empty-personal"><h2>{translate(PERSONAL_CHAT_TITLE)}</h2><p>{translate('Здесь можно общаться с Евой без проекта. История беседы сохраняется.')}</p></div> : <p role="status">{conversationLog?.historyReady === true || !connected ? translate('В этом чате пока нет сообщений.') : translate('Загрузка истории…')}</p>
        ) : (
          <>
            <ol className="chat__stream">
              {translate(renderedTimelineStart > 0 ? (
                <li className="chat__window-spacer" aria-hidden="true" style={{ height: `${renderedTimelineStart * TIMELINE_ITEM_HEIGHT_ESTIMATE_PX}px` }} />
              ) : null)}
              {translate(renderedTimelineItems)}
              {translate(renderedTimelineStart + renderedTimelineItems.length < timelineItems.length ? (
                <li className="chat__window-spacer" aria-hidden="true" style={{ height: `${(timelineItems.length - renderedTimelineStart - renderedTimelineItems.length) * TIMELINE_ITEM_HEIGHT_ESTIMATE_PX}px` }} />
              ) : null)}

              {visibleApproval ? (
                <li className="approval task-timeline__approval" role="alert">
                  <strong>{translate("Нужно разрешение:")} {translate(visibleApproval.toolName)}</strong>
                  <span>{translate(visibleApproval.permission)} · {translate(visibleApproval.scope)}</span>
                  <strong>{visibleApproval.preview.summary}</strong>
                  {visibleApproval.preview.command ? <code>{translate("Команда:")}{visibleApproval.preview.command}</code> : null}
                  {visibleApproval.preview.cwd ? <code>cwd: {visibleApproval.preview.cwd}</code> : null}
                  {visibleApproval.preview.path ? <code>{translate("Файл:")}{visibleApproval.preview.path}</code> : null}
                  {visibleApproval.preview.details ? <pre className="approval__details">{visibleApproval.preview.details}</pre> : null}
                  {visibleApproval.preview.truncated ? <small>{translate("Preview ограничен по размеру.")}</small> : null}
                  <div>
                    <button type="button" onClick={() => void resolveApproval(true)} disabled={busy}>{translate("Разрешить")}</button>
                    <button type="button" onClick={() => void resolveApproval(false)} disabled={busy}>{translate("Отклонить")}</button>
                    <button type="button" onClick={() => void resolveApproval(false, true)} disabled={busy}>{translate("Отменить")}</button>
                  </div>
                </li>
              ) : null}
            </ol>
          </>
        )}
      </div>
      {showHistoryMarkers ? (
        <nav className="chat-history-rail" aria-label={locale === 'en' ? 'Navigate loaded messages' : 'Навигация по загруженным сообщениям'}
          onKeyDown={(event) => {
            if (!(event.target instanceof HTMLButtonElement)) return
            const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'))
            const index = buttons.indexOf(event.target)
            if (index < 0) return
            const next = event.key === 'ArrowUp' ? Math.max(0, index - 1)
              : event.key === 'ArrowDown' ? Math.min(buttons.length - 1, index + 1)
              : event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : -1
            if (next < 0) return
            event.preventDefault()
            buttons[next]?.focus()
          }}>
          {hasOlderHistory ? (
            <button type="button" className="chat-history-rail__older" disabled={loadingOlderHistory}
              title={locale === 'en' ? 'Load earlier messages' : 'Загрузить предыдущие сообщения'}
              aria-label={locale === 'en' ? 'Load earlier messages' : 'Загрузить предыдущие сообщения'}
              onClick={() => { followLiveRef.current = false; loadOlderHistory() }}>
              <span aria-hidden="true">↑</span>
            </button>
          ) : null}
          <div className="chat-history-rail__track">
            {historyMarkers.map((marker, index) => {
              const previousIndex = index === 0 ? 0 : historyMarkers[index - 1]!.index
              const preview = marker.preview || (locale === 'en' ? 'Attachments' : 'Вложения')
              const label = `${index + 1}. ${preview}`
              return (
                <div key={marker.key} className="chat-history-rail__slot" style={{ flexGrow: Math.max(0, marker.index - previousIndex) }}>
                  <button type="button" className="chat-history-rail__marker" data-history-marker
                    aria-label={label}
                    title={`${marker.time} · ${label}`}
                    onClick={() => jumpToHistoryMessage(marker.key)} />
                </div>
              )
            })}
            <span className="chat-history-rail__tail" aria-hidden="true"
              style={{ flexGrow: Math.max(0, timelineItems.length - 1 - historyMarkers.at(-1)!.index) }} />
          </div>
        </nav>
      ) : null}
      </div>

      <HumanChatQuestions connection={connection} />

      <div className="composer">
        <PinnedGoalBar
          connection={connection}
          events={events}
          workspace={workspace}
          chatId={chatId}
          taskRunning={running}
          disabled={busy || queueBusy || running || hasPendingQueue || assistantTaskLocked}
          onRunGoal={async (goalId, objective) => {
            await launchTask(objective, goalId)
          }}
        />
        <div className="composer__content">
          <div className="composer__eva-stage">
            <EvaCompanion prominent={showHome} appearance={companionAppearance}
              mood={evaMood(connected, running, activeTaskId, taskEvents, Boolean(visibleApproval))}
              {...(hasJournal ? { journalOpen, onJournalToggle: () => setJournalOpen(!journalOpen) } : {})} />
            {hasJournal ? (
              <ActivityLine key={selectedJournalTaskId} calls={journalCalls} running={journalRunning && journalCalls.some(call => call.running)}
                active={journalRunning && !visibleApproval} journal={true} open={journalOpen} onOpenChange={setJournalOpen}
                executionDetails={journalEvents.length > 0 ? <AgentExecutionDetails events={journalEvents}
                  transcriptTools={journalCalls.map(call => call.tool)} embedded /> : undefined} />
            ) : null}
            {hasJournal && selectedJournalTaskId !== defaultJournalTaskId ? (
              <button type="button" className="composer__journal-current" onClick={() => setJournalSelection(null)}>
                {translate('К текущей задаче')}
              </button>
            ) : null}
          </div>
          <div className="composer__inner">
          <div className="composer__box">
            <div className="composer__prompt-row">
              <input
                ref={fileInputRef}
                className="visually-hidden"
                type="file"
                multiple
                tabIndex={-1}
                aria-hidden="true"
                onChange={(event) => {
                  selectFiles(Array.from(event.target.files ?? []))
                  event.target.value = ''
                }}
              />
              <label htmlFor="task-prompt" className="visually-hidden">{translate("Задача")}</label>
              <textarea
                id="task-prompt"
                ref={promptRef}
                value={prompt}
                onChange={(event) => setPrompt(event.target.value)}
                onPaste={(event) => {
                  const files = Array.from(event.clipboardData.files)
                  if (files.length === 0) return
                  event.preventDefault()
                  selectFiles(files)
                }}
                onKeyDown={(event) => {
                  if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
                    event.preventDefault()
                    if (canStart) void start()
                  }
                }}
                placeholder={assistantTaskLocked ? (locale === 'en' ? 'API-owned chat · tasks come through the connection' : 'API-чат · задачи поступают через подключение') : goalMode
                  ? translate("Опиши цель — Ева закрепит её и будет выполнять до конца…")
                  : translate(personalChat ? "Напиши Еве…" : "Опиши задачу для агента или /goal <цель>…")}
                disabled={assistantTaskLocked || !connected || busy || queueBusy}
                rows={1}
              />
            </div>
          </div>
          <div className="composer__tools" aria-label={translate("Инструменты")}>
            <button
              type="button"
              className="composer__tool"
              disabled={!connected || busy || queueBusy || queueMode || assistantTaskLocked || !workspace}
              title={!workspace ? translate("Сначала выбери проект") : translate("Прикрепить любые файлы")}
              aria-label={translate("Прикрепить файлы")}
              onClick={() => fileInputRef.current?.click()}
            >
              <ComposerIcon name="plus" />
              <span>{translate("Прикрепить файлы")}</span>
            </button>
            <button
              type="button"
              className={`composer__tool${goalMode ? ' composer__tool--active' : ''}`}
              disabled={!connected || busy || queueBusy || (queueMode && !goalMode) || assistantTaskLocked || !workspace}
              aria-label={translate("Режим цели")}
              aria-pressed={goalMode}
              title={!workspace ? translate("Сначала выбери проект") : translate("Поставить цель: закрепить в чате и выполнять до полного завершения")}
              onClick={() => setGoalMode((value) => !value)}
            >
              <ComposerIcon name="target" />
              <span>{translate("Режим цели")}</span>
            </button>
            <button
              type="button"
              className={`composer__tool${webSearchEnabled ? ' composer__tool--active' : ''}`}
              disabled={!connected || busy || queueBusy || (queueMode && !webSearchEnabled) || assistantTaskLocked}
              aria-label={translate("Веб-поиск")}
              aria-pressed={webSearchEnabled}
              title={translate("Попросить Core использовать веб-поиск для этого запроса")}
              onClick={() => setWebSearchEnabled((value) => !value)}
            >
              <ComposerIcon name="globe" />
              <span>{translate("Веб-поиск")}</span>
            </button>
            <span className="composer__send-wrap" title={composerActionHint}>
              <button
                type="button"
                className={`composer__tool composer__tool--send${composerStops ? ' composer__tool--stop' : ''}`}
                aria-label={composerActionLabel}
                title={composerActionHint}
                disabled={composerStops ? stopRequested || !connected : !canStart}
                onClick={() => {
                  if (composerStops) {
                    if (!stopRequested && connected) void stop()
                  } else if (canStart) void start()
                }}
              >
                <UiIcon name={composerStops ? 'stop' : 'arrow-up'} size={17} className="composer__icon" />
              </button>
            </span>
          </div>

          {attachments.length > 0 ? (
            <div className="composer__attachments" aria-label={translate("Прикреплённые файлы")}>
              {attachments.map((attachment) => (
                <span className={`composer__attachment${attachment.previewUrl ? ' composer__attachment--image' : ''}`} key={attachment.relativePath}>
                  {attachment.previewUrl ? <img src={attachment.previewUrl} alt="" /> : <span className="composer__attachment-icon" aria-hidden="true">▤</span>}
                  <span title={attachment.name}>{attachment.name}</span>
                  <button
                    type="button"
                    aria-label={`Удалить файл ${attachment.name}`}
                    onClick={() => setAttachments((current) => current.filter((item) => item.relativePath !== attachment.relativePath))}
                  >
                    <UiIcon name="x" size={14} />
                  </button>
                </span>
              ))}
            </div>
          ) : null}
          {webSearchEnabled ? <p className="composer__mode-hint" role="status">{translate("Веб-поиск включён для следующего запроса.")}</p> : null}
          {goalMode ? <p className="composer__mode-hint" role="status">{translate("Режим цели: задача закрепится в чате и будет выполняться до конца.")}</p> : null}
          {composerNotice ? <p className="composer__mode-hint" role="status">{translate(composerNotice)}</p> : null}


          <div className="composer__footer">
            <div className="composer__footer-start composer__settings-left" aria-label={translate("Исполнитель задачи")}>
              {assistantTaskLocked ? (
                <div className="composer__control-group" title={assistantModel ? (locale === 'en' ? 'Last confirmed model: ' : 'Последняя подтверждённая модель: ') + [assistantModel.provider ? translate(assistantModel.provider) : (locale === 'en' ? 'Provider not confirmed' : 'Провайдер не подтверждён'), assistantModelLabel(assistantModel.model)].join(" · ") : translate("Провайдер, модель и рассуждения определяются ядром для этой задачи.")}>
                  <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="box" /></span>
                  <span>{assistantModel ? [assistantModel.provider ? translate(assistantModel.provider) : null, assistantModelLabel(assistantModel.model)].filter(Boolean).join(" · ")
                    : signedTurn.activeTaskId ? (locale === 'en' ? 'Model not confirmed yet' : 'Модель пока не подтверждена')
                    : signedTurn.pendingTaskId ? (locale === 'en' ? 'API task waiting for dispatch' : 'API-задача ожидает запуска')
                    : signedTurn.hasTerminal ? (locale === 'en' ? 'No confirmed active API task' : 'Нет подтверждённой активной API-задачи')
                    : (locale === 'en' ? 'API task status not confirmed' : 'Статус API-задачи не подтверждён')}</span>
                </div>
              ) : <>
                <div className="composer__control-group composer__control-group--provider" title={translate("Исполнитель")}>
                  <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="box" /></span>
                  <ChatProviderPicker
                    perChat
                    connection={connection}
                    value={providerMode}
                    profileId={chatProfileId}
                    onChange={handleChatProviderChange}
                    disabled={busy}
                    nativeSelected={nativePilotSelected}
                    nativeAvailable={nativeUnavailableReason === undefined}
                    {...(nativeUnavailableReason === undefined ? {} : { nativeUnavailableReason })}
                    onNativeChange={selected => setNativePilotScope(selected ? chatScope : null)}
                  />
                </div>
                {nativePilotSelected ? <>
                  <div className="composer__control-group composer__control-group--model" aria-label={translate('Модель Antigravity')} title={translate('Пилот Carbon / Medium')}>
                    <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="sparkles" /></span>
                    <span>{translate('Carbon / Medium')}</span>
                  </div>
                  <div className="composer__control-group composer__control-group--effort" title={translate('Рассуждения')}>
                    <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="sparkles" /></span>
                    <span>{translate('Средний уровень')}</span>
                  </div>
                </> : <>
                  <div className="composer__control-group composer__control-group--model" title={translate("Модель")}>
                    <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="sparkles" /></span>
                    <ModelPicker
                      connection={connection}
                      events={events}
                      provider={providerMode}
                      profileId={chatProfileId}
                      selectedModel={chatModel}
                      onSelectChatModel={handleChatModelChange}
                      use="agent"
                    />
                  </div>
                  <div className="composer__control-group composer__control-group--effort" title={translate("Рассуждения")}>
                    <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="sparkles" /></span>
                    <ThinkingEffortPicker value={chatThinkingLevel} disabled={busy || !connected} onChange={handleChatThinkingChange} />
                  </div>
                </>}
              </>}
            </div>
            <div className="composer__footer-end" aria-label={translate("Безопасность задачи")}>
              {(!assistantTaskLocked || (chat?.id === chatId && chat.session?.permissionMode === 'read_only')) && (
                <div className="composer__control-group composer__control-group--security composer__control-group--access" title={translate("Доступ")}>
                  <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="lock" /></span>
                  {nativePilotSelected
                    ? <span role="status">{translate('Windows подтверждение — на каждый запрос')}</span>
                    : <PermissionModePicker
                        connection={connection}
                        workspace={workspace}
                        {...(assistantTaskLocked ? { lockedMode: 'read_only' as const } : {})}
                        open={toolsMenuOpen}
                        onOpenChange={setToolsMenuOpen}
                        onModeChange={setActiveWorkspacePermission}
                      />}
                </div>
              )}
              {workspace !== null && chatId !== HIVE_SYSTEM_CHAT_ID ? (
                <div className="composer__control-group composer__control-group--security composer__control-group--isolation" title={translate("Изоляция")}>
                  <span className="composer__control-icon" aria-hidden="true"><ComposerIcon name="git-branch" /></span>
                  <IsolationModePicker
                    key={assistantTaskLocked ? 'assistant-task' : 'workspace'}
                    value={assistantTaskLocked ? 'shared_workspace' : chatIsolationMode}
                    disabled={assistantTaskLocked || busy || !connected || nativePilotSelected}
                    onChange={handleChatIsolationChange}
                  />
                </div>
              ) : null}
            </div>
            {!connected ? <p className="shell__reason">{translate("Core недоступен: запуск и управление задачей приостановлены.")}</p> : null}
            </div>
            {!assistantTaskLocked && !nativePilotSelected && providerMode === 'literouter' ? <LiteRouterChatQuota connection={connection}
              events={events} summary={providerSummary} model={chatModel} running={running} /> : null}
          </div>

          {commandError ? <p role="alert" className="shell__reason">{translate(commandError)}</p> : null}
          </div>
        </div>
        {showHome && !personalChat && workspace !== null ? <HomeSuggestions onPickSuggestion={setPrompt} /> : null}
        {!connected ? <div className="composer__status composer__status--offline" role="status" aria-live="polite">
          <span className="composer__status-dot" aria-hidden="true" />
          <span>{translate('Core недоступен')}</span>
        </div> : null}
    </section>
  )
}

export function parseGoalSlashCommand(
  rawPrompt: string
): { readonly isGoalCommand: true; readonly objective: string } | { readonly isGoalCommand: false } {
  const match = rawPrompt.trim().match(/^\/goal(?:\s+([\s\S]*))?$/i)
  if (!match) return { isGoalCommand: false }
  return { isGoalCommand: true, objective: (match[1] ?? '').trim() }
}

function composeTaskPrompt(prompt: string, attachments: readonly ComposerAttachment[], webSearchEnabled: boolean): string {
  const sections = prompt.length > 0 ? [prompt] : []
  if (attachments.length > 0) {
    sections.push(`Прикреплённые файлы:\n${attachments.map((attachment) => `- ${attachment.relativePath}`).join('\n')}\nИзучи вложения по указанным путям и используй их как контекст задачи. Для изображений анализируй само изображение.`)
  }
  if (webSearchEnabled) {
    sections.push('Для этой задачи используй веб-поиск и актуальные внешние источники, если они доступны; укажи использованные источники в ответе.')
  }
  return sections.join('\n\n')
}

async function imagePreviewUrl(file: File): Promise<string | undefined> {
  const extension = file.name.split('.').pop()?.toLowerCase()
  if (!['png', 'jpg', 'jpeg', 'webp'].includes(extension ?? '') || !['', 'image/png', 'image/jpeg', 'image/webp'].includes(file.type)) return undefined
  return createAttachmentThumbnail(file)
}

function isImageAttachmentPath(filePath: string): boolean {
  const extension = filePath.split(/[\\/]/u).pop()?.split('.').pop()?.toLowerCase()
  return ['png', 'jpg', 'jpeg', 'webp'].includes(extension ?? '')
}

async function createAttachmentThumbnail(blob: Blob): Promise<string | undefined> {
  let bitmap: ImageBitmap | undefined
  try {
    bitmap = await createImageBitmap(blob)
    const scale = Math.min(1, 480 / bitmap.width, 360 / bitmap.height)
    const canvas = document.createElement('canvas')
    canvas.width = Math.max(1, Math.round(bitmap.width * scale))
    canvas.height = Math.max(1, Math.round(bitmap.height * scale))
    const context = canvas.getContext('2d')
    if (!context) return undefined
    context.drawImage(bitmap, 0, 0, canvas.width, canvas.height)
    return canvas.toDataURL('image/webp', 0.78)
  } catch {
    return undefined
  } finally {
    bitmap?.close()
  }
}

function dataUrlToBlob(value: string): Blob {
  const comma = value.indexOf(',')
  const mimeType = value.slice(5, value.indexOf(';'))
  const binary = atob(value.slice(comma + 1))
  const bytes = new Uint8Array(binary.length)
  for (let index = 0; index < binary.length; index += 1) bytes[index] = binary.charCodeAt(index)
  return new Blob([bytes], { type: mimeType })
}

function attachmentCardsFromPrompt(prompt: string): readonly ComposerAttachment[] {
  const section = prompt.split('Прикреплённые файлы:')[1]?.split('\n\n')[0]
  if (!section) return []
  return section.split('\n').flatMap((line) => {
    const relativePath = line.trim().replace(/^-\s*/, '')
    if (!relativePath || relativePath === line.trim()) return []
    const name = relativePath.split(/[\\/]/u).pop() || relativePath
    const previewUrl = attachmentPreviewCache.get(relativePath)
    return [{ name, relativePath, ...(previewUrl ? { previewUrl } : {}) }]
  })
}

function displayUserPrompt(prompt: string): string {
  return (prompt.split('\n\nПрикреплённые файлы:')[0] ?? '').trim()
}

function AttachmentCards({ attachments }: { readonly attachments: readonly ComposerAttachment[] }): React.JSX.Element {
  return <div className="message__attachments" aria-label={translate('Прикреплённые файлы')}>
    {attachments.map((attachment) => <span className="message__attachment" key={attachment.relativePath} title={attachment.name}>
      {attachment.previewUrl ? <img src={attachment.previewUrl} alt={attachment.name} /> : <span aria-hidden="true">▤</span>}
      {!attachment.previewUrl ? <small>{attachment.name}</small> : null}
    </span>)}
  </div>
}

function relativeWorkspacePath(workspace: string, filePath: string): string | null {
  const normalize = (value: string): string => value.replaceAll('\\', '/').replace(/\/+$/, '')
  const root = normalize(workspace)
  const candidate = normalize(filePath)
  const prefix = `${root}/`
  if (candidate.toLowerCase() === root.toLowerCase() || !candidate.toLowerCase().startsWith(prefix.toLowerCase())) return null
  const relative = candidate.slice(prefix.length)
  return relative.length > 0 && !relative.split('/').includes('..') ? relative : null
}

type ComposerIconName = 'box' | 'folder' | 'git-branch' | 'globe' | 'link' | 'lock' | 'plus' | 'sparkles' | 'target'

function ComposerIcon({ name, className = '' }: { readonly name: ComposerIconName; readonly className?: string }): React.JSX.Element {
  return <UiIcon name={name} size={16} className={`composer__icon${className.length > 0 ? ` ${className}` : ''}`} />
}

function renderTranscriptEntry(
  entry: ReturnType<typeof buildTranscript>['entries'][number],
  keySuffix: string,
  entryTimes: React.MutableRefObject<Map<string, number>>,
  copiedMessageId: string | null,
  onCopy: (id: string) => void,
  onReportError?: () => void,
  compact = false,
  onDelegateAnswer?: (selected?:string) => void,
  typingStartedAt?: number,
  onTypingFrame?: () => void
): React.JSX.Element | null {
  if (entry.kind === 'approval') {
    return (
      <li key={`${entry.kind}-${entry.id}-${keySuffix}`} className="message message--note" data-testid="approval-history-entry">
        <strong>{translate('Запрос подтверждения')}</strong>
        <span>{translate(entry.summary)} · {translate(entry.toolName)}</span>
      </li>
    )
  }
  if (entry.kind === 'activity') return null
  if (entry.kind === 'stopped') {
    return (
      <li key={`${entry.kind}-${entry.id}-${keySuffix}`} className="message message--note">
        <span className="message__note">{translate("Задача остановлена")}</span>
      </li>
    )
  }
  const messageId = `${entry.kind}-${entry.id}-${keySuffix}`
  return (
    <TranscriptMessage
      key={messageId}
      kind={entry.kind}
      id={messageId}
      text={entry.text}
      failed={entry.kind === 'result' && entry.failed}
      compact={compact}
      terminalStatus={entry.kind === 'result' ? entry.terminalStatus : undefined}
      entryTimes={entryTimes}
      copied={copiedMessageId === messageId}
      onCopy={onCopy}
      onReportError={onReportError}
      onDelegateAnswer={onDelegateAnswer}
      typingStartedAt={typingStartedAt}
      onTypingFrame={onTypingFrame}
    />
  )
}

interface TranscriptMessageProps {
  readonly kind: 'agent' | 'result'
  readonly id: string
  readonly text: string
  readonly failed: boolean
  readonly compact: boolean
  readonly terminalStatus?: 'success' | 'partial' | 'budget_exhausted' | 'waiting_for_ci' | undefined
  readonly entryTimes: React.MutableRefObject<Map<string, number>>
  readonly copied: boolean
  readonly onCopy: (id: string) => void
  readonly onReportError?: (() => void) | undefined
  readonly onDelegateAnswer?: ((selected?:string)=>void) | undefined
  readonly typingStartedAt?: number | undefined
  readonly onTypingFrame?: (() => void) | undefined
}

const TranscriptMessage = memo(function TranscriptMessage({
  kind,
  id,
  text,
  failed,
  compact,
  terminalStatus,
  entryTimes,
  copied,
  onCopy,
  onReportError,
  onDelegateAnswer,
  typingStartedAt,
  onTypingFrame
}: TranscriptMessageProps): React.JSX.Element {
  useAppLocale()
  const incomplete = terminalStatus === 'partial' || terminalStatus === 'budget_exhausted' || terminalStatus === 'waiting_for_ci'
  return (
    <li
      className={`message message--agent${compact ? ' message--compact-fragment' : ''}${kind === 'result' && failed && !incomplete ? ' message--error' : ''}`}
    >
      <div className="message__bubble">
        {terminalStatus === 'partial' ? <strong className="message__note message__note--pending">{translate('Частичный результат')}</strong> : null}
        {terminalStatus === 'waiting_for_ci' ? <strong className="message__note message__note--pending">{translate('Ожидание CI')}</strong> : null}
        {terminalStatus === 'budget_exhausted' ? <strong className="message__note message__note--pending">{translate('Бюджет исчерпан')}</strong> : null}
        <TypewriterMarkdown text={text} startedAt={typingStartedAt} onFrame={onTypingFrame} />
        {!failed && terminalStatus !== 'waiting_for_ci' && onDelegateAnswer ? (
          <button type="button" className="message__journal-link" onMouseDown={event=>event.preventDefault()}
            onClick={event=>{
              const bubble = event.currentTarget.closest('.message__bubble')
              const selection = window.getSelection()
              const selected = selection && bubble?.contains(selection.anchorNode) && bubble.contains(selection.focusNode)
                ? delegationDraft(selection.toString()) : ''
              onDelegateAnswer(selected || undefined)
            }}>{translate('Передать ответ в проект')}</button>
        ) : null}
        {kind === 'result' && (failed || terminalStatus === 'partial' || terminalStatus === 'budget_exhausted') && onReportError ? (
          <button type="button" className="message__report-error" onClick={onReportError}>{translate('Отправить ошибку в GitHub')}</button>
        ) : null}
      </div>
      <MessageActions
        id={id}
        text={text}
        atMs={messageTime(entryTimes, id)}
        copied={copied}
        onCopy={onCopy}
      />
    </li>
  )
}, (previous, next) =>
  previous.kind === next.kind
  && previous.id === next.id
  && previous.text === next.text
  && previous.failed === next.failed
  && previous.compact === next.compact
  && previous.terminalStatus === next.terminalStatus
  && previous.entryTimes === next.entryTimes
  && previous.copied === next.copied
  && previous.onCopy === next.onCopy
  && previous.onReportError === next.onReportError
  && previous.onDelegateAnswer === next.onDelegateAnswer
  && previous.typingStartedAt === next.typingStartedAt
  && previous.onTypingFrame === next.onTypingFrame
)

function messageTime(times: React.MutableRefObject<Map<string, number>>, id: string): number {
  const existing = times.current.get(id)
  if (existing !== undefined) {
    times.current.delete(id)
    times.current.set(id, existing)
    return existing
  }
  const now = Date.now()
  times.current.set(id, now)
  while (times.current.size > 256) {
    const oldest = times.current.keys().next().value
    if (oldest === undefined) break
    times.current.delete(oldest)
  }
  return now
}

function payloadText(payload: unknown, key: string): string {
  if (typeof payload !== 'object' || payload === null) return ''
  const value = (payload as Record<string, unknown>)[key]
  return typeof value === 'string' ? value : ''
}

interface MessageActionsProps {
  readonly id: string
  readonly text: string
  readonly atMs: number | null
  readonly copied: boolean
  readonly onCopy: (id: string) => void
}

function MessageActions({ id, text, atMs, copied, onCopy }: MessageActionsProps): React.JSX.Element {
  const api = useShellApi()
  const copyResetTimer = useRef<number | null>(null)

  useEffect(() => {
    return () => {
      if (copyResetTimer.current === null) return
      window.clearTimeout(copyResetTimer.current)
      copyResetTimer.current = null
    }
  }, [])

  return (
    <div className="message__actions">
      <button
        type="button"
        className="message__copy"
        aria-label={copied ? translate("Сообщение скопировано") : translate("Скопировать сообщение")}
        title={copied ? translate("Скопировано") : translate("Скопировать")}
        onClick={() => {
          if (!api) return
          void api.writeClipboardText(text).then((ok) => {
            if (!ok) return
            onCopy(id)
            if (copyResetTimer.current !== null) window.clearTimeout(copyResetTimer.current)
            copyResetTimer.current = window.setTimeout(() => {
              copyResetTimer.current = null
              onCopy('')
            }, 1400)
          })
        }}
      >
        <UiIcon name={copied ? 'check' : 'copy'} size={13} />
      </button>
      {atMs !== null ? <time dateTime={new Date(atMs).toISOString()}>{translate(formatMessageTime(atMs))}</time> : null}
    </div>
  )
}

function formatMessageTime(atMs: number): string {
  return formatTime(atMs)
}

function makeTaskId(): string {
  if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') return crypto.randomUUID()
  return `task-${Date.now()}-${Math.random().toString(16).slice(2)}`
}
