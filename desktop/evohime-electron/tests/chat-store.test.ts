import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { createHash } from 'node:crypto'

import { afterEach, describe, expect, it } from 'vitest'

import { ChatStore, HIVE_SYSTEM_CHAT_ID, MAX_CHATS_PER_WORKSPACE, ownerOrdinaryChatIds, titleFromPrompt } from '../src/main/chat-store'
import { shellProjectId } from '../src/main/workspace-store'
import { parseSelectedOrdinaryModeV2Reservation, parseSelectedOrdinaryReservation } from '../src/main/selected-ordinary-seed'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '../src/shared/personal-chat'

/**
 * Chats are a UI grouping owned by the shell: they remember which tasks were
 * run from a conversation so reopening it shows the same transcript. These
 * tests pin the scoping rules and the bounds that keep the file from growing
 * without end.
 */

const directories: string[] = []

function storePath(): string {
  const directory = mkdtempSync(join(tmpdir(), 'evohime-chats-'))
  directories.push(directory)
  return join(directory, 'chats.json')
}

function newStore(path = storePath()): ChatStore {
  let clock = 0
  let counter = 0
  return new ChatStore(
    path,
    () => (clock += 1),
    () => `chat-${(counter += 1)}`
  )
}

afterEach(() => {
  for (const directory of directories.splice(0)) {
    rmSync(directory, { recursive: true, force: true })
  }
})

