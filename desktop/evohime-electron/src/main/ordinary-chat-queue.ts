import { createHash, randomUUID } from 'node:crypto'
import type { ChatRecord, CoreEvent, ProviderSummary, CodexStatus } from '@shared/api'
import type { ChatStore } from './chat-store'
import type { CorePipeClient } from './ipc/pipe-client'
import type { WorkspaceService } from './workspace-service'

const UUID=/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const record=(x:unknown):Record<string,unknown>|null=>typeof x==='object'&&x!==null&&!Array.isArray(x)?x as Record<string,unknown>:null
interface Lease {
  authority?:'signed_followup';connection_id?:string;grant_revision?:number;origin_task_id?:string;goal?:string
  chat_id:string; task_id:string; client_message_id:string; prompt_digest:string; project_id:string; project_version:number; identity_digest:string
  provider:string|null;profile_id:string|null;model:string|null;permission_mode:'allow'|'ask'|'deny';isolation_mode:'SharedWorkspace'|'IsolatedWorktree'
  reasoning_effort:string|null;route_hint:string|null;workspace_selection_version:number|null;lease:string;lease_expires_at_ms:number
}
export function parseOrdinaryQueueLease(value:unknown,now=Date.now()):Lease|null {
  const x=record(value)
  if(!x||typeof x.chat_id!=='string'||(x.authority!=='signed_followup'&&!UUID.test(x.chat_id))||typeof x.task_id!=='string'||!x.task_id||x.task_id.length>128||
    typeof x.client_message_id!=='string'||!x.client_message_id||x.client_message_id.length>128||
    typeof x.prompt_digest!=='string'||!/^[0-9a-f]{64}$/.test(x.prompt_digest)||
    typeof x.project_id!=='string'||!/^shell-project-[0-9a-f]{64}$/.test(x.project_id)||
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
    if(!x.chat_id.startsWith('local-assistant-chat-')||!UUID.test(seed)||!x.task_id.startsWith(prefix)||!UUID.test(x.task_id.slice(prefix.length))
      ||x.client_message_id!==x.task_id.replace('local-assistant-task-','local-assistant-message-')||x.origin_task_id!=='local-assistant-task-'+seed
      ||typeof x.connection_id!=='string'||!x.connection_id.startsWith('local-assistant-')||!UUID.test(x.connection_id.slice('local-assistant-'.length))
      ||typeof x.grant_revision!=='number'||!Number.isSafeInteger(x.grant_revision)||x.grant_revision<1
      ||typeof x.goal!=='string'||!x.goal.trim()||Buffer.byteLength(x.goal,'utf8')>2000||x.goal.includes('\0')
      ||createHash('sha256').update(x.goal,'utf8').digest('hex')!==x.prompt_digest||x.permission_mode!=='deny'
      ||x.isolation_mode!=='SharedWorkspace'||x.reasoning_effort!==null||x.route_hint!=='cloud'||x.workspace_selection_version!==null)return null
  }else if(x.authority!==undefined)return null
  return x as unknown as Lease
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
    private readonly providerSummary:()=>ProviderSummary,private readonly codexStatus:()=>Promise<CodexStatus|null>){}
  start():void{
    if(this.timer)return
    this.timer=setInterval(()=>void this.poll().catch(()=>undefined),1500)
    this.timer.unref?.()
  }
  stop():void{this.stopped=true;if(this.timer)clearInterval(this.timer);this.timer=null}
  private call(operation:string,payload:unknown):Promise<Record<string,unknown>|null>{
    const requestId=randomUUID()
    return new Promise(resolve=>{
      let done=false
      const finish=(value:Record<string,unknown>|null)=>{if(done)return;done=true;clearTimeout(timer);this.client.off('core-event',receive);resolve(value)}
      const receive=(event:CoreEvent)=>{
        if(event.eventType!=='local_assistant_owner_task.result'||event.sequenceId!==0||event.payload.length>16384)return
        try{
          const body=record(JSON.parse(event.payload))
          if(body?.request_id!==requestId)return
          finish(body.accepted===true?record(body.result):null)
        }catch{/* malformed data cannot authorize */}
      }
      const timer=setTimeout(()=>finish(null),6000)
      this.client.on('core-event',receive)
      if(!this.client.sendConnectedOnly({requestId,remoteConversationChannels:{schemaVersion:1,operation,connectionId:'local-assistant-ordinary-queue',
        expectedVersion:0,idempotencyKey:requestId,payload:payload===null?Buffer.alloc(0):Buffer.from(JSON.stringify(payload),'utf8')}}))finish(null)
    })
  }
  private async poll():Promise<void>{
    if(this.stopped||this.inFlight||this.client.state.connection!=='connected'||!this.client.state.capabilities.includes('ordinary_chat_turn_queue'))return
    this.inFlight=true
    try{
      const body=await this.call('local_bridge.owner_queue_poll',null)
      const lease=parseOrdinaryQueueLease(body?.request)
      if(!lease)return
      let attempted=false
      const mode=lease.permission_mode==='allow'?'full':lease.permission_mode==='deny'?'read_only':'ask'
      const result=await this.workspaces.withRegisteredMembership(lease.project_id,lease.project_version,lease.identity_digest,async path=>{
        if(lease.authority==='signed_followup'){
          if(!this.client.state.capabilities.includes('ordinary_chat_signed_followup'))return null
          return this.chats.withSignedQueueAdmission({connectionId:lease.connection_id!,grantRevision:lease.grant_revision!,originTaskId:lease.origin_task_id!,
            projectId:lease.project_id,projectVersion:lease.project_version,identityDigest:lease.identity_digest,
            chatId:lease.chat_id,taskId:lease.task_id,clientMessageId:lease.client_message_id,workspacePath:path,goal:lease.goal!,promptDigest:lease.prompt_digest},
            async chat=>!this.stopped&&Date.now()<lease.lease_expires_at_ms&&this.client.state.connection==='connected'
              &&this.workspaces.permissionMode(path)!=='ask'&&chat.session?.permissionMode==='read_only'&&!this.workspaces.taskReferenceSelection(path)
              &&sessionMatches(lease,chat,this.providerSummary(),null),
            async()=>{if(this.stopped||Date.now()>=lease.lease_expires_at_ms||this.client.state.connection!=='connected')return null
              attempted=true
              return this.call('local_bridge.owner_queue_ack',{task_id:lease.task_id,lease:lease.lease,outcome:'reserved'})
            })
        }
        return this.chats.withOrdinaryQueueAdmission(lease.chat_id,lease.task_id,lease.client_message_id,path,async chat=>{
          if(this.stopped||Date.now()>=lease.lease_expires_at_ms||!matchesOrdinaryQueuePrompt(chat,lease.task_id,lease.client_message_id,lease.prompt_digest)||
            this.workspaces.permissionMode(path)!==mode||
            (chat.session?.permissionMode!==undefined&&chat.session.permissionMode!==mode))return null
          const selection=this.workspaces.taskReferenceSelection(path)
          if((selection?.version??null)!==lease.workspace_selection_version)return null
          const codex=lease.route_hint==='codex_cli'?await this.codexStatus():null
          if(!sessionMatches(lease,chat,this.providerSummary(),codex)||Date.now()>=lease.lease_expires_at_ms)return null
          attempted=true
          return await this.call('local_bridge.owner_queue_ack',{task_id:lease.task_id,lease:lease.lease,outcome:'reserved'})
        })
      })
      // Never send a different outcome after an admission may have crossed the socket.
      if(result===null&&!attempted&&Date.now()<lease.lease_expires_at_ms)
        await this.call('local_bridge.owner_queue_ack',{task_id:lease.task_id,lease:lease.lease,outcome:'policy_changed'})
    }finally{this.inFlight=false}
  }
}
