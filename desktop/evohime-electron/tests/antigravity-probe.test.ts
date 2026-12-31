import { describe, expect, it } from 'vitest'
import { parseAntigravityProbeReply } from '../src/shared/antigravity-probe'
import { buildAntigravityProbeEnvelope, requestAntigravityProbe } from '../src/main/antigravity-probe'
import { EventEmitter } from 'node:events'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'

const id = '12345678-1234-4234-8234-1234567890ab'
const status = {
  installed: true, cli_version: '1.6.5', login_status: 'unknown', models: [{ id: 'gemini-carbon-medium' }],
  catalog_digest: 'a'.repeat(64), catalog_kind: 'flat_cli',
  acp_protocol_version: null, probe_error: null,
  execution_available: false, execution_block_reason: 'antigravity_execution_policy_unverified'
}
const parse = (patch: Record<string, unknown> = {}) => parseAntigravityProbeReply({ request_id: id, status: { ...status, ...patch } }, id)

describe('Antigravity metadata preview receipt', () => {
  it('uses the declared owner local-bridge probe operation', () => {
    const envelope = buildAntigravityProbeEnvelope(id)
    expect(envelope.remoteConversationChannels.operation).toBe('local_bridge.owner_antigravity_probe')
    expect(envelope.remoteConversationChannels.connectionId).toBe('antigravity-metadata')
    expect(JSON.parse(Buffer.from(envelope.remoteConversationChannels.payload).toString('utf8'))).toEqual({ operation: 'probe' })
    expect('setHiveSetting' in envelope).toBe(false)
  })
  it('accepts a dynamic model ID without granting execution', () => {
    expect(parse()).toEqual(status)
    expect(parseAntigravityProbeReply({ request_id: id, status: null }, id)).toBeNull()
    expect(parseAntigravityProbeReply({ request_id: 'other', status }, id)).toBeUndefined()
  })
  it('accepts only the three login status enums and rejects leaking status fields', () => {
    for (const login_status of ['signed_in', 'signed_out', 'unknown']) {
      expect(parse({ login_status })).toMatchObject({ login_status })
    }
    expect(parse({ login_status: 'email@example.com' })).toBeUndefined()
    expect(parse({ login_status: 'logged in', login_output: 'token' })).toBeUndefined()
    expect(parse({ cli_version: '1.5.27', login_status: 'signed_in' })).toBeUndefined()
    expect(parse({ installed: false, cli_version: null, login_status: 'signed_in' })).toBeUndefined()
  })
  it('rejects forged readiness, unknown or leaking fields and invalid catalog', () => {
    for (const patch of [
      { execution_available: true }, { execution_block_reason: 'ready' }, { secret: 'example' },
      { probe_error: 'raw stderr' }, { acp_protocol_version: 1 },
      { installed: false }, { models: [...status.models, ...status.models] },
      { models: [{ ...status.models[0], id: '../path' }] }, { models: [{ ...status.models[0], id: 'C:/Users/secret' }] }, { models: [{ ...status.models[0], base_model_id: 'gemini-carbon' }] }, { models: [{ id: 'ok', label: '\u0000' }] },
      { models: [{ id: 'ok', label: 'good', config_path: 'example' }] }
    ]) expect(parse(patch)).toBeUndefined()
  })
})

describe('Antigravity owner metadata request', () => {
  it('does not send without the exact capability and ignores unrelated replies', async () => {
    const client = Object.assign(new EventEmitter(), {
      state: { connection: 'connected', capabilities: [] as string[] },
      sent: [] as ReturnType<typeof buildAntigravityProbeEnvelope>[],
      sendConnectedOnly(envelope: ReturnType<typeof buildAntigravityProbeEnvelope>) {
        this.sent.push(envelope)
        return true
      }
    })
    const typed = client as unknown as CorePipeClient
    expect(await requestAntigravityProbe(typed)).toBeNull()
    expect(client.sent).toHaveLength(0)
    client.state.capabilities = ['antigravity_metadata_probe_v1']
    expect(await requestAntigravityProbe(typed)).toBeNull()
    expect(client.sent).toHaveLength(0)
    client.state.capabilities = ['antigravity_metadata_probe_v1', 'antigravity_login_status_v1']
    const pending = requestAntigravityProbe(typed)
    const requestId = client.sent[0]!.requestId
    client.emit('antigravity-metadata-result', JSON.stringify({request_id: 'unrelated', accepted: true, result: {status}}))
    client.emit('antigravity-metadata-result', JSON.stringify({request_id: requestId, accepted: true, result: {status}}))
    expect(await pending).toEqual(status)
    expect(client.listenerCount('antigravity-metadata-result')).toBe(0)
  })
})
