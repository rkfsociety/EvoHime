// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import userEvent from '@testing-library/user-event'
import DOMPurify from 'dompurify'
import { marked } from 'marked'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { CommandOutcome, ConversationEventProjection, CoreEvent, EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { ordinaryQueueStatuses, TaskTimeline } from '../src/renderer/src/TaskTimeline'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '../src/shared/personal-chat'

const calls: Array<{ command: string; payload: unknown }> = []
let respond: (command: RendererCommand) => unknown
let clipboardText = ''
let selectedFilePath = ''

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

function installApi(): void {
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      return respond(command)
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async (text) => {
      clipboardText = text
      return true
    },
    openExternal: async () => true,
    pathForFile: () => selectedFilePath
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
}

function event(eventType: string, payload: Record<string, unknown>, taskId = 'task-1'): CoreEvent {
  return { sequenceId: 1, taskId, eventType, payload: JSON.stringify(payload) }
}

function conversationProjection(sequence: number, eventId: string, kind: string, taskId = 'task-1', payload: unknown = {}): ConversationEventProjection {
  return {
    schemaVersion: 1,
    conversationId: 'chat-1',
    eventId,
    sequence,
    timestampMs: sequence,
    kind,
    category: 'message',
    payload,
    correlationId: '',
    causationId: '',
    taskId,
    runId: taskId,
    turnId: taskId,
    clientMessageId: '',
    persistenceClass: 'durable',
    sensitivity: 'internal'
  }
}

function conversationPage(operation: string, projected: ConversationEventProjection): CoreEvent {
  return {
    sequenceId: projected.sequence,
    coreInstanceId: 'core-a',
    sessionEpoch: 1,
    taskId: projected.taskId,
    eventType: 'conversation.event',
    payload: '',
    executionEvent: null,
    conversationEventLog: {
      schemaVersion: 1,
      operation,
      conversationId: projected.conversationId,
      events: [projected],
      oldestSequence: projected.sequence,
      newestSequence: projected.sequence,
      hasOlder: false,
      hasNewer: false,
      earliestAvailableSequence: 1,
      errorCode: ''
    }
  }
}

beforeEach(() => {
  calls.length = 0
  clipboardText = ''
  selectedFilePath = ''
  // The transcript only shows tasks of the open chat, so the store must
  // report this chat as owning them.
  const chat = {
    id: 'chat-1',
    workspacePath: 'C:\\work\\repo',
    title: 'Чат',
    createdMs: 0,
    updatedMs: 0,
    taskIds: ['task-1'],
    messages: []
  }
  respond = (command) => {
    if (command === 'chat.open' || command === 'chat.appendPrompt' || command === 'chat.create') {
      return ok(chat)
    }
    if (command === 'chat.list') return ok([])
    return ok({ selected: 'C:\\work\\repo', options: [] })
  }
  installApi()
})

afterEach(() => cleanup())

describe('task timeline', () => {
  it('uses one icon-only send action, keeps Shift+Enter as a newline and sends on Enter', async () => {
    const view = render(<TaskTimeline connection="connected" events={[]} workspace={String.raw`C:\work\repo`} chatId="chat-1" onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)
    const prompt = await screen.findByLabelText('Задача') as HTMLTextAreaElement
    const send = screen.getByRole('button', { name: 'Запустить задачу' }) as HTMLButtonElement
    expect(view.container.querySelectorAll('.composer__tool--send')).toHaveLength(1)
    expect(send.disabled).toBe(true)
    expect(send.textContent).toBe('')
    expect(send.querySelector('svg[aria-hidden="true"]')).toBeTruthy()
    await userEvent.type(prompt, 'Первая строка')
    await userEvent.keyboard('{Shift>}{Enter}{/Shift}')
    await userEvent.type(prompt, 'Вторая строка')
    expect(prompt.value).toBe('Первая строка\nВторая строка')
    expect(send.disabled).toBe(false)
    expect(calls.some(call => call.command === 'core.startTask')).toBe(false)
    await userEvent.keyboard('{Enter}')
    await waitFor(() => expect(calls.find(call => call.command === 'core.startTask')?.payload).toMatchObject({prompt:'Первая строка\nВторая строка'}))
  })

  it('keeps stop available in a personal chat even when another draft is present', async () => {
    respond = command => command === 'chat.open'
      ? ok({ id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE, createdMs: 1, updatedMs: 1, taskIds: ['task-1'], messages: [] })
      : ok({ accepted: true })
    const view = render(<TaskTimeline connection="connected" events={[event('task.started', {prompt:'Первая задача'})]} workspace={null} chatId={PERSONAL_CHAT_ID} onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)
    const stop = await screen.findByRole('button', { name: 'Остановить задачу' }) as HTMLButtonElement
    expect(stop.disabled).toBe(false)
    expect(stop.textContent).toBe('')
    expect(view.container.querySelectorAll('.composer__tool--send')).toHaveLength(1)
    const prompt = screen.getByLabelText('Задача')
    await userEvent.type(prompt, 'Черновик')
    expect(screen.getByRole('button', { name: 'Остановить задачу' })).toBe(stop)
    fireEvent.keyDown(prompt, { key: 'Enter' })
    expect(calls.some(call => call.command === 'core.startTask' || call.command === 'core.stopTask')).toBe(false)
    await userEvent.click(stop)
    await waitFor(() => expect(calls).toContainEqual({ command: 'core.stopTask', payload: { taskId: 'task-1' } }))
    expect(stop.disabled).toBe(true)
  })

  describe('native ordinary-chat FIFO', () => {
    const chatId = '12345678-1234-4234-8234-123456789abc'
    const first = '12345678-1234-4234-8234-123456789abd'
    const second = '12345678-1234-4234-8234-123456789abe'
    const client = '12345678-1234-4234-8234-123456789abf'
    const workspace = 'C:\\work\\repo'
    const row = (sequence: number, kind: string, taskId: string, payload: unknown) =>
      ({...conversationProjection(sequence, 'queue-'+sequence, kind, taskId, payload),conversationId:chatId})
    const history = (rows: ConversationEventProjection[]): CoreEvent => {
      const last = rows.at(-1)!
      const page = conversationPage('history', last)
      return {...page, conversationEventLog:{...page.conversationEventLog!, events:rows, oldestSequence:rows[0]!.sequence, newestSequence:last.sequence}}
    }
    const props = {connection:'connected' as const,workspace,chatId,onChatTouched:()=>{},onChatOpened:()=>{},identityName:null,chatRevision:0}
    const record = (messages: Array<{taskId:string;clientMessageId:string;prompt:string;atMs:number}>) => ({
      id:chatId,workspacePath:workspace,title:'Обычный чат',createdMs:0,updatedMs:0,taskIds:[first,...messages.map(message=>message.taskId)],messages
    })

    it('renders an ordinary idle project chat with both native capabilities and keeps selection local', async () => {
      const ordinaryChat = { id: chatId, workspacePath: workspace, title: 'Обычный чат', createdMs: 1,
        updatedMs: 1, taskIds: [], messages: [] }
      window.localStorage.removeItem(`evohime.chat-isolation-mode.${workspace.toLowerCase()}`)
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2'] })
        if (command === 'chat.open') return ok(ordinaryChat)
        if (command === 'chat.list') return ok([])
        return ok({ selected: workspace, permissionMode: 'full', options: [] })
      }
      render(<TaskTimeline {...props} events={[]} />)
      const executor = await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
      const nativeOption = await screen.findByRole('option', { name: 'Antigravity CLI · Carbon / Medium' })
      await waitFor(() => expect((nativeOption as HTMLOptionElement).disabled).toBe(false))
      await userEvent.selectOptions(executor, 'antigravity_cli')
      expect((executor as HTMLSelectElement).value).toBe('antigravity_cli')
      expect(calls.some(call => call.command === 'provider.select' || call.command === 'core.startTask')).toBe(false)
    })

    it('keeps stop for a selected native one-shot route if activity arrives before submission', async () => {
      const chat=record([])
      respond=command=>command==='shell.getState'
        ? ok({connection:'connected',capabilities:['ordinary_chat_turn_queue','ordinary_chat_native_owner_v2']})
        : command==='chat.open' ? ok(chat) : command==='chat.list' ? ok([]) : ok({selected:workspace,permissionMode:'full',options:[]})
      window.localStorage.removeItem(`evohime.chat-isolation-mode.${workspace.toLowerCase()}`)
      const view=render(<TaskTimeline {...props} events={[]}/>)
      const executor=await screen.findByRole('combobox',{name:'Исполнитель задачи'})
      const option=await screen.findByRole('option',{name:'Antigravity CLI · Carbon / Medium'}) as HTMLOptionElement
      await waitFor(()=>expect(option.disabled).toBe(false))
      await userEvent.selectOptions(executor,'antigravity_cli')
      view.rerender(<TaskTimeline {...props} events={[history([row(1,'user_message_accepted',first,{content:'Первая задача'}),row(2,'task_started',first,{})])]}/>)
      const stop=await screen.findByRole('button',{name:'Остановить задачу'})
      const prompt=screen.getByLabelText('Задача')
      await userEvent.type(prompt,'Черновик для нового запуска')
      expect(screen.getByRole('button',{name:'Остановить задачу'})).toBe(stop)
      expect(screen.queryByRole('button',{name:'Добавить задачу в очередь'})).toBeNull()
      expect(view.container.querySelectorAll('.composer__tool--send')).toHaveLength(1)
      fireEvent.keyDown(prompt,{key:'Enter'})
      expect(calls.some(call=>call.command==='core.startTask'||call.command==='core.stopTask')).toBe(false)
      await userEvent.click(stop)
      await waitFor(()=>expect(calls).toContainEqual({command:'core.stopTask',payload:{taskId:first}}))
    })

    it('explains the required access mode for a registered project without changing it', async () => {
      const ordinaryChat = { id: chatId, workspacePath: workspace, title: 'Обычный чат', createdMs: 1,
        updatedMs: 1, taskIds: [], messages: [] }
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2'] })
        if (command === 'chat.open') return ok(ordinaryChat)
        if (command === 'chat.list') return ok([])
        return ok({ selected: workspace, permissionMode: 'ask', options: [] })
      }
      render(<TaskTimeline {...props} events={[]} />)
      const option = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      await waitFor(() => expect(option.textContent).toContain('режим доступа «Полный»'))
      expect((option as HTMLOptionElement).disabled).toBe(true)
      expect(calls.some(call => call.command === 'core.startTask')).toBe(false)
    })

    it('enables Antigravity in a normal project-free chat without a project setup step', async () => {
      const chat = { id: chatId, workspacePath: null, title: 'Обычный чат', createdMs: 1, updatedMs: 1, taskIds: [], messages: [] }
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2', 'ordinary_chat_native_private_context_v1'] })
        if (command === 'chat.open') return ok(chat)
        if (command === 'core.startTask') return ok({ accepted: true, queued: true })
        if (command === 'chat.appendPrompt') {
          const message = calls.at(-1)!.payload as { taskId: string; clientMessageId: string; prompt: string }
          return ok({ ...chat, taskIds: [message.taskId], messages: [{ ...message, atMs: 2 }] })
        }
        if (command === 'chat.list') return ok([])
        return ok({ selected: null, permissionMode: 'full', options: [] })
      }
      render(<TaskTimeline {...props} workspace={null} chatId={chatId} events={[]} />)
      const nativeOption = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      await waitFor(() => expect((nativeOption as HTMLOptionElement).disabled).toBe(false))
      expect(nativeOption.textContent).not.toContain('зарегистрированном проекте')
      expect(calls.some(call => call.command === 'chat.create')).toBe(false)
      await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Исполнитель задачи' }), 'antigravity_cli')
      await userEvent.type(await screen.findByLabelText('Задача'), 'Проверь обычный чат')
      await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))
      await waitFor(() => expect(calls.some(call => call.command === 'core.startTask')).toBe(true))
      expect(calls.find(call => call.command === 'core.startTask')?.payload).toMatchObject({ conversationId: chatId, workspacePath: '', preferredRouteHint: 'antigravity_native' })
    })

    it('selects Antigravity before a project chat exists and creates it on the first send', async () => {
      const chat = { id: chatId, workspacePath: workspace, title: 'Обычный чат', createdMs: 1, updatedMs: 1, taskIds: [], messages: [] }
      window.localStorage.removeItem(`evohime.chat-isolation-mode.${workspace.toLowerCase()}`)
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2'] })
        if (command === 'chat.create' || command === 'chat.saveSessionSettings') return ok(chat)
        if (command === 'core.startTask') return ok({ accepted: true, queued: true, queueState: 'queued' })
        if (command === 'chat.appendPrompt') {
          const message = calls.at(-1)!.payload as { taskId: string; clientMessageId: string; prompt: string }
          return ok({ ...chat, taskIds: [message.taskId], messages: [{ ...message, atMs: 2 }] })
        }
        if (command === 'chat.list') return ok([])
        return ok({ selected: workspace, permissionMode: 'full', options: [] })
      }
      render(<TaskTimeline {...props} chatId={null} events={[]} />)
      const nativeOption = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      await waitFor(() => expect((nativeOption as HTMLOptionElement).disabled).toBe(false))
      await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Исполнитель задачи' }), 'antigravity_cli')
      expect(calls.some(call => call.command === 'chat.create' || call.command === 'core.startTask')).toBe(false)
      await userEvent.type(await screen.findByLabelText('Задача'), 'Начни проектный чат')
      await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))
      await waitFor(() => expect(calls.some(call => call.command === 'chat.appendPrompt')).toBe(true))
      expect(calls.filter(call => call.command === 'chat.create')).toEqual([{ command: 'chat.create', payload: { workspacePath: workspace } }])
      const starts = calls.filter(call => call.command === 'core.startTask')
      expect(starts).toHaveLength(1)
      expect(starts[0]?.payload).toMatchObject({
        conversationId: chatId, workspacePath: workspace, preferredRouteHint: 'antigravity_native',
        model: 'gemini-4-carbon-medium', permissionMode: 'full', isolationMode: 'shared_workspace'
      })
      expect(starts[0]?.payload).not.toHaveProperty('provider')
      expect(starts[0]?.payload).not.toHaveProperty('profileId')
      expect(calls.findIndex(call => call.command === 'chat.create')).toBeLessThan(calls.findIndex(call => call.command === 'core.startTask'))
    })

    it.each([
      { caps: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2'], mode: 'ask', reason: 'режим доступа «Полный»' },
      { caps: ['ordinary_chat_turn_queue'], mode: 'full', reason: 'Core не подтвердил native owner v2' }
    ])('keeps a new project Antigravity selection unavailable: $reason', async ({ caps, mode, reason }) => {
      respond = command => command === 'shell.getState'
        ? ok({ connection: 'connected', capabilities: caps })
        : command === 'chat.list' ? ok([]) : ok({ selected: workspace, permissionMode: mode, options: [] })
      render(<TaskTimeline {...props} chatId={null} events={[]} />)
      const option = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      await waitFor(() => expect(option.textContent).toContain(reason))
      expect((option as HTMLOptionElement).disabled).toBe(true)
      expect(calls.some(call => call.command === 'chat.create' || call.command === 'core.startTask')).toBe(false)
      // PermissionModePicker restores the existing workspace mode on mount; it must not elevate it.
      expect(calls.filter(call => call.command === 'core.setPermissionMode').every(call => (call.payload as { mode: string }).mode === mode)).toBe(true)
    })

    it('creates the ordinary project-free conversation as part of the first Antigravity send', async () => {
      const chat = { id: chatId, workspacePath: null, title: 'Обычный чат', createdMs: 1, updatedMs: 1, taskIds: [], messages: [] }
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2', 'ordinary_chat_native_private_context_v1'] })
        if (command === 'chat.create') return ok(chat)
        if (command === 'chat.saveSessionSettings') return ok(chat)
        if (command === 'core.startTask') return ok({ accepted: true, queued: true })
        if (command === 'chat.appendPrompt') {
          const message = calls.at(-1)!.payload as { taskId: string; clientMessageId: string; prompt: string }
          return ok({ ...chat, taskIds: [message.taskId], messages: [{ ...message, atMs: 2 }] })
        }
        if (command === 'chat.list') return ok([])
        return ok({ selected: null, permissionMode: 'full', options: [] })
      }
      render(<TaskTimeline {...props} workspace={null} chatId={null} events={[]} />)
      const nativeOption = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      await waitFor(() => expect((nativeOption as HTMLOptionElement).disabled).toBe(false))
      await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Исполнитель задачи' }), 'antigravity_cli')
      await userEvent.type(await screen.findByLabelText('Задача'), 'Начни обычный чат')
      await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))
      await waitFor(() => expect(calls.some(call => call.command === 'core.startTask')).toBe(true))
      expect(calls.find(call => call.command === 'chat.create')?.payload).toEqual({ workspacePath: null })
      expect(calls.find(call => call.command === 'core.startTask')?.payload).toMatchObject({
        conversationId: chatId, workspacePath: '', preferredRouteHint: 'antigravity_native', model: 'gemini-4-carbon-medium'
      })
    })

    it('keeps project-free Antigravity unavailable when Core lacks the private-context contract', async () => {
      const chat = { id: chatId, workspacePath: null, title: 'Обычный чат', createdMs: 1, updatedMs: 1, taskIds: [], messages: [] }
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2'] })
        if (command === 'chat.open') return ok(chat)
        if (command === 'chat.list') return ok([])
        return ok({ selected: null, permissionMode: 'full', options: [] })
      }
      render(<TaskTimeline {...props} workspace={null} chatId={chatId} events={[]} />)
      const nativeOption = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      expect((nativeOption as HTMLOptionElement).disabled).toBe(true)
      await waitFor(() => expect(nativeOption.textContent).toContain('Core не подтвердил приватный контекст обычного чата'))
    })

    it('does not widen the standalone permission mode for project-free native turns', async () => {
      const chat = { id: chatId, workspacePath: null, title: 'Обычный чат', createdMs: 1, updatedMs: 1, taskIds: [], messages: [] }
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2', 'ordinary_chat_native_private_context_v1'] })
        if (command === 'chat.open') return ok(chat)
        if (command === 'chat.list') return ok([])
        return ok({ selected: null, permissionMode: 'ask', options: [] })
      }
      render(<TaskTimeline {...props} workspace={null} chatId={chatId} events={[]} />)
      const nativeOption = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      expect((nativeOption as HTMLOptionElement).disabled).toBe(true)
      await waitFor(() => expect(nativeOption.textContent).toContain('режим доступа «Полный»'))
      expect(calls.some(call => call.command === 'core.setPermissionMode')).toBe(false)
    })

    it('keeps the persistent personal chat outside the registered-project native route', async () => {
      respond = command => {
        if (command === 'shell.getState') return ok({ connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2'] })
        if (command === 'chat.open') return ok({ id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE, createdMs: 1, updatedMs: 1, taskIds: [], messages: [] })
        if (command === 'chat.list') return ok([])
        return ok({ selected: workspace, options: [] })
      }
      render(<TaskTimeline {...props} workspace={null} chatId={PERSONAL_CHAT_ID} events={[]} />)
      await screen.findByRole('heading', { name: PERSONAL_CHAT_TITLE })
      const nativeOption = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })
      expect((nativeOption as HTMLOptionElement).disabled).toBe(true)
      await waitFor(() => expect(nativeOption.textContent).toContain('Откройте обычный чат, сохранённый в выбранном зарегистрированном проекте.'))
      expect(calls.some(call => call.command === 'chat.create' || call.command === 'core.startTask')).toBe(false)
    })

    it('never counts queued or paused metadata as started and preserves unavailable state', () => {
      const queued=row(1,'task_queued',second,{state:'queued'})
      const paused=row(2,'task_queue_paused',second,{state:'paused',reason_code:'restart'})
      expect(ordinaryQueueStatuses([queued,paused],new Map([[second,'dispatch_unknown']])).get(second)).toBe('confirming')
      expect(ordinaryQueueStatuses([queued],new Map([[second,'unconfirmed']])).get(second)).toBe('queued')
      expect(ordinaryQueueStatuses([queued,paused],new Map()).get(second)).toBe('paused')
      expect(ordinaryQueueStatuses([queued,paused,row(3,'task_queued',second,{state:'queued'})],new Map()).get(second)).toBe('queued')
      expect(ordinaryQueueStatuses([queued,row(2,'user_message_accepted',second,{content:'turn'})],new Map()).has(second)).toBe(false)
      expect(ordinaryQueueStatuses([queued,row(2,'task_failed',second,{state:'queue_dispatch_unavailable'})],new Map()).get(second)).toBe('unavailable')
      expect(ordinaryQueueStatuses([row(1,'task_queued',second,{state:'unknown'})],new Map()).size).toBe(0)
    })

    it('queues a second prompt only after durable receipt and keeps stop on the predecessor', async () => {
      let release: ((value:unknown)=>void) | undefined
      const chat=record([])
      respond=command=>{
        if(command==='shell.getState') return ok({connection:'connected',capabilities:['ordinary_chat_turn_queue']})
        if(command==='chat.open') return ok(chat)
        if(command==='core.startTask') return new Promise(resolve=>{release=resolve})
        if(command==='chat.appendPrompt') {
          const message=calls.at(-1)!.payload as {taskId:string;clientMessageId:string;prompt:string}
          return ok(record([{...message,atMs:3}]))
        }
        return ok({accepted:true})
      }
      const events=[history([row(1,'user_message_accepted',first,{content:'Первая задача'}),row(2,'task_started',first,{})])]
      const view=render(<TaskTimeline {...props} events={events}/>)
      const stop=await screen.findByRole('button',{name:'Остановить задачу'})
      expect(view.container.querySelectorAll('.composer__tool--send')).toHaveLength(1)
      expect(screen.queryByRole('button',{name:'Добавить задачу в очередь'})).toBeNull()
      const prompt=screen.getByLabelText('Задача') as HTMLTextAreaElement
      await userEvent.type(prompt,'Вторая задача')
      const queue=await screen.findByRole('button',{name:'Добавить задачу в очередь'}) as HTMLButtonElement
      expect(queue).toBe(stop)
      expect(queue.disabled).toBe(false)
      expect(queue.textContent).toBe('')
      expect(screen.queryByRole('button',{name:'Остановить задачу'})).toBeNull()
      expect(view.container.querySelectorAll('.composer__tool--send')).toHaveLength(1)
      await userEvent.click(queue)
      await waitFor(()=>expect(release).toBeDefined())
      const queued=calls.find(call=>call.command==='core.startTask')!.payload as {taskId:string;clientMessageId:string;prompt:string;conversationId:string}
      expect(queued).toMatchObject({conversationId:chatId,prompt:'Вторая задача'})
      expect(queued.taskId).not.toBe(first)
      expect(calls.some(call=>call.command==='chat.appendPrompt')).toBe(false)
      await act(async()=>release?.(ok({accepted:true,queued:true,queueState:'queued'})))
      await waitFor(()=>expect(calls).toContainEqual({command:'chat.appendPrompt',payload:{chatId,taskId:queued.taskId,clientMessageId:queued.clientMessageId,prompt:'Вторая задача'}}))
      expect(await screen.findAllByText('В очереди')).not.toHaveLength(0)
      await waitFor(()=>expect(prompt.value).toBe(''))
      const updatedStop=await screen.findByRole('button',{name:'Остановить задачу'}) as HTMLButtonElement
      expect(updatedStop).toBe(stop)
      expect(view.container.querySelectorAll('.composer__tool--send')).toHaveLength(1)
      await userEvent.click(updatedStop)
      expect(calls).toContainEqual({command:'core.stopTask',payload:{taskId:first}})
      expect(updatedStop.disabled).toBe(true)
    })

    it('treats an idle initial goal as queued until Core confirms actual execution', async () => {
      let release: ((value:unknown)=>void) | undefined
      respond=command=>{
        if(command==='shell.getState') return ok({connection:'connected',capabilities:['ordinary_chat_turn_queue']})
        if(command==='chat.open') return ok(record([]))
        if(command==='core.startTask') return new Promise(resolve=>{release=resolve})
        if(command==='chat.appendPrompt') {
          const message=calls.at(-1)!.payload as {taskId:string;clientMessageId:string;prompt:string}
          return ok(record([{...message,atMs:3}]))
        }
        return ok({accepted:true})
      }
      render(<TaskTimeline {...props} events={[]}/>)
      await userEvent.type(await screen.findByLabelText('Задача'),'/goal Проверить проект')
      await userEvent.click(screen.getByRole('button',{name:'Запустить задачу'}))
      await waitFor(()=>expect(release).toBeDefined())
      const goal=calls.find(call=>call.command==='core.createGoal')?.payload as {goalId:string}
      expect(calls.find(call=>call.command==='core.startTask')?.payload).toMatchObject({conversationId:chatId,goalId:goal.goalId,prompt:'Проверить проект'})
      expect(screen.queryByRole('button',{name:'Остановить задачу'})).toBeNull()
      await act(async()=>release?.(ok({accepted:true,queued:true,queueState:'queued'})))
      expect(await screen.findAllByText('В очереди')).not.toHaveLength(0)
      expect(screen.queryByRole('button',{name:'Остановить задачу'})).toBeNull()
    })

    it('restores a paused turn with an explicit native same-ID resume without resending the stored preview', async () => {
      const chat=record([{taskId:second,clientMessageId:client,prompt:'Продолжить эту задачу',atMs:3}])
      respond=command=>{
        if(command==='shell.getState') return ok({connection:'connected',capabilities:['ordinary_chat_turn_queue']})
        if(command==='chat.open'||command==='chat.appendPrompt') return ok(chat)
        if(command==='chat.resumeQueuedTurn') return ok({accepted:true})
        return ok({accepted:true})
      }
      const events=[history([row(1,'task_queued',second,{state:'queued'}),row(2,'task_queue_paused',second,{state:'paused',reason_code:'restart'})])]
      render(<TaskTimeline {...props} events={events}/>)
      const resume=await screen.findByRole('button',{name:'Возобновить задачу из очереди'})
      expect(screen.queryByRole('button',{name:'Остановить задачу'})).toBeNull()
      expect(calls.some(call=>call.command==='core.startTask')).toBe(false)
      await userEvent.click(resume)
      await waitFor(()=>expect(calls).toContainEqual({command:'chat.resumeQueuedTurn',payload:{chatId,taskId:second}}))
      expect(calls.some(call=>call.command==='core.startTask')).toBe(false)
      expect(calls.some(call=>call.command==='chat.appendPrompt')).toBe(false)
    })

    it('can resume a durable queue row after the native receipt arrived before local preview persistence', async()=>{
      const chat=record([])
      respond=command=>command==='shell.getState'?ok({connection:'connected',capabilities:['ordinary_chat_turn_queue']}):command==='chat.open'?ok(chat):ok({accepted:true})
      render(<TaskTimeline {...props} events={[history([row(1,'task_queued',second,{state:'queued'}),row(2,'task_queue_paused',second,{state:'paused',reason_code:'restart'})])]}/>)
      const resume=await screen.findByRole('button',{name:'Возобновить задачу из очереди'})
      expect(screen.getByText('Задача из очереди · текст сообщения недоступен')).toBeTruthy()
      await userEvent.click(resume)
      await waitFor(()=>expect(calls).toContainEqual({command:'chat.resumeQueuedTurn',payload:{chatId,taskId:second}}))
      expect(calls.some(call=>call.command==='core.startTask')).toBe(false)
    })

    it('keeps the existing stop-only controls on older Core and disallows goal/attachment escalation in a busy queue', async()=>{
      const chat=record([])
      let capability=false
      respond=command=>command==='shell.getState'?ok({connection:'connected',capabilities:capability?['ordinary_chat_turn_queue']:[]}):command==='chat.open'?ok(chat):ok({accepted:true})
      const events=[history([row(1,'user_message_accepted',first,{content:'Первая задача'}),row(2,'task_started',first,{})])]
      const result=render(<TaskTimeline {...props} events={events}/>)
      const oldStop=await screen.findByRole('button',{name:'Остановить задачу'})
      await userEvent.type(screen.getByLabelText('Задача'),'Черновик без поддержки очереди')
      expect(screen.getByRole('button',{name:'Остановить задачу'})).toBe(oldStop)
      expect(screen.queryByRole('button',{name:'Добавить задачу в очередь'})).toBeNull()
      result.unmount();capability=true
      const view=render(<TaskTimeline {...props} events={events}/>)
      const stop=await screen.findByRole('button',{name:'Остановить задачу'})
      await waitFor(()=>expect(screen.getByRole('button',{name:'Прикрепить файлы'}).hasAttribute('disabled')).toBe(true))
      expect(screen.getByRole('button',{name:'Режим цели'}).hasAttribute('disabled')).toBe(true)
      const prompt=screen.getByLabelText('Задача')
      await userEvent.type(prompt,'/goal обойти очередь')
      expect(screen.getByRole('button',{name:'Остановить задачу'})).toBe(stop)
      expect(screen.queryByRole('button',{name:'Добавить задачу в очередь'})).toBeNull()
      expect(view.container.querySelectorAll('.composer__tool--send')).toHaveLength(1)
      fireEvent.keyDown(prompt,{key:'Enter'})
      expect(calls.some(call=>call.command==='core.createGoal'||call.command==='core.startTask'||call.command==='core.stopTask')).toBe(false)
    })
  })

  it('restores maximum effort and project isolation after remount', async () => {
    const props = {
      connection: 'connected' as const, events: [], workspace: 'C:\\work\\repo',
      chatId: null, onChatTouched: () => {}, onChatOpened: () => {},
      identityName: null, chatRevision: 0
    }
    const original = window.localStorage.getItem('evohime.chat-thinking-level')
    const key = 'evohime.chat-isolation-mode.c:\\work\\repo'
    const originalIsolation = window.localStorage.getItem(key)
    try {
      const first = render(<TaskTimeline {...props} />)
      await userEvent.click(screen.getByRole('button', {name:'Усилие размышления'}))
      await userEvent.click(screen.getByRole('option', {name:'Максимальный'}))
      await userEvent.click(screen.getByRole('button', {name:'Изоляция файлов'}))
      await userEvent.click(screen.getByRole('menuitemradio', {name:/Изолированный worktree/}))
      first.unmount()
      const restarted = render(<TaskTimeline {...props} />)
      expect(screen.getByRole('button', {name:'Усилие размышления'}).textContent).toContain('Максимальный')
      expect(screen.getByRole('button', {name:'Изоляция файлов'}).textContent).toContain('Изолированный worktree')
      restarted.rerender(<TaskTimeline {...props} workspace="C:\work\other" />)
      expect(screen.getByRole('button', {name:'Изоляция файлов'}).textContent).toContain('Общая папка')
    } finally {
      if (original === null) window.localStorage.removeItem('evohime.chat-thinking-level')
      else window.localStorage.setItem('evohime.chat-thinking-level', original)
      if (originalIsolation === null) window.localStorage.removeItem(key)
      else window.localStorage.setItem(key, originalIsolation)
    }
  })

  it('shows only completed task narration in collapsed progress, preserving final and user actions', async () => {
    const chat = {
      id: 'chat-1', workspacePath: 'C:\\work\\repo', title: 'Чат', createdMs: 1, updatedMs: 2,
      taskIds: ['task-1', 'task-2'],
      messages: [
        { taskId: 'task-1', prompt: 'Первый вопрос', atMs: 1 },
        { taskId: 'task-2', prompt: 'Второй вопрос', atMs: 2 }
      ]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    const events = [
      { ...event('agent.message.delta', { content: 'Следующий ответ.' }, 'task-2'), sequenceId: 6 },
      { ...event('task.completed', { final_message: 'Готовый результат.' }), sequenceId: 5 },
      { ...event('agent.message.delta', { content: 'Второй этап.' }), sequenceId: 4 },
      { ...event('tool.output', { tool_name: 'read', output: 'ok' }), sequenceId: 3 },
      { ...event('tool.started', { tool_name: 'read' }), sequenceId: 2 },
      { ...event('agent.message.delta', { content: 'Первый этап.' }), sequenceId: 1 }
    ]
    render(<TaskTimeline connection="connected" events={events} workspace={chat.workspacePath} chatId="chat-1"
      onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)
    const first = await screen.findByText('Первый этап.')
    const second = await screen.findByText('Второй этап.')
    const final = await screen.findByText('Готовый результат.')
    expect(screen.queryByText('Следующий ответ.')).toBeNull()
    expect(document.querySelectorAll('.chat-work-progress')).toHaveLength(1)
    const work = first.closest('details') as HTMLDetailsElement
    expect(work.open).toBe(false)
    expect(second.closest('details')).toBe(work)
    expect(final.closest('details')).toBeNull()
    await userEvent.click(work.querySelector('summary')!)
    expect(work.open).toBe(true)
    expect(first.closest('li')?.querySelector('.message__copy')).toBeTruthy()
    expect(screen.getByText('Первый вопрос').closest('li')?.classList.contains('message--compact-fragment')).toBe(false)
  })

  it('does not render live narration and re-renders only the new final answer Markdown', async () => {
    const chat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: 1,
      updatedMs: 1,
      taskIds: ['task-1', 'task-2'],
      messages: [
        { taskId: 'task-1', prompt: 'Старый вопрос', atMs: 1 },
        { taskId: 'task-2', prompt: 'Текущий вопрос', atMs: 2 }
      ]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    const initialEvents = [
      event('agent.message.delta', { content: 'Текущий ответ.' }, 'task-2'),
      event('task.completed', { final_message: 'Старый ответ.' }, 'task-1')
    ]
    const parse = vi.spyOn(marked, 'parse')
    const sanitize = vi.spyOn(DOMPurify, 'sanitize')
    const view = render(
      <TaskTimeline
        connection="connected"
        events={initialEvents}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(screen.getByText('Старый ответ.')).toBeTruthy())
    parse.mockClear()
    sanitize.mockClear()

    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[
          event('agent.message.delta', { content: ' продолжение.' }, 'task-2'),
          ...initialEvents
        ]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(screen.queryByText('Текущий ответ. продолжение.')).toBeNull()
    expect(document.querySelector('.chat-work-progress')).toBeNull()
    expect(parse).not.toHaveBeenCalled()
    expect(sanitize).not.toHaveBeenCalled()

    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[
          { ...event('task.completed', { final_message: 'Текущий ответ. продолжение.' }, 'task-2'), sequenceId: 4 },
          { ...event('agent.message.delta', { content: ' продолжение.' }, 'task-2'), sequenceId: 3 },
          ...initialEvents
        ]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )
    expect(await screen.findByText('Текущий ответ. продолжение.')).toBeTruthy()
    expect(screen.getAllByText('Текущий ответ. продолжение.')).toHaveLength(1)
    expect(parse).toHaveBeenCalledTimes(1)
    expect(sanitize).toHaveBeenCalledTimes(1)
    parse.mockRestore()
    sanitize.mockRestore()
  })

  it('projects the complete streamed answer before limiting rendered items', async () => {
    const chat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: 1,
      updatedMs: 1,
      taskIds: ['task-1', 'task-2'],
      messages: [
        { taskId: 'task-1', prompt: 'Первый вопрос', atMs: 1 },
        { taskId: 'task-2', prompt: 'Второй вопрос', atMs: 2 }
      ]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    const fullAnswer = Array.from({ length: 100 }, (_, index) => String(index).padStart(2, '0') + 'аб').join('')
    const firstAnswer = Array.from({ length: 100 }, (_, index) => ({
      ...event('agent.message.delta', { content: String(index).padStart(2, '0') + 'аб' }, 'task-1'),
      sequenceId: index + 1
    }))
    render(
      <TaskTimeline
        connection="connected"
        events={[
          { ...event('task.completed', { final_message: 'Второй ответ' }, 'task-2'), sequenceId: 102 },
          { ...event('task.completed', { final_message: fullAnswer }, 'task-1'), sequenceId: 101 },
          ...firstAnswer.slice().reverse()
        ]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(screen.getByText(fullAnswer)).toBeTruthy())
    expect(screen.getByText('Второй ответ')).toBeTruthy()
  })

  it('ignores unrelated conversations and deduplicates chat pages across rerenders', async () => {
    const page = {
      conversationId: 'chat-1',
      schemaVersion: 1,
      errorCode: '',
      oldestSequence: 1,
      earliestAvailableSequence: 1,
      events: [{
        schemaVersion: 1,
        conversationId: 'chat-1',
        eventId: 'event-1',
        sequence: 1,
        timestampMs: 1,
        kind: 'task_started',
        category: 'message',
        payload: { content: 'Привет' },
        correlationId: '',
        causationId: '',
        taskId: 'task-1',
        runId: 'task-1',
        turnId: 'task-1',
        clientMessageId: '',
        persistenceClass: 'durable',
        sensitivity: 'internal'
      }]
    }
    const unrelated = {
      conversationId: 'chat-2',
      schemaVersion: 1,
      errorCode: '',
      oldestSequence: 1,
      earliestAvailableSequence: 1,
      events: [{
        schemaVersion: 1,
        conversationId: 'chat-2',
        eventId: 'foreign-1',
        sequence: 1,
        timestampMs: 1,
        kind: 'task_started',
        category: 'message',
        payload: { content: 'другой чат' },
        correlationId: '',
        causationId: '',
        taskId: 'task-9',
        runId: 'task-9',
        turnId: 'task-9',
        clientMessageId: '',
        persistenceClass: 'durable',
        sensitivity: 'internal'
      }]
    }
    const initial = [
      { sequenceId: 1, taskId: 'task-9', eventType: 'task.started', payload: '{}', conversationEventLog: unrelated },
      { sequenceId: 2, taskId: 'task-1', eventType: 'task.started', payload: '{}', conversationEventLog: page, coreInstanceId: 'core-a', sessionEpoch: 1 }
    ]
    const { rerender } = render(
      <TaskTimeline
        connection="connected"
        events={initial}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(calls.filter((call) => call.command === 'core.subscribeConversationEvents')).toHaveLength(1))
    const countBefore = calls.filter((call) => call.command === 'core.subscribeConversationEvents').length
    rerender(
      <TaskTimeline
        connection="connected"
        events={[
          { sequenceId: 1, taskId: 'task-9', eventType: 'task.started', payload: '{}', conversationEventLog: unrelated },
          { sequenceId: 2, taskId: 'task-1', eventType: 'task.started', payload: '{}', conversationEventLog: page, coreInstanceId: 'core-a', sessionEpoch: 1 },
          { sequenceId: 3, taskId: 'task-1', eventType: 'task.completed', payload: '{}' }
        ]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(calls.filter((call) => call.command === 'core.subscribeConversationEvents')).toHaveLength(countBefore)
  })

  it('resubscribes from the current conversation cursor after reconnecting', async () => {
    const history = conversationPage('history', conversationProjection(4, 'event-4', 'task_progress'))
    const view = render(
      <TaskTimeline
        connection="connected"
        events={[history]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(calls.filter((call) => call.command === 'core.subscribeConversationEvents')).toHaveLength(1))
    view.rerender(
      <TaskTimeline
        connection="disconnected"
        events={[history]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )
    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[history]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(calls.filter((call) => call.command === 'core.subscribeConversationEvents')).toHaveLength(2))
    expect(calls.filter((call) => call.command === 'core.subscribeConversationEvents').at(-1)).toMatchObject({
      command: 'core.subscribeConversationEvents',
      payload: { conversationId: 'chat-1', afterSequence: 4 }
    })
  })

  it('loads older conversation history automatically when scrolled to the top', async () => {
    const history = conversationPage('history', conversationProjection(4, 'event-4', 'task_progress'))
    const normalResponse = respond
    let resolveOpen!: (value: unknown) => void
    const open = new Promise(resolve => { resolveOpen = resolve })
    respond = command => command === 'chat.open' ? open : normalResponse(command)
    render(
      <TaskTimeline
        connection="connected"
        events={[history]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    const skeleton = document.querySelector('.chat--loading .chat__scroll') as HTMLDivElement
    expect(skeleton).not.toBeNull()
    fireEvent.scroll(skeleton)
    expect(calls).not.toContainEqual({
      command: 'core.getConversationEvents',
      payload: { conversationId: 'chat-1', beforeSequence: 4, limit: 200 }
    })
    resolveOpen(normalResponse('chat.open'))

    const scroll = await waitFor(() => {
      const element = document.querySelector('.chat:not(.chat--loading) .chat__scroll')
      expect(element).not.toBeNull()
      return element as HTMLDivElement
    })
    scroll.scrollTop = 0
    fireEvent.scroll(scroll)

    await waitFor(() => expect(calls).toContainEqual({
      command: 'core.getConversationEvents',
      payload: { conversationId: 'chat-1', beforeSequence: 4, limit: 200 }
    }))
    expect(screen.queryByText('Загрузить более старую историю')).toBeNull()
  })

  it('does not release another chat’s pending older page when an obsolete request finishes', async () => {
    const record = (id: string) => ({
      id, title:id, workspacePath:'C:\\work\\repo',createdMs:0,updatedMs:0,taskIds:[id],messages:[]
    })
    let selected=record('chat-1')
    const resolves: Array<(value: unknown) => void> = []
    respond=command=>{
      if (command==='chat.open') return ok(selected)
      if (command==='core.getConversationEvents' && (calls.at(-1)?.payload as {beforeSequence?:number})?.beforeSequence) {
        return new Promise(resolve=>resolves.push(resolve))
      }
      return ok([])
    }
    const page=(id:string)=>conversationPage('history',{...conversationProjection(4,'event-'+id,'task_progress',id),conversationId:id})
    const props={connection:'connected' as const,workspace:selected.workspacePath,onChatTouched:()=>{},onChatOpened:()=>{},identityName:null,chatRevision:0}
    const view=render(<TaskTimeline {...props} chatId="chat-1" events={[page('chat-1')]}/>)
    const liveScroll=async()=>await waitFor(()=>{
      const node=view.container.querySelector('.chat:not(.chat--loading) .chat__scroll') as HTMLDivElement
      expect(node).not.toBeNull()
      return node
    })
    const olderCalls=(id:string)=>calls.filter(call=>call.command==='core.getConversationEvents' &&
      (call.payload as {conversationId?:string;beforeSequence?:number})?.conversationId===id &&
      (call.payload as {beforeSequence?:number})?.beforeSequence===4)
    fireEvent.scroll(await liveScroll())
    await waitFor(()=>expect(olderCalls('chat-1')).toHaveLength(1))
    selected=record('chat-2')
    view.rerender(<TaskTimeline {...props} chatId="chat-2" events={[page('chat-2')]}/>)
    const nextScroll=await liveScroll()
    fireEvent.scroll(nextScroll)
    await waitFor(()=>expect(olderCalls('chat-2')).toHaveLength(1))
    // Let the obsolete request's finally callback run before another scroll.
    await act(async()=>{resolves[0]!(ok([]))})
    fireEvent.scroll(nextScroll)
    expect(olderCalls('chat-2')).toHaveLength(1)
    await act(async()=>{resolves[1]!(ok([]))})
    fireEvent.scroll(nextScroll)
    await waitFor(()=>expect(olderCalls('chat-2')).toHaveLength(2))
    await act(async()=>{resolves[2]!(ok([]))})
  })

  it('moves the rendered timeline window when the user reads older messages', async () => {
    const atMs = 1
    const chat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: atMs,
      updatedMs: atMs,
      taskIds: Array.from({ length: 120 }, (_, index) => `task-${index + 1}`),
      messages: Array.from({ length: 120 }, (_, index) => ({
        taskId: `task-${index + 1}`,
        prompt: `Вопрос ${index + 1}`,
        atMs: atMs + index
      }))
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(screen.getByText('Вопрос 120')).toBeTruthy())
    expect(screen.queryByText('Вопрос 1')).toBeNull()

    const scroll = document.querySelector('.chat__scroll') as HTMLDivElement
    Object.defineProperty(scroll, 'clientHeight', { configurable: true, value: 400 })
    Object.defineProperty(scroll, 'scrollHeight', { configurable: true, value: 9_000 })
    scroll.scrollTop = 0
    fireEvent.scroll(scroll)

    await waitFor(() => expect(screen.getByText('Вопрос 1')).toBeTruthy())
    expect(screen.queryByText('Вопрос 120')).toBeNull()
  })

  it('navigates to loaded user turns outside the rendered window without loading extra history', async () => {
    const chat = {
      id: 'chat-1', workspacePath: 'C:\\work\\repo', title: 'Чат', createdMs: 1, updatedMs: 1,
      taskIds: Array.from({ length: 120 }, (_, index) => `task-${index + 1}`),
      messages: Array.from({ length: 120 }, (_, index) => ({
        taskId: `task-${index + 1}`, prompt: `Запрос ${index + 1}`, atMs: index + 1
      }))
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    const props = { connection: 'connected' as const, workspace: chat.workspacePath, chatId: chat.id,
      onChatTouched: () => {}, onChatOpened: () => {}, identityName: null, chatRevision: 0 }
    const view = render(<TaskTimeline {...props} events={[]} />)
    const first = await screen.findByRole('button', { name: '1. Запрос 1' })
    const last = screen.getByRole('button', { name: '120. Запрос 120' })
    expect(screen.queryByText('Запрос 1')).toBeNull()
    // The marker strip has native keyboard focus and chronologically moves focus.
    first.focus()
    fireEvent.keyDown(first, { key: 'ArrowDown' })
    expect(document.activeElement).toBe(screen.getByRole('button', { name: '2. Запрос 2' }))
    const fetchesBefore = calls.filter((call) => call.command === 'core.getConversationEvents').length
    await userEvent.click(first)
    await waitFor(() => expect(screen.getByText('Запрос 1')).toBeTruthy())
    expect(document.querySelectorAll('.chat__stream > .message').length).toBeLessThanOrEqual(80)
    expect(screen.queryByText('Запрос 120')).toBeNull()
    expect(calls.filter((call) => call.command === 'core.getConversationEvents')).toHaveLength(fetchesBefore)
    const scroll = document.querySelector('.chat__scroll') as HTMLDivElement
    Object.defineProperty(scroll, 'clientHeight', { configurable: true, value: 400 })
    Object.defineProperty(scroll, 'scrollHeight', { configurable: true, value: 9000 })
    // Programmatic scrolling must not run the estimated-window handler again.
    fireEvent.scroll(scroll)
    const readingPosition = scroll.scrollTop
    view.rerender(<TaskTimeline {...props} events={[event('agent.message.delta', { content: 'Новый ответ' }, 'task-120')]} />)
    await waitFor(() => expect(screen.getByText('Запрос 1')).toBeTruthy())
    expect(scroll.scrollTop).toBe(readingPosition)
    await userEvent.click(last)
    await waitFor(() => expect(screen.getByText('Запрос 120')).toBeTruthy())
    expect(screen.queryByText('Запрос 1')).toBeNull()
  })

  it('marks only loaded user messages and uses existing pagination for earlier history', async () => {
    const history = conversationPage('history', conversationProjection(4, 'user-4', 'user_message_accepted', 'task-1', { content: 'Загруженный запрос' }))
    const live = conversationPage('live', conversationProjection(5, 'reply-5', 'assistant_message_delta', 'task-1', { content: 'Ответ агента' }))
    render(<TaskTimeline connection="connected" events={[history, live]} workspace="C:\work\repo" chatId="chat-1"
      onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)
    await screen.findByRole('button', { name: '1. Загруженный запрос' })
    expect(document.querySelectorAll('[data-history-marker]')).toHaveLength(1)
    expect(screen.queryByRole('button', { name: /Ответ агента/ })).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Загрузить предыдущие сообщения' }))
    expect(calls).toContainEqual({
      command: 'core.getConversationEvents',
      payload: { conversationId: 'chat-1', beforeSequence: 4, limit: 200 }
    })
  })

  it('replaces navigation markers on switching chats', async () => {
    const chat = (id: string, prompt: string) => ({
      id, title: id, workspacePath: 'C:\\work\\repo', createdMs: 1, updatedMs: 1,
      taskIds: [id], messages: [{ taskId: id, prompt, atMs: 1 }]
    })
    let selected = chat('chat-1', 'Первый чат')
    respond = (command) => command === 'chat.open' ? ok(selected) : ok([])
    const props = { connection: 'connected' as const, workspace: selected.workspacePath,
      onChatTouched: () => {}, onChatOpened: () => {}, identityName: null, chatRevision: 0, events: [] }
    const view = render(<TaskTimeline {...props} chatId="chat-1" />)
    await screen.findByRole('button', { name: '1. Первый чат' })
    selected = chat('chat-2', 'Второй чат')
    view.rerender(<TaskTimeline {...props} chatId="chat-2" />)
    await screen.findByRole('button', { name: '1. Второй чат' })
    expect(screen.queryByRole('button', { name: '1. Первый чат' })).toBeNull()
  })

  it('keeps the reading position when a live conversation event arrives', async () => {
    const chat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: 1,
      updatedMs: 1,
      taskIds: ['task-1'],
      messages: [{ taskId: 'task-1', prompt: 'Старый вопрос', atMs: 1 }]
    }
    const initial = conversationPage('history', conversationProjection(1, 'event-1', 'task_progress'))
    const live = conversationPage('live', conversationProjection(2, 'event-2', 'assistant_message_finalized', 'task-1', { content: 'Новый ответ' }))
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    const view = render(
      <TaskTimeline
        connection="connected"
        events={[initial]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    const scroll = await waitFor(() => {
      const element = document.querySelector('.chat:not(.chat--loading) .chat__scroll')
      expect(element).not.toBeNull()
      return element as HTMLDivElement
    })
    Object.defineProperty(scroll, 'clientHeight', { configurable: true, value: 400 })
    Object.defineProperty(scroll, 'scrollHeight', { configurable: true, value: 9_000 })
    scroll.scrollTop = 2_000
    fireEvent.scroll(scroll)
    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[initial, live]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(screen.getByText('Новый ответ')).toBeTruthy())
    expect(scroll.scrollTop).toBe(2_000)
  })

  it('keeps the composer usable without a project', async () => {
    const view = render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace={null}
        chatId={null}
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )
    expect(screen.getByLabelText('Задача').hasAttribute('disabled')).toBe(false)
    expect(screen.getByRole('button', { name: 'Прикрепить файлы' }).hasAttribute('disabled')).toBe(true)

    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId={null}
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(screen.getByLabelText('Задача').hasAttribute('disabled')).toBe(false)
    expect(screen.getByRole('button', { name: 'Прикрепить файлы' }).hasAttribute('disabled')).toBe(false)
  })

  it('starts a standalone dialogue with an empty workspace path', async () => {
    const opened: string[] = []
    render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace={null}
        chatId={null}
        onChatTouched={() => {}}
        onChatOpened={(id) => opened.push(id)}
        identityName={null}
        chatRevision={0}
      />
    )

    await userEvent.type(await screen.findByLabelText('Задача'), 'Поговори со мной')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))

    await waitFor(() => expect(opened).toEqual(['chat-1']))
    expect(calls.find((call) => call.command === 'chat.create')?.payload).toEqual({ workspacePath: null })
    expect(calls.find((call) => call.command === 'core.startTask')?.payload).toMatchObject({ workspacePath: '' })
  })

  it('grows the composer with multiline text and shrinks after clearing', async () => {
    render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId={null}
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    const textarea = await screen.findByLabelText('Задача') as HTMLTextAreaElement
    Object.defineProperty(textarea, 'scrollHeight', { configurable: true, value: 96 })
    await userEvent.type(textarea, 'строка 1\\nстрока 2')
    expect(textarea.style.height).toBe('96px')
    expect(textarea.style.overflowY).toBe('hidden')

    Object.defineProperty(textarea, 'scrollHeight', { configurable: true, value: 24 })
    await userEvent.clear(textarea)
    expect(textarea.style.height).toBe('24px')
  })

  it('creates the chat from the first prompt instead of demanding one', async () => {
    const opened: string[] = []
    render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId={null}
        onChatTouched={() => {}}
        onChatOpened={(id) => opened.push(id)}
        identityName="rkfsociety"
        chatRevision={0}
      />
    )

    await userEvent.type(await screen.findByLabelText('Задача'), 'Изучи проект')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))

    await waitFor(() => expect(opened).toEqual(['chat-1']))
    expect(calls.find((call) => call.command === 'chat.create')?.payload).toEqual({
      workspacePath: 'C:\\work\\repo'
    })
    // The task still goes to Core, now bound to the chat that was just made.
    expect(calls.find((call) => call.command === 'core.startTask')).toBeTruthy()
    expect(calls.find((call) => call.command === 'chat.appendPrompt')?.payload).toMatchObject({
      chatId: 'chat-1',
      prompt: 'Изучи проект'
    })
  })

  it('greets by name on the home screen and offers a first task', async () => {
    render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId={null}
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName="rkfsociety"
        chatRevision={0}
      />
    )

    expect(await screen.findByText('Чем займёмся, rkfsociety?')).toBeTruthy()

    await userEvent.click(screen.getByRole('button', { name: /Изучи проект и расскажи/ }))

    expect((screen.getByLabelText('Задача') as HTMLTextAreaElement).value).toMatch(/Изучи проект/)
  })

  it('offers project delegation only for authoritative accepted personal turns', async () => {
    const chat = {id:PERSONAL_CHAT_ID,workspacePath:null,title:PERSONAL_CHAT_TITLE,createdMs:1,updatedMs:1,
      taskIds:['personal-task'],messages:[{taskId:'personal-task',clientMessageId:'accepted-message',prompt:'Личное сообщение',atMs:1}]}
    respond = command => command === 'chat.open' ? ok(chat) : ok([])
    const props = {connection:'connected' as const,workspace:null,chatId:PERSONAL_CHAT_ID,onChatTouched:()=>{},onChatOpened:()=>{},identityName:null,chatRevision:0}
    const view=render(<TaskTimeline {...props} events={[]} />)
    await screen.findByText('Личное сообщение')
    expect(screen.queryByRole('button',{name:'Передать в проект'})).toBeNull()
    const accepted=conversationPage('history',{...conversationProjection(1,'accepted','user_message_accepted','personal-task',{content:'Личное сообщение'}),conversationId:PERSONAL_CHAT_ID,clientMessageId:'accepted-message'})
    view.rerender(<TaskTimeline {...props} events={[accepted]} />)
    await screen.findByRole('button',{name:'Передать в проект'})
    expect(screen.queryByRole('button',{name:'Передать ответ в проект'})).toBeNull()
    const finalized=conversationPage('live',{...conversationProjection(2,'final','assistant_message_finalized','personal-task',{content:'Изучи структуру проекта'}),conversationId:PERSONAL_CHAT_ID})
    const completed=conversationPage('live',{...conversationProjection(3,'completed','task_completed','personal-task',{}),conversationId:PERSONAL_CHAT_ID})
    // App supplies its newest-first Core event window. A finalized message
    // alone does not establish a successful terminal task.
    view.rerender(<TaskTimeline {...props} events={[finalized,accepted]} />)
    await screen.findByText('Изучи структуру проекта')
    expect(screen.queryByRole('button',{name:'Передать ответ в проект'})).toBeNull()
    view.rerender(<TaskTimeline {...props} events={[completed,finalized,accepted]} />)
    await screen.findByRole('button',{name:'Передать ответ в проект'})
    expect(screen.getAllByRole('button',{name:'Передать ответ в проект'})).toHaveLength(1)
    expect(calls.some(call=>call.command==='workspace.personalDelegation')).toBe(false)
    view.rerender(<TaskTimeline {...props} chatId="chat-1" events={[completed,finalized,accepted]} />)
    await waitFor(()=>expect(screen.queryByRole('button',{name:'Передать в проект'})).toBeNull())
    expect(screen.queryByRole('button',{name:'Передать ответ в проект'})).toBeNull()
  })

  it.each(['partial','budget_exhausted','future_status'])('does not offer an answer action for %s', async terminalStatus => {
    const chat={id:PERSONAL_CHAT_ID,workspacePath:null,title:PERSONAL_CHAT_TITLE,createdMs:1,updatedMs:1,
      taskIds:['personal-task'],messages:[{taskId:'personal-task',clientMessageId:'accepted-message',prompt:'Личное сообщение',atMs:1}]}
    respond=command=>command==='chat.open'?ok(chat):ok([])
    const accepted=conversationPage('history',{...conversationProjection(1,'accepted','user_message_accepted','personal-task',{content:'Личное сообщение'}),conversationId:PERSONAL_CHAT_ID,clientMessageId:'accepted-message'})
    const finalized=conversationPage('live',{...conversationProjection(2,'final','assistant_message_finalized','personal-task',{content:'Работа не завершена'}),conversationId:PERSONAL_CHAT_ID})
    const completed=conversationPage('live',{...conversationProjection(3,'completed','task_completed','personal-task',{terminal_status:terminalStatus}),conversationId:PERSONAL_CHAT_ID})
    render(<TaskTimeline connection="connected" workspace={null} chatId={PERSONAL_CHAT_ID} onChatTouched={()=>{}} onChatOpened={()=>{}} identityName={null} chatRevision={0} events={[completed,finalized,accepted]} />)
    await screen.findByRole('button',{name:'Передать в проект'})
    expect(screen.queryByRole('button',{name:'Передать ответ в проект'})).toBeNull()
    if (terminalStatus === 'partial' || terminalStatus === 'budget_exhausted') {
      const result = await screen.findByText('Работа не завершена')
      expect(result.closest('.message--error')).toBeNull()
      const note = screen.getByText(terminalStatus === 'partial' ? 'Частичный результат' : 'Бюджет исчерпан')
      expect(note.classList.contains('message__note--pending')).toBe(true)
    }
  })

  it('distinguishes an empty personal chat from an ordinary standalone chat', async () => {
    const chat = { id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE,
      createdMs: 1, updatedMs: 1, taskIds: [], messages: [] }
    respond = command => command === 'chat.open' ? ok(chat) : ok([])
    const props = { connection: 'connected' as const, events: [], workspace: null,
      onChatTouched: () => {}, onChatOpened: () => {}, identityName: 'rkfsociety', chatRevision: 0 }
    const { rerender } = render(<TaskTimeline {...props} chatId={PERSONAL_CHAT_ID} />)
    expect(await screen.findByRole('heading', { name: PERSONAL_CHAT_TITLE })).toBeTruthy()
    expect(screen.getByText('Здесь можно общаться с Евой без проекта. История беседы сохраняется.')).toBeTruthy()
    expect(screen.getByPlaceholderText('Напиши Еве…')).toBeTruthy()
    expect(screen.queryByText('Чем займёмся, rkfsociety?')).toBeNull()
    expect(calls.some(call => call.command === 'core.startTask')).toBe(false)
    rerender(<TaskTimeline {...props} chatId={null} />)
    expect(await screen.findByText('Чем займёмся, rkfsociety?')).toBeTruthy()
    expect(screen.getByPlaceholderText('Опиши задачу для агента или /goal <цель>…')).toBeTruthy()
  })

  it('shows message time and copies the message through the preload bridge', async () => {
    const atMs = new Date('2026-08-14T13:26:00.000Z').getTime()
    const chat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: atMs,
      updatedMs: atMs,
      taskIds: ['task-1'],
      messages: [{ taskId: 'task-1', prompt: 'Покажи время', atMs }]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(await screen.findByText('Покажи время')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Скопировать сообщение' })).toBeTruthy()
    expect(screen.getByText(/\d{2}:\d{2}/)).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Скопировать сообщение' }))
    await waitFor(() => expect(clipboardText).toBe('Покажи время'))
    expect(screen.getByRole('button', { name: 'Сообщение скопировано' })).toBeTruthy()
  })

  it('clears the delayed copy-state reset when the message unmounts', async () => {
    const setTimeoutSpy = vi.spyOn(window, 'setTimeout')
    const clearTimeoutSpy = vi.spyOn(window, 'clearTimeout')
    const chat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: 1,
      updatedMs: 1,
      taskIds: ['task-1'],
      messages: [{ taskId: 'task-1', prompt: 'Покажи время', atMs: 1 }]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    render(
      <TaskTimeline
        events={[]}
        workspace="C:\work\repo"
        connection="connected"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Скопировать сообщение' }))
    await waitFor(() => expect(setTimeoutSpy.mock.calls.some(([, delay]) => delay === 1400)).toBe(true))
    const copyTimeouts = setTimeoutSpy.mock.results.filter((_, index) => setTimeoutSpy.mock.calls[index]?.[1] === 1400)
    const copyTimeout = copyTimeouts.at(-1)?.value

    cleanup()

    expect(clearTimeoutSpy).toHaveBeenCalledWith(copyTimeout)
  })

  it('clears the previous conversation when another chat is selected', async () => {
    const firstChat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Первый чат',
      createdMs: 1,
      updatedMs: 1,
      taskIds: ['task-1'],
      messages: [{ taskId: 'task-1', prompt: 'Старый вопрос', atMs: 1 }]
    }
    const secondChat = {
      ...firstChat,
      id: 'chat-2',
      title: 'Второй чат',
      taskIds: [],
      messages: []
    }
    respond = (command) => {
      if (command !== 'chat.open') return ok([])
      return ok(firstChat)
    }
    const view = render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(await screen.findByText('Старый вопрос')).toBeTruthy()

    respond = (command) => command === 'chat.open' ? ok(secondChat) : ok([])
    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId="chat-2"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(screen.queryByText('Старый вопрос')).toBeNull())
    expect(screen.queryByText('Чем займёмся?')).toBeNull()
    expect(await screen.findByText('Загрузка истории…')).toBeTruthy()
  })

  it('keeps each next prompt after the previous agent response', async () => {
    const firstAtMs = new Date('2026-08-14T13:20:00.000Z').getTime()
    const secondAtMs = new Date('2026-08-14T13:21:00.000Z').getTime()
    const chat = {
      id: 'chat-1',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: firstAtMs,
      updatedMs: secondAtMs,
      taskIds: ['task-1', 'task-2'],
      messages: [
        { taskId: 'task-1', prompt: 'Первый вопрос', atMs: firstAtMs },
        { taskId: 'task-2', prompt: 'Второй вопрос', atMs: secondAtMs }
      ]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    render(
      <TaskTimeline
        connection="connected"
        events={[
          { ...event('task.completed', { final_message: 'Ответ на второй вопрос' }, 'task-2'), sequenceId: 2 },
          event('task.completed', { final_message: 'Ответ на первый вопрос' }, 'task-1')
        ]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await waitFor(() => expect(screen.getByText('Первый вопрос')).toBeTruthy())
    const items = screen.getAllByRole('listitem')
    const text = items.map((item) => item.textContent ?? '')
    expect(text.findIndex((item) => item.includes('Первый вопрос'))).toBeLessThan(
      text.findIndex((item) => item.includes('Ответ на первый вопрос'))
    )
    expect(text.findIndex((item) => item.includes('Ответ на первый вопрос'))).toBeLessThan(
      text.findIndex((item) => item.includes('Второй вопрос'))
    )
    expect(text.findIndex((item) => item.includes('Второй вопрос'))).toBeLessThan(
      text.findIndex((item) => item.includes('Ответ на второй вопрос'))
    )
  })

  it('starts a task only through the typed bridge', async () => {
    render(<TaskTimeline connection="connected" events={[]} workspace={String.raw`C:\work\repo`} chatId="chat-1" onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)
    await userEvent.type(await screen.findByLabelText('Задача'), 'Проверь тесты')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))

    await waitFor(() => expect(calls.some((call) => call.command === 'core.startTask')).toBe(true))
    expect(calls.find((call) => call.command === 'core.startTask')?.payload).toMatchObject({
      prompt: 'Проверь тесты',
      workspacePath: 'C:\\work\\repo'
    })
  })

  it('attaches files pasted into the composer and preserves ordinary text paste', async () => {
    selectedFilePath = 'C:\\work\\repo\\docs\\pasted.md'
    render(<TaskTimeline connection="connected" events={[]} workspace={String.raw`C:\work\repo`} chatId="chat-1" onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)

    const prompt = await screen.findByLabelText('Задача')
    const file = new File(['pasted'], 'pasted.md', { type: 'text/markdown' })
    const filePaste = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(filePaste, 'clipboardData', { value: { files: [file] } })
    expect(fireEvent(prompt, filePaste)).toBe(false)

    expect(await screen.findByText('pasted.md')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Запустить задачу' }).hasAttribute('disabled')).toBe(false)
    await userEvent.type(prompt, 'Изучи файл')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))

    await waitFor(() => expect(calls.some((call) => call.command === 'core.startTask')).toBe(true))
    expect((calls.find((call) => call.command === 'core.startTask')?.payload as { prompt: string }).prompt).toContain('docs/pasted.md')
    expect(calls.some((call) => call.command === 'workspace.stageAttachments')).toBe(false)

    const plainPasteEvent = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(plainPasteEvent, 'clipboardData', { value: { files: [] } })
    const plainPaste = fireEvent(prompt, plainPasteEvent)
    expect(plainPaste).toBe(true)
  })

  it('stages a file from outside the project under uploads before starting the task', async () => {
    selectedFilePath = 'D:\\Downloads\\outside.pdf'
    const fallback = respond
    respond = (command) => command === 'workspace.stageAttachments'
      ? ok({
          attachments: [{ name: 'outside.pdf', relativePath: 'uploads/composer/upload-1/outside.pdf', sizeBytes: 7 }],
          rejected: []
        })
      : fallback(command)
    render(<TaskTimeline connection="connected" events={[]} workspace={String.raw`C:\work\repo`} chatId="chat-1" onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)

    const prompt = await screen.findByLabelText('Задача')
    const file = new File(['outside'], 'outside.pdf', { type: 'application/pdf' })
    const paste = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(paste, 'clipboardData', { value: { files: [file] } })
    expect(fireEvent(prompt, paste)).toBe(false)

    expect(await screen.findByText('outside.pdf')).toBeTruthy()
    const staged = calls.find((call) => call.command === 'workspace.stageAttachments')
    expect(staged?.payload).toMatchObject({ workspacePath: 'C:\\work\\repo' })
    const upload = (staged?.payload as { files: { name: string; data: Uint8Array }[] }).files[0]
    expect(upload?.name).toBe('outside.pdf')
    expect(upload?.data).toBeInstanceOf(Uint8Array)

    await userEvent.type(prompt, 'Изучи документ')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))

    await waitFor(() => expect(calls.some((call) => call.command === 'core.startTask')).toBe(true))
    const startPayload = calls.find((call) => call.command === 'core.startTask')?.payload as { prompt: string }
    expect(startPayload.prompt).toContain('uploads/composer/upload-1/outside.pdf')
    expect(calls.some((call) => call.command === 'workspace.readAttachmentPreview')).toBe(false)
  })

  it('makes composer actions affect the next task instead of leaving them decorative', async () => {
    selectedFilePath = 'C:\\work\\repo\\docs\\brief.md'
    const view = render(<TaskTimeline connection="connected" events={[]} workspace="C:\work\repo" chatId="chat-1" onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Режим доступа' }))
    expect(screen.getByRole('menu', { name: 'Режим доступа агента' })).toBeTruthy()
    await userEvent.click(screen.getByRole('menuitemradio', { name: /Только чтение/ }))
    await waitFor(() => expect(calls.some((call) => call.command === 'core.setPermissionMode')).toBe(true))

    const file = new File(['brief'], 'brief.md', { type: 'text/markdown' })
    const input = view.container.querySelector('input[type="file"]')
    expect(input).toBeTruthy()
    Object.defineProperty(input, 'files', { configurable: true, value: [file] })
    fireEvent.change(input as HTMLInputElement)
    expect(await screen.findByText('brief.md')).toBeTruthy()

    await userEvent.click(screen.getByRole('button', { name: 'Веб-поиск' }))
    expect(screen.getByRole('button', { name: 'Веб-поиск' }).getAttribute('aria-pressed')).toBe('true')
    await userEvent.type(await screen.findByLabelText('Задача'), 'Сделай сводку')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))

    await waitFor(() => expect(calls.some((call) => call.command === 'core.startTask')).toBe(true))
    expect(calls.find((call) => call.command === 'core.startTask')?.payload).toMatchObject({
      prompt: expect.stringContaining('docs/brief.md'),
      workspacePath: 'C:\\work\\repo'
    })
    expect((calls.find((call) => call.command === 'core.startTask')?.payload as { prompt: string }).prompt).toContain('веб-поиск')
  })

  it('offers stop while Core is still accepting the task', async () => {
    let resolveStart: (() => void) | undefined
    const startPending = new Promise<void>((resolve) => { resolveStart = resolve })
    const fallback = respond
    respond = (command) => command === 'core.startTask' ? startPending.then(() => ok({ accepted: true })) : fallback(command)

    render(<TaskTimeline connection="connected" events={[]} workspace="C:\work\repo" chatId="chat-1" onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)
    await userEvent.type(await screen.findByLabelText('Задача'), 'Останови запуск')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))

    const stop = await screen.findByRole('button', { name: 'Остановить задачу' })
    expect(stop.hasAttribute('disabled')).toBe(false)
    await userEvent.click(stop)
    await waitFor(() => expect(calls.filter((call) => call.command === 'core.stopTask')).toHaveLength(1))

    resolveStart?.()
    await waitFor(() => expect(calls.filter((call) => call.command === 'core.stopTask')).toHaveLength(2))
  })

  it('recovers the stop control from a running Core event after renderer state is lost', async () => {
    render(
      <TaskTimeline
        connection="connected"
        events={[event('task.started', { prompt: 'Продолжи работу' }, 'task-1')]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    const stop = await screen.findByRole('button', { name: 'Остановить задачу' })
    expect(stop.hasAttribute('disabled')).toBe(false)
    await userEvent.click(stop)
    await waitFor(() => expect(calls.filter(call => call.command === 'core.stopTask')).toEqual([{
      command: 'core.stopTask',
      payload: { taskId: 'task-1' }
    }]))
  })

  it('renders only one startup disclosure when optimistic and legacy persisted prompts overlap', async () => {
    let persistedTaskId = ''
    const chat = () => ({
      id: 'chat-1', workspacePath: 'C:\\work\\repo', title: 'Чат', createdMs: 1, updatedMs: 1,
      taskIds: persistedTaskId ? [persistedTaskId] : [],
      messages: persistedTaskId ? [{ taskId: persistedTaskId, prompt: 'Проверь запуск', atMs: 1 }] : []
    })
    respond = (command) => {
      if (command === 'chat.appendPrompt') {
        persistedTaskId = (calls.find(call => call.command === 'core.startTask')?.payload as { taskId: string }).taskId
        return ok(chat())
      }
      return command === 'chat.open' ? ok(chat()) : ok([])
    }
    const props = { connection: 'connected' as const, workspace: 'C:\\work\\repo', chatId: 'chat-1', onChatTouched: () => {}, onChatOpened: () => {}, identityName: null, chatRevision: 0 }
    const view = render(<TaskTimeline {...props} events={[]} />)
    await userEvent.type(await screen.findByLabelText('Задача'), 'Проверь запуск')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))
    await waitFor(() => expect(persistedTaskId).not.toBe(''))
    const started = { ...event('task.started', {}, persistedTaskId), sequenceId: 1 }
    view.rerender(<TaskTimeline {...props} events={[started]} />)
    await waitFor(() => expect(document.querySelectorAll('.message--user')).toHaveLength(1))
    expect(document.querySelectorAll('.composer__eva-stage .activity__summary')).toHaveLength(1)
    expect(document.querySelector('.chat__stream .execution-details')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Ход выполнения' }))
    expect(document.querySelectorAll('.composer__eva-stage .execution-details')).toHaveLength(1)
    expect(screen.queryByRole('status', { name: 'Агент формирует ответ' })).toBeNull()

    view.rerender(<TaskTimeline {...props} events={[{ ...event('tool.started', { tool_name: 'read' }, persistedTaskId), sequenceId: 2 }, started]} />)
    expect(document.querySelectorAll('.message--user')).toHaveLength(1)
    expect(document.querySelectorAll('.activity__summary')).toHaveLength(1)
    expect(document.querySelector('.message--user .execution-details')).toBeNull()
  })

  it('shows the unfinished tool beside Eva above the composer and preserves stop', async () => {
    const view = render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await userEvent.type(await screen.findByLabelText('Задача'), 'Проверь тесты')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))
    await waitFor(() => expect(calls.some((call) => call.command === 'core.startTask')).toBe(true))

    const taskId = (calls.find((call) => call.command === 'core.startTask')?.payload as { taskId: string }).taskId
    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[event('tool.started', { tool_name: 'read' }, taskId)]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(screen.queryByText('Модель работает')).toBeNull()
    const summary = screen.getByRole('button', { name: /1 действие · читаю файл/ })
    expect(summary.closest('.composer__eva-stage')).toBeTruthy()
    const stage = document.querySelector('.composer__eva-stage')!
    expect(stage.nextElementSibling?.classList.contains('composer__inner')).toBe(true)
    expect(stage.querySelector('.eva-companion')).toBeTruthy()
    expect(document.querySelector('.chat__stream .activity')).toBeNull()
    await userEvent.click(summary)
    expect(document.querySelector('.composer__eva-stage .activity__journal-content')).toBeTruthy()
    expect(document.querySelector('[role="dialog"]')).toBeNull()
    expect(document.querySelector('.message--user .execution-details')).toBeNull()
    expect(screen.queryByText(/Выполняю:/)).toBeNull()
    expect(screen.queryByRole('status', { name: 'Агент формирует ответ' })).toBeNull()

    // Между завершением инструмента и следующим шагом сводная строка не прыгает,
    // подпись «Последнее: ...» не показывается, а индикатор трёх точек не моргает.
    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[
          event('tool.output', { tool_name: 'read', output: 'ok' }, taskId),
          event('tool.started', { tool_name: 'read' }, taskId)
        ]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(screen.getByRole('button', { name: /1 действие · читаю файл/ })).toBeTruthy()
    expect(screen.queryByText(/Последнее:/)).toBeNull()
    expect(screen.queryByText('Выполняю: Читаю файл')).toBeNull()
    expect(screen.queryByRole('status', { name: 'Агент формирует ответ' })).toBeNull()

    expect(screen.queryByText('Остановить', { selector: 'button' })).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Остановить задачу' }))
    await waitFor(() => expect(calls.filter(call => call.command === 'core.stopTask')).toEqual([{
      command: 'core.stopTask',
      payload: { taskId }
    }]))
  })

  it('shows only the Eva journal during work, and one collapsed narration block before the final answer', async () => {
    const view = render(
      <TaskTimeline
        connection="connected"
        events={[]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    await userEvent.type(await screen.findByLabelText('Задача'), 'Продолжи проверку')
    await userEvent.click(screen.getByRole('button', { name: 'Запустить задачу' }))
    await waitFor(() => expect(calls.some((call) => call.command === 'core.startTask')).toBe(true))

    const taskId = (calls.find((call) => call.command === 'core.startTask')?.payload as { taskId: string }).taskId
    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[event('agent.message.delta', { content: 'Проверяю результаты…' }, taskId)]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(screen.queryByRole('status', { name: 'Агент формирует ответ' })).toBeNull()
    expect(screen.getByRole('button', { name: 'Ход выполнения' }).closest('.composer__eva-stage')).toBeTruthy()
    expect(screen.queryByText('Ход работы')).toBeNull()
    expect(screen.queryByText('Проверяю результаты…')).toBeNull()

    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[
          { ...event('task.completed', { final_message: 'Проверка завершена.' }, taskId), sequenceId: 4 },
          { ...event('agent.message.delta', { content: 'Проверка завершена.' }, taskId), sequenceId: 3 },
          { ...event('tool.output', { tool_name: 'read', output: 'ok' }, taskId), sequenceId: 2 },
          event('agent.message.delta', { content: 'Проверяю результаты…' }, taskId)
        ]}
        workspace="C:\work\repo"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )
    const workSummary = await screen.findByText('Ход работы')
    const work = workSummary.closest('details') as HTMLDetailsElement
    expect(work.open).toBe(false)
    expect(document.querySelectorAll('.chat-work-progress')).toHaveLength(1)
    const skip = screen.queryByRole('button', { name: 'Показать полностью' })
    if (skip) await userEvent.click(skip)
    const final = await screen.findByText('Проверка завершена.')
    expect(screen.getAllByText('Проверка завершена.')).toHaveLength(1)
    expect(final.closest('details')).toBeNull()
    expect(work.closest('li')?.nextElementSibling).toBe(final.closest('li'))
    await userEvent.click(workSummary)
    expect(work.open).toBe(true)
    expect((await screen.findByText('Проверяю результаты…')).closest('details')).toBe(work)
  })

  it('keeps narration hidden while waiting for CI and restores it on the final result', async () => {
    const chat = {
      id: 'chat-1', workspacePath: 'C:\\work\\repo', title: 'Чат', createdMs: 1, updatedMs: 1,
      taskIds: ['task-1'], messages: [{ taskId: 'task-1', prompt: 'Проверь CI', atMs: 1 }]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    const props = { connection: 'connected' as const, workspace: chat.workspacePath, chatId: chat.id,
      onChatTouched: () => {}, onChatOpened: () => {}, identityName: null, chatRevision: 0 }
    const waiting = [
      { ...event('task.completed', { final_message: 'Ожидаем завершения проверок.', terminal_status: 'waiting_for_ci' }), sequenceId: 3 },
      { ...event('tool.output', { tool_name: 'read', output: 'ok' }), sequenceId: 2 },
      event('agent.message.delta', { content: 'Проверяю CI.' })
    ]
    const view = render(<TaskTimeline {...props} events={waiting} />)
    expect(await screen.findByText('Ожидание CI')).toBeTruthy()
    expect(screen.queryByText('Ход работы')).toBeNull()
    expect(screen.queryByText('Проверяю CI.')).toBeNull()

    view.rerender(<TaskTimeline {...props} events={[
      { ...event('task.completed', { final_message: 'Все проверки прошли.', terminal_status: 'success' }), sequenceId: 4 },
      ...waiting
    ]} />)
    const final = await screen.findByText('Все проверки прошли.')
    const work = (await screen.findByText('Проверяю CI.')).closest('details') as HTMLDetailsElement
    expect(work.open).toBe(false)
    expect(document.querySelectorAll('.chat-work-progress')).toHaveLength(1)
    expect(work.closest('li')?.nextElementSibling).toBe(final.closest('li'))
    expect(screen.queryByText('Ожидание CI')).toBeNull()
  })

  it('retains a single collapsed narration for a completed legacy task without final text', async () => {
    const chat = {
      id: 'chat-1', workspacePath: 'C:\\work\\repo', title: 'Чат', createdMs: 1, updatedMs: 1,
      taskIds: ['task-1'], messages: [{ taskId: 'task-1', prompt: 'Проверь', atMs: 1 }]
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])
    render(<TaskTimeline connection="connected" workspace={chat.workspacePath} chatId={chat.id}
      events={[
        { ...event('task.completed', { terminal_status: 'success' }), sequenceId: 2 },
        event('agent.message.delta', { content: 'Сохранённое сообщение.' })
      ]} onChatTouched={() => {}} onChatOpened={() => {}} identityName={null} chatRevision={0} />)
    const work = (await screen.findByText('Сохранённое сообщение.')).closest('details') as HTMLDetailsElement
    expect(work.open).toBe(false)
    expect(document.querySelectorAll('.chat-work-progress')).toHaveLength(1)
  })

  it('renders streamed output and terminal recovery state', async () => {
    render(
      <TaskTimeline
        workspace="C:\work\repo"
        connection="connected"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
        events={[
          event('task.started', { prompt: 'Проверь' }),
          event('agent.message.delta', { content: 'Проверка выполнена' }),
          event('task.failed', {
            error_code: 'provider_unavailable',
            source: 'provider',
            operation: 'task.execute'
          })
        ]}
      />
    )

    // Служебные события не попадают в ленту, а ошибка объясняется понятной
    // причиной и в сообщении задачи, и в баннере восстановления.
    expect(await screen.findByText('Проверка выполнена')).toBeTruthy()
    expect(screen.getAllByText('Провайдер временно недоступен. Повтори позже или выбери другой маршрут модели.')).toHaveLength(2)
    expect(screen.getByRole('status', { name: 'Состояние восстановления: FAILED' })).toBeTruthy()
    expect(screen.queryByText('task.started')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Остановить' })).toBeNull()
  })

  it('shows approval details and forwards the decision', async () => {
    let resolvedApprovalId = ''
    render(
      <TaskTimeline
        workspace="C:\work\repo"
        connection="connected"
        chatId="chat-1"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
        events={[event('approval.required', {
          approval_id: 'approval-1',
          tool_name: 'write',
          permission: 'FilesystemWrite',
          scope: 'src/app.ts',
          preview: { kind: 'file_write', summary: 'Записать файл (42 байт)', path: 'src/app.ts' }
        })]}
        resolvedApprovalIds={[]}
        onApprovalResolved={(id) => { resolvedApprovalId = id }}
      />
    )

    expect(await screen.findByText('Нужно разрешение: write')).toBeTruthy()
    expect(screen.getByText('Записать файл (42 байт)')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Разрешить' }))
    await waitFor(() => expect(calls.filter(call => call.command === 'core.resolveApproval')).toEqual([{
      command: 'core.resolveApproval',
      payload: {
        approvalId: 'approval-1',
        granted: true,
        idempotencyKey: 'approval:approval-1:grant',
        cancel: false
      }
    }]))
    await waitFor(() => expect(resolvedApprovalId).toBe('approval-1'))
  })

  it('shows each reasoning message between collapsed action groups', async () => {
    const chat = {
      id: 'chat-thought',
      workspacePath: 'C:\\work\\repo',
      title: 'Чат',
      createdMs: 1,
      updatedMs: 1,
      taskIds: ['task-thought'],
      messages: [{ taskId: 'task-thought', prompt: 'Проверь проект', atMs: 1 }]
    }
    const page = {
      sequenceId: 10,
      taskId: '',
      eventType: 'conversation.event_log',
      payload: '',
      conversationEventLog: {
        conversationId: 'chat-thought',
        mode: 'history' as const,
        latestSequence: 5,
        events: [
          conversationProjection(1, 'e-1', 'user_message_accepted', 'task-thought', { content: 'Проверь проект' }),
          conversationProjection(2, 'e-2', 'assistant_message_delta', 'task-thought', { content: 'Начну с изучения папки проекта.' }),
          conversationProjection(3, 'e-3', 'tool_started', 'task-thought', { tool_name: 'glob' }),
          conversationProjection(4, 'e-4', 'tool_output', 'task-thought', { tool_name: 'glob', output: 'README.md' }),
          conversationProjection(5, 'e-5', 'assistant_message_delta', 'task-thought', { content: 'Теперь проверю детали.' }),
          conversationProjection(6, 'e-6', 'tool_started', 'task-thought', { tool_name: 'read' }),
          conversationProjection(7, 'e-7', 'tool_output', 'task-thought', { tool_name: 'read', output: 'содержимое файла' }),
          conversationProjection(8, 'e-8', 'task_completed', 'task-thought', { final_message: 'Готово, всё в порядке.' })
        ].map((event) => ({ ...event, conversationId: 'chat-thought' })),
        hasMoreBefore: false,
        nextBeforeSequence: 0,
        replayGap: null,
        errorCode: '',
        errorMessage: ''
      }
    }
    respond = (command) => command === 'chat.open' ? ok(chat) : ok([])

    render(
      <TaskTimeline
        connection="connected"
        events={[page]}
        workspace="C:\work\repo"
        chatId="chat-thought"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    expect(await screen.findByText('Готово, всё в порядке.')).toBeTruthy()
    expect(screen.getByText('Начну с изучения папки проекта.')).toBeTruthy()
    expect(screen.getByText('Теперь проверю детали.')).toBeTruthy()
    const entries = [...document.querySelectorAll('.chat__stream > li')]
    expect(entries.map((entry) => {
      if (entry.classList.contains('message--user')) return 'user'
      if (entry.classList.contains('message--activity')) return 'actions'
      return 'assistant'
    })).toEqual(['user', 'assistant', 'assistant'])
    const work = screen.getByText('Начну с изучения папки проекта.').closest('details') as HTMLDetailsElement
    expect(work.open).toBe(false)
    expect(screen.getByText('Теперь проверю детали.').closest('details')).toBe(work)
    expect(screen.getByText('Готово, всё в порядке.').closest('details')).toBeNull()
    const actionGroups = [...document.querySelectorAll('.composer__eva-stage .activity__summary')]
    expect(actionGroups).toHaveLength(1)
    expect(actionGroups[0]?.getAttribute('aria-expanded')).toBe('false')
    expect(document.querySelector('.chat__stream .activity')).toBeNull()
    expect(document.querySelector('.execution-details')).toBeNull()
    await userEvent.click(actionGroups[0]!)
    expect(document.querySelectorAll('.composer__eva-stage .activity__call')).toHaveLength(2)
    const execution = document.querySelector('.composer__eva-stage .execution-details--embedded')
    expect(execution).toBeTruthy()
    expect(document.querySelectorAll('.execution-details')).toHaveLength(1)
    expect(execution?.textContent).not.toContain('содержимое файла')
    expect(execution?.textContent).not.toContain('README.md')
    expect(execution?.querySelector('summary')).toBeNull()
    expect(document.querySelector('.composer__status')).toBeNull()
  })

  it('keeps chat hydration separate from Home and ignores a late previous chat with active tasks', async () => {
    const chat = (id: string, prompt: string) => ({
      id, title: id, workspacePath: 'C:\\work\\repo', createdMs: 1, updatedMs: 1,
      taskIds: [id], messages: [{ taskId: id, prompt, atMs: 1 }]
    })
    let resolveSecond: ((value: unknown) => void) | undefined
    let response: unknown = ok(chat('chat-1','Первый текущий запрос'))
    respond=(command)=>command==='chat.open' ? response : ok([])
    const props={connection:'connected' as const, workspace:'C:\\work\\repo',
      onChatTouched:()=>{},onChatOpened:()=>{},identityName:null,chatRevision:0,
      events:[event('task.started',{},'chat-1'),event('task.started',{},'chat-3')]}
    const view=render(<TaskTimeline {...props} chatId="chat-1"/>)
    await screen.findByText('Первый текущий запрос')
    response=new Promise(resolve=>{resolveSecond=resolve})
    view.rerender(<TaskTimeline {...props} chatId="chat-2"/>)
    expect(screen.queryByText('Первый текущий запрос')).toBeNull()
    expect(screen.queryByText('Чем займёмся?')).toBeNull()
    expect(view.container.querySelector('.chat--loading')).toBeTruthy()
    response=ok(chat('chat-3','Последний выбранный запрос'))
    view.rerender(<TaskTimeline {...props} chatId="chat-3"/>)
    await screen.findByText('Последний выбранный запрос')
    resolveSecond?.(ok(chat('chat-2','Запоздалый запрос')))
    await waitFor(()=>expect(screen.queryByText('Запоздалый запрос')).toBeNull())
    expect(screen.queryByText('Чем займёмся?')).toBeNull()
    expect(screen.getByText('Последний выбранный запрос')).toBeTruthy()
  })

  it('restores a draft only in its original chat after switching', async () => {
    const record = (id: string) => ({id, title:id, workspacePath:'C:\\work\\repo',createdMs:0,updatedMs:0,taskIds:[],messages:[]})
    let selected=record('chat-1')
    respond=command=>command==='chat.open' ? ok(selected) : ok([])
    const props={connection:'connected' as const,events:[],workspace:selected.workspacePath,onChatTouched:()=>{},onChatOpened:()=>{},identityName:null,chatRevision:0}
    const view=render(<TaskTimeline {...props} chatId="chat-1"/>)
    fireEvent.change(await screen.findByLabelText('Задача'),{target:{value:'Черновик первого чата'}})
    selected=record('chat-2')
    view.rerender(<TaskTimeline {...props} chatId="chat-2"/>)
    await waitFor(()=>expect((screen.getByLabelText('Задача') as HTMLTextAreaElement).value).toBe(''))
    fireEvent.change(screen.getByLabelText('Задача'),{target:{value:'Черновик второго чата'}})
    selected=record('chat-1')
    view.rerender(<TaskTimeline {...props} chatId="chat-1"/>)
    await waitFor(()=>expect((screen.getByLabelText('Задача') as HTMLTextAreaElement).value).toBe('Черновик первого чата'))
  })

  it('keeps the loading composer within a narrow chat column', () => {
    const css=readFileSync(resolve(__dirname,'../src/renderer/src/chat-hydration.css'),'utf8')
    expect(css).toMatch(/\.chat\.chat--loading\s*\{[^}]*min-width:\s*0;/)
    expect(css).toMatch(/\.chat--loading\s+\.chat__loading-composer\s*\{[^}]*width:\s*100%;/)
    expect(css).toMatch(/@media\s*\(max-width:\s*600px\)[\s\S]*min-height:\s*52px;/)
  })
})
