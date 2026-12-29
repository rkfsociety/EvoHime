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

  it('signed status takes a fresh installed observation rather than cached Shell startup versions', async () => {
    vi.useFakeTimers()
    const emitter=new EventEmitter()
    const status={...disabledUpdateStatus('main'),phase:'idle' as const,installedModules:{core:'0.0.1008',shell:'0.0.256',ui:'0.0.571',cli:'0.0.117'}}
    let delivered=false
    const receipt=vi.fn()
    const client=Object.assign(emitter,{state:{connection:'connected'},send:vi.fn(),
      sendConnectedOnly:(envelope:{requestId:string;remoteConversationChannels:{operation:string;payload:Buffer}})=>{
        const {operation,payload}=envelope.remoteConversationChannels
        const result=operation==='local_bridge.owner_update_poll'
          ?{owner_update_control:true,command:delivered?null:{connection_id:'local-assistant-22222222-2222-4222-8222-222222222222',
            operation_id:'11111111-1111-4111-8111-111111111111',grant_revision:3,action:'status',claim_expires_at_ms:Date.now()+60000}}
          :(receipt(JSON.parse(payload.toString())),{owner_update_control:true,acknowledged:true})
        delivered=true
        queueMicrotask(()=>emitter.emit('core-event',{sequenceId:0,eventType:'local_assistant_owner_update.result',payload:JSON.stringify({request_id:envelope.requestId,accepted:true,result})}))
        return true
      }}) as unknown as CorePipeClient
    const statusForLocalAssistant=vi.fn(()=>status),checkForLocalAssistant=vi.fn()
    const stop=startLocalAssistantUpdateControl(client,{statusForLocalAssistant,checkForLocalAssistant})
    try {
      await vi.advanceTimersByTimeAsync(8000)
      expect(statusForLocalAssistant).toHaveBeenCalledTimes(1)
      expect(checkForLocalAssistant).not.toHaveBeenCalled()
      expect(receipt).toHaveBeenCalledWith(expect.objectContaining({result:expect.objectContaining({check_outcome:'not_requested',
        installed_modules:[{module:'cli',version:'0.0.117'},{module:'core',version:'0.0.1008'},{module:'shell',version:'0.0.256'},{module:'ui',version:'0.0.571'}]})}))
    } finally {stop();vi.useRealTimers()}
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
      send: vi.fn(),
      sendConnectedOnly: (envelope: { requestId: string; remoteConversationChannels: { operation: string; payload: Buffer } }) => {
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
        return true
      }
    }) as unknown as CorePipeClient
    const checkForLocalAssistant = vi.fn(async () => ({ status, outcome: 'observed' as const }))
    const stop = startLocalAssistantUpdateControl(client, { statusForLocalAssistant: () => status, checkForLocalAssistant })
    try {
      await vi.advanceTimersByTimeAsync(8_000)
      expect(checkForLocalAssistant).toHaveBeenCalledTimes(1)
      expect(calls.filter(op => op === 'local_bridge.owner_update_ack')).toHaveLength(1)
      expect(client.send).not.toHaveBeenCalled()
    } finally { stop(); vi.useRealTimers() }
  })

  it.each([
    { kind: 'rejected', errorCode: 'operation_conflict', reason: 'rejected', coreCode: 'operation_conflict' },
    { kind: 'rejected', errorCode: 'secret/raw/path', reason: 'rejected', coreCode: undefined },
    { kind: 'timeout', errorCode: undefined, reason: 'timeout', coreCode: undefined },
    { kind: 'unavailable', errorCode: undefined, reason: 'unavailable', coreCode: undefined },
    { kind: 'invalid_reply', errorCode: undefined, reason: 'invalid_reply', coreCode: undefined }
  ])('does not replay a claimed check after $kind and logs bounded receipt metadata', async ({kind, errorCode, reason, coreCode}) => {
    vi.useFakeTimers()
    const emitter = new EventEmitter()
    const status = { ...disabledUpdateStatus('main'), phase: 'ready' as const }
    const id = '11111111-1111-4111-8111-111111111111'
    const grant = 'local-assistant-22222222-2222-4222-8222-222222222222'
    let delivered = false
    const calls: string[] = []
    const client = Object.assign(emitter, {
      state: { connection: 'connected' },
      send: vi.fn(),
      sendConnectedOnly: (envelope: { requestId: string; remoteConversationChannels: { operation: string } }) => {
        const { operation } = envelope.remoteConversationChannels
        calls.push(operation)
        let reply: unknown
        if (operation === 'local_bridge.owner_update_poll') {
          reply = { accepted: true, result: { owner_update_control: true, command: delivered ? null : {
            connection_id: grant, operation_id: id, grant_revision: 3, action: 'check', claim_expires_at_ms: Date.now() + 60_000
          } } }
          delivered = true
        } else {
          if (kind === 'timeout') return true
          if (kind === 'unavailable') return false
          reply = kind === 'rejected' ? { accepted: false, error_code: errorCode } :
            { accepted: true, result: { owner_update_control: true, acknowledged: false } }
        }
        queueMicrotask(() => emitter.emit('core-event', { sequenceId: 0, taskId: '',
          eventType: 'local_assistant_owner_update.result', payload: JSON.stringify({ request_id: envelope.requestId, ...(reply as object) }) }))
        return true
      }
    }) as unknown as CorePipeClient
    const checkForLocalAssistant = vi.fn(async () => ({ status, outcome: 'observed' as const }))
    const diagnostic = vi.fn()
    const stop = startLocalAssistantUpdateControl(client, { statusForLocalAssistant: () => status, checkForLocalAssistant }, diagnostic)
    try {
      await vi.advanceTimersByTimeAsync(20_000)
      expect(checkForLocalAssistant).toHaveBeenCalledTimes(1)
      expect(calls.filter(op => op === 'local_bridge.owner_update_ack')).toHaveLength(1)
      expect(client.send).not.toHaveBeenCalled()
      expect(diagnostic).toHaveBeenCalledTimes(1)
      expect(diagnostic).toHaveBeenCalledWith('warn', 'local_assistant_update.receipt_unavailable',
        { stage: 'ack', reason, action: 'check', ...(coreCode ? { coreCode } : {}) })
    } finally { stop(); vi.useRealTimers() }
  })

  it('bounds consecutive disconnected-only poll failures and never queues a request', async () => {
    vi.useFakeTimers()
    const client = Object.assign(new EventEmitter(), {
      state: { connection: 'connected' }, send: vi.fn(), sendConnectedOnly: vi.fn(() => false)
    }) as unknown as CorePipeClient
    const status = disabledUpdateStatus('main')
    const checkForLocalAssistant = vi.fn()
    const diagnostic = vi.fn()
    const stop = startLocalAssistantUpdateControl(client, { statusForLocalAssistant: () => status, checkForLocalAssistant }, diagnostic)
    try {
      await vi.advanceTimersByTimeAsync(30_000)
      expect(client.send).not.toHaveBeenCalled()
      expect(checkForLocalAssistant).not.toHaveBeenCalled()
      expect(diagnostic).toHaveBeenCalledExactlyOnceWith('warn', 'local_assistant_update.receipt_unavailable',
        { stage: 'poll', reason: 'unavailable' })
    } finally { stop(); vi.useRealTimers() }
  })

  it('rejects invalid claim metadata without checking or acknowledging it', async () => {
    vi.useFakeTimers()
    const emitter = new EventEmitter()
    const client = Object.assign(emitter, {
      state: { connection: 'connected' }, send: vi.fn(),
      sendConnectedOnly: vi.fn((envelope: { requestId: string }) => {
        queueMicrotask(() => emitter.emit('core-event', { sequenceId: 0,
          eventType: 'local_assistant_owner_update.result', payload: JSON.stringify({
            request_id: envelope.requestId, accepted: true, result: { owner_update_control: true, command: {
              connection_id: 'private/raw/value', action: 'check'
            } }
          }) }))
        return true
      })
    }) as unknown as CorePipeClient
    const checkForLocalAssistant = vi.fn()
    const diagnostic = vi.fn()
    const stop = startLocalAssistantUpdateControl(client, { statusForLocalAssistant: () => disabledUpdateStatus('main'), checkForLocalAssistant }, diagnostic)
    try {
      await vi.advanceTimersByTimeAsync(8_000)
      expect(checkForLocalAssistant).not.toHaveBeenCalled()
      expect(client.send).not.toHaveBeenCalled()
      expect(client.sendConnectedOnly).toHaveBeenCalledTimes(3)
      expect(diagnostic).toHaveBeenCalledTimes(1)
      expect(diagnostic).toHaveBeenCalledWith('warn', 'local_assistant_update.receipt_unavailable',
        { stage: 'claim', reason: 'invalid_claim' })
    } finally { stop(); vi.useRealTimers() }
  })
})
