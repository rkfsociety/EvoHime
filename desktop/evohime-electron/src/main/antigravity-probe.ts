import { randomUUID } from 'node:crypto'
import type { CorePipeClient } from './ipc/pipe-client'
import type { ShellState } from '@shared/api'
import { parseAntigravityProbeReply, type AntigravityProbeStatus } from '@shared/antigravity-probe'

export function buildAntigravityProbeEnvelope(requestId: string) {
  return {
    requestId,
    remoteConversationChannels: {
      schemaVersion: 1,
      operation: 'local_bridge.owner_antigravity_probe',
      connectionId: 'antigravity-metadata',
      expectedVersion: 0,
      idempotencyKey: requestId,
      payload: Buffer.from(JSON.stringify({ operation: 'probe' }), 'utf8')
    }
  } as const
}

/** One explicit owner-requested metadata probe, never replayed on reconnect. */
export function requestAntigravityProbe(client: CorePipeClient): Promise<AntigravityProbeStatus | null> {
  if (client.state.connection !== 'connected'
    || !client.state.capabilities.includes('antigravity_metadata_probe_v1')
    || !client.state.capabilities.includes('antigravity_login_status_v1')) return Promise.resolve(null)
  const requestId = randomUUID()
  return new Promise(resolve => {
    let done = false
    const finish = (value: AntigravityProbeStatus | null) => {
      if (done) return
      done = true
      clearTimeout(timer)
      client.off('antigravity-metadata-result', receive)
      client.off('state', onState)
      resolve(value)
    }
    const receive = (payload: string) => {
      if (client.state.connection !== 'connected' || Buffer.byteLength(payload, 'utf8') > 96 * 1024) return
      try {
        const envelope: unknown = JSON.parse(payload)
        const body = typeof envelope === 'object' && envelope !== null ? envelope as Record<string, unknown> : null
        if (!body || body['request_id'] !== requestId) return
        if (body['accepted'] === false) { finish(null); return }
        if (body['accepted'] !== true) return
        const result = body['result'] as Record<string, unknown> | undefined
        const reply = parseAntigravityProbeReply({ request_id: requestId, status: result?.['status'] ?? null }, requestId)
        if (reply !== undefined) finish(reply)
      } catch { /* malformed metadata is not authoritative and is never logged */ }
    }
    const onState = (state: ShellState) => { if (state.connection !== 'connected') finish(null) }
    const timer = setTimeout(() => finish(null), 60_000)
    timer.unref?.()
    client.on('antigravity-metadata-result', receive)
    client.on('state', onState)
    if (!client.sendConnectedOnly(buildAntigravityProbeEnvelope(requestId))) finish(null)
  })
}
