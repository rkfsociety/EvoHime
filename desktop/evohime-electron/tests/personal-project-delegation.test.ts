import { describe, expect, it, vi } from 'vitest'
import { EventEmitter } from 'node:events'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import type { WorkspaceService } from '../src/main/workspace-service'
import type { ChatStore } from '../src/main/chat-store'
import { executePersonalDelegation, parsePersonalHistory, parsePersonalProposal, personalHandoffPacket } from '../src/main/personal-project-delegation'

const id = 'personal-project-12345678-1234-4123-a123-123456789abc'
const projectId = 'shell-project-'+'a'.repeat(64)
const target = {
  project: { project_id:projectId, project_title:'Project', canonical_workspace:'C:\\work\\repo', identity_digest:'b'.repeat(64) },
  source: {task_id:'accepted-source'},
  objective:'Read package.json', permission_mode:'read_only', proposal_digest:'c'.repeat(64)
}
describe('personal project handoff boundary',()=>{
  it('creates only a bounded user objective and no parent context or permissions',()=>{
    const packet=personalHandoffPacket(id,'Read package.json',100)
    expect(packet).toMatchObject({handoff_id:id,objective:'Read package.json',artifact_refs:[],evidence_refs:[],checkpoint_ref:null,goal_id:null,
      requested_context:{include_messages:false,include_checkpoint:false,include_artifacts:false,include_evidence:false}})
    expect(()=>personalHandoffPacket(id,'é'.repeat(257),100)).toThrow()
    expect(()=>personalHandoffPacket(id,'line1\nline2',100)).toThrow()
    expect(()=>personalHandoffPacket('other','Read',100)).toThrow()
  })
  it('rejects stale/foreign/over-broad targets and any dispatch seed as proposal',()=>{
    const raw={handoff_id:id,state:'proposed',version:2,target}
    const proposal=parsePersonalProposal(raw,id)
    expect(proposal).toMatchObject({projectId,sourceTaskId:'accepted-source',objective:'Read package.json',phase:'proposed',version:2})
    expect(parsePersonalProposal({...raw,version:99},id)).toBeNull()
    expect(parsePersonalProposal({...raw,handoff_id:'other'},id)).toBeNull()
    expect(parsePersonalProposal({...raw,target:{...target,permission_mode:'full'}},id)).toBeNull()
    expect(parsePersonalProposal({...raw,dispatch_state:'claimed'},id)).toBeNull()
    expect(parsePersonalProposal({...raw,state:'accepted',version:3},id)?.phase).toBe('accepted')
  })
})


it('fails closed without registered target and requires exact Core source before returning proposal',async()=>{
  const emitter=new EventEmitter()
  let proposalId=''
  const send=vi.fn((command: {requestId:string;typedAgentHandoffContract:{operation:string;handoffId:string;packetJson:Buffer}})=>{
    const wire=command.typedAgentHandoffContract
    proposalId=wire.handoffId
    const reply=wire.operation==='propose'
      ? {handoff_id:proposalId,state:'proposed',version:1}
      : {handoff_id:proposalId,state:'proposed',version:2,target:{...target,source:{task_id:'other-source'}}}
    queueMicrotask(()=>{
      // Shared metadata or a differently correlated reply must be ignored.
      emitter.emit('core-event',{eventType:'typed_agent_handoff_contract.result',payload:JSON.stringify({...reply,request_id:'wrong'})})
      emitter.emit('core-event',{eventType:'typed_agent_handoff_contract.result',payload:JSON.stringify({...reply,request_id:command.requestId})})
    })
    return 'queued'
  })
  const client=Object.assign(emitter,{state:{connection:'connected'},send}) as unknown as CorePipeClient
  const registeredProjectById=vi.fn((_id:string):unknown=>undefined)
  const workspace={registeredProjectById} as unknown as WorkspaceService
  const chats={} as ChatStore
  const input={operation:'prepare',projectId,sourceTaskId:'accepted-source',objective:'Read package.json'}
  await expect(executePersonalDelegation(client,workspace,chats,input)).rejects.toThrow('project-not-registered')
  expect(send).not.toHaveBeenCalled()
  registeredProjectById.mockReturnValue({projectId,title:'Project',version:1,identityDigest:'b'.repeat(64)})
  await expect(executePersonalDelegation(client,workspace,chats,input)).rejects.toThrow('handoff-rejected')
  expect(send.mock.calls.map(([command])=>command.typedAgentHandoffContract.operation)).toEqual(['propose','prepare_project'])
  const prepare=JSON.parse(send.mock.calls[1]![0].typedAgentHandoffContract.packetJson.toString())
  expect(prepare).toEqual({project_id:projectId,source_task_id:'accepted-source',expected_identity_digest:'b'.repeat(64)})
})

it('projects only bounded exact source history and rejects unknown execution provenance',()=>{
  const row={handoff_id:id,project_title:'Project',objective:'Read package.json',record_state:'active',dispatch_state:'dispatched',updated_at_ms:1000,execution:{state:'completed',excerpt:'Verified output',excerpt_truncated:false},chat_seed:'must not leak'}
  const response={status:'source_history',handoff_id:'accepted-source',rows:[row],has_more:false}
  const projected=parsePersonalHistory(response,'accepted-source')
  expect(projected?.rows[0]).toMatchObject({handoffId:id,executionState:'completed',excerpt:'Verified output'})
  expect(JSON.stringify(projected)).not.toContain('must not leak')
  for(const state of ['partial','budget_exhausted'] as const){
    const incomplete={...row,execution:{state,excerpt:'Remaining work',excerpt_truncated:false}}
    expect(parsePersonalHistory({...response,rows:[incomplete]},'accepted-source')?.rows[0]).toMatchObject({executionState:state,excerpt:'Remaining work'})
    expect(parsePersonalHistory({...response,rows:[{...incomplete,dispatch_state:'claimed'}]},'accepted-source')).toBeNull()
  }
  expect(parsePersonalHistory({...response,rows:[{...row,execution:{state:'failed',excerpt:'Not permitted',excerpt_truncated:false}}]},'accepted-source')).toBeNull()
  expect(parsePersonalHistory(response,'different-source')).toBeNull()
  expect(parsePersonalHistory({...response,rows:[row,row]},'accepted-source')).toBeNull()
  expect(parsePersonalHistory({...response,rows:[{...row,dispatch_state:'claimed'}]},'accepted-source')).toBeNull()
  expect(parsePersonalHistory({...response,rows:[{...row,execution:{state:'completed',excerpt:'a'.repeat(1001),excerpt_truncated:true}}]},'accepted-source')).toBeNull()
})
