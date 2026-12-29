// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { HIVE_SYSTEM_CHAT_ID, HIVE_SYSTEM_WORKSPACE_ID, type ChatSummary, type CommandOutcome, type CoreEvent, type EvoHimeApiV1, type RendererCommand } from '../src/shared/api'
import { ProjectSidebar } from '../src/renderer/src/ProjectSidebar'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '../src/shared/personal-chat'

const calls: { command: string; payload: unknown }[] = []
let chats: ChatSummary[] = []

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

function option(path: string) {
  return { path, available: true, lastUsedMs: 0 }
}

beforeEach(() => {
  calls.length = 0
  chats = [{ id: 'chat-1', workspacePath: 'C:\\work\\repo', title: 'Изучи проект', updatedMs: 2, messageCount: 1 }]
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'workspace.list') return ok({ selected: 'C:\\work\\repo', options: [option('C:\\work\\repo'), option('C:\\work\\other')] })
      if (command === 'workspace.projectDraft') return ok({ token: 'draft', path: 'C:\\work\\new', name: 'new', instructions: '', revision: 'absent', references: [] })
      if (command === 'workspace.addProjectReference') return ok([{rootId:'ref-test', path:'C:\\work\\reference'}])
      if (command === 'workspace.removeProjectReference') return ok([])
      if (command === 'workspace.saveProject') return ok({ selected: 'C:\\work\\new', options: [{ ...option('C:\\work\\new'), name: 'Custom project' }] })
      if (command === 'workspace.select') {
        const { path } = payload as { path: string | null }
        return ok({ selected: path, options: [option('C:\\work\\repo'), option('C:\\work\\other')] })
      }
      if (command === 'chat.listAll') return ok(chats)
      if (command === 'chat.open') return ok({ id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE, createdMs: 1, updatedMs: 1, taskIds: [], messages: [] })
      if (command === 'chat.create') {
        const created = { id: 'chat-2', workspacePath: 'C:\\work\\repo', title: 'Новый чат', createdMs: 3, updatedMs: 3, taskIds: [], messages: [] }
        chats = [{ ...created, messageCount: 0 }, ...chats]
        return ok(created)
      }
      if (command === 'chat.rename') {
        const { chatId, title } = payload as { chatId: string; title: string }
        chats = chats.map((chat) => (chat.id === chatId ? { ...chat, title } : chat))
        const updated = chats.find((chat) => chat.id === chatId) ?? null
        return ok(updated ? { ...updated, createdMs: updated.updatedMs, taskIds: [], messages: [], workbenchPresentation: { activeTab: 'tasks', splitRatio: 0.5, collapsed: false } } : null)
      }
      if (command === 'chat.archive') {
        const { chatId, archived } = payload as { chatId: string; archived?: boolean }
        chats = archived === false ? chats : chats.filter((chat) => chat.id !== chatId)
        return ok(chats)
      }
      if (command === 'chat.remove') {
        const { chatId } = payload as { chatId: string }
        chats = chats.filter((chat) => chat.id !== chatId)
        return ok(chats)
      }
      return ok({ accepted: true })
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {}, writeClipboardText: async () => true, openExternal: async () => true
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})

afterEach(() => cleanup())

function renderSidebar(overrides: Partial<Parameters<typeof ProjectSidebar>[0]> = {}) {
  const props = {
    connection: 'connected' as const, workspace: 'C:\\work\\repo' as string | null, chatId: null as string | null,
    onWorkspaceChange: vi.fn(), onChatChange: vi.fn(), revision: 0, ...overrides
  }
  return { props, ...render(<ProjectSidebar {...props} />) }
}

function activityPage(chatId: string, rows: readonly { taskId: string; kind: string; sequence: number }[]): CoreEvent {
  return {
    sequenceId: rows.at(-1)?.sequence ?? 1, taskId: '', eventType: 'conversation.events', payload: '{}',
    executionEvent: null,
    conversationEventLog: {
      schemaVersion: 1, operation: 'live', conversationId: chatId,
      events: rows.map(({ taskId, kind, sequence }) => ({
        schemaVersion: 1, conversationId: chatId, eventId: `${chatId}-${sequence}`, sequence,
        timestampMs: sequence, kind, category: 'task', payload: {}, correlationId: '', causationId: '',
        taskId, runId: '', turnId: '', clientMessageId: '', persistenceClass: 'durable', sensitivity: 'internal'
      })),
      oldestSequence: rows[0]?.sequence ?? 1, newestSequence: rows.at(-1)?.sequence ?? 1,
      hasOlder: false, hasNewer: false, earliestAvailableSequence: 1, errorCode: ''
    }
  }
}