describe('chat store', () => {
  function disposableFixture() {
    const path=storePath(),store=newStore(path)
    const suffix='12345678-1234-4234-8234-123456789abc'
    const seed={chatId:'local-assistant-chat-'+suffix,taskId:'local-assistant-task-'+suffix,clientMessageId:'local-assistant-message-'+suffix,
      workspacePath:'C:\\work\\project',prompt:'Review the existing project'}
    const authority={connectionId:'local-assistant-22345678-1234-4234-8234-123456789abc',grantRevision:4,
      projectId:shellProjectId(seed.workspacePath),projectVersion:2,identityDigest:'a'.repeat(64),
      promptDigest:createHash('sha256').update(seed.prompt,'utf8').digest('hex')}
    const target={chatId:seed.chatId,taskId:seed.taskId,clientMessageId:seed.clientMessageId,workspacePath:seed.workspacePath,...authority}
    return {path,store,seed,authority,target}
  }

  it('stores mode-v2 selected settings privately and requires a full owner policy receipt',async()=>{
    const f=disposableFixture()
    const selectedSeed={...f.seed,taskId:f.seed.taskId.replace('local-assistant-task-','local-assistant-task-selected-'),
      clientMessageId:f.seed.clientMessageId.replace('local-assistant-message-','local-assistant-message-selected-')}
    const base={route_id:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',revision:'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
      provider:'openai_compatible',profile_id:'rout',model:'qwen/qwen4-35b',reasoning_selection:'core_default'}
    const settings={...base,permission_mode:'full'}
    const selected=parseSelectedOrdinaryModeV2Reservation(settings,createHash('sha256').update(JSON.stringify(settings),'utf8').digest('hex'))!
    const operationId='52345678-1234-4234-8234-123456789abc'
    const policy={project_id:f.authority.projectId,project_version:f.authority.projectVersion,identity_digest:f.authority.identityDigest,
      owner_policy_epoch:3,owner_policy_lineage:'32345678-1234-4234-8234-123456789abc',owner_policy_digest:'c'.repeat(64),
      permission_mode:'full' as const,policy_revision:1,write_revision:1}
    expect(await f.store.withOrdinaryReservation(selectedSeed,async()=> 'admitted',f.authority,undefined,{...selected,operationId})).toBe('reservation_failed')
    expect(await f.store.withOrdinaryReservation(selectedSeed,async()=> ({outcome:'admitted' as const,ownerRoutePin:{owner_route:'test-rout',owner_route_identity:'d'.repeat(64)}}),f.authority,undefined,{...selected,operationId},policy)).toBe('admitted')
    const stored=JSON.parse(readFileSync(f.path,'utf8'))
    expect(stored.selectedOrdinaryReservations).toBeUndefined()
    expect(stored.selectedOrdinaryModeV2Reservations).toHaveLength(1)
    expect(stored.selectedOrdinaryModeV2Reservations[0].operationId).toBe(operationId)
    expect(stored.selectedOrdinaryModeV2Reservations[0].ownerRoutePin).toEqual({owner_route:'test-rout',owner_route_identity:'d'.repeat(64)})
    const authority=await newStore(f.path).ownerEffectAuthorities()
    expect(authority).toHaveLength(1)
    expect(authority[0]?.ownerRoutePin.owner_route).toBe('test-rout')
    expect(stored.chats[0].session).toEqual({provider:'openai_compatible',profileId:'rout',model:'qwen/qwen4-35b',
      isolationMode:'shared_workspace',reasoningEffort:'auto'})
    const row=await newStore(f.path).open(f.seed.chatId)
    expect(row?.session?.permissionMode).toBeUndefined()
    expect(await f.store.saveSessionSettings(f.seed.chatId,{permissionMode:'read_only'})).toBeNull()
    expect((await f.store.open(f.seed.chatId))?.session?.permissionMode).toBeUndefined()
    expect(JSON.stringify(row)).not.toContain(policy.owner_policy_digest)
    expect(JSON.stringify(row)).not.toContain('test-rout')
    expect(JSON.stringify(await f.store.listAll())).not.toContain(selected.settingsDigest)
  })

  it('persists exact selected session and private digest before owner acknowledgement, never a legacy disposable marker',async()=>{
    const settings={route_id:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',revision:'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
      provider:'openai_compatible',profile_id:'rout',model:'qwen/qwen4-35b',reasoning_selection:'core_default'}
    const digest=createHash('sha256').update(JSON.stringify(settings),'utf8').digest('hex')
    const selected=parseSelectedOrdinaryReservation(settings,digest)!
    for(const outcome of ['admitted','unknown','rejected'] as const) {
      const f=disposableFixture()
      const selectedSeed={...f.seed,taskId:f.seed.taskId.replace('local-assistant-task-','local-assistant-task-selected-'),
        clientMessageId:f.seed.clientMessageId.replace('local-assistant-message-','local-assistant-message-selected-')}
      expect(await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority,selected)).toBe('reservation_failed')
      expect(await f.store.withOrdinaryReservation(selectedSeed,async()=> 'admitted',f.authority)).toBe('reservation_failed')
      expect(ownerOrdinaryChatIds(selectedSeed.taskId,selectedSeed.clientMessageId)).toEqual([selectedSeed.chatId])
      expect(await f.store.withOrdinaryReservation(selectedSeed,async()=>{
        const pending=JSON.parse(readFileSync(f.path,'utf8'))
        expect(pending.selectedOrdinaryReservations).toHaveLength(1)
        expect(pending.selectedOrdinaryReservations[0]).toMatchObject({settingsDigest:digest,chatId:f.seed.chatId,taskId:selectedSeed.taskId,clientMessageId:selectedSeed.clientMessageId})
        expect(pending.disposableOrdinarySeeds).toBeUndefined()
        expect(pending.chats[0].session).toEqual({provider:'openai_compatible',profileId:'rout',model:'qwen/qwen4-35b',
          permissionMode:'read_only',isolationMode:'shared_workspace'})
        return outcome
      },f.authority,selected)).toBe(outcome)
      const doc=JSON.parse(readFileSync(f.path,'utf8'))
      expect(doc.disposableOrdinarySeeds).toBeUndefined()
      const reopened=newStore(f.path)
      expect(await reopened.withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
      if(outcome==='rejected') {
        expect(doc.selectedOrdinaryReservations).toBeUndefined()
        expect(doc.chats).toEqual([])
      } else {
        expect(doc.selectedOrdinaryReservations).toHaveLength(1)
        const row=await reopened.open(f.seed.chatId)
        expect(row?.session?.model).toBe('qwen/qwen4-35b')
        expect(JSON.stringify(row)).not.toContain(digest)
        expect(JSON.stringify(await reopened.listAll())).not.toContain(digest)
        expect(await reopened.withOrdinaryReservation(selectedSeed,async()=> 'admitted',f.authority,selected)).toBe('reservation_failed')
        await reopened.withOrdinaryManualMutation([f.seed.chatId],()=>true)
        expect(JSON.parse(readFileSync(f.path,'utf8')).selectedOrdinaryReservations).toBeUndefined()
      }
    }
  })

  it('creates a main-private exact disposable seed only on definite trusted admission',async()=>{
    const f=disposableFixture()
    expect(await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)).toBe('admitted')
    expect(await f.store.withDisposableOrdinarySeed(f.target,async state=>state.archived)).toBe(false)
    expect(await newStore(f.path).withDisposableOrdinarySeed(f.target,async()=>true)).toBe(true)
    const row=await f.store.open(f.seed.chatId)
    expect(row).not.toHaveProperty('disposableOrdinarySeeds')
    expect(JSON.stringify(row)).not.toContain(f.authority.connectionId)
    expect(JSON.stringify(await f.store.listAll())).not.toContain(f.authority.connectionId)
    const doc=JSON.parse(readFileSync(f.path,'utf8'))
    expect(doc.disposableOrdinarySeeds).toHaveLength(1)
    expect(doc.disposableOrdinarySeeds[0]).toMatchObject(f.target)
    expect(doc.disposableOrdinarySeeds[0]).not.toHaveProperty('prompt')
    for(const changed of [{grantRevision:5},{connectionId:'local-assistant-32345678-1234-4234-8234-123456789abc'},
      {identityDigest:'b'.repeat(64)},{promptDigest:'c'.repeat(64)},{projectVersion:3}]) {
      expect(await f.store.withDisposableOrdinarySeed({...f.target,...changed},async()=>true)).toBeNull()
    }
    const other=await f.store.create(f.seed.workspacePath)
    await f.store.renameChat(other!.id,'Other chat')
    expect(await newStore(f.path).withDisposableOrdinarySeed(f.target,async()=>true)).toBe(true)
  })

  it('changes only the archive bit and marker atomically for a trusted lifecycle, preserves exact seed through restart/unarchive',async()=>{
    const f=disposableFixture()
    await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
    const original=await f.store.open(f.seed.chatId)
    expect(await f.store.withDisposableOrdinarySeed(f.target,async state=>{
      expect(state.archived).toBe(false)
      return state.setArchived(true)
    })).toBe(true)
    const archived=await f.store.open(f.seed.chatId)
    expect(archived).toEqual({...original,archived:true})
    expect(await f.store.list(f.seed.workspacePath)).toEqual([])
    const reopened=newStore(f.path)
    expect(await reopened.withDisposableOrdinarySeed(f.target,async state=>state.archived,true)).toBe(true)
    await expect(reopened.withDisposableOrdinarySeed(f.target,async state=>state.setArchived(false),true)).rejects.toThrow('Lifecycle mutation unavailable')
    await expect(reopened.withOrdinaryManualMutation([f.seed.chatId],()=>true)).rejects.toThrow('Archived ordinary chat')
    expect(await reopened.withDisposableOrdinarySeed(f.target,async state=>state.setArchived(false))).toBe(false)
    expect(await reopened.open(f.seed.chatId)).toEqual(original)
    expect(await newStore(f.path).withDisposableOrdinarySeed(f.target,async state=>state.archived,true)).toBe(false)
  })

  it('archives an exact pre-existing ordinary chat without manufacturing a disposable seed',async()=>{
    const path=storePath(),workspacePath='C:\\work\\project'
    const suffix='62345678-1234-4234-8234-123456789abc'
    const chatId=suffix
    const store=new ChatStore(path,()=>1,()=>chatId)
    await store.create(workspacePath)
    const target={connectionId:'local-assistant-22345678-1234-4234-8234-123456789abc',grantRevision:4,
      projectId:shellProjectId(workspacePath),projectVersion:2,identityDigest:'a'.repeat(64),
      promptDigest:'b'.repeat(64),chatId,taskId:`local-assistant-task-${suffix}`,
      clientMessageId:`local-assistant-message-${suffix}`,workspacePath}
    expect(await store.withDisposableOrdinarySeed(target,async()=>true)).toBeNull()
    expect(await store.withExistingOrdinaryChat(target,async state=>state.setArchived(true))).toBe(true)
    expect((await store.open(chatId))?.archived).toBe(true)
    expect(JSON.parse(readFileSync(path,'utf8')).disposableOrdinarySeeds).toBeUndefined()
    expect(await newStore(path).withExistingOrdinaryChat(target,async state=>state.setArchived(false))).toBe(false)
    expect((await newStore(path).open(chatId))?.archived).toBeUndefined()
  })

  it('stores a non-content deletion tombstone atomically and reconciles only the exact operation after restart',async()=>{
    const f=disposableFixture(),op='12345678-1234-4234-8234-123456789abe'
    await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
    await f.store.withDisposableOrdinarySeed(f.target,async state=>{await state.deleteFromList(op,'12345678-1234-4234-8234-123456789abf');return true})
    const reopened=newStore(f.path)
    expect(await reopened.open(f.seed.chatId)).toBeNull()
    expect(await reopened.withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
    expect(await reopened.withDisposableDeletionObservation(f.target,op,async()=>true)).toBe(true)
    expect(await reopened.withDisposableDeletionObservation(f.target,'12345678-1234-4234-8234-123456789abf',async()=>true)).toBeNull()
    expect(JSON.stringify(JSON.parse(readFileSync(f.path,'utf8')).disposableDeletionTombstones)).not.toContain(f.seed.prompt)
    expect(await reopened.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)).toBe('reservation_failed')
  })

  it('rejects escaped and duplicated local lifecycle closures, and manual unarchive retires the marker',async()=>{
    const f=disposableFixture()
    await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
    let escaped:((archived:boolean)=>Promise<boolean>)|undefined
    await f.store.withDisposableOrdinarySeed(f.target,async state=>{escaped=state.setArchived;return true})
    await expect(escaped!(true)).rejects.toThrow('Lifecycle mutation unavailable')
    await f.store.withDisposableOrdinarySeed(f.target,async state=>{
      await state.setArchived(true)
      await expect(state.setArchived(false)).rejects.toThrow('Lifecycle mutation unavailable')
      return true
    })
    await f.store.setArchived(f.seed.chatId,false)
    expect(await f.store.withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
  })

  it('reconciliation bypasses cached state after prior mutation queue drains',async()=>{
    const f=disposableFixture()
    await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
    const other=newStore(f.path)
    await other.withDisposableOrdinarySeed(f.target,async state=>state.setArchived(true))
    // Simulation of disk state changed by a completed older-process mutation;
    // reconciliation is read-only, exact disk observation, not a replay.
    expect(await f.store.withDisposableOrdinarySeed(f.target,async state=>state.archived,true)).toBe(true)
    expect(await f.store.withOrdinaryMutationDrain(async()=>true)).toBe(true)
  })

  it('reserves signed followups in the exact existing owner lineage, idempotently and without recreating a disposable marker',async()=>{
    const f=disposableFixture()
    await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
    const suffix=f.seed.chatId.slice('local-assistant-chat-'.length),turn='12345678-1234-4234-8234-123456789abf',goal='Exact signed followup'
    const input={...f.authority,chatId:f.seed.chatId,workspacePath:f.seed.workspacePath,originTaskId:f.seed.taskId,
      taskId:'local-assistant-task-followup-'+suffix+'-'+turn,clientMessageId:'local-assistant-message-followup-'+suffix+'-'+turn,
      goal,promptDigest:createHash('sha256').update(goal,'utf8').digest('hex')}
    let acked=0
    const ack=async()=>{acked++;return true}
    expect(await f.store.withSignedQueueAdmission({...input,grantRevision:99},async()=>true,ack)).toBeNull()
    expect(await f.store.withSignedQueueAdmission(input,async()=>false,ack)).toBeNull()
    expect(await f.store.withSignedQueueAdmission(input,async()=>true,ack)).toBe(true)
    const reopened=newStore(f.path)
    expect(await reopened.withSignedQueueAdmission(input,async()=>true,ack)).toBe(true)
    expect(acked).toBe(2)
    expect((await reopened.open(f.seed.chatId))?.messages.map(m=>m.prompt)).toEqual([f.seed.prompt,goal])
    expect(await reopened.withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
    await reopened.withOrdinaryManualMutation([f.seed.chatId],()=>true)
    expect(await reopened.withSignedQueueAdmission(input,async()=>true,ack)).toBeNull()
  })

  it('continues a selected read-only seed with its exact model across restart, never as legacy authority',async()=>{
    const f=disposableFixture()
    const settings={route_id:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',revision:'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
      provider:'openai_compatible',profile_id:'rout',model:'fixture/other-model',reasoning_selection:'core_default'}
    const selected=parseSelectedOrdinaryReservation(settings,createHash('sha256').update(JSON.stringify(settings),'utf8').digest('hex'))!
    const seed={...f.seed,taskId:f.seed.taskId.replace('local-assistant-task-','local-assistant-task-selected-'),
      clientMessageId:f.seed.clientMessageId.replace('local-assistant-message-','local-assistant-message-selected-')}
    expect(await f.store.withOrdinaryReservation(seed,async()=> 'admitted',f.authority,selected)).toBe('admitted')
    const suffix=seed.chatId.slice('local-assistant-chat-'.length),turn='12345678-1234-4234-8234-123456789abf',goal='Exact selected followup'
    const input={...f.authority,chatId:seed.chatId,workspacePath:seed.workspacePath,originTaskId:seed.taskId,
      taskId:'local-assistant-task-followup-'+suffix+'-'+turn,clientMessageId:'local-assistant-message-followup-'+suffix+'-'+turn,
      goal,promptDigest:createHash('sha256').update(goal,'utf8').digest('hex'),expectedModel:settings.model}
    const ack=async()=>true
    expect(await f.store.withSignedQueueAdmission({...input,expectedModel:'qwen/qwen4-35b'},async()=>true,ack)).toBeNull()
    const {expectedModel,...legacyInput}=input
    expect(expectedModel).toBe(settings.model)
    expect(await f.store.withSignedQueueAdmission(legacyInput,async()=>true,ack)).toBeNull()
    expect(await f.store.withSignedQueueAdmission(input,async()=>true,ack)).toBe(true)
    const reopened=newStore(f.path)
    expect(await reopened.withSignedQueueAdmission(input,async()=>true,ack)).toBe(true)
    expect((await reopened.open(seed.chatId))?.session?.model).toBe(settings.model)
    expect((await reopened.open(seed.chatId))?.messages.map(m=>m.prompt)).toEqual([seed.prompt,goal])
    await reopened.withOrdinaryManualMutation([seed.chatId],()=>true)
    expect(await reopened.withSignedQueueAdmission(input,async()=>true,ack)).toBeNull()
  })

  it('never promotes unknown, rejected, legacy or malformed external authority into a disposable marker',async()=>{
    for(const kind of ['unknown','rejected','legacy','wrong-digest'] as const) {
      const f=disposableFixture()
      const outcome=kind==='unknown'||kind==='rejected'?kind:'admitted'
      const authority=kind==='legacy'?undefined:kind==='wrong-digest'?{...f.authority,promptDigest:'f'.repeat(64)}:f.authority
      expect(await f.store.withOrdinaryReservation(f.seed,async()=>outcome,authority)).toBe(outcome)
      expect(await f.store.withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
      expect(await newStore(f.path).withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
    }
  })

  it.each(['append','rename-aba','archive-aba','session-aba','workbench-aba'] as const)('retires the marker on %s including metadata restored to its original value',async kind=>{
    const f=disposableFixture()
    await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
    if(kind==='append') await f.store.appendPrompt(f.seed.chatId,'manual-task','Manual message','manual-message')
    else if(kind==='rename-aba') {
      await f.store.renameChat(f.seed.chatId,'Changed')
      await f.store.renameChat(f.seed.chatId,titleFromPrompt(f.seed.prompt))
    } else if(kind==='archive-aba') {
      await f.store.setArchived(f.seed.chatId,true)
      await f.store.setArchived(f.seed.chatId,false)
    } else if(kind==='session-aba') {
      const before=(await f.store.open(f.seed.chatId))?.session
      expect(await f.store.saveSessionSettings(f.seed.chatId,{permissionMode:'full'})).toBeNull()
      expect((await f.store.open(f.seed.chatId))?.session).toEqual(before)
    } else {
      await f.store.saveWorkbenchPresentation(f.seed.chatId,{activeTab:'files',splitRatio:0.6,collapsed:true})
      await f.store.saveWorkbenchPresentation(f.seed.chatId,{activeTab:'tasks',splitRatio:0.5,collapsed:false})
    }
    expect(await f.store.withDisposableOrdinarySeed(f.target,async()=>true)).toBe(kind==='session-aba'?true:null)
    const reopened=newStore(f.path)
    expect(await reopened.withDisposableOrdinarySeed(f.target,async()=>true)).toBe(kind==='session-aba'?true:null)
    if(kind==='session-aba') expect((await reopened.open(f.seed.chatId))?.session).toEqual((await f.store.open(f.seed.chatId))?.session)
  })

  it('serializes the exact local proof and durable manual-start retirement before dispatch, even without appendPrompt',async()=>{
    const f=disposableFixture()
    await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
    let release!:()=>void, entered!:()=>void
    const wait=new Promise<void>(resolve=>{release=resolve})
    const started=new Promise<void>(resolve=>{entered=resolve})
    const proof=f.store.withDisposableOrdinarySeed(f.target,async()=>{entered();await wait;return true})
    await started
    let dispatched=false
    const ids=ownerOrdinaryChatIds(f.seed.chatId,f.seed.taskId,f.seed.clientMessageId,'other')
    expect(ids).toEqual([f.seed.chatId])
    const manual=f.store.withOrdinaryManualMutation(ids,()=>{
      dispatched=true
      expect(JSON.parse(readFileSync(f.path,'utf8')).disposableOrdinarySeeds).toBeUndefined()
      return false // a rejected start still retires the marker
    })
    await Promise.resolve()
    expect(dispatched).toBe(false)
    release()
    expect(await proof).toBe(true)
    expect(await manual).toBe(false)
    expect(dispatched).toBe(true)
    expect(await newStore(f.path).withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
    expect((await f.store.open(f.seed.chatId))?.taskIds).toEqual([f.seed.taskId])
  })

  it('refuses malformed extra raw events or duplicate marker rows, even if the legacy parser drops them',async()=>{
    for(const kind of ['extra-message','duplicate-marker','unknown-field','wrong-schema'] as const) {
      const f=disposableFixture()
      await f.store.withOrdinaryReservation(f.seed,async()=> 'admitted',f.authority)
      const doc=JSON.parse(readFileSync(f.path,'utf8'))
      if(kind==='extra-message') doc.chats[0].messages.push({taskId:'bad',prompt:''})
      else if(kind==='duplicate-marker') doc.disposableOrdinarySeeds.push({...doc.disposableOrdinarySeeds[0]})
      else if(kind==='unknown-field') doc.chats[0].ownerEdited=true
      else doc.version=99
      writeFileSync(f.path,JSON.stringify(doc),'utf8')
      expect(await newStore(f.path).withDisposableOrdinarySeed(f.target,async()=>true)).toBeNull()
    }
  })

  it('reserves one durable ordinary queued message, deduplicates replay and keeps unknown receipt', async () => {
    const path=storePath(),chatId='12345678-1234-4234-8234-123456789abc',workspacePath='C:\\work\\project'
    const store=new ChatStore(path,()=>1,()=>chatId)
    await store.create(workspacePath)
    const seed={chatId,workspacePath,taskId:'task-queued',clientMessageId:'message-queued',prompt:'same message'}
    const ack=async()=>({value:'unknown',rejected:false})
    const foreignTask='local-assistant-task-12345678-1234-4234-8234-123456789abc'
    expect(await store.withQueuedOrdinaryMessage({...seed,taskId:foreignTask},ack)).toBeNull()
    expect(await store.withOrdinaryQueueAdmission('local-assistant-chat-'+chatId,seed.taskId,seed.clientMessageId,workspacePath,async()=>true)).toBeNull()
    expect(await store.withQueuedOrdinaryMessage(seed,ack)).toBe('unknown')
    expect(await store.withQueuedOrdinaryMessage(seed,ack)).toBe('unknown')
    expect(await store.withQueuedOrdinaryMessage({...seed,prompt:'different'},ack)).toBeNull()
    await store.appendPrompt(chatId,seed.taskId,seed.prompt,seed.clientMessageId)
    const saved=await newStore(path).open(chatId)
    expect(saved?.messages.map(m=>m.clientMessageId)).toEqual([seed.clientMessageId])
    expect(await store.withOrdinaryQueueAdmission(chatId,seed.taskId,seed.clientMessageId,workspacePath,async()=>true)).toBe(true)
    const rejected={...seed,taskId:'other-task',clientMessageId:'other-message'}
    expect(await store.withQueuedOrdinaryMessage(rejected,async()=>({value:'rejected',rejected:true}))).toBe('rejected')
    expect((await store.open(chatId))?.messages).toHaveLength(1)
  })

  it('keeps the immutable one-shot native route on unknown admission, reopen and append replay',async()=>{
    const path=storePath(),chatId='12345678-1234-4234-8234-123456789abc',workspacePath='C:\\work\\project'
    const store=new ChatStore(path,()=>1,()=>chatId)
    await store.create(workspacePath)
    const seed={chatId,workspacePath,taskId:'native-task',clientMessageId:'native-message',prompt:'same message'}
    const ack=async()=>({value:'unknown',rejected:false})
    expect(await store.withQueuedOrdinaryMessage({...seed,nativeExecution:'antigravity_native_v1'},ack)).toBe('unknown')
    const reopened=newStore(path)
    expect(await reopened.withQueuedOrdinaryMessage(seed,ack)).toBeNull()
    expect(await reopened.withQueuedOrdinaryMessage({...seed,nativeExecution:'antigravity_native_v1'},ack)).toBe('unknown')
    await reopened.appendPrompt(chatId,seed.taskId,seed.prompt,seed.clientMessageId)
    expect((await newStore(path).open(chatId))?.messages[0]?.nativeExecution).toBe('antigravity_native_v1')
  })

  it('reserves an ordinary assistant chat before ack, never evicts, and keeps ambiguous admissions', async () => {
    const path = storePath()
    const store = newStore(path)
    const suffix = '12345678-1234-4234-8234-123456789abc'
    const seed = {
      chatId: 'local-assistant-chat-' + suffix, workspacePath: 'C:\\work\\project',
      taskId: 'local-assistant-task-' + suffix, clientMessageId: 'local-assistant-message-' + suffix,
      prompt: 'Review the registered project'
    }
    let acknowledged = 0
    const ack = async () => {
      acknowledged += 1
      const durable = await newStore(path).open(seed.chatId)
      expect(durable?.taskIds).toEqual([seed.taskId])
      expect(durable?.session?.permissionMode).toBe('read_only')
      expect(durable?.messages[0]?.prompt).toBe(seed.prompt)
      return 'unknown' as const
    }
    expect(await store.withOrdinaryReservation(seed, ack)).toBe('unknown')
    expect(await store.withOrdinaryReservation(seed, ack)).toBe('reservation_failed')
    expect(acknowledged).toBe(1)
    expect(await newStore(path).open(seed.chatId)).not.toBeNull()
    for (let i=1;i<MAX_CHATS_PER_WORKSPACE;i+=1) await store.create(seed.workspacePath)
    const another={ ...seed, chatId:seed.chatId.replace('12345678','22345678'),
      taskId:seed.taskId.replace('12345678','22345678'), clientMessageId:seed.clientMessageId.replace('12345678','22345678') }
    const before = await store.listAll(true)
    expect(await store.withOrdinaryReservation(another, ack)).toBe('chat_capacity')
    expect(await store.listAll(true)).toEqual(before)
    expect(acknowledged).toBe(1)
  })

  it('removes only a definitely rejected provisional seed, then releases the mutation queue', async () => {
    const store=newStore()
    const suffix='12345678-1234-4234-8234-123456789abc'
    const seed={
      chatId:'local-assistant-chat-'+suffix, workspacePath:'C:\\work\\project',
      taskId:'local-assistant-task-'+suffix, clientMessageId:'local-assistant-message-'+suffix, prompt:'Read project'
    }
    const existing = await store.create(seed.workspacePath)
    const admitted = await store.withOrdinaryReservation(seed,async()=> 'rejected')
    expect(admitted).toBe('rejected')
    expect(await store.open(seed.chatId)).toBeNull()
    expect(await store.open(existing!.id)).not.toBeNull()
  })

  it('keeps the explicit personal conversation through concurrent opens, restart and normal chat rotation', async () => {
    const path = storePath()
    const store = newStore(path)
    expect(await store.listAll()).toHaveLength(0)
    const [first, second] = await Promise.all([store.open(PERSONAL_CHAT_ID), store.open(PERSONAL_CHAT_ID)])
    expect(first?.id).toBe(PERSONAL_CHAT_ID)
    expect(first?.workspacePath).toBeNull()
    expect(second).toEqual(first)
    await store.appendPrompt(PERSONAL_CHAT_ID, 'personal-task', 'Личный вопрос')
    for (let i = 0; i <= MAX_CHATS_PER_WORKSPACE; i += 1) await store.create(null)
    const reopened = await newStore(path).open(PERSONAL_CHAT_ID)
    expect(reopened?.title).toBe(PERSONAL_CHAT_TITLE)
    expect(reopened?.messages.map(message => message.prompt)).toEqual(['Личный вопрос'])
    expect(reopened?.taskIds).toEqual(['personal-task'])
    expect((await store.listAll()).filter(chat => chat.id === PERSONAL_CHAT_ID)).toHaveLength(1)
    expect(await store.renameChat(PERSONAL_CHAT_ID, 'Other title')).toBeNull()
    expect(await store.setArchived(PERSONAL_CHAT_ID, true)).toBeNull()
    await expect(store.remove(PERSONAL_CHAT_ID)).rejects.toThrow()
    expect(await store.open(PERSONAL_CHAT_ID)).toEqual(reopened)
  })

  it('materializes a delegated chat and exact first message atomically once across replay and restart', async () => {
    const path = storePath()
    const store = newStore(path)
    const seed = {
      chatId: 'delegated-chat-1',
      workspacePath: 'C:\\work\\project',
      taskId: 'delegated-task-1',
      clientMessageId: 'delegated-message-1',
      prompt: 'Review the registered project'
    }
    const [first, second] = await Promise.all([
      store.materializeDelegatedChat(seed), store.materializeDelegatedChat(seed)
    ])
    expect(first).not.toBeNull()
    expect(second).toEqual(first)
    expect(first?.id).toBe(seed.chatId)
    expect(first?.workspacePath).toBe(seed.workspacePath)
    expect(first?.taskIds).toEqual([seed.taskId])
    expect(first?.messages).toEqual([{
      taskId: seed.taskId, clientMessageId: seed.clientMessageId, prompt: seed.prompt, atMs: first?.createdMs
    }])
    expect(first?.session?.permissionMode).toBe('read_only')
    expect(await store.listAll()).toHaveLength(1)

    const reopened = newStore(path)
    expect(await reopened.open(seed.chatId)).toEqual(first)
    expect(await reopened.materializeDelegatedChat(seed)).toEqual(first)
    const continued = await reopened.appendPrompt(seed.chatId, 'later-task', 'Later user prompt', 'later-message')
    expect(await reopened.materializeDelegatedChat(seed)).toEqual(continued)
    expect((await reopened.open(seed.chatId))?.messages).toHaveLength(2)
  })

  it('rejects delegated ID, workspace, task, message and prompt collisions without changing stored data', async () => {
    const path = storePath()
    const store = newStore(path)
    const seed = {
      chatId: 'delegated-chat-1', workspacePath: 'C:\\work\\project',
      taskId: 'delegated-task-1', clientMessageId: 'delegated-message-1', prompt: 'Review project'
    }
    const original = await store.materializeDelegatedChat(seed)
    expect(original).not.toBeNull()
    const bytes = readFileSync(path, 'utf8')
    for (const conflict of [
      { ...seed, workspacePath: 'C:\\work\\other' },
      { ...seed, taskId: 'other-task' },
      { ...seed, clientMessageId: 'other-message' },
      { ...seed, prompt: 'Different objective' },
      { ...seed, chatId: 'different-chat' },
      { ...seed, chatId: 'different-chat', taskId: 'other-task' },
      { ...seed, chatId: PERSONAL_CHAT_ID },
      { ...seed, chatId: HIVE_SYSTEM_CHAT_ID },
      { ...seed, workspacePath: 'relative/path' },
      { ...seed, prompt: 'x'.repeat(4097) },
      { ...seed, prompt: '   ' },
      { ...seed, chatId: 'invalid id' }
    ]) {
      expect(await store.materializeDelegatedChat(conflict)).toBeNull()
    }
    expect(readFileSync(path, 'utf8')).toBe(bytes)
    expect(await newStore(path).open(seed.chatId)).toEqual(original)
    expect(await store.listAll()).toHaveLength(1)
  })

  it('does not evict ordinary conversations when materializing a delegated projection at capacity', async () => {
    const store = newStore()
    const workspacePath = 'C:\\work\\capacity'
    for (let i = 0; i < MAX_CHATS_PER_WORKSPACE; i += 1) await store.create(workspacePath)
    const before = await store.list(workspacePath)
    expect(await store.materializeDelegatedChat({
      chatId: 'delegated-overflow', workspacePath, taskId: 'task-overflow',
      clientMessageId: 'message-overflow', prompt: 'Existing task projection'
    })).toBeNull()
    expect(await store.list(workspacePath)).toEqual(before)
  })

  it('keeps chats of different projects apart', async () => {
    const store = newStore()
    await store.create('C:\\work\\alpha')
    await store.create('C:\\work\\beta')

    expect(await store.list('C:\\work\\alpha')).toHaveLength(1)
    expect(await store.list('C:\\work\\beta')).toHaveLength(1)
    // Windows paths are case-insensitive: one project, not two.
    expect(await store.list('c:\\work\\ALPHA')).toHaveLength(1)
  })

  it('keeps standalone chats separate from project chats', async () => {
    const store = newStore()
    const standalone = (await store.create(null))!
    await store.create('C:\\work\\repo')

    expect((await store.list(null)).map((chat) => chat.id)).toEqual([standalone.id])
    expect(await store.list('C:\\work\\repo')).toHaveLength(1)
    expect(standalone.workspacePath).toBeNull()
  })

  it('lists chats of all projects and standalone chats together', async () => {
    const store = newStore()
    const standalone = (await store.create(null))!
    const alpha = (await store.create('C:\\work\\alpha'))!
    const beta = (await store.create('C:\\work\\beta'))!

    expect((await store.listAll()).map((chat) => chat.id)).toEqual([beta.id, alpha.id, standalone.id])

    const archived = await store.setArchived(alpha.id, true)
    expect(archived).not.toBeNull()
    expect((await store.listAll()).map((chat) => chat.id)).toEqual([beta.id, standalone.id])
    expect((await store.listAll(true)).map((chat) => chat.id)).toEqual([beta.id, alpha.id, standalone.id])
  })

  it('names a chat after its first prompt and remembers the task', async () => {
    const store = newStore()
    const chat = await store.create('C:\\work\\repo')

    const updated = await store.appendPrompt(chat!.id, 'task-1', 'Изучи проект\nи расскажи о нём')

    expect(updated?.title).toBe('Изучи проект')
    expect(updated?.taskIds).toEqual(['task-1'])
    expect(updated?.messages).toHaveLength(1)

    // A later prompt joins the same chat without renaming it.
    const second = await store.appendPrompt(chat!.id, 'task-2', 'Почини тесты')
    expect(second?.title).toBe('Изучи проект')
    expect(second?.taskIds).toEqual(['task-1', 'task-2'])
  })

  it('orders the list by last use', async () => {
    const store = newStore()
    const first = await store.create('C:\\work\\repo')
    const second = await store.create('C:\\work\\repo')
    await store.appendPrompt(first!.id, 'task-1', 'Снова первый')

    expect((await store.list('C:\\work\\repo')).map((chat) => chat.id)).toEqual([first!.id, second!.id])
  })

  it('drops the oldest chat once the project is full', async () => {
    const store = newStore()
    const created = await Promise.all(Array.from({ length: MAX_CHATS_PER_WORKSPACE }, () =>
      store.create('C:\\work\\repo')
    ))
    await store.create('C:\\work\\repo')

    const ids = new Set((await store.list('C:\\work\\repo')).map((chat) => chat.id))
    expect(ids.size).toBe(MAX_CHATS_PER_WORKSPACE)
    expect(ids.has(created[0]!.id)).toBe(false)
  })

  it('removes a chat and every chat of a forgotten project', async () => {
    const store = newStore()
    const kept = await store.create('C:\\work\\alpha')
    const dropped = await store.create('C:\\work\\alpha')
    await store.create('C:\\work\\beta')

    await store.remove(dropped!.id)
    expect((await store.list('C:\\work\\alpha')).map((chat) => chat.id)).toEqual([kept!.id])

    await store.removeWorkspace('C:\\work\\alpha')
    expect(await store.list('C:\\work\\alpha')).toEqual([])
    expect(await store.list('C:\\work\\beta')).toHaveLength(1)
  })

  it('refuses a relative project path', async () => {
    const store = newStore()
    expect(await store.create('..\\elsewhere')).toBeNull()
    expect(await store.list('..\\elsewhere')).toEqual([])
  })

  it('treats a missing file as empty and creates it on the first mutation', async () => {
    const path = storePath()
    const store = newStore(path)

    expect(await store.list('C:\\work\\repo')).toEqual([])
    await store.create('C:\\work\\repo')

    expect(JSON.parse(readFileSync(path, 'utf8')).version).toBe(1)
  })

  it('preserves a corrupt file and rejects reads and mutations', async () => {
    const path = storePath()
    const original = '{ not json'
    writeFileSync(path, original, 'utf8')
    const store = newStore(path)

    await expect(store.list('C:\\work\\repo')).rejects.toMatchObject({ kind: 'corrupt' })

    const recoveryFiles = readdirSync(dirname(path)).filter((name) => name.startsWith('chats.json.corrupt-'))
    expect(recoveryFiles).toHaveLength(1)
    expect(readFileSync(join(dirname(path), recoveryFiles[0]!), 'utf8')).toBe(original)
    await expect(store.create('C:\\work\\repo')).rejects.toMatchObject({ kind: 'corrupt' })
    expect(readFileSync(path, 'utf8')).toBe(original)
  })

  it('does not publish a mutation to the cache when its file write fails', async () => {
    const path = storePath()
    const store = newStore(path)
    expect(await store.list('C:\\work\\repo')).toEqual([])
    mkdirSync(path)

    await expect(store.create('C:\\work\\repo')).rejects.toMatchObject({ kind: 'write-failed' })
    expect(await store.list('C:\\work\\repo')).toEqual([])
  })

  it('retries a transient read failure on the next access', async () => {
    const path = storePath()
    mkdirSync(path)
    const store = newStore(path)

    await expect(store.list('C:\\work\\repo')).rejects.toMatchObject({ kind: 'read-failed' })
    rmdirSync(path)
    writeFileSync(path, JSON.stringify({ version: 1, chats: [] }), 'utf8')

    expect(await store.list('C:\\work\\repo')).toEqual([])
  })

  it('keeps new-per-run scheduled chats exact, project-bound, and terminal outcomes immutable across restart', async () => {
    const path = storePath()
    const firstStore = newStore(path)
    const first = await firstStore.createAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'Review the project')
    const second = await firstStore.createAutomationChat('C:\\work\\repo', 'schedule-a', 'run-b', 'Check the test suite')
    expect(first?.automationScheduleId).toBe('schedule-a')
    expect(first?.automationChatMode).toBe('new_per_run')
    expect(second?.id).not.toBe(first?.id)
    expect(await firstStore.createAutomationChat('c:\\WORK\\repo', 'schedule-a', 'run-a', 'Duplicate delivery')).toEqual(first)
    expect(await firstStore.createAutomationChat('C:\\other\\repo', 'schedule-a', 'run-a', 'Wrong project')).toBeNull()
    expect(await firstStore.createAutomationChat('C:\\work\\repo', 'schedule-b', 'run-a', 'Wrong schedule')).toBeNull()

    const restartedStore = newStore(path)
    expect(await restartedStore.completeAutomationChat('C:\\other\\repo', 'schedule-a', 'run-a', 'new_per_run', 'succeeded')).toBeNull()
    expect(await restartedStore.completeAutomationChat('bad path', 'schedule-a', 'run-a', 'new_per_run', 'succeeded')).toBeNull()
    const finished = await restartedStore.completeAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'new_per_run', 'failed', 'workflow_timeout')
    expect(finished?.messages[0]?.prompt).toBe('Review the project')
    expect(finished?.messages[0]?.automationOutcome).toEqual({ outcome: 'failed', errorCode: 'workflow_timeout' })
    const persistedTerminal = readFileSync(path, 'utf8')
    const redelivered = await newStore(path).completeAutomationChat('c:\\WORK\\repo', 'schedule-a', 'run-a', 'new_per_run', 'failed', 'workflow_timeout')
    expect(redelivered?.messages[0]?.automationOutcome).toEqual(finished?.messages[0]?.automationOutcome)
    expect(readFileSync(path, 'utf8')).toBe(persistedTerminal)
    const conflictingTerminal = await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'new_per_run', 'succeeded')
    expect(conflictingTerminal?.messages[0]?.automationOutcome).toEqual({ outcome: 'failed', errorCode: 'workflow_timeout' })
    expect(readFileSync(path, 'utf8')).toBe(persistedTerminal)
    expect(await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-b', 'run-a', 'new_per_run', 'succeeded')).toBeNull()

    const afterRestart = await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'new_per_run', 'failed', 'workflow_timeout')
    expect(afterRestart?.messages[0]?.prompt).toBe('Review the project')
    expect(afterRestart?.messages[0]?.automationOutcome).toEqual({ outcome: 'failed', errorCode: 'workflow_timeout' })
  })

  it('shares one schedule and project chat while keeping run prompts and terminal outcomes task-scoped', async () => {
    const path = storePath()
    const store = newStore(path)
    const first = await store.createAutomationChat('C:\\work\\repo', 'schedule-a', 'shared-run-a', 'Review alpha', 'shared')
    const second = await newStore(path).createAutomationChat('c:\\WORK\\repo', 'schedule-a', 'shared-run-b', 'Review beta', 'shared')
    expect(second?.id).toBe(first?.id)
    expect(second?.messages.map((message) => message.prompt)).toEqual(['Review alpha', 'Review beta'])
    expect(second?.taskIds).toEqual(['shared-run-a', 'shared-run-b'])
    expect(await newStore(path).createAutomationChat('C:\\other\\repo', 'schedule-a', 'shared-run-c', 'Other project', 'shared')).toBeNull()
    expect(await newStore(path).createAutomationChat('C:\\work\\repo', 'schedule-b', 'shared-run-d', 'Other schedule', 'shared')).not.toEqual(second)

    const terminal = await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-a', 'shared-run-b', 'shared', 'succeeded')
    expect(terminal?.messages.map((message) => message.automationOutcome?.outcome ?? null)).toEqual([null, 'succeeded'])
    const persisted = readFileSync(path, 'utf8')
    const duplicate = await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-a', 'shared-run-b', 'shared', 'succeeded')
    const conflict = await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-a', 'shared-run-b', 'shared', 'failed', 'late_failure')
    expect(duplicate?.messages[1]?.automationOutcome).toEqual({ outcome: 'succeeded' })
    expect(conflict?.messages[1]?.automationOutcome).toEqual({ outcome: 'succeeded' })
    expect(readFileSync(path, 'utf8')).toBe(persisted)
    const restarted = await newStore(path).createAutomationChat('C:\\work\\repo', 'schedule-a', 'shared-run-c', 'Review gamma', 'shared')
    expect(restarted?.id).toBe(first?.id)
    expect(restarted?.messages.map((message) => message.prompt)).toEqual(['Review alpha', 'Review beta', 'Review gamma'])
  })

  it('recovers a missed terminal event into a durable task-scoped result without replacing an existing prompt', async () => {
    const path = storePath()
    const store = newStore(path)
    const first = await store.createAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'Original user prompt')
    const recovered = await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'new_per_run', 'failed', 'offline_replay')
    expect(recovered?.messages[0]?.prompt).toBe('Original user prompt')
    expect(recovered?.messages[0]?.automationOutcome).toEqual({ outcome: 'failed', errorCode: 'offline_replay' })
    expect(await newStore(path).createAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'Replay start event')).toEqual(recovered)
    expect(first?.messages[0]?.prompt).toBe('Original user prompt')
  })

  it('fills only a terminal-first placeholder with the exact later start prompt after restart', async () => {
    for (const mode of ['new_per_run', 'shared'] as const) {
      const path = storePath()
      const terminal = await newStore(path).completeAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', mode, 'failed', 'workflow_failed')
      expect(terminal?.messages[0]?.automationPromptPending).toBe(true)
      expect(await newStore(path).createAutomationChat('C:\\other\\repo', 'schedule-a', 'run-a', 'Wrong project', mode)).toBeNull()
      const restored = await newStore(path).createAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'Actual scheduled prompt', mode)
      expect(restored?.messages[0]?.prompt).toBe('Actual scheduled prompt')
      expect(restored?.messages[0]?.automationOutcome).toEqual({ outcome: 'failed', errorCode: 'workflow_failed' })
      expect(restored?.messages[0]?.automationPromptPending).toBeUndefined()
      expect(await newStore(path).createAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'Conflicting replay', mode)).toEqual(restored)
    }
  })

  it('creates terminal recovery chats only from an exact valid project binding', async () => {
    const store = newStore()
    expect(await store.completeAutomationChat('bad path', 'schedule-a', 'run-a', 'new_per_run', 'failed')).toBeNull()
    expect(await store.list('C:\\work\\repo')).toEqual([])
    const recovered = await store.completeAutomationChat('C:\\work\\repo', 'schedule-a', 'run-a', 'new_per_run', 'blocked', 'capacity_exhausted')
    expect(recovered?.automationScheduleId).toBe('schedule-a')
    expect(recovered?.automationRunId).toBe('run-a')
    expect(recovered?.workspacePath).toBe('C:\\work\\repo')
    expect(recovered?.messages[0]?.automationOutcome).toEqual({ outcome: 'blocked', errorCode: 'capacity_exhausted' })
  })

  it('bounds a title taken from a long prompt', () => {
    expect(titleFromPrompt('x'.repeat(200)).length).toBeLessThanOrEqual(81)
    expect(titleFromPrompt('   ')).toBe('Без названия')
  })

  it('keeps bounded Workbench presentation state per conversation', async () => {
    const store = newStore()
    const first = (await store.create('C:\\work\\repo'))!
    const second = (await store.create('C:\\work\\repo'))!

    expect(await store.getWorkbenchPresentation(first.id)).toEqual({ activeTab: 'tasks', splitRatio: 0.5, collapsed: false })
    expect(await store.saveWorkbenchPresentation(first.id, { activeTab: 'usage', splitRatio: 9, collapsed: true })).toEqual({ activeTab: 'usage', splitRatio: 0.8, collapsed: true })
    expect((await store.getWorkbenchPresentation(first.id)).activeTab).toBe('usage')
    expect((await store.getWorkbenchPresentation(second.id)).activeTab).toBe('tasks')
    expect(await store.saveWorkbenchPresentation(first.id, { activeTab: 'secret', splitRatio: -1, collapsed: false })).toEqual({ activeTab: 'tasks', splitRatio: 0.2, collapsed: false })
  })
})


describe('local Codex chat preferences', () => {
  it('retains separate providers and models when ordinary chats are reopened', async () => {
    const path = storePath()
    const store = newStore(path)
    const first = await store.create(null)
    const second = await store.create(null)
    if (!first || !second) throw new Error('chat creation failed')
    await store.saveSessionSettings(first.id, { provider: 'codex_cli', model: 'chat-a-model' })
    await store.saveSessionSettings(second.id, { provider: 'literouter', model: 'chat-b-model' })
    const reopened = newStore(path)
    expect((await reopened.open(first.id))?.session).toEqual({ provider: 'codex_cli', model: 'chat-a-model' })
    expect((await reopened.open(second.id))?.session).toEqual({ provider: 'literouter', model: 'chat-b-model' })
  })
})
