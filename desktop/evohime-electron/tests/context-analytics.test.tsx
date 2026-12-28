// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { afterEach, describe, expect, it } from 'vitest'

import type { ConversationEventProjection, CoreEvent } from '../src/shared/api'
import { ContextAnalyticsView, TracePanel } from '../src/renderer/src/TracePanel'
import { ContextIndicator } from '../src/renderer/src/ContextIndicator'
import { buildContextAnalytics, formatCachePercent, reconcileCategories } from '../src/renderer/src/context-analytics'

afterEach(() => cleanup())

function conversationEvent(
  sequence: number,
  kind: string,
  payload: unknown,
  taskId = 'task-1'
): ConversationEventProjection {
  return {
    schemaVersion: 1,
    conversationId: 'chat-1',
    eventId: `event-${sequence}`,
    sequence,
    timestampMs: sequence * 10,
    kind,
    category: 'usage',
    payload,
    correlationId: '',
    causationId: '',
    taskId,
    runId: taskId,
    turnId: taskId,
    clientMessageId: '',
    persistenceClass: 'compactable',
    sensitivity: 'internal'
  }
}

function runtimeEvent(
  sequenceId: number,
  eventType: string,
  payload: Record<string, unknown>,
  taskId = 'task-1'
): CoreEvent {
  return {
    sequenceId,
    taskId,
    eventType,
    payload: JSON.stringify(payload),
    executionEvent: null
  }
}

const categories = [
  { key: 'files', tokens: 152_000, items: 12, sources: [{ source: 'read', tokens: 120_000, items: 8 }, { source: 'grep', tokens: 32_000, items: 4 }] },
  { key: 'terminal', tokens: 78_000, items: 5, sources: [{ source: 'shell', tokens: 78_000, items: 5 }] },
  { key: 'reasoning', tokens: 4_200, items: 10, sources: [{ source: 'assistant', tokens: 4_200, items: 10 }] },
  { key: 'messages', tokens: 122, items: 122, sources: [{ source: 'user', tokens: 122, items: 122 }] },
  { key: 'instructions_tools', tokens: 9_700, items: 6, sources: [{ source: 'tool_schemas', tokens: 9_700, items: 6 }] }
]

