import { createHash, randomUUID } from 'node:crypto'
import type { BrowserWindow, IpcMainInvokeEvent, WebFrameMain } from 'electron'
import type { CoreEvent, ShellEvent, ShellState } from '@shared/api'
import { EVENT_CHANNEL } from '@shared/channels'
import {
  captureAppearanceSnapshot,
  captureWindowSnapshot,
  type AppearanceSnapshotRegion,
  type SnapshotDiagnosticReason,
  type WindowSnapshotRegion
} from './appearance-snapshot'
import type { CorePipeClient } from './ipc/pipe-client'
import type { LocalAssistantUiView } from './local-assistant-ui-view'

export const OWNER_SNAPSHOT_REPLY = 'local_assistant_owner_snapshot.result'
const CAPABILITY = 'local_assistant_ui_snapshot'
const WINDOW_CAPABILITY = 'local_assistant_ui_window_snapshot'
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const CHUNK_BYTES = 4096
const MAX_LEASE_MS = 20_000
const MAX_AUTHORIZED_MS = 15_000
const POLL_INTERVAL_MS = 3000
type Reply = { request_id: string; accepted: boolean; result?: unknown }
type SnapshotRegion = AppearanceSnapshotRegion | WindowSnapshotRegion
type Lease =
  | {
    region: 'appearance_theme_cards'
    connection_id: string
    grant_revision: number
    operation_id: string
    navigation_operation_id: string
    view_generation: string
    lease: string
    lease_expires_at_ms: number
  }
  | {
    region: 'app_window'
    connection_id: string
    grant_revision: number
    operation_id: string
    navigation_operation_id: null
    view_generation: null
    lease: string
    lease_expires_at_ms: number
  }
interface Target { window: BrowserWindow; frame: WebFrameMain }
interface Attestation {
  readonly lease: Lease
  readonly target: Target
  readonly epoch: number
  readonly id: string
  readonly finish: (value: SnapshotRegion | null) => void
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null
}
function onlyKeys(x: Record<string, unknown>, keys: readonly string[]): boolean {
  return Object.keys(x).length === keys.length && keys.every(key => Object.prototype.hasOwnProperty.call(x, key))
}
function uuid(x: unknown): x is string { return typeof x === 'string' && UUID.test(x) }
function positiveInteger(x: unknown): x is number { return typeof x === 'number' && Number.isSafeInteger(x) && x > 0 }

export function parseOwnerSnapshotLease(value: unknown, now = Date.now()): Lease | null {
  const x = record(value)
  if (!x
    || typeof x.connection_id !== 'string' || !x.connection_id.startsWith('local-assistant-')
    || !uuid(x.connection_id.slice('local-assistant-'.length))
    || !positiveInteger(x.grant_revision) || !uuid(x.operation_id) || !uuid(x.lease)
    || !positiveInteger(x.lease_expires_at_ms) || x.lease_expires_at_ms <= now
    || x.lease_expires_at_ms > now + MAX_LEASE_MS) return null
  if (Object.prototype.hasOwnProperty.call(x, 'region')) {
    if (!onlyKeys(x, ['connection_id', 'grant_revision', 'operation_id', 'region',
      'navigation_operation_id', 'view_generation', 'lease', 'lease_expires_at_ms'])
      || x.region !== 'app_window' || x.navigation_operation_id !== null || x.view_generation !== null) return null
    return x as unknown as Lease
  }
  if (!onlyKeys(x, ['connection_id', 'grant_revision', 'operation_id', 'navigation_operation_id',
    'view_generation', 'lease', 'lease_expires_at_ms'])
    || !uuid(x.navigation_operation_id) || x.operation_id === x.navigation_operation_id
    || !uuid(x.view_generation) || x.lease_expires_at_ms > now + 15_000) return null
  return { ...(x as Record<string, unknown>), region: 'appearance_theme_cards' } as unknown as Lease
}

export function parseAppearanceRegion(value: unknown, navigationOperationId: string, generation: string): AppearanceSnapshotRegion | null {
  const x = record(value)
  const rect = record(x?.rect)
  if (!x || !rect || !onlyKeys(x, ['kind', 'navigationOperationId', 'viewGeneration', 'presentationEpoch', 'rect'])
    || !onlyKeys(rect, ['x', 'y', 'width', 'height']) || x.kind !== 'appearance_theme_cards'
    || x.navigationOperationId !== navigationOperationId || x.viewGeneration !== generation
    || typeof x.presentationEpoch !== 'string' || x.presentationEpoch.length === 0 || x.presentationEpoch.length > 128
    || ![rect.x, rect.y, rect.width, rect.height].every(v => typeof v === 'number' && Number.isSafeInteger(v))
    || Number(rect.x) < 0 || Number(rect.y) < 0 || Number(rect.width) < 32 || Number(rect.height) < 32
    || Number(rect.width) > 1600 || Number(rect.height) > 1200) return null
  return x as unknown as AppearanceSnapshotRegion
}

