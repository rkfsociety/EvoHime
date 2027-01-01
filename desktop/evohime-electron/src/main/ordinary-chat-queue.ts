import { createHash, randomUUID } from 'node:crypto'
import type { BrowserWindow } from 'electron'
import { forgetNativeOwner, nativeOwnerStillPresent } from './native-owner-admission'
import type { ChatRecord, CoreEvent, ProviderSummary, CodexStatus } from '@shared/api'
import type { ChatStore } from './chat-store'
import type { CorePipeClient } from './ipc/pipe-client'
import type { WorkspaceService } from './workspace-service'
import { privateNativeChatContextMatches } from './native-chat-context'

import { validSelectedModel } from './selected-ordinary-seed'

const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const record=(x:unknown):Record<string,unknown>|null=>typeof x==='object'&&x!==null&&!Array.isArray(x)?x as Record<string,unknown>:null
interface NativeScope {
  schema_version:2|3;task_id:string;chat_id:string;chat_revision:string;chat_sequence:number;cli_version:string
  client_message_id:string;project_id:string;project_version:number;identity_digest:string
  prompt_digest:string;intent_digest:string;executable_path:string;executable_sha256:string;executable_volume:number;executable_index:string
  canonical_cwd:string;cwd_volume:number;cwd_index:string;flat_model:string;base_model:string;thought_level:string|null;selected_effort:string|null
  mapping_digest:string;native_mode:'default';authority:'ambient_windows_user'
  authority_context_kind?:'private_ordinary_chat';authority_context_id?:string
  authority_context_revision?:number;authority_context_digest?:string
}
interface Lease {
  native_scope?:NativeScope;native_scope_digest?:string;native_confirmation_id?:string
  authority?:'signed_followup';connection_id?:string;grant_revision?:number;origin_task_id?:string;goal?:string
  chat_id:string; task_id:string; client_message_id:string; prompt_digest:string; project_id:string; project_version:number; identity_digest:string
  provider:string|null;profile_id:string|null;model:string|null;permission_mode:'allow'|'ask'|'deny';isolation_mode:'SharedWorkspace'|'IsolatedWorktree'
  reasoning_effort:string|null;route_hint:string|null;workspace_selection_version:number|null;lease:string;lease_expires_at_ms:number
  workspace_path?:string;authority_context_kind?:'registered_project'|'private_ordinary_chat'
}
export function parseOrdinaryQueueLease(value:unknown,now=Date.now(),contextDataRoot?:string):Lease|null {
  const x=record(value)
  const authorityContext=record(x?.authority_context)
  const privateContext=authorityContext?.kind==='private_ordinary_chat'&&authorityContext.chat_id===x?.chat_id&&
    typeof authorityContext.revision==='number'&&Number.isSafeInteger(authorityContext.revision)&&authorityContext.revision>0&&
    typeof authorityContext.context_digest==='string'&&/^[0-9a-f]{64}$/.test(authorityContext.context_digest)
  const projectIdValid=privateContext
    ? x?.project_id===`private-ordinary-chat-${String(x?.chat_id)}`
    : typeof x?.project_id==='string'&&/^shell-project-[0-9a-f]{64}$/.test(x.project_id)
  if(!x||typeof x.chat_id!=='string'||(x.authority!=='signed_followup'&&!UUID.test(x.chat_id))||typeof x.task_id!=='string'||!x.task_id||x.task_id.length>128||
    typeof x.client_message_id!=='string'||!x.client_message_id||x.client_message_id.length>128||
    typeof x.prompt_digest!=='string'||!/^[0-9a-f]{64}$/.test(x.prompt_digest)||
    !projectIdValid||
    typeof x.identity_digest!=='string'||!/^[0-9a-f]{64}$/.test(x.identity_digest)||
    typeof x.project_version!=='number'||!Number.isSafeInteger(x.project_version)||x.project_version<1||
    typeof x.lease!=='string'||!UUID.test(x.lease)||typeof x.lease_expires_at_ms!=='number'||!Number.isSafeInteger(x.lease_expires_at_ms)||
    x.lease_expires_at_ms<=now||x.lease_expires_at_ms>now+15000||
    !['allow','ask','deny'].includes(String(x.permission_mode))||
    !['SharedWorkspace','IsolatedWorktree'].includes(String(x.isolation_mode))||
    ![x.provider,x.profile_id,x.model,x.reasoning_effort,x.route_hint].every(v=>v===null||typeof v==='string'&&v.length<=256)||
    !(x.workspace_selection_version===null||typeof x.workspace_selection_version==='number'&&Number.isSafeInteger(x.workspace_selection_version)))return null
  if(x.authority==='signed_followup'){
    const seed=x.chat_id.slice('local-assistant-chat-'.length),prefix='local-assistant-task-followup-'+seed+'-'
    const selected=x.origin_task_id==='local-assistant-task-selected-'+seed
    if(!x.chat_id.startsWith('local-assistant-chat-')||!UUID.test(seed)||!x.task_id.startsWith(prefix)||!UUID.test(x.task_id.slice(prefix.length))
      ||x.client_message_id!==x.task_id.replace('local-assistant-task-','local-assistant-message-')||(x.origin_task_id!=='local-assistant-task-'+seed&&!selected)
      ||(selected&&(x.provider!=='openai_compatible'||x.profile_id!=='rout'||!validSelectedModel(x.model)))
      ||typeof x.connection_id!=='string'||!x.connection_id.startsWith('local-assistant-')||!UUID.test(x.connection_id.slice('local-assistant-'.length))
      ||typeof x.grant_revision!=='number'||!Number.isSafeInteger(x.grant_revision)||x.grant_revision<1
      ||typeof x.goal!=='string'||!x.goal.trim()||Buffer.byteLength(x.goal,'utf8')>2000||x.goal.includes('\0')
      ||createHash('sha256').update(x.goal,'utf8').digest('hex')!==x.prompt_digest||x.permission_mode!=='deny'
      ||x.isolation_mode!=='SharedWorkspace'||x.reasoning_effort!==null||x.route_hint!=='cloud'||x.workspace_selection_version!==null)return null
  }else if(x.authority!==undefined)return null
  const native=x.route_hint==='antigravity_native'
  const scope=record(x.native_scope)
  if(native){
    if(x.authority!==undefined||x.provider!==null||x.profile_id!==null||x.model!=='gemini-4-carbon-medium'||x.reasoning_effort!=='medium'||x.permission_mode!=='allow'||x.isolation_mode!=='SharedWorkspace'||x.workspace_selection_version!==null||!scope
      ||typeof x.native_confirmation_id!=='string'||!UUID.test(x.native_confirmation_id)||typeof x.native_scope_digest!=='string'||!/^[0-9a-f]{64}$/.test(x.native_scope_digest)
      ||(privateContext
        ? Object.keys(scope).length!==30||!['schema_version','task_id','chat_id','chat_revision','chat_sequence','cli_version','client_message_id','project_id','project_version','identity_digest','prompt_digest','intent_digest','executable_path','executable_sha256','executable_volume','executable_index','canonical_cwd','cwd_volume','cwd_index','flat_model','base_model','thought_level','selected_effort','mapping_digest','native_mode','authority','authority_context_kind','authority_context_id','authority_context_revision','authority_context_digest'].every(k=>Object.hasOwn(scope,k))
        : Object.keys(scope).length!==26||['authority_context_kind','authority_context_id','authority_context_revision','authority_context_digest'].some(k=>Object.hasOwn(scope,k)))
      ||scope.schema_version!==(privateContext?3:2)||scope.task_id!==x.task_id||scope.chat_id!==x.chat_id||scope.client_message_id!==x.client_message_id
      ||typeof scope.chat_revision!=='string'||!/^[0-9a-f]{64}$/.test(scope.chat_revision)
      ||typeof scope.chat_sequence!=='number'||!Number.isSafeInteger(scope.chat_sequence)||scope.chat_sequence<0
      ||!['1.6.5','1.6.7'].includes(String(scope.cli_version))
      ||scope.project_id!==x.project_id||scope.project_version!==x.project_version||scope.identity_digest!==x.identity_digest
      ||(privateContext&&(scope.authority_context_kind!=='private_ordinary_chat'||scope.authority_context_id!==x.chat_id
        ||scope.authority_context_revision!==x.project_version||scope.authority_context_digest!==x.identity_digest))
      ||scope.prompt_digest!==x.prompt_digest||scope.flat_model!==x.model||scope.base_model!=='gemini-4-carbon'||scope.thought_level!=='medium'||scope.selected_effort!==x.reasoning_effort||scope.native_mode!=='default'||scope.authority!=='ambient_windows_user'
      ||!['intent_digest','executable_sha256','mapping_digest'].every(k=>typeof scope[k]==='string'&&/^[0-9a-f]{64}$/.test(scope[k] as string))
      ||!['executable_path','canonical_cwd','base_model','flat_model'].every(k=>typeof scope[k]==='string'&&(scope[k] as string).length>0&&(scope[k] as string).length<=2048&&!/[\x00-\x1f\x7f]/.test(scope[k] as string))
      ||!(scope.thought_level===null||typeof scope.thought_level==='string'&&/^[a-zA-Z0-9_.-]{1,128}$/.test(scope.thought_level))
      ||!['executable_volume','cwd_volume'].every(k=>typeof scope[k]==='number'&&Number.isSafeInteger(scope[k])&&(scope[k] as number)>0)
      ||!['executable_index','cwd_index'].every(k=>typeof scope[k]==='string'&&/^[1-9][0-9]{0,19}$/.test(scope[k] as string)))return null
    const ordered=['schema_version','task_id','chat_id','chat_revision','chat_sequence','cli_version','client_message_id','project_id','project_version','identity_digest','prompt_digest','intent_digest','executable_path','executable_sha256','executable_volume','executable_index','canonical_cwd','cwd_volume','cwd_index','flat_model','base_model','thought_level','selected_effort','mapping_digest','native_mode','authority',...(privateContext?['authority_context_kind','authority_context_id','authority_context_revision','authority_context_digest']:[])]
    if(createHash('sha256').update(JSON.stringify(Object.fromEntries(ordered.map(k=>[k,scope[k]]))),'utf8').digest('hex')!==x.native_scope_digest)return null
  }else if(scope||x.native_scope!==undefined||x.native_scope_digest!==undefined||x.native_confirmation_id!==undefined)return null
  if (privateContext && (typeof x.workspace_path!=='string'||!privateNativeChatContextMatches(x.chat_id,x.workspace_path,contextDataRoot))) return null
  return { ...x, ...(privateContext?{authority_context_kind:'private_ordinary_chat' as const}:{}) } as unknown as Lease
}
/** Compare only the exact frozen message bound by Core's private owner lease.
 * A local preview with different content cannot authorize dispatch. */
