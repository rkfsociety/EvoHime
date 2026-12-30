import { randomUUID } from 'node:crypto'
import type { ChatStore } from './chat-store'
import type { CorePipeClient } from './ipc/pipe-client'
import type { WorkspaceService } from './workspace-service'
import type { SourceWritePolicySnapshot } from './workspace-store'

const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const ACTION_UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const DIGEST=/^[0-9a-f]{64}$/

export function isOwnerEffectActionId(value:unknown):value is string {
  return typeof value==='string'&&ACTION_UUID.test(value)
}
type Reply={request_id:string;accepted:boolean;result?:unknown}
type Authority=Awaited<ReturnType<ChatStore['ownerEffectAuthorities']>>[number]
interface Lease {
  effect_id:string;core_instance_id:string;tool_call_id:string;action_id:string;attempt_id:string
  request_digest:string;lease:string;owner_generation:string;expires_at_ms:number;route:string;route_id:string;model:string
  route_identity:string;settings_digest:string;selection_intent_digest:string;receipt_scope:string;receipt_call_hash:string
  workspace_path:string;workspace_root:string;permission_mode:'full'
  connection_id:string;parent_revision:number;permission_policy_revision:number;permission_subject:string
  task_id:string;chat_id:string;project_id:string;project_version:number;identity_digest:string
  tool:'write'|'edit';path:string;input_digest:string;target_digest:string;expected_hash:string;result_hash:string
  policy_revision:number;write_revision:number;owner_policy_epoch:number;owner_policy_lineage:string;owner_policy_digest:string
}
function object(value:unknown):Record<string,unknown>|null {
  return typeof value==='object'&&value!==null&&!Array.isArray(value)?value as Record<string,unknown>:null
}
function exact(value:Record<string,unknown>,keys:readonly string[]):boolean {
  return Object.keys(value).length===keys.length&&keys.every(key=>Object.hasOwn(value,key))
}
function positive(value:unknown):value is number {return typeof value==='number'&&Number.isSafeInteger(value)&&value>0}
export function isOwnerEffectTerminal(view:Record<string,unknown>):boolean {
  const state=view.state,terminal=object(view.terminal)
  if(state==='unknown')return !!terminal&&terminal.state==='unknown'
    &&typeof terminal.code==='string'&&terminal.code.length>0&&terminal.code.length<=128
  if(state==='terminal') {
    if(!terminal)return false
    if(terminal.state==='committed')return terminal.new_hash===view.result_hash&&typeof terminal.bytes==='number'
      &&Number.isSafeInteger(terminal.bytes)&&terminal.bytes>=0
    return terminal.state==='rejected'&&typeof terminal.code==='string'&&terminal.code.length>0&&terminal.code.length<=128
  }
  if(state==='rejected'||state==='expired')return !!terminal&&terminal.state==='rejected'
    &&typeof terminal.code==='string'&&terminal.code.length>0&&terminal.code.length<=128
  return false
}
function parseLease(value:unknown,authority:Authority,coreInstanceId:string,now:number):Lease|null {
  const x=object(value)
  const keys=['effect_id','core_instance_id','tool_call_id','action_id','attempt_id','request_digest','lease','owner_generation','expires_at_ms',
    'connection_id','parent_revision','permission_policy_revision','permission_subject','route','route_id','model','route_identity','settings_digest','selection_intent_digest','receipt_scope','receipt_call_hash','workspace_path','workspace_root','permission_mode',
    'task_id','chat_id','project_id','project_version',
    'identity_digest','tool','path','input_digest','target_digest','expected_hash','result_hash','policy_revision','write_revision',
    'owner_policy_epoch','owner_policy_lineage','owner_policy_digest']
  if(!x||!exact(x,keys)||typeof x.effect_id!=='string'||!UUID.test(x.effect_id)||x.core_instance_id!==coreInstanceId
    ||x.core_instance_id.length>128||typeof x.tool_call_id!=='string'||!x.tool_call_id||x.tool_call_id.length>128
    ||!isOwnerEffectActionId(x.action_id)||typeof x.attempt_id!=='string'||!UUID.test(x.attempt_id)
    ||typeof x.request_digest!=='string'||!DIGEST.test(x.request_digest)
    ||typeof x.lease!=='string'||!UUID.test(x.lease)||typeof x.owner_generation!=='string'||x.owner_generation.length<1||x.owner_generation.length>128
    ||!positive(x.expires_at_ms)||x.expires_at_ms<=now||x.expires_at_ms>now+30_000||x.task_id!==authority.taskId||x.chat_id!==authority.chatId
    ||x.project_id!==authority.projectId||x.project_version!==authority.projectVersion||x.identity_digest!==authority.identityDigest
    ||x.connection_id!==authority.connectionId||x.parent_revision!==authority.grantRevision
    ||!positive(x.permission_policy_revision)||typeof x.permission_subject!=='string'||!x.permission_subject||Buffer.byteLength(x.permission_subject,'utf8')>4096||/[\p{Cc}]/u.test(x.permission_subject)
    ||x.route_id!==authority.settings.route_id||x.route!==authority.ownerRoutePin.owner_route
    ||x.route_identity!==authority.ownerRoutePin.owner_route_identity||x.model!==authority.settings.model||x.settings_digest!==authority.settingsDigest
    ||x.permission_mode!=='full'||typeof x.route_identity!=='string'||!DIGEST.test(x.route_identity)
    ||typeof x.selection_intent_digest!=='string'||!DIGEST.test(x.selection_intent_digest)
    ||typeof x.receipt_scope!=='string'||!x.receipt_scope||x.receipt_scope.length>128
    ||typeof x.workspace_path!=='string'||!x.workspace_path||x.workspace_path.length>1024
    ||typeof x.workspace_root!=='string'||!x.workspace_root||x.workspace_root.length>1024
    ||(x.tool!=='write'&&x.tool!=='edit')||typeof x.path!=='string'||!x.path||x.path.length>1024||x.path.startsWith('/')
    ||x.path.includes('\\')||x.path.includes(':')||x.path.includes('\0')||x.path.split('/').some(p=>!p||p==='.'||p==='..'
      ||['workspace','uploads','outputs','scratch','.git','.evohime'].includes(p.toLowerCase().replace(/[ .]+$/g,'')))
    ||!['input_digest','target_digest','expected_hash','result_hash','owner_policy_digest','receipt_call_hash'].every(k=>typeof x[k]==='string'&&DIGEST.test(x[k] as string))
    ||x.policy_revision!==authority.ownerWritePolicy.policy_revision||x.write_revision!==authority.ownerWritePolicy.write_revision||x.owner_policy_epoch!==authority.ownerWritePolicy.owner_policy_epoch
    ||x.owner_policy_lineage!==authority.ownerWritePolicy.owner_policy_lineage||x.owner_policy_digest!==authority.ownerWritePolicy.owner_policy_digest
    ||!positive(x.owner_policy_epoch)||typeof x.owner_policy_lineage!=='string'||!UUID.test(x.owner_policy_lineage))return null
  return x as unknown as Lease
}
function wait(ms:number):Promise<void>{return new Promise(resolve=>setTimeout(resolve,ms))}

