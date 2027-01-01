import { EventEmitter } from 'node:events'
import type { BrowserWindow, IpcMainInvokeEvent } from 'electron'
import { describe, expect, it, vi } from 'vitest'
import type { CoreEvent, ShellEvent, ShellState } from '../src/shared/api'
import { EVENT_CHANNEL } from '../src/shared/channels'
import type { ChatStore, OrdinaryChatLifecycleState, DisposableOrdinarySeedTarget } from '../src/main/chat-store'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import type { WorkspaceService } from '../src/main/workspace-service'
import { LocalAssistantChatLifecycle, OWNER_CHAT_LIFECYCLE_REPLY, parseOwnerChatLifecycleLease } from '../src/main/local-assistant-chat-lifecycle'

const OP='12345678-1234-4234-8234-123456789abc',GEN='12345678-1234-4234-8234-123456789abd'
const TOKEN='12345678-1234-4234-8234-123456789abe',RECON='12345678-1234-4234-8234-123456789abf'
const CONNECTION='local-assistant-22345678-1234-4234-8234-123456789abc'
const CHAT='local-assistant-chat-32345678-1234-4234-8234-123456789abc'
const TASK=CHAT.replace('local-assistant-chat-','local-assistant-task-')
const MSG=CHAT.replace('local-assistant-chat-','local-assistant-message-')
const PROJECT='shell-project-'+'a'.repeat(64),DIGEST='b'.repeat(64),GOAL='c'.repeat(64)
const PATH=String.raw`C:\work\repo`
type Action='inspect'|'archive'|'unarchive'|'delete'
function lease(now:number,action:Action='archive'){
  return {connection_id:CONNECTION,grant_revision:3,operation_id:OP,project_id:PROJECT,project_version:7,
    identity_digest:DIGEST,chat_id:CHAT,task_id:TASK,client_message_id:MSG,goal_digest:GOAL,task_ids:[TASK],action,generation:GEN,lease:TOKEN,
    lease_expires_at_ms:now+14_000}
}
type ReadinessEvent=Extract<ShellEvent,{kind:'chat-lifecycle-readiness'}>
type Outcome='ready'|'blocked'|'stale'