describe('project sidebar', () => {
  it('opens the dedicated Hive chat without selecting a virtual filesystem workspace', async () => {
    chats.push({ id: HIVE_SYSTEM_CHAT_ID, workspacePath: HIVE_SYSTEM_WORKSPACE_ID, title: 'Чат Улья', updatedMs: 1, messageCount: 1 })
    const onOpenHiveChat = vi.fn()
    const { props } = renderSidebar({ onOpenHiveChat, chatId: 'chat-1' })
    await userEvent.click(await screen.findByRole('button', { name: 'Чат Улья' }))
    expect(onOpenHiveChat).toHaveBeenCalledTimes(1)
    expect(props.onChatChange).not.toHaveBeenCalled()
    expect(calls.some(({ command }) =>
      ['workspace.select', 'chat.create', 'core.startTask'].includes(command))).toBe(false)
    expect(screen.queryByRole('button', { name: 'Действия с проектом hive' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Создать чат в проекте hive' })).toBeNull()
  })

  it('opens the personal conversation through its permanent entry without creating a project chat', async () => {
    const user = userEvent.setup()
    chats.push({ id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE, updatedMs: 1, messageCount: 0 })
    const { props } = renderSidebar()
    await user.click(screen.getByRole('button', { name: PERSONAL_CHAT_TITLE }))
    await waitFor(() => expect(props.onChatChange).toHaveBeenCalledWith(PERSONAL_CHAT_ID, null))
    expect(calls).toContainEqual({ command: 'chat.open', payload: { chatId: PERSONAL_CHAT_ID } })
    expect(calls.some(call => call.command === 'chat.create')).toBe(false)
    expect(screen.getAllByRole('button', { name: PERSONAL_CHAT_TITLE })).toHaveLength(1)
  })

  it('opens project settings first, then picks a folder and saves only on explicit action', async () => {
    const user = userEvent.setup()
    const proto = HTMLDialogElement.prototype
    const originalShow = Object.getOwnPropertyDescriptor(proto, 'showModal')
    const originalClose = Object.getOwnPropertyDescriptor(proto, 'close')
    Object.defineProperty(proto, 'showModal', { configurable: true, value: function (this: HTMLDialogElement) { this.setAttribute('open', '') } })
    Object.defineProperty(proto, 'close', { configurable: true, value: function (this: HTMLDialogElement) { this.removeAttribute('open') } })
    try {
      renderSidebar()
      await user.click(await screen.findByRole('button', { name: 'Создать проект' }))
      expect(calls.some(call => call.command === 'workspace.projectDraft')).toBe(false)
      await user.click(screen.getByRole('button', { name: 'Выбрать папку' }))
      const name = await screen.findByRole('textbox', { name: 'Название проекта' })
      await user.clear(name)
      await user.type(name, 'Custom project')
      await user.type(screen.getByRole('textbox', { name: 'Инструкции Еве для этого проекта' }), 'Test instructions')
      await user.click(screen.getByRole('button', { name: 'Добавить папку' }))
      expect(calls).toContainEqual({command:'workspace.addProjectReference',payload:{token:'draft'}})
      expect(await screen.findByRole('textbox', {name:'Дополнительная папка'})).toHaveProperty('value','C:\\work\\reference')
      await user.click(screen.getByRole('button',{name:'Убрать папку'}))
      expect(calls).toContainEqual({command:'workspace.removeProjectReference',payload:{token:'draft',rootId:'ref-test'}})
      await user.click(screen.getByRole('button', { name: 'Добавить папку' }))
      expect(calls.some(call => call.command === 'workspace.saveProject')).toBe(false)
      await user.click(screen.getByRole('button', { name: 'Сохранить' }))
      await waitFor(() => expect(calls.find(call => call.command === 'workspace.saveProject')?.payload).toMatchObject({ name: 'Custom project', instructions: 'Test instructions', token: 'draft', revision: 'absent' }))
      expect(calls.find(call => call.command === 'workspace.saveProject')?.payload).not.toHaveProperty('references')
      await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
    } finally {
      cleanup()
      if (originalShow) Object.defineProperty(proto, 'showModal', originalShow)
      else Reflect.deleteProperty(proto, 'showModal')
      if (originalClose) Object.defineProperty(proto, 'close', originalClose)
      else Reflect.deleteProperty(proto, 'close')
    }
  })

  it('marks actual running project/chat tasks without confusing queued or terminal statuses', async () => {
    const first = activityPage('chat-1', [
      { taskId: 'running', kind: 'task_started', sequence: 1 },
      { taskId: 'queued', kind: 'task_queued', sequence: 2 },
      { taskId: 'failed', kind: 'task_failed', sequence: 3 },
      { taskId: 'done', kind: 'task_completed', sequence: 4 }
    ])
    const { props, container, rerender } = renderSidebar({ events: [first], viewingChatId: 'chat-1' })
    await waitFor(() => {
      expect(container.querySelectorAll('.chat-rail__project-btn .chat-status-icon--running')).toHaveLength(1)
      expect(container.querySelectorAll('.chats__item .chat-status-icon--running')).toHaveLength(1)
    })
    expect(container.querySelectorAll('.chats__item .chat-status-icon--queued')).toHaveLength(1)
    expect(container.querySelectorAll('.chats__item .chat-status-icon--failed')).toHaveLength(1)
    expect(container.querySelectorAll('.chats__item .chat-status-icon--completed')).toHaveLength(1)
    for (const [status, label] of [['running','Агент работает'], ['queued','В очереди'], ['failed','Ошибка'], ['completed','Есть завершённые задачи']] as const) {
      const icon = container.querySelector(`.chats__item .chat-status-icon--${status}`)
      expect(icon?.getAttribute('aria-label')).toBe(label)
      expect(icon?.querySelector('svg')).toBeTruthy()
      expect(icon?.textContent).toBe('')
    }
    expect(container.querySelector('.chats__item .chat-status-icon--running svg')?.querySelectorAll('path')).toHaveLength(4)
    const done = activityPage('chat-1', [{ taskId: 'running', kind: 'task_completed', sequence: 5 }])
    rerender(<ProjectSidebar {...props} events={[first, done]} />)
    await waitFor(() => expect(container.querySelectorAll('.chat-status-icon--running')).toHaveLength(0))
    expect(container.querySelectorAll('.chats__item .chat-status-icon--queued')).toHaveLength(1)
  })

  it('shows unread results as separate badges on the project and chat until opened', async () => {
    const key = 'evohime.chat-read-results'
    const original = window.localStorage.getItem(key)
    try {
      window.localStorage.removeItem(key)
      chats = [{ id: 'chat-unread', workspacePath: 'C:\\work\\repo', title: 'Готовый результат', updatedMs: 2, messageCount: 1 }]
      const progress = activityPage('chat-unread', [
        { taskId: 'a', kind: 'assistant_message_delta', sequence: 1 },
        { taskId: 'a', kind: 'tool_completed', sequence: 2 }
      ])
      const { props, container, rerender } = renderSidebar({ events: [progress] })
      await screen.findByRole('button', { name: 'Готовый результат' })
      expect(screen.queryAllByRole('img', { name: 'Непрочитанный результат' })).toHaveLength(0)
      const done = activityPage('chat-unread', [{ taskId: 'a', kind: 'task_completed', sequence: 3 }])
      rerender(<ProjectSidebar {...props} events={[progress, done]} />)
      await waitFor(() => expect(screen.getAllByRole('img', { name: 'Непрочитанный результат' })).toHaveLength(2))
      expect(container.querySelector('.chat-rail__project-btn--unread .chat-rail__unread svg')).toBeTruthy()
      expect(container.querySelector('.chats__item--unread .chat-rail__unread svg')).toBeTruthy()
      await userEvent.click(screen.getByRole('button', { name: 'Свернуть чаты проекта repo' }))
      expect(screen.getAllByRole('img', { name: 'Непрочитанный результат' })).toHaveLength(1)
      rerender(<ProjectSidebar {...props} events={[progress, done]} viewingChatId="chat-unread" />)
      await waitFor(() => expect(screen.queryAllByRole('img', { name: 'Непрочитанный результат' })).toHaveLength(0))
      expect(JSON.parse(window.localStorage.getItem(key) ?? '{}')['chat-unread']).toBe(3)
      rerender(<ProjectSidebar {...props} events={[progress, done]} viewingChatId={null} />)
      expect(screen.queryAllByRole('img', { name: 'Непрочитанный результат' })).toHaveLength(0)
    } finally {
      if (original === null) window.localStorage.removeItem(key)
      else window.localStorage.setItem(key, original)
    }
  })

  it('opens an empty standalone chat without creating it yet', async () => {
    const { props } = renderSidebar({ workspace: null })
    await userEvent.click(await screen.findByRole('button', { name: /Новый чат/ }))
    expect(calls.some(({ command }) => command === 'chat.create')).toBe(false)
    expect(props.onChatChange).toHaveBeenCalledWith(null, null)
  })

  it('keeps one new-chat action and owns workspace selection in the context rail', async () => {
    renderSidebar()
    expect(screen.getAllByRole('button', { name: /Новый чат/ })).toHaveLength(1)
    expect(screen.queryByRole('button', { name: 'Запланировано' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Плагины' })).toBeNull()
    expect(await screen.findByRole('list', { name: 'Список проектов' })).toBeTruthy()
    expect(await screen.findByRole('button', { name: 'repo' })).toBeTruthy()
    await waitFor(() => expect(screen.getByRole('button', { name: 'Изучи проект' })).toBeTruthy())
  })

  it('finds a chat in a collapsed project and restores the tree after clearing search', async () => {
    renderSidebar()
    await screen.findByRole('button', { name: 'Изучи проект' })
    await userEvent.click(screen.getByRole('button', { name: 'Свернуть чаты проекта repo' }))
    const search = screen.getByRole('searchbox', { name: 'Поиск проектов и чатов' })
    await userEvent.type(search, 'ИЗУЧИ')
    expect(screen.getByRole('button', { name: 'Изучи проект' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: 'other' })).toBeNull()
    await userEvent.clear(search)
    expect(screen.queryByRole('button', { name: 'Изучи проект' })).toBeNull()
    expect(screen.getByRole('button', { name: 'other' })).toBeTruthy()
  })

  it('nests chats of the selected project inside its tree node', async () => {
    renderSidebar()
    const tree = await screen.findByRole('list', { name: 'Список проектов' })
    const chat = await screen.findByRole('button', { name: 'Изучи проект' })
    expect(tree.contains(chat)).toBe(true)
    // Секции «Чаты» с отдельным списком больше нет — чаты живут в дереве.
    expect(screen.queryByRole('heading', { name: 'Чаты' })).toBeNull()
  })

  it('collapses and expands a project chat list from the chevron', async () => {
    renderSidebar()
    await screen.findByRole('button', { name: 'Изучи проект' })
    await userEvent.click(screen.getByRole('button', { name: 'Свернуть чаты проекта repo' }))
    expect(screen.queryByRole('button', { name: 'Изучи проект' })).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Развернуть чаты проекта repo' }))
    expect(screen.getByRole('button', { name: 'Изучи проект' })).toBeTruthy()
  })

  it('fences a lifecycle-reserved target before selecting its workspace or opening its action menu', async () => {
    const guard = vi.fn(() => false)
    const { props } = renderSidebar({ workspace: 'C:\\work\\other', onBeforeChatAction: guard })
    const user = userEvent.setup()
    // Expand the non-selected project without selecting its workspace.
    await user.click(await screen.findByRole('button', { name: 'Развернуть чаты проекта repo' }))
    expect(guard).not.toHaveBeenCalled()
    await user.click(await screen.findByRole('button', { name: 'Изучи проект' }))
    expect(guard).toHaveBeenCalledTimes(1)
    expect(guard).toHaveBeenCalledWith('chat-1')
    expect(props.onChatChange).not.toHaveBeenCalled()
    expect(calls.some(({ command }) => command === 'workspace.select')).toBe(false)
    const actions = screen.getByRole('button', { name: 'Действия с чатом Изучи проект' })
    await user.click(actions)
    expect(guard).toHaveBeenCalledTimes(2)
    expect(guard).toHaveBeenLastCalledWith('chat-1')
    expect(actions.getAttribute('aria-expanded')).toBe('false')
    expect(screen.queryByRole('menu')).toBeNull()
    expect(calls.some(({ command }) => ['chat.archive', 'chat.remove', 'chat.rename'].includes(command))).toBe(false)
  })

  it('opens a chat from another project and switches the workspace with it', async () => {
    const { props } = renderSidebar({ workspace: 'C:\\work\\other' })
    await screen.findByRole('button', { name: 'repo' })
    // Чаты видны только у раскрытых проектов — сначала раскрываем repo.
    await userEvent.click(screen.getByRole('button', { name: 'Развернуть чаты проекта repo' }))
    await userEvent.click(screen.getByRole('button', { name: 'Изучи проект' }))
    expect(calls).toContainEqual({ command: 'workspace.select', payload: { path: 'C:\\work\\repo' } })
    await waitFor(() => expect(props.onChatChange).toHaveBeenCalledWith('chat-1', 'C:\\work\\repo'))
  })

  it('keeps the project order alphabetical when a project is selected', async () => {
    // Store возвращает недавние первыми: выбор другого проекта не должен
    // перетасовывать дерево панели.
    const api = (window as unknown as { evohime: { v1: EvoHimeApiV1 } }).evohime.v1
    const orderedOptions = [option('C:\\work\\zeta'), option('C:\\work\\alpha')]
    const original = api.invoke
    api.invoke = (async (command: RendererCommand, payload: unknown) => {
      const outcome = await original(command, payload)
      if (command === 'workspace.select') {
        // Симулируем store: выбранный проект перемещается наверх списка.
        const { path } = payload as { path: string }
        const rest = orderedOptions.filter((entry) => entry.path !== path)
        const next = [option(path), ...rest]
        orderedOptions.splice(0, orderedOptions.length, ...next)
        return ok({ selected: path, options: [...orderedOptions] })
      }
      if (command === 'workspace.list') return ok({ selected: orderedOptions[0]?.path ?? null, options: [...orderedOptions] })
      return outcome
    }) as EvoHimeApiV1['invoke']

    chats = [{ id: 'chat-zeta', workspacePath: 'C:\\work\\zeta', title: 'Изучи проект', updatedMs: 2, messageCount: 1 }]

    renderSidebar({ workspace: 'C:\\work\\zeta' })
    await screen.findByRole('button', { name: 'alpha' })
    const tree = await screen.findByRole('list', { name: 'Список проектов' })
    const names = (): (string | null)[] =>
      Array.from(tree.querySelectorAll('.chat-rail__project-name')).map((node) => node.textContent)
    expect(names()).toEqual(['alpha', 'zeta', 'Без проекта'])

    // Выбираем проект zeta кликом по его строке: store поднимает его наверх
    // списка недавних, но дерево панели остаётся в алфавитном порядке.
    await userEvent.click(await screen.findByRole('button', { name: 'zeta' }))
    expect(calls).toContainEqual({ command: 'workspace.select', payload: { path: 'C:\\work\\zeta' } })
    await waitFor(() => expect(names()).toEqual(['alpha', 'zeta', 'Без проекта']))
  })

  it('shows standalone chats under their own group', async () => {
    chats = [{ id: 'chat-solo', workspacePath: null, title: 'Отдельный чат', updatedMs: 5, messageCount: 0 }]
    renderSidebar({ workspace: null })
    expect(await screen.findByRole('button', { name: 'Без проекта' })).toBeTruthy()
    expect(await screen.findByRole('button', { name: 'Отдельный чат' })).toBeTruthy()
  })

  it('opens project actions menu (explorer, delete) and starts a new chat in a project', async () => {
    const { props } = renderSidebar({ chatId: 'chat-1' })
    await screen.findByRole('button', { name: 'repo' })

    await userEvent.click(screen.getByRole('button', { name: 'Действия с проектом repo' }))
    const projectMenu = screen.getByRole('menu', { name: 'Действия с проектом repo' })
    expect(projectMenu).toBeTruthy()
    expect(screen.getByRole('list', { name: 'Список проектов' }).contains(projectMenu)).toBe(false)
    expect(projectMenu.classList.contains('chat-rail__project-menu--floating')).toBe(true)

    await userEvent.click(screen.getByRole('menuitem', { name: 'Открыть в проводнике' }))
    expect(calls).toContainEqual({ command: 'workspace.openFolder', payload: { path: 'C:\\work\\repo' } })

    await userEvent.click(screen.getByRole('button', { name: 'Создать чат в проекте repo' }))
    await waitFor(() => expect(props.onChatChange).toHaveBeenCalledWith(null, 'C:\\work\\repo'))
  })

  it('opens a project-scoped empty chat using its plus action', async () => {
    const { props } = renderSidebar()
    await userEvent.click(await screen.findByRole('button', { name: 'Создать чат в проекте other' }))
    expect(calls).toContainEqual({ command: 'workspace.select', payload: { path: 'C:\\work\\other' } })
    await waitFor(() => expect(props.onChatChange).toHaveBeenCalledWith(null, 'C:\\work\\other'))
    expect(calls.some(({ command }) => command === 'chat.create')).toBe(false)
  })

  it.each(['Новый чат', 'Создать чат без проекта'])('clears persisted workspace using %s', async (name) => {
    const { props } = renderSidebar()
    await screen.findByRole('button', { name: 'repo' })
    await userEvent.click(screen.getByRole('button', { name: name === 'Новый чат' ? /Новый чат/ : name }))
    expect(calls).toContainEqual({ command: 'workspace.select', payload: { path: null } })
    await waitFor(() => expect(props.onChatChange).toHaveBeenCalledWith(null, null))
    expect(calls.some(({ command }) => command === 'chat.create')).toBe(false)
  })

  it('opens an existing standalone chat without inheriting the selected project', async () => {
    chats = [{ id: 'chat-solo', workspacePath: null, title: 'Отдельный чат', updatedMs: 5, messageCount: 0 }]
    const { props } = renderSidebar()
    await userEvent.click(await screen.findByRole('button', { name: 'Развернуть чаты проекта Без проекта' }))
    await userEvent.click(await screen.findByRole('button', { name: 'Отдельный чат' }))
    expect(calls).toContainEqual({ command: 'workspace.select', payload: { path: null } })
    await waitFor(() => expect(props.onChatChange).toHaveBeenCalledWith('chat-solo', null))
  })

  it('notifies the shell when a chat is removed so the home screen refreshes', async () => {
    const onChatsChanged = vi.fn()
    const { props } = renderSidebar({ chatId: 'chat-1', onChatsChanged })
    await userEvent.click(await screen.findByRole('button', { name: 'Действия с чатом Изучи проект' }))
    await userEvent.click(screen.getByRole('menuitem', { name: 'Удалить чат' }))
    expect(calls).toContainEqual({ command: 'chat.remove', payload: { chatId: 'chat-1' } })
    expect(props.onChatChange).toHaveBeenCalledWith(null)
    expect(onChatsChanged).toHaveBeenCalledTimes(1)
  })

  it('archives and renames a chat from the sidebar actions', async () => {
    const onChatsChanged = vi.fn()
    const { props } = renderSidebar({ chatId: 'chat-1', onChatsChanged })
    await userEvent.click(await screen.findByRole('button', { name: 'Действия с чатом Изучи проект' }))
    await userEvent.click(screen.getByRole('menuitem', { name: 'Переименовать' }))
    const renameInput = screen.getByRole('textbox', { name: 'Новое название чата' })
    await userEvent.clear(renameInput)
    await userEvent.type(renameInput, 'Новое имя{enter}')
    expect(calls).toContainEqual({ command: 'chat.rename', payload: { chatId: 'chat-1', title: 'Новое имя' } })

    await userEvent.click(screen.getByRole('button', { name: 'Архивировать чат Новое имя' }))
    expect(calls).toContainEqual({ command: 'chat.archive', payload: { chatId: 'chat-1', archived: true } })
    expect(props.onChatChange).toHaveBeenCalledWith(null)
  })

  it('commits only the last rapid chat selection with its workspace', async () => {
    chats.push({id:'chat-2',workspacePath:'C:\\work\\repo',title:'Другой чат',updatedMs:3,messageCount:1})
    const api=window.evohime!.v1
    let releaseFirst: (() => void) | undefined
    let first=true
    const delayed: EvoHimeApiV1 = {...api, invoke:(async (command: RendererCommand,payload: unknown) => {
      if (command==='workspace.select' && first) {
        first=false
        await new Promise<void>(resolve => { releaseFirst=resolve })
      }
      return (api.invoke as (command: RendererCommand,payload: unknown)=>Promise<unknown>)(command,payload)
    }) as EvoHimeApiV1['invoke']}
    Object.defineProperty(window,'evohime',{value:{v1:delayed},configurable:true})
    const {props}=renderSidebar()
    await userEvent.click(await screen.findByRole('button',{name:'Изучи проект'}))
    await waitFor(()=>expect(releaseFirst).toBeDefined())
    await userEvent.click(screen.getByRole('button',{name:'Другой чат'}))
    expect(props.onChatChange).not.toHaveBeenCalled()
    releaseFirst?.()
    await waitFor(()=>expect(props.onChatChange).toHaveBeenCalledWith('chat-2','C:\\work\\repo'))
    expect(props.onChatChange).toHaveBeenCalledTimes(1)
  })
})