/** Owner-only Shell half of Core's durable effect protocol. It never performs
 * file I/O. The existing WorkspaceService membership/policy lock remains held
 * from acknowledgement until Core reports a durable terminal/unknown state. */
export class LocalAssistantOwnerEffects {
  private timer:NodeJS.Timeout|null=null
  private busy=false
  private stopped=false
  private unsupported=false
  private wasLive=false
  constructor(private readonly client:CorePipeClient,private readonly workspaces:WorkspaceService,private readonly chats:ChatStore) {}
  start():void {
    if(this.timer||this.stopped)return
    this.timer=setInterval(()=>{void this.poll().catch(()=>undefined)},1000)
    this.timer.unref?.()
  }
  stop():void {this.stopped=true;if(this.timer)clearInterval(this.timer);this.timer=null}

  private request(operation:string,connectionId:string,expectedVersion:number,payload:unknown,generation:string,timeoutMs=5000):Promise<Reply|null> {
    if(this.stopped||!generation||this.client.ownerSessionGeneration!==generation)return Promise.resolve(null)
    const requestId=randomUUID()
    return new Promise(resolve=>{
      const finish=(value:Reply|null)=>{clearTimeout(timer);this.client.removeListener('owner-effect-result',receive);resolve(value)}
      const receive=(payload:string)=>{
        if(this.client.ownerSessionGeneration!==generation||payload.length>128*1024)return
        try {const value=object(JSON.parse(payload));if(value?.request_id===requestId&&typeof value.accepted==='boolean')finish(value as unknown as Reply)} catch {}
      }
      const timer=setTimeout(()=>finish(null),timeoutMs)
      this.client.on('owner-effect-result',receive)
      if(this.client.ownerSessionGeneration!==generation||!this.client.sendConnectedOnly({requestId,remoteConversationChannels:{
        schemaVersion:1,operation,connectionId,expectedVersion,idempotencyKey:requestId,payload:Buffer.from(JSON.stringify(payload),'utf8')
      }}))finish(null)
    })
  }
  private async inspect(authority:Authority,effectId:string,digest:string,generation:string,registeredPath:string):Promise<Record<string,unknown>|null> {
    const reply=await this.request('local_bridge.owner_effect_inspect',authority.connectionId,0,{effect_id:effectId,request_digest:digest},generation)
    const value=object(reply?.result)
    if(!reply?.accepted||!value||value.schema_version!==1||value.effect_id!==effectId||value.request_digest!==digest
      ||value.connection_id!==authority.connectionId||value.parent_revision!==authority.grantRevision||value.task_id!==authority.taskId
      ||value.chat_id!==authority.chatId||value.project_id!==authority.projectId||value.project_version!==authority.projectVersion
      ||value.identity_digest!==authority.identityDigest||value.permission_mode!=='full'||value.route_id!==authority.settings.route_id||value.route!==authority.ownerRoutePin.owner_route
      ||value.route_identity!==authority.ownerRoutePin.owner_route_identity
      ||value.model!==authority.settings.model||value.settings_digest!==authority.settingsDigest
      ||value.owner_policy_epoch!==authority.ownerWritePolicy.owner_policy_epoch||value.owner_policy_lineage!==authority.ownerWritePolicy.owner_policy_lineage
      ||value.owner_policy_digest!==authority.ownerWritePolicy.owner_policy_digest||value.policy_revision!==authority.ownerWritePolicy.policy_revision
      ||value.write_revision!==authority.ownerWritePolicy.write_revision||!positive(value.permission_policy_revision)
      ||typeof value.permission_subject!=='string'||!value.permission_subject||Buffer.byteLength(value.permission_subject,'utf8')>4096||/[\p{Cc}]/u.test(value.permission_subject)||typeof value.workspace_path!=='string'
      ||typeof value.workspace_root!=='string'||typeof value.core_instance_id!=='string'||!value.core_instance_id
      ||typeof value.tool_call_id!=='string'||!value.tool_call_id||!isOwnerEffectActionId(value.action_id)
      ||typeof value.attempt_id!=='string'||!UUID.test(value.attempt_id)||typeof value.route_identity!=='string'||!DIGEST.test(value.route_identity)
      ||typeof value.selection_intent_digest!=='string'||!DIGEST.test(value.selection_intent_digest)
      ||typeof value.receipt_scope!=='string'||!value.receipt_scope||typeof value.receipt_call_hash!=='string'||!DIGEST.test(value.receipt_call_hash)
      ||(value.tool!=='write'&&value.tool!=='edit')||typeof value.path!=='string'||!value.path
      ||!['input_digest','target_digest','expected_hash','result_hash'].every(k=>typeof value[k]==='string'&&DIGEST.test(value[k] as string)))return null
    if(!this.workspaces.registeredRootMatches(authority.projectId,authority.projectVersion,authority.identityDigest,
      registeredPath,value.workspace_path,value.workspace_root))return null
    if(value.core_instance_id!==this.client.ownerCoreInstanceId&&!['terminal','unknown','rejected'].includes(String(value.state)))return null
    return value
  }
  /** Called only while WorkspaceService holds the matching membership lock,
   * before a permission or registration mutation is persisted. */
  async invalidateProject(projectId:string,projectVersion:number,identityDigest:string,policy:SourceWritePolicySnapshot|undefined):Promise<boolean> {
    if(this.stopped)return false
    if(policy&&(policy.projectId!==projectId||policy.projectVersion!==projectVersion||policy.identityDigest!==identityDigest))return false
    const active=await this.chats.ownerEffectAuthorities()
    const durable=await this.chats.ownerEffectReceipts()
    // A restart or stopped poller must not release a pending effect's durable
    // guard merely because the membership lock was released with the process.
    if(this.stopped||durable.some(item=>item.projectId===projectId))return false
    const targets=active.filter(item=>item.projectId===projectId
      &&item.projectVersion===projectVersion&&item.identityDigest===identityDigest)
    const unique=targets.filter((item,index)=>targets.findIndex(other=>other.connectionId===item.connectionId
      &&other.grantRevision===item.grantRevision&&other.ownerWritePolicy.owner_policy_digest===item.ownerWritePolicy.owner_policy_digest)===index)
    if(!unique.length)return true
    if(!this.client.state.capabilities.includes('ordinary_chat_owner_write_policy_v1')||this.client.state.connection!=='connected'||!policy)return false
    const generation=this.client.ownerSessionGeneration
    if(!generation)return false
    for(const authority of unique) {
      if(policy.ownerPolicyEpoch!==authority.ownerWritePolicy.owner_policy_epoch
        ||policy.ownerPolicyLineage!==authority.ownerWritePolicy.owner_policy_lineage
        ||policy.ownerPolicyDigest!==authority.ownerWritePolicy.owner_policy_digest)return false
      const prepared=await this.request('local_bridge.owner_write_prepare',authority.connectionId,authority.grantRevision,
        {project_id:projectId},generation)
      const p=object(prepared?.result)
      if(!prepared?.accepted||!p||p.schema_version!==1||p.project_id!==projectId||p.project_version!==projectVersion
        ||p.identity_digest!==identityDigest||p.parent_revision!==authority.grantRevision||p.scope!=='primary-root:write,edit'
        ||!Number.isSafeInteger(p.expected_policy_revision)||(p.expected_policy_revision as number)<0)return false
      const invalidated=await this.request('local_bridge.owner_write_invalidate',projectId,p.expected_policy_revision as number,
        {expected_digest:authority.ownerWritePolicy.owner_policy_digest},generation)
      const result=object(invalidated?.result)
      if(this.stopped||!invalidated?.accepted||!result||result.schema_version!==1||result.state!=='invalidated'
        ||result.project_id!==projectId||!positive(result.policy_revision)||result.write_execution_available!==false)return false
    }
    return !this.stopped
  }
  private async reconcile(authority:Authority,effectId:string,digest:string,registeredPath:string):Promise<boolean> {
    while(!this.stopped) {
      if(this.client.state.connection!=='connected'){await wait(500);continue}
      const generation=this.client.ownerSessionGeneration
      if(!generation){await wait(250);continue}
      const view=await this.inspect(authority,effectId,digest,generation,registeredPath)
      if(this.stopped)return false
      if(view&&isOwnerEffectTerminal(view))return true
      await wait(350)
    }
    // Keep the durable receipt; a new authenticated owner process must inspect
    // the exact outcome before a project mutation can proceed.
    return false
  }
  private async process(authority:Authority):Promise<void> {
    const generation=this.client.ownerSessionGeneration
    if(!generation)return
    await this.workspaces.withSourceWritePolicy(authority.projectId,authority.projectVersion,authority.identityDigest,false,async(policy,path)=>{
      if(this.client.ownerSessionGeneration!==generation||policy.ownerPolicyEpoch!==authority.ownerWritePolicy.owner_policy_epoch
        ||policy.ownerPolicyLineage!==authority.ownerWritePolicy.owner_policy_lineage||policy.ownerPolicyDigest!==authority.ownerWritePolicy.owner_policy_digest)return
      // First reconcile durable receipts from a previous owner process. No lease is persisted or replayed.
      for(const prior of await this.chats.ownerEffectReceipts()) if(prior.connectionId===authority.connectionId&&prior.chatId===authority.chatId) {
        if(prior.projectId!==authority.projectId||prior.projectVersion!==authority.projectVersion||prior.identityDigest!==authority.identityDigest
          ||prior.taskId!==authority.taskId||prior.grantRevision!==authority.grantRevision||prior.settingsDigest!==authority.settingsDigest
          ||JSON.stringify(prior.ownerWritePolicy)!==JSON.stringify(authority.ownerWritePolicy))return
        if(await this.reconcile(prior,prior.effectId,prior.requestDigest,path))await this.chats.forgetOwnerEffectReceipt(prior.effectId)
      }
      const reply=await this.request('local_bridge.owner_effect_poll',authority.connectionId,0,{parent_revision:authority.grantRevision,task_id:authority.taskId,chat_id:authority.chatId,
        project_id:authority.projectId,project_version:authority.projectVersion,identity_digest:authority.identityDigest,
        settings_digest:authority.settingsDigest},generation)
      const body=object(reply?.result)
      if(!reply?.accepted||!body||body.schema_version!==1||body.request===null)return
      const lease=parseLease(body.request,authority,this.client.ownerCoreInstanceId,Date.now())
      if(!lease||!this.workspaces.registeredRootMatches(authority.projectId,authority.projectVersion,authority.identityDigest,
        path,lease.workspace_path,lease.workspace_root))return
      // Admission already pinned a Core-owned exact CAS receipt. Never mint or renew consent after an effect was leased.
      const ownerReceipt=authority.ownerWritePolicy
      if(Date.now()>=lease.expires_at_ms||this.client.ownerSessionGeneration!==generation)return
      const stored=await this.chats.rememberOwnerEffectReceipt({...authority,effectId:lease.effect_id,
        requestDigest:lease.request_digest,coreInstanceId:lease.core_instance_id})
      if(!stored||this.client.ownerSessionGeneration!==generation)return
      await this.request('local_bridge.owner_effect_ack',authority.connectionId,authority.grantRevision,{
        effect_id:lease.effect_id,request_digest:lease.request_digest,lease:lease.lease,receipt:ownerReceipt
      },generation,Math.max(1,lease.expires_at_ms-Date.now()))
      // Timeout means the result is unknown. Keep the membership lock held and
      // inspect by exact durable id until Core records terminal/unknown.
      if(await this.reconcile(authority,lease.effect_id,lease.request_digest,path))
        await this.chats.forgetOwnerEffectReceipt(lease.effect_id)
    })
  }
  private async poll():Promise<void> {
    if(this.stopped||this.busy||this.client.state.connection!=='connected'
      ||!this.client.state.capabilities.includes('ordinary_chat_owner_effect_v1')
      ||!this.client.state.capabilities.includes('ordinary_chat_owner_write_policy_v1')
      ||!this.client.state.capabilities.includes('ordinary_chat_permission_modes_v1')){this.wasLive=false;return}
    if(!this.wasLive){this.unsupported=false;this.wasLive=true}
    if(this.unsupported)return
    this.busy=true
    try {
      // Receipts outlive mutable chat markers. Reacquire their exact registered
      // membership and keep that lock until Core exposes a durable resolution.
      for(const prior of await this.chats.ownerEffectReceipts()) {
        if(this.stopped)return
        await this.workspaces.withSourceWritePolicy(prior.projectId,prior.projectVersion,prior.identityDigest,false,async(policy,path)=>{
          if(policy.ownerPolicyEpoch!==prior.ownerWritePolicy.owner_policy_epoch
            ||policy.ownerPolicyLineage!==prior.ownerWritePolicy.owner_policy_lineage
            ||policy.ownerPolicyDigest!==prior.ownerWritePolicy.owner_policy_digest)return
          if(await this.reconcile(prior,prior.effectId,prior.requestDigest,path))await this.chats.forgetOwnerEffectReceipt(prior.effectId)
        })
      }
      for(const authority of await this.chats.ownerEffectAuthorities()) {
        if(this.stopped||this.client.state.connection!=='connected')return
        try{await this.process(authority)}catch{}
      }
    } finally {this.busy=false}
  }
}
