import { createHash, randomUUID } from 'node:crypto'
import type { CoreEvent } from '@shared/api'
import type { ChatStore } from './chat-store'
import type { CorePipeClient } from './ipc/pipe-client'
import type { WorkspaceService } from './workspace-service'
import { parseSelectedOrdinaryReservation, selectedOrdinaryReceiptMatches, type SelectedOrdinarySettings } from './selected-ordinary-seed'

/** These direct replies are private to the authenticated owner main process. */
export const OWNER_TASK_REPLY = 'local_assistant_owner_task.result'
type Reply = { request_id: string; accepted: boolean; result?: unknown }
type Outcome = 'admitted' | 'rejected' | 'unknown'
interface Lease {
  connection_id: string
  operation_id: string
  grant_revision: number
  project_id: string
  identity_digest: string
  project_version: number
  goal: string
  goal_digest: string
  chat_id: string
  task_id: string
  client_message_id: string
  lease: string
  lease_expires_at_ms: number
  selected_settings?: SelectedOrdinarySettings
  settings_digest?: string
}
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const DIGEST = /^[0-9a-f]{64}$/
function record(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null
}
export function parseOwnerTaskLease(value: unknown, now = Date.now()): Lease | null {
  const x = record(value)
  if (!x || typeof x.connection_id !== 'string' || !x.connection_id.startsWith('local-assistant-') || !UUID.test(x.connection_id.slice('local-assistant-'.length))
    || typeof x.operation_id !== 'string' || !UUID.test(x.operation_id)
    || typeof x.lease !== 'string' || !UUID.test(x.lease)
    || typeof x.project_id !== 'string' || !/^shell-project-[0-9a-f]{64}$/.test(x.project_id)
    || typeof x.identity_digest !== 'string' || !DIGEST.test(x.identity_digest)
    || typeof x.goal_digest !== 'string' || !DIGEST.test(x.goal_digest)
    || typeof x.grant_revision !== 'number' || !Number.isSafeInteger(x.grant_revision) || x.grant_revision < 1
    || typeof x.project_version !== 'number' || !Number.isSafeInteger(x.project_version) || x.project_version < 1
    || typeof x.lease_expires_at_ms !== 'number' || !Number.isSafeInteger(x.lease_expires_at_ms)
    || x.lease_expires_at_ms <= now || x.lease_expires_at_ms > now + 15_000
    || typeof x.goal !== 'string' || !x.goal.trim() || Buffer.byteLength(x.goal, 'utf8') > 2000
    || createHash('sha256').update(x.goal, 'utf8').digest('hex') !== x.goal_digest
    || typeof x.chat_id !== 'string' || !x.chat_id.startsWith('local-assistant-chat-')
    || !UUID.test(x.chat_id.slice('local-assistant-chat-'.length))) return null
  const suffix = x.chat_id.slice('local-assistant-chat-'.length)
  if (Object.hasOwn(x,'selected_settings') || Object.hasOwn(x,'settings_digest')) {
    const selected = parseSelectedOrdinaryReservation(x.selected_settings,x.settings_digest)
    if (!selected || Object.keys(x).length !== 15 || x.task_id !== 'local-assistant-task-selected-'+suffix
      || x.client_message_id !== 'local-assistant-message-selected-'+suffix) return null
    return { ...x, selected_settings:selected.settings, settings_digest:selected.settingsDigest } as unknown as Lease
  }
  if (x.task_id !== 'local-assistant-task-'+suffix || x.client_message_id !== 'local-assistant-message-'+suffix) return null
  return x as unknown as Lease
}

/**
 * Owner Shell only. Nothing here is an exposed renderer command: Core first
 * verifies the signed intent; Shell checks the actual current project registry
 * and persists the ordinary chat under both locks before acknowledging.
 */
export class LocalAssistantOrdinaryTasks {
  private timer: NodeJS.Timeout | null = null
  private busy = false
  private stopped = false
  private unsupported = false
  private connectionWasLive = false

  constructor(
    private readonly client: CorePipeClient,
    private readonly workspaces: WorkspaceService,
    private readonly chats: ChatStore,
    private readonly onAdmitted: (chatId: string) => void
  ) {}

  start(): void {
    if (this.timer) return
    this.timer = setInterval(() => { void this.poll().catch(() => undefined) }, 3000)
    this.timer.unref?.()
  }
  stop(): void {
    this.stopped = true
    if (this.timer) clearInterval(this.timer)
    this.timer = null
  }

