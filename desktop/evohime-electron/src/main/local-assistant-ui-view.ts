import { randomUUID } from 'node:crypto'
import type { BrowserWindow, IpcMainInvokeEvent, WebFrameMain } from 'electron'
import type { CoreEvent, ShellEvent, ShellState, UiViewTarget } from '@shared/api'
import { EVENT_CHANNEL } from '@shared/channels'
import type { ChatStore } from './chat-store'
import type { CorePipeClient } from './ipc/pipe-client'
import type { WorkspaceService } from './workspace-service'

/** Private authenticated owner replies: never broadcast or retain in diagnostics. */
export const OWNER_UI_VIEW_REPLY = 'local_assistant_owner_ui_view.result'
const CAPABILITY = 'local_assistant_ui_view'
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const PROJECT = /^shell-project-[0-9a-f]{64}$/
const DIGEST = /^[0-9a-f]{64}$/
const VIEW_NAMES = ['scheduled', 'operations', 'listening', 'hive', 'settings', 'chat', 'chat_context', 'chat_summary'] as const
type View = typeof VIEW_NAMES[number]
type Outcome = 'applied' | 'blocked' | 'stale'
type Reply = { request_id: string; accepted: boolean; result?: unknown }

type Target = UiViewTarget
interface Lease {
  connection_id: string
  operation_id: string
  grant_revision: number
  view: View
  chat_id: string | null
  project_id: string | null
  identity_digest: string | null
  project_version: number | null
  view_generation: string
  lease_expires_at_ms: number
  lease: string
}

interface PendingView {
  readonly lease: Lease
  readonly target: Target
  readonly window: BrowserWindow
  readonly frame: WebFrameMain
  readonly epoch: number
  readonly finish: (outcome: Outcome | null) => void
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null
}
function onlyKeys(x: Record<string, unknown>, keys: readonly string[]): boolean {
  return Object.keys(x).length === keys.length && keys.every(key => Object.prototype.hasOwnProperty.call(x, key))
}
function uuid(x: unknown): x is string { return typeof x === 'string' && UUID.test(x) }
function idWithPrefix(x: unknown, prefix: string): x is string {
  return typeof x === 'string' && x.startsWith(prefix) && uuid(x.slice(prefix.length))
}
function positiveInteger(x: unknown): x is number { return typeof x === 'number' && Number.isSafeInteger(x) && x > 0 }
function viewName(x: unknown): x is View {
  return typeof x === 'string' && (VIEW_NAMES as readonly string[]).includes(x)
}
function isChatView(view: View): boolean { return view === 'chat' || view === 'chat_context' || view === 'chat_summary' }
export function parseOwnerUiViewLease(value: unknown, now = Date.now()): Lease | null {
  const x = record(value)
  if (!x || !onlyKeys(x, ['connection_id', 'operation_id', 'grant_revision', 'view', 'chat_id', 'project_id',
    'identity_digest', 'project_version', 'view_generation', 'lease_expires_at_ms', 'lease'])
    || !idWithPrefix(x.connection_id, 'local-assistant-') || !uuid(x.operation_id) || !uuid(x.lease)
    || !uuid(x.view_generation) || !positiveInteger(x.grant_revision) || !viewName(x.view)
    || !positiveInteger(x.lease_expires_at_ms) || x.lease_expires_at_ms <= now || x.lease_expires_at_ms > now + 15_000) return null
  if (isChatView(x.view)) {
    if (!idWithPrefix(x.chat_id, 'local-assistant-chat-') || typeof x.project_id !== 'string'
      || !PROJECT.test(x.project_id) || typeof x.identity_digest !== 'string' || !DIGEST.test(x.identity_digest)
      || !positiveInteger(x.project_version)) return null
  } else if (x.chat_id !== null || x.project_id !== null || x.identity_digest !== null || x.project_version !== null) return null
  return x as unknown as Lease
}

function targetOf(lease: Lease): Target {
  switch (lease.view) {
    case 'chat': case 'chat_context': case 'chat_summary':
      if (lease.chat_id === null) throw new Error('Invalid chat view lease')
      return { view: lease.view, chatId: lease.chat_id }
    default:
      if (lease.chat_id !== null) throw new Error('Invalid global view lease')
      return { view: lease.view }
  }
}
function targetMatches(target: Target, raw: unknown): boolean {
  const x = record(raw)
  return x !== null && onlyKeys(x, target.chatId === undefined ? ['view'] : ['view', 'chatId'])
    && x.view === target.view && x.chatId === target.chatId
}
function samePath(a: string | null, b: string): boolean {
  return a !== null && a.toLowerCase() === b.toLowerCase()
}

