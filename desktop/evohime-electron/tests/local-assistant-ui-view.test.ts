import { EventEmitter } from 'node:events'
import type { BrowserWindow, IpcMainInvokeEvent } from 'electron'
import { describe, expect, it, vi } from 'vitest'
import type { ChatSummary, CoreEvent, ShellEvent, ShellState } from '../src/shared/api'
import { EVENT_CHANNEL } from '../src/shared/channels'
import type { ChatStore } from '../src/main/chat-store'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import { LocalAssistantUiView, OWNER_UI_VIEW_REPLY, parseOwnerUiViewLease } from '../src/main/local-assistant-ui-view'
import type { WorkspaceService } from '../src/main/workspace-service'

const OP = '12345678-1234-4234-8234-123456789abc'
const GEN = '12345678-1234-4234-8234-123456789abd'
const TOKEN = '12345678-1234-4234-8234-123456789abe'
const CONNECTION = 'local-assistant-12345678-1234-4234-8234-123456789abf'
const CHAT = 'local-assistant-chat-12345678-1234-4234-8234-123456789def'
const PROJECT = 'shell-project-' + 'a'.repeat(64)
const DIGEST = 'b'.repeat(64)
const PATH = String.raw`C:\work\repo`

function lease(now: number, chat = false) {
  return {
    connection_id: CONNECTION, operation_id: OP, grant_revision: 3, view: chat ? 'chat_context' : 'operations',
    chat_id: chat ? CHAT : null, project_id: chat ? PROJECT : null, identity_digest: chat ? DIGEST : null,
    project_version: chat ? 7 : null, view_generation: GEN, lease_expires_at_ms: now + 15_000, lease: TOKEN
  }
}

class Broker extends EventEmitter {
  state = { connection: 'connected', capabilities: ['local_assistant_ui_view'] } as unknown as ShellState
  readonly messages: Array<{ operation: string; connection: string; revision: number; body: Record<string, unknown> | null }> = []
  readonly original: ReturnType<typeof lease>
  readonly finalExpiry: number
  authorizationExpiry: number
  ackState: string | null = null
  private polled = false

  constructor(chat = false) {
    super()
    this.original = lease(Date.now(), chat)
    this.finalExpiry = Date.now() + 4_000
    this.authorizationExpiry = this.finalExpiry
  }

  sendConnectedOnly(command: {
    requestId: string
    remoteConversationChannels: { operation: string; connectionId: string; expectedVersion: number; payload: Buffer }
  }): boolean {
    const { operation, connectionId, expectedVersion, payload } = command.remoteConversationChannels
    const body = payload.length ? JSON.parse(payload.toString('utf8')) as Record<string, unknown> : null
    this.messages.push({ operation, connection: connectionId, revision: expectedVersion, body })
    let result: unknown
    if (operation === 'local_bridge.owner_ui_view_poll') {
      result = { schema_version: 1, request: this.polled ? null : this.original }
      this.polled = true
    } else if (operation === 'local_bridge.owner_ui_view_authorize') {
      result = { schema_version: 1, operation_id: OP, view_generation: GEN, state: 'authorized', lease_expires_at_ms: this.authorizationExpiry }
    } else if (operation === 'local_bridge.owner_ui_view_ack') {
      result = { schema_version: 1, operation_id: OP, view_generation: GEN, view: this.original.view,
        chat_id: this.original.chat_id, state: this.ackState ?? body?.outcome }
    } else throw new Error('Unexpected operation')
    this.emit('core-event', { eventType: OWNER_UI_VIEW_REPLY, sequenceId: 0,
      payload: JSON.stringify({ request_id: command.requestId, accepted: true, result }) } as CoreEvent)
    return true
  }
}

type RequestEvent = Extract<ShellEvent, { kind: 'ui-view-request' }>