  private request(operation: string, connection: string, revision: number, body: unknown, timeoutMs: number): Promise<Reply | null> {
    if (this.stopped || timeoutMs <= 0) return Promise.resolve(null)
    const requestId = randomUUID()
    return new Promise(resolve => {
      const finish = (value: Reply | null): void => {
        clearTimeout(timer)
        this.client.removeListener('core-event', receive)
        resolve(value)
      }
      const receive = (event: CoreEvent): void => {
        if (event.eventType !== OWNER_TASK_REPLY || event.sequenceId !== 0 || event.payload.length > 16_384) return
        try {
          const value = record(JSON.parse(event.payload))
          if (value?.request_id === requestId && typeof value.accepted === 'boolean') finish(value as unknown as Reply)
        } catch { /* malformed response is not a receipt */ }
      }
      const timer = setTimeout(() => finish(null), timeoutMs)
      this.client.on('core-event', receive)
      if (!this.client.sendConnectedOnly({ requestId, remoteConversationChannels: {
        schemaVersion: 1, operation, connectionId: connection,
        expectedVersion: revision, idempotencyKey: requestId,
        payload: body === null ? Buffer.alloc(0) : Buffer.from(JSON.stringify(body), 'utf8')
      }})) finish(null)
    })
  }

  private async ack(lease: Lease, outcome: string): Promise<Outcome> {
    if (Date.now() >= lease.lease_expires_at_ms || this.stopped) return 'unknown'
    const reply = await this.request('local_bridge.owner_task_ack', lease.connection_id, lease.grant_revision, {
      operation_id: lease.operation_id, project_id: lease.project_id,
      identity_digest: lease.identity_digest, goal_digest: lease.goal_digest,
      lease: lease.lease, outcome, ...(lease.selected_settings ? {settings_digest:lease.settings_digest} : {})
    }, lease.lease_expires_at_ms - Date.now() + 1000)
    const value = record(reply?.result)
    if (!reply?.accepted || value?.schema_version !== 1 || value.operation_id !== lease.operation_id
      || value.project_id !== lease.project_id) return 'unknown'
    if (lease.selected_settings) {
      const selected = parseSelectedOrdinaryReservation(lease.selected_settings,lease.settings_digest)
      if (!selected || !selectedOrdinaryReceiptMatches(value.effective_settings,value.settings_digest,selected)) return 'unknown'
    } else if (Object.hasOwn(value,'settings_digest')) return 'unknown'
    if (value.state === 'admitted' && value.chat_id === lease.chat_id && value.task_id === lease.task_id) return 'admitted'
    if (value.state === 'rejected' || value.state === 'expired') return 'rejected'
    return 'unknown'
  }

  private async poll(): Promise<void> {
    const live = this.client.state.connection === 'connected'
      && this.client.state.capabilities.includes('local_assistant_ordinary_tasks')
    if (!live) { this.connectionWasLive = false; return }
    if (!this.connectionWasLive) { this.unsupported = false; this.connectionWasLive = true }
    if (this.stopped || this.busy || this.unsupported) return
    this.busy = true
    try {
      const reply = await this.request('local_bridge.owner_task_requests','local-assistant-list',0,null,6000)
      if (!reply) return // busy/disconnected socket can recover on the next poll
      if (!reply.accepted) { this.unsupported = true; return }
      const body = record(reply.result)
      if (body?.schema_version !== 1 || body.request === null) return
      const lease = parseOwnerTaskLease(body.request)
      if (!lease) return
      const selected = lease.selected_settings ? parseSelectedOrdinaryReservation(lease.selected_settings,lease.settings_digest) : undefined
      if (lease.selected_settings && (!selected || !this.client.state.capabilities.includes('ordinary_chat_selected_seed'))) return
      let attempted = false
      try {
        const result = await this.workspaces.withRegisteredMembership(
          lease.project_id, lease.project_version, lease.identity_digest,
          async workspacePath => {
            if (Date.now() >= lease.lease_expires_at_ms) return 'reservation_failed' as const
            return this.chats.withOrdinaryReservation({
              chatId: lease.chat_id, workspacePath, taskId: lease.task_id,
              clientMessageId: lease.client_message_id, prompt: lease.goal
            }, async () => {
              if (Date.now() >= lease.lease_expires_at_ms || this.stopped) return 'rejected'
              attempted = true
              return await this.ack(lease, 'reserved')
            }, {
              connectionId:lease.connection_id, grantRevision:lease.grant_revision, projectId:lease.project_id,
              projectVersion:lease.project_version, identityDigest:lease.identity_digest, promptDigest:lease.goal_digest
            }, selected ?? undefined)
          })
        if (result === 'admitted') this.onAdmitted(lease.chat_id)
        else if (result === null) await this.ack(lease, 'project_not_available')
        else if (result === 'chat_capacity' || result === 'reservation_failed') await this.ack(lease, result)
      } catch {
        // A storage error before acknowledging is an explicit rejection. Once
        // acknowledgement may have entered the socket, never send a second
        // outcome or remove the possibly admitted conversation.
        if (!attempted) await this.ack(lease, 'reservation_failed')
      }
    } finally { this.busy = false }
  }
}