function fixture(action:Action='archive'){
  const broker=new EventEmitter()
  let deleted=false,archived=action==='unarchive',visible=true,marker=true,existing=false,existingTasks:string[]=[],lock=false,workspaceLock=false
  let reserve:Outcome='ready',commit:Outcome='ready'
  let failWrite=false,loseAck=false,loseAuthorization=false
  let pollMode:'lease'|'reconcile'|'empty'='lease'
  const original=lease(Date.now(),action)
  const messages:Array<{operation:string;connectionId:string;revision:number;body:Record<string,unknown>|null}>=[]
  const events:ReadinessEvent[]=[]
  const writes:boolean[]=[]
  const state={connection:'connected',capabilities:['local_assistant_chat_lifecycle'],activeTaskIds:[] as string[]|null} as unknown as ShellState
  const client=Object.assign(broker,{state,send:vi.fn(),sendConnectedOnly:(cmd:{requestId:string;remoteConversationChannels:{operation:string;connectionId:string;expectedVersion:number;payload:Buffer}})=>{
    const {operation,connectionId,expectedVersion,payload}=cmd.remoteConversationChannels
    const body=payload.length?JSON.parse(payload.toString('utf8')) as Record<string,unknown>:null
    messages.push({operation,connectionId,revision:expectedVersion,body})
    let result:unknown
    if(operation==='local_bridge.owner_chat_lifecycle_poll'){
      if(pollMode==='lease'){
        result={schema_version:1,request:original,reconciliation:null};pollMode='empty'
      }else if(pollMode==='reconcile'){
        const {lease:_token,...base}=original
        void _token
        result={schema_version:1,request:null,reconciliation:{...base,generation:RECON,lease_expires_at_ms:Date.now()+14_000}}
        pollMode='empty'
      }else result={schema_version:1,request:null,reconciliation:null}
    }else if(operation==='local_bridge.owner_chat_lifecycle_authorize'){
      expect(lock&&workspaceLock).toBe(true)
      if(loseAuthorization)return true
      result={schema_version:1,operation_id:OP,generation:GEN,state:'authorized',lease_expires_at_ms:Date.now()+4_000}
    }else if(operation==='local_bridge.owner_chat_lifecycle_ack'){
      if(loseAck)return true
      const outcome=body?.outcome
      result={schema_version:1,operation_id:OP,generation:GEN,project_id:PROJECT,chat_id:CHAT,action,
        state:outcome==='archived'||outcome==='unarchived'||outcome==='deleted'?'applied':outcome,
        deleted:outcome==='deleted'?true:outcome==='archived'||outcome==='unarchived'?false:null,
        archived:outcome==='archived'?true:outcome==='unarchived'?false:null,created_at_ms:1,updated_at_ms:2}
    }else if(operation==='local_bridge.owner_chat_lifecycle_reconcile'){
      expect(lock).toBe(true)
      result={schema_version:1,operation_id:OP,generation:RECON,project_id:PROJECT,chat_id:CHAT,action,state:'unknown',archived:null,deleted:null}
    }else throw new Error('unexpected command')
    broker.emit('core-event',{eventType:OWNER_CHAT_LIFECYCLE_REPLY,sequenceId:0,
      payload:JSON.stringify({request_id:cmd.requestId,accepted:true,result})} as CoreEvent)
    return true
  }})
  const frame={}
  const contents={mainFrame:frame,isDestroyed:()=>false,isCrashed:()=>false,isLoadingMainFrame:()=>false,
    send(channel:string,event:ReadinessEvent){
      expect(channel).toBe(EVENT_CHANNEL)
      events.push(event)
      const r=event.request
      if(r.phase==='release')return
      expect(lock&&workspaceLock).toBe(true)
      const  ack={operationId:r.operationId,generation:r.generation,chatId:r.chatId,action:r.action,phase:r.phase,outcome:r.phase==='reserve'?reserve:commit}
      expect(owner.acknowledge({...ipcEvent,senderFrame:{}} as unknown as IpcMainInvokeEvent,ack)).toBe(false)
      expect(owner.acknowledge(ipcEvent,{...ack,generation:RECON})).toBe(false)
      expect(owner.acknowledge(ipcEvent,ack)).toBe(true)
    }}
  const window={webContents:contents,isDestroyed:()=>false,isVisible:()=>visible,isMinimized:()=>false,isEnabled:()=>true,getChildWindows:()=>[]} as unknown as BrowserWindow
  const ipcEvent={sender:contents,senderFrame:frame} as unknown as IpcMainInvokeEvent
  const chats={
    withDisposableOrdinarySeed:vi.fn(async(target:DisposableOrdinarySeedTarget,callback:(value:OrdinaryChatLifecycleState)=>Promise<unknown>,readOnly=false)=>{
      expect(target).toEqual({connectionId:CONNECTION,grantRevision:3,projectId:PROJECT,projectVersion:7,identityDigest:DIGEST,
        chatId:CHAT,taskId:TASK,clientMessageId:MSG,promptDigest:GOAL,workspacePath:PATH})
      if(!marker||deleted)return null
      lock=true
      try{return await callback({archived,taskIds:[TASK],setArchived:async(value:boolean)=>{
        expect(lock&&workspaceLock).toBe(true);expect(readOnly).toBe(false)
        writes.push(value);archived=value
        if(failWrite)throw new Error('possible write')
        return archived
      },deleteFromList:async()=>{deleted=true}})}finally{lock=false}
    }),
    withExistingOrdinaryChat:vi.fn(async(_target:DisposableOrdinarySeedTarget,callback:(value:OrdinaryChatLifecycleState)=>Promise<unknown>,readOnly=false)=>{
      if(!existing||deleted)return null
      lock=true
      try{return await callback({archived,taskIds:existingTasks,setArchived:async(value:boolean)=>{
        expect(lock&&workspaceLock).toBe(true);expect(readOnly).toBe(false)
        writes.push(value);archived=value
        if(failWrite)throw new Error('possible write')
        return archived
      },deleteFromList:async()=>{throw new Error('existing delete not supported by this slice')}})}finally{lock=false}
    }),
    withDisposableDeletionObservation:vi.fn(async(_target:unknown,_op:string,cb:()=>Promise<unknown>)=>{if(!deleted)return null;lock=true;try{return await cb()}finally{lock=false}}),
    withOrdinaryMutationDrain:vi.fn(async(callback:()=>Promise<unknown>)=>{lock=true;try{return await callback()}finally{lock=false}})
  }
  const workspaces={withRegisteredMembership:vi.fn(async(id:string,version:number,digest:string,callback:(path:string)=>Promise<unknown>)=>{
    expect([id,version,digest]).toEqual([PROJECT,7,DIGEST]);workspaceLock=true
    try{return await callback(PATH)}finally{workspaceLock=false}
  })}
  const owner=new LocalAssistantChatLifecycle(client as unknown as CorePipeClient,workspaces as unknown as WorkspaceService,
    chats as unknown as ChatStore,()=>window)
  return {owner,client,broker,events,messages,writes,chats,workspaces,ipcEvent,
    setReserve:(value:Outcome)=>{reserve=value},setCommit:(value:Outcome)=>{commit=value},
    setVisible:(value:boolean)=>{visible=value},setMarker:(value:boolean)=>{marker=value},
    setExisting:(value:boolean)=>{existing=value},setExistingTasks:(value:string[])=>{existingTasks=value},
    setActive:(value:string[]|null)=>{(state as {activeTaskIds?:readonly string[]|null}).activeTaskIds=value},
    setFailWrite:()=>{failWrite=true},setLoseAck:()=>{loseAck=true},setLoseAuthorization:()=>{loseAuthorization=true},
    reconcile:()=>{pollMode='reconcile'},empty:()=>{pollMode='empty'}}
}

