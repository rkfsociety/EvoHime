// @vitest-environment jsdom
import type { ReactNode } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import type { ChatSummary, CommandOutcome, EvoHimeApiV1, RendererCommand, ShellState } from '../src/shared/api'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '../src/shared/personal-chat'

vi.mock('../src/renderer/src/provider-state', () => ({
  ProviderStateProvider: ({ children }: { children: ReactNode }) => <>{children}</>,
  useProviderState: () => ({ loading: false, summary: null, error: null, refresh: async () => null, apply: () => undefined })
}))
vi.mock('../src/renderer/src/LocalAssistantAccessPanel', () => ({
  LocalAssistantAccessProvider: ({ children }: { children: ReactNode }) => <>{children}</>
}))
vi.mock('../src/renderer/src/chat-lifecycle-readiness', () => ({
  useChatLifecycleReadiness: () => ({ allowChatAction: () => true, reservedChatId: null })
}))
vi.mock('../src/renderer/src/ui-view-navigation', () => ({
  isUiChatTarget: () => false, matchesUiView: () => false,
  UiViewPresented: () => null,
  useUiViewNavigation: () => ({ request: null, getSettingsPresentation: () => null, presented: () => undefined })
}))
vi.mock('../src/renderer/src/ui-snapshot-attestation', () => ({ useUiSnapshotAttestation: () => undefined }))
vi.mock('../src/renderer/src/context-telemetry', async () => {
  const { buildContextAnalytics } = await import('../src/renderer/src/context-analytics')
  return {
    useContextTelemetry: () => ({
      scopedChat: null,
      conversationEvents: [],
      analytics: buildContextAnalytics({ events: [], conversationEvents: [], taskIds: [], chatId: null })
    })
  }
})
vi.mock('../src/renderer/src/TaskTimeline', () => ({
  TaskTimeline: ({ chatId }: { chatId: string | null }) => <div data-testid="selected-chat">{chatId ?? 'home'}</div>
}))
vi.mock('../src/renderer/src/FileReferencePreview', () => ({
  FileReferencePreview: ({ children }: { children: ReactNode }) => <>{children}</>
}))

import { App } from '../src/renderer/src/App'

const projectChat: ChatSummary = {
  id: 'project-chat', workspacePath: String.raw`C:\work\repo`, title: 'Проектный чат', updatedMs: 1, messageCount: 1
}
const shellState = { connection: 'connected', capabilities: [], activeTaskIds: [], lastSequence: 0 } as unknown as ShellState
let chats: ChatSummary[]
let calls: Array<{ command: RendererCommand; payload: unknown }>
let selectedWorkspace: string | null
const workspaceOptions = [{ path: String.raw`C:\work\repo`, available: true, lastUsedMs: 1 }]

function ok<C extends RendererCommand>(value: unknown) {
  return { ok: true, value } as CommandOutcome<C>
}

beforeEach(() => {
  chats = [projectChat]
  calls = []
  selectedWorkspace = workspaceOptions[0]!.path
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'shell.getState') return ok(shellState)
      if (command === 'identity.get') return ok(null)
      if (command === 'workspace.list') return ok({ selected: selectedWorkspace, options: workspaceOptions })
      if (command === 'workspace.select') {
        selectedWorkspace = (payload as { path: string | null }).path
        return ok({ selected: selectedWorkspace, options: workspaceOptions })
      }
      if (command === 'chat.listAll') return ok(chats)
      if (command === 'chat.open') {
        const personal = { id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE, updatedMs: 2, messageCount: 0 }
        if (!chats.some(chat => chat.id === PERSONAL_CHAT_ID)) chats = [personal, ...chats]
        return ok({ ...personal, createdMs: 1, taskIds: [], messages: [] })
      }
      if (command === 'core.getConversationEvents') return ok(null)
      if (command === 'update.getStatus' || command === 'repair.getStatus') return ok(null)
      return ok(null)
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => undefined,
    writeClipboardText: async () => true,
    openExternal: async () => true,
    setLocale: () => undefined,
    setTheme: () => undefined,
    pathForFile: () => ''
  }
  Object.defineProperty(window, 'evohime', { configurable: true, value: Object.freeze({ v1: api }) })
})

afterEach(() => {
  cleanup()
  Reflect.deleteProperty(window, 'evohime')
})

describe('personal chat primary rail route', () => {
  it.each([false, true])('opens the persistent personal conversation from the rail when it exists=%s', async exists => {
    if (exists) chats = [{ ...projectChat }, {
      id: PERSONAL_CHAT_ID, workspacePath: null, title: PERSONAL_CHAT_TITLE, updatedMs: 2, messageCount: 0
    }]
    const user = userEvent.setup()
    render(<App />)

    await user.click(await screen.findByRole('button', { name: 'Чат' }))

    await waitFor(() => expect(screen.getByTestId('selected-chat').textContent).toBe(PERSONAL_CHAT_ID))
    expect(calls).toContainEqual({ command: 'chat.open', payload: { chatId: PERSONAL_CHAT_ID } })
    expect(calls).toContainEqual({ command: 'workspace.select', payload: { path: null } })
    expect(calls.some(call => call.command === 'chat.create')).toBe(false)
  })

  it('returns home and reopens personal chat after switching to a project chat', async () => {
    const user = userEvent.setup()
    render(<App />)

    await screen.findByRole('button', { name: 'Проектный чат' })
    await user.click(await screen.findByRole('button', { name: 'Чат' }))
    await waitFor(() => expect(screen.getByTestId('selected-chat').textContent).toBe(PERSONAL_CHAT_ID))

    await user.click(await screen.findByRole('button', { name: 'Проектный чат' }))
    await waitFor(() => expect(screen.getByTestId('selected-chat').textContent).toBe('project-chat'))

    await user.click(screen.getByRole('button', { name: 'Главная' }))
    await waitFor(() => expect(screen.getByTestId('selected-chat').textContent).toBe('home'))

    await user.click(screen.getByRole('button', { name: 'Чат' }))
    await waitFor(() => expect(screen.getByTestId('selected-chat').textContent).toBe(PERSONAL_CHAT_ID))
  })
})
