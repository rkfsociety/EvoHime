import { randomUUID } from 'node:crypto'
import type { CoreEvent } from '@shared/api'
import type { UpdateStatus } from '@shared/update'
import type { CorePipeClient } from '../ipc/pipe-client'
import type { ShellLog } from '../diagnostics/logger'
import type { ModuleUpdateService } from './module-update-service'

type CheckOutcome = 'not_requested' | 'observed' | 'busy' | 'unavailable'
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const VERSION = /^[0-9]+\.[0-9]+\.[0-9]+$/
const PHASES = ['disabled', 'idle', 'checking', 'up-to-date', 'available', 'preparing', 'ready', 'applying', 'failed']
function object(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : {}
}

/** Dedicated Core owner reply: never forward its payload to renderer,
 * diagnostics or the user/agent activity timer. Each caller still correlates
 * the response independently using its main-process request UUID. */
export function isLocalAssistantUpdateReply(event: CoreEvent): boolean {
  return event.eventType === 'local_assistant_owner_update.result' && event.sequenceId === 0
}

function versions(value: Readonly<Record<string, string>> | undefined) {
  return Object.entries(value ?? {}).filter(([module, version]) =>
    module.length <= 48 && /^[a-z0-9-]+$/.test(module) && typeof version === 'string' &&
    version.length <= 32 && VERSION.test(version))
    .sort(([left], [right]) => left.localeCompare(right)).slice(0, 64)
    .map(([module, version]) => ({ module, version }))
}

/** A bounded, metadata-only projection, never a proof of publication/installation.
 * Do not include native error strings, release notes, paths, URLs or capabilities. */
export function localAssistantUpdateSnapshot(status: UpdateStatus, outcome: CheckOutcome, now = Date.now()) {
  return {
    phase: PHASES.includes(status.phase) ? status.phase : 'failed',
    installed_modules: versions(status.installedModules),
    available_modules: versions(status.availableModuleVersions),
    restart_required: status.restartRequired === true,
    observed_at_ms: now,
    check_outcome: outcome
  }
}

type OwnerUpdateStage = 'poll' | 'claim' | 'check' | 'ack'
type OwnerUpdateReason = 'unavailable' | 'timeout' | 'rejected' | 'invalid_reply' | 'invalid_claim' | 'expired' | 'disconnected' | 'check_unavailable' | 'unexpected'
const CORE_REJECTION_CODES = ['operation_conflict', 'operation_not_available', 'invalid_request', 'permission_denied', 'storage_failed', 'revision_conflict', 'local_assistant_unavailable'] as const
type CoreRejectionCode = typeof CORE_REJECTION_CODES[number]
class OwnerUpdateError extends Error {
  constructor(readonly reason: OwnerUpdateReason, readonly coreCode?: CoreRejectionCode) { super(reason) }
}
function rejectionCode(value: unknown): CoreRejectionCode | undefined {
  return typeof value === 'string' && CORE_REJECTION_CODES.some(code => code === value) ? value as CoreRejectionCode : undefined
}

function privateOwnerCall(client: CorePipeClient, operation: 'local_bridge.owner_update_poll' | 'local_bridge.owner_update_ack', payload?: unknown): Promise<unknown> {
  const requestId = randomUUID()
  if (client.state.connection !== 'connected') return Promise.reject(new OwnerUpdateError('unavailable'))
  return new Promise((resolve, reject) => {
    let settled = false
    const finish = (error?: Error, value?: unknown) => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      client.off('core-event', receive)
      if (error) reject(error)
      else resolve(value)
    }
    const receive = (event: CoreEvent) => {
      if (!isLocalAssistantUpdateReply(event)) return
      let value: Record<string, unknown>
      try { value = object(JSON.parse(event.payload)) } catch { return }
      if (value['request_id'] !== requestId) return
      const result = object(value['result'])
      if (value['accepted'] === false) finish(new OwnerUpdateError('rejected', rejectionCode(value['error_code'])))
      else if (value['accepted'] !== true || result['owner_update_control'] !== true) finish(new OwnerUpdateError('invalid_reply'))
      else finish(undefined, result)
    }
    const timer = setTimeout(() => finish(new OwnerUpdateError('timeout')), 8_000)
    timer.unref?.()
    client.on('core-event', receive)
    const sent = client.sendConnectedOnly({
      requestId,
      remoteConversationChannels: {
        schemaVersion: 1, operation, connectionId: 'local-assistant-update',
        expectedVersion: 0, idempotencyKey: requestId,
        payload: payload === undefined ? Buffer.alloc(0) : Buffer.from(JSON.stringify(payload), 'utf8')
      }
    })
    if (!sent) finish(new OwnerUpdateError('unavailable'))
  })
}

