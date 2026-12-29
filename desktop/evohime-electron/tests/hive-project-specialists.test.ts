import { EventEmitter } from 'node:events'
import { readFileSync } from 'node:fs'
import { describe, expect, it, vi } from 'vitest'
import { parseSpecialistReply, serializeSpecialistRequest, specialistReceiptMatches, validateSpecialistRequest, type SpecialistRequest, type SpecialistSaveRequest } from '../src/shared/hive-project-specialists'
import { requestHiveProjectSpecialists } from '../src/main/hive-project-specialists'
import { CorePipeClient } from '../src/main/ipc/pipe-client'
import { evohime } from '../src/main/ipc/generated/protocol.js'

const digest='a'.repeat(64),hash='b'.repeat(64)
const list:SpecialistRequest={operation:'list',project_id:'project-a',after:null,limit:16}
const membership={schema_version:1,project_id:'project-a',project_binding_digest:digest,specialist_id:'specialist-a',
  binding_revision:1,agent_revision:1,agent_hash:hash,profile_id:'profile-a',profile_revision:1,profile_hash:hash,role_slug:'researcher',priority:10,state:'active',model_policy:{kind:'inherit'}}
const row={membership,display_name:'Researcher',requested_tools:['workspace_read'],assignment_state:null,assignment_block_reason:null}
const page={project_binding_digest:digest,rows:[row],next_after:null,configured_routes:[],inherited_runtime_unavailable_reason:null}
const reply=(request_id:string,rows:unknown[]=page.rows)=>({request_id,accepted:true,result:{kind:'list',page:{...page,rows}}})
describe('owner-only project specialist direct transport',()=>{
  it('validates exact DTO, list redaction and project binding',()=>{
    expect(validateSpecialistRequest(list)).toEqual(list)
    expect(validateSpecialistRequest({...list,instruction:'synthetic'})).toBeNull()
    expect(parseSpecialistReply(reply('other'),'request',list)).toBeNull()
    expect(parseSpecialistReply(reply('request'),'request',list)).toMatchObject({accepted:true})
    expect(parseSpecialistReply(reply('request',[{...row,instruction:'synthetic secret'}]),'request',list)).toEqual({accepted:false,error_code:'specialist_protocol_error'})
    expect(parseSpecialistReply(reply('request',[{...row,membership:{...membership,project_id:'project-b'}}]),'request',list)).toEqual({accepted:false,error_code:'specialist_protocol_error'})
  })
  it('requires explicit bounded inherited runtime availability metadata',()=>{
    for(const inherited_runtime_unavailable_reason of [null,'specialist_backend_or_route_unavailable','specialist_route_not_configured','specialist_reasoning_unavailable']){
      const v=reply('request')
      expect(parseSpecialistReply({...v,result:{...v.result,page:{...page,inherited_runtime_unavailable_reason}}},'request',list)).toMatchObject({accepted:true})
    }
    const v=reply('request')
    for(const inherited_runtime_unavailable_reason of ['unauthorized',undefined]){
      expect(parseSpecialistReply({...v,result:{...v.result,page:{...page,inherited_runtime_unavailable_reason}}},'request',list)).toEqual({accepted:false,error_code:'specialist_protocol_error'})
    }
  })
  it('accepts only matched bounded assignment status metadata, never raw assignment evidence or instructions',()=>{
    for(const [assignment_state,assignment_block_reason] of [['reserved','assignment_reserved'],['running','assignment_execution_not_confirmed_stopped'],['unknown','assignment_unknown_recovery_required']]){
      expect(parseSpecialistReply(reply('request',[{...row,assignment_state,assignment_block_reason}]),'request',list)).toMatchObject({accepted:true})
    }
    expect(parseSpecialistReply(reply('request',[{...row,assignment_state:'running',assignment_block_reason:null}]),'request',list)).toEqual({accepted:false,error_code:'specialist_protocol_error'})
    expect(parseSpecialistReply(reply('request',[{...row,assignment_state:'unknown',assignment_block_reason:'assignment_unknown_recovery_required',assignment_receipt:'synthetic'}]),'request',list)).toEqual({accepted:false,error_code:'specialist_protocol_error'})
    expect(parseSpecialistReply(reply('request',[{...row,assignment_state:undefined}]),'request',list)).toEqual({accepted:false,error_code:'specialist_protocol_error'})
  })
  it('serializes unchanged retry bytes in one fixed order including the exact draft and CAS pins',()=>{
    const draft={display_name:'R',role_slug:'researcher',priority:10,state:'paused' as const,instruction:'synthetic',model_policy:{kind:'inherit' as const}}
    const original:SpecialistSaveRequest={operation:'save',project_id:'project-a',expected_binding_digest:digest,operation_id:'12345678-1234-4234-8234-123456789abc',requested_at_ms:42,specialist_id:null,expected:null,draft}
    const reordered:SpecialistSaveRequest={...original,draft:{instruction:draft.instruction,priority:draft.priority,role_slug:draft.role_slug,display_name:draft.display_name,state:draft.state,model_policy:draft.model_policy}}
    expect(serializeSpecialistRequest(original)).toBe(serializeSpecialistRequest(reordered))
    expect(serializeSpecialistRequest(original)).not.toBe(serializeSpecialistRequest({...original,draft:{...draft,instruction:'changed'}}))
  })
  it('accepts raw instruction only for exact get, not wrong specialist/project',()=>{
    const get:SpecialistRequest={operation:'get',project_id:'project-a',expected_binding_digest:digest,specialist_id:'specialist-a'}
    const raw={request_id:'request',accepted:true,result:{kind:'get',specialist:{metadata:row,instruction:'synthetic private instruction'}}}
    expect(parseSpecialistReply(raw,'request',get)).toMatchObject({accepted:true})
    expect(parseSpecialistReply(raw,'request',{...get,specialist_id:'wrong'})).toEqual({accepted:false,error_code:'specialist_protocol_error'})
    expect(parseSpecialistReply(raw,'request',{...get,project_id:'project-b'})).toEqual({accepted:false,error_code:'specialist_protocol_error'})
  })
  it('uses a fresh correlation, ignores generic/replayed events and stops on disconnect',async()=>{
    const broker=new EventEmitter()
    let requestId=''
    const client=Object.assign(broker,{state:{connection:'connected'},sendConnectedOnly:vi.fn((command:{requestId:string;setHiveSetting:{key:string;requestId:string;value:string}})=>{
      requestId=command.requestId
      expect(command.setHiveSetting.requestId).toBe(requestId)
      expect(command.setHiveSetting.key).toBe('project_specialists')
      expect(JSON.parse(command.setHiveSetting.value)).toEqual(list)
      expect(command.setHiveSetting.value).toBe(serializeSpecialistRequest(list))
      return true
    })})
    const pending=requestHiveProjectSpecialists(client as unknown as CorePipeClient,list)
    client.emit('core-event',{sequenceId:0,eventType:'hive.project_specialists.result',payload:JSON.stringify(reply(requestId))})
    client.emit('project-specialists-result',JSON.stringify(reply('wrong')))
    expect(client.listenerCount('project-specialists-result')).toBe(1)
    client.emit('project-specialists-result',JSON.stringify(reply(requestId)))
    expect(await pending).toMatchObject({accepted:true})
    expect(client.listenerCount('project-specialists-result')).toBe(0)
    const second=requestHiveProjectSpecialists(client as unknown as CorePipeClient,list)
    client.state.connection='disconnected';client.emit('state',client.state)
    expect(await second).toEqual({accepted:false,error_code:'specialist_transport_unknown'})
  })
  it('requires exact receipt identity and adjacent revisions before accepting confirmation',()=>{
    const draft={display_name:'R',role_slug:'researcher',priority:10,state:'paused' as const,instruction:'synthetic',model_policy:{kind:'inherit' as const}}
    const operation_id='12345678-1234-4234-8234-123456789abc'
    const request:SpecialistSaveRequest={operation:'save',project_id:'project-a',expected_binding_digest:digest,operation_id,requested_at_ms:42,specialist_id:null,expected:null,draft}
    const receipt={operation_id,project_id:'project-a',project_binding_digest:digest,specialist_id:'specialist-'+operation_id,profile_id:'specialist-profile-'+operation_id,binding_revision:1,agent:{revision:1,hash},profile:{revision:1,hash},state:'paused' as const,committed_at_ms:42}
    expect(specialistReceiptMatches(request,receipt,null)).toBe(true)
    expect(specialistReceiptMatches(request,{...receipt,specialist_id:'wrong'},null)).toBe(false)
    expect(specialistReceiptMatches(request,{...receipt,agent:{revision:2,hash}},null)).toBe(false)
    const update={...request,specialist_id:receipt.specialist_id,expected:{binding_revision:1,agent:receipt.agent,profile:receipt.profile}}
    const updated={...receipt,binding_revision:2,agent:{revision:2,hash}}
    expect(specialistReceiptMatches(update,updated,receipt.profile_id)).toBe(true)
    expect(specialistReceiptMatches(update,{...updated,profile_id:'wrong'},receipt.profile_id)).toBe(false)
    expect(specialistReceiptMatches(update,{...updated,profile:{revision:1,hash:'c'.repeat(64)}},receipt.profile_id)).toBe(false)
    expect(specialistReceiptMatches(update,{...updated,profile:{revision:3,hash}},receipt.profile_id)).toBe(false)
  })
  it('drops private result on a wrong or absent epoch before decoding its payload',()=>{
    const onEpochChanged=vi.fn()
    const emit=vi.fn()
    // Invoke the actual frame handler with only the state it may access on this private branch.
    const handler=CorePipeClient.prototype as unknown as {onFrame(this:unknown,frame:Uint8Array):void}
    const client={authenticated:true,connection:'connected',coreInstanceId:'current',sessionEpoch:7,
      isEpochChanged:(CorePipeClient.prototype as unknown as {isEpochChanged:(event:unknown)=>boolean}).isEpochChanged,
      onEpochChanged,emit}
    const event=(coreInstanceId:string,sessionEpoch:number)=>evohime.desktop.v1.EventEnvelope.encode(
      {eventType:'hive.project_specialists.result',coreInstanceId,sessionEpoch,sequenceId:0}).finish()
    handler.onFrame.call(client,event('current',8))
    expect(onEpochChanged).toHaveBeenCalledTimes(1)
    handler.onFrame.call(client,event('',0))
    expect(emit).not.toHaveBeenCalled()
  })
  it('never sends the specialized reply to general event history or generic settings command',()=>{
    const pipe=readFileSync(new URL('../src/main/ipc/pipe-client.ts',import.meta.url),'utf8')
    const index=readFileSync(new URL('../src/main/index.ts',import.meta.url),'utf8')
    const bridge=readFileSync(new URL('../src/main/shell-bridge.ts',import.meta.url),'utf8')
    expect(pipe).toMatch(/event\.eventType === 'hive\.project_specialists\.result'[\s\S]*?Number\(event\.sequenceId \?\? 0\) === 0[\s\S]*?this\.emit\('project-specialists-result', payload\)[\s\S]*?return/)
    expect(pipe).toMatch(/event\.eventType === 'hive\.project_specialists\.result'[\s\S]*?this\.isEpochChanged\(event\)[\s\S]*?this\.onEpochChanged\(event\)[\s\S]*?return[\s\S]*?event\.coreInstanceId === this\.coreInstanceId && Number\(event\.sessionEpoch \?\? 0\) === this\.sessionEpoch[\s\S]*?this\.emit\('project-specialists-result', payload\)/)
    expect(index).toContain("event.eventType === 'hive.project_instruction.result' || event.eventType === 'hive.project_specialists.result'")
    expect(bridge).toContain("key === 'project_specialists'")
    expect(bridge).toContain("_event.senderFrame !== owner.webContents.mainFrame")
  })
})
