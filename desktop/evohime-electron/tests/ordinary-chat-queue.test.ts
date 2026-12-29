import { createHash } from 'node:crypto'
import { describe, expect, it } from 'vitest'

import type { ChatRecord } from '../src/shared/api'
import { matchesOrdinaryQueuePrompt, parseOrdinaryQueueLease } from '../src/main/ordinary-chat-queue'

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
})