export function matchesOrdinaryQueuePrompt(chat:ChatRecord,taskId:string,messageId:string,digest:string):boolean {
  if(!/^[0-9a-f]{64}$/.test(digest))return false
  const matching=chat.messages.filter(message=>message.taskId===taskId||message.clientMessageId===messageId)
  return matching.length===1&&matching[0]!.taskId===taskId&&matching[0]!.clientMessageId===messageId&&
    createHash('sha256').update(matching[0]!.prompt,'utf8').digest('hex')===digest
}
function sessionMatches(lease:Lease,chat:ChatRecord,summary:ProviderSummary,codex:CodexStatus|null):boolean {
  const session=chat.session
  const isolation=session?.isolationMode==='isolated_worktree'?'IsolatedWorktree':'SharedWorkspace'
  if(isolation!==lease.isolation_mode || (session?.reasoningEffort&&session.reasoningEffort!=='auto'?session.reasoningEffort:null)!==lease.reasoning_effort)return false
  if(lease.route_hint==='codex_cli'){
    return lease.provider===null&&lease.profile_id===null&&codex?.available===true&&codex.loggedIn===true&&typeof lease.model==='string'&&
      codex.selectedModel===lease.model&&(session?.model===undefined||session.model===lease.model)
  }
  if(lease.route_hint!=='cloud'&&lease.route_hint!=='local')return false
  const provider=session?.provider??summary.provider
  if(provider==='codex_cli')return false
  if(lease.provider!==provider)return false
  const profile=provider==='openai_compatible'?(session?.profileId??summary.profileId):null
  if((lease.profile_id??null)!==(profile??null))return false
  const selected=provider==='openai_compatible'&&profile?summary.compatibleProfiles?.[profile]:summary.profiles?.[provider]
  // No hidden default substitution at dequeue: the originally selected model
  // must still match the local chat and a configured exact provider/profile.
  return selected?.configured===true&&typeof lease.model==='string'&&lease.model.length>0&&(session?.model??selected.model)===lease.model
}
export class OrdinaryChatQueue {
  private timer:NodeJS.Timeout|null=null
  private inFlight=false
  private stopped=false
  constructor(private readonly client:CorePipeClient,private readonly workspaces:WorkspaceService,private readonly chats:ChatStore,
    private readonly providerSummary:()=>ProviderSummary,private readonly codexStatus:()=>Promise<CodexStatus|null>,
    private readonly ownerWindow:()=>BrowserWindow|null=()=>null){}
  start():void{
    if(this.timer)return
    this.timer=setInterval(()=>void this.poll().catch(()=>undefined),1500)
    this.timer.unref?.()
  }
  stop():void{this.stopped=true;if(this.timer)clearInterval(this.timer);this.timer=null}
  private live(generation:string):boolean{return !this.stopped&&!!generation&&this.client.ownerSessionGeneration===generation&&this.client.state.connection==='connected'}
  private nativeLive(generation:string):boolean{return this.ownerWindow()?.isDestroyed()===false&&this.live(generation)&&this.client.state.capabilities.includes('ordinary_chat_native_owner_v2')&&this.client.state.capabilities.includes('ordinary_chat_turn_queue')}
  private call(operation:string,payload:unknown,expectedGeneration=this.client.ownerSessionGeneration):Promise<Record<string,unknown>|null>{
    const requestId=randomUUID()
    if(!this.live(expectedGeneration))return Promise.resolve(null)
    return new Promise(resolve=>{
      let done=false
      const finish=(value:Record<string,unknown>|null)=>{if(done)return;done=true;clearTimeout(timer);this.client.off('core-event',receive);resolve(value)}
      const receive=(event:CoreEvent)=>{
        if(!this.live(expectedGeneration)){finish(null);return}
        if(event.eventType!=='local_assistant_owner_task.result'||event.sequenceId!==0||event.payload.length>16384)return
        try{
          const body=record(JSON.parse(event.payload))
          if(body?.request_id!==requestId)return
          finish(body.accepted===true?record(body.result):null)
        }catch{/* malformed data cannot authorize */}
      }
      const timer=setTimeout(()=>finish(null),6000)
      this.client.on('core-event',receive)
      if(!this.live(expectedGeneration)||!this.client.sendConnectedOnly({requestId,remoteConversationChannels:{schemaVersion:1,operation,connectionId:'local-assistant-ordinary-queue',
        expectedVersion:0,idempotencyKey:requestId,payload:payload===null?Buffer.alloc(0):Buffer.from(JSON.stringify(payload),'utf8')}}))finish(null)
    })
  }
  private async poll():Promise<void>{
    if(this.stopped||this.inFlight||this.client.state.connection!=='connected'||!this.client.state.capabilities.includes('ordinary_chat_turn_queue'))return
    this.inFlight=true
    try{
      const generation=this.client.ownerSessionGeneration
      const body=await this.call('local_bridge.owner_queue_poll',null,generation)
      if(!this.live(generation))return
      const lease=parseOrdinaryQueueLease(body?.request)
      if(!lease)return
      let attempted=false
      const mode=lease.permission_mode==='allow'?'full':lease.permission_mode==='deny'?'read_only':'ask'
      const privateContext=lease.route_hint==='antigravity_native'&&lease.authority_context_kind==='private_ordinary_chat'
      const reserveContext=async(path:string)=>{
        const currentPermission=privateContext?this.workspaces.permissionMode(null):this.workspaces.permissionMode(path)
        if(lease.authority==='signed_followup'){
          if(!this.client.state.capabilities.includes('ordinary_chat_signed_followup'))return null
          const selected=lease.origin_task_id?.startsWith('local-assistant-task-selected-')===true
          if(selected&&(!this.client.state.capabilities.includes('ordinary_chat_signed_selected_followup_v1')||!validSelectedModel(lease.model)))return null
          return this.chats.withSignedQueueAdmission({connectionId:lease.connection_id!,grantRevision:lease.grant_revision!,originTaskId:lease.origin_task_id!,
            projectId:lease.project_id,projectVersion:lease.project_version,identityDigest:lease.identity_digest,
            chatId:lease.chat_id,taskId:lease.task_id,clientMessageId:lease.client_message_id,workspacePath:path,goal:lease.goal!,promptDigest:lease.prompt_digest,
            ...(selected ? {expectedModel:lease.model!} : {})},
            async chat=>this.live(generation)&&Date.now()<lease.lease_expires_at_ms
              &&this.workspaces.permissionMode(path)!=='ask'&&chat.session?.permissionMode==='read_only'&&!this.workspaces.taskReferenceSelection(path)
              &&sessionMatches(lease,chat,this.providerSummary(),null),
            async()=>{if(!this.live(generation)||Date.now()>=lease.lease_expires_at_ms)return null
              attempted=true
              return this.call('local_bridge.owner_queue_ack',{task_id:lease.task_id,lease:lease.lease,outcome:'reserved'},generation)
            })
        }
        return this.chats.withOrdinaryQueueAdmission(lease.chat_id,lease.task_id,lease.client_message_id,path,async chat=>{
          if(!this.live(generation)||Date.now()>=lease.lease_expires_at_ms||!matchesOrdinaryQueuePrompt(chat,lease.task_id,lease.client_message_id,lease.prompt_digest)||
            currentPermission!==mode||
            (chat.session?.permissionMode!==undefined&&chat.session.permissionMode!==mode))return null
          const selection=this.workspaces.taskReferenceSelection(path)
          if((selection?.version??null)!==lease.workspace_selection_version)return null
          const frozen=chat.messages.find(message=>message.taskId===lease.task_id&&message.clientMessageId===lease.client_message_id)
          const isNative=frozen?.nativeExecution==='antigravity_native_v1'
          if(isNative!==(lease.route_hint==='antigravity_native'))return null
          if(lease.route_hint==='antigravity_native'){
            if(privateContext&&!this.client.state.capabilities.includes('ordinary_chat_native_private_context_v1'))return null
            const rootMatches=()=>privateContext
              ? privateNativeChatContextMatches(lease.chat_id,path)&&privateNativeChatContextMatches(lease.chat_id,lease.native_scope?.canonical_cwd??'')
              : this.workspaces.registeredRootMatches(lease.project_id,lease.project_version,lease.identity_digest,path,path,lease.native_scope?.canonical_cwd??'')
            if(!this.nativeLive(generation)||!lease.native_scope||!rootMatches()||chat.session?.isolationMode==='isolated_worktree')return null
            const confirmation=lease.native_confirmation_id
            if(!confirmation)return null
            if(!nativeOwnerStillPresent(confirmation,generation,this.ownerWindow())){
              forgetNativeOwner(confirmation)
              return null
            }
            if(!this.nativeLive(generation)||currentPermission!==mode||Date.now()>=lease.lease_expires_at_ms
              ||this.workspaces.taskReferenceSelection(path)||!rootMatches())return null
            attempted=true

            const identity={task_id:lease.task_id,lease:lease.lease,native_consent:{scope_digest:lease.native_scope_digest,confirmation_id:confirmation}}
            await this.call('local_bridge.owner_queue_ack',{...identity,outcome:'reserved'},generation)
            // ACK timeout/disconnect is not permission to release project/chat
            // authority. The matching worker owns its native tree until a
            // durable terminal result and cleanup are proved.
            while(!this.stopped){
              const current=this.client.ownerSessionGeneration
              if(this.nativeLive(current)){
                const result=await this.call('local_bridge.owner_queue_ack',{...identity,outcome:'native_status'},current)
                if(this.nativeLive(current)&&result?.task_id===lease.task_id&&result.scope_digest===lease.native_scope_digest
                  &&result.confirmation_id===confirmation&&result.cleanup_verified===true
                  &&(['terminal','unknown'].includes(String(result.state))||result.state==='not_dispatched'&&result.core_restarted===false)){
                  forgetNativeOwner(confirmation)
                  return result
                }
              }
              await new Promise(resolve=>setTimeout(resolve,350))
            }
            return null
          }
          const codex=lease.route_hint==='codex_cli'?await this.codexStatus():null
          if(!this.live(generation)||!sessionMatches(lease,chat,this.providerSummary(),codex)||Date.now()>=lease.lease_expires_at_ms)return null
          attempted=true
          return await this.call('local_bridge.owner_queue_ack',{task_id:lease.task_id,lease:lease.lease,outcome:'reserved'},generation)
        },privateContext?lease.chat_id:undefined)
      }
      const result=privateContext
        ? await this.workspaces.withPrivateNativeChatContext(lease.chat_id,lease.workspace_path??'',reserveContext)
        : await this.workspaces.withRegisteredMembership(lease.project_id,lease.project_version,lease.identity_digest,reserveContext)
      // Never send a different outcome after an admission may have crossed the socket.
      if(result===null&&!attempted&&this.live(generation)&&Date.now()<lease.lease_expires_at_ms)
        await this.call('local_bridge.owner_queue_ack',{task_id:lease.task_id,lease:lease.lease,outcome:'policy_changed'},generation)
    }finally{this.inFlight=false}
  }
}
