// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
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

describe('Antigravity settings', () => {
  it('shows the exact pilot and leaves other catalog IDs metadata-only without starting a task', async () => {
    const invoke = vi.fn(async (command: RendererCommand) => {
      if (command === 'shell.getState') return { ok: true, value: { capabilities: ['ordinary_chat_native_owner_v2', 'ordinary_chat_turn_queue'] } }
      if (command === 'core.antigravityProbe') return { ok: true, value: {
        installed: true, cli_version: '1.6.5', models: [{ id: 'gemini-4-carbon-medium' }, { id: 'catalog-model-x' }],
        catalog_digest: 'a'.repeat(64), catalog_kind: 'flat_cli', acp_protocol_version: null, probe_error: null,
        execution_available: false, execution_block_reason: 'antigravity_execution_policy_unverified'
      } }
      return { ok: false, code: 'invalid-payload', message: 'unexpected' }
    })
    attachApi(invoke)
    render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    expect(invoke).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: 'Проверить Antigravity CLI' }))
    expect(await screen.findByText(/Каталог CLI 1\.6\.5 найден/)).toBeTruthy()
    expect(screen.getByText('Метаданные не подтверждают доступность исполнения.').parentElement?.textContent).toContain('antigravity_execution_policy_unverified')
    expect(screen.getByText('gemini-4-carbon-medium').parentElement?.textContent).toContain('Carbon / Medium найден в каталоге')
    expect(screen.getByText('catalog-model-x').parentElement?.textContent).toContain('Только метаданные')
    expect(invoke.mock.calls.map(call => call[0])).toEqual(['shell.getState', 'core.antigravityProbe'])
    expect(invoke.mock.calls.some(call => call[0] === 'core.startTask')).toBe(false)
  })

  it('requires both native owner and ordinary queue capabilities and guards malformed capability metadata', async () => {
    const catalog = { installed: true, cli_version: '1.6.5', models: [{ id: 'gemini-4-carbon-medium' }],
      catalog_digest: 'c'.repeat(64), catalog_kind: 'flat_cli', acp_protocol_version: null, probe_error: null,
      execution_available: false, execution_block_reason: 'antigravity_execution_policy_unverified' }
    const capabilityFixtures: unknown[] = [
      ['ordinary_chat_native_owner_v2'],
      ['ordinary_chat_turn_queue'],
      null
    ]
    for (const capabilities of capabilityFixtures) {
      const invoke = vi.fn(async (command: RendererCommand) => command === 'shell.getState'
        ? { ok: true, value: { capabilities } }
        : { ok: true, value: catalog })
      attachApi(invoke)
      const view = render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
      fireEvent.click(screen.getByRole('button', { name: 'Проверить Antigravity CLI' }))
      expect(await screen.findByText('В этой сессии не подтверждены native owner v2 и очередь обычного чата.')).toBeTruthy()
      expect(screen.getByText('gemini-4-carbon-medium').parentElement?.textContent).toContain('Только метаданные')
      view.unmount()
    }
  })

  it('explains offline and missing-project states and does not probe either state', () => {
    const invoke = vi.fn(async () => ({ ok: false }))
    attachApi(invoke as (command: RendererCommand) => Promise<unknown>)
    const { rerender } = render(<AntigravityPanel connection="reconnecting" workspace="C:\\work\\repo" />)
    expect(screen.getByRole('status').textContent).toContain('Core не подключён')
    expect((screen.getByRole('button', { name: 'Проверить Antigravity CLI' }) as HTMLButtonElement).disabled).toBe(true)
    rerender(<AntigravityPanel connection="connected" workspace={null} />)
    expect(screen.getByRole('status').textContent).toContain('Открой зарегистрированный проект')
    expect(invoke).not.toHaveBeenCalled()
  })

  it('blocks an unsupported CLI version and reports probe contention', async () => {
    let probeResult: unknown = { ok: true, value: {
      installed: true, cli_version: '1.6.8', models: [{ id: 'gemini-4-carbon-medium' }],
      catalog_digest: 'b'.repeat(64), catalog_kind: 'flat_cli', acp_protocol_version: null, probe_error: null,
      execution_available: false, execution_block_reason: 'antigravity_execution_policy_unverified'
    } }
    const invoke = vi.fn(async (command: RendererCommand) => command === 'shell.getState'
      ? { ok: true, value: { capabilities: ['ordinary_chat_native_owner_v2', 'ordinary_chat_turn_queue'] } }
      : probeResult)
    attachApi(invoke)
    const { rerender } = render(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    fireEvent.click(screen.getByRole('button', { name: 'Проверить Antigravity CLI' }))
    expect(await screen.findByText(/Версия CLI не поддерживается: 1\.6\.8/)).toBeTruthy()
    expect(screen.getByText('gemini-4-carbon-medium').parentElement?.textContent).toContain('Только метаданные')
    probeResult = { ok: true, value: {
      installed: false, cli_version: null, models: [], catalog_digest: null, catalog_kind: 'flat_cli',
      acp_protocol_version: null, probe_error: 'busy', execution_available: false,
      execution_block_reason: 'antigravity_execution_policy_unverified'
    } }
    rerender(<AntigravityPanel connection="connected" workspace="C:\\work\\repo" />)
    fireEvent.click(screen.getByRole('button', { name: 'Проверить Antigravity CLI' }))
    expect((await screen.findByRole('status')).textContent).toContain('Проверка метаданных уже выполняется.')
    probeResult = { ok: true, value: {
      installed: false, cli_version: null, models: [], catalog_digest: null, catalog_kind: 'flat_cli',
      acp_protocol_version: null, probe_error: 'cleanup_unconfirmed', execution_available: false,
      execution_block_reason: 'antigravity_execution_policy_unverified'
    } }
    fireEvent.click(screen.getByRole('button', { name: 'Проверить Antigravity CLI' }))
    expect((await screen.findByRole('status')).textContent).toContain('Завершение процесса проверки не подтверждено; повторная проверка заблокирована.')
    probeResult = { ok: true, value: {
      installed: false, cli_version: null, models: [], catalog_digest: null, catalog_kind: 'flat_cli',
      acp_protocol_version: null, probe_error: 'not_installed', execution_available: false,
      execution_block_reason: 'antigravity_execution_policy_unverified'
    } }
    fireEvent.click(screen.getByRole('button', { name: 'Проверить Antigravity CLI' }))
    expect((await screen.findByRole('status')).textContent).toContain('Antigravity CLI не найден.')
  })

  it('localizes the native CLI notice in English', () => {
    setAppLocale('en')
    render(<AntigravityPanel connection="connected" workspace={null} />)
    expect(screen.getByRole('heading', { name: 'Antigravity CLI' })).toBeTruthy()
    expect(screen.getByText('This is a local CLI executor. It is not an API provider and does not use an API key.')).toBeTruthy()
  })
})
