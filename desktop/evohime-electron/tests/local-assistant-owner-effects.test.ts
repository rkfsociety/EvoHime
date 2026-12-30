import { EventEmitter } from 'node:events'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'
import { isOwnerEffectActionId, isOwnerEffectTerminal, LocalAssistantOwnerEffects } from '../src/main/local-assistant-owner-effects'
import type { ChatStore } from '../src/main/chat-store'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import type { WorkspaceService } from '../src/main/workspace-service'

describe('local assistant owner effect source boundary',()=>{
  const owner=readFileSync(resolve(__dirname,'../src/main/local-assistant-owner-effects.ts'),'utf8')
  const pipe=readFileSync(resolve(__dirname,'../src/main/ipc/pipe-client.ts'),'utf8')
  const store=readFileSync(resolve(__dirname,'../src/main/chat-store.ts'),'utf8')
  const bridge=readFileSync(resolve(__dirname,'../src/main/shell-bridge.ts'),'utf8')
  const writePolicy=readFileSync(resolve(__dirname,'../src/main/local-assistant-owner-write-policy.ts'),'utf8')
  it('uses canonical UUIDv7 only for the Core receipt action identifier',()=>{
    expect(isOwnerEffectActionId('018a5f2d-1111-7abc-8def-123456789abc')).toBe(true)
    expect(isOwnerEffectActionId('018a5f2d-1111-4abc-8def-123456789abc')).toBe(false)
    expect(isOwnerEffectActionId('018A5F2D-1111-7abc-8def-123456789abc')).toBe(false)
    expect(isOwnerEffectActionId('018a5f2d-1111-7abc-7def-123456789abc')).toBe(false)
    expect(isOwnerEffectActionId(null)).toBe(false)
    expect(owner).toContain('isOwnerEffectActionId(x.action_id)')
    expect(owner).toContain('isOwnerEffectActionId(value.action_id)')
    expect(owner).toContain('UUID.test(x.effect_id)')
    expect(owner).toContain('UUID.test(x.attempt_id)')
    expect(owner).toContain('UUID.test(x.lease)')
  })
  it('requires an exact durable terminal envelope and never treats lease expiry as completion',()=>{
    expect(isOwnerEffectTerminal({state:'terminal',result_hash:'a'.repeat(64),terminal:{state:'committed',new_hash:'a'.repeat(64),bytes:0}})).toBe(true)
    expect(isOwnerEffectTerminal({state:'terminal',result_hash:'a'.repeat(64),terminal:{state:'committed',new_hash:'b'.repeat(64),bytes:0}})).toBe(false)
    expect(isOwnerEffectTerminal({state:'rejected',terminal:{state:'rejected',code:'revoked'}})).toBe(true)
    expect(isOwnerEffectTerminal({state:'leased',expires_at_ms:1})).toBe(false)
    expect(isOwnerEffectTerminal({state:'unknown',terminal:{state:'unknown',code:'recovered_after_restart'}})).toBe(true)
  })
  it('correlates only a live socket reply and ignores a late reply from the prior generation',async()=>{
    const transport=new EventEmitter()
    const client=Object.assign(transport,{
      state:{connection:'connected',capabilities:[]},ownerSessionGeneration:'socket-1',ownerCoreInstanceId:'core-1',
      sendConnectedOnly(command:{requestId:string}) {
        queueMicrotask(()=>transport.emit('owner-effect-result',JSON.stringify({request_id:command.requestId,accepted:true,result:{state:'terminal'}})))
        return true
      }
    })
    const handler=new LocalAssistantOwnerEffects(client as unknown as CorePipeClient,{} as WorkspaceService,{} as ChatStore)
    const request=(handler as unknown as {request:(op:string,id:string,revision:number,payload:unknown,generation:string,timeout?:number)=>Promise<unknown>}).request
    const matched=await request.call(handler,'local_bridge.owner_effect_inspect','connection-1',0,{effect_id:'effect-1'},'socket-1',50)
    expect(matched).toMatchObject({accepted:true,result:{state:'terminal'}})
    client.sendConnectedOnly=(command:{requestId:string})=>{
      client.ownerSessionGeneration='socket-2'
      queueMicrotask(()=>transport.emit('owner-effect-result',JSON.stringify({request_id:command.requestId,accepted:true,result:{state:'terminal'}})))
      return true
    }
    const stale=await request.call(handler,'local_bridge.owner_effect_inspect','connection-1',0,{effect_id:'effect-1'},'socket-1',20)
    expect(stale).toBeNull()
  })
  it('uses exact connected-only generation-bound poll, ack and inspect operations',()=>{
    for(const op of ['local_bridge.owner_effect_poll','local_bridge.owner_effect_ack','local_bridge.owner_effect_inspect'])expect(owner).toContain(op)
    expect(owner).toContain('this.client.sendConnectedOnly(')
    expect(owner).toContain('this.client.ownerSessionGeneration!==generation')
    expect(owner).toContain("this.client.on('owner-effect-result',receive)")
    expect(owner).toContain("client.on('owner-effect-result',receive)")
    expect(pipe).not.toContain("'ordinary_chat_owner_effect_v1'")
    expect(pipe).not.toContain("'ordinary_chat_owner_write_policy_v1'")
    expect(pipe).not.toContain("'ordinary_chat_permission_modes_v1'")
    expect(owner).toContain("this.client.state.capabilities.includes('ordinary_chat_owner_effect_v1')")
    expect(owner).toContain("'ordinary_chat_owner_write_policy_v1'")
    expect(owner).toContain("'ordinary_chat_permission_modes_v1'")
  })
  it('stops reconciliation without erasing a durable guard, and blocks mutation before restart inspection',async()=>{
    const transport=new EventEmitter()
    const client=Object.assign(transport,{
      state:{connection:'connected',capabilities:[]},ownerSessionGeneration:'socket-1',ownerCoreInstanceId:'core-1',
      sendConnectedOnly:()=>{throw new Error('unexpected IPC')}
    })
    const receipt={projectId:'project-1'}
    const chats={ownerEffectAuthorities:async()=>[],ownerEffectReceipts:async()=>[receipt]}
    const handler=new LocalAssistantOwnerEffects(client as unknown as CorePipeClient,{} as WorkspaceService,chats as unknown as ChatStore)
    expect(await handler.invalidateProject('project-1',1,'a'.repeat(64),undefined)).toBe(false)
    handler.stop()
    const reconcile=(handler as unknown as {reconcile:(authority:unknown,effectId:string,digest:string,path:string)=>Promise<boolean>}).reconcile
    expect(await reconcile.call(handler,{},'effect-1','a'.repeat(64),'C:/workspace')).toBe(false)
    expect(await handler.invalidateProject('project-2',1,'a'.repeat(64),undefined)).toBe(false)
    expect(await chats.ownerEffectReceipts()).toEqual([receipt])
  })
  it('pins the existing workspace policy membership lock through terminal reconciliation',()=>{
    expect(owner).toContain('withSourceWritePolicy(')
    expect(owner).toContain('await this.reconcile(authority,lease.effect_id,lease.request_digest,path)')
    expect(owner).toContain("state==='rejected'||state==='expired'")
    expect(owner).toContain('isOwnerEffectTerminal(view)')
    expect(owner).toContain("terminal.new_hash===view.result_hash")
    expect(owner).not.toContain('leaseExpiry>0&&Date.now()>=leaseExpiry')
    expect(owner).toContain("['terminal','unknown','rejected'].includes(String(value.state))")
  })
  it('persists only exact effect identifiers for restart inspection, never bearer leases',()=>{
    expect(owner).toContain('rememberOwnerEffectReceipt({...authority,effectId:lease.effect_id')
    expect(owner).toContain('if(!stored||this.client.ownerSessionGeneration!==generation)return')
    expect(store).toContain('ownerEffectReceipts?: readonly OwnerEffectReceipt[]')
    expect(store).toContain('ownerEffectAuthorities(): Promise<readonly')
    expect(owner).not.toContain('writeFileSync(')
    expect(owner).not.toContain('console.')
  })
  it('pins exact write/edit scope, target identity and owner policy in the leased request',()=>{
    expect(owner).toContain("x.tool!=='write'&&x.tool!=='edit'")
    expect(owner).toContain('x.project_id!==authority.projectId')
    expect(owner).toContain('x.route_id!==authority.settings.route_id')
    expect(owner).toContain('x.route!==authority.ownerRoutePin.owner_route')
    expect(owner).toContain('x.route_identity!==authority.ownerRoutePin.owner_route_identity')
    expect(owner).toContain('parent_revision:authority.grantRevision,task_id:authority.taskId,chat_id:authority.chatId')
    expect(owner).toContain('settings_digest:authority.settingsDigest},generation)')
    expect(owner).toContain("'permission_policy_revision','permission_subject'")
    expect(owner).toContain('x.owner_policy_digest!==authority.ownerWritePolicy.owner_policy_digest')
    expect(writePolicy).toContain("permission_mode:'full',policy_revision:value.policy_revision,write_revision:value.write_revision")
  })
  it('sends Core only the nested policy receipt and never exposes private status',()=>{
    const tasks=readFileSync(resolve(__dirname,'../src/main/local-assistant-ordinary-tasks.ts'),'utf8')
    expect(tasks).toContain('{owner_write_policy:ownerWritePolicy}')
    expect(tasks).not.toContain('selected_settings:{route_id:v2.settings.route_id')
    expect(owner).toContain('registeredRootMatches(authority.projectId,authority.projectVersion,authority.identityDigest')
    expect(owner).toContain('prior.ownerWritePolicy')
    expect(owner).toContain('this.chats.forgetOwnerEffectReceipt(prior.effectId)')
  })
  it('invalidates Core policy while registered membership is locked before local mode or forget persistence',()=>{
    expect(bridge).toContain('owner.invalidateProject(binding.projectId,binding.version,binding.identityDigest,policy)')
    expect(bridge).toContain('setPermissionModeRegisteredWhileReserved(path,mode)')
    expect(bridge).toContain('forgetRegisteredWhileReserved(registeredPath)')
    expect(owner).toContain("local_bridge.owner_write_invalidate")
    expect(bridge).toContain('withRegisteredProjectDraft(token,async (binding,path)=>')
  })
})
