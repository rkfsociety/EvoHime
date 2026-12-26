import { randomUUID } from 'node:crypto'
import type { CoreEvent, HiveProjectInstructionRequest, HiveProjectInstructionResult } from '@shared/api'
import type { CorePipeClient } from './ipc/pipe-client'

export const MAX_HIVE_INSTRUCTION_BYTES = 8192
const object = (value: unknown): Record<string, unknown> => value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {}

export function validateHiveProjectInstructionRequest(input: unknown): HiveProjectInstructionRequest | null {
  const value = object(input), projectId = value['projectId']
  if (typeof projectId !== 'string' || Buffer.byteLength(projectId,'utf8') > 128 || !projectId
    || projectId.trim() !== projectId || /[\x00-\x1f\x7f-\x9f]/.test(projectId)) return null
  if (value['operation'] === 'get') return {operation:'get',projectId}
  if (value['operation'] !== 'save' || typeof value['text'] !== 'string'
    || Buffer.byteLength(value['text'],'utf8') > MAX_HIVE_INSTRUCTION_BYTES
    || /[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(value['text'])
    || typeof value['expectedRevision'] !== 'number' || !Number.isSafeInteger(value['expectedRevision']) || value['expectedRevision'] < 0
    || typeof value['expectedBindingDigest'] !== 'string' || !/^[0-9a-f]{64}$/.test(value['expectedBindingDigest'])) return null
  return {operation:'save',projectId,text:value['text'],expectedRevision:value['expectedRevision'],expectedBindingDigest:value['expectedBindingDigest']}
}

/** Private correlated Core result; no broadcast acknowledgement can save a draft. */
export function parseHiveInstructionResult(raw: unknown, requestId: string, request: HiveProjectInstructionRequest): HiveProjectInstructionResult | null {
  const value = object(raw), instruction = object(value['instruction'])
  if (value['request_id'] !== requestId || value['accepted'] !== true || instruction['project_id'] !== request.projectId
    || typeof instruction['text'] !== 'string' || Buffer.byteLength(instruction['text'],'utf8') > MAX_HIVE_INSTRUCTION_BYTES
    || typeof instruction['revision'] !== 'number' || !Number.isSafeInteger(instruction['revision']) || instruction['revision'] < 0
    || typeof instruction['binding_digest'] !== 'string' || !/^[0-9a-f]{64}$/.test(instruction['binding_digest'])) return null
  if (request.operation === 'save' && (instruction['text'] !== request.text || instruction['binding_digest'] !== request.expectedBindingDigest
    || (instruction['revision'] !== request.expectedRevision && instruction['revision'] !== request.expectedRevision + 1))) return null
  return {projectId:request.projectId,text:instruction['text'],revision:instruction['revision'],bindingDigest:instruction['binding_digest']}
}

export function requestHiveProjectInstruction(client: CorePipeClient, request: HiveProjectInstructionRequest): Promise<HiveProjectInstructionResult> {
  if (client.state.connection !== 'connected') return Promise.reject(new Error('instruction_unavailable'))
  const requestId = randomUUID()
  const wire = request.operation === 'get' ? {operation:'get',project_id:request.projectId}
    : {operation:'save',project_id:request.projectId,text:request.text,expected_revision:request.expectedRevision,expected_binding_digest:request.expectedBindingDigest}
  return new Promise((resolve,reject) => {
    const finish = (result?: HiveProjectInstructionResult, code = 'instruction_unavailable') => {
      clearTimeout(timer)
      client.off('core-event',receive)
      if (result) resolve(result)
      else reject(new Error(code))
    }
    const receive = (event: CoreEvent) => {
      if (event.eventType !== 'hive.project_instruction.result') return
      let raw: unknown
      try { raw = JSON.parse(event.payload) } catch { return }
      const value = object(raw)
      if (value['request_id'] !== requestId) return
      const result = parseHiveInstructionResult(raw,requestId,request)
      const code = value['error_code'] === 'instruction_revision_conflict' ? 'instruction_revision_conflict' : 'instruction_unavailable'
      finish(result ?? undefined,code)
    }
    const timer = setTimeout(()=>finish(),10_000)
    client.on('core-event',receive)
    const result = client.send({requestId,setHiveSetting:{schemaVersion:1,requestId,key:'project_instruction',value:JSON.stringify(wire)}})
    if (result !== 'queued') finish()
  })
}