/**
 * Installed owner Shell only. Core's signed request is redeemed immediately
 * before delivery to the real, currently visible main renderer. The local
 * acknowledgment matches one pending operation, frame and target; no shell
 * command, permission write, navigation retry or raw chat data is exposed.
 */
export class LocalAssistantUiView {
  private timer: NodeJS.Timeout | null = null
  private busy = false
  private stopped = false
  private unsupported = false
  private epoch = 0
  private connectionWasLive = false
  private pending: PendingView | null = null
  private settingsReceipt: { connectionId: string; grantRevision: number; operationId: string; generation: string; window: BrowserWindow; frame: WebFrameMain; epoch: number } | null = null
  private cancelRequest: (() => void) | null = null

  constructor(
    private readonly client: CorePipeClient,
    private readonly workspaces: WorkspaceService,
    private readonly chats: ChatStore,
    private readonly getWindow: () => BrowserWindow | null
  ) {}

  private readonly onState = (state: ShellState): void => {
    if (state.connection === 'connected' && state.capabilities.includes(CAPABILITY)) return
    this.connectionWasLive = false
    this.settingsReceipt = null
    this.epoch++
    this.cancelRequest?.()
    this.pending?.finish(null)
  }

  start(): void {
    if (this.timer || this.stopped) return
    this.client.on('state', this.onState)
    this.timer = setInterval(() => { void this.pollOnce().catch(() => undefined) }, 3000)
    this.timer.unref?.()
  }
  stop(): void {
    this.stopped = true
    this.settingsReceipt = null
    this.epoch++
    if (this.timer) clearInterval(this.timer)
    this.timer = null
    this.client.removeListener('state', this.onState)
    this.cancelRequest?.()
    this.pending?.finish(null)
  }

  private live(epoch: number): boolean {
    return !this.stopped && epoch === this.epoch && this.client.state.connection === 'connected'
      && this.client.state.capabilities.includes(CAPABILITY)
  }
  private fresh(lease: Lease, epoch: number): boolean {
    return this.live(epoch) && Date.now() < lease.lease_expires_at_ms
  }

  private readyWindow(window: BrowserWindow | null): window is BrowserWindow {
    try {
      return window !== null && window === this.getWindow() && !window.isDestroyed()
        && window.isVisible() && !window.isMinimized() && window.isEnabled()
        && !window.webContents.isDestroyed() && !window.webContents.isCrashed()
        && !window.webContents.isLoadingMainFrame()
        && !window.getChildWindows().some(child => !child.isDestroyed() && child.isVisible() && child.isModal())
    } catch { return false }
  }

  private request(operation: string, connection: string, revision: number, body: unknown, timeoutMs: number, epoch: number): Promise<Reply | null> {
    if (!this.live(epoch) || timeoutMs <= 0) return Promise.resolve(null)
    const requestId = randomUUID()
    return new Promise(resolve => {
      let finished = false
      const finish = (value: Reply | null): void => {
        if (finished) return
        finished = true
        clearTimeout(timer)
        this.client.removeListener('core-event', receive)
        if (this.cancelRequest === cancel) this.cancelRequest = null
        resolve(value)
      }
      const cancel = (): void => finish(null)
      const receive = (event: CoreEvent): void => {
        if (!this.live(epoch) || event.eventType !== OWNER_UI_VIEW_REPLY || event.sequenceId !== 0 || event.payload.length > 8_192) return
        try {
          const value = record(JSON.parse(event.payload))
          if (value?.request_id === requestId && typeof value.accepted === 'boolean') finish(value as unknown as Reply)
        } catch { /* malformed or unrelated response is not a receipt */ }
      }
      const timer = setTimeout(cancel, timeoutMs)
      this.cancelRequest = cancel
      this.client.on('core-event', receive)
      if (!this.client.sendConnectedOnly({ requestId, remoteConversationChannels: {
        schemaVersion: 1, operation, connectionId: connection, expectedVersion: revision,
        idempotencyKey: requestId, payload: body === null ? Buffer.alloc(0) : Buffer.from(JSON.stringify(body), 'utf8')
      }})) finish(null)
    })
  }

