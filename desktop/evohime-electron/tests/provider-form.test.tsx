// @vitest-environment jsdom
import { cleanup, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { CommandOutcome, CoreEvent, EvoHimeApiV1, ProviderSummary, RendererCommand } from '../src/shared/api'
import { PROVIDER_PROFILE_IDS } from '../src/shared/api'
import { ProviderForm } from '../src/renderer/src/ProviderForm'
import { ProviderStateProvider } from '../src/renderer/src/provider-state'

/**
 * The credentials surface is the one place a user types a secret. These tests
 * pin that it never renders the stored value back and that a rejected write is
 * reported instead of being swallowed.
 */

const calls: { command: string; payload: unknown }[] = []
let saveOutcome: CommandOutcome<'provider.save'>
let selectOutcome: CommandOutcome<'provider.select'>
let providerGetSummary: unknown

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

beforeEach(() => {
  calls.length = 0
  providerGetSummary = {
    provider: 'literouter',
    model: 'deepseek:free',
    baseUrl: '',
    tier: 'free',
    configured: false,
    profiles: {
      literouter: { model: 'deepseek:free', baseUrl: '', tier: 'free', configured: false },
      openai_compatible: { model: '', baseUrl: '', tier: 'free', configured: false },
      openai_responses: { model: '', baseUrl: '', tier: 'free', configured: false },
      ollama: { model: '', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
    }
  }
  saveOutcome = ok({
    summary: {
      provider: 'literouter',
      model: 'deepseek:free',
      baseUrl: '',
      tier: 'free',
      configured: true
    },
    restarted: true
  })
  selectOutcome = ok({
    summary: {
      provider: 'ollama',
      model: '',
      baseUrl: 'http://127.0.0.1:11434/v1',
      tier: 'free',
      configured: true
    },
    restarted: true
  })
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'provider.get') {
        return ok(providerGetSummary)
      }
      if (command === 'provider.select') return selectOutcome
      return saveOutcome
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})

afterEach(() => cleanup())

function renderProviderForm(events: readonly CoreEvent[] = []): void {
  render(
    <ProviderStateProvider>
      <ProviderForm events={events} />
    </ProviderStateProvider>
  )
}

function configuredLiteRouter(): void {
  const summary = providerGetSummary as ProviderSummary
  providerGetSummary = {
    ...summary, configured: true,
    profiles: { ...summary.profiles, literouter: { ...summary.profiles.literouter, configured: true } },
    liteRouterKeys: [{ id: 'key-1', name: 'Работа', selected: true }]
  }
}
async function openModelSettings(): Promise<void> {
  const summary = await screen.findByText('Расширенные настройки моделей')
  if (!(summary.parentElement as HTMLDetailsElement).open) await userEvent.click(summary)
}

describe('provider form', () => {
  it('explains that provider activation does not confirm no-cost access', async () => {
    providerGetSummary = {
      provider: 'openai_compatible',
      model: 'author/model:free',
      baseUrl: 'https://openrouter.ai/api/v1',
      tier: 'free',
      configured: true,
      profileId: 'openrouter'
    }
    renderProviderForm([{
      sequenceId: 3,
      taskId: '',
      eventType: 'free_access.probe',
      payload: JSON.stringify({
        state: 'activation_required',
        strict_eligible: false,
        failure_code: 'activation_required',
        redacted: true
      })
    }])

    expect(await screen.findByText(/требует активацию или смену плана/i)).toBeTruthy()
    expect(screen.getByText(/бесплатность запроса не подтверждена/i)).toBeTruthy()
  })

  it('shows the Core-owned catalog state without exposing credentials', async () => {
    renderProviderForm([{
      sequenceId: 1,
      taskId: '',
      eventType: 'model.catalog',
      payload: JSON.stringify({
        provider_catalog: {
          provider: { credential_status: 'configured' },
          catalog: { state: 'stale' }
        }
      })
    }])

    expect(await screen.findByText(/показан кэш каталога, маршрутизация остановлена/i)).toBeTruthy()
    expect(screen.queryByText(/api.?key|secret/i)).toBeNull()
  })

  it('explains a typed model-not-found catalog outcome', async () => {
    renderProviderForm([{
      sequenceId: 2,
      taskId: '',
      eventType: 'model.catalog',
      payload: JSON.stringify({
        provider_catalog: {
          provider: { credential_status: 'configured' },
          catalog: { state: 'unavailable', failure_code: 'model_not_found' }
        }
      })
    }])

    expect(await screen.findByText(/модель не найдена у провайдера/i)).toBeTruthy()
  })

  it('imports a named key once, never echoes it, and keeps model settings separate', async () => {
    saveOutcome = ok({
      summary: { provider: 'literouter', model: 'deepseek:free', baseUrl: '', tier: 'free', configured: true,
        liteRouterKeys: [{ id: 'key-1', name: 'Работа', selected: true }] },
      restarted: false
    })
    renderProviderForm()
    expect(await screen.findByText('Ключ не задан')).toBeTruthy()
    expect(screen.queryByLabelText('Ключ API')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Подключить LiteRouter' }))
    const field = screen.getByLabelText('Ключ API') as HTMLInputElement
    expect(field.type).toBe('password')
    await userEvent.type(screen.getByLabelText('Название ключа'), 'Работа')
    await userEvent.type(field, 'sk-secret-value')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить', exact: true }))
    expect(calls.find((call) => call.command === 'provider.saveLiteRouterKey')?.payload).toEqual({ name: 'Работа', apiKey: 'sk-secret-value' })
    expect(calls.some((call) => call.command === 'provider.save')).toBe(false)
    expect(await screen.findByText('Ключ сохранён. Подключение проверяется отдельно.')).toBeTruthy()
    expect(screen.queryByLabelText('Ключ API')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: 'Изменить ключ' }))
    expect((screen.getByLabelText('Ключ API') as HTMLInputElement).value).toBe('')
  })

  it('saves disabled per-model request limits by default and lets the user enable them', async () => {
    configuredLiteRouter()
    renderProviderForm()
    // Wait until the stored summary is applied: the active model card and the
    // wildcard card are both present afterwards.
    await openModelSettings()
    await waitFor(() => {
      expect((screen.getAllByLabelText('ID модели') as HTMLSelectElement[]).map((field) => field.value))
        .toEqual(['deepseek:free', '*'])
    })
    const modelFields = screen.getAllByLabelText('ID модели') as HTMLSelectElement[]
    const perModelIndex = modelFields.findIndex((field) => field.value === 'deepseek:free')
    const perModelToggle = screen.getByRole('checkbox', { name: /Включить лимиты для этой модели/i }) as HTMLInputElement
    expect(perModelToggle.checked).toBe(false)
    await userEvent.click(perModelToggle)
    const rpm = screen.getAllByLabelText('RPM')[perModelIndex] as HTMLInputElement
    await userEvent.clear(rpm)
    await userEvent.type(rpm, '12')
    const tpm = screen.getAllByLabelText('TPM')[perModelIndex] as HTMLInputElement
    await userEvent.clear(tpm)
    await userEvent.type(tpm, '12000')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить настройки моделей' }))
    const save = calls.find((call) => call.command === 'provider.save')
    expect((save?.payload as { modelRateLimits: Record<string, unknown> }).modelRateLimits['deepseek:free']).toEqual({
      enabled: true, rpm: 12, rph: 0, rp4h: 0, tpm: 12000, rpd: 0
    })
  })

  it('does not bring back the deleted active-model card after saving', async () => {
    configuredLiteRouter()
    renderProviderForm()
    await openModelSettings()
    await waitFor(() => {
      expect((screen.getAllByLabelText('ID модели') as HTMLSelectElement[]).map((field) => field.value))
        .toEqual(['deepseek:free', '*'])
    })
    // Remove the convenience card for the active model: the wildcard card has
    // its own delete button, so pick the one inside the per-model card.
    const perModelCard = screen.getAllByLabelText('ID модели')[0].closest('.provider-form__model-card') as HTMLElement
    await userEvent.click(within(perModelCard).getByRole('button', { name: 'Удалить' }))
    expect((screen.getAllByLabelText('ID модели') as HTMLSelectElement[]).map((field) => field.value))
      .toEqual(['*'])
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить настройки моделей' }))
    expect(await screen.findByText(/Core перезапущен/)).toBeTruthy()
    expect(
      (calls.find((call) => call.command === 'provider.save')?.payload as { removedModelLimitCards?: string[] })
        .removedModelLimitCards
    ).toEqual(['deepseek:free'])
    // The store echoes the persisted removal marker back, and the convenience
    // card must stay deleted instead of being re-inserted after every save.
    saveOutcome = ok({
      summary: {
        provider: 'literouter',
        model: 'deepseek:free',
        baseUrl: '',
        tier: 'free',
        configured: true,
        removedModelLimitCards: ['deepseek:free']
      },
      restarted: true
    })
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить настройки моделей' }))
    expect(await screen.findByText(/Core перезапущен/)).toBeTruthy()
    expect((screen.getAllByLabelText('ID модели') as HTMLSelectElement[]).map((field) => field.value))
      .toEqual(['*'])
  })

  it('keeps the removed active-model card hidden after the form is reopened', async () => {
    // The store persists the removal marker; reopening the settings tab mounts
    // a fresh form whose summary must keep the convenience card hidden.
    providerGetSummary = {
      provider: 'literouter',
      model: 'deepseek:free',
      baseUrl: '',
      tier: 'free',
      configured: true,
      profiles: {
        literouter: { model: 'deepseek:free', baseUrl: '', tier: 'free', configured: true },
        openai_compatible: { model: '', baseUrl: '', tier: 'free', configured: false },
        openai_responses: { model: '', baseUrl: '', tier: 'free', configured: false },
        ollama: { model: '', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
      },
      removedModelLimitCards: ['deepseek:free']
    }
    renderProviderForm()
    await openModelSettings()
    await waitFor(() => {
      expect((screen.getAllByLabelText('ID модели') as HTMLSelectElement[]).map((field) => field.value))
        .toEqual(['*'])
    })
    // The wildcard card stays: it carries the provider-wide settings.
    expect(screen.queryByRole('button', { name: 'Удалить' })).toBeNull()
  })

  it('offers per-model limits from the selected provider catalog instead of a text input', async () => {
    renderProviderForm([{
      sequenceId: 4,
      taskId: '',
      eventType: 'model.catalog',
      payload: JSON.stringify({ models: ['deepseek:free', 'qwen:free'] })
    }])

    await openModelSettings()
    await waitFor(() => {
      expect((screen.getAllByLabelText('ID модели') as HTMLSelectElement[]).map((field) => field.value))
        .toEqual(['deepseek:free', '*'])
    })
    const model = screen.getAllByLabelText('ID модели')[0] as HTMLSelectElement
    expect(model.tagName).toBe('SELECT')
    expect(Array.from(model.options).map((option) => option.value)).toEqual(['deepseek:free', 'qwen:free'])
    expect(screen.queryByRole('textbox', { name: 'ID модели' })).toBeNull()

    await userEvent.selectOptions(model, 'qwen:free')
    expect(model.value).toBe('qwen:free')
  })

  it('offers manual minimum request pacing with automatic RPM as the default', async () => {
    renderProviderForm()
    expect(await screen.findByLabelText('Провайдер')).toBeTruthy()
    expect(screen.getByText('Пауза между запросами')).toBeTruthy()
  })

  it('keeps the provider settings block free of a separate coding-engine switch', async () => {
    renderProviderForm()
    expect(await screen.findByLabelText('Провайдер')).toBeTruthy()
    expect(screen.queryByLabelText('Движок coding-задач')).toBeNull()
  })

  it('lists every vendor directly in one provider selector', async () => {
    renderProviderForm()

    const provider = (await screen.findByLabelText('Провайдер')) as HTMLSelectElement
    const values = Array.from(provider.options, (option) => option.value)
    expect(values).toEqual(['literouter', ...PROVIDER_PROFILE_IDS, 'openai_responses', 'ollama'])
    expect(screen.queryByLabelText('Профиль провайдера')).toBeNull()
  })

  it('automatically selects, persists and applies a configured provider', async () => {
    renderProviderForm()

    const provider = await screen.findByLabelText('Провайдер')
    await userEvent.selectOptions(provider, 'ollama')

    await waitFor(() => expect(calls).toContainEqual({ command: 'provider.select', payload: { provider: 'ollama' } }))
    expect(calls.some((call) => call.command === 'provider.save')).toBe(false)
    expect(await screen.findByText(/Провайдер выбран и сохранён/)).toBeTruthy()
    expect(screen.getByText('Локальный провайдер')).toBeTruthy()
  })

  it('restores a separately saved compatible vendor key status when switching vendors', async () => {
    providerGetSummary = {
      provider: 'openai_compatible',
      model: 'llama-groq',
      baseUrl: 'https://api.groq.com/openai/v1',
      tier: 'paid',
      configured: true,
      profileId: 'groq',
      profiles: {
        literouter: { model: '', baseUrl: '', tier: 'free', configured: false },
        openai_compatible: {
          model: 'llama-groq', baseUrl: 'https://api.groq.com/openai/v1', tier: 'paid', configured: true, profileId: 'groq'
        },
        openai_responses: { model: '', baseUrl: '', tier: 'free', configured: false },
        ollama: { model: '', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
      },
      compatibleProfiles: {
        groq: { model: 'llama-groq', baseUrl: 'https://api.groq.com/openai/v1', tier: 'paid', configured: true, profileId: 'groq' },
        deepseek: { model: 'deepseek-chat', baseUrl: 'https://api.deepseek.com/v1', tier: 'paid', configured: true, profileId: 'deepseek' }
      }
    }
    selectOutcome = ok({
      summary: {
        provider: 'openai_compatible',
        model: 'deepseek-chat',
        baseUrl: 'https://api.deepseek.com/v1',
        tier: 'paid',
        configured: true,
        profileId: 'deepseek',
        profiles: (providerGetSummary as unknown as ProviderSummary).profiles,
        compatibleProfiles: (providerGetSummary as unknown as ProviderSummary).compatibleProfiles
      },
      restarted: true
    })
    renderProviderForm()

    const provider = await screen.findByLabelText('Провайдер')
    await userEvent.selectOptions(provider, 'deepseek')

    await waitFor(() => expect(calls).toContainEqual({
      command: 'provider.select',
      payload: { provider: 'openai_compatible', profileId: 'deepseek' }
    }))
    expect(await screen.findByText('Ключ сохранён')).toBeTruthy()
    expect((screen.getByLabelText('Адрес API') as HTMLInputElement).value).toBe('https://api.deepseek.com/v1')
  })

  it('selects a vendor profile and requests a Cloudflare account ID separately from its token', async () => {
    selectOutcome = ok({
      summary: {
        provider: 'openai_compatible',
        model: '',
        baseUrl: 'https://api.openai.com/v1',
        tier: 'free',
        configured: false,
        profileId: 'openai',
        profiles: {
          openai_compatible: {
            model: '', baseUrl: 'https://api.openai.com/v1', tier: 'free', configured: false, profileId: 'openai'
          }
        }
      },
      restarted: true
    })
    renderProviderForm()

    await userEvent.selectOptions(await screen.findByLabelText('Провайдер'), 'cloudflare_workers_ai')
    await userEvent.type(await screen.findByLabelText('Cloudflare Account ID'), '0123456789abcdef0123456789abcdef')
    expect((screen.getByLabelText('Адрес API') as HTMLInputElement).disabled).toBe(true)
    await userEvent.type(screen.getByLabelText('Ключ API'), 'cf-token')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить ключ и применить' }))

    await waitFor(() => expect(calls).toContainEqual({
      command: 'provider.save',
      payload: expect.objectContaining({
        provider: 'openai_compatible',
        profileId: 'cloudflare_workers_ai',
        accountId: '0123456789abcdef0123456789abcdef',
        baseUrl: ''
      })
    }))
  })

  it('requires a one-shot warning before requesting an OpenRouter free-access probe', async () => {
    const openrouterProfiles = {
      literouter: { model: '', baseUrl: '', tier: 'free', configured: false },
      openai_compatible: {
        model: 'author/model:free',
        baseUrl: 'https://openrouter.ai/api/v1',
        tier: 'free',
        configured: true,
        profileId: 'openrouter'
      },
      openai_responses: { model: '', baseUrl: '', tier: 'free', configured: false },
      ollama: { model: '', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
    }
    providerGetSummary = {
      provider: 'literouter',
      model: '',
      baseUrl: '',
      tier: 'free',
      configured: false,
      profiles: openrouterProfiles
    }
    selectOutcome = ok({
      summary: {
        provider: 'openai_compatible',
        model: 'author/model:free',
        baseUrl: 'https://openrouter.ai/api/v1',
        tier: 'free',
        configured: true,
        profileId: 'openrouter',
        profiles: openrouterProfiles
      },
      restarted: true
    })
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(true)
    renderProviderForm()

    await userEvent.selectOptions(await screen.findByLabelText('Провайдер'), 'openrouter')
    const probe = await screen.findByRole('button', { name: 'Проверить текущую модель' })
    await userEvent.click(probe)

    expect(confirm).toHaveBeenCalledOnce()
    expect(calls).toContainEqual({
      command: 'provider.verifyFreeAccess',
      payload: { modelId: 'author/model:free', confirmPossibleCost: true }
    })
    expect(await screen.findByText(/Проверка выполняется/)).toBeTruthy()
    confirm.mockRestore()
  })

  it('verifies RouteMy prices through a distinct catalog-only command and requires exact current observation', async () => {
    providerGetSummary = {
      provider:'openai_compatible', profileId:'rout', configured:true,
      model:'qwen/qwen4-35b', baseUrl:'https://api.rout.my/v1', tier:'free'
    }
    const confirm=vi.spyOn(window,'confirm').mockReturnValue(true)
    const result=render(<ProviderStateProvider><ProviderForm events={[]}/></ProviderStateProvider>)
    const button=await screen.findByRole('button',{name:'Проверить цену модели'})
    expect((button as HTMLButtonElement).disabled).toBe(false)
    await userEvent.click(button)
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining('Запрос к модели не отправляется'))
    expect(calls).toContainEqual({command:'provider.verifyCatalogFreeAccess',payload:{modelId:'qwen/qwen4-35b',confirmCatalogCheck:true}})
    expect(calls.some(call=>call.command==='provider.verifyFreeAccess')).toBe(false)
    const expiry=Date.now()+45_000
    const event=(sequenceId:number,profileId:string,probeKind:string):CoreEvent=>({
      sequenceId,taskId:'',eventType:'free_access.probe',
      payload:JSON.stringify({profile_id:profileId,probe_kind:probeKind,model:'qwen/qwen4-35b',strict_eligible:true,state:'verified_free',expires_at_ms:expiry,redacted:true})
    })
    result.rerender(<ProviderStateProvider><ProviderForm events={[event(1,'openrouter','semantic_completion')]}/></ProviderStateProvider>)
    expect(screen.queryByText(/Каталог RouteMy сообщил нулевые цены/)).toBeNull()
    result.rerender(<ProviderStateProvider><ProviderForm events={[event(2,'rout','catalog_only')]}/></ProviderStateProvider>)
    expect(await screen.findByText(/Каталог RouteMy сообщил нулевые цены/)).toBeTruthy()
    expect(screen.getByText(/не гарантирует отсутствие будущих расходов/)).toBeTruthy()
    expect(screen.queryByText(/Evidence сохранено на 24 часа/)).toBeNull()
    await userEvent.type(screen.getByLabelText('Ключ API'),'new-unsaved-key')
    expect((button as HTMLButtonElement).disabled).toBe(true)
    confirm.mockRestore()
  })

  it('keeps RouteMy catalog checks disabled by default and requires separate persistent consent', async () => {
    renderProviderForm()
    await userEvent.selectOptions(await screen.findByLabelText('Провайдер'),'rout')
    const policy=screen.getByLabelText('Как собирать данные') as HTMLSelectElement
    expect(policy.value).toBe('disabled')
    expect(screen.getByText('Маршрутизация по evidence')).toBeTruthy()
    await userEvent.selectOptions(policy,'on_first_use')
    await userEvent.type(screen.getByLabelText('Ключ API'),'sk-test-rout')
    const save=screen.getByRole('button',{name:'Сохранить ключ и применить'}) as HTMLButtonElement
    expect(save.disabled).toBe(true)
    expect(screen.getByText(/Запрос к модели не отправляется/)).toBeTruthy()
    await userEvent.click(screen.getByLabelText(/отдельно разрешаю автоматическую проверку каталога RouteMy/i))
    expect(save.disabled).toBe(false)
    await userEvent.click(save)
    expect(calls).toContainEqual(expect.objectContaining({command:'provider.save',payload:expect.objectContaining({
      provider:'openai_compatible',profileId:'rout',freeAccessProbePolicy:'on_first_use',acknowledgeProbePossibleCost:true
    })}))
  })

  it('keeps an unconfigured provider selected as a local draft instead of calling provider.select', async () => {
    selectOutcome = { ok: false, code: 'invalid-payload', message: 'Сначала настрой ключ выбранного провайдера.' }
    renderProviderForm()

    const select = (await screen.findByLabelText('Провайдер')) as HTMLSelectElement
    await userEvent.selectOptions(select, 'openai_responses')

    expect(select.value).toBe('openai_responses')
    expect(calls.some((call) => call.command === 'provider.select')).toBe(false)
    expect(screen.queryByRole('alert')).toBeNull()

    await userEvent.type(screen.getByLabelText('Ключ API'), 'sk-responses-test')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить ключ и применить' }))

    await waitFor(() => expect(calls).toContainEqual({
      command: 'provider.save',
      payload: expect.objectContaining({
        provider: 'openai_responses',
        apiKey: 'sk-responses-test'
      })
    }))
  })

  it('defaults a new OpenRouter profile to automatic first-use checks and requires cost consent', async () => {
    selectOutcome = ok({
      summary: {
        provider: 'openai_compatible',
        model: 'author/model:free',
        baseUrl: 'https://api.openai.com/v1',
        tier: 'free',
        configured: true,
        profileId: 'openai',
        profiles: {
          literouter: { model: '', baseUrl: '', tier: 'free', configured: false },
          openai_compatible: {
            model: 'author/model:free', baseUrl: 'https://api.openai.com/v1', tier: 'free',
            configured: true, profileId: 'openai', freeAccessProbePolicy: 'disabled'
          },
          openai_responses: { model: '', baseUrl: '', tier: 'free', configured: false },
          ollama: { model: '', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
        },
        freeAccessRoutingMode: 'any',
        allowPaidFallback: false
      },
      restarted: true
    })
    renderProviderForm()
    await userEvent.selectOptions(await screen.findByLabelText('Провайдер'), 'openrouter')
    expect((screen.getByLabelText('Как собирать данные') as HTMLSelectElement).value).toBe('on_first_use')
    const save = screen.getByRole('button', { name: 'Сохранить ключ и применить' })
    expect((save as HTMLButtonElement).disabled).toBe(true)
    await userEvent.type(screen.getByLabelText('Ключ API'), 'sk-openrouter')
    expect((save as HTMLButtonElement).disabled).toBe(true)
    await userEvent.click(screen.getByLabelText(/отдельно разрешаю автоматическую проверку/i))
    expect((save as HTMLButtonElement).disabled).toBe(false)
    await userEvent.click(save)

    expect(calls).toContainEqual(expect.objectContaining({
      command: 'provider.save',
      payload: expect.objectContaining({
        freeAccessProbePolicy: 'on_first_use',
        acknowledgeProbePossibleCost: true
      })
    }))
  })

  it('preserves an existing OpenRouter policy when returning to its saved profile', async () => {
    providerGetSummary = {
      provider: 'openai_compatible',
      model: 'author/model:free',
      baseUrl: 'https://openrouter.ai/api/v1',
      tier: 'free',
      configured: true,
      profileId: 'openrouter',
      profiles: {
        openai_compatible: {
          model: 'author/model:free', baseUrl: 'https://openrouter.ai/api/v1', tier: 'free',
          configured: true, profileId: 'openrouter', freeAccessProbePolicy: 'disabled'
        }
      }
    }
    renderProviderForm()

    const profile = await screen.findByLabelText('Провайдер')
    await userEvent.selectOptions(profile, 'openai')
    await userEvent.selectOptions(profile, 'openrouter')

    expect((screen.getByLabelText('Как собирать данные') as HTMLSelectElement).value).toBe('disabled')
  })

  it('surfaces a rejected write instead of reporting success', async () => {
    saveOutcome = { ok: false, code: 'invalid-payload', message: 'Адрес должен быть https.' }
    renderProviderForm()

    await userEvent.click(await screen.findByRole('button', { name: 'Подключить LiteRouter' }))
    await userEvent.type(screen.getByLabelText('Название ключа'), 'Работа')
    await userEvent.type(screen.getByLabelText('Ключ API'), 'sk-value')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить', exact: true }))

    expect(await screen.findByRole('alert')).toBeTruthy()
    expect(screen.getByText('Адрес должен быть https.')).toBeTruthy()
    expect(screen.getByText('Ключ не задан')).toBeTruthy()
  })

  it('reports when settings were saved locally without a live Core connection and when applied live', async () => {
    saveOutcome = ok({
      summary: { provider: 'literouter', model: '', baseUrl: '', tier: 'free', configured: true },
      restarted: false
    })
    configuredLiteRouter()
    renderProviderForm()

    await userEvent.click(screen.getByRole('button', { name: 'Сохранить настройки моделей' }))

    expect(await screen.findByText(/применится при следующем подключении Core/)).toBeTruthy()

    saveOutcome = ok({
      summary: { provider: 'literouter', model: '', baseUrl: '', tier: 'free', configured: true },
      restarted: false,
      appliedLive: true
    })
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить настройки моделей' }))
    expect(await screen.findByText(/Новые настройки применятся в новой сессии, текущая работа не прервана/)).toBeTruthy()
  })

  it('shows the free/paid tier selector only for LiteRouter', async () => {
    renderProviderForm()

    const profile = await screen.findByLabelText('Провайдер')
    expect(screen.queryByText('Какие модели показывать')).toBeTruthy()

    await userEvent.selectOptions(profile, 'deepseek')
    expect(screen.queryByText('Какие модели показывать')).toBeNull()

    await userEvent.selectOptions(profile, 'openai_responses')
    expect(screen.queryByText('Какие модели показывать')).toBeNull()

    await userEvent.selectOptions(profile, 'literouter')
    expect(screen.queryByText('Какие модели показывать')).toBeTruthy()
  })

  it('keeps pacing visible while hiding irrelevant free-access evidence', async () => {
    renderProviderForm()

    const provider = await screen.findByLabelText('Провайдер')
    expect(screen.getByText('Пауза между запросами')).toBeTruthy()
    expect(screen.queryByText('Проверка бесплатного доступа')).toBeNull()
    expect(screen.queryByText('Маршрутизация по evidence')).toBeNull()

    await userEvent.selectOptions(provider, 'deepseek')
    expect(screen.queryByText('Проверка бесплатного доступа')).toBeNull()
    expect(screen.queryByText('Маршрутизация по evidence')).toBeNull()
    expect(screen.getByText('Пауза между запросами')).toBeTruthy()

    await userEvent.selectOptions(provider, 'openrouter')
    expect(await screen.findByText('Проверка бесплатного доступа')).toBeTruthy()
    expect(screen.getByText('Маршрутизация по evidence')).toBeTruthy()
  })

  it('keeps a non-default routing mode visible so it can be undone', async () => {
    providerGetSummary = {
      provider: 'literouter',
      model: '',
      baseUrl: '',
      tier: 'free',
      configured: false,
      freeAccessRoutingMode: 'free_only'
    }
    renderProviderForm()

    expect(await screen.findByText('Маршрутизация по evidence')).toBeTruthy()
    expect((screen.getByLabelText('Режим') as HTMLSelectElement).value).toBe('free_only')
  })

  it('restores saved manual pacing for the selected provider', async () => {
    providerGetSummary = {
      provider: 'openai_compatible',
      model: 'deepseek-chat',
      baseUrl: 'https://api.deepseek.com/v1',
      tier: 'paid',
      configured: true,
      profileId: 'deepseek',
      profiles: {
        openai_compatible: {
          model: 'deepseek-chat', baseUrl: 'https://api.deepseek.com/v1', tier: 'paid',
          configured: true, profileId: 'deepseek',
          requestPacing: { enabled: true, intervalMs: 4321, freeIntervalMs: 18948 }
        }
      }
    }
    renderProviderForm()

    // Wait for the saved provider summary to hydrate the pacing controls,
    // not the always-present provider select.
    const interval = await screen.findByLabelText('Минимальный интервал, мс')
    expect((interval as HTMLInputElement).value).toBe('4321')
    expect((screen.getByLabelText('Минимальный интервал для бесплатных моделей, мс') as HTMLInputElement).value).toBe('18948')
    expect(screen.getByText('Пауза между запросами')).toBeTruthy()
  })

  it('provider_form_uses_schema', async () => {
    renderProviderForm()

    const provider = await screen.findByLabelText('Провайдер')
    await userEvent.selectOptions(provider, 'cloudflare_workers_ai')
    expect(await screen.findByLabelText('Cloudflare Account ID')).toBeTruthy()
    expect(screen.getByLabelText('Ключ API')).toBeTruthy()
    await openModelSettings()
    expect(screen.getByRole('group', { name: 'Лимиты запросов модели' })).toBeTruthy()

    await userEvent.selectOptions(provider, 'ollama')
    expect(screen.queryByLabelText('Ключ API')).toBeNull()
    expect(screen.queryByLabelText('Cloudflare Account ID')).toBeNull()
    // Limits are provider-agnostic user settings, so they stay available for
    // the local provider as well.
    expect(screen.getByRole('group', { name: 'Лимиты запросов модели' })).toBeTruthy()
  })

  it('provider_form_saves_model_limits', async () => {
    configuredLiteRouter()
    renderProviderForm([{
      sequenceId: 10,
      taskId: '',
      eventType: 'model.catalog',
      payload: JSON.stringify({ models: ['deepseek:free', 'qwen:free'] })
    }])

    await openModelSettings()
    await waitFor(() => {
      expect(screen.getAllByLabelText('ID модели')).toHaveLength(2)
    })

    await userEvent.click(screen.getByRole('button', { name: 'Добавить модель' }))

    const modelSelects = screen.getAllByLabelText('ID модели') as HTMLSelectElement[]
    // The wildcard card sits between the pre-selected and the newly added model.
    expect(modelSelects.map((select) => select.value)).toEqual(['deepseek:free', '*', 'qwen:free'])

    const checkboxes = screen.getAllByRole('checkbox', { name: /Включить лимиты для этой модели/i })
    const rpmInputs = screen.getAllByLabelText('RPM')
    const rp4hInputs = screen.getAllByLabelText('RP4H')
    const rpdInputs = screen.getAllByLabelText('RPD')

    await userEvent.click(checkboxes[0])
    await userEvent.clear(rpmInputs[0])
    await userEvent.type(rpmInputs[0], '10')

    await userEvent.click(checkboxes[1])
    await userEvent.clear(rpmInputs[2])
    await userEvent.type(rpmInputs[2], '25')
    await userEvent.clear(rp4hInputs[2])
    await userEvent.type(rp4hInputs[2], '600')
    await userEvent.clear(rpdInputs[2])
    await userEvent.type(rpdInputs[2], '500')

    await userEvent.click(screen.getByRole('button', { name: 'Сохранить настройки моделей' }))

    const save = calls.find((call) => call.command === 'provider.save')
    expect((save?.payload as { modelRateLimits: Record<string, unknown> }).modelRateLimits).toEqual({
      '*': {
        enabled: false,
        rpm: 0,
        rph: 0,
        rp4h: 0,
        tpm: 0,
        rpd: 0,
        dailyTokenQuota: null,
        quotaResetUtcMidnight: false,
        resetScheduleEnabled: false,
        resetTimeMinutes: 0,
        resetUtcOffsetHours: 0
      },
      'deepseek:free': { enabled: true, rpm: 10, rph: 0, rp4h: 0, tpm: 0, rpd: 0 },
      'qwen:free': { enabled: true, rpm: 25, rph: 0, rp4h: 600, tpm: 0, rpd: 500 }
    })
  })
})
