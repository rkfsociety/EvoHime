// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { CoreEvent, EvoHimeApiV1, ProviderSummary, RendererCommand } from '../src/shared/api'
import { LiteRouterAccount, LiteRouterChatQuota, chatQuotaSnapshot, accountRouteFor, accountUsageTotals, quotaValues } from '../src/renderer/src/LiteRouterAccount'
import { ProviderStateProvider } from '../src/renderer/src/provider-state'

const calls: { command: string; payload: unknown }[] = []

const summary: ProviderSummary = {
  provider: 'literouter',
  model: 'deepseek:free',
  baseUrl: '',
  tier: 'free',
  configured: true,
  hiveApiKeyConfigured: false,
  hiveFallbackApiKeyConfigured: false,
  profiles: {
    literouter: { model: 'deepseek:free', baseUrl: '', tier: 'free', configured: true },
    openai_compatible: { model: '', baseUrl: '', tier: 'free', configured: false },
    openai_responses: { model: '', baseUrl: '', tier: 'paid', configured: false },
    ollama: { model: '', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
  },
  liteRouterKeys: [
    { id: 'first', name: 'Личный', selected: false, credentialBinding: 'credential:first' },
    { id: 'second', name: 'Работа', selected: true, credentialBinding: 'credential:second' }
  ]
}

function snapshot(overrides: Record<string, unknown> = {}): string {
  return JSON.stringify({
    fetched_at_ms: 1766400000000,
    stale: false,
    balance: {
      plan: 'pro',
      plan_billing: 'recurring',
      plan_ends_at: '2027-01-05T14:20:00+07:00',
      spendable: 25577.91,
      permanent_credit: 24890.41,
      daily: { limit: 1000, used: 312.5, remaining: 687.5, resets_at: '2026-12-13T00:00:00+07:00' },
      key: { daily_limit: null, daily_used: null, per_request_limit: 2.5 },
      free: {
        hourly: { limit: 200, remaining: 188, frees_at: null },
        four_hour: { limit: 600, remaining: 560, frees_at: null },
        per_model: []
      }
    },
    usage: {
      start: '2026-12-01',
      end: '2026-12-22',
      daily: [
        { date: '2026-12-01', requests: 9, input_tokens: 900, output_tokens: 100, credits: 9, total: 1 },
        { date: '2026-12-22', requests: 4, successful: 4, input_tokens: 80, output_tokens: 20, credits: 2, total: 0.5,
          models: [{ model: 'deepseek:free', requests: 4, input_tokens: 80, output_tokens: 20, credits: 2, total: 0.5 }] }
      ]
    },
    ...overrides
  })
}

function event(payload: string): CoreEvent {
  return { sequenceId: 1, taskId: '', eventType: 'literouter.account', payload, executionEvent: null }
}

afterEach(() => {
  cleanup()
  calls.length = 0
})

function installApi(): void {
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'provider.get') return { ok: true, value: summary }
      return { ok: true, value: { accepted: true } }
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
}