function fixture(chat = false) {
  const broker = new Broker(chat)
  let visible = true
  let selected: string | null = PATH
  let rows: ChatSummary[] = chat ? [{ id: CHAT, workspacePath: PATH, title: 'Private title', updatedMs: 1, messageCount: 1 }] : []
  const sends: RequestEvent[] = []
  let onSend = (_event: RequestEvent): void => {}
  const frame = {}
  const contents = {
    mainFrame: frame, isDestroyed: () => false, isCrashed: () => false, isLoadingMainFrame: () => false,
    send(channel: string, event: RequestEvent) {
      expect(channel).toBe(EVENT_CHANNEL)
      sends.push(event)
      onSend(event)
    }
  }
  const window = {
    webContents: contents, isDestroyed: () => false, isVisible: () => visible, isMinimized: () => false,
    isEnabled: () => true, getChildWindows: () => []
  } as unknown as BrowserWindow

  const workspace = {
    list: () => ({ selected, options: [{ path: PATH, available: true, delegationProjectId: PROJECT }] }),
    registeredProject: () => ({ projectId: PROJECT, identityDigest: DIGEST, version: 7 }),
    withRegisteredMembership: vi.fn(async (_id: string, _version: number, _digest: string, cb: (path: string) => Promise<void>) => cb(PATH)),
    select: vi.fn(), setPermissionMode: vi.fn()
  }
  const chats = { listAll: vi.fn(async () => rows), create: vi.fn() }
  const view = new LocalAssistantUiView(broker as unknown as CorePipeClient, workspace as unknown as WorkspaceService,
    chats as unknown as ChatStore, () => window)
  const sender = { sender: contents, senderFrame: frame } as unknown as IpcMainInvokeEvent
  const ack = (event: RequestEvent, outcome = 'applied') => ({
    operationId: event.request.operationId, viewGeneration: event.request.viewGeneration, target: event.request.target, outcome
  })
  return { broker, view, workspace, chats, sender, ack, sends, window,
    send: (f: (event: RequestEvent) => void) => { onSend = f },
    setVisible: (next: boolean) => { visible = next },
    setSelected: (next: string | null) => { selected = next },
    setRows: (next: ChatSummary[]) => { rows = next }
  }
}

