import { EventEmitter } from 'node:events'
import { describe, expect, it, vi } from 'vitest'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import { isLocalAssistantUpdateReply, localAssistantUpdateSnapshot, startLocalAssistantUpdateControl } from '../src/main/update/local-assistant-update'
import { disabledUpdateStatus } from '../src/shared/update'

describe('private owner update control', () => {
  it('projects only bounded metadata, never native errors, notes or arbitrary versions', () => {
    const status = {
      ...disabledUpdateStatus('main'), phase: 'available' as const,
      installedModules: { core: '0.0.999', 'invalid/path': '0.0.999', weird: 'private/path' },
      availableModuleVersions: { core: '0.0.1000' },
      error: 'private/location', detail: 'secret result'
    }
    const value = localAssistantUpdateSnapshot(status, 'observed', 10)
    expect(value).toEqual({ phase: 'available',
      installed_modules: [{ module: 'core', version: '0.0.999' }],
      available_modules: [{ module: 'core', version: '0.0.1000' }],
      restart_required: false, observed_at_ms: 10, check_outcome: 'observed' })
  })

  it('uses the existing check path once, returns only a private receipt, and never invokes apply', async () => {
    vi.useFakeTimers()
    const emitter = new EventEmitter()
    const status = { ...disabledUpdateStatus('main'), phase: 'available' as const, installedModules: { core: '0.0.999' } }
    const id = '11111111-1111-4111-8111-111111111111'
    const grant = 'local-assistant-22222222-2222-4222-8222-222222222222'
    const calls: string[] = []
    let delivered = false
    const client = Object.assign(emitter, {
      state: { connection: 'connected' },
      send: (envelope: { requestId: string; remoteConversationChannels: { operation: string; payload: Buffer } }) => {
        const { operation, payload } = envelope.remoteConversationChannels
        calls.push(operation)
        let result: unknown
        if (operation === 'local_bridge.owner_update_poll') {
          result = { owner_update_control: true, command: delivered ? null : {
            connection_id: grant, operation_id: id, grant_revision: 3, action: 'check', claim_expires_at_ms: Date.now() + 60_000
          }}
          delivered = true
        } else {
          const ack = JSON.parse(payload.toString())
          expect(ack.operation_id).toBe(id)
          expect(ack.result.check_outcome).toBe('observed')
          expect(ack.result.installed_modules).toEqual([{ module: 'core', version: '0.0.999' }])
          result = { owner_update_control: true, acknowledged: true }
        }
        const event = { sequenceId: 0, taskId: '', eventType: 'local_assistant_owner_update.result',
          executionEvent: null, payload: JSON.stringify({ request_id: envelope.requestId, accepted: true, result }) }
        expect(isLocalAssistantUpdateReply(event)).toBe(true)
        queueMicrotask(() => emitter.emit('core-event', event))
        return 'queued'
      }
    }) as unknown as CorePipeClient
    const checkForLocalAssistant = vi.fn(async () => ({ status, outcome: 'observed' as const }))
    const stop = startLocalAssistantUpdateControl(client, { status, checkForLocalAssistant })
    try {
      await vi.advanceTimersByTimeAsync(8_000)
      expect(checkForLocalAssistant).toHaveBeenCalledTimes(1)
      expect(calls.filter(op => op === 'local_bridge.owner_update_ack')).toHaveLength(1)
    } finally { stop(); vi.useRealTimers() }
  })
})
