// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { EvoHimeApiV1, RendererCommand, ShellEvent } from '../src/shared/api'
import { AgenticBrowserSessionPanel, DRAFT_BROWSER_OWNER, projectBrowserPreview } from '../src/renderer/src/AgenticBrowserSessionPanel'

describe('scoped browser preview', () => {
  const projection = {
    request_id: 'request-1', status: 'ok', projection_json: {
      owner_scope: 'chat-1', session_id: 'session-1', revision: 5, state: 'ready',
      control_owner: 'agent', url: 'https://example.org/a?token=secret#fragment',
      operation: { preview_jpeg: '/9j/AA==', snapshot: { text: 'page text' } }
    }
  }
  it('rejects another chat or a previous request', () => {
    const payload = JSON.stringify(projection)
    expect(projectBrowserPreview(payload, 'chat-2', 'request-1')).toBeNull()
    expect(projectBrowserPreview(payload, 'chat-1', 'old-request')).toBeNull()
  })
  it('projects only bounded visual data and strips query/fragment', () => {
    const result = projectBrowserPreview(JSON.stringify(projection), 'chat-1', 'request-1')
    expect(result?.url).toBe('https://example.org/a')
    expect(result?.operation).toEqual({ preview_jpeg: '/9j/AA==' })
    expect(JSON.stringify(result)).not.toContain('secret')
    expect(JSON.stringify(result)).not.toContain('page text')
  })
  it('rejects injected data URLs and invalid image encoding', () => {
    const result = projectBrowserPreview(JSON.stringify({
      ...projection,
      projection_json: { ...projection.projection_json, url: 'javascript:alert(1)', operation: { preview_jpeg: 'data:image/svg+xml,<svg>' } }
    }), 'chat-1', 'request-1')
    expect(result?.url).toBeUndefined()
    expect(result?.operation).toBeUndefined()
  })
})

afterEach(() => cleanup())

describe('manual browser handoff', () => {
  it('navigates before creating a chat and transfers the same session only on explicit click', async () => {
    const target = '11111111-1111-4111-8111-111111111111'
    const opened = vi.fn()
    const calls: { command: RendererCommand; payload: Record<string, unknown> }[] = []
    let receive: ((event: ShellEvent) => void) | undefined
    const api: EvoHimeApiV1 = {
      apiVersion: 1,
      subscribe: listener => { receive = listener; return () => { receive = undefined } },
      invoke: (async (command: RendererCommand, raw: unknown) => {
        const payload = raw as Record<string, unknown>
        calls.push({ command, payload })
        if (command === 'chat.create') return { ok: true, value: { id: target } }
        if (command === 'agenticBrowserSession.status' || command === 'agenticBrowserSession.create' || command === 'agenticBrowserSession.navigate' || command === 'agenticBrowserSession.adopt') {
          const adopt = command === 'agenticBrowserSession.adopt'
          const navigated = command === 'agenticBrowserSession.navigate' || adopt
          const status = command === 'agenticBrowserSession.status'
          receive?.({ kind: 'core-event', event: { eventType: 'agentic_browser_session.result', payload: JSON.stringify({
            request_id: payload.requestId, status: 'ok', projection_json: {
              owner_scope: payload.ownerScope,
              ...(!status ? { session_id: 'same-tab', state: 'active', revision: adopt ? 3 : navigated ? 2 : 1, control_owner: adopt ? 'agent' : 'human' } : { state: 'closed' }),
              ...(navigated ? { url: 'https://example.org/' } : {})
            }
          }) } } as ShellEvent)
        }
        return { ok: true, value: { accepted: true } }
      }) as EvoHimeApiV1['invoke'],
      writeClipboardText: async () => true,
      openExternal: async () => true
    }
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
    const user = userEvent.setup()
    render(<AgenticBrowserSessionPanel chatId={null} onClose={() => {}} onChatOpened={opened} />)
    await user.click(await screen.findByRole('button', { name: 'Открыть браузер' }))
    const address = await screen.findByRole('textbox', { name: 'Адрес страницы' })
    await user.type(address, 'https://example.org/')
    await user.click(screen.getByRole('button', { name: 'Перейти' }))
    expect(calls.find(call => call.command === 'agenticBrowserSession.navigate')?.payload).toMatchObject({
      ownerScope: DRAFT_BROWSER_OWNER, sessionId: 'same-tab', url: 'https://example.org/'
    })
    expect(calls.some(call => call.command === 'chat.create')).toBe(false)
    expect(opened).not.toHaveBeenCalled()
    await user.click(screen.getByRole('button', { name: 'Передать открытую вкладку Еве' }))
    await waitFor(() => expect(opened).toHaveBeenCalledWith(target))
    expect(calls.find(call => call.command === 'agenticBrowserSession.adopt')?.payload).toMatchObject({
      ownerScope: target, sessionId: 'same-tab', expectedRevision: 2
    })
    expect(calls.filter(call => call.command === 'agenticBrowserSession.create')).toHaveLength(1)
  })
})
