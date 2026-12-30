import { createHash, randomUUID } from 'node:crypto'
import { ensureOwnerWritePolicyReceipt, type OwnerWritePolicyReceipt } from './local-assistant-owner-write-policy'
import type { CoreEvent } from '@shared/api'
import type { ChatStore, OwnerAdmissionOutcome } from './chat-store'
import type { CorePipeClient } from './ipc/pipe-client'
import type { WorkspaceService } from './workspace-service'
import { parseSelectedOrdinaryModeV2Reservation, parseSelectedOrdinaryReservation,
  selectedOrdinaryModeV2ReceiptMatches, selectedOrdinaryReceiptMatches,
  type SelectedOrdinaryModeV2Reservation, type SelectedOrdinarySettings } from './selected-ordinary-seed'
import type { SourceWritePolicySnapshot } from './workspace-store'

/** These direct replies are private to the authenticated owner main process. */
export const OWNER_TASK_REPLY = 'local_assistant_owner_task.result'
type Reply = { request_id: string; accepted: boolean; result?: unknown }
type Outcome = OwnerAdmissionOutcome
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
  selected_settings?: SelectedOrdinarySettings | SelectedOrdinaryModeV2Reservation['settings']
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
      ?? parseSelectedOrdinaryModeV2Reservation(x.selected_settings,x.settings_digest)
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

  private request(operation: string, connection: string, revision: number, body: unknown, timeoutMs: number, expectedGeneration?: string): Promise<Reply | null> {
    if (this.stopped || timeoutMs <= 0) return Promise.resolve(null)
    if (expectedGeneration !== undefined && this.client.ownerSessionGeneration !== expectedGeneration) return Promise.resolve(null)
    const requestId = randomUUID()
    return new Promise(resolve => {
      const finish = (value: Reply | null): void => {
        clearTimeout(timer)
        this.client.removeListener('core-event', receive)
        resolve(value)
      }
      const receive = (event: CoreEvent): void => {
        if (expectedGeneration !== undefined && this.client.ownerSessionGeneration !== expectedGeneration) return
        if (event.eventType !== OWNER_TASK_REPLY || event.sequenceId !== 0 || event.payload.length > 16_384) return
        try {
          const value = record(JSON.parse(event.payload))
          if (value?.request_id === requestId && typeof value.accepted === 'boolean') finish(value as unknown as Reply)
        } catch { /* malformed response is not a receipt */ }
      }
      const timer = setTimeout(() => finish(null), timeoutMs)
      this.client.on('core-event', receive)
      if ((expectedGeneration !== undefined && this.client.ownerSessionGeneration !== expectedGeneration)
        || !this.client.sendConnectedOnly({ requestId, remoteConversationChannels: {
        schemaVersion: 1, operation, connectionId: connection,
        expectedVersion: revision, idempotencyKey: requestId,
        payload: body === null ? Buffer.alloc(0) : Buffer.from(JSON.stringify(body), 'utf8')
      }})) finish(null)
    })
  }

  private async ack(lease: Lease, outcome: string, v2?: SelectedOrdinaryModeV2Reservation,
    policy?: SourceWritePolicySnapshot, expectedGeneration?: string, ownerWritePolicy?:OwnerWritePolicyReceipt): Promise<Outcome> {
    if (Date.now() >= lease.lease_expires_at_ms || this.stopped) return 'unknown'
    if (expectedGeneration !== undefined && this.client.ownerSessionGeneration !== expectedGeneration) return 'unknown'
    if (v2 && ((v2.settings.permission_mode === 'full') !== !!ownerWritePolicy
      || (policy && (policy.projectId !== lease.project_id || policy.projectVersion !== lease.project_version || policy.identityDigest !== lease.identity_digest)))) return 'unknown'
    const reply = await this.request('local_bridge.owner_task_ack', lease.connection_id, lease.grant_revision, {
      operation_id: lease.operation_id, project_id: lease.project_id,
      identity_digest:lease.identity_digest, goal_digest: lease.goal_digest, lease: lease.lease, outcome,
      ...(v2 ? {settings_digest:v2.settingsDigest,
        ...(ownerWritePolicy ? {owner_write_policy:ownerWritePolicy} : {})}
        : lease.selected_settings ? {settings_digest:lease.settings_digest} : {})
    }, lease.lease_expires_at_ms - Date.now() + 1000, expectedGeneration)
    const value = record(reply?.result)
    if (!reply?.accepted || value?.schema_version !== 1 || value.operation_id !== lease.operation_id
      || value.project_id !== lease.project_id) return 'unknown'
    if (v2) {
      if (value.project_version !== lease.project_version || value.identity_digest !== lease.identity_digest
        || !selectedOrdinaryModeV2ReceiptMatches(value.effective_settings,value.settings_digest,v2)) return 'unknown'
    } else if (lease.selected_settings) {
      const selected = parseSelectedOrdinaryReservation(lease.selected_settings,lease.settings_digest)
      if (!selected || !selectedOrdinaryReceiptMatches(value.effective_settings,value.settings_digest,selected)) return 'unknown'
    } else if (Object.hasOwn(value,'settings_digest')) return 'unknown'
    if (value.state === 'admitted' && value.chat_id === lease.chat_id && value.task_id === lease.task_id) {
      if(v2?.settings.permission_mode==='full') {
        const receipt=record(value.owner_write_policy)
        if(!receipt||!ownerWritePolicy||Object.keys(receipt).length!==Object.keys(ownerWritePolicy).length
          ||Object.keys(ownerWritePolicy).some(key=>receipt[key]!==ownerWritePolicy[key as keyof OwnerWritePolicyReceipt])
          ||typeof value.owner_route!=='string'||!value.owner_route||value.owner_route.length>128
          ||typeof value.owner_route_identity!=='string'||!DIGEST.test(value.owner_route_identity))return 'unknown'
        return {outcome:'admitted',ownerRoutePin:{owner_route:value.owner_route,owner_route_identity:value.owner_route_identity}}
      }
      return 'admitted'
    }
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
      const generation = this.client.ownerSessionGeneration
      if (!generation) return
      const modeV2Available = this.client.state.capabilities.includes('ordinary_chat_permission_modes_v1')
      const reply = await this.request('local_bridge.owner_task_requests','local-assistant-list',0,null,6000,generation)
      if (!reply) return // busy/disconnected socket can recover on the next poll
      if (this.client.ownerSessionGeneration !== generation) return
      if (!reply.accepted) { this.unsupported = true; return }
      const body = record(reply.result)
      if (body?.schema_version !== 1 || body.request === null) return
      const lease = parseOwnerTaskLease(body.request)
      if (!lease) return
      const selected = lease.selected_settings ? parseSelectedOrdinaryReservation(lease.selected_settings,lease.settings_digest) : undefined
      const modeV2 = lease.selected_settings && modeV2Available
        ? parseSelectedOrdinaryModeV2Reservation(lease.selected_settings,lease.settings_digest) ?? undefined : undefined
      if (lease.selected_settings && (!selected || !this.client.state.capabilities.includes('ordinary_chat_selected_seed')) && !modeV2) return
      if (modeV2 && !this.client.state.capabilities.includes('ordinary_chat_permission_modes_v1')) return
      let fullPolicy: SourceWritePolicySnapshot | undefined
      let fullWritePolicy: OwnerWritePolicyReceipt | undefined
      let attempted = false
      const reserve = async (workspacePath:string, policy?:SourceWritePolicySnapshot, ownerWritePolicy?:OwnerWritePolicyReceipt) => {
        if (Date.now() >= lease.lease_expires_at_ms || this.stopped || this.client.ownerSessionGeneration !== generation) return 'reservation_failed' as const
        try {
          const result = await this.chats.withOrdinaryReservation({
            chatId: lease.chat_id, workspacePath, taskId: lease.task_id,
            clientMessageId: lease.client_message_id, prompt: lease.goal
          }, async () => {
            if (Date.now() >= lease.lease_expires_at_ms || this.stopped || this.client.ownerSessionGeneration !== generation) return 'rejected'
            attempted = true
            return await this.ack(lease, 'reserved', modeV2, policy, generation, ownerWritePolicy)
          }, {
            connectionId:lease.connection_id, grantRevision:lease.grant_revision, projectId:lease.project_id,
            projectVersion:lease.project_version, identityDigest:lease.identity_digest, promptDigest:lease.goal_digest
          }, selected && !modeV2 ? selected : undefined, modeV2 ? {...modeV2,operationId:lease.operation_id} : undefined, ownerWritePolicy)
          return {result, attempted}
        } catch { return {result:'reservation_failed' as const,attempted} }
      }
      try {
        let result: Awaited<ReturnType<typeof reserve>> | null
        if (modeV2?.settings.permission_mode === 'full') {
          const protectedResult = await this.workspaces.withRegisteredMembership(lease.project_id,lease.project_version,lease.identity_digest,async (workspacePath,permissionMode) => {
            if(permissionMode!=='full')return {result:'reservation_failed' as const,attempted:false}
            const policy=this.workspaces.currentSourceWritePolicy(workspacePath)
            const receipt=await ensureOwnerWritePolicyReceipt(this.client,{
              connectionId:lease.connection_id,grantRevision:lease.grant_revision,projectId:lease.project_id,
              projectVersion:lease.project_version,identityDigest:lease.identity_digest
            },policy,workspacePath,generation,()=>this.workspaces.prepareSourceWritePolicyWhileReserved(workspacePath),lease.lease_expires_at_ms)
            if(!receipt)return {result:'reservation_failed' as const,attempted:false}
            const current=this.workspaces.currentSourceWritePolicy(workspacePath)
            if(!current||current.ownerPolicyEpoch!==receipt.owner_policy_epoch||current.ownerPolicyLineage!==receipt.owner_policy_lineage
              ||current.ownerPolicyDigest!==receipt.owner_policy_digest)return {result:'reservation_failed' as const,attempted:false}
            fullPolicy=current
            fullWritePolicy=receipt
            return reserve(workspacePath,current,receipt)
          })
          result = protectedResult
        } else {
          const ordinaryResult = await this.workspaces.withRegisteredMembership(lease.project_id,lease.project_version,lease.identity_digest,
            (workspacePath,permissionMode) => {
              const rank = {read_only:0,ask:1,full:2} as const
              if (modeV2 && rank[modeV2.settings.permission_mode] > rank[permissionMode]) return Promise.resolve('reservation_failed' as const)
              return reserve(workspacePath)
            })
          result = ordinaryResult
        }
        if (result !== null && typeof result === 'object') {
          attempted = result.attempted
          if (result.result === 'admitted') this.onAdmitted(lease.chat_id)
          else if (result.result === 'chat_capacity' || result.result === 'reservation_failed') {
            if (!attempted && (modeV2?.settings.permission_mode !== 'full' || (fullPolicy&&fullWritePolicy)))
              await this.ack(lease,result.result,modeV2,fullPolicy,generation,fullWritePolicy)
          }
        } else if (result === null&&(modeV2?.settings.permission_mode!=='full'||(fullPolicy&&fullWritePolicy)))
          await this.ack(lease,'project_not_available',modeV2,fullPolicy,generation,fullWritePolicy)
      } catch {
        if (!attempted && (modeV2?.settings.permission_mode !== 'full' || (fullPolicy&&fullWritePolicy)))
          await this.ack(lease,'reservation_failed',modeV2,fullPolicy,generation,fullWritePolicy)
      }
    } finally { this.busy = false }
  }
}
