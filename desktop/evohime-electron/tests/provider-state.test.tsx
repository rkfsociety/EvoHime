// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { useState } from 'react'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import type { ChatProviderMode, CommandOutcome, EvoHimeApiV1, ProviderProfileId, ProviderSummary, RendererCommand } from '../src/shared/api'
import { ChatProviderPicker } from '../src/renderer/src/ChatProviderPicker'
import { ProviderForm } from '../src/renderer/src/ProviderForm'
import { ProviderStateProvider } from '../src/renderer/src/provider-state'

const calls: Array<{ command: string; payload: unknown }> = []
let codexInstalled = false
let current: ProviderSummary

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

function summary(literouterConfigured: boolean): ProviderSummary {
  return {
    provider: 'literouter',
    model: 'deepseek-r1-0528:free',
    baseUrl: '',
    tier: 'free',
    configured: literouterConfigured,
    profiles: {
      literouter: { model: 'deepseek-r1-0528:free', baseUrl: '', tier: 'free', configured: literouterConfigured },
      openai_compatible: { model: '', baseUrl: '', tier: 'free', configured: false },
      openai_responses: { model: '', baseUrl: '', tier: 'free', configured: false },
      ollama: { model: 'llama3.2', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
    }
  }
}

/** A snapshot where two vendors share the OpenAI-compatible transport. */
function summaryWithCompatibleProfiles(): ProviderSummary {
  const base = summary(true)
  return {
    ...base,
    compatibleProfiles: {
      deepseek: { model: 'deepseek-chat', baseUrl: 'https://api.deepseek.com/v1', tier: 'paid', configured: true, profileId: 'deepseek' },
      rout: { model: 'rout-chat', baseUrl: 'https://api.rout.my/v1', tier: 'free', configured: true, profileId: 'rout' },
      openai: { model: '', baseUrl: 'https://api.openai.com/v1', tier: 'paid', configured: false, profileId: 'openai' }
    }
  }
}

beforeEach(() => {
  calls.length = 0
  codexInstalled = false
  current = summary(false)
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'provider.get') return ok(current)
      if (command === 'provider.save') {
        current = summary(true)
        return ok({ summary: current, restarted: true })
      }
      if (command === 'provider.saveLiteRouterKey') {
        current = {
          ...summary(true),
          liteRouterKeys: [{ id: 'key-1', name: 'Test account', selected: true }]
        }
        return ok({ summary: current, restarted: true })
      }
      if (command === 'codex.getStatus') {
        return ok({ installed: codexInstalled, installing: false, loggingIn: false, available: false, loggedIn: false, selectedModel: '', models: [], rateLimits: [], lastUpdatedMs: 1, error: 'Проверка Codex временно не выполнена.' })
      }
      return ok({ accepted: true })
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})

afterEach(() => cleanup())