describe('private owner UI view transport', () => {
  it('accepts a bounded typed lease and rejects malformed, mixed-scope or unsupported requests', () => {
    const good = lease(1_000)
    expect(parseOwnerUiViewLease(good, 1_000)).toEqual(good)
    expect(parseOwnerUiViewLease(lease(1_000, true), 1_000)).not.toBeNull()
    for (const bad of [{ ...good, view: 'execute' }, { ...good, project_id: PROJECT },
      { ...good, chat_id: CHAT }, { ...good, view_generation: 'generation' }, { ...good, lease: OP.toUpperCase() },
      { ...good, lease_expires_at_ms: 1_000 }, { ...good, lease_expires_at_ms: 16_001 },
      { ...good, grant_revision: 0 }, { ...good, extra: true }, { ...lease(1_000, true), identity_digest: null }]) {
      expect(parseOwnerUiViewLease(bad, 1_000)).toBeNull()
    }
  })

  it('redeems once, emits only an exact live target, rejects forged sender/frame/generation and acknowledges one time', async () => {
    const f = fixture()
    f.send(event => {
      expect(event).toEqual({ kind: 'ui-view-request', request: {
        operationId: OP, viewGeneration: GEN, expiresAtMs: f.broker.finalExpiry, target: { view: 'operations' }
      }})
      const payload = f.ack(event)
      expect(f.view.acknowledge({ sender: {}, senderFrame: f.sender.senderFrame } as unknown as IpcMainInvokeEvent, payload)).toBe(false)
      expect(f.view.acknowledge({ sender: f.sender.sender, senderFrame: {} } as unknown as IpcMainInvokeEvent, payload)).toBe(false)
      expect(f.view.acknowledge(f.sender, { ...payload, viewGeneration: OP })).toBe(false)
      expect(f.view.acknowledge(f.sender, { ...payload, target: { view: 'settings' } })).toBe(false)
      expect(f.view.acknowledge(f.sender, { ...payload, extra: true })).toBe(false)
      expect(f.view.acknowledge(f.sender, payload)).toBe(true)
      expect(f.view.acknowledge(f.sender, payload)).toBe(false)
    })
    await f.view.pollOnce()
    expect(f.broker.messages).toEqual([
      { operation: 'local_bridge.owner_ui_view_poll', connection: 'local-assistant-list', revision: 0, body: null },
      { operation: 'local_bridge.owner_ui_view_authorize', connection: CONNECTION, revision: 3, body: { operation_id: OP, view_generation: GEN, lease: TOKEN } },
      { operation: 'local_bridge.owner_ui_view_ack', connection: CONNECTION, revision: 3, body: { operation_id: OP, view_generation: GEN, lease: TOKEN, outcome: 'applied' } }
    ])
    await f.view.pollOnce()
    expect(f.sends).toHaveLength(1)
    expect(f.workspace.select).not.toHaveBeenCalled()
    expect(f.workspace.setPermissionMode).not.toHaveBeenCalled()
    expect(f.chats.create).not.toHaveBeenCalled()
  })

  it('retains only an exact Core-confirmed settings receipt for the snapshot worker', async () => {
    const f = fixture()
    f.broker.original.view = 'settings'
    f.send(event => expect(f.view.acknowledge(f.sender, f.ack(event))).toBe(true))
    await f.view.pollOnce()
    expect(f.view.snapshotFrame(CONNECTION, 3, OP, GEN)).toEqual({ window: f.window, frame: f.sender.senderFrame })
    expect(f.view.snapshotFrame(CONNECTION, 4, OP, GEN)).toBeNull()
    expect(f.view.snapshotFrame(CONNECTION, 3, GEN, GEN)).toBeNull()
    f.setVisible(false)
    expect(f.view.snapshotFrame(CONNECTION, 3, OP, GEN)).toBeNull()
    const rejected = fixture()
    rejected.broker.original.view = 'settings'
    rejected.broker.ackState = 'unknown'
    rejected.send(event => expect(rejected.view.acknowledge(rejected.sender, rejected.ack(event))).toBe(true))
    await rejected.view.pollOnce()
    expect(rejected.view.snapshotFrame(CONNECTION, 3, OP, GEN)).toBeNull()
  })

  it('rejects a hidden window before redemption and rejects an overlong authorizing deadline', async () => {
    const hidden = fixture()
    hidden.setVisible(false)
    await hidden.view.pollOnce()
    expect(hidden.sends).toHaveLength(0)
    expect(hidden.broker.messages.map(x => x.operation)).toEqual(['local_bridge.owner_ui_view_poll', 'local_bridge.owner_ui_view_ack'])
    expect(hidden.broker.messages.at(-1)?.body?.outcome).toBe('blocked')
    const invalid = fixture()
    invalid.broker.authorizationExpiry = Date.now() + 10_000
    await invalid.view.pollOnce()
    expect(invalid.sends).toHaveLength(0)
    expect(invalid.broker.messages).toHaveLength(2)
  })

  it('checks exact registered selected project membership and refuses missing or archived chats without selecting a workspace', async () => {
    for (const reject of [
      (f: ReturnType<typeof fixture>) => f.setSelected(String.raw`D:\other`),
      (f: ReturnType<typeof fixture>) => f.setRows([]),
      (f: ReturnType<typeof fixture>) => f.setRows([{ id: CHAT, workspacePath: PATH, title: 'Private', updatedMs: 1, messageCount: 1, archived: true }]),
      (f: ReturnType<typeof fixture>) => f.setRows([{ id: CHAT, workspacePath: PATH, title: 'Private', updatedMs: 1, messageCount: 1, automationRunId: 'schedule' }])
    ]) {
      const f = fixture(true)
      reject(f)
      await f.view.pollOnce()
      expect(f.sends).toHaveLength(0)
      expect(f.broker.messages.at(-1)?.body?.outcome).toBe('blocked')
      expect(f.workspace.withRegisteredMembership).toHaveBeenCalledWith(PROJECT, 7, DIGEST, expect.any(Function))
      expect(f.workspace.select).not.toHaveBeenCalled()
      expect(f.chats.create).not.toHaveBeenCalled()
    }
  })

  it('returns stale instead of applied if the matching chat disappears before Core acknowledgment', async () => {
    const f = fixture(true)
    f.send(event => {
      expect(event.request.target).toEqual({ view: 'chat_context', chatId: CHAT })
      expect(f.view.acknowledge(f.sender, f.ack(event))).toBe(true)
      f.setRows([])
    })
    await f.view.pollOnce()
    expect(f.sends).toHaveLength(1)
    expect(f.broker.messages.at(-1)?.body?.outcome).toBe('stale')
    expect(f.chats.listAll).toHaveBeenCalledTimes(3)
  })

  it('leaves a lost renderer acknowledgment unknown at the shortened lease deadline', async () => {
    vi.useFakeTimers()
    try {
      const f = fixture()
      let delivered: RequestEvent | null = null
      const sent = new Promise<RequestEvent>(resolve => f.send(event => { delivered = event; resolve(event) }))
      const polled = f.view.pollOnce()
      const event = await sent
      await vi.advanceTimersByTimeAsync(4_001)
      await polled
      expect(delivered).not.toBeNull()
      expect(f.view.acknowledge(f.sender, f.ack(event))).toBe(false)
      expect(f.broker.messages.map(x => x.operation)).toEqual(['local_bridge.owner_ui_view_poll', 'local_bridge.owner_ui_view_authorize'])
      await f.view.pollOnce()
      expect(f.sends).toHaveLength(1)
    } finally { vi.useRealTimers() }
  })

  it('leaves uncertain delivery unknown on disconnect and never rearms the renderer acknowledgment', async () => {
    const f = fixture()
    f.view.start()
    try {
      f.send(event => {
        f.broker.state = { ...f.broker.state, connection: 'reconnecting' }
        f.broker.emit('state', f.broker.state)
        expect(f.view.acknowledge(f.sender, f.ack(event))).toBe(false)
      })
      await f.view.pollOnce()
      expect(f.sends).toHaveLength(1)
      expect(f.broker.messages.map(x => x.operation)).toEqual(['local_bridge.owner_ui_view_poll', 'local_bridge.owner_ui_view_authorize'])
    } finally { f.view.stop() }
  })
})
