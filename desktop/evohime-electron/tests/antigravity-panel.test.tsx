// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { AntigravityPanel } from '../src/renderer/src/AntigravityPanel'
import { setAppLocale } from '../src/renderer/src/i18n'

afterEach(() => {
  cleanup()
  Reflect.deleteProperty(window, 'evohime')
  setAppLocale('ru')
})

function attachApi(invoke: (command: RendererCommand) => Promise<unknown>): void {
  const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: async () => true, openExternal: async () => true }
  Object.defineProperty(window, 'evohime', { configurable: true, value: { v1: api as unknown as EvoHimeApiV1 } })
}

function status(overrides: Record<string, unknown> = {}): unknown {
  return { installed: true, cli_version: '1.6.5', login_status: 'signed_in',
    models: [{ id: 'gemini-4-carbon-medium' }, { id: 'gemini-4-pro-low' }, { id: 'gemini-4-pro-high' }],
    catalog_digest: 'a'.repeat(64), catalog_kind: 'flat_cli', acp_protocol_version: null, probe_error: null,
    execution_available: false, execution_block_reason: 'antigravity_execution_policy_unverified', ...overrides }
}

describe('Antigravity settings', () => {
  it('keeps discovered models informational, grouped, and execution unavailable', async () => {
    const invoke = vi.fn(async (command: RendererCommand) => command === 'core.antigravityProbe'
      ? { ok: true, value: status() }
      : { ok: false, code: 'invalid-payload', message: 'unexpected' })
    attachApi(invoke)
    render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    expect(invoke).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Проверить авторизацию' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Каталог найден; исполнение недоступно.'))
    expect(screen.getByText('CLI найден · Версия CLI 1.6.5')).toBeTruthy()
    expect(screen.getByText('Вход выполнен')).toBeTruthy()
    const details = screen.getByText('Диагностика').closest('details') as HTMLDetailsElement
    expect(details.open).toBe(false)
    details.open = true
    const catalog = within(details).getByRole('region', { name: 'Модели Antigravity' })
    expect(catalog.textContent).toContain('Carbon / Medium')
    const variants = within(catalog).getByText('4 Pro').parentElement
    expect(variants?.textContent).toContain('Low · High')
    expect(screen.queryByRole('combobox', { name: 'Модели Antigravity' })).toBeNull()
    expect(details.textContent).toContain('antigravity_execution_policy_unverified')
    expect(details.textContent).toContain('gemini-4-carbon-medium')
    expect(screen.queryByRole('button', { name: 'Войти через ChatGPT' })).toBeNull()
    expect(invoke.mock.calls.map(call => call[0])).toEqual(['core.antigravityProbe'])
    expect(invoke.mock.calls.some(call => call[0] === 'core.startTask')).toBe(false)
  })

  it('shows signed-out status without offering a login action', async () => {
    const invoke = vi.fn(async () => ({ ok: true, value: status({ login_status: 'signed_out' }) }))
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    fireEvent.click(screen.getByRole('button', { name: 'Проверить авторизацию' }))
    expect(await screen.findByText('Вход не выполнен')).toBeTruthy()
    expect(invoke).toHaveBeenCalledTimes(1)
  })

  it('keeps the unsupported-version restriction and does not enable the pilot', async () => {
    const invoke = vi.fn(async () => ({ ok: true, value: status({ cli_version: '1.6.8', login_status: 'unknown' }) }))
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    fireEvent.click(screen.getByRole('button', { name: 'Проверить авторизацию' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Версия CLI не поддерживается.'))
    const details = screen.getByText('Диагностика').closest('details') as HTMLDetailsElement
    expect(details.open).toBe(false)
    expect(details.textContent).toContain('Carbon / Medium')
    expect(screen.getByText('Статус входа неизвестен')).toBeTruthy()
    expect(screen.queryByRole('combobox', { name: 'Модели Antigravity' })).toBeNull()
  })

  it('keeps busy, cleanup-unconfirmed, and not-installed probe errors concise', async () => {
    let result: unknown = { ok: true, value: status({ installed: false, cli_version: null, login_status: 'unknown', models: [], catalog_digest: null, probe_error: 'busy' }) }
    const invoke = vi.fn(async () => result)
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    const check = screen.getByRole('button', { name: 'Проверить авторизацию' })
    fireEvent.click(check)
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Проверка уже выполняется.'))
    result = { ok: true, value: status({ installed: false, cli_version: null, login_status: 'unknown', models: [], catalog_digest: null, probe_error: 'cleanup_unconfirmed' }) }
    fireEvent.click(check)
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Процесс проверки не завершён; повторная проверка заблокирована.'))
    result = { ok: true, value: status({ installed: false, cli_version: null, login_status: 'unknown', models: [], catalog_digest: null, probe_error: 'not_installed' }) }
    fireEvent.click(check)
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('CLI не найден.'))
  })

  it('does not probe while disconnected or without project scope', () => {
    const invoke = vi.fn(async () => ({ ok: false }))
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    const { rerender } = render(<AntigravityPanel connection="reconnecting" workspace="C:\\work\\repo" />)
    expect(screen.getByRole('status').textContent).toContain('Core не подключён.')
    expect((screen.getByRole('button', { name: 'Проверить авторизацию' }) as HTMLButtonElement).disabled).toBe(true)
    rerender(<AntigravityPanel connection="connected" workspace={null} />)
    expect(screen.getByRole('status').textContent).toContain('Открой зарегистрированный проект')
    expect(invoke).not.toHaveBeenCalled()
  })

  it('ignores metadata returned for a stale project after scope changes', async () => {
    const pending: Array<(value: unknown) => void> = []
    const invoke = vi.fn(() => new Promise<unknown>(resolve => pending.push(resolve)))
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    const view = render(<AntigravityPanel connection="connected" workspace="C:\\work\\one" />)
    const check = screen.getByRole('button', { name: 'Проверить авторизацию' })
    fireEvent.click(check)
    view.rerender(<AntigravityPanel connection="connected" workspace="C:\\work\\two" />)
    fireEvent.click(screen.getByRole('button', { name: 'Проверить авторизацию' }))
    pending[1]?.({ ok: true, value: status() })
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Каталог найден; исполнение недоступно.'))
    pending[0]?.({ ok: true, value: status({ cli_version: '1.6.8', login_status: 'unknown' }) })
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Каталог найден; исполнение недоступно.'))
    expect(invoke).toHaveBeenCalledTimes(2)
  })

  it('localizes the compact unavailable state in English', async () => {
    setAppLocale('en')
    const invoke = vi.fn(async () => ({ ok: true, value: status() }))
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    fireEvent.click(screen.getByRole('button', { name: 'Check authorization' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Catalog found; execution is unavailable.'))
    expect(screen.getByText('CLI detected · CLI version 1.6.5')).toBeTruthy()
    expect(screen.getByText('Signed in')).toBeTruthy()
  })
})