describe('context analytics', () => {
  it('derives fill, cache, categories, compression and dynamics from conversation events', () => {
    const analytics = buildContextAnalytics({
      events: [],
      taskIds: ['task-1'],
      conversationEvents: [
        conversationEvent(1, 'usage_snapshot', {
          model: 'gpt-5',
          source: 'main_model',
          estimated_tokens: 244_000,
          context_limit_tokens: 1_050_000,
          iteration: 0,
          context: {
            hard_limit_tokens: 1_050_000,
            mandatory_tokens: 10_000,
            selected_optional_tokens: 234_000,
            reserves_tokens: 25_000,
            categories,
            compression: [{ summary_id: 'summary-1', source_count: 3, compression_ratio_permille: 250, fallback: false }],
            ladder_levels_applied: ['L2'],
            loadout: { schema_tokens: 9_700, intent: 'read', tool_ids: ['read', 'grep', 'shell', 'task_status', 'approval', 'policy'] }
          }
        }),
        conversationEvent(2, 'model_trace', { phase: 'request', iteration: 0, model: 'gpt-5', estimated_input_tokens: 244_000 }),
        conversationEvent(3, 'model_trace', { phase: 'response', iteration: 0, model: 'gpt-5', input_tokens: 244_000, output_tokens: 900, cache_tokens: 223_000 }),
        conversationEvent(4, 'usage_snapshot', {
          model: 'gpt-5',
          estimated_tokens: 300_000,
          context_limit_tokens: 1_050_000,
          iteration: 1,
          context: {
            hard_limit_tokens: 1_050_000,
            categories,
            compression: [{ summary_id: 'summary-1', source_count: 3, compression_ratio_permille: 250, fallback: false }],
            ladder_levels_applied: ['L2'],
            loadout: { schema_tokens: 9_700, intent: 'read', tool_ids: ['read', 'grep', 'shell', 'task_status', 'approval', 'policy'] }
          }
        }),
        conversationEvent(5, 'model_trace', { phase: 'response', iteration: 1, model: 'gpt-5', input_tokens: 300_000, output_tokens: 400, cache_tokens: 290_000 })
      ]
    })

    expect(analytics.latest).toMatchObject({
      model: 'gpt-5',
      iteration: 1,
      usedTokens: 300_000,
      limitTokens: 1_050_000,
      percent: 29,
      cacheTokens: 290_000,
      source: 'actual'
    })
    expect(analytics.latest?.cachePercent).toBeCloseTo(96.666, 2)
    expect(analytics.latest?.categories.map((category) => category.key)).toEqual([
      'files',
      'terminal',
      'tool_catalog',
      'reasoning',
      'messages',
      'unallocated'
    ])
    expect(analytics.latest?.categories[0]?.sources[0]).toEqual({ source: 'read', tokens: 120_000, items: 8 })
    expect(analytics.latest?.compression).toHaveLength(1)
    expect(analytics.latest?.ladderLevels).toEqual(['L2'])
    expect(analytics.latest?.toolCount).toBe(6)
    expect(analytics.history).toHaveLength(2)
    expect(analytics.history[0]).toMatchObject({ tokens: 244_000, cachedTokens: 223_000, source: 'actual', compressed: true })
    expect(analytics.history[1]).toMatchObject({ tokens: 300_000, cachedTokens: 290_000, source: 'actual' })
    expect(analytics.totalCalls).toBe(2)
    expect(analytics.totalInputTokens).toBe(544_000)
    expect(analytics.totalOutputTokens).toBe(1_300)
    expect(analytics.cachePercent).toBeCloseTo((513_000 / 544_000) * 100, 2)
  })

  it('never pairs a pending context with the previous response and reconciles estimates', () => {
    const analytics = buildContextAnalytics({ taskIds: ['task-1'], events: [
      runtimeEvent(1, 'model.context', { iteration: 0, model: 'gpt-5', estimated_tokens: 9440 }),
      runtimeEvent(2, 'model.trace', { phase: 'response', iteration: 0, model: 'gpt-5', input_tokens: 9440, cache_tokens: 100 }),
      runtimeEvent(3, 'model.context', { iteration: 1, model: 'gpt-5', estimated_tokens: 28010,
        context: { categories: [{key:'files', tokens:18200}, {key:'messages',tokens:9810}] } })
    ] })
    expect(analytics.latest?.usedTokens).toBe(28010)
    expect(analytics.latest?.cacheTokens).toBeNull()
    expect(analytics.latest?.source).toBe('estimated')
    expect(analytics.history.map(row => row.tokens)).toEqual([9440,28010])
    expect(reconcileCategories(analytics.latest!.categories, 9440).reduce((sum,row) => sum + row.tokens, 0)).toBe(9440)
    expect(reconcileCategories([{key:'files',tokens:10,items:1,sources:[]}],20).at(-1)).toMatchObject({key:'unallocated', tokens:10})
  })

  it('uses the newer unmatched response without borrowing stale categories or invalid cache', () => {
    const analytics = buildContextAnalytics({ taskIds: ['task-1'], events: [
      runtimeEvent(1, 'model.context', { iteration: 0, model: 'gpt-5', estimated_tokens: 100, context: { categories: [{key:'files', tokens:90}] } }),
      runtimeEvent(2, 'model.trace', { phase: 'response', iteration: 1, model: 'gpt-5', input_tokens: 500, cache_tokens: 600 })
    ] })
    expect(analytics.latest?.usedTokens).toBe(500)
    expect(analytics.latest?.cachePercent).toBeNull()
    expect(analytics.latest?.categories).toEqual([{key:'unallocated', tokens:500, items:0, sources:[]}])
  })

  it('supplements a lagging durable projection with the newer live context without double counting', () => {
    const analytics = buildContextAnalytics({taskIds:['task-1'],
      conversationEvents:[
        conversationEvent(1,'usage_snapshot',{model:'gpt-5',iteration:0,estimated_tokens:100}),
        conversationEvent(2,'model_trace',{phase:'response',model:'gpt-5',iteration:0,input_tokens:100,output_tokens:5})
      ],
      events:[
        runtimeEvent(1,'model.context',{model:'gpt-5',iteration:0,estimated_tokens:100}),
        runtimeEvent(2,'model.trace',{phase:'response',model:'gpt-5',iteration:0,input_tokens:100,output_tokens:5}),
        runtimeEvent(3,'model.context',{model:'gpt-5',iteration:1,estimated_tokens:200})
      ]
    })
    expect(analytics.latest?.usedTokens).toBe(200)
    expect(analytics.latest?.source).toBe('estimated')
    expect(analytics.totalInputTokens).toBe(100)
    expect(analytics.history.map(row=>row.tokens)).toEqual([100,200])
  })

  it('distinguishes known zero from missing usage and selects one source per task', () => {
    const estimate = runtimeEvent(1, 'model.context', {model:'glm', iteration:0, estimated_tokens:100, context_limit_tokens:1000})
    const unknown = buildContextAnalytics({events:[estimate], taskIds:['task-1']})
    expect(unknown.reportedInputTokens).toBeNull()
    expect(unknown.reportedOutputTokens).toBeNull()
    const analytics = buildContextAnalytics({
      chatId:'chat-1', taskIds:['task-1','task-2'], selectedModel:'glm',
      conversationEvents:[
        conversationEvent(1,'usage_snapshot',{model:'glm',iteration:0,estimated_tokens:100}),
        conversationEvent(2,'model_trace',{model:'glm',phase:'response',iteration:0,input_tokens:80,output_tokens:0})
      ],
      events:[
        runtimeEvent(4,'model.trace',{model:'glm',phase:'response',iteration:0,input_tokens:60},'task-2'),
        runtimeEvent(3,'model.context',{model:'glm',iteration:0,estimated_tokens:90,context_limit_tokens:1000},'task-2'),
        runtimeEvent(2,'model.trace',{model:'glm',phase:'response',iteration:0,input_tokens:80,output_tokens:0}),
        estimate,
        runtimeEvent(5,'model.trace',{model:'glm',phase:'response',iteration:0,input_tokens:999,output_tokens:999},'foreign')
      ]
    })
    expect(analytics.reportedInputTokens).toBe(140)
    expect(analytics.reportedOutputTokens).toBe(0)
    expect(analytics.latest?.usedTokens).toBe(60)
    expect(analytics.latest?.percent).toBe(6)
  })

  it('uses runtime events and includes Hive child agents in the totals', () => {
    const analytics = buildContextAnalytics({
      events: [
        runtimeEvent(1, 'child.workflow', {
          child_task_id: 'task-1:role-researcher-a',
          parent_task_id: 'task-1',
          role: 'researcher',
          display_name: 'Researcher',
          state: 'running'
        }),
        runtimeEvent(2, 'model.context', {
          model: 'gpt-5',
          estimated_tokens: 100_000,
          context_limit_tokens: 1_000_000,
          iteration: 0,
          tools: ['read', 'grep'],
          context: { hard_limit_tokens: 1_000_000, categories: [{ key: 'files', tokens: 90_000, items: 2, sources: [{ source: 'read', tokens: 90_000, items: 2 }] }] }
        }),
        runtimeEvent(3, 'model.trace', {
          phase: 'response',
          iteration: 0,
          model: 'gpt-5',
          input_tokens: 100_000,
          output_tokens: 200,
          cache_tokens: 80_000
        }),
        runtimeEvent(4, 'model.context', {
          model: 'gpt-5-mini',
          estimated_tokens: 200_000,
          context_limit_tokens: 500_000,
          iteration: 0,
          context: { hard_limit_tokens: 500_000, compression: [{ summary_id: 'summary-child', source_count: 2, compression_ratio_permille: 400, fallback: true }] }
        }, 'task-1:role-researcher-a'),
        runtimeEvent(5, 'model.trace', {
          phase: 'response',
          iteration: 0,
          model: 'gpt-5-mini',
          input_tokens: 200_000,
          output_tokens: 600,
          cache_tokens: 150_000
        }, 'task-1:role-researcher-a'),
        runtimeEvent(6, 'conversation.event', {}, 'task-1')
      ],
      taskIds: ['task-1']
    })

    expect(analytics.latest?.taskId).toBe('task-1')
    expect(analytics.latest?.percent).toBe(10)
    expect(analytics.history).toHaveLength(1)
    expect(analytics.history[0]?.tokens).toBe(100_000)
    expect(analytics.agents).toHaveLength(1)
    expect(analytics.agents[0]).toMatchObject({
      taskId: 'task-1:role-researcher-a',
      role: 'researcher',
      displayName: 'Researcher',
      state: 'running',
      calls: 1,
      inputTokens: 200_000,
      outputTokens: 600,
      cachedTokens: 150_000
    })
    expect(analytics.agents[0]?.latest?.percent).toBe(40)
    expect(analytics.agents[0]?.latest?.compression[0]?.fallback).toBe(true)
    expect(analytics.totalCalls).toBe(2)
    expect(analytics.totalInputTokens).toBe(300_000)
    expect(analytics.totalCachedTokens).toBe(230_000)
    expect(analytics.cachePercent).toBeCloseTo(76.666, 2)
  })

  it('rejects a previous chat, model, and unstarted latest turn', () => {
    const events = [runtimeEvent(1,'model.context',{model:'glm',iteration:0,estimated_tokens:9440},'old')]
    expect(buildContextAnalytics({events,taskIds:null,chatId:null,selectedModel:'kimi'}).latest).toBeNull()
    expect(buildContextAnalytics({events,taskIds:['old'],chatId:'chat-1',selectedModel:'kimi'}).latest).toBeNull()
    expect(buildContextAnalytics({events,taskIds:['old','new'],chatId:'chat-1',selectedModel:'glm'}).latest).toBeNull()
    const next=runtimeEvent(2,'model.context',{model:'kimi',iteration:0,estimated_tokens:120},'new')
    const analytics=buildContextAnalytics({events:[next,...events],taskIds:['old','new'],chatId:'chat-1',selectedModel:'kimi'})
    expect(analytics.latest?.usedTokens).toBe(120)
    expect(analytics.latest?.taskId).toBe('new')
    expect(analytics.history.map(row=>row.model)).toEqual(['kimi'])
  })

  it('does not bind old epoch or another conversation usage to this request', () => {
    const old={...runtimeEvent(9,'model.trace',{model:'kimi',iteration:0,phase:'response', input_tokens:999,cache_tokens:900}),coreInstanceId:'old',sessionEpoch:1}
    const pending={...runtimeEvent(1,'model.context',{model:'kimi',iteration:0,estimated_tokens:100}),coreInstanceId:'new',sessionEpoch:2}
    const foreign={...conversationEvent(2,'model_trace',{model:'kimi',iteration:0,phase:'response',input_tokens:888}),conversationId:'foreign'}
    const analytics=buildContextAnalytics({events:[pending,old],conversationEvents:[foreign],taskIds:['task-1'],chatId:'chat-1',selectedModel:'kimi'})
    expect(analytics.latest?.usedTokens).toBe(100)
    expect(analytics.latest?.source).toBe('estimated')
    expect(analytics.latest?.cacheTokens).toBeNull()
  })

  it('matches durable request only within the same run and never promotes child context', () => {
    const context={...conversationEvent(1,'usage_snapshot',{model:'kimi',iteration:0,estimated_tokens:100}),runId:'second'}
    const usage={...conversationEvent(2,'model_trace',{model:'kimi',iteration:0,phase:'response',input_tokens:999}),runId:'first'}
    const analytics=buildContextAnalytics({events:[],conversationEvents:[usage,context],taskIds:['task-1'],chatId:'chat-1',selectedModel:'kimi'})
    // Different run IDs are never paired, even if iteration numbers repeat.
    expect(analytics.history).toHaveLength(2)
    expect(analytics.latest?.usedTokens).toBe(100)
    expect(analytics.history.find(row=>row.sessionKey==='second')?.source).toBe('estimated')
    const child=buildContextAnalytics({events:[
      runtimeEvent(1,'child.workflow',{child_task_id:'child',parent_task_id:'task-1',role:'agent'}),
      runtimeEvent(2,'model.context',{model:'kimi',iteration:0,estimated_tokens:42},'child')
    ],taskIds:['task-1'],selectedModel:'kimi'})
    expect(child.latest).toBeNull()
    expect(child.agents[0]?.latest?.usedTokens).toBe(42)
  })

  it('does not invent metrics when no model events exist', () => {
    const analytics = buildContextAnalytics({ events: [], conversationEvents: [], taskIds: ['task-1'] })
    expect(analytics.latest).toBeNull()
    expect(analytics.history).toEqual([])
    expect(analytics.agents).toEqual([])
    expect(analytics.totalCalls).toBe(0)
    expect(analytics.cachePercent).toBeNull()
  })

  it('formats provider cache hit percentage with two decimals', () => {
    expect(formatCachePercent(91.4234)).toBe('91.42%')
  })
})

