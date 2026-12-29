// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'

import type { CommandOutcome, CoreEvent, EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { TaskTimeline } from '../src/renderer/src/TaskTimeline'

afterEach(() => cleanup())

it('keeps an API task read-only and shared regardless of workspace defaults until its own terminal event', async () => {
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
  await screen.findByText('Маршрут по настройкам ядра')
  await screen.findByText('Проверь проект')
  const access = screen.getByRole('button', { name: 'Режим доступа' })
  expect(access.textContent).toContain('Только чтение')
  expect(access.hasAttribute('disabled')).toBe(true)
  const isolation = screen.getByRole('button', { name: 'Изоляция файлов' })
  expect(isolation.textContent).toContain('Общая папка')
  expect(isolation.hasAttribute('disabled')).toBe(true)
  expect(calls.some(call => call.command === 'core.setPermissionMode' || call.command === 'provider.select' || call.command === 'core.selectModel')).toBe(false)
  view.rerender(<TaskTimeline {...props} events={[event('task.completed', 'unrelated-task', 2), event('task.started', taskId, 1)]} />)
  expect(screen.getByRole('button', { name: 'Режим доступа' }).hasAttribute('disabled')).toBe(true)
  view.rerender(<TaskTimeline {...props} events={[event('task.completed', taskId, 3), event('task.started', taskId, 1)]} />)
  await waitFor(() => expect(screen.getByRole('button', { name: 'Режим доступа' }).textContent).toContain('Полный доступ'))
  expect(screen.queryByText('Маршрут по настройкам ядра')).toBeNull()
})
