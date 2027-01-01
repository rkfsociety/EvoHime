import { randomUUID } from 'node:crypto'
import type { BrowserWindow, IpcMainInvokeEvent, WebFrameMain } from 'electron'
import type { CoreEvent, ShellEvent, ShellState } from '@shared/api'
import { EVENT_CHANNEL } from '@shared/channels'
import type { ChatStore, OrdinaryChatLifecycleState, DisposableOrdinarySeedTarget } from './chat-store'
import type { CorePipeClient } from './ipc/pipe-client'
import type { WorkspaceService } from './workspace-service'

export const OWNER_CHAT_LIFECYCLE_REPLY = 'local_assistant_owner_chat_lifecycle.result'
const CAPABILITY = 'local_assistant_chat_lifecycle'
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const PROJECT = /^shell-project-[0-9a-f]{64}$/
const DIGEST = /^[0-9a-f]{64}$/
type Action = 'inspect' | 'archive' | 'unarchive' | 'delete'
type Outcome = 'archived' | 'unarchived' | 'deleted' | 'blocked' | 'unknown'
type ReconcileOutcome = 'archived' | 'unarchived' | 'deleted' | 'unavailable'
type Phase = 'reserve' | 'commit'
interface Target {
  connection_id: string
  grant_revision: number
  operation_id: string
  project_id: string
  project_version: number
  identity_digest: string
  chat_id: string
  task_id: string
  client_message_id: string
  goal_digest: string
  task_ids: string[]
  action: Action
  generation: string
  lease_expires_at_ms: number
}
interface Lease extends Target { lease: string }
interface Pending {
  readonly target: Target
  readonly window: BrowserWindow
  readonly frame: WebFrameMain
  readonly epoch: number
  phase: Phase
  expiresAtMs: number
  invalidated: boolean
  finish: ((ready:boolean)=>void) | null
}
type Reply = { request_id:string; accepted:boolean;result?:unknown }

function record(value:unknown):Record<string,unknown>|null {
  return typeof value==='object'&&value!==null&&!Array.isArray(value)?value as Record<string,unknown>:null
}
function onlyKeys(x:Record<string,unknown>,keys:readonly string[]):boolean {
  return Object.keys(x).length===keys.length&&keys.every(key=>Object.prototype.hasOwnProperty.call(x,key))
}
function uuid(x:unknown):x is string {return typeof x==='string'&&UUID.test(x)}
function idWithPrefix(x:unknown,prefix:string):x is string {return typeof x==='string'&&x.startsWith(prefix)&&uuid(x.slice(prefix.length))}
function positive(x:unknown):x is number {return typeof x==='number'&&Number.isSafeInteger(x)&&x>0}
const TARGET_KEYS=['connection_id','grant_revision','operation_id','project_id','project_version','identity_digest',
  'chat_id','task_id','client_message_id','goal_digest','task_ids','action','generation','lease_expires_at_ms']
