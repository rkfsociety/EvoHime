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

    const key = await screen.findByLabelText('Ключ API')
    await userEvent.type(key, 'lr-test-key')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить ключ и применить' }))

    const picker = screen.getByRole('combobox', { name: 'Провайдер задачи' })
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

    const picker = await screen.findByRole('combobox', { name: 'Провайдер задачи' })
    await waitFor(() => expect(picker.querySelector('option[value="codex_cli"]')).toBeTruthy())
    await userEvent.selectOptions(picker, 'codex_cli')

    await waitFor(() => {
      expect(selected).toContain('codex_cli')
      expect((picker as HTMLSelectElement).value).toBe('codex_cli')
    })
  })

  it('offers every transport, not only the ones configured in settings', async () => {
    current = summary(false)
    render(
      <ProviderStateProvider>
        <ChatProviderPicker perChat connection="connected" value="literouter" onChange={() => undefined} />
      </ProviderStateProvider>
    )

    const picker = await screen.findByRole('combobox', { name: 'Провайдер задачи' })
    expect(picker.querySelector('option[value="openai_compatible"]')).toBeTruthy()
    expect(picker.querySelector('option[value="openai_responses"]')).toBeTruthy()
    // A route without a stored key stays selectable and says what is missing.
    const unconfigured = picker.querySelector('option[value="literouter"]')
    expect(unconfigured?.textContent).toContain('нужен ключ')
    expect(picker.querySelector('option[value="ollama"]')?.textContent).not.toContain('нужен ключ')
  })

  it('lists each stored OpenAI-compatible vendor as its own option', async () => {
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

    const picker = await screen.findByRole('combobox', { name: 'Провайдер задачи' })
    await waitFor(() => expect(picker.querySelector('option[value="openai_compatible:deepseek"]')).toBeTruthy())
    expect(picker.querySelector('option[value="openai_compatible:rout"]')).toBeTruthy()
    expect(picker.querySelector('option[value="openai_compatible:openai"]')?.textContent).toContain('нужен ключ')
    expect((picker as HTMLSelectElement).value).toBe('openai_compatible:deepseek')

    await userEvent.selectOptions(picker, 'openai_compatible:rout')
    await waitFor(() => expect(selected).toContainEqual({ provider: 'openai_compatible', profileId: 'rout' }))
    // The composer runs the task itself, so it must not switch the global
    // provider profile behind the user's back.
    expect(calls.some((call) => call.command === 'provider.select')).toBe(false)
  })
})