  private async authorize(lease: Lease, epoch: number): Promise<Lease | null> {
    const reply = await this.request('local_bridge.owner_ui_view_authorize', lease.connection_id, lease.grant_revision, {
      operation_id: lease.operation_id, view_generation: lease.view_generation, lease: lease.lease
    }, lease.lease_expires_at_ms - Date.now(), epoch)
    const value = record(reply?.result)
    const expiry = value?.lease_expires_at_ms
    const now = Date.now()
    if (!this.fresh(lease, epoch) || reply?.accepted !== true || value?.schema_version !== 1
      || value.operation_id !== lease.operation_id || value.view_generation !== lease.view_generation || value.state !== 'authorized'
      || !positiveInteger(expiry) || expiry <= now || expiry > lease.lease_expires_at_ms || expiry > now + 5_000) return null
    return { ...lease, lease_expires_at_ms: expiry }
  }

  private async sendAck(lease: Lease, outcome: Outcome, epoch: number): Promise<boolean> {
    if (!this.fresh(lease, epoch)) return false
    const reply = await this.request('local_bridge.owner_ui_view_ack', lease.connection_id, lease.grant_revision, {
      operation_id: lease.operation_id, view_generation: lease.view_generation, lease: lease.lease, outcome
    }, lease.lease_expires_at_ms - Date.now(), epoch)
    const result = record(reply?.result)
    return this.live(epoch) && reply?.accepted === true && result?.schema_version === 1
      && result.operation_id === lease.operation_id && result.view_generation === lease.view_generation
      && result.view === lease.view && result.chat_id === lease.chat_id && result.state === outcome
  }

  /** Exact current-process proof of the Core-accepted settings navigation.
   * Renderer independently attests current presentation, not merely this historical receipt. */
  snapshotFrame(connectionId: string, grantRevision: number, operationId: string, generation: string):
      { window: BrowserWindow; frame: WebFrameMain } | null {
    const receipt = this.settingsReceipt
    if (!receipt || this.pending || !this.live(receipt.epoch) || receipt.connectionId !== connectionId
      || receipt.grantRevision !== grantRevision || receipt.operationId !== operationId
      || receipt.generation !== generation || !this.readyWindow(receipt.window)
      || receipt.window.webContents.mainFrame !== receipt.frame) return null
    return { window: receipt.window, frame: receipt.frame }
  }

  private async chatStillInSelectedProject(lease: Lease, path: string): Promise<boolean> {
    if (lease.chat_id === null || lease.project_id === null || lease.identity_digest === null || lease.project_version === null) return false
    const chats = (await this.chats.listAll()).filter(item => item.id === lease.chat_id)
    if (chats.length !== 1) return false
    const chat = chats[0]!
    const selected = this.workspaces.list()
    const binding = this.workspaces.registeredProject(path)
    return !chat.archived && !chat.automationScheduleId && !chat.automationRunId
      && samePath(chat.workspacePath, path) && samePath(selected.selected, path)
      && selected.options.some(option => option.available && samePath(option.path, path)
        && option.delegationProjectId === lease.project_id)
      && binding !== undefined && binding.projectId === lease.project_id
      && binding.identityDigest === lease.identity_digest && binding.version === lease.project_version
  }

  /** The shell-bridge passes the native IPC sender; never accepts a caller-selected window. */
  acknowledge(event: IpcMainInvokeEvent, raw: unknown): boolean {
    const pending = this.pending
    const x = record(raw)
    if (!pending || !x || !onlyKeys(x, ['operationId', 'viewGeneration', 'target', 'outcome'])
      || x.operationId !== pending.lease.operation_id || x.viewGeneration !== pending.lease.view_generation
      || !targetMatches(pending.target, x.target) || (x.outcome !== 'applied' && x.outcome !== 'blocked' && x.outcome !== 'stale')
      || !this.fresh(pending.lease, pending.epoch) || !this.readyWindow(pending.window)
      || event.sender !== pending.window.webContents || event.senderFrame !== pending.frame
      || pending.window.webContents.mainFrame !== pending.frame) return false
    pending.finish(x.outcome)
    return true // accepted locally; the durable Core receipt remains authoritative
  }