function parseTarget(value:unknown,now:number,withLease:boolean):Target|null {
  const x=record(value)
  if(!x||!onlyKeys(x,withLease?[...TARGET_KEYS,'lease']:TARGET_KEYS)
    ||!idWithPrefix(x.connection_id,'local-assistant-')||!uuid(x.operation_id)||!uuid(x.generation)
    ||!positive(x.grant_revision)||!positive(x.project_version)||typeof x.project_id!=='string'||!PROJECT.test(x.project_id)
    ||typeof x.identity_digest!=='string'||!DIGEST.test(x.identity_digest)||typeof x.goal_digest!=='string'||!DIGEST.test(x.goal_digest)
    ||!(idWithPrefix(x.chat_id,'local-assistant-chat-')||uuid(x.chat_id))
    ||(x.action==='delete'&&!idWithPrefix(x.chat_id,'local-assistant-chat-'))
    ||x.task_id!==`local-assistant-task-${idWithPrefix(x.chat_id,'local-assistant-chat-')?x.chat_id.slice('local-assistant-chat-'.length):x.chat_id}`
    ||x.client_message_id!==`local-assistant-message-${idWithPrefix(x.chat_id,'local-assistant-chat-')?x.chat_id.slice('local-assistant-chat-'.length):x.chat_id}`
    ||!Array.isArray(x.task_ids)||x.task_ids.length>160||x.task_ids.some(id=>!idWithPrefix(id,'local-assistant-task-'))
    ||new Set(x.task_ids).size!==x.task_ids.length
    ||(x.action!=='inspect'&&x.action!=='archive'&&x.action!=='unarchive'&&x.action!=='delete')
    ||!positive(x.lease_expires_at_ms)||x.lease_expires_at_ms<=now||x.lease_expires_at_ms>now+15_000
    ||(withLease&&!uuid(x.lease)))return null
  return x as unknown as Target
}
export function parseOwnerChatLifecycleLease(value:unknown,now=Date.now()):Lease|null {
  return parseTarget(value,now,true) as Lease|null
}
function seedTarget(t:Target,path:string):DisposableOrdinarySeedTarget {
  return {connectionId:t.connection_id,grantRevision:t.grant_revision,projectId:t.project_id,projectVersion:t.project_version,
    identityDigest:t.identity_digest,chatId:t.chat_id,taskId:t.task_id,clientMessageId:t.client_message_id,
    promptDigest:t.goal_digest,workspacePath:path}
}
function sameTaskIds(actual:readonly string[],expected:readonly string[]):boolean{
  return actual.length===expected.length&&actual.every((id,index)=>id===expected[index])
}
function observed(archived:boolean):'archived'|'unarchived' {return archived?'archived':'unarchived'}

/** Installed owner Main only. A durable Core authorization fence is required
 * before changing the local marker and archive bit atomically. The live
 * renderer must reserve/recheck the exact inactive target; no selected chat
 * is silently closed. Unknown effects are never retried. A later owner poll
 * can only reconcile by draining the store queue and observing the disk. */
export class LocalAssistantChatLifecycle {
  private timer:NodeJS.Timeout|null=null
  private busy=false
  private stopped=false
  private unsupported=false
  private connectionWasLive=false
  private epoch=0
  private cancelRequest:(()=>void)|null=null
  private pending:Pending|null=null

  constructor(private readonly client:CorePipeClient,private readonly workspaces:WorkspaceService,
    private readonly chats:ChatStore,private readonly getWindow:()=>BrowserWindow|null) {}