describe('context indicator', () => {
  it('keeps new chat empty even as unrelated model events arrive', () => {
    const base = runtimeEvent(1, 'model.context', {
      model: 'gpt-5',
      estimated_tokens: 250_000,
      context_limit_tokens: 1_000_000
    })
    const view = render(
      <ContextIndicator chatId={null} events={[base]} open={false} onToggle={() => {}} />
    )
    expect(screen.getByRole('button', { name: 'Открыть контекст' }).textContent).not.toContain('25%')

    const next = runtimeEvent(2, 'model.context', {
      model: 'gpt-5',
      estimated_tokens: 500_000,
      context_limit_tokens: 1_000_000
    })
    view.rerender(<ContextIndicator chatId={null} events={[next, base]} open={false} onToggle={() => {}} />)
    expect(screen.getByRole('button', { name: 'Открыть контекст' }).textContent).not.toContain('50%')
  })
})


describe('context category section headings', () => {
  it('keeps proportional tiles accessible through full names and a legend even when labels cannot fit', () => {
    const analytics = buildContextAnalytics({events: [], taskIds: ['task-1'], conversationEvents: [
      conversationEvent(1, 'usage_snapshot', {model:'kimi', iteration:0,
        estimated_tokens:244022, context_limit_tokens:1000000, context:{categories}})
    ]})
    const { container } = render(<ContextAnalyticsView analytics={analytics} snapshot={analytics.latest}
      locale="ru" expandedCategory={null} onToggleCategory={()=>{}} />)
    const tiles = Array.from(container.querySelectorAll('.context-treemap__tile'))
    expect(tiles.length).toBeGreaterThan(2)
    expect(tiles.every(tile => tile.hasAttribute('aria-label') && tile.hasAttribute('title') && tile.querySelector('.context-treemap__content') && tile.querySelector('.context-treemap__compact-label'))).toBe(true)
    const legend = container.querySelector('.context-treemap__legend')
    expect(legend?.querySelectorAll('button')).toHaveLength(tiles.length)
    expect(legend?.textContent).toContain('Сообщения')
    // Responsive geometry is determined by real tile size, not JS percentages.
    const renderer = resolve(dirname(fileURLToPath(import.meta.url)), '../src/renderer/src')
    const css = readFileSync(resolve(renderer, 'styles.css'), 'utf8')
    const finalCss = readFileSync(resolve(renderer, 'interface-finish.css'), 'utf8')
    expect(css).toContain('container: context-tile / size')
    expect(css).toContain('@container context-tile (min-width: 44px) and (min-height: 18px)')
    expect(css).toContain('@container context-tile (min-width: 108px) and (min-height: 40px)')
    expect(css).toContain('@container context-category-table (max-width: 280px)')
    const column = css.match(/\.context-dynamics__column\s*\{([^}]*)\}/)?.[1] ?? ''
    expect(column).toContain('flex:1 0 14px')
    expect(column).not.toContain('max-width')
    expect(finalCss).not.toContain('.context-dynamics__chart { justify-content: flex-start; }')
  })

  it('shows unavailable aggregate categories as a dash instead of measured zero', () => {
    render(<TracePanel chatId={null} events={[]} state={null} workspace={null} onClose={()=>{}} />)
    expect(screen.getByRole('heading',{name:'Сессия · —'})).toBeTruthy()
    expect(screen.getByRole('heading',{name:'Настройки и правила · —'})).toBeTruthy()
    expect(screen.queryByRole('button', { name: /Глобальный AGENTS/ })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /Показать пустые категории/ }))
    const missing = screen.getByRole('button', { name: /Глобальный AGENTS/ }) as HTMLButtonElement
    expect(missing.disabled).toBe(true)
    expect(missing.textContent).toContain('——')
  })

  it('distinguishes actual/cache measurements, estimated breakdown and known zero in English', () => {
    const analytics = buildContextAnalytics({events: [], taskIds: ['task-1'], conversationEvents: [
      conversationEvent(1, 'usage_snapshot', {model:'kimi', iteration:0,
        estimated_tokens:244022, context_limit_tokens:1000000, context:{categories}})
    ]})
    const snapshot = { ...analytics.latest!, source: 'actual' as const, usedTokens: 244022,
      cacheTokens: 0, cachePercent: 0, categories: [...analytics.latest!.categories, { key:'memory', tokens:0, items:0, sources:[] }] }
    const sample = analytics.history[0]!
    const history = [null, 0, 100, 200].map((cachedTokens, index) => ({...sample, key:`sample-${index}`, cachedTokens}))
    const { container } = render(<ContextAnalyticsView analytics={{...analytics, history}} snapshot={snapshot}
      locale="en" expandedCategory={null} onToggleCategory={()=>{}} />)
    expect(screen.getByText('Input tokens · actual')).toBeTruthy()
    expect(screen.getByText(/Estimated breakdown ·/)).toBeTruthy()
    expect(screen.getByText('0.00%')).toBeTruthy()
    expect(screen.queryByRole('button', { name: /Memory/ })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /Show empty categories/ }))
    const zero = screen.getByRole('button', { name: /^Memory/ }) as HTMLButtonElement
    expect(zero.disabled).toBe(false)
    expect(zero.textContent).toContain('00%')
    const unknown = screen.getByRole('button', { name: /^Global AGENTS/ }) as HTMLButtonElement
    expect(unknown.disabled).toBe(true)
    expect(unknown.textContent).toContain('——')
    fireEvent.click(screen.getByRole('button', { name: /Hide empty categories/ }))
    expect(screen.queryByRole('button', { name: /^Memory/ })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Cache' }))
    expect(container.querySelectorAll('.context-dynamics__column')).toHaveLength(4)
    expect(container.querySelectorAll('.context-dynamics__stack--unknown')).toHaveLength(1)
    expect(container.querySelectorAll('.context-dynamics__stack--zero')).toHaveLength(1)
    expect(screen.getByText('Provider cache')).toBeTruthy()
  })
})