  private deliver(lease: Lease, window: BrowserWindow, frame: WebFrameMain, epoch: number): Promise<Outcome | null> {
    if (!this.fresh(lease, epoch) || !this.readyWindow(window) || window.webContents.mainFrame !== frame) return Promise.resolve('blocked')
    const target = targetOf(lease)
    return new Promise(resolve => {
      const finish = (outcome: Outcome | null): void => {
        if (this.pending !== pending) return
        clearTimeout(timer)
        this.pending = null
        resolve(outcome)
      }
      // A lost renderer acknowledgment is unknown, never an "applied" receipt.
      const timer = setTimeout(() => finish(null), lease.lease_expires_at_ms - Date.now())
      const pending: PendingView = { lease, target, window, frame, epoch, finish }
      this.pending = pending
      const event: ShellEvent = { kind: 'ui-view-request', request: {
        operationId: lease.operation_id, viewGeneration: lease.view_generation,
        expiresAtMs: lease.lease_expires_at_ms, target
      }}
      try { window.webContents.send(EVENT_CHANNEL, event) }
      catch { finish(null) } // uncertain delivery: do not acknowledge or retry
    })
  }

  private async handle(lease: Lease, epoch: number, path: string | null): Promise<void> {
    let deliveryAttempted = false
    let acknowledged = false
    const respond = async (outcome: Outcome): Promise<boolean> => {
      if (acknowledged) return false
      acknowledged = true
      return this.sendAck(lease, outcome, epoch)
    }
    try {
      const window = this.getWindow()
      if (!this.readyWindow(window) || !this.fresh(lease, epoch)
        || (path !== null && !(await this.chatStillInSelectedProject(lease, path)))) {
        await respond('blocked')
        return
      }
      const frame = window.webContents.mainFrame
      const authorized = await this.authorize(lease, epoch)
      if (!authorized) return
      lease = authorized
      if (!this.readyWindow(window) || window.webContents.mainFrame !== frame || !this.fresh(lease, epoch)
        || (path !== null && !(await this.chatStillInSelectedProject(lease, path)))) {
        await respond('blocked')
        return
      }
      this.settingsReceipt = null
      deliveryAttempted = true
      const outcome = await this.deliver(lease, window, frame, epoch)
      if (!outcome || !this.fresh(lease, epoch)) return
      const stillExact = this.readyWindow(window) && window.webContents.mainFrame === frame
        && (path === null || await this.chatStillInSelectedProject(lease, path))
      const actualOutcome = outcome === 'applied' && !stillExact ? 'stale' : outcome
      const confirmed = await respond(actualOutcome)
      if (confirmed && actualOutcome === 'applied' && lease.view === 'settings' && this.live(epoch)
        && this.readyWindow(window) && window.webContents.mainFrame === frame) {
        this.settingsReceipt = { connectionId: lease.connection_id, grantRevision: lease.grant_revision,
          operationId: lease.operation_id, generation: lease.view_generation, window, frame, epoch }
      }
    } catch {
      // Only a failure proven to precede any renderer delivery can be reported
      // blocked. Once delivery may have happened, preserve unknown state.
      if (!deliveryAttempted && !acknowledged) await respond('blocked')
    }
  }

  /** One poll, also used by the transport's deterministic unit tests. */
  async pollOnce(): Promise<void> {
    if (!this.live(this.epoch)) { this.connectionWasLive = false; return }
    if (!this.connectionWasLive) { this.unsupported = false; this.connectionWasLive = true }
    if (this.busy || this.unsupported) return
    this.busy = true
    const epoch = this.epoch
    try {
      const reply = await this.request('local_bridge.owner_ui_view_poll', 'local-assistant-list', 0, null, 6000, epoch)
      if (!reply) return
      if (!reply.accepted) { this.unsupported = true; return }
      const body = record(reply.result)
      if (body?.schema_version !== 1 || body.request === null) return
      const lease = parseOwnerUiViewLease(body.request)
      if (!lease || !this.fresh(lease, epoch)) return
      if (lease.chat_id === null) {
        await this.handle(lease, epoch, null)
      } else if (lease.project_id !== null && lease.project_version !== null && lease.identity_digest !== null) {
        // Hold only the existing bounded project membership lease: do not set
        // or restore permission mode, select another project, or create a chat.
        let entered = false
        try {
          await this.workspaces.withRegisteredMembership(lease.project_id, lease.project_version, lease.identity_digest, async path => {
            entered = true
            await this.handle(lease, epoch, path)
          })
        } catch { /* before callback: safe blocked; after callback: never retry */ }
        if (!entered) await this.sendAck(lease, 'blocked', epoch)
      }
    } finally { this.busy = false }
  }
}