  private readonly onState=(state:ShellState):void=>{
    if(state.connection==='connected'&&state.capabilities.includes(CAPABILITY))return
    this.connectionWasLive=false
    this.epoch++
    this.cancelRequest?.()
    if(this.pending){this.pending.invalidated=true;this.pending.finish?.(false)}
  }
  start():void{
    if(this.timer||this.stopped)return
    this.client.on('state',this.onState)
    this.timer=setInterval(()=>{void this.pollOnce().catch(()=>undefined)},3_000)
    this.timer.unref?.()
  }
  stop():void{
    this.stopped=true
    this.epoch++
    if(this.timer)clearInterval(this.timer)
    this.timer=null
    this.client.removeListener('state',this.onState)
    this.cancelRequest?.()
    if(this.pending){this.pending.invalidated=true;this.pending.finish?.(false)}
  }
  private live(epoch:number):boolean{
    return !this.stopped&&epoch===this.epoch&&this.client.state.connection==='connected'&&this.client.state.capabilities.includes(CAPABILITY)
  }
  private fresh(t:Target,epoch:number):boolean{return this.live(epoch)&&Date.now()<t.lease_expires_at_ms}
  private inactive(t:Target,taskIds:readonly string[]=[]):boolean{
    const active=this.client.state.activeTaskIds
    return Array.isArray(active)&&![t.task_id,...taskIds].some(taskId=>active.includes(taskId))
  }
  private readyWindow(window:BrowserWindow|null):window is BrowserWindow{
    try{return window!==null&&window===this.getWindow()&&!window.isDestroyed()&&window.isVisible()&&!window.isMinimized()&&window.isEnabled()
      &&!window.webContents.isDestroyed()&&!window.webContents.isCrashed()&&!window.webContents.isLoadingMainFrame()
      &&!window.getChildWindows().some(child=>!child.isDestroyed()&&child.isVisible()&&child.isModal())
    }catch{return false}
  }
  private frameLive(p:Pending):boolean{
    return this.pending===p&&!p.invalidated&&this.live(p.epoch)&&Date.now()<p.expiresAtMs
      &&this.readyWindow(p.window)&&p.window.webContents.mainFrame===p.frame
  }
  private request(operation:string,connection:string,revision:number,body:unknown,timeoutMs:number,epoch:number):Promise<Reply|null>{
    if(!this.live(epoch)||timeoutMs<=0)return Promise.resolve(null)
    const requestId=randomUUID()
    return new Promise(resolve=>{
      let finished=false
      const finish=(value:Reply|null):void=>{
        if(finished)return
        finished=true
        clearTimeout(timer)
        this.client.removeListener('core-event',receive)
        if(this.cancelRequest===cancel)this.cancelRequest=null
        resolve(value)
      }
      const cancel=():void=>finish(null)
      const receive=(event:CoreEvent):void=>{
        if(!this.live(epoch)||event.eventType!==OWNER_CHAT_LIFECYCLE_REPLY||event.sequenceId!==0||event.payload.length>16_384)return
        try{
          const x=record(JSON.parse(event.payload))
          if(x?.request_id===requestId&&typeof x.accepted==='boolean')finish(x as unknown as Reply)
        }catch{/* malformed/private unrelated response is not a receipt */}
      }
      const timer=setTimeout(cancel,timeoutMs)
      this.cancelRequest=cancel
      this.client.on('core-event',receive)
      try{
        if(!this.client.sendConnectedOnly({requestId,remoteConversationChannels:{schemaVersion:1,operation,connectionId:connection,
          expectedVersion:revision,idempotencyKey:requestId,payload:body===null?Buffer.alloc(0):Buffer.from(JSON.stringify(body),'utf8')}}))finish(null)
      }catch{finish(null)}
    })
  }
  private async authorize(lease:Lease,epoch:number):Promise<Lease|null>{
    const reply=await this.request('local_bridge.owner_chat_lifecycle_authorize',lease.connection_id,lease.grant_revision,
      {operation_id:lease.operation_id,generation:lease.generation,lease:lease.lease},lease.lease_expires_at_ms-Date.now(),epoch)
    const value=record(reply?.result),expiry=value?.lease_expires_at_ms,now=Date.now()
    if(!this.fresh(lease,epoch)||reply?.accepted!==true||value?.schema_version!==1||value.operation_id!==lease.operation_id
      ||value.generation!==lease.generation||value.state!=='authorized'||!positive(expiry)||expiry<=now
      ||expiry>lease.lease_expires_at_ms||expiry>now+5_000)return null
    return {...lease,lease_expires_at_ms:expiry}
  }
  private async ack(lease:Lease,outcome:Outcome,epoch:number):Promise<boolean>{
    if(!this.fresh(lease,epoch))return false
    const reply=await this.request('local_bridge.owner_chat_lifecycle_ack',lease.connection_id,lease.grant_revision,
      {operation_id:lease.operation_id,generation:lease.generation,lease:lease.lease,outcome},lease.lease_expires_at_ms-Date.now(),epoch)
    const value=record(reply?.result)
    const state=outcome==='archived'||outcome==='unarchived'||outcome==='deleted'?'applied':outcome
    const archived=outcome==='archived'?true:outcome==='unarchived'?false:null
    return reply?.accepted===true&&value?.schema_version===1&&value.operation_id===lease.operation_id
      &&value.generation===lease.generation&&value.project_id===lease.project_id&&value.chat_id===lease.chat_id
      &&value.action===lease.action&&value.state===state&&value.archived===archived&&value.deleted===(state==='applied'?outcome==='deleted':null)
  }
  /** Only the actual Main frame with the exact pending generation may respond.
   * A stale notification at either phase permanently invalidates the reserve. */
  acknowledge(event:IpcMainInvokeEvent,raw:unknown):boolean{
    const p=this.pending,x=record(raw)
    if(!p||!x||!onlyKeys(x,['operationId','generation','chatId','phase','action','outcome'])
      ||x.operationId!==p.target.operation_id||x.generation!==p.target.generation||x.chatId!==p.target.chat_id||x.action!==p.target.action
      ||(x.phase!=='reserve'&&x.phase!=='commit')||(x.outcome!=='ready'&&x.outcome!=='blocked'&&x.outcome!=='stale')
      ||event.sender!==p.window.webContents||event.senderFrame!==p.frame||!this.frameLive(p))return false
    if(x.outcome==='stale'){
      p.invalidated=true;p.finish?.(false);return true
    }
    if(x.phase!==p.phase||!p.finish)return false
    if(x.outcome==='blocked')p.invalidated=true
    p.finish(x.outcome==='ready')
    return true
  }
  private readiness(p:Pending,phase:Phase,expiry:number):Promise<boolean>{
    p.phase=phase;p.expiresAtMs=expiry
    if(!this.frameLive(p))return Promise.resolve(false)
    return new Promise(resolve=>{
      let settled=false
      const finish=(ready:boolean):void=>{
        if(settled)return
        settled=true;clearTimeout(timer);p.finish=null
        if(!ready)p.invalidated=true
        resolve(ready)
      }
      const timer=setTimeout(()=>finish(false),Math.max(1,expiry-Date.now()))
      p.finish=finish
      const event:ShellEvent={kind:'chat-lifecycle-readiness',request:{
        operationId:p.target.operation_id,generation:p.target.generation,chatId:p.target.chat_id,action:p.target.action,expiresAtMs:expiry,phase
      }}
      try{p.window.webContents.send(EVENT_CHANNEL,event)}catch{finish(false)}
    })
  }
  private release(p:Pending):void{
    p.finish?.(false)
    if(this.pending===p)this.pending=null
    // Release only the exact old generation/frame, even if its deadline
    // elapsed. Never persist a renderer lock across uncertain Core receipt.
    try{
      if(p.window===this.getWindow()&&!p.window.isDestroyed()&&!p.window.webContents.isDestroyed()&&p.window.webContents.mainFrame===p.frame){
        const event:ShellEvent={kind:'chat-lifecycle-readiness',request:{
          operationId:p.target.operation_id,generation:p.target.generation,chatId:p.target.chat_id,action:p.target.action,
          expiresAtMs:p.expiresAtMs,phase:'release'
        }}
        p.window.webContents.send(EVENT_CHANNEL,event)
      }
    }catch{/* destroyed/reloaded renderer cannot hold the old local reserve */}
  }
  private async handle(lease:Lease,epoch:number):Promise<void>{
    let auth=lease,acked=false,attempted=false
    const respond=async(outcome:Outcome):Promise<void>=>{
      if(acked)return
      acked=true
      // False/missing reply is not a definitive receipt. Do not retry:
      // reconciliation may observe the local state but never rewrite history.
      await this.ack(auth,outcome,epoch)
    }
    try{
      const result=await this.workspaces.withRegisteredMembership(lease.project_id,lease.project_version,lease.identity_digest,
        async path=>{
          const target=seedTarget(lease,path)
          const inspect=async(state:OrdinaryChatLifecycleState):Promise<boolean>=>{
            if(!sameTaskIds(state.taskIds,lease.task_ids)||!this.fresh(lease,epoch)||!this.inactive(lease,state.task_ids)){
              await respond('blocked');return true
            }
            const window=this.getWindow()
            if(!this.readyWindow(window)){await respond('blocked');return true}
            const p:Pending={target:lease,window,frame:window.webContents.mainFrame,epoch,phase:'reserve',
              expiresAtMs:lease.lease_expires_at_ms,invalidated:false,finish:null}
            this.pending=p
            try{
              if(!await this.readiness(p,'reserve',lease.lease_expires_at_ms)||!this.frameLive(p)||!this.inactive(lease,lease.task_ids)){
                await respond('blocked');return true
              }
              const authorized=await this.authorize(lease,epoch)
              if(!authorized){
                // Authorization may have committed; never claim blocked or
                // retry on an uncertain owner reply.
                return true
              }
              auth=authorized
              if(!await this.readiness(p,'commit',auth.lease_expires_at_ms)||!this.frameLive(p)||!this.inactive(lease,lease.task_ids)){
                await respond('blocked');return true
              }
              if(lease.action==='inspect'){
                await respond(observed(state.archived));return true
              }
              const desired=lease.action==='archive'
              // No new local mutation can begin once readiness/socket/deadline
              // was invalidated. An in-flight atomic write may finish late;
              // durable Core fencing survives it and reconciliation observes it.
              if(!this.fresh(auth,epoch)||!this.frameLive(p)){await respond('blocked');return true}
              attempted=true
              if(lease.action==='delete'){
                await state.deleteFromList(lease.operation_id,lease.generation)
                await respond('deleted')
              }else{
                const current=await state.setArchived(desired)
                await respond(observed(current))
              }
              return true
            }catch{
              await respond(attempted?'unknown':'blocked')
              return true
            }finally{this.release(p)}
          }
          const disposable=await this.chats.withDisposableOrdinarySeed(target,inspect)
          if(disposable!==null||lease.action==='delete')return disposable
          return this.chats.withExistingOrdinaryChat(target,inspect)
        })
      if(result===null&&!acked)await respond('blocked')
    }catch{
      // Once write may have begun, never allow a definite non-effect receipt.
      if(!acked)await respond(attempted?'unknown':'blocked')
    }
  }
  private async reconcile(t:Target,epoch:number):Promise<void>{
    const send=async(state:ReconcileOutcome):Promise<boolean>=>{
      if(!this.fresh(t,epoch))return false
      const reply=await this.request('local_bridge.owner_chat_lifecycle_reconcile',t.connection_id,t.grant_revision,
        {operation_id:t.operation_id,generation:t.generation,observed:state},t.lease_expires_at_ms-Date.now(),epoch)
      const value=record(reply?.result)
      // No accepted reconciliation can manufacture a historical applied result.
      return reply?.accepted===true&&value?.schema_version===1&&value.operation_id===t.operation_id
        &&value.generation===t.generation&&value.project_id===t.project_id&&value.chat_id===t.chat_id
        &&value.action===t.action&&value.state==='unknown'&&value.archived===null&&value.deleted===null
    }
    let sent=false
    try{
      await this.workspaces.withRegisteredMembership(t.project_id,t.project_version,t.identity_digest,async path=>{
        const target=seedTarget(t,path)
        if(t.action==='delete'){
          await this.chats.withDisposableDeletionObservation(target,t.operation_id,async()=>{sent=true;await send('deleted');return true})
          if(sent)return true
        }
        const observe=async(state:OrdinaryChatLifecycleState):Promise<boolean>=>{
          if(!sameTaskIds(state.taskIds,t.task_ids))return false
          sent=true
          await send(observed(state.archived))
          return true
        }
        const disposable=await this.chats.withDisposableOrdinarySeed(target,observe,true)
        if(disposable!==null||t.action==='delete')return disposable
        return this.chats.withExistingOrdinaryChat(target,observe,true)
      })
    }catch{/* could not establish exact observed state */}
    if(!sent)await this.chats.withOrdinaryMutationDrain(async()=>{await send('unavailable')})
  }
  async pollOnce():Promise<void>{
    if(!this.live(this.epoch)){this.connectionWasLive=false;return}
    if(!this.connectionWasLive){this.unsupported=false;this.connectionWasLive=true}
    if(this.busy||this.unsupported)return
    this.busy=true
    const epoch=this.epoch
    try{
      const reply=await this.request('local_bridge.owner_chat_lifecycle_poll','local-assistant-list',0,null,6_000,epoch)
      if(!reply)return
      if(!reply.accepted){this.unsupported=true;return}
      const body=record(reply.result)
      if(!body||!onlyKeys(body,['schema_version','request','reconciliation'])||body.schema_version!==1
        ||(body.request!==null&&body.reconciliation!==null))return
      if(body.request!==null){
        const lease=parseOwnerChatLifecycleLease(body.request)
        if(lease&&this.fresh(lease,epoch))await this.handle(lease,epoch)
      }else if(body.reconciliation!==null){
        const target=parseTarget(body.reconciliation,Date.now(),false)
        if(target&&this.fresh(target,epoch))await this.reconcile(target,epoch)
      }
    }finally{this.busy=false}
  }
}