export function parseWindowRegion(value: unknown): WindowSnapshotRegion | null {
  const x = record(value)
  if (!x || !onlyKeys(x, ['kind', 'navigationOperationId', 'viewGeneration', 'presentationEpoch', 'rect'])
    || x.kind !== 'app_window' || x.navigationOperationId !== null || x.viewGeneration !== null
    || x.rect !== null
    || typeof x.presentationEpoch !== 'string' || x.presentationEpoch.length === 0 || x.presentationEpoch.length > 128) return null
  return x as unknown as WindowSnapshotRegion
}

/** Installed owner worker: signed, single-use Eva window or legacy appearance
 * snapshot only. No desktop capture, image file, log, or automatic retry.
 */
export class LocalAssistantUiSnapshot {
  private timer: NodeJS.Timeout | null = null
  private stopped = false
  private busy = false
  private epoch = 0
  private pending: Attestation | null = null
  private cancelRequest: (() => void) | null = null

  constructor(private readonly client: CorePipeClient, private readonly navigation: LocalAssistantUiView,
    private readonly getWindow: () => BrowserWindow | null) {}

  private hasAnyCapability(capabilities: readonly string[]): boolean {
    return capabilities.includes(CAPABILITY) || capabilities.includes(WINDOW_CAPABILITY)
  }

  private activeRegion: Lease['region'] | null = null
  private readonly onState = (state: ShellState): void => {
    if (state.connection === 'connected' && this.hasAnyCapability(state.capabilities)
      && (this.activeRegion === null || state.capabilities.includes(this.activeRegion === 'app_window' ? WINDOW_CAPABILITY : CAPABILITY))) return
    this.epoch++
    this.cancelRequest?.()
    this.pending?.finish(null)
  }

  start(): void {
    if (this.timer || this.stopped) return
    this.client.on('state', this.onState)
    this.timer = setInterval(() => { void this.pollOnce().catch(() => undefined) }, POLL_INTERVAL_MS)
    this.timer.unref?.()
  }
  stop(): void {
    this.stopped = true
    this.epoch++
    if (this.timer) clearInterval(this.timer)
    this.timer = null
    this.client.removeListener('state', this.onState)
    this.cancelRequest?.()
    this.pending?.finish(null)
  }

