// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type {
  CommandOutcome,
  CoreEvent,
  EvoHimeApiV1,
  ModelTier,
  RendererCommand
} from '../src/shared/api'
import { ModelDropdown, ModelPicker, modelHintPosition, modelMenuPosition } from '../src/renderer/src/ModelPicker'
import { ThinkingEffortPicker } from '../src/renderer/src/ThinkingEffortPicker'

/**
 * The composer's model selection is driven by the provider's own catalogue.
 * These tests pin that the shell asks for the tier the user configured, offers
 * exactly what came back, and reports a catalogue failure where the user is.
 */

const calls: { command: string; payload: unknown }[] = []
let tier: ModelTier = 'free'

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

function event(eventType: string, payload: Record<string, unknown>): CoreEvent {
  return { sequenceId: 0, taskId: '', eventType, payload: JSON.stringify(payload) }
}

beforeEach(() => {
  calls.length = 0
  tier = 'free'
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'provider.get') {
        return ok({ provider: 'literouter', model: '', baseUrl: '', tier, configured: true })
      }
      if (command === 'codex.getStatus' || command === 'codex.refresh') {
        return ok({
          installed: true,
          installing: false,
          loggingIn: false,
          available: true,
          loggedIn: true,
          selectedModel: 'gpt-5.5',
          models: [{
            id: 'gpt-5.5',
            model: 'gpt-5.5',
            displayName: 'GPT-5.5',
            description: '',
            defaultReasoningEffort: 'medium',
            supportedReasoningEfforts: ['medium'],
            isDefault: true
          }],
          rateLimits: [{
            limitId: 'codex',
            planType: 'plus',
            primary: { usedPercent: 20, remainingPercent: 80, resetsAt: 1_800_000_000, windowDurationMins: 300 },
            secondary: { usedPercent: 40, remainingPercent: 60, resetsAt: 1_800_600_000, windowDurationMins: 10080 },
            individualRemainingPercent: null,
            individualResetsAt: null,
            reached: false
          }],
          lastUpdatedMs: 1_700_000_000_000,
          error: null
        })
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

describe('model picker', () => {
  it('filters a long catalogue instead of making the user scroll it', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[
          event('model.catalog', {
            mode: 'free',
            models: ['gemini-2.5-flash:free', 'gpt-5-nano:free', 'grok-4.1:free']
          })
        ]}
        use="text"
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    await userEvent.type(screen.getByLabelText('Поиск модели'), 'gpt')

    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'gpt-5-nano:free'
    ])
  })

  it('offers every model returned by the provider catalogue', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', {
          mode: 'free',
          models: ['mythomax-l2-13b:free', 'usable:free']
        })]}
        use="text"
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual(['mythomax-l2-13b:free', 'usable:free'])
  })

  it('requests the configured tier and offers what the provider returned', async () => {
    tier = 'paid'
    const view = render(<ModelPicker connection="connected" events={[]} />)

    await waitFor(() =>
      expect(calls).toContainEqual({
        command: 'core.listModelCatalog',
        payload: { mode: 'paid', provider: 'literouter' }
      })
    )

    view.rerender(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', { mode: 'paid', models: ['gpt-4o-mini', 'claude'] })]}
        use="text"
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'claude',
      'gpt-4o-mini'
    ])
  })

  it('shows the Core-owned catalog lifecycle beside the picker', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', {
          mode: 'free',
          models: ['usable:free'],
          provider_catalog: {
            provider: { credential_status: 'configured' },
            catalog: { state: 'stale', configured_model_eligible: false }
          }
        })]}
        use="text"
      />
    )

    expect(await screen.findByText(/Каталог из кэша; маршрут временно отключён/i)).toBeTruthy()
    expect(screen.getByText(/Выбранная модель не подтверждена Core/i)).toBeTruthy()
  })

  it('shows an expired Core catalog as unavailable', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', {
          mode: 'free',
          models: ['usable:free'],
          provider_catalog: {
            catalog: { state: 'expired', configured_model_eligible: false }
          }
        })]}
        use="text"
      />
    )

    expect(await screen.findByText(/Каталог истёк; маршрут временно отключён/i)).toBeTruthy()
  })

  it('tells Core about a selection without restarting anything', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', { mode: 'free', models: ['a:free', 'b:free'] })]}
        use="text"
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    await userEvent.click(screen.getByRole('option', { name: 'b:free' }))

    expect(calls).toContainEqual({ command: 'core.selectModel', payload: { model: 'b:free' } })
  })

  it('commits to the model it displays instead of leaving Core on its default', async () => {
    // Regression: the dropdown rendered the first option while Core still used
    // the route default, so a task ran against a model the user never saw.
    render(
      <ModelPicker
        connection="connected"
        events={[
          event('model.catalog', { mode: 'free', models: ['first:free', 'second:free'] }),
          event('model.config', { model: '' })
        ]}
        use="text"
      />
    )

    await waitFor(() =>
      expect(calls).toContainEqual({
        command: 'core.selectModel',
        payload: { model: 'first:free' }
      })
    )
  })

  it('does not let the global model config overwrite a chat-scoped selection', async () => {
    const onSelectChatModel = vi.fn()
    render(
      <ModelPicker
        connection="connected"
        events={[
          event('model.catalog', { mode: 'free', models: ['chat-model:free', 'global-model:free'] }),
          event('model.config', { model: 'global-model:free' })
        ]}
        selectedModel="chat-model:free"
        onSelectChatModel={onSelectChatModel}
        use="text"
      />
    )

    await waitFor(() => expect(screen.getByRole('button', { name: /Модель/ }).textContent).toContain('chat-model:free'))
    expect(onSelectChatModel).not.toHaveBeenCalledWith('global-model:free')
  })

  it('reports a rejected selection without retrying it automatically', async () => {
    const catalog = event('model.catalog', { mode: 'free', models: ['first:free', 'second:free'] })
    const config = event('model.config', { model: '' })
    const view = render(<ModelPicker connection="connected" events={[config]} />)

    view.rerender(<ModelPicker connection="connected" events={[catalog, config]} />)
    await waitFor(() =>
      expect(calls).toContainEqual({
        command: 'core.selectModel',
        payload: { model: 'first:free' }
      })
    )
    const attempts = calls.filter((call) => call.command === 'core.selectModel').length

    view.rerender(
      <ModelPicker
        connection="connected"
        events={[catalog, config, event('model.select.rejected', { reason: 'catalog_response_too_large' })]}
      />
    )

    await waitFor(() => expect(screen.getByRole('alert').textContent).toMatch(/Не удалось выбрать модель/))
    expect(calls.filter((call) => call.command === 'core.selectModel')).toHaveLength(attempts)
  })

  it('keeps all provider models visible when Core has not confirmed capabilities', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', {
          mode: 'free',
          models: ['mythomax-l2-13b:free', 'claude-haiku-4.5-cheap:free', 'gemma-3-27b-it:free']
        })]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'claude-haiku-4.5-cheap:free',
      'gemma-3-27b-it:free',
      'mythomax-l2-13b:free'
    ])
    expect(screen.getByText(/tool_calls не подтверждён Core/i)).toBeTruthy()
  })

  it('renders Core-owned capability and limits metadata', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[
          event('model.catalog', {
            mode: 'free',
            models: ['core-model'],
            provider_catalog: {
              models: [{
                id: 'core-model',
                limits: { context_tokens: 128000, max_output_tokens: 8192 },
                capabilities: [{ capability: 'tool_calls', state: 'supported', provenance: 'observed' }],
                privacy: 'provider_controlled',
                lifecycle: 'active'
              }]
            }
          }),
          event('model.config', { model: '' })
        ]}
      />
    )

    expect(await screen.findByText(/tool_calls подтверждён Core.*контекст 128k/i)).toBeTruthy()
  })

  it('shows catalogue facts on hover and keyboard focus without calling the provider', async () => {
    render(<ModelPicker connection="connected" events={[event('model.catalog', {
      mode:'free', models:['hinted-model','unobserved-model'],
      provider_catalog:{models:[{id:'hinted-model',limits:{context_tokens:128000},
        capabilities:[{ capability:'tool_calls',state:'supported',provenance:'observed'},
          {capability:'vision',state:'unsupported',provenance:'provider_declared'},
          {capability:'reasoning',state:'unsupported',provenance:'unknown'}]}]}
    })]} />)
    await userEvent.click(await screen.findByRole('button',{name:'Модель'}))
    const option=screen.getByRole('option',{name:'hinted-model'})
    const before=calls.length
    await userEvent.hover(option)
    const tooltip=screen.getByRole('tooltip')
    expect(tooltip.textContent).toContain('Вызов инструментовПоддерживается')
    expect(tooltip.textContent).toContain('Изображения на входеНе поддерживается')
    expect(tooltip.textContent).toContain('РассужденияНет сведений')
    expect(tooltip.textContent).toContain('Макс. вывод (токены)—')
    expect(option.getAttribute('aria-describedby')).toBeTruthy()
    await userEvent.unhover(option)
    act(()=>screen.getByRole('option',{name:'unobserved-model'}).focus())
    expect(screen.getByRole('tooltip').textContent).toContain('Вызов инструментовНет сведений')
    expect(screen.getByRole('tooltip').textContent).not.toContain('Не поддерживается')
    expect(calls.length).toBe(before)
  })
  it('clamps a capability tooltip near narrow or right-aligned model lists',()=>{
    const right=modelHintPosition({left:880,right:1010,top:720,bottom:750},1024,760)
    expect(right.left+right.width).toBeLessThanOrEqual(1016)
    expect(right.top).toBeGreaterThanOrEqual(8)
    const narrow=modelHintPosition({left:80,right:180,top:20,bottom:48},240,260)
    expect(narrow.width).toBe(224)
    expect(narrow.left).toBe(8)
  })
  it('portals the catalogue outside the workspace without moving or closing it during list scroll', async () => {
    const onSelect = vi.fn()
    const { container } = render(<div data-testid="workspace">
      <ModelDropdown models={[{value:'a',label:'a',favorite:false},{value:'b',label:'b',favorite:false}]} current="a" onSelect={onSelect} />
    </div>)
    const button = screen.getByRole('button', {name:'Модель'})
    await userEvent.click(button)
    const menu = screen.getByRole('listbox')
    expect(menu.parentElement).toBe(document.body)
    expect(container.contains(menu)).toBe(false)
    expect(document.activeElement).toBe(screen.getByLabelText('Поиск модели'))
    act(() => menu.querySelector('ul')!.dispatchEvent(new Event('scroll', {bubbles:false})))
    expect(screen.getByRole('listbox')).toBe(menu)
    await userEvent.type(screen.getByLabelText('Поиск модели'), 'b')
    expect(screen.getAllByRole('option')).toHaveLength(1)
    await userEvent.click(screen.getByRole('option', {name:'b'}))
    expect(onSelect).toHaveBeenCalledWith('b')
    expect(screen.queryByRole('listbox')).toBeNull()
    await userEvent.click(button)
    await userEvent.keyboard('{Escape}')
    expect(screen.queryByRole('listbox')).toBeNull()
    expect(document.activeElement).toBe(button)
    await userEvent.click(button)
    act(() => screen.getByTestId('workspace').dispatchEvent(new Event('scroll')))
    expect(screen.queryByRole('listbox')).toBeNull()
  })

  it('keeps the list inside a modal accessibility scope for Hive and settings', async () => {
    const onSelect = vi.fn()
    render(<div role="dialog" aria-modal="true" aria-label="Settings">
      <ModelDropdown models={[{value:'a',label:'a',favorite:false},{value:'b',label:'b',favorite:false}]} current="a" onSelect={onSelect} />
    </div>)
    await userEvent.click(screen.getByRole('button', {name:'Модель'}))
    expect(screen.getByRole('dialog').contains(screen.getByRole('listbox'))).toBe(true)
    await userEvent.click(screen.getByRole('option', {name:'b'}))
    expect(onSelect).toHaveBeenCalledWith('b')
  })

  it('keeps the fixed dropdown within the viewport and selects the available direction', () => {
    const desktop = modelMenuPosition({left:852,right:1291,top:686,bottom:724},1920,1032)
    expect(desktop).toEqual({left:852,width:380,maxHeight:320,bottom:352})
    const nearTop = modelMenuPosition({left:900,right:1000,top:30,bottom:68},1024,760)
    expect(nearTop).toEqual({left:636,width:380,maxHeight:320,top:74})
    const narrow = modelMenuPosition({left:40,right:190,top:120,bottom:150},240,260)
    expect(narrow.width).toBe(224)
    expect(narrow.left).toBe(8)
    expect(narrow.maxHeight).toBe(106)
    expect(modelMenuPosition({left:40,right:190,top:350,bottom:380},1000,1000,true)).toHaveProperty('top',386)
  })

  it('anchors facts past the entire menu including favorites, not the hovered row', () => {
    const row = {left:884,right:1212,top:430,bottom:459}
    const menu = {left:877,right:1257,top:360,bottom:680}
    const hint = modelHintPosition(row,1920,1032,menu)
    expect(hint.left).toBe(1265)
    expect(hint.top).toBe(430)
    const narrow = modelHintPosition({left:8,right:224,top:130,bottom:158},240,600,{left:8,right:232,top:100,bottom:420})
    expect(narrow.top).toBe(428)
    expect(narrow.top+narrow.maxHeight).toBeLessThanOrEqual(592)
  })

  it('filters only explicitly unsupported capabilities and keeps unknown models visible', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', {
          mode: 'free',
          models: ['supported-model', 'unsupported-model', 'unknown-model'],
          provider_catalog: {
            models: [
              { id: 'supported-model', capabilities: [{ capability: 'tool_calls', state: 'supported', provenance: 'observed' }] },
              { id: 'unsupported-model', capabilities: [{ capability: 'tool_calls', state: 'unsupported', provenance: 'provider_declared' }] },
              { id: 'unknown-model', capabilities: [{ capability: 'tool_calls', state: 'unknown', provenance: 'unknown' }] }
            ]
          }
        })]}
        use="agent"
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    expect(screen.getAllByRole('option')).toHaveLength(3)
    await userEvent.click(screen.getByRole('option', { name: 'unsupported-model' }))
    const selectCallsBeforeFilter = calls.filter((call) => call.command === 'core.selectModel').length
    expect(screen.getByRole('button', { name: /Модель/ }).textContent).toContain('unsupported-model')
    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    await userEvent.click(screen.getByLabelText(/Скрыть модели, для которых Core подтвердил отсутствие tool_calls/))
    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'supported-model',
      'unknown-model'
    ])
    expect(screen.getByRole('button', { name: /Модель/ }).textContent).toContain('unsupported-model')
    expect(calls.filter((call) => call.command === 'core.selectModel')).toHaveLength(selectCallsBeforeFilter)
    await userEvent.click(screen.getByRole('option', { name: 'unknown-model' }))
    expect(screen.getByText(/tool_calls не подтверждён Core/i)).toBeTruthy()
  })

  it('allows a manual model ID when provider discovery is unsupported', async () => {
    render(
      <ModelPicker
        connection="connected"
        provider="openai_compatible"
        profileId="groq"
        events={[event('model.catalog', {
          mode: 'free',
          models: [],
          error: 'catalog discovery unavailable',
          provider_catalog: {
            provider: { id: 'groq', profile_id: 'groq' },
            catalog: { state: 'discovery_unsupported', failure_code: 'discovery_unsupported' }
          }
        })]}
        use="text"
      />
    )

    expect(await screen.findByText('Профиль Core: groq')).toBeTruthy()
    // The catalogue must be asked for that vendor, not for whichever profile
    // happens to be active in settings.
    await waitFor(() => expect(calls).toContainEqual({
      command: 'core.listModelCatalog',
      payload: { mode: 'free', provider: 'openai_compatible', profileId: 'groq' }
    }))
    await userEvent.type(await screen.findByLabelText('Model ID'), 'manual/model-id')
    await userEvent.click(screen.getByRole('button', { name: 'Использовать эту модель' }))
    await waitFor(() => expect(calls).toContainEqual({
      command: 'core.selectModel',
      payload: { model: 'manual/model-id' }
    }))
  })

  it('ignores a broadcast catalogue of another vendor', async () => {
    render(
      <ModelPicker
        connection="connected"
        provider="openai_compatible"
        profileId="deepseek"
        events={[event('model.catalog', {
          mode: 'free',
          models: ['grok-4.1'],
          provider_catalog: {
            provider: { id: 'xai', profile_id: 'xai', transport: 'openai_compatible' },
            catalog: { state: 'fresh' }
          }
        })]}
        use="text"
      />
    )

    // Another vendor's answer must not populate this dropdown; the composer
    // stays on its loading state until its own route answers.
    expect(await screen.findByRole('button', { name: /Модель/ })).toBeTruthy()
    expect(screen.queryByText('grok-4.1')).toBeNull()
  })

  it('points at the key when the catalogue could not be read', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', { mode: 'free', models: [], error: 'provider API key is not configured' })]}
      />
    )

    expect(await screen.findByText(/проверь ключ в настройках/i)).toBeTruthy()
    expect(screen.queryByRole('button', { name: /Модель/ })).toBeNull()
  })

  it('shows a typed model-not-found outcome instead of a generic provider error', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', {
          mode: 'free',
          models: [],
          error: 'provider response details must not be shown',
          provider_catalog: {
            catalog: { state: 'unavailable', failure_code: 'model_not_found' }
          }
        })]}
      />
    )

    expect(await screen.findByText(/Модель не найдена у провайдера/i)).toBeTruthy()
    expect(screen.queryByText(/provider response details/i)).toBeNull()
  })

  it('stays out of the composer while Core is unreachable', () => {
    const { container } = render(<ModelPicker connection="reconnecting" events={[]} />)
    expect(container.firstChild).toBeNull()
  })

  it('shows Codex five-hour and weekly limits below its model', async () => {
    render(<ModelPicker connection="connected" events={[]} provider="codex_cli" />)

    await waitFor(() => expect(calls).toContainEqual({ command: 'codex.refresh', payload: {} }))
    expect(await screen.findByText('5 часов: осталось 80%')).toBeTruthy()
    expect(screen.getByText('Неделя: осталось 60%')).toBeTruthy()
    expect(screen.getByTestId('codex-composer-limits')).toBeTruthy()
  })

  it('pins starred favorite models to the top of the list without showing ratings', async () => {
    render(
      <ModelPicker
        connection="connected"
        events={[
          event('model.catalog', {
            mode: 'free',
            models: [
              'z-model:free',
              'a-model:free',
              'm-model:free'
            ]
          })
        ]}
        use="text"
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'a-model:free',
      'm-model:free',
      'z-model:free'
    ])

    const starButtons = screen.getAllByRole('button', { name: 'Добавить в избранное' })
    await userEvent.click(starButtons[2]!)

    expect(screen.getAllByRole('option').map((option) => option.textContent)).toEqual([
      'z-model:free',
      'a-model:free',
      'm-model:free'
    ])
    expect(screen.queryByText(/\/100/)).toBeNull()
  })

  it('does not overwrite an explicit chat-scoped model when provider refreshes or model is absent from catalog', async () => {
    const onSelectChatModel = vi.fn()
    const view = render(
      <ModelPicker
        connection="connected"
        provider="literouter"
        events={[
          event('model.catalog', { mode: 'free', models: ['first:free', 'glm-5:free'] }),
          event('model.config', { model: 'first:free' })
        ]}
        selectedModel="glm-5:free"
        onSelectChatModel={onSelectChatModel}
      />
    )

    view.rerender(
      <ModelPicker
        connection="connected"
        provider="literouter"
        events={[
          event('model.catalog', { mode: 'free', models: ['first:free'] }),
          event('model.config', { model: 'first:free' })
        ]}
        selectedModel="glm-5:free"
        onSelectChatModel={onSelectChatModel}
      />
    )

    await waitFor(() => expect(onSelectChatModel).not.toHaveBeenCalled())
  })

  it('automatically retries transient catalogue errors before showing a failure message', async () => {
    vi.useFakeTimers()
    try {
      render(
        <ModelPicker
          connection="connected"
          provider="literouter"
          events={[
            event('model.catalog', {
              mode: 'free',
              models: [],
              error: 'Request timed out',
              provider_catalog: {
                catalog: { state: 'unavailable', failure_code: 'timeout' }
              }
            })
          ]}
        />
      )

      await act(async () => {
        await vi.advanceTimersByTimeAsync(0)
      })
      expect(screen.getByRole('status').textContent).toContain('Загрузка моделей')
      await act(async () => {
        await vi.advanceTimersByTimeAsync(3000)
      })

      const catalogCalls = calls.filter((call) => call.command === 'core.listModelCatalog')
      expect(catalogCalls.length).toBeGreaterThanOrEqual(2)
    } finally {
      vi.useRealTimers()
    }
  })

  it('reports a reason instead of a stuck loading label when Core answers with nothing', async () => {
    render(
      <ModelPicker
        connection="connected"
        provider="openai_compatible"
        profileId="deepseek"
        events={[event('model.catalog', {
          mode: 'paid',
          models: [],
          provider_catalog: {
            provider: { id: 'deepseek', profile_id: 'deepseek', transport: 'openai_compatible', credential_status: 'needs_credential' },
            catalog: { state: 'unobserved' }
          }
        })]}
      />
    )

    expect(await screen.findByText(/нет сохранённого ключа/i)).toBeTruthy()
    expect(screen.queryByText(/загрузка моделей/i)).toBeNull()
  })

  it('stops showing a loading state when Core never answers the catalogue', async () => {
    vi.useFakeTimers()
    try {
      render(<ModelPicker connection="connected" provider="literouter" events={[]} />)

      await act(async () => {
        await vi.advanceTimersByTimeAsync(0)
      })
      expect(screen.getByRole('button', { name: /Модель/ }).textContent).toContain('загрузка моделей')

      // Core answers the catalogue with an event, so a lost answer used to
      // leave the composer on the loading label forever. Automatic retries
      // keep the loading label for a while, but the state is now bounded:
      // silence eventually turns into a reported catalogue failure.
      let text = ''
      for (let step = 0; step < 120 && !text.includes('Модели не загрузились'); step += 1) {
        await act(async () => {
          await vi.advanceTimersByTimeAsync(1000)
        })
        text = screen.queryAllByRole('status').map((node) => node.textContent ?? '').join(' ')
      }

      expect(text).toContain('Модели не загрузились')
    } finally {
      vi.useRealTimers()
    }
  })

  it('keeps a long model id readable instead of cutting it off', async () => {
    const longId = 'deepseek/deepseek-v4.1-flash-1017:free'
    render(
      <ModelPicker
        connection="connected"
        events={[event('model.catalog', { mode: 'free', models: [longId] })]}
        use="text"
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: /Модель/ }))
    const option = screen.getByRole('option', { name: longId })
    const label = option.querySelector('.model-picker__option-label')
    // The full id stays in the DOM and in the hover tooltip; the stylesheet
    // lets it wrap instead of ending in an ellipsis.
    expect(label?.textContent).toBe(longId)
    expect(label?.getAttribute('title')).toBe(longId)
  })

  it('keeps model selection independent from the separate reasoning effort control', async () => {
    const onSelectChatModel = vi.fn()
    const onSelectEffort = vi.fn()
    render(
      <>
        <ModelPicker
          connection="connected"
          provider="literouter"
          events={[
            event('model.catalog', { mode: 'free', models: ['glm-5.3-flash:free', 'deepseek:free'] })
          ]}
          selectedModel="glm-5.3-flash:free"
          onSelectChatModel={onSelectChatModel}
        />
        <ThinkingEffortPicker value="auto" onChange={onSelectEffort} />
      </>
    )

    const button = await screen.findByRole('button', { name: /Модель/ })
    await userEvent.click(button)
    await userEvent.click(screen.getByRole('option', { name: 'deepseek:free' }))

    expect(onSelectChatModel).toHaveBeenCalledWith('deepseek:free')
    expect(onSelectEffort).not.toHaveBeenCalled()
  })
})
