import { randomUUID } from 'node:crypto'
import type { CoreEvent, PersonalDelegationHistoryItem, PersonalDelegationProposal, PersonalDelegationResult } from '@shared/api'
import type { CorePipeClient } from './ipc/pipe-client'
import type { ChatStore } from './chat-store'
import type { WorkspaceService } from './workspace-service'
import { materializeDelegatedChatReceipt } from './delegated-chat-receipt'

const digestPattern = /^[a-f0-9]{64}$/
const handoffPattern = /^personal-project-[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/
const record = (value: unknown): Record<string, unknown> => value && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : {}

type HandoffOperation = 'propose' | 'prepare_project' | 'confirm_project' | 'launch_project' | 'get' | 'list_source'

/** One request-correlated authenticated reply, not the shared metadata event. */
function requestHandoff(client: CorePipeClient, operation: HandoffOperation, id: string, version: number, packet: object = {}): Promise<Record<string, unknown>> {
  if (client.state.connection !== 'connected') return Promise.reject(new Error('handoff-unavailable'))
  const requestId = randomUUID()
  return new Promise((resolve, reject) => {
    const finish = (value?: Record<string, unknown>) => {
      clearTimeout(timer)
      client.off('core-event', receive)
      if (value) resolve(value)
      else reject(new Error('handoff-result-unknown'))
    }
    const receive = (event: CoreEvent) => {
      if (event.eventType !== 'typed_agent_handoff_contract.result') return
      let value: Record<string, unknown>
      try { value = record(JSON.parse(event.payload)) } catch { return }
      if (value['request_id'] !== requestId) return
      if (value['handoff_id'] !== id) { finish(); return }
      finish(value)
    }
    const timer = setTimeout(() => finish(), 15_000)
    client.on('core-event', receive)
    const result = client.send({
      requestId,
      typedAgentHandoffContract: {
        schemaVersion: 1, requestId, operation, handoffId: id,
        packetJson: Buffer.from(operation === 'get' || operation === 'list_source' ? '' : JSON.stringify(packet), 'utf8'),
        actor: 'local-controller', reason: 'explicit personal project delegation',
        expectedVersion: version, idempotencyKey: requestId
      }
    })
    if (result !== 'queued') finish()
  })
}

function boundedObjective(value: unknown): value is string {
  return typeof value === 'string' && value.trim() === value && value.length > 0
    && Buffer.byteLength(value, 'utf8') <= 512 && !/[\x00-\x1f\x7f-\x9f]/.test(value)
}

/** Construct a bounded proposal from an explicit user objective. No source
 * conversation content, refs, permissions or model settings are copied. */
export function personalHandoffPacket(id: string, objective: string, createdAt: number): object {
  if (!handoffPattern.test(id) || !boundedObjective(objective)) throw new Error('invalid-handoff-objective')
  return {
    version: 1, handoff_id: id, from: 'personal-chat', target: 'project-reader',
    objective, reason_code: 'user_requested', summary: 'Explicit read-only project task',
    checkpoint_ref: null, artifact_refs: [], evidence_refs: [], open_questions: [], blockers: [],
    goal_id: null, workflow_run_id: id, parent_run_id: null,
    requested_context: {max_bytes: 512, include_checkpoint: false, include_artifacts: false, include_evidence: false, include_messages: false},
    created_at_ms: createdAt, expires_at_ms: createdAt + 15 * 60_000
  }
}

/** Only an exact target returned by Core can be displayed/confirmed. */
export function parsePersonalProposal(raw: unknown, id: string): PersonalDelegationProposal | null {
  const value = record(raw)
  if (value['handoff_id'] !== id || !handoffPattern.test(id) || value['dispatch_state']) return null
  const phase = value['state'] ?? value['status']
  const version = value['version']
  if ((phase !== 'proposed' && phase !== 'accepted') || typeof version !== 'number'
    || !Number.isSafeInteger(version) || version !== (phase === 'proposed' ? 2 : 3)) return null
  const target = record(value['target'] ?? record(value['record'])['project_target'])
  const project = record(target['project'])
  const source = record(target['source'])
  const projectId = project['project_id'], projectTitle = project['project_title'], canonicalWorkspace = project['canonical_workspace']
  const identityDigest = project['identity_digest'], sourceTaskId = source['task_id']
  const objective = target['objective'], proposalDigest = target['proposal_digest']
  if (target['permission_mode'] !== 'read_only' || typeof projectId !== 'string' || !/^shell-project-[a-f0-9]{64}$/.test(projectId)
    || typeof projectTitle !== 'string' || !projectTitle || typeof canonicalWorkspace !== 'string' || !canonicalWorkspace
    || typeof identityDigest !== 'string' || !digestPattern.test(identityDigest)
    || typeof sourceTaskId !== 'string' || !sourceTaskId || !boundedObjective(objective)
    || typeof proposalDigest !== 'string' || !digestPattern.test(proposalDigest)) return null
  return {handoffId:id, version, projectId, projectTitle, canonicalWorkspace, identityDigest, sourceTaskId, objective, proposalDigest, phase}
}

/** Validate and project only the bounded source-correlated history response. */
export function parsePersonalHistory(raw: unknown, sourceTaskId: string): Extract<PersonalDelegationResult, {kind:'history'}> | null {
  const value = record(raw)
  if (value['status'] !== 'source_history' || value['handoff_id'] !== sourceTaskId
      || !Array.isArray(value['rows']) || value['rows'].length > 16 || typeof value['has_more'] !== 'boolean') return null
  const rows: PersonalDelegationHistoryItem[] = []
  const ids = new Set<string>()
  for (const rawRow of value['rows']) {
    const row = record(rawRow), execution = record(row['execution'])
    const handoffId = row['handoff_id'], projectTitle = row['project_title'], objective = row['objective']
    const recordState = row['record_state'], dispatchState = row['dispatch_state'], executionState = execution['state']
    const updatedAtMs = row['updated_at_ms'], observedAtMs = execution['observed_at_ms'], excerpt = execution['excerpt'], truncated = execution['excerpt_truncated']
    if (typeof handoffId !== 'string' || !handoffPattern.test(handoffId) || ids.has(handoffId)
      || typeof projectTitle !== 'string' || !projectTitle || Buffer.byteLength(projectTitle,'utf8') > 1024
      || !boundedObjective(objective) || typeof recordState !== 'string'
      || !['proposed','accepted','active','completed','rejected','expired','failed','returned','revoked'].includes(recordState)
      || (dispatchState !== null && dispatchState !== 'claimed' && dispatchState !== 'dispatched' && dispatchState !== 'failed')
      || (executionState !== 'unknown' && executionState !== 'started' && executionState !== 'completed' && executionState !== 'partial' && executionState !== 'budget_exhausted' && executionState !== 'failed' && executionState !== 'stopped')
      || (dispatchState !== 'dispatched' && executionState !== 'unknown')
      || typeof updatedAtMs !== 'number' || !Number.isSafeInteger(updatedAtMs) || updatedAtMs < 0
      || (observedAtMs !== undefined && (typeof observedAtMs !== 'number' || !Number.isSafeInteger(observedAtMs) || observedAtMs < 0))
      || (excerpt !== undefined && ((executionState !== 'completed' && executionState !== 'partial' && executionState !== 'budget_exhausted') || typeof excerpt !== 'string' || [...excerpt].length > 1000 || typeof truncated !== 'boolean'))
      || (excerpt === undefined && truncated !== undefined)) return null
    ids.add(handoffId)
    rows.push({handoffId,projectTitle,objective,recordState,dispatchState,executionState,updatedAtMs,
      ...(typeof observedAtMs === 'number' ? {observedAtMs} : {}),
      ...(typeof excerpt === 'string' ? {excerpt,excerptTruncated:truncated === true} : {})})
  }
  return {kind:'history',sourceTaskId,rows,hasMore:value['has_more']}
}

function exactReceipt(expected: Record<string, unknown>, actual: PersonalDelegationProposal | null): actual is PersonalDelegationProposal {
  return actual !== null && (Object.keys(actual) as (keyof PersonalDelegationProposal)[]).every(key => expected[key] === actual[key])
}

/** Existing handoff contract, orchestrated by trusted Shell. Renderer chooses
 * only an already registered project ID and a specific accepted personal turn. */
export async function executePersonalDelegation(
  client: CorePipeClient, workspaces: WorkspaceService, chats: ChatStore, input: unknown
): Promise<PersonalDelegationResult> {
  const value = record(input)
  const operation = value['operation']
  if (operation === 'history') {
    const sourceTaskId = value['sourceTaskId']
    if (typeof sourceTaskId !== 'string' || !/^[a-zA-Z0-9._:-]{1,128}$/.test(sourceTaskId)) throw new Error('invalid-handoff-request')
    const history = parsePersonalHistory(await requestHandoff(client,'list_source',sourceTaskId,0),sourceTaskId)
    if (!history) throw new Error('handoff-history-unavailable')
    return history
  }
  if (operation === 'prepare') {
    const projectId = value['projectId'], sourceTaskId = value['sourceTaskId'], objective = value['objective']
    if (typeof projectId !== 'string' || typeof sourceTaskId !== 'string' || !/^[a-zA-Z0-9._:-]{1,128}$/.test(sourceTaskId)
      || !boundedObjective(objective)) throw new Error('invalid-handoff-request')
    const binding = workspaces.registeredProjectById(projectId)
    if (!binding) throw new Error('project-not-registered')
    const id = 'personal-project-' + randomUUID()
    const proposed = await requestHandoff(client,'propose',id,0,personalHandoffPacket(id,objective,Date.now()))
    if (proposed['state'] !== 'proposed' || proposed['version'] !== 1) throw new Error('handoff-rejected')
    const result = await requestHandoff(client,'prepare_project',id,1,{
      project_id: binding.projectId, source_task_id: sourceTaskId, expected_identity_digest: binding.identityDigest
    })
    const prepared = parsePersonalProposal(result,id)
    if (!prepared || prepared.phase !== 'proposed' || prepared.projectId !== binding.projectId || prepared.identityDigest !== binding.identityDigest
      || prepared.sourceTaskId !== sourceTaskId || prepared.objective !== objective) throw new Error('handoff-rejected')
    return {kind:'proposal',proposal:prepared}
  }

  if (operation === 'confirm' || operation === 'launch') {
    const expected = record(value['receipt']), id = expected['handoffId']
    if (typeof id !== 'string' || !handoffPattern.test(id)) throw new Error('invalid-handoff-request')
    const current = parsePersonalProposal(await requestHandoff(client,'get',id,0),id)
    const phase = operation === 'confirm' ? 'proposed' : 'accepted'
    if (!exactReceipt(expected,current) || current.phase !== phase) throw new Error('handoff-revision-changed')
    const binding = workspaces.registeredProjectById(current.projectId)
    if (!binding || binding.identityDigest !== current.identityDigest) throw new Error('project-not-registered')
    if (operation === 'confirm') {
      const confirmed = parsePersonalProposal(await requestHandoff(client,'confirm_project',id,current.version,{proposal_digest:current.proposalDigest}),id)
      if (!confirmed || confirmed.phase !== 'accepted' || !exactReceipt({...current, phase:'accepted', version:current.version+1},confirmed)) throw new Error('handoff-rejected')
      return {kind:'proposal',proposal:confirmed}
    }
    if (value['confirmReadOnlyExecution'] !== true) throw new Error('handoff-consent-required')
    // After any launch attempt, never replay automatically. Status/get can
    // reconcile a receipt, including local materialization, without dispatch.
    try {
      const launched = await requestHandoff(client,'launch_project',id,current.version,{proposal_digest:current.proposalDigest,confirm_read_only_execution:true})
      return await outcome(chats,id,launched)
    } catch { return {kind:'outcome',handoffId:id,state:'unknown'} }
  }

  if (operation === 'status') {
    const id = value['handoffId']
    if (typeof id !== 'string' || !handoffPattern.test(id)) throw new Error('invalid-handoff-request')
    try { return await outcome(chats,id,await requestHandoff(client,'get',id,0)) }
    catch { return {kind:'outcome',handoffId:id,state:'unknown'} }
  }
  throw new Error('invalid-handoff-request')
}

async function outcome(chats: ChatStore, id: string, value: Record<string, unknown>): Promise<PersonalDelegationResult> {
  const dispatch = value['dispatch_state']
  if (dispatch === 'dispatched') {
    const projected = record(JSON.parse(await materializeDelegatedChatReceipt(JSON.stringify(value),chats)))
    return {kind:'outcome',handoffId:id,state:'dispatched',
      ...(projected['local_chat_materialized'] === true && typeof projected['local_chat_id'] === 'string' ? {localChatId:projected['local_chat_id']} : {})}
  }
  const state = dispatch === 'failed' ? 'failed' : dispatch === 'claimed' ? 'claimed'
    : value['state'] === 'accepted' || value['status'] === 'accepted' || value['state'] === 'proposed' || value['status'] === 'proposed' ? 'not_launched' : 'unknown'
  return {kind:'outcome',handoffId:id,state}
}
