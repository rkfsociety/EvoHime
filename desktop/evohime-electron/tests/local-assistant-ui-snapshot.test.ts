import { EventEmitter } from 'node:events'
import type { BrowserWindow, IpcMainInvokeEvent } from 'electron'
import { describe, expect, it, vi } from 'vitest'
import type { CoreEvent, ShellEvent, ShellState } from '../src/shared/api'
import { EVENT_CHANNEL } from '../src/shared/channels'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import type { LocalAssistantUiView } from '../src/main/local-assistant-ui-view'
import { captureAppearanceSnapshot } from '../src/main/appearance-snapshot'
import { LocalAssistantUiSnapshot, OWNER_SNAPSHOT_REPLY, parseAppearanceRegion, parseOwnerSnapshotLease, parseWindowRegion } from '../src/main/local-assistant-ui-snapshot'

vi.mock('../src/main/appearance-snapshot', () => ({ captureAppearanceSnapshot: vi.fn() }))

const OP = '12345678-1234-4234-8234-123456789abc'
const NAV = '12345678-1234-4234-8234-123456789abd'
const GEN = '12345678-1234-4234-8234-123456789abe'
const TOKEN = '12345678-1234-4234-8234-123456789abf'
const CONNECTION = 'local-assistant-12345678-1234-4234-8234-123456789def'

function lease(now: number) {
  return { connection_id: CONNECTION, grant_revision: 3, operation_id: OP, navigation_operation_id: NAV,
    view_generation: GEN, lease: TOKEN, lease_expires_at_ms: now + 15_000 }
}
const region = { kind: 'appearance_theme_cards' as const, navigationOperationId: NAV, viewGeneration: GEN,
  presentationEpoch: 'opaque:0', rect: { x: 5, y: 8, width: 400, height: 120 } }

class Broker extends EventEmitter {
  state = { connection: 'connected', capabilities: ['local_assistant_ui_snapshot'] } as unknown as ShellState
  readonly messages: Array<{ operation: string; body: Record<string, unknown> | null }> = []
  private polled = false
  rejectChunk = false
  sendConnectedOnly(command: {
    requestId: string
    remoteConversationChannels: { operation: string; connectionId: string; expectedVersion: number; payload: Buffer }
  }): boolean {
    const { operation, payload } = command.remoteConversationChannels
    const body = payload.length ? JSON.parse(payload.toString('utf8')) as Record<string, unknown> : null
    this.messages.push({ operation, body })
    let result: unknown
    let accepted = true
    if (operation === 'local_bridge.owner_snapshot_poll') {
      result = { schema_version: 1, request: this.polled ? null : lease(Date.now()) }
      this.polled = true
    } else if (operation === 'local_bridge.owner_snapshot_authorize') {
      result = { schema_version: 1, operation_id: OP, view_generation: GEN, state: 'authorized', lease_expires_at_ms: Date.now() + 4000 }
    } else if (operation === 'local_bridge.owner_snapshot_begin' || operation === 'local_bridge.owner_snapshot_chunk') {
      accepted = !this.rejectChunk || operation !== 'local_bridge.owner_snapshot_chunk'
      result = { schema_version: 1, operation_id: OP, navigation_operation_id: NAV, view_generation: GEN,
        state: body?.final_chunk === true ? 'captured' : 'authorized', region: 'appearance_theme_cards' }
    } else if (operation === 'local_bridge.owner_snapshot_finish') {
      result = { state: body?.outcome }
    } else throw new Error('Unexpected operation')
    this.emit('core-event', { eventType: OWNER_SNAPSHOT_REPLY, sequenceId: 0,
      payload: JSON.stringify({ request_id: command.requestId, accepted, result }) } as CoreEvent)
    return true
  }
}

function fixture() {
  const broker = new Broker()
  const frame = {}
  let ready = true
  let focused = true
  const sends: ShellEvent[] = []
  let onAttest = (_event: Extract<ShellEvent, { kind: 'ui-snapshot-attest' }>): void => {}
  const contents = { mainFrame: frame, isDevToolsOpened: () => false, send(channel: string, event: ShellEvent) {
    expect(channel).toBe(EVENT_CHANNEL)
    sends.push(event)
    if (event.kind === 'ui-snapshot-attest') onAttest(event)
  }}
  const window = { webContents: contents, isFocused: () => focused, isDestroyed: () => false } as unknown as BrowserWindow
  const navigation = { snapshotFrame: vi.fn((connection: string, revision: number, nav: string, generation: string) =>
    ready && connection === CONNECTION && revision === 3 && nav === NAV && generation === GEN ? { window, frame } : null) }
  const worker = new LocalAssistantUiSnapshot(broker as unknown as CorePipeClient, navigation as unknown as LocalAssistantUiView, () => window)
  const sender = { sender: contents, senderFrame: frame } as unknown as IpcMainInvokeEvent
  return { broker, worker, sender, sends,
    onAttest: (f: typeof onAttest) => { onAttest = f },
    setReady: (value: boolean) => { ready = value },
    setFocused: (value: boolean) => { focused = value }
  }
}

