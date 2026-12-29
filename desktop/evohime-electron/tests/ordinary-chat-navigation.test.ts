import { describe, expect, it, vi } from 'vitest'
import type { ChatSummary, EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { createOrdinaryChatNavigator } from '../src/renderer/src/ordinary-chat-navigation'

const ID = 'local-assistant-chat-12345678-1234-4234-8234-123456789abc'
const OTHER = 'local-assistant-chat-12345678-1234-4234-8234-123456789def'
const PATH = String.raw`C:\work\repo`
const TARGET: ChatSummary = { id: ID, workspacePath: PATH, title: 'Review', updatedMs: 1, messageCount: 1 }

function fixture(options: {
  chats?: ChatSummary[]
  selected?: string | null
  available?: boolean
  rejectSelection?: boolean
} = {}) {
  const calls = vi.fn(async (command: RendererCommand, payload: unknown) => {
    if (command === 'chat.listAll') return { ok: true, value: options.chats ?? [TARGET] }
    if (command === 'workspace.list') return {
      ok: true, value: {
        selected: options.selected === undefined ? PATH : options.selected,
        options: [{ path: PATH, available: options.available ?? true, lastUsedMs: 1 }]
      }
    }
    if (command === 'workspace.select') return options.rejectSelection
      ? { ok: false, code: 'workspace-unavailable', message: 'Unavailable' }
      : { ok: true, value: { selected: (payload as { path: string }).path, options: [] } }
    throw new Error('Unexpected command')
  })
  const show = vi.fn()
  const navigator = createOrdinaryChatNavigator({ invoke: calls as unknown as EvoHimeApiV1['invoke'] }, show)
  return { calls, show, navigator }
}

describe('live admitted ordinary chat navigation', () => {
  it('opens the exact existing chat only once, without reselecting the current project', async () => {
    const { navigator, calls, show } = fixture({ chats: [{ ...TARGET, id: OTHER }, TARGET] })
    await navigator.open(ID)
    await navigator.open(ID)
    expect(show).toHaveBeenCalledTimes(1)
    expect(show).toHaveBeenCalledWith({ chatId: ID, workspacePath: PATH })
    expect(calls.mock.calls).toEqual([['chat.listAll', {}], ['workspace.list', {}]])
  })

  it('uses the existing project selection when the admitted chat belongs to another workspace', async () => {
    const { navigator, calls, show } = fixture({ selected: null })
    await navigator.open(ID)
    expect(calls.mock.calls).toEqual([['chat.listAll', {}], ['workspace.list', {}], ['workspace.select', { path: PATH }]])
    expect(show).toHaveBeenCalledTimes(1)
    expect(show).toHaveBeenCalledWith({ chatId: ID, workspacePath: PATH })
  })

  it('never selects a missing, archived, scheduled, ambiguous or unavailable target', async () => {
    for (const options of [
      { chats: [{ ...TARGET, id: OTHER }] },
      { chats: [{ ...TARGET, archived: true }] },
      { chats: [{ ...TARGET, automationScheduleId: 'schedule' }] },
      { chats: [{ ...TARGET, automationRunId: 'run' }] },
      { chats: [TARGET, TARGET] },
      { chats: [{ ...TARGET, workspacePath: null }] },
      { available: false },
      { selected: null, rejectSelection: true }
    ]) {
      const { navigator, calls, show } = fixture(options)
      await navigator.open(ID)
      expect(show).not.toHaveBeenCalled()
      expect(calls.mock.calls.every(([command]) =>
        ['chat.listAll', 'workspace.list', 'workspace.select'].includes(command))).toBe(true)
    }
  })

  it('ignores a non-owner chat ID and performs no navigation after disposal', async () => {
    const { navigator, calls, show } = fixture()
    await navigator.open('personal')
    navigator.dispose()
    await navigator.open(ID)
    expect(calls).not.toHaveBeenCalled()
    expect(show).not.toHaveBeenCalled()
  })

  it('cannot displace a newer admitted chat with a delayed older reply', async () => {
    const { navigator, show } = fixture({ chats: [TARGET, { ...TARGET, id: OTHER }] })
    await Promise.all([navigator.open(ID), navigator.open(OTHER)])
    expect(show).toHaveBeenCalledTimes(1)
    expect(show).toHaveBeenCalledWith({ chatId: OTHER, workspacePath: PATH })
  })
})
