// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'

import type { CommandOutcome, ConversationEventProjection, CoreEvent, EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { TaskTimeline, signedChatTurnState } from '../src/renderer/src/TaskTimeline'
import { createConversationProjection } from '../src/renderer/src/conversation-projection'

afterEach(() => cleanup())

it('keeps a reserved API chat read-only even after the original seed terminal event', async () => {
  const suffix = '12345678-1234-4234-8234-123456789abc'
  const chatId = 'local-assistant-chat-' + suffix
  const taskId = 'local-assistant-task-' + suffix
  const workspace = 'C:\\work\\repo'
  const calls: Array<{command: RendererCommand; payload: unknown}> = []
  const chat = {
    id: chatId, title: 'Проверка', workspacePath: workspace, createdMs: 1, updatedMs: 1,
    taskIds: [taskId], messages: [{ taskId, prompt: 'Проверь проект', atMs: 1 }],
    session: { permissionMode: 'read_only' }
  }
  const ok = <C extends RendererCommand>(value: unknown) => ({ ok: true, value }) as CommandOutcome<C>
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'chat.open') return ok(chat)
      if (command === 'chat.list') return ok([])
      if (command === 'workspace.list') return ok({ selected: workspace, permissionMode: 'full', options: [] })
      return ok({ selected: workspace, options: [] })
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true,
    pathForFile: () => '',
    setLocale: vi.fn(),
    setTheme: vi.fn()
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
  const event = (eventType: string, id: string, sequenceId: number): CoreEvent => ({
    eventType, taskId: id, sequenceId, payload: '{}'
  })
  const props = {
    connection: 'connected' as const, workspace, chatId,
    onChatTouched: () => {}, onChatOpened: () => {},
    identityName: null, chatRevision: 0
  }
  const view = render(<TaskTimeline {...props} events={[event('task.started', taskId, 1)]} />)
  await screen.findByText('Модель пока не подтверждена')
  await screen.findByText('Проверь проект')
  const access = screen.getByRole('button', { name: 'Режим доступа' })
  expect(access.textContent).toContain('Только чтение')
  expect(access.hasAttribute('disabled')).toBe(true)
  const isolation = screen.getByRole('button', { name: 'Изоляция файлов' })
  expect(isolation.textContent).toContain('Общая папка')
  expect(isolation.hasAttribute('disabled')).toBe(true)
  expect(calls.some(call => call.command === 'core.setPermissionMode' || call.command === 'provider.select' || call.command === 'core.selectModel')).toBe(false)
  const trace = (id: string, model: string, route: string | null, sequenceId: number,
    phase: 'request'|'response' = 'response', provider?: {provider_kind:string;provider_profile_id?:string}): CoreEvent =>
    ({ ...event('model.trace', id, sequenceId), payload: JSON.stringify({ModelTrace:{phase,model,route,...provider}}) })
  const legacyRequest = trace(taskId,'qwen/qwen4-35b','openai_compatible',2,'request')
  const legacyResponse = trace(taskId,'qwen/qwen4-35b','literouter',3)
  view.rerender(<TaskTimeline {...props} events={[legacyRequest,event('task.started',taskId,1)]} />)
  expect(await screen.findByText('Qwen 4 35B')).toBeTruthy()
  expect(screen.queryByText('Rout · Qwen 4 35B')).toBeNull()
  view.rerender(<TaskTimeline {...props} events={[legacyResponse,legacyRequest,event('task.started',taskId,1)]} />)
  expect(await screen.findByText('Qwen 4 35B')).toBeTruthy()
  expect(screen.queryByText(/openai_compatible ·|literouter ·|LiteRouter ·/i)).toBeNull()
  const routResponse = trace(taskId,'qwen/qwen4-35b','literouter',4,'response',{provider_kind:'openai_compatible',provider_profile_id:'rout'})
  view.rerender(<TaskTimeline {...props} events={[trace('unrelated-task','foreign/model',null,5),routResponse,legacyResponse,legacyRequest,event('task.started',taskId,1)]} />)
  expect(await screen.findByText('Rout · Qwen 4 35B')).toBeTruthy()
  expect(screen.queryByText('foreign/model')).toBeNull()
  // A new unconfirmed request and subsequent raw-route-only trace must not
  // flash the internal gateway label or drop the last confirmed vendor.
  view.rerender(<TaskTimeline {...props} events={[trace(taskId,'qwen/qwen4-35b','openai_compatible',6,'request'),routResponse,event('task.started',taskId,1)]} />)
  expect(screen.getByText('Rout · Qwen 4 35B')).toBeTruthy()
  view.rerender(<TaskTimeline {...props} events={[trace(taskId,'qwen/qwen4-35b','literouter',7),event('task.started',taskId,1)]} />)
  expect(screen.getByText('Rout · Qwen 4 35B')).toBeTruthy()
  expect(screen.queryByText(/openai_compatible ·|literouter ·|LiteRouter ·/i)).toBeNull()
  expect(screen.queryByText('Модель пока не подтверждена')).toBeNull()
  expect(screen.getByRole('button', { name: 'Режим доступа' }).hasAttribute('disabled')).toBe(true)
  view.rerender(<TaskTimeline {...props} events={[event('task.completed', 'unrelated-task', 8), event('task.started', taskId, 1)]} />)
  expect(screen.getByText('Rout · Qwen 4 35B')).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Режим доступа' }).hasAttribute('disabled')).toBe(true)
  // Actual newly confirmed provider changes are shown, not masked by the cache.
  view.rerender(<TaskTimeline {...props} events={[trace(taskId,'another/model','other-route',9,'response',{provider_kind:'openai_compatible',provider_profile_id:'groq'}),event('task.started',taskId,1)]} />)
  expect(screen.getByText('Groq · another/model')).toBeTruthy()
  expect(screen.queryByText('Rout · Qwen 4 35B')).toBeNull()
  view.rerender(<TaskTimeline {...props} events={[event('task.completed', taskId, 10), event('task.started', taskId, 1)]} />)
  await screen.findByText('Нет подтверждённой активной API-задачи')
  expect(screen.getByRole('button', { name: 'Режим доступа' }).textContent).toContain('Только чтение')
  expect(screen.getByRole('button', { name: 'Режим доступа' }).hasAttribute('disabled')).toBe(true)
  expect(screen.getByLabelText('Задача').hasAttribute('disabled')).toBe(true)
  expect(screen.queryByText('Модель пока не подтверждена')).toBeNull()
})