  private live(epoch: number): boolean {
    return !this.stopped && epoch === this.epoch && this.client.state.connection === 'connected'
      && this.hasAnyCapability(this.client.state.capabilities)
  }
  private fresh(lease: Lease, epoch: number): boolean {
    if (!this.live(epoch) || Date.now() >= lease.lease_expires_at_ms) return false
    if (lease.region === 'app_window') return this.client.state.capabilities.includes(WINDOW_CAPABILITY)
    return this.client.state.capabilities.includes(CAPABILITY)
  }
  private exact(lease: Lease, target: Target, epoch: number): boolean {
    if (!this.fresh(lease, epoch)) return false
    try {
      if (lease.region === 'appearance_theme_cards') {
        const receipt = this.navigation.snapshotFrame(lease.connection_id, lease.grant_revision,
          lease.navigation_operation_id, lease.view_generation)
        return !!receipt && receipt.window === target.window && receipt.frame === target.frame
          && target.window === this.getWindow() && target.window.webContents.mainFrame === target.frame
          && target.window.isFocused() && !target.window.webContents.isDevToolsOpened()
      }
      const w = target.window, wc = w.webContents
      return w === this.getWindow() && !w.isDestroyed() && !w.isMinimized() && w.isVisible() && w.isEnabled()
        && !wc.isDestroyed() && !wc.isCrashed() && !wc.isLoadingMainFrame() && !wc.isDevToolsOpened()
        && wc.mainFrame === target.frame && target.frame.frames.length === 0 && wc.getType() === 'window'
        && ((w as BrowserWindow & {getBrowserViews?: () => unknown[]}).getBrowserViews?.().length ?? 0) === 0
        && w.contentView.children.length <= 1
        && w.contentView.children.every(view => 'webContents' in view && view.webContents === wc)
        && !w.getChildWindows().some(child => !child.isDestroyed() && child.isVisible())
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
        if (!this.live(epoch) || event.eventType !== OWNER_SNAPSHOT_REPLY || event.sequenceId !== 0 || event.payload.length > 8192) return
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
  private send(operation: string, lease: Lease, body: Record<string, unknown>, epoch: number): Promise<Reply | null> {
    const identity = lease.region === 'app_window'
      ? { operation_id: lease.operation_id, lease: lease.lease }
      : { operation_id: lease.operation_id, lease: lease.lease, view_generation: lease.view_generation }
    return this.request(operation, lease.connection_id, lease.grant_revision, {
      ...identity, ...body
    }, lease.lease_expires_at_ms - Date.now(), epoch)
  }
  private async authorize(lease: Lease, epoch: number): Promise<Lease | null> {
    const reply = await this.send('local_bridge.owner_snapshot_authorize', lease, {}, epoch)
    const value = record(reply?.result)
    const expiry = value?.lease_expires_at_ms
    const now = Date.now()
    if (!this.fresh(lease, epoch) || reply?.accepted !== true || value?.schema_version !== 1
      || value.operation_id !== lease.operation_id || value.view_generation !== lease.view_generation
      || (lease.region === 'app_window' ? value.region !== 'app_window' : value.region !== undefined && value.region !== lease.region)
      || value.state !== 'authorized' || !positiveInteger(expiry) || expiry <= now
      || expiry > lease.lease_expires_at_ms || expiry > now + (lease.region === 'app_window' ? MAX_AUTHORIZED_MS : 5000)) return null
    return { ...lease, lease_expires_at_ms: expiry }
  }
  private async finish(lease: Lease, outcome: 'blocked' | 'stale', epoch: number,
    diagnosticReason?: SnapshotDiagnosticReason): Promise<void> {
    if (this.fresh(lease, epoch)) await this.send('local_bridge.owner_snapshot_finish', lease,
      { outcome, ...(diagnosticReason ? { diagnostic_reason: diagnosticReason } : {}) }, epoch)
  }

  /** Only the exact native main-frame sender can answer a pending attestation. */
  acknowledge(event: IpcMainInvokeEvent, raw: unknown): boolean {
    const pending = this.pending
    const value = record(raw)
    if (!pending || !value || !onlyKeys(value, ['operationId', 'navigationOperationId', 'viewGeneration', 'attestationId', 'region'])
      || value.operationId !== pending.lease.operation_id || value.navigationOperationId !== pending.lease.navigation_operation_id
      || value.viewGeneration !== pending.lease.view_generation || value.attestationId !== pending.id
      || !this.exact(pending.lease, pending.target, pending.epoch)
      || event.sender !== pending.target.window.webContents || event.senderFrame !== pending.target.frame) return false
    const region = pending.lease.region === 'app_window'
      ? parseWindowRegion(value.region)
      : parseAppearanceRegion(value.region, pending.lease.navigation_operation_id, pending.lease.view_generation)
    pending.finish(region)
    return true
  }

  private attest(lease: Lease, target: Target, epoch: number): Promise<SnapshotRegion | null> {
    if (!this.exact(lease, target, epoch) || this.pending) return Promise.resolve(null)
    return new Promise(resolve => {
      const finish = (value: SnapshotRegion | null): void => {
        if (this.pending !== pending) return
        clearTimeout(timer)
        this.pending = null
        resolve(value)
      }
      const id = randomUUID()
      const timer = setTimeout(() => finish(null), Math.min(lease.region === 'app_window' ? 2500 : 1250, lease.lease_expires_at_ms - Date.now()))
      const pending: Attestation = { lease, target, epoch, id, finish }
      this.pending = pending
      const event: ShellEvent = lease.region === 'app_window'
        ? { kind: 'ui-snapshot-attest', request: { region: 'app_window', operationId: lease.operation_id,
          navigationOperationId: null, viewGeneration: null, attestationId: id, expiresAtMs: lease.lease_expires_at_ms } }
        : { kind: 'ui-snapshot-attest', request: { operationId: lease.operation_id,
          navigationOperationId: lease.navigation_operation_id, viewGeneration: lease.view_generation,
          attestationId: id, expiresAtMs: lease.lease_expires_at_ms } }

      try { target.window.webContents.send(EVENT_CHANNEL, event) } catch { finish(null) }
    })
  }
  private dispose(lease: Lease, target: Target): void {
    try {
      if (target.window === this.getWindow() && !target.window.isDestroyed()
        && target.window.webContents.mainFrame === target.frame) {
        const event: ShellEvent = { kind: 'ui-snapshot-dispose', operationId: lease.operation_id, viewGeneration: lease.view_generation }
        target.window.webContents.send(EVENT_CHANNEL, event)
      }
    } catch { /* renderer already gone */ }
  }

  private matched(reply: Reply | null, lease: Lease, state: 'authorized' | 'captured'): boolean {
    const value = record(reply?.result)
    return reply?.accepted === true && value?.schema_version === 1 && value.operation_id === lease.operation_id
      && value.navigation_operation_id === lease.navigation_operation_id && value.view_generation === lease.view_generation
      && value.state === state && value.region === lease.region
  }

  private resolveTarget(lease: Lease): Target | null {
    if (lease.region === 'app_window') {
      const window = this.getWindow()
      if (!window) return null
      try { return { window, frame: window.webContents.mainFrame } }
      catch { return null }
    }
    return this.navigation.snapshotFrame(lease.connection_id, lease.grant_revision,
      lease.navigation_operation_id, lease.view_generation)
  }

  private async handle(lease: Lease, epoch: number): Promise<void> {
    const target = this.resolveTarget(lease)
    if (!target || !this.exact(lease, target, epoch)) {
      await this.finish(lease, 'blocked', epoch, lease.region === 'app_window' ? 'window_precondition_rejected' : undefined)
      return
    }
    // Redemption happens before any capture. No bytes are sent if the subsequent
    // real renderer attestation is missing, redacted-shield fails, or changes.
    const authorized = await this.authorize(lease, epoch)
    if (!authorized) return
    lease = authorized
    let bytes: Buffer | null = null
    try {
      const result = lease.region === 'app_window'
        ? await captureWindowSnapshot({
          ...target, getOwnerWindow: this.getWindow, leaseStillValid: () => this.exact(lease, target, epoch),
          attest: async () => {
            const response = await this.attest(lease, target, epoch)
            return response?.kind === 'app_window' ? response : null
          }
        })
        : await captureAppearanceSnapshot({
          ...target, navigationOperationId: lease.navigation_operation_id, viewGeneration: lease.view_generation,
          getOwnerWindow: this.getWindow, leaseStillValid: () => this.exact(lease, target, epoch),
          attest: async () => {
            const response = await this.attest(lease, target, epoch)
            return response?.kind === 'appearance_theme_cards' ? response : null
          }
        })
      if (result.state !== 'captured') {
        await this.finish(lease, result.state === 'stale' ? 'stale' : 'blocked', epoch, result.diagnosticReason)
        return
      }
      bytes = result.bytes
      if (!this.exact(lease, target, epoch)) { await this.finish(lease, 'stale', epoch); return }
      const begin = await this.send('local_bridge.owner_snapshot_begin', lease, {
        width: result.width, height: result.height, total_bytes: bytes.length,
        sha256: createHash('sha256').update(bytes).digest('hex')
      }, epoch)
      if (!this.matched(begin, lease, 'authorized')) return
      for (let offset = 0, index = 0; offset < bytes.length; offset += CHUNK_BYTES, index++) {
        if (!this.exact(lease, target, epoch)) { await this.finish(lease, 'stale', epoch); return }
        const end = Math.min(offset + CHUNK_BYTES, bytes.length)
        const last = end === bytes.length
        const chunk = await this.send('local_bridge.owner_snapshot_chunk', lease, {
          index, chunk_base64: bytes.subarray(offset, end).toString('base64'), final_chunk: last
        }, epoch)
        if (!this.matched(chunk, lease, last ? 'captured' : 'authorized')) return
      }
    } finally {
      bytes?.fill(0)
      this.dispose(lease, target)
    }
  }

  async pollOnce(): Promise<void> {
    if (!this.live(this.epoch) || this.busy) return
    this.busy = true
    const epoch = this.epoch
    try {
      const reply = await this.request('local_bridge.owner_snapshot_poll', 'local-assistant-list', 0, null, 6000, epoch)
      const body = record(reply?.result)
      if (reply?.accepted !== true || body?.schema_version !== 1 || body.request === null) return
      const lease = parseOwnerSnapshotLease(body.request)
      if (lease && this.fresh(lease, epoch)) {
        this.activeRegion = lease.region
        await this.handle(lease, epoch)
      }
    } finally { this.activeRegion = null; this.busy = false }
  }
}