describe('private owner appearance snapshot worker', () => {
  it('only accepts an explicit app window lease with null navigation and a distinct region', () => {
    const windowLease = {...lease(1000), region:'app_window', navigation_operation_id:null, view_generation:null}
    expect(parseOwnerSnapshotLease(windowLease,1000)).toEqual(windowLease)
    expect(parseOwnerSnapshotLease({...windowLease,region:undefined},1000)).toBeNull()
    expect(parseOwnerSnapshotLease({...windowLease,navigation_operation_id:NAV},1000)).toBeNull()
    expect(parseWindowRegion({kind:'app_window',navigationOperationId:null,viewGeneration:null,presentationEpoch:'fence',rect:null})).not.toBeNull()
    expect(parseWindowRegion({kind:'app_window',navigationOperationId:null,viewGeneration:null,presentationEpoch:'fence',rect:region.rect})).toBeNull()
  })
  it('strictly parses a short exact lease and the bounded allowlisted region only', () => {
    const good = lease(1000)
    expect(parseOwnerSnapshotLease(good, 1000)).toEqual({...good,region:'appearance_theme_cards'})
    for (const bad of [{ ...good, operation_id: NAV }, { ...good, grant_revision: 0 },
      { ...good, lease_expires_at_ms: 16001 }, { ...good, rect: region.rect }]) {
      expect(parseOwnerSnapshotLease(bad, 1000)).toBeNull()
    }
    expect(parseAppearanceRegion(region, NAV, GEN)).toEqual(region)
    expect(parseAppearanceRegion(region, OP, GEN)).toBeNull()
    expect(parseAppearanceRegion({ ...region, rect: { ...region.rect, x: -1 } }, NAV, GEN)).toBeNull()
    expect(parseAppearanceRegion({ ...region, extra: true }, NAV, GEN)).toBeNull()
  })

  it('blocks stale navigation without capture or pixel upload', async () => {
    vi.mocked(captureAppearanceSnapshot).mockReset()
    const f = fixture()
    f.setReady(false)
    await f.worker.pollOnce()
    expect(captureAppearanceSnapshot).not.toHaveBeenCalled()
    expect(f.broker.messages.map(entry => entry.operation)).toEqual([
      'local_bridge.owner_snapshot_poll', 'local_bridge.owner_snapshot_finish'
    ])
    expect(f.broker.messages.at(-1)?.body?.outcome).toBe('blocked')
  })

  it('redeems once, checks exact sender and correlates every attestation, uploads bounded chunks then clears pixels', async () => {
    vi.mocked(captureAppearanceSnapshot).mockReset()
    const f = fixture()
    const bytes = Buffer.alloc(4100, 7)
    f.onAttest(event => {
      const { expiresAtMs: _expiry, ...request } = event.request
      const answer = { ...request, region }
      expect(f.worker.acknowledge({ sender: {}, senderFrame: f.sender.senderFrame } as unknown as IpcMainInvokeEvent, answer)).toBe(false)
      expect(f.worker.acknowledge(f.sender, { ...answer, viewGeneration: OP })).toBe(false)
      expect(f.worker.acknowledge(f.sender, answer)).toBe(true)
      expect(f.worker.acknowledge(f.sender, answer)).toBe(false)
    })
    vi.mocked(captureAppearanceSnapshot).mockImplementationOnce(async input => {
      expect(input.navigationOperationId).toBe(NAV)
      expect(input.viewGeneration).toBe(GEN)
      expect(input.leaseStillValid()).toBe(true)
      expect(await input.attest()).toEqual(region)
      expect(await input.attest()).toEqual(region)
      return { state: 'captured', mimeType: 'image/png', width: 400, height: 120, bytes }
    })
    await f.worker.pollOnce()
    expect(f.broker.messages.map(entry => entry.operation)).toEqual([
      'local_bridge.owner_snapshot_poll', 'local_bridge.owner_snapshot_authorize',
      'local_bridge.owner_snapshot_begin', 'local_bridge.owner_snapshot_chunk', 'local_bridge.owner_snapshot_chunk'
    ])
    const chunks = f.broker.messages.filter(entry => entry.operation.endsWith('_chunk'))
    expect(chunks.map(entry => Buffer.from(String(entry.body?.chunk_base64), 'base64').length)).toEqual([4096, 4])
    expect(chunks.map(entry => entry.body?.final_chunk)).toEqual([false, true])
    expect(f.sends.at(-1)).toEqual({ kind: 'ui-snapshot-dispose', operationId: OP, viewGeneration: GEN })
    expect(bytes.every(value => value === 0)).toBe(true)
  })

  it('does not retry or continue on rejected chunk; focus loss before capture blocks', async () => {
    vi.mocked(captureAppearanceSnapshot).mockReset()
    const f = fixture()
    const bytes = Buffer.alloc(4100, 1)
    f.broker.rejectChunk = true
    vi.mocked(captureAppearanceSnapshot).mockResolvedValueOnce({ state: 'captured', mimeType: 'image/png', width: 400, height: 120, bytes })
    await f.worker.pollOnce()
    await f.worker.pollOnce()
    expect(f.broker.messages.filter(entry => entry.operation.endsWith('_chunk'))).toHaveLength(1)
    expect(bytes.every(value => value === 0)).toBe(true)
    const hidden = fixture()
    hidden.setFocused(false)
    await hidden.worker.pollOnce()
    expect(captureAppearanceSnapshot).toHaveBeenCalledTimes(1)
    expect(hidden.broker.messages.at(-1)?.body?.outcome).toBe('blocked')
  })
})