type UpdateController = Pick<ModuleUpdateService, 'statusForLocalAssistant' | 'checkForLocalAssistant'>

/** Started only in the packaged trusted main process. One job at a time,
 * guarded by Core's durable claim. Unknown result is never retried automatically.
 * Application restart leaves the independent client's pairing grant unchanged. */
export function startLocalAssistantUpdateControl(client: CorePipeClient, service: UpdateController, diagnostic?: ShellLog): () => void {
  let stopped = false
  let inFlight = false
  const lastUnclaimedFailureAt: Partial<Record<'poll' | 'claim', number>> = {}
  const report = (stage: OwnerUpdateStage, error: OwnerUpdateError, action?: 'status' | 'check') => {
    // No command, response, identifier or native exception leaves this private
    // bridge. Poll failures can repeat while offline; keep that signal bounded.
    if (stage === 'poll' || stage === 'claim') {
      const now = Date.now()
      const last = lastUnclaimedFailureAt[stage]
      if (last !== undefined && now - last < 60_000) return
      lastUnclaimedFailureAt[stage] = now
    }
    diagnostic?.('warn', 'local_assistant_update.receipt_unavailable', {
      stage, reason: error.reason, ...(action ? { action } : {}), ...(error.coreCode ? { coreCode: error.coreCode } : {})
    })
  }
  const tick = async () => {
    if (stopped || inFlight || client.state.connection !== 'connected') return
    inFlight = true
    let stage: OwnerUpdateStage = 'poll'
    let requestedAction: 'status' | 'check' | undefined
    try {
      const owner = object(await privateOwnerCall(client, 'local_bridge.owner_update_poll'))
      if (stopped || owner['command'] === null) return
      stage = 'claim'
      const command = object(owner['command'])
      const connection = command['connection_id'], id = command['operation_id'], action = command['action']
      const revision = command['grant_revision'], expires = command['claim_expires_at_ms']
      if (typeof connection !== 'string' || !connection.startsWith('local-assistant-')
          || !UUID.test(connection.slice('local-assistant-'.length))
          || typeof id !== 'string' || !UUID.test(id)
          || (action !== 'status' && action !== 'check')
          || typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision <= 0
          || typeof expires !== 'number' || !Number.isSafeInteger(expires)) throw new OwnerUpdateError('invalid_claim')
      requestedAction = action
      if (expires <= Date.now()) throw new OwnerUpdateError('expired')
      if (client.state.connection !== 'connected') throw new OwnerUpdateError('disconnected')
      stage = 'check'
      let status = service.statusForLocalAssistant(), outcome: CheckOutcome = 'not_requested'
      if (action === 'check') {
        try {
          const checked = await service.checkForLocalAssistant()
          status = checked.status
          outcome = checked.outcome
        } catch {
          report(stage, new OwnerUpdateError('check_unavailable'), requestedAction)
          status = service.statusForLocalAssistant(); outcome = 'unavailable'
        }
      }
      if (stopped) return
      stage = 'ack'
      if (client.state.connection !== 'connected') throw new OwnerUpdateError('disconnected')
      if (Date.now() >= expires) throw new OwnerUpdateError('expired')
      const result = localAssistantUpdateSnapshot(status, outcome)
      const receipt = object(await privateOwnerCall(client, 'local_bridge.owner_update_ack', {
        connection_id: connection, operation_id: id, grant_revision: revision, result
      }))
      if (receipt['acknowledged'] !== true) throw new OwnerUpdateError('invalid_reply')
    } catch (error) {
      // Core retains a bounded unknown receipt. Never retry a claimed effect.
      if (!stopped) report(stage, error instanceof OwnerUpdateError ? error : new OwnerUpdateError('unexpected'), requestedAction)
    }
    finally { inFlight = false }
  }
  const timer = setInterval(() => void tick(), 2_500)
  timer.unref?.()
  return () => { stopped = true; clearInterval(timer) }
}
