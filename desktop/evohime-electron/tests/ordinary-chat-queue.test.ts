import { createHash } from 'node:crypto'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

import type { ChatRecord } from '../src/shared/api'
import { matchesOrdinaryQueuePrompt, parseOrdinaryQueueLease } from '../src/main/ordinary-chat-queue'
import { ensurePrivateNativeChatContext } from '../src/main/native-chat-context'

const taskId='task-1',messageId='message-1',prompt='Проверь проект'
const digest=createHash('sha256').update(prompt,'utf8').digest('hex')
const chat:ChatRecord={
  id:'12345678-1234-4234-8234-123456789abc',workspacePath:'C:\\work\\project',
  createdMs:1,updatedMs:1,title:'Проверка',taskIds:[taskId],
  workbenchPresentation:{activeTab:'tasks',splitRatio:0.5,collapsed:false},
  messages:[{taskId,clientMessageId:messageId,prompt,atMs:1}]
}

describe('ordinary queue owner prompt evidence',()=>{
  it('requires exact IDs and exact frozen UTF-8 prompt digest',()=>{
    expect(matchesOrdinaryQueuePrompt(chat,taskId,messageId,digest)).toBe(true)
    expect(matchesOrdinaryQueuePrompt(chat,'different-task',messageId,digest)).toBe(false)
    expect(matchesOrdinaryQueuePrompt(chat,taskId,'different-message',digest)).toBe(false)
    expect(matchesOrdinaryQueuePrompt(chat,taskId,messageId,'unknown')).toBe(false)
    expect(matchesOrdinaryQueuePrompt({...chat,messages:[{...chat.messages[0]!,prompt:'Другая задача'}]},taskId,messageId,digest)).toBe(false)
    expect(matchesOrdinaryQueuePrompt({...chat,messages:[{...chat.messages[0]!,prompt:prompt+' '}]},taskId,messageId,digest)).toBe(false)
    expect(matchesOrdinaryQueuePrompt({...chat,messages:[...chat.messages,...chat.messages]},taskId,messageId,digest)).toBe(false)
  })
})

it('rejects altered signed followup goal, authority, permission and cross-chat IDs',()=>{
  const seed='12345678-1234-4234-8234-123456789abc',turn='12345678-1234-4234-8234-123456789abd',now=1000
  const x={authority:'signed_followup',chat_id:'local-assistant-chat-'+seed,task_id:'local-assistant-task-followup-'+seed+'-'+turn,
    client_message_id:'local-assistant-message-followup-'+seed+'-'+turn,origin_task_id:'local-assistant-task-'+seed,
    connection_id:'local-assistant-'+turn,grant_revision:1,goal:prompt,prompt_digest:digest,
    project_id:'shell-project-'+'a'.repeat(64),project_version:1,identity_digest:'b'.repeat(64),
    provider:'openai_compatible',profile_id:'openrouter',model:'test',permission_mode:'deny',isolation_mode:'SharedWorkspace',
    reasoning_effort:null,route_hint:'cloud',workspace_selection_version:null,lease:turn,lease_expires_at_ms:now+1000}
  expect(parseOrdinaryQueueLease(x,now)).toEqual(x)
  for(const changed of [{goal:prompt+' '},{permission_mode:'allow'},{authority:undefined},{origin_task_id:'other'},{client_message_id:'foreign'}])
    expect(parseOrdinaryQueueLease({...x,...changed},now)).toBeNull()
  const selected={...x,origin_task_id:'local-assistant-task-selected-'+seed,profile_id:'rout',model:'fixture/other-model'}
  expect(parseOrdinaryQueueLease(selected,now)).toEqual(selected)
  for(const changed of [{profile_id:'openrouter'},{model:'fixture/model@fastest'},{permission_mode:'allow'}])
    expect(parseOrdinaryQueueLease({...selected,...changed},now)).toBeNull()

})