it('selects only the exact durable signed followup for execution, model and stop control', async () => {
  const seedSuffix='12345678-1234-4234-8234-123456789abc'
  const turnSuffix='12345678-1234-4234-8234-123456789abd'
  const chatId='local-assistant-chat-'+seedSuffix
  const seed='local-assistant-task-'+seedSuffix
  const followup='local-assistant-task-followup-'+seedSuffix+'-'+turnSuffix
  const foreign='local-assistant-task-followup-12345678-1234-4234-8234-123456789abe-'+turnSuffix
  const workspace='C:\\work\\repo'
  const calls:Array<{command:RendererCommand;payload:unknown}>=[]
  let chat={id:chatId,title:'API test',workspacePath:workspace,createdMs:1,updatedMs:1,taskIds:[seed],
    messages:[{taskId:seed,prompt:'Первая задача',atMs:1}],session:{permissionMode:'read_only'}}
  const ok=<C extends RendererCommand>(value:unknown)=>({ok:true,value}) as CommandOutcome<C>
  const api:EvoHimeApiV1={apiVersion:1,invoke:(async(command:RendererCommand,payload:unknown)=>{
    calls.push({command,payload})
    if(command==='chat.open')return ok(chat)
    if(command==='chat.list')return ok([])
    if(command==='workspace.list')return ok({selected:workspace,permissionMode:'full',options:[]})
    return ok({accepted:true})
  }) as EvoHimeApiV1['invoke'],subscribe:()=>()=>{},writeClipboardText:async()=>true,openExternal:async()=>true,pathForFile:()=>'',setLocale:vi.fn(),setTheme:vi.fn()}
  Object.defineProperty(window,'evohime',{value:Object.freeze({v1:api}),configurable:true})
  const row=(sequence:number,kind:string,taskId:string,payload:unknown):ConversationEventProjection=>({
    schemaVersion:1,conversationId:chatId,eventId:'signed-'+sequence,sequence,timestampMs:sequence,
    kind,category:'task',payload,correlationId:'',causationId:'',taskId,runId:taskId,turnId:taskId,
    clientMessageId:'',persistenceClass:kind==='model_trace'?'compactable':'durable',sensitivity:'internal'
  })
  const page=(operation:string,rows:ConversationEventProjection[]):CoreEvent=>({
    sequenceId:rows.at(-1)!.sequence,coreInstanceId:'signed-core',sessionEpoch:1,taskId:rows.at(-1)!.taskId,eventType:'conversation.event',payload:'',
    executionEvent:null,conversationEventLog:{schemaVersion:1,operation,conversationId:chatId,events:rows,oldestSequence:rows[0]!.sequence,
      newestSequence:rows.at(-1)!.sequence,hasOlder:false,hasNewer:false,earliestAvailableSequence:1,errorCode:''}
  })
  const props={connection:'connected' as const,workspace,chatId,onChatTouched:()=>{},onChatOpened:()=>{},identityName:null,chatRevision:0}
  const queued=page('history',[
    row(1,'task_started',seed,{}),
    row(2,'model_trace',seed,{phase:'response',model:'seed/model',route:'seed-route'}),
    row(3,'task_completed',seed,{}),
    row(4,'task_queued',followup,{state:'queued'})
  ])
  const view=render(<TaskTimeline {...props} events={[queued]}/>)
  await screen.findByText('API-задача ожидает запуска')
  expect(screen.getByText('Задача из очереди · текст сообщения недоступен')).toBeTruthy()
  expect(screen.queryByRole('button',{name:'Возобновить задачу из очереди'})).toBeNull()
  expect(screen.queryByRole('button',{name:'Остановить задачу'})).toBeNull()
  expect(screen.getByLabelText('Задача').hasAttribute('disabled')).toBe(true)
  expect(screen.queryByText('seed-route · seed/model')).toBeNull()
  const started=page('live',[
    row(5,'user_message_accepted',foreign,{content:'Чужой запрос'}),
    row(6,'task_started',foreign,{}),
    row(7,'model_trace',foreign,{phase:'response',model:'foreign/model',route:'foreign-route'}),
    row(8,'user_message_accepted',followup,{content:'Подписанная следующая задача'}),
    row(9,'task_started',followup,{}),
    row(10,'model_trace',followup,{phase:'response',model:'qwen/qwen4-35b',route:'literouter',provider_kind:'openai_compatible',provider_profile_id:'rout'})
  ])
  view.rerender(<TaskTimeline {...props} events={[started,queued]}/>)
  expect(await screen.findByText('Rout · Qwen 4 35B')).toBeTruthy()
  expect(screen.getByText('Первая задача')).toBeTruthy()
  expect(screen.queryByText('foreign-route · foreign/model')).toBeNull()
  expect(screen.queryByText('Чужой запрос')).toBeNull()
  expect(screen.queryByText('seed-route · seed/model')).toBeNull()
  expect(screen.getByLabelText('Задача').hasAttribute('disabled')).toBe(true)
  fireEvent.click(screen.getByRole('button',{name:'Остановить задачу'}))
  await waitFor(()=>expect(calls).toContainEqual({command:'core.stopTask',payload:{taskId:followup}}))
  const finished=page('live',[row(11,'task_completed',followup,{})])
  view.rerender(<TaskTimeline {...props} events={[finished,started,queued]}/>)
  await screen.findByText('Нет подтверждённой активной API-задачи')
  expect(screen.queryByText('Rout · Qwen 4 35B')).toBeNull()
  expect(screen.queryByRole('button',{name:'Остановить задачу'})).toBeNull()
  expect(screen.getByLabelText('Задача').hasAttribute('disabled')).toBe(true)
  expect(calls.some(call=>['core.startTask','core.setPermissionMode','provider.select','core.selectModel'].includes(call.command))).toBe(false)
  const regular='12345678-1234-4234-8234-123456789abe'
  chat={...chat,id:regular,taskIds:[],messages:[],session:{permissionMode:'full'}}
  view.rerender(<TaskTimeline {...props} chatId={regular} events={[]}/>)
  await waitFor(()=>expect(screen.getByLabelText('Задача').hasAttribute('disabled')).toBe(false))
  expect(screen.getByRole('button',{name:'Режим доступа'}).hasAttribute('disabled')).toBe(false)
})

