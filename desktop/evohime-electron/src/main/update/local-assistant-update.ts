import { randomUUID } from 'node:crypto'
import type { CoreEvent } from '@shared/api'
import type { UpdateStatus } from '@shared/update'
import type { CorePipeClient } from '../ipc/pipe-client'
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

function privateOwnerCall(client: CorePipeClient, operation: 'local_bridge.owner_update_poll' | 'local_bridge.owner_update_ack', payload?: unknown): Promise<unknown> {
  const requestId = randomUUID()
  if (client.state.connection !== 'connected') return Promise.reject(new Error('update_bridge_unavailable'))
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
      if (value['accepted'] !== true || result['owner_update_control'] !== true) finish(new Error('update_bridge_rejected'))
      else finish(undefined, result)
    }
    const timer = setTimeout(() => finish(new Error('update_bridge_unknown')), 8_000)
    timer.unref?.()
    client.on('core-event', receive)
    const result = client.send({
      requestId,
      remoteConversationChannels: {
        schemaVersion: 1, operation, connectionId: 'local-assistant-update',
        expectedVersion: 0, idempotencyKey: requestId,
        payload: payload === undefined ? Buffer.alloc(0) : Buffer.from(JSON.stringify(payload), 'utf8')
      }
    })
    if (result !== 'queued') finish(new Error('update_bridge_unavailable'))
  })
}

type UpdateController = Pick<ModuleUpdateService, 'status' | 'checkForLocalAssistant'>

/** Started only in the packaged trusted main process. One job at a time,
 * guarded by Core's durable claim. Unknown result is never retried automatically.
 * Application restart leaves the independent client's pairing grant unchanged. */
export function startLocalAssistantUpdateControl(client: CorePipeClient, service: UpdateController): () => void {
  let stopped = false
  let inFlight = false
  const tick = async () => {
    if (stopped || inFlight || client.state.connection !== 'connected') return
    inFlight = true
    try {
      const owner = object(await privateOwnerCall(client, 'local_bridge.owner_update_poll'))
      const command = object(owner['command'])
      const connection = command['connection_id'], id = command['operation_id'], action = command['action']
      const revision = command['grant_revision'], expires = command['claim_expires_at_ms']
      if (stopped || typeof connection !== 'string' || !connection.startsWith('local-assistant-')
          || !UUID.test(connection.slice('local-assistant-'.length))
          || typeof id !== 'string' || !UUID.test(id)
          || (action !== 'status' && action !== 'check')
          || typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision <= 0
          || typeof expires !== 'number' || !Number.isSafeInteger(expires) || expires <= Date.now()) return
      if (client.state.connection !== 'connected') return
      let status = service.status, outcome: CheckOutcome = 'not_requested'
      if (action === 'check') {
        try {
          const checked = await service.checkForLocalAssistant()
          status = checked.status
          outcome = checked.outcome
        } catch { status = service.status; outcome = 'unavailable' }
      }
      if (stopped || client.state.connection !== 'connected' || Date.now() >= expires) return
      const result = localAssistantUpdateSnapshot(status, outcome)
      await privateOwnerCall(client, 'local_bridge.owner_update_ack', {
        connection_id: connection, operation_id: id, grant_revision: revision, result
      })
    } catch { /* Core retains a bounded unknown receipt. No repeated side effect. */ }
    finally { inFlight = false }
  }
  const timer = setInterval(() => void tick(), 2_500)
  timer.unref?.()
  return () => { stopped = true; clearInterval(timer) }
}