describe('LiteRouter account', () => {
  it('sums the selected usage window and maps named key routes', () => {
    const usage = {
      end: '2026-12-22',
      daily: [
        { date: '2026-12-01', requests: 9, input_tokens: 900 },
        { date: '2026-12-22', requests: 4, input_tokens: 80, credits: 2 }
      ]
    }
    expect(accountUsageTotals(usage, 7)).toEqual({ requests: 4, input_tokens: 80, credits: 2 })
    expect(accountUsageTotals(usage, 30)).toEqual({ requests: 13, input_tokens: 980, credits: 2 })
    expect(accountRouteFor(summary, summary.liteRouterKeys![1]!)).toBe('')
    expect(accountRouteFor({ ...summary, provider: 'ollama' }, summary.liteRouterKeys![1]!)).toBe('literouter')
    expect(accountRouteFor(summary, summary.liteRouterKeys![0]!)).toBe('literouter-key-first')
  })

  it('renders compact balance and quotas for the selected named key', async () => {
    installApi()
    render(
      <ProviderStateProvider>
        <LiteRouterAccount connection="connected" events={[event(snapshot())]} />
      </ProviderStateProvider>
    )
    expect(await screen.findByText('Работа')).toBeTruthy()
    expect(screen.getByText(/25[\s\u00a0]?577[.,]91/)).toBeTruthy()
    expect(screen.getByText(/687[.,]5/)).toBeTruthy()
    expect(screen.getAllByRole('progressbar')).toHaveLength(3)
    expect(screen.queryByText(/Статистика по дням/)).toBeNull()
    expect(screen.queryByText(/deepseek:free/)).toBeNull()
    expect(screen.getByText('Личный кабинет')).toBeTruthy()
    await waitFor(() => expect(calls).toContainEqual({
      command: 'core.listModelCatalog',
      payload: { mode: 'literouter_account' }
    }))
  })

  it('does not invent unknown quota values and derives only display counters', () => {
    expect(quotaValues({ limit: 200, remaining: 188 })).toMatchObject({ limit: 200, used: 12, remaining: 188, ratio: 0.06 })
    expect(quotaValues({ limit: null, remaining: null })).toMatchObject({ limit: null, used: null, remaining: null, ratio: null })
    expect(quotaValues({ limit: 50, used: 50 })).toMatchObject({ remaining: 0, ratio: 1 })
    expect(quotaValues({ limit: 0, used: 0 }).ratio).toBeNull()
  })

  it('shows stale balance errors without hiding the last snapshot', async () => {
    installApi()
    render(
      <ProviderStateProvider>
        <LiteRouterAccount
          connection="connected"
          events={[event(snapshot({ stale: true, balance_error: 'http_503' }))]}
        />
      </ProviderStateProvider>
    )
    expect(await screen.findByText(/Данные устарели/)).toBeTruthy()
    expect(screen.queryByText(/http_503/)).toBeNull()
    expect(screen.getByText(/25[\s\u00a0]?577[.,]91/)).toBeTruthy()
  })

  it('chat quota scope rejects another key, old Core events and another requested route', () => {
    const valid = event(JSON.stringify({
      requested_route: '', route: 'default', credential_binding: 'credential:second', keys: ['default', 'literouter-key-first'],
      snapshot: { fetched_at_ms: Date.now(), balance: { free: {} } }
    }))
    const other = event(JSON.stringify({
      requested_route: 'literouter-key-first', route: 'literouter-key-first', credential_binding: 'credential:first',
      keys: ['default', 'literouter-key-first'], snapshot: { balance: { free: { hourly: { remaining: 999 } } } }
    }))
    expect(chatQuotaSnapshot([other, valid], summary)).toHaveProperty('balance.free')
    expect(chatQuotaSnapshot([other], summary)).toEqual({})
    expect(chatQuotaSnapshot([event(snapshot())], summary)).toEqual({})
    const switched = { ...summary, liteRouterKeys: [
      { id: 'first', name: 'Личный', selected: true, credentialBinding: 'credential:first' },
      { id: 'second', name: 'Работа', selected: false, credentialBinding: 'credential:second' }
    ] }
    expect(chatQuotaSnapshot([valid], switched)).toEqual({})
    const replaced = { ...summary, liteRouterKeys: summary.liteRouterKeys!.map(key => key.selected
      ? { ...key, credentialBinding: 'credential:replacement' } : key) }
    expect(chatQuotaSnapshot([valid], replaced)).toEqual({})
  })

  it('renders actual account and selected-model limits separately without generation requests', async () => {
    installApi()
    const balance = {
      free: {
        hourly: { limit: 200, remaining: 188, frees_at: '2027-01-05T14:00:00+02:00' },
        four_hour: { limit: 600, remaining: 560 },
        per_model: [
          { model: 'deepseek:free', hourly: { limit: 10, remaining: 3 } },
          { model: 'other:free', hourly: { limit: 1000, remaining: 999 } }
        ]
      }
    }
    const scoped = event(JSON.stringify({
      requested_route: '', route: 'default', credential_binding: 'credential:second', keys: ['default', 'literouter-key-first'],
      snapshot: { fetched_at_ms: Date.now(), stale: false, balance }
    }))
    const props = { connection: 'connected' as const, events: [scoped], summary, model: 'deepseek:free', running: false }
    const view = render(<LiteRouterChatQuota {...props} />)
    expect(screen.getByText('Лимиты LiteRouter')).toBeTruthy()
    expect(screen.getByText('188 / 200')).toBeTruthy()
    expect(screen.getByText('560 / 600')).toBeTruthy()
    expect(screen.getByText('3 / 10')).toBeTruthy()
    expect(screen.queryByText('999 / 1 000')).toBeNull()
    expect(screen.queryByText('Восстановление: —')).toBeNull()
    await waitFor(() => expect(calls).toContainEqual({ command: 'core.listModelCatalog', payload: { mode: 'literouter_account' } }))
    expect(calls.every(call => call.command === 'core.listModelCatalog')).toBe(true)
    view.rerender(<LiteRouterChatQuota {...props} running model="other:free" />)
    expect(screen.queryByText('3 / 10')).toBeNull()
    expect(screen.getByText('Модель · час')).toBeTruthy()
    await waitFor(() => expect(calls.filter(call => call.command === 'core.listModelCatalog' && (call.payload as { mode?: string }).mode === 'literouter_account').length).toBeGreaterThanOrEqual(2))
  })

  it('refreshes read-only account data within 15 seconds and on return to the visible composer', async () => {
    installApi()
    vi.useFakeTimers()
    const view = render(<LiteRouterChatQuota connection="connected" events={[]} summary={summary} model="deepseek:free" running />)
    try {
      await act(async () => { await Promise.resolve() })
      expect(calls).toHaveLength(1)
      await act(async () => { await vi.advanceTimersByTimeAsync(15_000) })
      expect(calls).toHaveLength(2)
      await act(async () => { document.dispatchEvent(new Event('visibilitychange')) })
      expect(calls).toHaveLength(3)
      expect(calls.every(call => call.command === 'core.listModelCatalog' && (call.payload as { mode?: string }).mode === 'literouter_account')).toBe(true)
      view.unmount()
      await act(async () => { await vi.advanceTimersByTimeAsync(30_000) })
      expect(calls).toHaveLength(3)
    } finally {
      view.unmount()
      vi.useRealTimers()
    }
  })

  it('explicit account refresh requests fresh balance rather than regular cache mode', async () => {
    installApi()
    const { rerender } = render(<ProviderStateProvider>
      <LiteRouterAccount connection="connected" events={[]} />
    </ProviderStateProvider>)
    await waitFor(() => expect(calls.some(call => call.command === 'core.listModelCatalog')).toBe(true))
    rerender(<ProviderStateProvider>
      <LiteRouterAccount connection="connected" events={[event(snapshot({ fetched_at_ms: Date.now() }))]} />
    </ProviderStateProvider>)
    const button = screen.getByRole('button', { name: 'Обновить' })
    await waitFor(() => expect((button as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(button)
    await waitFor(() => expect(calls).toContainEqual({ command: 'core.listModelCatalog', payload: { mode: 'literouter_account_refresh' } }))
  })

  it('keeps only the daily credit label for fresh premium data', () => {
    installApi()
    const scoped = event(JSON.stringify({
      requested_route: '', route: 'default', credential_binding: 'credential:second', keys: ['default', 'literouter-key-first'],
      snapshot: { fetched_at_ms: Date.now(), stale: false, balance: { daily: { limit: 5000, remaining: 4895 } } }
    }))
    render(<LiteRouterChatQuota connection="connected" events={[scoped]} summary={summary} model="gpt-6-luna-stable:payg" running />)
    expect(screen.getByRole('region', { name: 'Лимиты LiteRouter' })).toBeTruthy()
    expect(screen.queryByText('Лимиты LiteRouter')).toBeNull()
    expect(screen.getByText('Дневные кредиты')).toBeTruthy()
  })

  it('marks a newly fetched but provider-stale balance as stale', () => {
    installApi()
    const scoped = event(JSON.stringify({
      requested_route: '', route: 'default', credential_binding: 'credential:second', keys: ['default', 'literouter-key-first'],
      snapshot: { fetched_at_ms: Date.now(), balance: { at: new Date(Date.now() - 300_000).toISOString(), daily: { limit: 5000, remaining: 4895 } } }
    }))
    render(<LiteRouterChatQuota connection="connected" events={[scoped]} summary={summary} model="gpt-6-luna-stable:payg" running />)
    expect(screen.getByText('Нет свежих данных')).toBeTruthy()
    expect(screen.getByText('Лимиты LiteRouter')).toBeTruthy()
  })

  it('labels old snapshots stale and leaves incompatible counters unknown', async () => {
    installApi()
    const scoped = event(JSON.stringify({
      requested_route: '', route: 'default', credential_binding: 'credential:second', keys: ['default', 'literouter-key-first'],
      snapshot: { fetched_at_ms: Date.now() - 150_000, balance: { free: { hourly: { limit: 200, remaining: 300 } } } }
    }))
    render(<LiteRouterChatQuota connection="connected" events={[scoped]} summary={summary} model="deepseek:free" running />)
    expect(screen.getByText('Нет свежих данных')).toBeTruthy()
    expect(screen.queryByText('— / 200')).toBeNull()
    expect(screen.queryByText('300 / 200')).toBeNull()
    await waitFor(() => expect(calls).toEqual([{ command: 'core.listModelCatalog', payload: { mode: 'literouter_account' } }]))
  })

})
