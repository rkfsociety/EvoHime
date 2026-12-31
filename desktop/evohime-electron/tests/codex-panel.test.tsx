// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { CodexPanel } from '../src/renderer/src/CodexPanel'

afterEach(() => {
  cleanup()
  Reflect.deleteProperty(window, 'evohime')
})

function attachApi(invoke: (command: RendererCommand) => Promise<unknown>): void {
  const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: async () => true, openExternal: async () => true }
  Object.defineProperty(window, 'evohime', { configurable: true, value: { v1: api as unknown as EvoHimeApiV1 } })
}

describe('Codex settings', () => {
  it('checks status without offering login or installation actions', async () => {
    const invoke = vi.fn(async (_command: RendererCommand) => ({ ok: true, value: {
      installed: true, installing: false, loggingIn: false, available: false, loggedIn: false,
      selectedModel: '', models: [], rateLimits: [], lastUpdatedMs: 1,
      error: 'Выполни `codex login`, чтобы подключить аккаунт ChatGPT.'
    } }))
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    render(<CodexPanel />)
    expect(await screen.findByText('Статус входа неизвестен')).toBeTruthy()
    const details = screen.getByText('Диагностика').closest('details') as HTMLDetailsElement
    expect(details.open).toBe(false)
    expect(screen.queryByRole('button', { name: 'Войти через ChatGPT' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Установить Codex CLI' })).toBeNull()
    expect(invoke.mock.calls.map(call => call[0])).toEqual(['codex.getStatus'])
    fireEvent.click(screen.getByRole('button', { name: 'Проверить авторизацию' }))
    await waitFor(() => expect(invoke.mock.calls.map(call => call[0])).toEqual(['codex.getStatus', 'codex.refresh']))
  })
})