it('recognizes selected seed only from an exact durable chat lifecycle and never the older legacy fallback',()=>{
  const suffix='12345678-1234-4234-8234-123456789abc'
  const chatId='local-assistant-chat-'+suffix
  const selected='local-assistant-task-selected-'+suffix
  const legacy='local-assistant-task-'+suffix
  const foreign='local-assistant-task-selected-12345678-1234-4234-8234-123456789abd'
  const row=(sequence:number,kind:string,taskId:string):ConversationEventProjection=>({
    schemaVersion:1,conversationId:chatId,eventId:'selected-'+sequence,sequence,timestampMs:sequence,
    kind,category:'task',payload:{},correlationId:'',causationId:'',taskId,runId:taskId,turnId:taskId,
    clientMessageId:'',persistenceClass:'durable',sensitivity:'internal'
  })
  const log={...createConversationProjection(chatId),historyEvents:[
    row(1,'task_started',foreign),row(2,'user_message_accepted',selected),row(3,'task_started',selected)]}
  expect(signedChatTurnState(chatId,log,[]).activeTaskId).toBe(selected)
  const raw:CoreEvent={sequenceId:5,taskId:legacy,eventType:'task.started',payload:'',executionEvent:null}
  const terminal={...log,historyEvents:[...log.historyEvents,row(4,'task_completed',selected)]}
  expect(signedChatTurnState(chatId,terminal,[raw])).toMatchObject({activeTaskId:null,hasTerminal:true})
  expect(signedChatTurnState(chatId,null,[{...raw,taskId:selected}]).activeTaskId).toBeNull()
})