describe('private owner reversible chat lifecycle',()=>{
  it('parses only exact bounded canonical lease and rejects extra keys, unknown action and mismatched seed IDs',()=>{
    const now=1000,x=lease(now)
    expect(parseOwnerChatLifecycleLease(x,now)).toEqual(x)
    for(const invalid of [{...x,lease_expires_at_ms:now},{...x,lease_expires_at_ms:now+15_001},{...x,action:'purge'},
      {...x,task_id:MSG},{...x,client_message_id:TASK},{...x,goal_digest:'raw prompt'},{...x,task_ids:[TASK,TASK]},
      {...x,generation:'bad'},{...x,arbitrary:true}]){
      expect(parseOwnerChatLifecycleLease(invalid,now)).toBeNull()
    }
  })
  it('accepts a raw UI UUID for reversible actions and keeps raw UUID deletion fenced',()=>{
    const now=1000, raw='32345678-1234-4234-8234-123456789abc'
    const target={...lease(now),chat_id:raw,task_id:`local-assistant-task-${raw}`,client_message_id:`local-assistant-message-${raw}`}
    expect(parseOwnerChatLifecycleLease(target,now)).toEqual(target)
    expect(parseOwnerChatLifecycleLease({...target,action:'delete'},now)).toBeNull()
  })
  it.each(['archive','unarchive','inspect'] as const)('uses both exact renderer phases before %s and observes only the archive bit',async action=>{
    const f=fixture(action)
    await f.owner.pollOnce()
    expect(f.events.map(e=>e.request.phase)).toEqual(['reserve','commit','release'])
    expect(f.events.every(e=>e.request.chatId===CHAT&&e.request.generation===GEN)).toBe(true)
    expect(f.messages.map(x=>x.operation)).toEqual(['local_bridge.owner_chat_lifecycle_poll','local_bridge.owner_chat_lifecycle_authorize','local_bridge.owner_chat_lifecycle_ack'])
    expect(f.messages[1]).toMatchObject({connectionId:CONNECTION,revision:3,body:{operation_id:OP,generation:GEN,lease:TOKEN}})
    expect(f.messages[2]?.body).toMatchObject({operation_id:OP,generation:GEN,lease:TOKEN,outcome:action==='archive'?'archived':'unarchived'})
    expect(f.writes).toEqual(action==='inspect'?[]:[action==='archive'])
    expect(f.client.send).not.toHaveBeenCalled()
  })
  it.each(['hidden','active','unknown-active','markerless','reserve-blocked','commit-stale'] as const)('does not mutate when %s',async condition=>{
    const f=fixture()
    if(condition==='hidden')f.setVisible(false)
    if(condition==='active')f.setActive([TASK])
    if(condition==='unknown-active')f.setActive(null)
    if(condition==='markerless')f.setMarker(false)
    if(condition==='reserve-blocked')f.setReserve('blocked')
    if(condition==='commit-stale')f.setCommit('stale')
    await f.owner.pollOnce()
    expect(f.writes).toEqual([])
    expect(f.messages.at(-1)?.body?.outcome).toBe('blocked')
    expect(f.messages.some(x=>x.operation.endsWith('_authorize'))).toBe(condition==='commit-stale')
    if(condition==='reserve-blocked'||condition==='commit-stale')expect(f.events.at(-1)?.request.phase).toBe('release')
  })
  it('archives an exact pre-existing chat through the owner effect after checking every recorded task',async()=>{
    const f=fixture('archive')
    f.setMarker(false);f.setExisting(true);f.setExistingTasks([TASK])
    await f.owner.pollOnce()
    expect(f.chats.withExistingOrdinaryChat).toHaveBeenCalledOnce()
    expect(f.writes).toEqual([true])
    expect(f.messages.at(-1)?.body?.outcome).toBe('archived')
  })
  it('blocks an existing chat while any task recorded in that chat is active',async()=>{
    const f=fixture('archive')
    f.setMarker(false);f.setExisting(true);f.setExistingTasks([TASK]);f.setActive([TASK])
    await f.owner.pollOnce()
    expect(f.writes).toEqual([])
    expect(f.messages.at(-1)?.body?.outcome).toBe('blocked')
  })
  it('blocks an existing chat when Main and Core task identities differ',async()=>{
    const f=fixture('archive')
    f.setMarker(false);f.setExisting(true);f.setExistingTasks([])
    await f.owner.pollOnce()
    expect(f.writes).toEqual([])
    expect(f.messages.at(-1)?.body?.outcome).toBe('blocked')
  })
  it('deletes only after both readiness phases and reconciles exact deleted state',async()=>{
    const f=fixture('delete')
    await f.owner.pollOnce()
    expect(f.messages.at(-1)?.body?.outcome).toBe('deleted')
    expect(f.events.map(e=>e.request.action)).toEqual(['delete','delete','delete'])
    f.reconcile();await f.owner.pollOnce()
    expect(f.messages.at(-1)?.body?.observed).toBe('deleted')
    expect(f.writes).toEqual([])
  })
  it('reports an uncertain local write as unknown, then later reconciles read-only on a distinct generation',async()=>{
    const f=fixture()
    f.setFailWrite()
    await f.owner.pollOnce()
    expect(f.writes).toEqual([true])
    expect(f.messages.at(-1)?.body?.outcome).toBe('unknown')
    expect(f.events.at(-1)?.request.phase).toBe('release')
    f.reconcile()
    await f.owner.pollOnce()
    expect(f.writes).toEqual([true])
    expect(f.messages.at(-1)).toMatchObject({operation:'local_bridge.owner_chat_lifecycle_reconcile',connectionId:CONNECTION,revision:3,
      body:{operation_id:OP,generation:RECON,observed:'archived'}})
    expect(f.chats.withDisposableOrdinarySeed.mock.calls.at(-1)?.[2]).toBe(true)
    expect(f.events.map(e=>e.request.phase)).toEqual(['reserve','commit','release'])
  })
  it('reconciles unavailable marker only after draining the local mutation queue, without renderer or mutation',async()=>{
    const f=fixture();f.setMarker(false);f.reconcile()
    await f.owner.pollOnce()
    expect(f.chats.withOrdinaryMutationDrain).toHaveBeenCalledTimes(1)
    expect(f.messages.at(-1)?.body).toEqual({operation_id:OP,generation:RECON,observed:'unavailable'})
    expect(f.events).toEqual([])
    expect(f.writes).toEqual([])
  })
  it('never retries a lost authorization or sends blocked for a possibly installed Core fence',async()=>{
    vi.useFakeTimers()
    try{
      const f=fixture();f.setLoseAuthorization()
      const pending=f.owner.pollOnce()
      await vi.advanceTimersByTimeAsync(15_000);await pending
      expect(f.writes).toEqual([])
      expect(f.messages.map(x=>x.operation)).toEqual(['local_bridge.owner_chat_lifecycle_poll','local_bridge.owner_chat_lifecycle_authorize'])
      expect(f.events.map(e=>e.request.phase)).toEqual(['reserve','release'])
      await f.owner.pollOnce()
      expect(f.messages.filter(x=>x.operation.endsWith('_authorize'))).toHaveLength(1)
    }finally{vi.useRealTimers()}
  })
  it('never retries a lost ack after local mutation; releases renderer and reconciles observed state',async()=>{
    vi.useFakeTimers()
    try{
      const f=fixture();f.setLoseAck()
      const pending=f.owner.pollOnce()
      await vi.advanceTimersByTimeAsync(5_000);await pending
      expect(f.writes).toEqual([true])
      expect(f.messages.filter(x=>x.operation.endsWith('_ack'))).toHaveLength(1)
      expect(f.events.at(-1)?.request.phase).toBe('release')
      f.reconcile()
      await f.owner.pollOnce()
      expect(f.writes).toEqual([true])
      expect(f.messages.at(-1)?.body).toEqual({operation_id:OP,generation:RECON,observed:'archived'})
    }finally{vi.useRealTimers()}
  })
})