it('reparses a private-chat V3 lease against the exact durable context and model',()=>{
  const root=mkdtempSync(join(tmpdir(),'evohime-private-lease-'))
  try {
    const chatId='12345678-1234-4234-8234-123456789abc'
    const context=ensurePrivateNativeChatContext(chatId,root)!
    const now=1000,lease='12345678-1234-4234-8234-123456789abd',contextDigest='b'.repeat(64)
    const native={chat_id:chatId,task_id:taskId,client_message_id:messageId,prompt_digest:digest,
      project_id:`private-ordinary-chat-${chatId}`,project_version:1,identity_digest:contextDigest,
      provider:null,profile_id:null,model:'gemini-4-carbon-medium',permission_mode:'allow',isolation_mode:'SharedWorkspace',
      reasoning_effort:'medium',route_hint:'antigravity_native',workspace_selection_version:null,lease,lease_expires_at_ms:now+1000,
      workspace_path:context,authority_context:{kind:'private_ordinary_chat',chat_id:chatId,revision:1,context_digest:contextDigest}}
    const scope={schema_version:3,task_id:taskId,chat_id:chatId,chat_revision:'a'.repeat(64),chat_sequence:1,cli_version:'1.6.7',client_message_id:messageId,
      project_id:native.project_id,project_version:1,identity_digest:contextDigest,prompt_digest:digest,intent_digest:'c'.repeat(64),
      executable_path:'C:\\Tools\\agy.exe',executable_sha256:'d'.repeat(64),executable_volume:1,executable_index:'2',
      canonical_cwd:context,cwd_volume:3,cwd_index:'4',flat_model:native.model,base_model:'gemini-4-carbon',thought_level:'medium',
      selected_effort:'medium',mapping_digest:'e'.repeat(64),native_mode:'default',authority:'ambient_windows_user',
      authority_context_kind:'private_ordinary_chat',authority_context_id:chatId,authority_context_revision:1,authority_context_digest:contextDigest}
    const digestOf=(item:unknown)=>createHash('sha256').update(JSON.stringify(item),'utf8').digest('hex')
    const x={...native,native_scope:scope,native_scope_digest:digestOf(scope),native_confirmation_id:lease}
    expect(parseOrdinaryQueueLease(x,now,root)?.authority_context_kind).toBe('private_ordinary_chat')
    expect(parseOrdinaryQueueLease({...x,workspace_path:join(root,'elsewhere')},now,root)).toBeNull()
    expect(parseOrdinaryQueueLease({...x,authority_context:{...native.authority_context,chat_id:'22345678-1234-4234-8234-123456789abc'}},now,root)).toBeNull()
    expect(parseOrdinaryQueueLease({...x,native_confirmation_id:undefined},now,root)).toBeNull()
    const wrongModel={...scope,flat_model:'gemini-4-neon-medium'}
    expect(parseOrdinaryQueueLease({...x,native_scope:wrongModel,native_scope_digest:digestOf(wrongModel)},now,root)).toBeNull()
  } finally { rmSync(root,{recursive:true,force:true}) }
})

it('requires native consent to pin exactly the pilot route, scope order, identity and model',()=>{
  const now=1000,lease='12345678-1234-4234-8234-123456789abd'
  const native={chat_id:chat.id,task_id:taskId,client_message_id:messageId,prompt_digest:digest,
    project_id:'shell-project-'+'a'.repeat(64),project_version:1,identity_digest:'b'.repeat(64),
    provider:null,profile_id:null,model:'gemini-4-carbon-medium',permission_mode:'allow',isolation_mode:'SharedWorkspace',
    reasoning_effort:'medium',route_hint:'antigravity_native',workspace_selection_version:null,lease,lease_expires_at_ms:now+1000}
  const scope={schema_version:2,task_id:native.task_id,chat_id:native.chat_id,chat_revision:'a'.repeat(64),chat_sequence:1,cli_version:'1.6.7',client_message_id:native.client_message_id,
    project_id:native.project_id,project_version:native.project_version,identity_digest:native.identity_digest,
    prompt_digest:native.prompt_digest,intent_digest:'c'.repeat(64),executable_path:'C:\\Tools\\agy.exe',
    executable_sha256:'d'.repeat(64),executable_volume:1,executable_index:'2',
    canonical_cwd:chat.workspacePath,cwd_volume:3,cwd_index:'4',
    flat_model:native.model,base_model:'gemini-4-carbon',thought_level:'medium',selected_effort:'medium',
    mapping_digest:'e'.repeat(64),native_mode:'default',authority:'ambient_windows_user'}
  const digestOf=(item:unknown)=>createHash('sha256').update(JSON.stringify(item),'utf8').digest('hex')
  const x={...native,native_scope:scope,native_scope_digest:digestOf(scope),native_confirmation_id:lease}
  expect(parseOrdinaryQueueLease(x,now)).toEqual(x)
  for(const changed of [{provider:'literouter'},{profile_id:'openrouter'},{reasoning_effort:'high'},{route_hint:'hive'},
    {permission_mode:'deny'},{native_confirmation_id:undefined},{native_confirmation_id:'invalid'},{native_scope_digest:'f'.repeat(64)},{lease_expires_at_ms:now}])
    expect(parseOrdinaryQueueLease({...x,...changed},now)).toBeNull()
  for(const changed of [{chat_id:lease},{canonical_cwd:'C:\\other'},{thought_level:'high'},{base_model:'gemini-4-neon'},{cli_version:'1.6.8'},{schema_version:1},{chat_sequence:-1}]) {
    const changedScope={...scope,...changed}
    // Path is independently attested by membership; an altered path without the
    // original digest fails here; even rehashed non-pilot mapping is rejected.
    expect(parseOrdinaryQueueLease({...x,native_scope:changedScope},now)).toBeNull()
    if(!('canonical_cwd' in changed))
      expect(parseOrdinaryQueueLease({...x,native_scope:changedScope,native_scope_digest:digestOf(changedScope)},now)).toBeNull()
  }
})