describe('shared provider state', () => {
  it('selects Antigravity locally and returns to the previous provider without changing API settings', async () => {
    const changes: string[] = []
    function ChatPickerHarness(): React.JSX.Element {
      const [provider, setProvider] = useState<ChatProviderMode>('ollama')
      const [native, setNative] = useState(false)
      return <ChatProviderPicker perChat connection="connected" value={provider}
        onChange={(next) => { changes.push(next); setProvider(next) }}
        nativeSelected={native} nativeAvailable onNativeChange={setNative} />
    }
    render(<ProviderStateProvider><ChatPickerHarness /></ProviderStateProvider>)

    const picker = await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
    await userEvent.selectOptions(picker, 'antigravity_cli')
    expect((picker as HTMLSelectElement).value).toBe('antigravity_cli')
    expect(changes).toEqual([])
    expect(calls.some(call => call.command === 'provider.select')).toBe(false)
    await userEvent.selectOptions(picker, 'ollama')
    expect((picker as HTMLSelectElement).value).toBe('ollama')
    expect(changes).toEqual(['ollama'])
    expect(calls.some(call => call.command === 'provider.select')).toBe(false)
  })

  it('keeps the Antigravity route visible but unavailable when native admission is absent', async () => {
    function ChatPickerHarness(): React.JSX.Element {
      return <ChatProviderPicker perChat connection="connected" value="ollama" onChange={() => undefined}
        nativeUnavailableReason="Нужен обычный чат зарегистрированного проекта." onNativeChange={() => undefined} />
    }
    render(<ProviderStateProvider><ChatPickerHarness /></ProviderStateProvider>)
    const option = await screen.findByRole('option', { name: /Antigravity CLI · Carbon \/ Medium — Нужен обычный чат зарегистрированного проекта/ })
    expect((option as HTMLOptionElement).disabled).toBe(true)
  })

  it('does not add a native option for provider pickers without a native callback', async () => {
    render(<ProviderStateProvider><ChatProviderPicker perChat connection="connected" value="ollama" onChange={() => undefined} /></ProviderStateProvider>)
    await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
    expect(screen.queryByRole('option', { name: /Antigravity CLI · Carbon \/ Medium/ })).toBeNull()
  })

  it('updates the chat provider list immediately after settings save', async () => {
    const selected: string[] = []
    function ChatPickerHarness(): React.JSX.Element {
      const [provider, setProvider] = useState<ChatProviderMode>('ollama')
      return <ChatProviderPicker connection="connected" value={provider} onChange={(next) => { selected.push(next); setProvider(next) }} />
    }

    render(
      <ProviderStateProvider>
        <ProviderForm />
        <ChatPickerHarness />
      </ProviderStateProvider>
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Подключить LiteRouter' }))
    await userEvent.type(screen.getByLabelText('Название ключа'), 'Test account')
    await userEvent.type(screen.getByLabelText('Ключ API'), 'lr-test-key')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить', exact: true }))

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'provider.saveLiteRouterKey',
        payload: { name: 'Test account', apiKey: 'lr-test-key' }
      })
    })
    expect(await screen.findByRole('option', { name: 'Test account' })).toBeTruthy()

    const picker = screen.getByRole('combobox', { name: 'Исполнитель задачи' })
    await waitFor(() => {
      expect(picker.querySelector('option[value="literouter"]')).toBeTruthy()
    })
    expect(picker.querySelector('option[value="ollama"]')).toBeTruthy()
    expect((picker as HTMLSelectElement).value).toBe('literouter')
    expect(selected).toContain('literouter')
    expect(calls.filter((call) => call.command === 'provider.get')).toHaveLength(1)
  })

  it('keeps an installed Codex CLI selectable after a temporary status failure', async () => {
    codexInstalled = true
    current = summary(true)
    const selected: string[] = []
    function ChatPickerHarness(): React.JSX.Element {
      const [provider, setProvider] = useState<ChatProviderMode>('ollama')
      return <ChatProviderPicker connection="connected" value={provider} onChange={(next) => { selected.push(next); setProvider(next) }} />
    }

    render(
      <ProviderStateProvider>
        <ChatPickerHarness />
      </ProviderStateProvider>
    )

    const picker = await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
    await waitFor(() => expect(picker.querySelector('option[value="codex_cli"]')).toBeTruthy())
    await userEvent.selectOptions(picker, 'codex_cli')

    await waitFor(() => {
      expect(selected).toContain('codex_cli')
      expect((picker as HTMLSelectElement).value).toBe('codex_cli')
    })
  })

  it('preserves an explicitly selected Codex route while status is unavailable and never substitutes LiteRouter', async () => {
    current = summary(true)
    const changes: ChatProviderMode[] = []
    render(
      <ProviderStateProvider>
        <ChatProviderPicker perChat connection="connected" value="codex_cli"
          onChange={(next) => changes.push(next)} />
      </ProviderStateProvider>
    )

    const picker = await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
    await waitFor(() => expect(picker.querySelector('option[value="codex_cli"]')).toBeTruthy())
    expect((picker as HTMLSelectElement).value).toBe('codex_cli')
    expect(changes).toEqual([])
    expect(calls.some(call => call.command === 'provider.select')).toBe(false)
  })

  it('offers only routes that can actually run a task', async () => {
    current = summary(false)
    render(
      <ProviderStateProvider>
        <ChatProviderPicker perChat connection="connected" value="ollama" onChange={() => undefined} />
      </ProviderStateProvider>
    )

    const picker = await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
    // LiteRouter, OpenAI-compatible and OpenAI Responses have no stored key,
    // so offering them would only produce a failing task.
    expect(picker.querySelector('option[value="literouter"]')).toBeNull()
    expect(picker.querySelector('option[value="openai_compatible"]')).toBeNull()
    expect(picker.querySelector('option[value="openai_responses"]')).toBeNull()
    expect(picker.querySelector('option[value="ollama"]')).toBeTruthy()
    // Nothing is marked as unconfigured: such routes are simply absent.
    expect(picker.textContent).not.toContain('нужен ключ')
  })

  it('explains where to configure a provider when nothing is stored yet', async () => {
    current = {
      ...summary(false),
      profiles: {
        ...summary(false).profiles,
        ollama: { model: '', baseUrl: '', tier: 'free', configured: false }
      }
    }
    render(
      <ProviderStateProvider>
        <ChatProviderPicker perChat connection="connected" value="literouter" onChange={() => undefined} />
      </ProviderStateProvider>
    )

    const picker = await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
    await waitFor(() => expect(picker.textContent).toContain('Настрой провайдера'))
    expect((picker as HTMLSelectElement).disabled).toBe(true)
  })

  it('lists each configured OpenAI-compatible vendor as its own option', async () => {
    current = summaryWithCompatibleProfiles()
    const selected: Array<{ provider: ChatProviderMode; profileId?: ProviderProfileId }> = []
    render(
      <ProviderStateProvider>
        <ChatProviderPicker
          perChat
          connection="connected"
          value="openai_compatible"
          profileId="deepseek"
          onChange={(provider, profileId) => selected.push({ provider, profileId })}
        />
      </ProviderStateProvider>
    )

    const picker = await screen.findByRole('combobox', { name: 'Исполнитель задачи' })
    await waitFor(() => expect(picker.querySelector('option[value="openai_compatible:deepseek"]')).toBeTruthy())
    expect(picker.querySelector('option[value="openai_compatible:rout"]')).toBeTruthy()
    // A profile without a stored key cannot run a task, so it is not listed.
    expect(picker.querySelector('option[value="openai_compatible:openai"]')).toBeNull()
    expect((picker as HTMLSelectElement).value).toBe('openai_compatible:deepseek')

    await userEvent.selectOptions(picker, 'openai_compatible:rout')
    await waitFor(() => expect(selected).toContainEqual({ provider: 'openai_compatible', profileId: 'rout' }))
    // The composer runs the task itself, so it must not switch the global
    // provider profile behind the user's back.
    expect(calls.some((call) => call.command === 'provider.select')).toBe(false)
  })
})
