// @vitest-environment jsdom
import { act, cleanup, fireEvent, render as rtlRender, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { PROVIDER_PROFILE_IDS, type CommandOutcome, type ConversationEventProjection, type CoreEvent, type EvoHimeApiV1, type RendererCommand } from '../src/shared/api'
import type {
  CityIsland,
  HiveCityMapOutcome,
  HoneycombWorldDeltaOutcome,
  HoneycombWorldOutcome
} from '../src/shared/hive-city-map'
import { HiveDashboard, formatHiveLogDiagnostics, formatHiveLogsMarkdown, hiveLogLevel } from '../src/renderer/src/OperationsPanel'
import { formatHiveTimestamp, HiveCurrentGoal, HiveTaskPanel, readHiveTaskRuns, selectHiveTaskRun, type HiveTaskRun, type HiveTaskRuns } from '../src/renderer/src/HiveTaskPanel'
import { buildHoneycombStudioWorld } from '../src/renderer/src/hive-studio-simulation'
import { ProviderStateProvider } from '../src/renderer/src/provider-state'
import { PROVIDER_PROFILE_LABELS } from '../src/renderer/src/provider-labels'
import { getProviderSchema } from '../src/renderer/src/provider-schema'

async function chooseHiveModel(dialog: HTMLElement, label: string, model: string): Promise<void> {
  await userEvent.click(within(dialog).getByRole('button', { name: label }))
  await userEvent.click(within(within(dialog).getByRole('listbox', { name: 'Список моделей' }))
    .getByRole('option', { name: model || 'По умолчанию провайдера' }))
}

async function hiveModelOptions(dialog: HTMLElement): Promise<string[]> {
  const button = within(dialog).getByRole('button', { name: 'Модель Улья' })
  await userEvent.click(button)
  const options = within(within(dialog).getByRole('listbox', { name: 'Список моделей' }))
    .getAllByRole('option').map((option) => option.textContent ?? '')
    .filter((name) => name !== 'По умолчанию провайдера')
  await userEvent.click(button)
  return options
}

async function openQueenChatDrawer(): Promise<void> {
  await userEvent.click(await screen.findByRole('button', { name: 'Написать Еве' }))
}

function render(ui: React.ReactElement): ReturnType<typeof rtlRender> {
  const result = rtlRender(<ProviderStateProvider>{ui}</ProviderStateProvider>)
  return {
    ...result,
    rerender: (nextUi: React.ReactElement) => result.rerender(<ProviderStateProvider>{nextUi}</ProviderStateProvider>)
  }
}

const calls: Array<{ command: string; payload: unknown }> = []
let nextSequence = 1
let providerOverrides: Record<string, unknown> = {}
let honeycombWorldResponse: HoneycombWorldOutcome | null = null
let honeycombWorldResponseAfterFirst: HoneycombWorldOutcome | null = null
let honeycombWorldRequestCount = 0
let honeycombDeltaResponse: HoneycombWorldDeltaOutcome | null = null
let cityMapResponse: HiveCityMapOutcome | null = null
let directHiveSnapshot: Record<string, unknown> | null = null
let pickedHiveProjectFolder = 'D:/repo-two'

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

function event(eventType: string, payload: Record<string, unknown>, taskId = ''): CoreEvent {
  return { sequenceId: nextSequence++, taskId, eventType, payload: JSON.stringify(payload) }
}

function cityIsland(id: string, name: string, buildingPath: string): CityIsland {
  return {
    id,
    name,
    role: id === 'capital-evohime' ? 'capital' : 'satellite',
    source: 'live_workspace',
    status: 'ready',
    reason: null,
    ecosystem: 'dotnet',
    structure_hash: '1'.repeat(32),
    revision_hash: '2'.repeat(32),
    accent_hue: 210,
    districts: [{ id: 'app', label: 'Приложение', kind: 'app' }],
    buildings: [{
      id: buildingPath,
      name: name,
      district_id: 'app',
      kind: 'module',
      relative_path: buildingPath,
      file_count: 4,
      line_count: 120,
      height_weight_bp: 500,
      language: 'C#'
    }],
    edges: [],
    total_files: 4,
    total_lines: 120
  }
}

function hiveConversationPage(
  operation: 'history' | 'live',
  entries: readonly { kind: string; taskId: string; payload: Record<string, unknown>; timestampMs?: number; runId?: string }[],
  firstSequence = 1
): CoreEvent {
  const events: ConversationEventProjection[] = entries.map((entry, index) => ({
    schemaVersion: 1,
    conversationId: 'hive-system-chat',
    eventId: `hive-${operation}-${nextSequence}-${index}`,
    sequence: firstSequence + index,
    timestampMs: entry.timestampMs ?? Date.now(),
    kind: entry.kind,
    category: 'message',
    payload: entry.payload,
    correlationId: '',
    causationId: '',
    taskId: entry.taskId,
    runId: entry.runId ?? entry.taskId,
    turnId: entry.taskId,
    clientMessageId: '',
    persistenceClass: 'durable',
    sensitivity: 'internal'
  }))
  return {
    coreInstanceId: 'test-core',
    sessionEpoch: 1,
    sequenceId: 0,
    taskId: '',
    eventType: `conversation.${operation}`,
    payload: '',
    conversationEventLog: {
      schemaVersion: 1,
      operation,
      conversationId: 'hive-system-chat',
      events,
      oldestSequence: events[0]?.sequence ?? 0,
      newestSequence: events.at(-1)?.sequence ?? 0,
      hasOlder: false,
      hasNewer: false,
      earliestAvailableSequence: 1,
      errorCode: ''
    }
  }
}

function hiveConversationAcceptError(errorCode: string): CoreEvent {
  return {
    coreInstanceId: 'test-core',
    sessionEpoch: 1,
    sequenceId: 0,
    taskId: '',
    eventType: 'conversation.accept',
    payload: '',
    conversationEventLog: {
      schemaVersion: 1,
      operation: 'accept',
      conversationId: 'hive-system-chat',
      events: [],
      oldestSequence: 0,
      newestSequence: 0,
      hasOlder: false,
      hasNewer: false,
      earliestAvailableSequence: 0,
      errorCode
    }
  }
}

/** Базовые данные для проверок панели Улья. */
function snapshot(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    schema_version: 5,
    queen: { status: 'active', name: 'EvoHime', reason: '', wake_at_ms: null },
    metrics: {
      total_agents_online: 2,
      active_tasks: 3,
      average_task_time_sec: 0,
      tasks_today: 0,
      efficiency_percent: 98
    },
    departments: [
      { role: 'developer', active_count: 1, max_capacity: 4 },
      { role: 'researcher', active_count: 1, max_capacity: 4 }
    ],
    active_agents: [
      {
        id: 'run-1:dev-01',
        display_name: 'Разработчик IPC · 1',
        role: 'developer',
        current_action: 'executing',
        depth: 1,
        spawned_subagents: 1,
        ceiling: 4
      },
      {
        id: 'run-1:worker:hop2',
        display_name: 'Исследователь отчётов · 2',
        role: 'researcher',
        current_action: 'validating report',
        depth: 2,
        spawned_subagents: 0,
        ceiling: 1
      }
    ],
    task_flow: { processing: 2, analyzing: 1, generating_plan: 0 },
    limits: { max_subagents_per_worker: 16, max_parallel_subagents: 0 },
    budget: {
      provider: 'literouter',
      history_available: true,
      model: 'gpt-4o-mini:free',
      requests_last_minute: 1,
      requests_last_hour: 3,
      requests_last_day: 7,
      minute_cap: 5,
      hour_cap: 190,
      day_cap: 0,
      minute_exhausted: false,
      hour_exhausted: false,
      day_exhausted: false,
      daily_cost_available: true,
      daily_cost_nano_usd: 120_000_000
    },
    daily_budget_usd: 0.5,

    proactive_evolution_enabled: false,
    pulse_status: 'active',
    next_wake_at_ms: Date.now() + 1_800_000,
    ...overrides
  }
}

const manualHiveProjects = [
  { project_id: 'project-first', path: 'C:/Repos/First', name: 'First', permissions: { read: true }, queen: { status: 'idle' } },
  { project_id: 'project-second', path: 'D:/Repos/Second', name: 'Second', permissions: { read: true }, queen: { status: 'idle' } }
]

function providerProfile(model: string, configured: boolean): Record<string, unknown> {
  return { model, baseUrl: '', tier: configured ? 'free' : 'paid', configured }
}

function providerSummary(overrides: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    provider: 'literouter',
    model: 'gpt-4o-mini:free',
    baseUrl: '',
    tier: 'free',
    configured: true,
    profiles: {
      literouter: providerProfile('gpt-4o-mini:free', true),
      openai_compatible: providerProfile('', false),
      openai_responses: providerProfile('', false),
      ollama: providerProfile('llama3.2', true)
    },
    ...overrides
  }
}

beforeEach(() => {
  calls.length = 0
  nextSequence = 1
  providerOverrides = {}
  honeycombWorldResponse = null
  honeycombWorldResponseAfterFirst = null
  honeycombWorldRequestCount = 0
  honeycombDeltaResponse = null
  cityMapResponse = null
  directHiveSnapshot = null
  pickedHiveProjectFolder = 'D:/repo-two'
  window.localStorage.clear()
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, payload: unknown) => {
      calls.push({ command, payload })
      if (command === 'shell.pickHiveProjectFolder') return ok({ cancelled: false, path: pickedHiveProjectFolder })
      if (command === 'core.setHiveSetting' || command === 'core.hiveProjectLifecycle') return ok({ accepted: true })
      if (command === 'hive.getHoneycombWorld') {
        const response = honeycombWorldRequestCount > 0 && honeycombWorldResponseAfterFirst
          ? honeycombWorldResponseAfterFirst
          : honeycombWorldResponse
        honeycombWorldRequestCount += 1
        if (response) return ok(response)
      }
      if (command === 'hive.getHoneycombDelta' && honeycombDeltaResponse) return ok(honeycombDeltaResponse)
      if (command === 'hive.getCityMap' && cityMapResponse) return ok(cityMapResponse)
      if (command === 'hive.getState' && directHiveSnapshot) return ok({ available: true, snapshot: directHiveSnapshot })
      if (command === 'chat.open') return ok(null)
      if (command === 'core.getConversationEvents' || command === 'core.subscribeConversationEvents') return ok({ accepted: true })
      if (command === 'chat.create') {
        return ok({
          id: 'chat-created-1',
          workspacePath: null,
          title: 'Новый чат',
          createdMs: 1,
          updatedMs: 1,
          taskIds: [],
          messages: [],
          workbenchPresentation: { activeTab: 'summary' }
        })
      }
      if (command === 'chat.appendPrompt') return ok(null)
      if (command === 'provider.get') return ok(providerSummary(providerOverrides))
      if (command === 'provider.select') {
        return ok({ summary: providerSummary({ provider: 'ollama', model: 'llama3.2', tier: 'free' }), restarted: true })
      }
      return ok({ accepted: true })
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})

afterEach(() => {
  vi.useRealTimers()
  cleanup()
})

describe('hive dashboard', () => {
  it('opens the Queen drawer from a navigation request without sending a task or enabling autonomy', async () => {
    const onChatRequestHandled = vi.fn()
    render(<HiveDashboard connection="connected" events={[]} openChatRequested onChatRequestHandled={onChatRequestHandled} />)
    const drawer = await screen.findByRole('complementary', { name: 'Диалог с Королевой Евой' })
    expect(drawer).toBeTruthy()
    expect(onChatRequestHandled).toHaveBeenCalled()
    expect(calls.some(({ command }) => command === 'core.startTask' || command === 'core.setHiveSetting')).toBe(false)
  })

  it('shows only the selected project city on the Hive map', async () => {
    const onProjectSelected = vi.fn()
    const generatedWorld = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 2,
      agentCount: 2,
      remodelSeed: 0
    })
    const [primaryCity, secondaryCity] = generatedWorld.cities
    expect(primaryCity).toBeDefined()
    expect(secondaryCity).toBeDefined()
    expect(primaryCity?.modules.length).toBeGreaterThan(1)
    honeycombWorldResponse = {
      available: true,
      world: {
        ...generatedWorld,
        cities: generatedWorld.cities.map((city, index) => ({
          ...city,
          projectPath: index === 0 ? 'C:/Repos/EvoHime' : 'D:/Repos/CodexGUI'
        }))
      }
    }
    cityMapResponse = {
      available: true,
      snapshot: {
        schema_version: 1,
        generated_at_ms: Date.now(),
        revision_hash: '3'.repeat(32),
        capital: cityIsland('capital-evohime', 'EvoHime', 'crates/evohime-core'),
        satellites: [cityIsland('sat-0000000000000001', 'CodexGUI', 'src/CodexGUI')]
      }
    }
    const projectPermissions = {
      read: true,
      edit: false,
      run_commands: false,
      commit: false,
      push: false,
      git_push_policy: 'manual',
      allow_self_tools: false,
      allow_autonomous_pulse: false
    }

    const { unmount } = render(
      <HiveDashboard
        connection="connected"
        onProjectSelected={onProjectSelected}
        events={[event('hive_state.snapshot', snapshot({
          projects: [
            {
              project_id: 'project-evohime',
              path: 'C:/Repos/EvoHime',
              name: 'EvoHime',
              permissions: projectPermissions,
              queen: { status: 'active' },
              active_agents_count: 0,
              attention_count: 5,
              daily_cost_nano_usd: null,
              requests_today: 0,
              survey_stale: false
            },
            {
              project_id: 'project-codexgui',
              path: 'D:/Repos/CodexGUI',
              name: 'CodexGUI',
              permissions: projectPermissions,
              queen: { status: 'active' },
              active_agents_count: 0,
              attention_count: 0,
              daily_cost_nano_usd: null,
              requests_today: 0,
              survey_stale: false
            }
          ]
        }))]}
      />
    )

    await waitFor(() => {
      const scene = screen.getByTestId('hive-city-scene')
      expect(scene.getAttribute('data-city-id')).toBe(primaryCity?.id)
      expect(scene.getAttribute('data-project-building-count')).toBe(String(primaryCity?.modules.length))
      expect(onProjectSelected).toHaveBeenLastCalledWith({ name: 'EvoHime', path: 'C:/Repos/EvoHime' })
    })

    expect(screen.getByRole('option', { name: 'EvoHime' })).toBeTruthy()
    expect(screen.queryByRole('option', { name: 'EvoHime (!5)' })).toBeNull()
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'project-codexgui')
    await waitFor(() => {
      const scene = screen.getByTestId('hive-city-scene')
      expect(scene.getAttribute('data-city-id')).toBe(secondaryCity?.id)
      expect(scene.getAttribute('data-project-building-count')).toBe(String(secondaryCity?.modules.length))
      expect(onProjectSelected).toHaveBeenLastCalledWith({ name: 'CodexGUI', path: 'D:/Repos/CodexGUI' })
    })
    unmount()
    expect(onProjectSelected).toHaveBeenLastCalledWith(null)
  })

  it('resyncs the full project map when the Honeycomb delta is unavailable', async () => {
    vi.useFakeTimers()
    const fullWorld = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 0,
      remodelSeed: 0
    })
    const projectPath = 'D:/github/TrayCharge'
    const staleWorld = {
      ...fullWorld,
      cities: fullWorld.cities.map((city) => ({ ...city, projectPath, modules: [] }))
    }
    const recoveredWorld = {
      ...fullWorld,
      cities: fullWorld.cities.map((city) => ({ ...city, projectPath }))
    }
    honeycombWorldResponse = { available: true, world: staleWorld }
    honeycombWorldResponseAfterFirst = { available: true, world: recoveredWorld }
    honeycombDeltaResponse = { available: false, delta: null }
    cityMapResponse = {
      available: true,
      snapshot: {
        schema_version: 1,
        generated_at_ms: Date.now(),
        revision_hash: '4'.repeat(32),
        capital: cityIsland('capital-traycharge', 'TrayCharge', '.'),
        satellites: []
      }
    }

    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ projects: [
          {
            project_id: 'project-traycharge',
            path: projectPath,
            name: 'TrayCharge',
            permissions: { read: true },
            queen: { status: 'idle' },
            active_agents_count: 0,
            attention_count: 0,
            survey_stale: false
          }
        ] }))]}
      />
    )

    const scene = screen.getByTestId('hive-city-scene')
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0)
    })
    expect(scene.getAttribute('data-project-building-count')).toBe('1')

    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000)
    })
    expect(scene.getAttribute('data-project-building-count')).toBe(String(fullWorld.cities[0]?.modules.length))
    expect(honeycombWorldRequestCount).toBeGreaterThanOrEqual(2)
  })

  it('displays the latest Core project summary and changes the period', async () => {
    const project = { project_id: 'project-a', path: 'C:/project-a', name: 'Проект А', permissions: {}, queen: { status: 'active' } }
    const counts = (reads: number, writes: number) => ({
      tasks_started: 1, tasks_completed: 0, tasks_failed: 0, tasks_stopped: 0,
      delegated_agents: 1, files_targeted: writes, file_write_calls: writes,
      successful_file_writes: 0, command_calls: 0, read_calls: reads, tool_calls: reads + writes
    })
    const detail = (reads: number) => event('hive_project.detail', {
      project_id: 'project-a', found: true,
      history: { project_id: 'project-a', truncated: false, periods: {
        day: counts(reads, 2), week: counts(9, 3), month: counts(12, 4)
      } }
    })
    render(<HiveDashboard connection="connected" events={[
      detail(4), detail(1), event('hive_state.snapshot', snapshot({ projects: [project] }))
    ]} />)
    await userEvent.click(screen.getByRole('button', { name: 'Сводка' }))
    const summary = await screen.findByRole('region', { name: 'Сводка работы Улья' })
    const outcomes = within(summary).getByRole('group', { name: 'Результаты за период' })
    expect(within(outcomes).getByText('Начато').parentElement?.textContent).toContain('1')
    expect(within(outcomes).getByText('Завершено').parentElement?.textContent).toContain('0')
    expect(within(summary).getByRole('region', { name: 'Работа агентов' })).toBeTruthy()
    expect(within(summary).getByRole('region', { name: 'Запись файлов' })).toBeTruthy()
    expect(within(summary).getByText('Чтений и поисков').parentElement?.textContent).toContain('4')
    expect(within(summary).getByText('Попыток записи').parentElement?.textContent).toContain('2')
    await userEvent.click(within(summary).getByRole('button', { name: 'Неделя' }))
    expect(within(summary).getByText('Чтений и поисков').parentElement?.textContent).toContain('9')
    expect(calls.some((call) => call.command === 'core.hiveProjectDetail'
      && (call.payload as { projectId: string }).projectId === 'project-a')).toBe(true)
  })

  it('separates completed outcomes and period failures from the recent child snapshot', async () => {
    const project = { project_id: 'project-a', path: 'C:/project-a', name: 'Проект А', permissions: {}, queen: { status: 'active' }, attention_count: 6 }
    const counts = {
      tasks_started: 16, tasks_completed: 11, tasks_successful: 5, tasks_partial: 6,
      tasks_budget_exhausted: 0, tasks_other_completion: 0, tasks_failed: 2, tasks_stopped: 3,
      child_failures: 1, delegated_agents: 9, files_targeted: 0, file_write_calls: 0,
      successful_file_writes: 0, command_calls: 0, read_calls: 0, tool_calls: 0,
      task_failure_details: [
        { timestamp_ms: 1766660000000, state: 'failed', error_code: 'provider_quota_exhausted', phase: 'task.execute', http_status: 402 },
        { timestamp_ms: 1766660002000, state: 'failed', error_code: 'hive_codex_recovery_required', phase: 'hive.codex.recovery' }
      ],
      child_failure_details: [{ timestamp_ms: 1766660001000, state: 'timed_out', role: 'researcher', error_code: null }]
    }
    const detail = event('hive_project.detail', {
      project_id: 'project-a', found: true,
      history: { project_id: 'project-a', truncated: true, periods: {
        day: counts, week: { ...counts, tasks_started: 18, tasks_completed: 13, tasks_waiting_for_ci: 2, child_failures: 2 }, month: counts
      } }
    })
    render(<HiveDashboard connection="connected" events={[detail, event('hive_state.snapshot', snapshot({ projects: [project] }))]} />)
    await userEvent.click(screen.getByRole('button', { name: 'Сводка' }))
    const summary = await screen.findByRole('region', { name: 'Сводка работы Улья' })
    expect(within(summary).getByText('Остановлено').parentElement?.textContent).toContain('3')
    expect(within(summary).getByText('Успешно').parentElement?.textContent).toContain('5')
    expect(within(summary).getByText('Частично').parentElement?.textContent).toContain('6')
    expect(within(summary).queryByText('Ожидание CI')).toBeNull()
    const analysis = within(summary).getByRole('region', { name: 'Разбор ошибок' })
    const task = within(analysis).getByText('Ошибки задач за период')
    expect(task.closest('summary')?.textContent).toContain('2')
    await userEvent.click(task)
    expect(within(analysis).getByText('provider_quota_exhausted · task.execute')).toBeTruthy()
    expect(analysis.textContent).toContain('HTTP 402')
    expect(within(analysis).getByText('hive_codex_recovery_required · hive.codex.recovery')).toBeTruthy()
    expect(analysis.textContent).toContain('Сессия Codex требует сверки состояния')
    const child = within(analysis).getByText('Неудачные назначения за период')
    expect(child.closest('summary')?.textContent).toContain('1')
    await userEvent.click(child)
    expect(within(analysis).getByText('Причина не записана в журнале.')).toBeTruthy()
    expect(within(analysis).getByText('Исследователь')).toBeTruthy()
    expect(within(analysis).getByText('Недавний снимок Улья: 6')).toBeTruthy()
    await userEvent.click(within(summary).getByRole('button', { name: 'Неделя' }))
    expect(within(analysis).getByText('Неудачные назначения за период').closest('summary')?.textContent).toContain('2')
    expect(within(summary).getByText('Ожидание CI').textContent).toContain('2')
    expect(within(summary).getByText('Успешно').parentElement?.textContent).toContain('5')
  })

  it('displays project-specific measured tokens, request latency and separate Codex turns without inventing zero', async () => {
    const project = { project_id: 'project-a', path: 'C:/project-a', name: 'Проект А', permissions: {}, queen: { status: 'active' } }
    const counts = (model_activity: Record<string, unknown> | null) => ({
      tasks_started: 1, tasks_completed: 0, tasks_failed: 0, tasks_stopped: 0,
      delegated_agents: 1, files_targeted: 0, file_write_calls: 0,
      successful_file_writes: 0, command_calls: 0, read_calls: 2, tool_calls: 2, model_activity
    })
    const model = {
      input_tokens: 100, output_tokens: 20, cached_input_tokens: 40, total_tokens: 120,
      model_requests: 3, mean_response_ms: 510, usage_samples: 2, cache_samples: 1,
      latency_samples: 2, codex_logical_turns: 4, usage_available: true, requests_available: true, truncated: false
    }
    const detail = event('hive_project.detail', {
      project_id: 'project-a', found: true,
      history: { project_id: 'project-a', truncated: false, periods: {
        day: counts(model), week: counts({ ...model, input_tokens: 500, output_tokens: 25, total_tokens: 525,
          cached_input_tokens: null, cache_samples: 0, model_requests: null, mean_response_ms: null,
          latency_samples: null, codex_logical_turns: 6 }),
        month: counts(null)
      } }
    })
    render(<HiveDashboard connection="connected" events={[detail, event('hive_state.snapshot', snapshot({ projects: [project] }))]} />)
    await userEvent.click(screen.getByRole('button', { name: 'Сводка' }))
    const summary = await screen.findByRole('region', { name: 'Сводка работы Улья' })
    const metrics = within(summary).getByRole('region', { name: 'Модели и токены' })
    const value = (label: string) => within(metrics).getByText(label).parentElement?.querySelector('strong')?.textContent
    expect(value('Всего токенов API')).toBe('120')
    expect(value('Входные')).toBe('100')
    expect(value('Выходные')).toBe('20')
    expect(value('Из кеша')).toBe('40')
    expect(value('Отправок API')).toBe('3')
    expect(value('Средний ответ')).toBe('510 мс')
    expect(metrics.textContent).toContain('Запущенные ходы Codex: 4')
    expect(metrics.textContent).toContain('Ответы с временем: 2/3')
    await userEvent.click(within(summary).getByRole('button', { name: 'Неделя' }))
    expect(value('Всего токенов API')).toBe('525')
    expect(value('Из кеша')).toBe('—')
    expect(value('Отправок API')).toBe('—')
    expect(value('Средний ответ')).toBe('—')
    await userEvent.click(within(summary).getByRole('button', { name: 'Месяц' }))
    expect(value('Всего токенов API')).toBe('—')
    expect(metrics.textContent).toContain('Нет подтверждённых измерений моделей за период.')
  })

  it('does not render watched repositories panel in the hive dock', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({
          watched_repositories: [
            { path: 'D:/work/projects/EvoHime', status: 'idle', last_scanned_at_ms: null, current_task: null }
          ]
        }))]}
      />
    )

    expect(await screen.findByRole('region', { name: 'Улей (Hive)' })).toBeTruthy()
    expect(screen.queryByRole('heading', { name: 'Улей (Hive)' })).toBeNull()
    expect(screen.queryByRole('region', { name: 'Проекты под наблюдением' })).toBeNull()
  })

  it('shows the saved setting separately from the whole-Hive count until project scope is confirmed', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({
          limits: { max_subagents_per_worker: 16, max_parallel_subagents: 28 },
          departments: [{ role: 'researcher', active_count: 2, max_capacity: 16 }]
        }))]}
      />
    )
    const capacity = await screen.findByTestId('hive-parallel-capacity')
    expect(capacity.textContent).toBe('Проект: — · Весь улей: 2 · Настройка: 28')
    expect(capacity.textContent).not.toContain('2 / 28')
    expect(capacity.textContent).not.toContain('16')
  })

  it('uses the selected project count with an explicitly enforced project limit', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({
          limits: { max_subagents_per_worker: 16, max_parallel_subagents: 28, parallel_subagents_scope: 'project' },
          metrics: { total_agents_online: 31 },
          projects: [
            { project_id: 'p1', path: 'C:/Repos/One', name: 'One', active_agents_count: 21 },
            { project_id: 'p2', path: 'C:/Repos/Two', name: 'Two', active_agents_count: 10 }
          ]
        }))]}
      />
    )
    const capacity = await screen.findByTestId('hive-parallel-capacity')
    expect(capacity.textContent).toBe('Проект: 21 / 28 · Весь улей: 31')
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'p2')
    expect(capacity.textContent).toBe('Проект: 10 / 28 · Весь улей: 31')
  })

  it('uses the same selected-project count in the toolbar and overview, and leaves incomplete metrics unknown', async () => {
    const eventState = event('hive_state.snapshot', snapshot({
      metrics: { total_agents_online: 31, active_tasks: 4 },
      limits: { max_parallel_subagents: 28, parallel_subagents_scope: 'project' },
      projects: [
        { project_id: 'p-one', path: 'D:/one', name: 'One', active_agents_count: 2 },
        { project_id: 'p-two', path: 'D:/two', name: 'Two', active_agents_count: 29 }
      ],
      active_agents: [
        { id: 'one-a', project_id: 'p-one', role: 'developer', current_action: 'running' },
        { id: 'one-b', project_id: 'p-one', role: 'researcher', current_action: 'waiting for approval' },
        { id: 'two-a', project_id: 'p-two', role: 'developer', current_action: 'running' }
      ],
      budget: { provider: 'literouter', model: 'gpt-4o-mini:free', history_available: true, requests_last_minute: 3,
        requests_last_day: 7, limits: { rpm: 5, rpd: 0 }, daily_cost_available: false }
    }))
    const view = render(<HiveDashboard connection="connected" events={[eventState]} />)
    expect((await screen.findByTestId('hive-parallel-capacity')).textContent).toBe('Проект: 2 / 28 · Весь улей: 31')
    const readValues = (id: string) => [...screen.getByTestId(id).querySelectorAll('dd')].map((item) => item.textContent)
    expect(screen.getByTestId('hive-overview-project-count').textContent).toBe('2')
    expect(readValues('hive-overview-agent-breakdown')).toEqual(['1', '1', '0', '0'])
    expect(readValues('hive-overview-queue')).toEqual(['—', '—', '—'])
    expect(readValues('hive-overview-resources')).toEqual(['—', '—', '—', '—'])
    expect(screen.getByTestId('hive-overview-budget').textContent).toBe('Бюджет: —')
    expect(screen.getByTestId('hive-overview-flow').textContent).toBe('за 4 часа: — / — · за сутки: 7 / —')
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'p-two')
    expect(screen.getByTestId('hive-parallel-capacity').textContent).toBe('Проект: 29 / 28 · Весь улей: 31')
    expect(screen.getByTestId('hive-overview-project-count').textContent).toBe('29')
    expect(readValues('hive-overview-agent-breakdown')).toEqual(['—', '—', '—', '—'])
    view.rerender(<HiveDashboard connection="fatal" events={[eventState]} />)
    expect(screen.getByTestId('hive-overview-project-count').textContent).toBe('—')
    expect(screen.queryByTestId('hive-overview-flow')).toBeNull()
  })

  it('reads recent measured host percentages only from Core, inverting available memory and free disk', async () => {
    const now = Date.now()
    const metric = (value: number, overrides: Record<string, unknown> = {}) => ({
      value, status: 'available', unit: 'percent', source: 'core-host-collector', observed_at_ms: now,
      freshness_ms: 5_000, ...overrides
    })
    // The daemon snapshot may win for ordinary Hive state, but it does not own host telemetry.
    directHiveSnapshot = snapshot({ host_resources: { observed_at_ms: now, cpu_percent: metric(99) } })
    const host = { observed_at_ms: now, cpu_percent: metric(24), memory_available_percent: metric(38),
      storage_free_percent: metric(59), gpu_percent: null }
    const view = render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ host_resources: host }))]} />)
    const readHost = () => [...screen.getByTestId('hive-overview-resources').querySelectorAll('dd')].map((item) => item.textContent)
    await waitFor(() => expect(readHost()).toEqual(['24%', '62%', '—', '41%']))
    expect(screen.getByTestId('hive-overview-host-summary').textContent).toBe('CPU 24% · RAM 62% · GPU — · Диск 41%')
    view.rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({}))]} />)
    expect(readHost()).toEqual(['~24%', '~62%', '—', '~41%'])
    expect(screen.getByTestId('hive-overview-resources').querySelectorAll('[data-stale="true"]')).toHaveLength(3)
    expect(screen.getByTestId('hive-overview-host-summary').getAttribute('title')).toBe('Последний замер — данные устарели')
    view.rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ host_resources: host }))]} />)
    expect(readHost()).toEqual(['24%', '62%', '—', '41%'])
    const malformed = { observed_at_ms: now, cpu_percent: metric(101),
      memory_available_percent: metric(55, { observed_at_ms: now - 100, freshness_ms: 10 }),
      storage_free_percent: metric(100), gpu_percent: metric(23, { status: 'unsupported' }) }
    view.rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ host_resources: malformed }))]} />)
    await waitFor(() => expect(readHost()).toEqual(['—', '—', '—', '0%']))
    // Replayed or daemon-only samples never fill the live resource bars.
    view.rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ host_resources: { ...host, observed_at_ms: now - 6_000 } }))]} />)
    expect(readHost()).toEqual(['—', '—', '—', '—'])
    view.rerender(<HiveDashboard connection="fatal" events={[event('hive_state.snapshot', snapshot({ host_resources: host }))]} />)
    expect(readHost()).toEqual(['—', '—', '—', '—'])
  })

  it('does not present a generic task graph as an authoritative Hive queue', async () => {
    const projection = { project_id: 'p-one', observed_at_ms: Date.now(), complete: true,
      counts: { active: 0, queued: 11, waiting: 0, error: 0, unclassified: 0 }, items: [], items_complete: false, item_limit: 128 }
    const graph = { ...event('task.graph', { project_id: 'p-one', project_queue: projection }), projectQueue: projection }
    render(<HiveDashboard connection="connected" events={[graph, event('hive_state.snapshot', snapshot({ projects: [
      { project_id: 'p-one', path: 'D:/one', name: 'One', active_agents_count: 0 }
    ] }))]} />)
    expect([...((await screen.findByTestId('hive-overview-queue')).querySelectorAll('dd'))].map((item) => item.textContent)).toEqual(['—', '—', '—'])
    expect(calls.some((call) => String(call.command) === 'hive.getProjectQueue')).toBe(false)
  })

  it('shows actual zero and automatic limit, and avoids inventing missing counts', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({
          limits: { max_parallel_subagents: 0, parallel_subagents_scope: 'project' },
          metrics: {},
          active_agents: [],
          projects: [
            { project_id: 'p1', path: 'C:/Repos/One', name: 'One', active_agents_count: 0 },
            { project_id: 'p2', path: 'C:/Repos/Two', name: 'Two' }
          ]
        }))]}
      />
    )
    const capacity = await screen.findByTestId('hive-parallel-capacity')
    expect(capacity.textContent).toBe('Проект: 0 / Авто · Весь улей: —')
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'p2')
    expect(capacity.textContent).toBe('Проект: — / Авто · Весь улей: —')
  })

  it('shows a selected project override and describes the real Codex adapter ceiling separately', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({
      hive_execution_backend: 'codex_cli',
      limits: { max_parallel_subagents: 28, codex_cli_batch_limit: 8, codex_cli_batch_limit_reason: 'adapter' },
      metrics: { total_agents_online: 31 },
      projects: [
        { project_id: 'p1', path: 'C:/Repos/One', name: 'One', active_agents_count: 21, max_parallel_subagents: 0 },
        { project_id: 'p2', path: 'C:/Repos/Two', name: 'Two', active_agents_count: 10, max_parallel_subagents: null }
      ]
    }))]} />)
    const capacity = await screen.findByTestId('hive-parallel-capacity')
    expect(capacity.textContent).toBe('Проект: 21 · Весь улей: 31 · Настройка: Авто')
    expect(screen.getByText('Codex CLI: один пакет — до 8 (ограничение адаптера)')).toBeTruthy()
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'p2')
    expect(capacity.textContent).toBe('Проект: 10 · Весь улей: 31 · Настройка: 28')
  })

  it('saves a project override independently and only confirms it from Core state', async () => {
    const path = 'D:/repo-one'
    const makeEvent = (override?: number | null): CoreEvent => event('hive_state.snapshot', snapshot({
      watched_repositories: [path],
      limits: { max_parallel_subagents: 28 },
      projects: [{ project_id: 'p-one', path, name: 'Repo One', max_parallel_subagents: override, direct_batch_ceiling: 8 }]
    }))
    const rendered = render(<HiveDashboard connection="connected" events={[makeEvent()]} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    expect(within(dialog).queryByLabelText('Индивидуальный максимум агентов — Repo One')).toBeNull()
    rendered.rerender(<HiveDashboard connection="connected" events={[makeEvent(null)]} />)
    const input = await within(dialog).findByLabelText('Индивидуальный максимум агентов — Repo One')
    const card = input.closest('li')!
    expect(input).toHaveProperty('value', '')
    expect(within(card).getByText(/Верхний предел одного прямого пакета: 8/)).toBeTruthy()
    await userEvent.type(input, '257')
    expect(within(card).getByRole('button', { name: 'Сохранить индивидуальный лимит — Repo One' })).toHaveProperty('disabled', true)
    await userEvent.clear(input)
    await userEvent.type(input, '0')
    await userEvent.click(within(card).getByRole('button', { name: 'Сохранить индивидуальный лимит — Repo One' }))
    expect(calls).toContainEqual({ command: 'core.setHiveSetting', payload: {
      key: 'project_max_parallel_subagents', value: JSON.stringify({ project_id: 'p-one', max_parallel_subagents: 0 })
    } })
    expect(within(card).queryByText(/Индивидуальный лимит сохранён/)).toBeNull()
    rendered.rerender(<HiveDashboard connection="connected" events={[makeEvent(0)]} />)
    expect(await within(card).findByText(/Индивидуальный лимит сохранён/)).toBeTruthy()
    await userEvent.clear(input)
    await userEvent.click(within(card).getByRole('button', { name: 'Сохранить индивидуальный лимит — Repo One' }))
    expect(calls).toContainEqual({ command: 'core.setHiveSetting', payload: {
      key: 'project_max_parallel_subagents', value: JSON.stringify({ project_id: 'p-one', max_parallel_subagents: null })
    } })
    expect(calls.some(({ command, payload }) => command === 'core.setHiveSetting' &&
      (payload as { key?: string }).key === 'max_parallel_subagents')).toBe(false)
  })

  it('hive_dashboard_renders_all_sections', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot())]}
      />
    )

    expect(await screen.findByRole('region', { name: 'Улей (Hive)' })).toBeTruthy()
    expect(screen.getByRole('region', { name: 'Департаменты улья' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Написать Еве' })).toBeTruthy()
    const logsSection = screen.getByRole('region', { name: 'Ход работы Королевы' })
    expect(within(logsSection).queryByRole('button', { name: 'Диалог с Королевой Евой' })).toBeNull()
    expect(document.querySelector('.hive-dock__card--launcher')).toBeNull()
    const agentsHeading = screen.getByRole('heading', { name: 'Активные агенты (2)' })
    expect(agentsHeading).toBeTruthy()
    expect(agentsHeading.closest('.hive-dock')).toBeNull()

    // Департаменты отрисовываются на Canvas-карте выбранного проекта; наличие
    // секции и сцены проверяет контракт отображения, а данные департаментов
    // участвуют в расчёте узлов и подписей карты.
    expect(screen.getByTestId('hive-city-scene')).toBeTruthy()
    const map = within(screen.getByRole('region', { name: 'Департаменты улья' }))
    expect(map.getByRole('heading', { name: 'Карта проекта' })).toBeTruthy()
    const legend = within(map.getByRole('list', { name: 'Цвета пульсов' }))
    expect(legend.getAllByRole('listitem').map((item) => item.textContent))
      .toEqual(['Чтение', 'Запись', 'Отчёт', 'Анализ', 'Решение'])
    expect(screen.getByTestId('hive-parallel-capacity').textContent).toBe('Проект: — · Весь улей: 2 · Настройка: Авто')
    const agents = screen.getByRole('region', { name: 'Активные агенты' })
    expect(within(agents).getAllByRole('button')).toHaveLength(2)
    expect(within(agents).getAllByRole('listitem').map((row) => row.querySelector('strong')?.textContent))
      .toEqual(['Разработчик IPC · 1', 'Исследователь отчётов · 2'])
    expect(agents.querySelectorAll('.hive-agent__eq')).toHaveLength(2)
    expect(agents.querySelectorAll('.hive-agent-button__avatar')).toHaveLength(2)
    expect(agents.textContent).not.toContain('Прогресс:')
    await userEvent.click(screen.getByRole('button', { name: 'Сводка' }))
    const summary = screen.getByRole('region', { name: 'Сводка работы Улья' })
    expect(within(summary).queryByText('Агентов онлайн')).toBeNull()
    expect(within(summary).queryByText('Метрики улья')).toBeNull()
    // Snapshot запрашивается у Core, а не берётся из мока.
    await waitFor(() => {
      expect(calls.some((call) => call.command === 'core.getHiveState')).toBe(true)
    })
  })

  it('shows the system architect alias without changing the agent filter identity', async () => {
    const active = { id: 'legacy-architect-id', display_name: 'Архитектор города', role: 'architect', current_action: 'executing' }
    const custom = { ...active, id: 'custom-agent-id', display_name: 'Архитектор города N' }
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ active_agents: [active, custom] }))]} />)
    const agents = within(await screen.findByRole('region', { name: 'Активные агенты' }))
    expect(agents.getAllByRole('listitem').map(row => row.querySelector('strong')?.textContent))
      .toEqual(['Архитектор системы', 'Архитектор города N'])
    const filter = screen.getByRole('combobox', { name: 'Фильтр по агенту' })
    expect(within(filter).getByRole('option', { name: 'Архитектор системы' })).toHaveProperty('value', 'legacy-architect-id')
    expect(active.display_name).toBe('Архитектор города')
  })

  it('keeps individual names when agents share a role and the team changes', async () => {
    const first = { id: 'a', display_name: 'Исследователь зависимостей · 3', role: 'researcher', current_action: 'executing' }
    const second = { ...first, id: 'b', display_name: 'Исследователь отчётов · 4' }
    const third = { ...first, id: 'c', display_name: 'Исследователь карты · 5', current_action: 'completed' }
    const dashboard = (agents: typeof first[]) => (
      <HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ active_agents: agents }))]} />
    )
    const { rerender } = render(dashboard([first, second, third]))
    const list = within(await screen.findByRole('region', { name: 'Активные агенты' }))
    const names = () => list.getAllByRole('listitem').map((row) => row.querySelector('strong')?.textContent)
    expect(names()).toEqual(['Исследователь зависимостей · 3', 'Исследователь отчётов · 4', 'Исследователь карты · 5'])
    expect(list.getByText('Исследователь зависимостей · 3').closest('li')?.querySelector('.hive-agent__eq')).toBeTruthy()
    expect(list.getByText('Исследователь карты · 5').closest('li')?.querySelector('.hive-agent__eq')).toBeNull()
    // Idle/finished agents retain the same name, status, detail and activity
    // slots as active agents; only text/animation changes between snapshots.
    const slots = () => list.getAllByRole('listitem').map(row => ({
      labelRows: row.querySelector('.hive-agent-button__label')?.children.length,
      status: Boolean(row.querySelector('.hive-agent-button__primary')),
      detail: Boolean(row.querySelector('.hive-agent-button__detail')),
      activity: Boolean(row.querySelector('.hive-agent-button__activity'))
    }))
    const stableSlots = { labelRows: 3, status: true, detail: true, activity: true }
    expect(slots()).toEqual([stableSlots, stableSlots, stableSlots])

    rerender(dashboard([third, { ...second, current_action: 'completed' }]))
    await waitFor(() => expect(names()).toEqual(['Исследователь карты · 5', 'Исследователь отчётов · 4']))
    expect(slots()).toEqual([stableSlots, stableSlots])
    expect(list.getByText('Исследователь отчётов · 4').closest('li')?.querySelector('.hive-agent__eq')).toBeNull()

    rerender(dashboard([]))
    await waitFor(() => expect(list.getByText('Активных агентов нет.')).toBeTruthy())
    expect(list.queryByRole('listitem')).toBeNull()
  })

  it('shows only unanswered requests when Hive history lacks decision events', async () => {
    const history = hiveConversationPage('history', [
      {
        kind: 'approval_required',
        taskId: 'eva-pulse-1',
        payload: { approval_id: 'old', resolved: true, preview: { summary: 'Старая команда' } }
      },
      {
        kind: 'approval_required',
        taskId: 'eva-pulse-1',
        payload: { approval_id: 'new', preview: { summary: 'Новая команда' } }
      }
    ])
    render(<HiveDashboard connection="connected" events={[history]} />)

    expect(await screen.findByText('Новая команда')).toBeTruthy()
    expect(screen.queryByText('Старая команда')).toBeNull()
  })

  it('approval_banner_shows_and_hides', async () => {
    const events = [
      hiveConversationPage('history', [{
        kind: 'approval_required',
        taskId: 'task-1',
        payload: {
          approval_id: 'approval-1',
          tool_name: 'terminal_exec',
          permission: 'Execute',
          scope: 'workspace',
          preview: { summary: 'Запустить тесты' }
        }
      }])
    ]
    render(<HiveDashboard connection="connected" events={events} />)

    expect(await screen.findByText('Требуется ваше подтверждение')).toBeTruthy()
    const banner = screen.getByLabelText('Запрос подтверждения')
    expect(within(banner).getByText('Запустить тесты')).toBeTruthy()
    expect(banner.querySelector('.hive-approval__cost strong')?.textContent).toBe('—')

    await userEvent.click(within(banner).getByRole('button', { name: 'Разрешить' }))

    await waitFor(() => {
      expect(calls.find((call) => call.command === 'core.resolveApproval')?.payload).toMatchObject({
        approvalId: 'approval-1',
        granted: true
      })
    })
    await waitFor(() => {
      expect(screen.queryByText('Требуется ваше подтверждение')).toBeNull()
      expect(screen.queryByRole('button', { name: 'Разрешить' })).toBeNull()
    })
  })

  it('ui_shows_approval_from_an_eva_pulse_origin_task', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot()),
          event('approval.required', {
            approval_id: 'apr-pulse-1',
            tool_name: 'eva_workspace_git_commit',
            permission: 'GitWrite',
            scope: 'D:/eva',
            preview: { summary: 'Разрешить commit recovery-задачи?' }
          }, 'eva-pulse-7f1c')
        ]}
      />
    )

    const approval = screen.getByLabelText('Запрос подтверждения')
    expect(await within(approval).findByText('Разрешить commit recovery-задачи?')).toBeTruthy()
    await userEvent.click(within(approval).getByRole('button', { name: 'Разрешить' }))
    await waitFor(() => {
      expect(calls.find((call) => call.command === 'core.resolveApproval')?.payload).toMatchObject({
        approvalId: 'apr-pulse-1',
        granted: true
      })
    })
  })

  it('показывает недоступность карты вместе с работой агентов и ожиданием EvaPulse', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ observation_status: 'waiting_for_limits', next_wake_at_ms: Date.now() + 60_000 }))]}
      />
    )

    expect((await screen.findAllByText('Улей ожидает (лимиты)')).length).toBeGreaterThan(0)
    expect(await screen.findByTestId('hive-map-unavailable')).toBeTruthy()
    expect(screen.getByTestId('hive-observation-waiting-status')).toBeTruthy()
    expect(screen.getByTestId('hive-active-work-status')).toBeTruthy()
    expect(screen.queryByTestId('hive-pulse-paused')).toBeNull()
  })

  it('предпочитает отдельную hive.observation_status projection снимку Улья', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ observation_status: 'observing', next_wake_at_ms: null })),
          event('hive.observation_status', {
            schema_version: 1,
            owner: 'hive_observation',
            status: 'waiting_for_limits',
            enabled: true,
            next_wake_at_ms: Date.now() + 60_000
          })
        ]}
      />
    )

    expect((await screen.findAllByText('Улей ожидает (лимиты)')).length).toBeGreaterThan(0)
    await waitFor(() => {
      expect(calls.some((call) => call.command === 'core.getHiveObservationStatus')).toBe(true)
    })
  })

  it.each([
    ['configured_rpm_window', 'Улей ждёт: минутный лимит настроек'],
    ['configured_rph_window', 'Улей ждёт: часовой лимит настроек'],
    ['configured_token_quota_exhausted', 'Улей ждёт: настроенный лимит токенов'],
    ['provider_rate_limited', 'Улей ждёт: сигнал ограничения провайдера'],
    ['provider_quota_reset_known', 'Улей ждёт: исчерпана квота модели'],
    ['provider_quota_reset_unknown', 'Улей ждёт: квота исчерпана, время восстановления неизвестно'],
    ['provider_account_quota_exhausted', 'Улей ждёт: лимит аккаунта провайдера'],
    ['daily_budget_exhausted', 'Улей ждёт: дневной бюджет']
  ])('различает причины ожидания %s', async (reason, label) => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ observation_status: 'observing', next_wake_at_ms: null })),
          event('hive.observation_status', {
            schema_version: 1,
            owner: 'hive_observation',
            status: 'waiting_for_limits',
            enabled: true,
            reason,
            next_wake_at_ms: Date.now() + 60_000
          })
        ]}
      />
    )
    expect((await screen.findAllByText(label)).length).toBeGreaterThan(0)
  })

  it.each([
    ['hive_git_sync_fetch_failed', 'Git: не удалось обновить удалённую ветку'],
    ['hive_git_sync_dirty_behind', 'Git: локальные правки мешают обновлению'],
    ['hive_git_sync_diverged', 'Git: локальная и удалённая ветки разошлись'],
    ['untrusted-git-stderr', 'Ошибка наблюдения']
  ])('показывает блокировку синхронизации отдельно от лимитов: %s', async (reason, label) => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ observation_status: 'observing', next_wake_at_ms: null })),
          event('hive.observation_status', {
            schema_version: 1,
            owner: 'hive_observation',
            status: 'sleeping',
            enabled: true,
            reason,
            next_wake_at_ms: Date.now() + 60_000
          })
        ]}
      />
    )
    expect((await screen.findAllByText(label)).length).toBeGreaterThan(0)
    expect(screen.queryByText(reason)).toBeNull()
  })

  it('не выводит неизвестную причину ожидания как подтверждённое ограничение провайдера', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ observation_status: 'observing', next_wake_at_ms: null })),
          event('hive.observation_status', {
            schema_version: 1,
            owner: 'hive_observation',
            status: 'waiting_for_limits',
            enabled: true,
            reason: 'unsafe-provider-response',
            next_wake_at_ms: null
          })
        ]}
      />
    )
    expect((await screen.findAllByText('Улей ожидает (лимиты)')).length).toBeGreaterThan(0)
    expect(screen.queryByText('unsafe-provider-response')).toBeNull()
  })

  it('показывает бюджет на дашборде и настраивает провайдера и модель в Настройках улья', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot()),
          event('hive.model.catalog', { profile: 'ollama', models: ['qwen2.5-coder:7b', 'llama3.2:3b'], error: null })
        ]}
      />
    )

    await userEvent.click(await screen.findByText(/^Лимит: \d+ \/ \d+ за минуту$/))
    expect(await screen.findByRole('progressbar', { name: 'Расход дневного бюджета' })).toBeTruthy()
    expect(screen.getByText('Потрачено сегодня')).toBeTruthy()
    expect(screen.getByText('$0.12 / $0.50')).toBeTruthy()
    expect(screen.getByText(/Лимит: \$0\.50\/день • Остаток: \$0\.38/)).toBeTruthy()
    expect(screen.getByText('LiteRouter (Free)')).toBeTruthy()
    expect(screen.queryByLabelText('Провайдер улья')).toBeNull()
    expect(screen.queryByLabelText('Модель королевы')).toBeNull()

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    expect(dialog.parentElement?.parentElement).toBe(document.body)
    expect(dialog.parentElement?.classList.contains('hive-settings-overlay')).toBe(true)
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    const providerSelect = within(dialog).getByLabelText('Провайдер Улья')
    expect(within(providerSelect).getByRole('option', { name: 'UnoRouter' })).toHaveProperty('value', 'unorouter')
    expect(within(within(dialog).getByLabelText('Резервный провайдер Улья')).getByRole('option', { name: 'UnoRouter' })).toHaveProperty('value', 'unorouter')
    await userEvent.selectOptions(providerSelect, 'ollama')
    await chooseHiveModel(dialog, 'Модель Улья', 'qwen2.5-coder:7b')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить провайдер Улья' }))

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: { key: 'hive_provider_profile', value: 'ollama' }
      })
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: { key: 'hive_model', value: 'qwen2.5-coder:7b' }
      })
    })
  })

  it('ui_reads_budget_from_snapshot', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ daily_budget_usd: 3.25 }))]} />)
    expect(await screen.findByText('$0.12 / $3.25')).toBeTruthy()
    expect(screen.getByText(/Лимит: \$3\.25\/день/)).toBeTruthy()
  })

  it('ui_can_add_watched_repository_as_project', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    expect(await screen.findByRole('dialog', { name: 'Настройки улья' })).toBeTruthy()
    pickedHiveProjectFolder = 'D:/repo-two'
    await userEvent.click(await screen.findByRole('button', { name: 'Добавить проект' }))
    await waitFor(() => {
      expect(calls).toContainEqual({ command: 'shell.pickHiveProjectFolder', payload: {} })
      expect(calls.find((call) => call.command === 'core.setHiveSetting')?.payload).toEqual({
        key: 'watched_repositories',
        value: JSON.stringify(['D:/repo-two'])
      })
    })
  })

  it('ui_can_set_queen_parallel_agent_cap', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    const input = await screen.findByRole('spinbutton', { name: 'Максимум одновременных агентов' })
    expect(input).toHaveProperty('value', '0')
    await userEvent.clear(input)
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить лимит агентов' }))
    expect(within(dialog).getByText('Укажи целое число от 0 до 4294967295.')).toBeTruthy()
    expect(calls.some(({ command }) => command === 'core.setHiveSetting')).toBe(false)
    await userEvent.type(input, '12')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить лимит агентов' }))
    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: { key: 'max_parallel_subagents', value: '12' }
      })
    })
  })

  it('ui_can_save_daily_budget', async () => {
    const { rerender } = render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ daily_budget_usd: 0.5 }))]} />)
    expect(await screen.findByText('$0.12 / $0.50')).toBeTruthy()

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))

    const budgetInput = await screen.findByRole('spinbutton', { name: 'Дневной лимит бюджета ($)' })
    await userEvent.clear(budgetInput)
    await userEvent.type(budgetInput, '2.00')

    await userEvent.click(await screen.findByRole('button', { name: 'Сохранить лимит' }))
    await waitFor(() => {
      expect(calls.find((call) => call.command === 'core.setHiveSetting')?.payload).toEqual({
        key: 'daily_budget_usd',
        value: '2'
      })
    })
    expect(calls.some((call) => call.command === 'core.getHiveState')).toBe(true)

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_settings.saved', { accepted: true, daily_budget_usd: 2.0, error_code: '' }),
          event('hive_state.snapshot', snapshot({ daily_budget_usd: 2.0 }))
        ]}
      />
    )
    expect(await screen.findByText('$0.12 / $2.00')).toBeTruthy()
    expect(screen.getByText(/Лимит: \$2\.00\/день/)).toBeTruthy()
  })

  it('ui_can_toggle_proactive_evolution', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ proactive_evolution_enabled: false }))]}
      />
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    expect(screen.getByTestId('hive-global-autonomy-status').textContent).toBe('Автономность Королевы: выключена')
    expect(screen.queryByRole('textbox', { name: /eva_roadmap_path|планов/i })).toBeNull()
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))

    const toggle = await screen.findByRole('switch', { name: 'Проактивное саморазвитие' })
    expect((toggle as HTMLInputElement).checked).toBe(false)
    await userEvent.click(toggle)

    await waitFor(() => {
      expect(calls.find((call) => call.command === 'core.setHiveSetting' && (call.payload as { key?: string })?.key === 'proactive_evolution_enabled')?.payload).toEqual({
        key: 'proactive_evolution_enabled',
        value: 'true'
      })
    })

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_settings.saved', {
            accepted: true,
            setting_key: 'proactive_evolution_enabled',
            proactive_evolution_enabled: true,
            error_code: ''
          }),
          event(
            'hive_state.snapshot',
            snapshot({ proactive_evolution_enabled: true })
          ),
        ]}
      />
    )
    expect((screen.getByRole('switch', { name: 'Проактивное саморазвитие' }) as HTMLInputElement).checked).toBe(true)
    expect(screen.getByTestId('hive-global-autonomy-status').textContent).toBe('Автономность Королевы: включена')
  })

  it('показывает разрешение проекта отдельно от глобальной автономности', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({
            proactive_evolution_enabled: false,
            watched_repositories: ['C:/github/TrayCharge'],
            project_permissions: {
              'C:/github/TrayCharge': {
                read: true,
                edit: true,
                run_commands: true,
                commit: true,
                push: true,
                allow_self_tools: true,
                allow_autonomous_pulse: true
              }
            },
            projects: [{
              project_id: 'traycharge',
              path: 'C:/github/TrayCharge',
              name: 'TrayCharge',
              permissions: {
                read: true,
                edit: true,
                run_commands: true,
                commit: true,
                push: true,
                allow_self_tools: true,
                allow_autonomous_pulse: true
              }
            }]
          }))
        ]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })

    expect(screen.getByTestId('hive-self-tools-status').textContent).toBe('Инструменты развития: включены')
    expect(screen.getByTestId('hive-global-autonomy-status').textContent).toBe('Автономность Королевы: выключена')
    expect(within(dialog).queryByRole('checkbox', { name: 'Автономные циклы — C:/github/TrayCharge' })).toBeNull()
    await userEvent.click(within(dialog).getByText('Как работают разрешения'))
    expect(within(dialog).getByText(/Общая автономность Королевы управляется отдельно/)).toBeTruthy()
  })

  it('toggles queen autonomy via core.setHiveSetting proactive_evolution_enabled on the main queen panel', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ proactive_evolution_enabled: true })),
          event('hive.observation_status', { schema_version: 1, owner: 'hive_observation', status: 'waiting_for_limits', enabled: true, next_wake_at_ms: null })
        ]}
      />
    )

    const toggle = await screen.findByRole('switch', { name: 'Автономность Королевы' })
    for (const name of ['Сводка', 'Настройки', 'Активность']) {
      await userEvent.click(screen.getByRole('button', { name, exact: true }))
      expect(screen.getByRole('switch', { name: 'Автономность Королевы' })).toBe(toggle)
    }
    expect((toggle as HTMLInputElement).checked).toBe(true)
    await userEvent.click(toggle)

    await waitFor(() => {
      expect(calls.find((call) => call.command === 'core.setHiveSetting' && (call.payload as { key?: string })?.key === 'proactive_evolution_enabled')?.payload).toEqual({
        key: 'proactive_evolution_enabled',
        value: 'false'
      })
    })
    expect(screen.queryByText(/hive\.observation_status/)).toBeNull()
  })

  it('drains autonomous admissions only after Core snapshot and keeps the primary stop action', async () => {
    const running = snapshot({ proactive_evolution_enabled: true, autonomous_admission_paused: false })
    const drained = snapshot({ proactive_evolution_enabled: true, autonomous_admission_paused: true })
    const { rerender } = render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', running)]} />)
    const toggle = await screen.findByRole('switch', { name: 'Автономность Королевы' })
    expect(toggle).toHaveProperty('checked', true)
    await userEvent.click(await screen.findByRole('button', { name: 'Остановить после текущих задач' }))
    await waitFor(() => {
      expect(calls.some(call => call.command === 'core.setHiveSetting'
        && (call.payload as { key?: string; value?: string }).key === 'hive_autonomy_mode'
        && (call.payload as { value?: string }).value === 'drain')).toBe(true)
    })
    rerender(<HiveDashboard connection="connected" events={[
      event('hive_settings.saved', { accepted: true, setting_key: 'hive_autonomy_mode',
        proactive_evolution_enabled: true, autonomous_admission_paused: true }),
      event('hive_state.snapshot', running)
    ]} />)
    expect(screen.queryByRole('button', { name: 'Продолжить циклы' })).toBeNull()
    expect(screen.getByRole('button', { name: 'Остановить после текущих задач' })).toHaveProperty('disabled', true)

    rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', drained)]} />)
    const resume = await screen.findByRole('button', { name: 'Продолжить циклы' })
    await waitFor(() => expect(resume).toHaveProperty('disabled', false))
    expect(toggle).toHaveProperty('checked', true)
    await userEvent.click(resume)
    await waitFor(() => {
      expect(calls.some(call => call.command === 'core.setHiveSetting'
        && (call.payload as { key?: string; value?: string }).key === 'hive_autonomy_mode'
        && (call.payload as { value?: string }).value === 'run')).toBe(true)
    })
    rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', running)]} />)
    await waitFor(() => expect(toggle).toHaveProperty('disabled', false))
    await userEvent.click(toggle)
    await waitFor(() => {
      expect(calls.some(call => call.command === 'core.setHiveSetting'
        && (call.payload as { key?: string; value?: string }).key === 'hive_autonomy_mode'
        && (call.payload as { value?: string }).value === 'stop')).toBe(true)
    })
  })

  it('allows only explicit drain while direct Hive state precedes Core confirmation', async () => {
    const direct = snapshot({ proactive_evolution_enabled: true, autonomous_admission_paused: true })
    directHiveSnapshot = direct
    const { rerender } = render(<HiveDashboard connection="connected" events={[]} />)
    const drain = await screen.findByRole('button', { name: 'Остановить после текущих задач' })
    expect(screen.queryByRole('button', { name: 'Продолжить циклы' })).toBeNull()
    await userEvent.click(drain)
    await waitFor(() => expect(calls.some(call => call.command === 'core.setHiveSetting'
      && (call.payload as { key?: string; value?: string }).key === 'hive_autonomy_mode'
      && (call.payload as { value?: string }).value === 'drain')).toBe(true))
    expect(drain).toHaveProperty('disabled', true)
    expect(screen.queryByRole('button', { name: 'Продолжить циклы' })).toBeNull()
    rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', direct)]} />)
    const resume = await screen.findByRole('button', { name: 'Продолжить циклы' })
    await waitFor(() => expect(resume).toHaveProperty('disabled', false))
  })

  it('retries the Core snapshot when direct Hive data is available but the Core response is missing', async () => {
    vi.useFakeTimers()
    directHiveSnapshot = snapshot({ proactive_evolution_enabled: true, autonomous_admission_paused: false })
    render(<HiveDashboard connection="connected" events={[]} />)
    await act(async () => { await vi.advanceTimersByTimeAsync(0) })
    const initial = calls.filter(call => call.command === 'core.getHiveState').length
    expect(initial).toBeGreaterThan(0)
    await act(async () => { await vi.advanceTimersByTimeAsync(2000) })
    expect(calls.filter(call => call.command === 'core.getHiveState').length).toBeGreaterThan(initial)
  })

  it('refreshes Core-owned autonomy after an external change even when direct Hive data stays available', async () => {
    vi.useFakeTimers()
    const stopped = snapshot({ proactive_evolution_enabled: false, autonomous_admission_paused: false })
    const running = snapshot({ proactive_evolution_enabled: true, autonomous_admission_paused: false })
    const drained = snapshot({ proactive_evolution_enabled: true, autonomous_admission_paused: true })
    directHiveSnapshot = stopped
    const { rerender } = render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', stopped)]} />)
    await act(async () => { await vi.advanceTimersByTimeAsync(0) })
    const toggle = screen.getByRole('switch', { name: 'Автономность Королевы' })
    expect(toggle).toHaveProperty('checked', false)
    let coreCount = calls.filter(call => call.command === 'core.getHiveState').length
    expect(coreCount).toBeGreaterThan(0)

    await act(async () => { await vi.advanceTimersByTimeAsync(2000) })
    expect(calls.filter(call => call.command === 'core.getHiveState').length).toBeGreaterThan(coreCount)
    rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', running)]} />)
    expect(toggle).toHaveProperty('checked', true)
    expect(screen.getByRole('button', { name: 'Остановить после текущих задач' })).toBeTruthy()

    coreCount = calls.filter(call => call.command === 'core.getHiveState').length
    await act(async () => { await vi.advanceTimersByTimeAsync(2000) })
    expect(calls.filter(call => call.command === 'core.getHiveState').length).toBeGreaterThan(coreCount)
    rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', drained)]} />)
    expect(toggle).toHaveProperty('checked', true)
    expect(screen.getByRole('button', { name: 'Продолжить циклы' })).toBeTruthy()

    coreCount = calls.filter(call => call.command === 'core.getHiveState').length
    await act(async () => { await vi.advanceTimersByTimeAsync(2000) })
    expect(calls.filter(call => call.command === 'core.getHiveState').length).toBeGreaterThan(coreCount)
    rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', stopped)]} />)
    expect(toggle).toHaveProperty('checked', false)
    expect(screen.queryByRole('button', { name: 'Продолжить циклы' })).toBeNull()
    expect(calls.some(call => call.command === 'core.setHiveSetting')).toBe(false)
  })

  it('does not advertise admission drain on a legacy snapshot', () => {
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot({ proactive_evolution_enabled: true }))
    ]} />)
    expect(screen.queryByRole('button', { name: 'Остановить после текущих задач' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Продолжить циклы' })).toBeNull()
  })

  it('shows active task count and average time from the snapshot', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)
    const activity = within(screen.getByRole('region', { name: 'Ход работы Королевы' }))
    expect(activity.getByText('Задач в работе').parentElement?.querySelector('dd')?.textContent).toBe('3')
    expect(activity.getByText('Среднее время').parentElement?.querySelector('dd')?.textContent).toBe('—')
  })

  it('keeps a measured nonzero average time from Core', () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({
      metrics: { total_agents_online: 2, active_tasks: 3, average_task_time_sec: 17, tasks_today: 4, efficiency_percent: 98 }
    }))]} />)
    const activity = within(screen.getByRole('region', { name: 'Ход работы Королевы' }))
    expect(activity.getByText('Среднее время').parentElement?.querySelector('dd')?.textContent).toBe('17с')
  })

  it('показывает спящую Королеву с точным моментом сброса лимита', async () => {
    const wakeAt = Date.now() + 5 * 60_000
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({
            queen: { status: 'budget_exhausted', name: 'EvoHime', reason: 'provider_minute_cap_reached', wake_at_ms: wakeAt },
            departments: [],
            active_agents: [],
            metrics: { total_agents_online: 0, active_tasks: 0, average_task_time_sec: 0, efficiency_percent: 0 },
            budget: {
              provider: 'literouter',
              history_available: true,
              model: 'free-model:free',
              requests_last_minute: 5,
              requests_last_hour: 5,
              requests_last_day: 5,
              minute_cap: 5,
              hour_cap: 0,
              day_cap: 0,
              minute_exhausted: true,
              hour_exhausted: false,
              day_exhausted: false,
              daily_cost_available: false,
              daily_cost_nano_usd: null
            }
          }))
        ]}
      />
    )

    expect(await screen.findByText('Ожидает (лимиты)', { selector: '.hive-toolbar__indicator' })).toBeTruthy()
    const wakeTime = new Date(wakeAt).toLocaleTimeString()
    expect(screen.getByText(`лимит запросов за минуту достигнут · сброс в ${wakeTime}`)).toBeTruthy()
    const agents = within(screen.getByRole('region', { name: 'Активные агенты' }))
    expect(agents.getByText('Активных агентов нет.')).toBeTruthy()
  })

  it('строит логи из реальных событий Core', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          hiveConversationPage('history', [
            { kind: 'task_completed', taskId: 'task-9', payload: { status: 'completed' } },
            { kind: 'task_failed', taskId: 'task-10', payload: { error_code: 'task_failed' } },
            { kind: 'task_failed', taskId: 'task-11', payload: { error_code: 'provider_unavailable', http_status: 502 } }
          ]),
          event('hive_state.snapshot', snapshot())
        ]}
      />
    )

    const activity = await screen.findByLabelText('Ход работы Королевы')
    expect(within(activity).getByText('Задача завершена')).toBeTruthy()
    expect(within(activity).getByText('Задача остановлена с ошибкой: Операция завершилась ошибкой.')).toBeTruthy()
    expect(within(activity).getByText('Задача остановлена с ошибкой: Провайдер временно недоступен (HTTP 502). Повтори позже или выбери другой маршрут модели.')).toBeTruthy()
    expect((screen.getByText('Подробные логи').closest('details') as HTMLDetailsElement).open).toBe(false)
  })

  it('скрывает управление фиксированным обновлением и показывает время событий', async () => {
    render(<HiveDashboard connection="connected" events={[
      hiveConversationPage('history', [
        { kind: 'task_completed', taskId: 'task-timestamp', payload: { status: 'completed' } }
      ]),
      event('hive_state.snapshot', snapshot())
    ]} />)

    expect(screen.queryByLabelText('Интервал обновления')).toBeNull()
    expect(screen.queryByRole('button', { name: 'Обновить сейчас' })).toBeNull()
    await waitFor(() => {
      expect(within(screen.getByLabelText('Ход работы Королевы')).getAllByText(/\d{2}:\d{2}:\d{2}/).length).toBeGreaterThan(0)
    })
  })

  it('shows the task goal and actual actions without unrelated tasks', async () => {
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot()),
      event('task.started', { prompt: 'Исследовать проект' }, 'eva-pulse-test'),
      event('tool.started', { tool_name: 'read', arguments: '{"path":"README.md"}' }, 'eva-pulse-test'),
      event('tool.started', { tool_name: 'hive_delegate_agent', arguments: '{"role":"researcher","agent_name":"Исследователь"}' }, 'eva-pulse-test'),
      event('model.trace', { model: 'noise-model' }, 'eva-pulse-test'),
      event('tool.started', { tool_name: 'read', arguments: '{"path":"other.txt"}' }, 'unrelated-task')
    ]} />)
    const activity = await screen.findByLabelText('Ход работы Королевы')
    expect(within(activity).getByText('Задача запущена', { selector: 'summary' })).toBeTruthy()
    expect(activity.textContent).toContain('Королева поручает задачу: Исследователь')
    expect(activity.textContent).toContain('Королева Ева читает файл: README.md')
    expect(activity.textContent).not.toContain('noise-model')
    expect(activity.textContent).not.toContain('other.txt')
  })

  it('keeps different agents separate and preserves errors while deduplicating repeated events', async () => {
    const time = Date.UTC(2026, 0, 1)
    const timed = (kind: string, taskId: string, offset: number, payload: Record<string, unknown> = {}): CoreEvent =>
      ({ ...event(kind, payload, taskId), timestampMs: time + offset })
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot()),
      timed('task.started', 'eva-pulse-one:role-researcher-1', 0, {
        prompt: '[Hive Agent: Исследователь зависимостей]\n[Hive Role: researcher]\n[Hive Task]\nПроверь зависимости проекта.'
      }),
      timed('task.started', 'eva-pulse-one:role-researcher-1', 100, {
        prompt: '[Hive Agent: Исследователь зависимостей]\n[Hive Role: researcher]\n[Hive Task]\nПроверь зависимости проекта.'
      }),
      timed('task.started', 'eva-pulse-one:role-planner-2', 200, {
        prompt: '[Hive Agent: Планировщик релизов]\n[Hive Role: planner]\n[Hive Task]\nСоставь план релиза.'
      }),
      timed('tool.output', 'eva-pulse-one:role-planner-2', 300, { tool_name: 'read', output: 'resource not found: missing' }),
      timed('task.completed', 'eva-pulse-one:role-researcher-1', 400),
      timed('task.completed', 'eva-pulse-one:role-planner-2', 500)
    ]} />)

    const activity = await screen.findByLabelText('Ход работы Королевы')
    expect(within(activity).getByText('Задача запущена · Исследователь зависимостей')).toBeTruthy()
    expect(within(activity).getByText('Задача запущена · Планировщик релизов')).toBeTruthy()
    expect(within(activity).getByText('Задача завершена · Исследователь зависимостей')).toBeTruthy()
    expect(within(activity).getByText('Задача завершена · Планировщик релизов')).toBeTruthy()
    expect(within(activity).getByText(/Ошибка инструмента read/)).toBeTruthy()
    await userEvent.click(within(activity).getAllByRole('button', { name: 'Очистить' })[0]!)
    expect(within(activity).queryByText(/Задача запущена/)).toBeNull()
    expect(within(activity).queryByText(/Задача завершена/)).toBeNull()
  })

  it('shows delegation goal, plan and file activity, without exposing redacted prompts', async () => {
    const child = 'eva-pulse-test:role-researcher-1'
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot()),
      event('task.started', { prompt: '[redacted message content]' }, 'eva-pulse-test'),
      event('tool.started', { tool_name: 'hive_delegate_agent', arguments: JSON.stringify({
        agent_name: 'Исследователь ядра', prompt: 'Изучить обработку задач', plan_summary: 'Проверить события и тесты'
      }) }, 'eva-pulse-test'),
      event('tool.started', { tool_name: 'eva_workspace_read_file', arguments: JSON.stringify({ path: 'src/core.rs' }) }, child)
    ]} />)
    const activity = await screen.findByLabelText('Ход работы Королевы')
    expect(within(activity).getByText('Автономный цикл запущен')).toBeTruthy()
    const summary = within(activity).getByText('Королева поручает задачу: Исследователь ядра', { selector: 'summary' })
    const detail = summary.closest('details')!
    expect(detail.open).toBe(false)
    await userEvent.click(summary)
    expect(detail.open).toBe(true)
    expect(detail.textContent).toContain('Цель: Изучить обработку задач')
    expect(detail.textContent).toContain('План: Проверить события и тесты')
    expect(activity.textContent).toContain('Исследователь задачи читает файл: src/core.rs')
    expect(activity.textContent).not.toContain('[redacted message content]')
  })

  it('removes mirrored and empty delegations while retaining each named assignment', async () => {
    const taskId = 'eva-pulse-delegation'
    const time = Date.UTC(2026, 0, 1)
    const delegation = (name: string, goal: string) => ({
      tool_name: 'hive_delegate_agent',
      arguments: JSON.stringify({ role: 'researcher', agent_name: name, prompt: goal })
    })
    const rules = delegation('Правила', 'Проверь правила.')
    const history = delegation('История', 'Изучи журнал.')
    const placeholder = { tool_name: 'hive_delegate_agent' }
    const live = (payload: Record<string, unknown>, offset: number): CoreEvent =>
      ({ ...event('tool.started', payload, taskId), timestampMs: time + offset })
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot()),
      live(rules, 100), live(history, 150), live(placeholder, 200), live(placeholder, 250),
      hiveConversationPage('history', [
        { kind: 'tool_started', taskId, timestampMs: time + 600, payload: rules },
        { kind: 'tool_started', taskId, timestampMs: time + 700, payload: history }
      ], 100)
    ]} />)

    const activity = within(await screen.findByRole('region', { name: 'Ход работы Королевы' }))
    expect(await activity.findByText('Королева поручает задачу: Правила')).toBeTruthy()
    expect(activity.getByText('Королева поручает задачу: История')).toBeTruthy()
    expect(activity.getAllByText(/Королева поручает задачу/)).toHaveLength(2)
  })

  it('includes live delegated actions for Hive chat tasks only', async () => {
    render(<HiveDashboard connection="connected" events={[
      hiveConversationPage('history', [{ kind: 'task_started', taskId: 'task-queen', payload: {} }]),
      event('hive_state.snapshot', snapshot()),
      event('tool.started', { tool_name: 'edit', arguments: JSON.stringify({ path: 'src/app.ts' }) }, 'task-queen:role-implementer-1'),
      event('tool.started', { tool_name: 'edit', arguments: JSON.stringify({ path: 'private.txt' }) }, 'task-other:role-implementer-1')
    ]} />)
    const activity = await screen.findByLabelText('Ход работы Королевы')
    expect(activity.textContent).toContain('Разработчик задачи правит файл: src/app.ts')
    expect(activity.textContent).not.toContain('private.txt')
  })

  it('keeps empty queen message deltas out of high-level activity', async () => {
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot()),
      event('task.started', { prompt: 'Исследовать проект' }, 'eva-pulse-test'),
      event('agent.message.delta', { content: '' }, 'eva-pulse-test')
    ]} />)
    const activity = await screen.findByLabelText('Ход работы Королевы')
    expect(within(activity).getByText('Задача запущена', { selector: 'summary' })).toBeTruthy()
    expect(activity.textContent).not.toContain('делегирует задачи')
    expect(activity.textContent).not.toContain('Ева отвечает')
  })

  it('attributes delegated hive tool logs to the agent rather than Eva', async () => {
    const parentTaskId = 'task-queen-1'
    const activeChildTaskId = `${parentTaskId}:role-researcher-11111111-2222-3333-4444-555555555555`
    const finishedChildTaskId = `${parentTaskId}:role-implementer-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee`
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({
            active_agents: [{
              id: activeChildTaskId,
              display_name: 'Исследователь ядра',
              role: 'researcher',
              current_action: 'reading'
            }]
          })),
          hiveConversationPage('history', [
            { kind: 'tool_started', taskId: parentTaskId, payload: { tool_name: 'hive_delegate_agent', arguments: '{}' } },
            { kind: 'tool_started', taskId: activeChildTaskId, payload: { tool_name: 'read', arguments: '{"path":"AGENTS.md"}' } },
            { kind: 'tool_started', taskId: finishedChildTaskId, payload: { tool_name: 'read', arguments: '{"path":"docs/architecture.md"}' } }
          ])
        ]}
      />
    )
    const details = screen.getByText('Подробные логи').closest('details') as HTMLDetailsElement
    await userEvent.click(screen.getByText('Подробные логи'))
    const logSection = within(details).getByLabelText('Логи улья')
    const logList = within(logSection).getByRole('list')
    expect(within(logList).getByText('Королева Ева поручает задачу агенту')).toBeTruthy()
    expect(within(logList).getByText('Исследователь ядра читает файл: AGENTS.md')).toBeTruthy()
    expect(within(logList).getByText('Разработчик задачи читает файл: docs/architecture.md')).toBeTruthy()
    expect(logList.textContent).not.toContain('Королева Ева читает файл: AGENTS.md')
    expect(logList.textContent).not.toContain('Королева Ева читает файл: docs/architecture.md')
  })

  it('filters activity from the agent list and preserves the paths in grouped reads', async () => {
    const researcher = 'eva-pulse-researcher'
    const developer = 'eva-pulse-developer'
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot({ active_agents: [
        { id: researcher, display_name: 'Поиск правил', role: 'researcher', current_action: 'reading' },
        { id: developer, display_name: 'Проверка Git', role: 'developer', current_action: 'executing' }
      ] })),
      hiveConversationPage('history', [
        { kind: 'tool_started', taskId: researcher, payload: { tool_name: 'read', arguments: '{"path":"README.md"}' } },
        { kind: 'tool_started', taskId: researcher, payload: { tool_name: 'eva_workspace_read_file', arguments: '{"path":"AGENTS.md"}' } },
        { kind: 'tool_started', taskId: developer, payload: { tool_name: 'read', arguments: '{"path":"package.json"}' } }
      ])
    ]} />)

    const activity = within(await screen.findByRole('region', { name: 'Ход работы Королевы' }))
    const filter = await activity.findByRole('combobox', { name: 'Фильтр по агенту' }) as HTMLSelectElement
    const readEntry = await activity.findByText(/package\.json/, { selector: '.hive-activity-row > span' })
    const feed = within(readEntry.closest('ol')!)
    const agentList = within(screen.getByRole('region', { name: 'Активные агенты' }))
    const agent = agentList.getByRole('button', { name: /Поиск правил/ })
    expect(filter.value).toBe('')
    await userEvent.click(agent)
    expect(filter.value).toBe(researcher)
    expect(agent.getAttribute('aria-pressed')).toBe('true')
    expect(feed.queryByText(/package\.json/)).toBeNull()

    const grouped = await feed.findByText('Поиск правил · Запросы на чтение файлов ×2')
    await userEvent.click(grouped)
    expect(grouped.closest('details')?.open).toBe(true)
    expect(feed.getByText(/README\.md/)).toBeTruthy()
    expect(feed.getByText(/AGENTS\.md/)).toBeTruthy()

    await userEvent.selectOptions(filter, '')
    expect(agent.getAttribute('aria-pressed')).toBe('false')
    expect(feed.getByText(/package\.json/)).toBeTruthy()
  })

  it('читает опубликованную проекцию старой версии', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', {
            schema_version: 1,
            queen: { status: 'idle', name: 'EvoHime' },
            metrics: { total_agents_online: 1, active_tasks: 1, efficiency_percent: 40 },
            departments: [{ role: 'researcher', active_count: 1, max_capacity: 4 }],
            active_agents: [{ id: 'legacy-worker', role: 'researcher', current_action: 'executing' }],
            task_flow: { processing: 1 },
            limits: { max_subagents_per_worker: 4 }
          })
        ]}
      />
    )

    // v1 не содержит budget и части полей — отсутствующие значения заменяются
    // безопасными defaults, но проекция всё равно отображается.
    const agents = within(screen.getByRole('region', { name: 'Активные агенты' }))
    expect(await agents.findByRole('button', { name: /legacy-worker/ })).toBeTruthy()
    expect(screen.getByText('Модель ещё не известна')).toBeTruthy()
    expect(screen.queryByTestId('hive-rpm-meter')).toBeNull()
    await userEvent.click(screen.getByText('Лимиты', { selector: 'summary' }))
    expect(screen.getByText('лимиты запросов не настроены')).toBeTruthy()
    expect(screen.getByText('история отправок недоступна')).toBeTruthy()
    expect(screen.getByTestId('hive-parallel-capacity').textContent).toBe('Проект: — · Весь улей: 1 · Настройка: —')
  })

  it('показывает проект, провайдера и лимит модели из снимка Улья v9', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({
          schema_version: 9,
          hive_limit_settings_by_model: true,
          projects: [{ project_id: 'tray', path: 'C:/github/TrayCharge', name: 'TrayCharge' }],
          budget: {
            provider: 'rout',
            model: 'openai/gpt-6-luna@std',
            history_available: true,
            requests_last_minute: 2,
            minute_cap: 28
          }
        }))]}
      />
    )

    const summary = await screen.findByLabelText('Сводка работы Улья')
    expect(within(summary).getByText('TrayCharge')).toBeTruthy()
    expect(screen.getByText('Rout (Free)')).toBeTruthy()
    expect(screen.getByText(/Текущая модель: openai\/gpt-6-luna@std/)).toBeTruthy()
    expect(screen.getByText(/Лимит запросов провайдера:.*2 \/ 28 за минуту/)).toBeTruthy()
    const meter = screen.getByTestId('hive-rpm-meter')
    expect(meter.getAttribute('aria-hidden')).toBe('true')
    expect(screen.getByText('Лимит: 2 / 28 за минуту')).toBeTruthy()
    expect(meter.classList.contains('is-full')).toBe(false)
  })

  it('показывает переполнение минутного окна без выдуманного остатка', () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({
      budget: { provider: 'rout', model: 'qwen/qwen4-35b', history_available: true, requests_last_minute: 11, minute_cap: 9 }
    }))]} />)
    const meter = screen.getByTestId('hive-rpm-meter')
    expect(meter.querySelector('i')?.style.width).toBe('100%')
    expect(screen.getByText('Лимит: 11 / 9 за минуту')).toBeTruthy()
    expect(meter.classList.contains('is-full')).toBe(true)
  })

  it('игнорирует снимок с неизвестной версией схемы', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', { schema_version: 99, queen: {}, metrics: {}, departments: [], active_agents: [], task_flow: {}, limits: {}, budget: {} })]}
      />
    )

    expect(await screen.findByText('Активных агентов нет.')).toBeTruthy()
    expect(screen.getByRole('heading', { name: 'Активные агенты (0)' })).toBeTruthy()
  })

  it('ui_shows_idle_state_for_empty_departments', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ active_agents: [] }))]}
      />
    )

    expect(await screen.findByText('Активных агентов нет.')).toBeTruthy()
    expect(screen.queryByText('0 / 0')).toBeNull()
    expect(screen.queryByText('0%')).toBeNull()
  })

  it('ui_shows_hive_city_scene', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ active_agents: [], observation_status: 'observing' }))]}
      />
    )

    const scene = await screen.findByTestId('hive-city-scene')
    expect(scene.getAttribute('data-status')).toBe('observing')
    expect(screen.getByRole('button', { name: 'Написать Еве' })).toBeTruthy()
  })

  it('hive_city_scene_reflects_observation_status', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              observation_status: 'active',
              active_agents: [
                { id: 'worker-run-1', role: 'developer', current_action: 'executing', depth: 1, spawned_subagents: 0, ceiling: 4 }
              ]
            })
          ),
        ]}
      />
    )

    const scene = await screen.findByTestId('hive-city-scene')
    expect(scene.getAttribute('data-status')).toBe('active')
    expect(screen.getByRole('button', { name: 'Написать Еве' })).toBeTruthy()

    rerender(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ observation_status: 'waiting_for_tasks', active_agents: [] }))]}
      />
    )

    await waitFor(() => {
      expect(screen.getByTestId('hive-city-scene').getAttribute('data-status')).toBe('waiting_for_tasks')
    })
  })

  it('ui_can_send_message_from_hive_dashboard', async () => {
    const user = userEvent.setup()
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ projects: manualHiveProjects }))]}
      />
    )

    await user.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'project-second')
    await openQueenChatDrawer()
    const input = await screen.findByLabelText('Сообщение Королеве Еве')
    await user.type(input, 'Исправь баг в коде{enter}')

    await waitFor(() => {
      const startCall = calls.find((item) => item.command === 'core.startTask')
      expect(startCall).toBeTruthy()
      expect(startCall?.payload).toMatchObject({
        prompt: 'Исправь баг в коде',
        workspacePath: '',
        conversationId: 'hive-system-chat',
        hiveProjectId: 'project-second',
        preferredRouteHint: 'hive',
        executionKind: 'dialogue'
      })
    })

    await waitFor(() => {
      const appendCall = calls.find((item) => item.command === 'chat.appendPrompt')
      expect(appendCall).toBeTruthy()
      expect(appendCall?.payload).toMatchObject({
        chatId: 'hive-system-chat',
        prompt: 'Исправь баг в коде'
      })
    })

    expect(screen.getByText('Исправь баг в коде')).toBeTruthy()
    expect(calls.some(call => call.command === 'core.setHiveSetting' || call.command === 'core.hiveProjectLifecycle')).toBe(false)
  })

  it('manual Hive chat never sends an unscoped prompt after project removal', async () => {
    const user = userEvent.setup()
    const { rerender } = render(
      <HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ projects: manualHiveProjects }))]} />
    )
    await user.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'project-second')
    rerender(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ projects: [manualHiveProjects[0]] }))]} />)
    await openQueenChatDrawer()
    await user.type(await screen.findByLabelText('Сообщение Королеве Еве'), 'Не переносить задачу{enter}')
    expect((screen.getByRole('button', { name: 'Отправить' }) as HTMLButtonElement).disabled).toBe(true)
    expect(calls.some(call => call.command === 'core.startTask')).toBe(false)
  })

  it('ui_shows_queen_typing_indicator', async () => {
    const initialEvents = [
      event('hive_state.snapshot', snapshot()),
      hiveConversationPage('history', [
        { kind: 'task_started', taskId: 'task-typing-1', payload: { prompt: 'Проверь состояние улья' } }
      ])
    ]
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={initialEvents}
      />
    )

    await openQueenChatDrawer()
    const indicator = await screen.findByTestId('queen-typing-indicator')
    expect(indicator.textContent).toContain('Королева печатает')

    rerender(
      <HiveDashboard
        connection="connected"
      events={[
          hiveConversationPage('live', [
            { kind: 'assistant_message_finalized', taskId: 'task-typing-1', payload: { content: 'Улей работает штатно.' } },
            { kind: 'task_completed', taskId: 'task-typing-1', payload: { status: 'completed' } }
          ], 2),
          ...initialEvents
        ]}
      />
    )

    await waitFor(() => {
      expect(screen.queryByTestId('queen-typing-indicator')).toBeNull()
    })
    expect(within(screen.getByRole('log')).getByText('Улей работает штатно.')).toBeTruthy()
  })

  it('keeps stale interrupted Hive history visible without a typing indicator or unrelated activity', async () => {
    const history = hiveConversationPage('history', [
      { kind: 'task_started', taskId: 'old-hive-task', timestampMs: Date.now() - 3_600_000,
        payload: { prompt: 'Старая задача' } },
      { kind: 'assistant_message_delta', taskId: 'old-hive-task', timestampMs: Date.now() - 3_590_000,
        payload: { content: 'Королева поручает задачу агенту' } }
    ])
    render(<HiveDashboard connection="connected" events={[
      event('hive_state.snapshot', snapshot({
        queen: { status: 'idle' }, metrics: { active_tasks: 0, total_agents_online: 0 },
        active_agents: [], observation_status: 'waiting_for_tasks', autonomous_admission_paused: true
      })),
      event('task.started', {}, 'regular-api-task'),
      history
    ]} />)
    await openQueenChatDrawer()
    const drawer = screen.getByRole('complementary', { name: 'Диалог с Королевой Евой' })
    expect(within(drawer).getByText('Королева поручает задачу агенту')).toBeTruthy()
    expect(within(drawer).queryByTestId('queen-typing-indicator')).toBeNull()
    expect(within(drawer).getByText('на связи')).toBeTruthy()
  })

  it('uses the exact Hive task terminal journal before its conversation mirror arrives', async () => {
    const history = hiveConversationPage('history', [
      { kind: 'task_started', taskId: 'hive-stopped-exact', payload: { prompt: 'Проверка' } },
      { kind: 'assistant_message_delta', taskId: 'hive-stopped-exact', payload: { content: 'Проверяю' } }
    ])
    const idle = event('hive_state.snapshot', snapshot({
      queen: { status: 'idle' }, metrics: { active_tasks: 0, total_agents_online: 0 },
      active_agents: [], observation_status: 'waiting_for_tasks', autonomous_admission_paused: true
    }))
    const { rerender } = render(<HiveDashboard connection="connected" events={[idle, history]} />)
    await openQueenChatDrawer()
    expect(await screen.findByTestId('queen-typing-indicator')).toBeTruthy()
    rerender(<HiveDashboard connection="connected" events={[
      event('task.stopped', {}, 'regular-api-task'), idle, history
    ]} />)
    expect(screen.getByTestId('queen-typing-indicator')).toBeTruthy()
    rerender(<HiveDashboard connection="connected" events={[
      event('task.stopped', {}, 'hive-stopped-exact'), idle, history
    ]} />)
    await waitFor(() => expect(screen.queryByTestId('queen-typing-indicator')).toBeNull())
    expect(within(screen.getByRole('log')).getByText('Проверяю')).toBeTruthy()
    rerender(<HiveDashboard connection="connected" events={[
      hiveConversationPage('live', [
        { kind: 'task_stopped', taskId: 'hive-stopped-exact', payload: {} },
        { kind: 'assistant_message_delta', taskId: 'hive-stopped-exact', payload: { content: 'Поздний фрагмент' } }
      ], 3),
      idle, history
    ]} />)
    await waitFor(() => expect(screen.queryByTestId('queen-typing-indicator')).toBeNull())
  })

  it('ignores a historical unfinished Hive task from before the latest Core start', async () => {
    render(<HiveDashboard connection="connected" events={[
      event('ledger.recovery_decision', { body: { decision: 'core_start' } }),
      event('hive_state.snapshot', snapshot()),
      hiveConversationPage('history', [
        { kind: 'task_started', taskId: 'previous-session-hive', payload: { prompt: 'Старая сессия' } }
      ])
    ]} />)
    await openQueenChatDrawer()
    expect(screen.queryByTestId('queen-typing-indicator')).toBeNull()
    expect(within(screen.getByRole('log')).getByText('Старая сессия')).toBeTruthy()
  })

  it('keeps a newer run active while ignoring delayed events from an older stopped run', async () => {
    const history = hiveConversationPage('history', [
      { kind: 'task_started', taskId: 'hive-retry', runId: 'run-old', payload: { prompt: 'Старый запрос' } },
      { kind: 'task_stopped', taskId: 'hive-retry', runId: 'run-old', payload: {} },
      { kind: 'task_started', taskId: 'hive-retry', runId: 'run-new', payload: { prompt: 'Новый запрос' } },
      { kind: 'assistant_message_delta', taskId: 'hive-retry', runId: 'run-old', payload: { content: 'Старый фрагмент' } }
    ])
    const idle = event('hive_state.snapshot', snapshot({
      queen: { status: 'idle' }, metrics: { active_tasks: 0, total_agents_online: 0 }, active_agents: []
    }))
    const { rerender } = render(<HiveDashboard connection="connected" events={[idle, history]} />)
    await openQueenChatDrawer()
    expect(await screen.findByTestId('queen-typing-indicator')).toBeTruthy()
    rerender(<HiveDashboard connection="connected" events={[
      hiveConversationPage('live', [
        { kind: 'task_stopped', taskId: 'hive-retry', runId: 'run-new', payload: {} }
      ], 5),
      idle, history
    ]} />)
    await waitFor(() => expect(screen.queryByTestId('queen-typing-indicator')).toBeNull())
  })

  it('hive_chat_ignores_tasks_from_regular_conversations', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot()),
          event('task.started', { prompt: 'Обычный пользовательский запрос' }, 'regular-chat-task'),
          event('agent.message.delta', { content: 'Чужой ответ' }, 'regular-chat-task')
        ]}
      />
    )

    await openQueenChatDrawer()
    expect(screen.queryByTestId('queen-typing-indicator')).toBeNull()
    expect(screen.queryByText('Обычный пользовательский запрос')).toBeNull()
    expect(screen.queryByText('Чужой ответ')).toBeNull()
  })

  it('hive_chat_subscribes_to_its_own_conversation_log', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot())]}
      />
    )

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.subscribeConversationEvents',
        payload: expect.objectContaining({ conversationId: 'hive-system-chat', afterSequence: 0 })
      })
    })
  })

  it('ui_stops_typing_indicator_on_task_failed', async () => {
    const initialEvents = [
      event('hive_state.snapshot', snapshot()),
      hiveConversationPage('history', [
        { kind: 'task_started', taskId: 'task-fail-1', payload: { prompt: 'Проверь файлы песочницы' } }
      ])
    ]
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={initialEvents}
      />
    )

    await openQueenChatDrawer()
    const indicator = await screen.findByTestId('queen-typing-indicator')
    expect(indicator.textContent).toContain('Королева печатает')

    rerender(
      <HiveDashboard
        connection="connected"
      events={[
          hiveConversationPage('live', [
            { kind: 'assistant_message_failed', taskId: 'task-fail-1', payload: { error_code: 'permission_denied' } },
            { kind: 'task_failed', taskId: 'task-fail-1', payload: { error_code: 'permission_denied' } }
          ], 2),
          ...initialEvents
        ]}
      />
    )

    await waitFor(() => {
      expect(screen.queryByTestId('queen-typing-indicator')).toBeNull()
    })
    expect(screen.getByText(/Королева Ева: У меня нет прав на выполнение этого действия/)).toBeTruthy()
  })

  it('ui_typing_indicator_has_watchdog_timeout', async () => {
    vi.useFakeTimers()
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot()),
          hiveConversationPage('history', [
            { kind: 'task_started', taskId: 'task-watchdog-1', payload: { prompt: 'Проверь состояние улья' } }
          ])
        ]}
      />
    )

    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })
    fireEvent.click(screen.getByRole('button', { name: 'Написать Еве' }))
    expect(screen.getByTestId('queen-typing-indicator')).toBeTruthy()
    await act(async () => {
      vi.advanceTimersByTime(60_000)
    })
    expect(screen.queryByTestId('queen-typing-indicator')).toBeNull()
  })

  it('ui_stops_typing_indicator_when_core_rejects_the_message', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ projects: manualHiveProjects }))]}
      />
    )
    await openQueenChatDrawer()
    const input = await screen.findByRole('textbox', { name: 'Сообщение Королеве Еве' })
    await userEvent.type(input, 'Запрос Улью')
    await userEvent.click(screen.getByRole('button', { name: 'Отправить' }))
    expect(await screen.findByTestId('queen-typing-indicator')).toBeTruthy()

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          hiveConversationAcceptError('idempotency_conflict'),
          event('hive_state.snapshot', snapshot({ projects: manualHiveProjects }))
        ]}
      />
    )

    await waitFor(() => {
      expect(screen.queryByTestId('queen-typing-indicator')).toBeNull()
    })
    expect(screen.getByRole('alert').textContent).toContain('уже отправлено')
  })

  it('hive_chat_indicates_pending_send_without_leaking_other_chat_activity', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ projects: manualHiveProjects })),
          event('task.started', { prompt: 'Чужая задача' }, 'another-chat-task')
        ]}
      />
    )
    await openQueenChatDrawer()
    const input = await screen.findByRole('textbox', { name: 'Сообщение Королеве Еве' })
    await userEvent.type(input, 'Запрос Улью')
    await userEvent.click(screen.getByRole('button', { name: 'Отправить' }))
    expect(await screen.findByTestId('queen-typing-indicator')).toBeTruthy()
    expect(screen.getByText('Запрос Улью')).toBeTruthy()
    expect(screen.queryByText('Чужая задача')).toBeNull()
  })

  it('ui_duplicates_approval_request_in_hive_chat', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot()),
          hiveConversationPage('history', [{
            kind: 'approval_required',
            taskId: 'task-apr-1',
            payload: {
              approval_id: 'apr-chat-1',
              tool_name: 'eva_workspace_git_push',
              permission: 'GitWrite',
              scope: 'origin/main',
              preview: { summary: 'Разрешить push изменений?' }
            }
          }])
        ]}
      />
    )

    await openQueenChatDrawer()
    expect(await screen.findByTestId('hive-chat-approval')).toBeTruthy()
    expect(screen.getAllByText('Разрешить push изменений?')).toHaveLength(2)
  })

  it('ui_displays_provider_limits_and_model', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'literouter',
                history_available: true,
                model: 'llama-3.3-70b-instruct-turbo-free',
                requests_last_minute: 2,
                requests_last_hour: 15,
                requests_last_4_hours: 25,
                requests_last_day: 40,
                minute_cap: 7,
                hour_cap: 190,
                four_hour_cap: 600,
                day_cap: 0,
                limits: { rpm: 7, rph: 190, rp4h: 600, rpd: 0 },
                minute_exhausted: false,
                hour_exhausted: false,
                four_hour_exhausted: false,
                day_exhausted: false,
                daily_cost_available: false,
                daily_cost_nano_usd: null
              }
            })
          ),
        ]}
      />
    )

    expect(await screen.findByText(/2 \/ 7 за минуту · 15 \/ 190 за час · 25 \/ 600 за 4 часа · 40 за сутки/)).toBeTruthy()
    expect(screen.getByText(/Текущая модель: llama-3\.3-70b-instruct-turbo-free/)).toBeTruthy()
    expect(screen.queryByText(/лимиты запросов не настроены/)).toBeNull()
  })

  it('ui_displays_fallback_provider_status', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'literouter',
                history_available: true,
                model: 'gpt-4o-mini:free',
                requests_last_minute: 1,
                requests_last_hour: 3,
                requests_last_day: 7,
                minute_cap: 5,
                hour_cap: 190,
                day_cap: 0,
                minute_exhausted: false,
                hour_exhausted: false,
                day_exhausted: false,
                daily_cost_available: false,
                daily_cost_nano_usd: null,
                fallback_provider: 'rout',
                fallback_model: 'openai/gpt-6-luna',
                fallback_tokens_remaining: 650000
              }
            })
          )
        ]}
        repair={null}
      />
    )
    expect(await screen.findByText('Резерв: Rout (650000 токенов) · Модель резерва: openai/gpt-6-luna')).toBeTruthy()

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'rout',
                history_available: true,
                model: 'deepseek-chat',
                requests_last_minute: 0,
                requests_last_hour: 0,
                requests_last_day: 0,
                minute_cap: 0,
                hour_cap: 0,
                day_cap: 0,
                minute_exhausted: false,
                hour_exhausted: false,
                day_exhausted: false,
                daily_cost_available: false,
                daily_cost_nano_usd: null,
                daily_token_quota: 650000,
                daily_tokens_remaining: 650000,
                quota_reset_utc_midnight: true
              }
            })
          )
        ]}
        repair={null}
      />
    )
    expect(await screen.findByText('Осталось токенов: 650000 до 00:00 UTC')).toBeTruthy()

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'literouter',
                history_available: true,
                model: 'gpt-4o-mini:free',
                requests_last_minute: 1,
                requests_last_hour: 3,
                requests_last_day: 7,
                minute_cap: 5,
                hour_cap: 190,
                day_cap: 0,
                minute_exhausted: false,
                hour_exhausted: false,
                day_exhausted: false,
                daily_cost_available: false,
                daily_cost_nano_usd: null
              }
            })
          )
        ]}
        repair={null}
      />
    )
    await waitFor(() => {
      expect(screen.queryByText(/Резерв: Rout/)).toBeNull()
      expect(screen.queryByText(/Осталось токенов:/)).toBeNull()
    })
  })

  it('ui_only_shows_one_rout_provider', () => {
    expect(PROVIDER_PROFILE_IDS).toContain('rout')
    expect((PROVIDER_PROFILE_IDS as readonly string[])).not.toContain('routmy')
    expect(PROVIDER_PROFILE_IDS.filter((id) => id === 'rout')).toHaveLength(1)
    expect(Object.keys(PROVIDER_PROFILE_LABELS)).not.toContain('routmy')
    expect(PROVIDER_PROFILE_LABELS.rout).toBe('Rout')

    const routSchema = getProviderSchema('openai_compatible', 'rout')
    expect(routSchema.defaultTier).toBe('free')
    // EvoHime no longer imposes a hidden Rout quota: request limits and the
    // daily token quota are user-configured like for any other provider.
    expect(routSchema.supportsModelLimits).toBe(true)
  })

  it('hive_logs_keep_latest_on_top_and_reset_scroll', async () => {
    const initialEvents: CoreEvent[] = [
      event('hive_state.snapshot', snapshot()),
      hiveConversationPage('history', [
        { kind: 'task_completed', taskId: 'task-old', payload: { status: 'completed' } }
      ])
    ]
    const { rerender } = render(<HiveDashboard connection="connected" events={initialEvents} />)

    await userEvent.setup().click(screen.getByText('Подробные логи'))

    const logsSection = await screen.findByLabelText('Логи улья')
    const list = logsSection.querySelector('.hive-log-list') as HTMLOListElement
    expect(list).toBeTruthy()
    list.scrollTop = 120

    const updatedEvents: CoreEvent[] = [
      hiveConversationPage('live', [
        { kind: 'task_failed', taskId: 'task-new', payload: { error_code: 'task_failed' } }
      ], 2),
      ...initialEvents
    ]
    rerender(<HiveDashboard connection="connected" events={updatedEvents} />)

    await waitFor(() => {
      const rows = list.querySelectorAll('.hive-log-row__text')
      expect(rows[0]?.textContent).toBe('Задача остановлена с ошибкой · task-new: Операция завершилась ошибкой.')
      expect(rows[1]?.textContent).toBe('Задача завершена · task-old')
      expect(list.scrollTop).toBe(0)
    })
  })

  it('не отображает выбор модели на главном экране Улья — настройка перенесена в Настройки улья', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot()),
          event('model.config', { model: 'gpt-4o-mini:free' }),
          event('model.catalog', { mode: 'free', models: ['gpt-4o-mini:free', 'claude-3.5-haiku:free'] })
        ]}
      />
    )

    expect(await screen.findByText('Текущая модель: gpt-4o-mini:free')).toBeTruthy()
    expect(screen.queryByLabelText('Модель королевы')).toBeNull()
    expect(screen.queryByLabelText('Провайдер улья')).toBeNull()
  })

  it('скрывает блок бюджета если у провайдера не настроена цена', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({
            budget: {
              provider: 'literouter',
              history_available: true,
              model: 'gpt-4o-mini:free',
              requests_last_minute: 0,
              requests_last_hour: 0,
              requests_last_day: 0,
              limits: { rpm: 3, rph: 190, rpd: 0 },
              minute_exhausted: false,
              hour_exhausted: false,
              day_exhausted: false,
              daily_cost_available: false,
              daily_cost_nano_usd: null
            }
          }))
        ]}
      />
    )

    expect(await screen.findByText('Провайдер и лимиты')).toBeTruthy()
    expect(screen.queryByText('Потрачено сегодня')).toBeNull()
    expect(screen.queryByLabelText('Расход дневного бюджета')).toBeNull()
    expect(screen.queryByText(/Лимит: .*Остаток:/)).toBeNull()
  })

  it('ui_shows_token_quota_for_rout', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'rout',
                history_available: true,
                model: 'openai/gpt-6-luna',
                requests_last_minute: 0,
                requests_last_hour: 0,
                requests_last_day: 0,
                minute_cap: 0,
                hour_cap: 0,
                day_cap: 0,
                minute_exhausted: false,
                hour_exhausted: false,
                day_exhausted: false,
                daily_cost_available: false,
                daily_cost_nano_usd: null,
                daily_token_quota: 650000,
                daily_tokens_remaining: 650000,
                quota_reset_utc_midnight: true
              }
            })
          )
        ]}
      />
    )

    expect(await screen.findByText('Дневной лимит: 650 000 токенов (сброс в 00:00 UTC)')).toBeTruthy()
    expect(screen.queryByText(/Лимит запросов провайдера/)).toBeNull()
  })

  it('ui_respects_disabled_and_custom_token_quota_for_rout', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'rout',
                history_available: true,
                model: 'openai/gpt-6-luna',
                requests_last_minute: 0,
                requests_last_hour: 0,
                requests_last_day: 0,
                minute_cap: 28,
                hour_cap: 0,
                day_cap: 0,
                minute_exhausted: false,
                hour_exhausted: false,
                day_exhausted: false,
                daily_cost_available: false,
                daily_cost_nano_usd: null,
                daily_token_quota: null,
                daily_tokens_remaining: null,
                quota_reset_utc_midnight: false
              }
            })
          )
        ]}
      />
    )

    expect(await screen.findByText(/Лимит запросов провайдера:.*0 \/ 28 за минуту/)).toBeTruthy()
    expect(screen.queryByText(/Дневной лимит:/)).toBeNull()
    expect(screen.queryByText(/Осталось токенов:/)).toBeNull()

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'rout',
                history_available: true,
                model: 'openai/gpt-6-luna',
                requests_last_minute: 1,
                requests_last_hour: 2,
                requests_last_day: 3,
                minute_cap: 28,
                hour_cap: 0,
                day_cap: 0,
                minute_exhausted: false,
                hour_exhausted: false,
                day_exhausted: false,
                daily_cost_available: false,
                daily_cost_nano_usd: null,
                daily_token_quota: 250000,
                daily_tokens_remaining: 180000,
                quota_reset_utc_midnight: false
              }
            })
          )
        ]}
      />
    )

    expect(await screen.findByText('Дневной лимит: 250 000 токенов')).toBeTruthy()
    expect(await screen.findByText('Осталось токенов: 180000')).toBeTruthy()
    expect(screen.queryByText(/650 000/)).toBeNull()
  })

  it('ui_typing_indicator_does_not_depend_on_pulse_status', async () => {
    const conversation = hiveConversationPage('history', [
      { kind: 'task_started', taskId: 'task-sleep-1', payload: { prompt: 'Проверь состояние улья' } }
    ])
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ pulse_status: 'active' })), conversation]}
      />
    )

    await openQueenChatDrawer()
    const indicator = await screen.findByTestId('queen-typing-indicator')
    expect(indicator.textContent).toContain('Королева печатает')

    // Pulse lifecycle и typing Королевы — независимые проекции: засыпание
    // Обновление статуса наблюдения не обрывает индикатор незавершённой задачи Улья.
    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ observation_status: 'waiting_for_limits' })),
          event('hive.observation_status', {
            schema_version: 1,
            owner: 'hive_observation',
            status: 'waiting_for_limits',
            enabled: true,
            next_wake_at_ms: Date.now() + 60_000
          }),
          conversation
        ]}
      />
    )

    expect(await screen.findByTestId('queen-typing-indicator')).toBeTruthy()
    expect((await screen.findAllByText('Улей ожидает (лимиты)')).length).toBeGreaterThan(0)
  })

  it('hive_uses_dedicated_chat', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ projects: manualHiveProjects }))]}
      />
    )

    await openQueenChatDrawer()
    const input = await screen.findByRole('textbox', { name: 'Сообщение Королеве Еве' })
    await userEvent.type(input, 'Статус роя')
    await userEvent.click(screen.getByRole('button', { name: 'Отправить' }))

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.startTask',
        payload: expect.objectContaining({
          prompt: 'Статус роя',
          conversationId: 'hive-system-chat',
          hiveProjectId: 'project-first',
          workspacePath: ''
        })
      })
      expect(calls).toContainEqual({
        command: 'chat.appendPrompt',
        payload: expect.objectContaining({
          chatId: 'hive-system-chat',
          prompt: 'Статус роя'
        })
      })
    })
    expect(calls.some((call) => call.command === 'chat.create')).toBe(false)

    await userEvent.click(screen.getByRole('button', { name: 'Открыть чат Улья' }))
    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'chat.open',
        payload: { chatId: 'hive-system-chat' }
      })
    })
  })

  it('ui_can_add_and_remove_watched_repositories', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              watched_repositories: ['C:\\github\\EvoHime', 'D:/repo-one']
            })
          )
        ]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    const watchedSection = within(dialog).getByTestId('watched-repositories-section')
    expect(within(watchedSection).getByText('C:\\github\\EvoHime')).toBeTruthy()
    expect(within(watchedSection).getByText('D:/repo-one')).toBeTruthy()
    expect(within(watchedSection).queryByRole('textbox', { name: 'Путь к проекту' })).toBeNull()

    pickedHiveProjectFolder = 'c:/github/evohime/'
    await userEvent.click(screen.getByRole('button', { name: 'Добавить проект' }))
    expect(
      within(watchedSection).getByText('Этот проект уже добавлен в список.')
    ).toBeTruthy()

    pickedHiveProjectFolder = 'D:/repo-two'
    await userEvent.click(screen.getByRole('button', { name: 'Добавить проект' }))

    await waitFor(() => {
      expect(calls).toContainEqual({ command: 'shell.pickHiveProjectFolder', payload: {} })
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: {
          key: 'watched_repositories',
          value: JSON.stringify(['C:\\github\\EvoHime', 'D:/repo-one', 'D:/repo-two'])
        }
      })
    })
    expect(calls.filter(({ command }) => command === 'shell.pickHiveProjectFolder')).toHaveLength(2)

    await userEvent.click(screen.getByRole('button', { name: 'Удалить проект D:/repo-one' }))
    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: {
          key: 'watched_repositories',
          value: JSON.stringify(['C:\\github\\EvoHime', 'D:/repo-two'])
        }
      })
    })
  })

  it('shows only an authoritative Survey status, never inferring completeness from a map or old snapshot', async () => {
    const makeEvent = (phase?: string): CoreEvent => event('hive_state.snapshot', snapshot({
      projects: [{ project_id: 'p-one', path: 'D:/repo-one', name: 'Repo One', paused: false,
        permissions: { read: true, allow_autonomous_pulse: true }, survey_stale: false,
        ...(phase ? { survey_phase: phase, last_scanned_at_ms: Date.now() } : {}) }]
    }))
    const view = render(<HiveDashboard connection="connected" events={[makeEvent()]} />)
    const status = screen.getByTestId('hive-project-survey-status')
    expect(status.textContent).toBe('Статус изучения неизвестен')
    for (const [phase, label] of [
      ['not_studied', 'Не изучен'], ['studying', 'Изучается'], ['partial', 'Частично изучен'],
      ['completed', 'Разведка завершена'], ['stale', 'Нужно обновить знания']
    ]) {
      view.rerender(<HiveDashboard connection="connected" events={[makeEvent(phase)]} />)
      expect(status.textContent).toBe(label)
    }
    view.rerender(<HiveDashboard connection="fatal" events={[makeEvent('completed')]} />)
    expect(status.textContent).toBe('Статус изучения неизвестен')
  })

  it('starts only the explicitly selected project from the dashboard toolbar', async () => {
    const makeEvent = (secondEnabled: boolean): CoreEvent => event('hive_state.snapshot', snapshot({
      watched_repositories: ['D:/repo-one', 'D:/repo-two'],
      projects: [
        { project_id: 'p-one', path: 'D:/repo-one', name: 'Repo One', paused: false, permissions: { read: true, allow_autonomous_pulse: false } },
        { project_id: 'p-two', path: 'D:/repo-two', name: 'Repo Two', paused: false, permissions: { read: true, allow_autonomous_pulse: secondEnabled } }
      ]
    }))
    const view = render(<HiveDashboard connection="connected" events={[makeEvent(false)]} />)
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'p-two')
    expect(calls.some((call) => call.command === 'core.hiveProjectLifecycle')).toBe(false)
    const action = screen.getByTestId('hive-toolbar-project-action')
    expect(action.getAttribute('aria-label')).toBe('Запустить проект Repo Two')
    await userEvent.click(action)
    expect(calls.filter((call) => call.command === 'core.hiveProjectLifecycle')).toEqual([
      { command: 'core.hiveProjectLifecycle', payload: { operation: 'start', projectId: 'p-two' } }
    ])
    expect(action).toHaveProperty('disabled', true)
    view.rerender(<HiveDashboard connection="connected" events={[makeEvent(true)]} />)
    await waitFor(() => expect(action.getAttribute('aria-label')).toBe('Приостановить проект Repo Two'))
    expect(action).toHaveProperty('disabled', false)
    expect(calls.some((call) => call.command === 'core.setHiveSetting')).toBe(false)
  })

  it('starts a disabled registered project only by explicit owner action and waits for authoritative state', async () => {
    const path = 'D:/repo-one'
    const makeEvent = (allowAutonomousPulse: boolean): CoreEvent => event('hive_state.snapshot', snapshot({
      watched_repositories: [path],
      projects: [{ project_id: 'p-one', path, name: 'Repo One', paused: false, permissions: { read: true, edit: false, allow_autonomous_pulse: allowAutonomousPulse } }]
    }))
    const unknownEvent = event('hive_state.snapshot', snapshot({
      watched_repositories: [path],
      projects: [{ project_id: 'p-one', path, name: 'Repo One', paused: false, permissions: { read: true } }]
    }))
    const rendered = render(<HiveDashboard connection="connected" events={[unknownEvent]} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    const unknown = await within(dialog).findByRole('button', { name: 'Состояние неизвестно D:/repo-one' })
    expect(unknown).toHaveProperty('disabled', true)
    expect(within(dialog).getByText('Состояние неизвестно')).toBeTruthy()
    rendered.rerender(<HiveDashboard connection="connected" events={[makeEvent(false)]} />)
    await userEvent.click(await within(dialog).findByRole('button', { name: 'Запустить проект D:/repo-one' }))
    expect(calls).toContainEqual({ command: 'core.hiveProjectLifecycle', payload: { operation: 'start', projectId: 'p-one' } })
    expect(within(dialog).getByRole('button', { name: 'Запустить проект D:/repo-one' })).toHaveProperty('disabled', true)
    rendered.rerender(<HiveDashboard connection="connected" events={[makeEvent(true)]} />)
    expect(await within(dialog).findByText('Разрешён')).toBeTruthy()
    expect(within(dialog).getByRole('checkbox', { name: 'Чтение — D:/repo-one' })).toHaveProperty('checked', true)
    expect(within(dialog).getByRole('checkbox', { name: 'Редактирование — D:/repo-one' })).toHaveProperty('checked', false)
    expect(calls.some((call) => call.command === 'core.setHiveSetting')).toBe(false)
  })

  it('pauses a registered project only after an authoritative snapshot, with permissions intact', async () => {
    const path = 'D:/repo-one'
    const makeEvent = (paused: boolean): CoreEvent => event('hive_state.snapshot', snapshot({
      watched_repositories: [path],
      projects: [{ project_id: 'p-one', path, name: 'Repo One', paused, permissions: { read: true, allow_autonomous_pulse: true } }]
    }))
    const legacyEvent = event('hive_state.snapshot', snapshot({
      watched_repositories: [path],
      projects: [{ project_id: 'p-one', path, name: 'Repo One' }]
    }))
    const rendered = render(<HiveDashboard connection="connected" events={[legacyEvent]} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    expect(within(dialog).queryByRole('button', { name: 'Приостановить проект D:/repo-one' })).toBeNull()
    rendered.rerender(<HiveDashboard connection="connected" events={[makeEvent(false)]} />)
    await userEvent.click(await within(dialog).findByRole('button', { name: 'Приостановить проект D:/repo-one' }))
    expect(calls).toContainEqual({ command: 'core.hiveProjectLifecycle', payload: { operation: 'pause', projectId: 'p-one' } })
    expect(within(dialog).queryByText('На паузе')).toBeNull()
    expect(within(dialog).getByRole('button', { name: 'Приостановить проект D:/repo-one' })).toHaveProperty('disabled', true)
    rendered.rerender(<HiveDashboard connection="connected" events={[makeEvent(true)]} />)
    expect(await within(dialog).findByText('На паузе')).toBeTruthy()
    expect(within(dialog).getByRole('checkbox', { name: 'Чтение — D:/repo-one' })).toHaveProperty('checked', true)
    await userEvent.click(within(dialog).getByRole('button', { name: 'Возобновить проект D:/repo-one' }))
    expect(calls).toContainEqual({ command: 'core.hiveProjectLifecycle', payload: { operation: 'resume', projectId: 'p-one' } })
    expect(calls.some((call) => call.command === 'core.setHiveSetting')).toBe(false)
  })

  it('groups project permissions and keeps keyboard tabs and focus accessible', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ watched_repositories: ['D:/repo-one'] }))]}
      />
    )
    const trigger = await screen.findByRole('button', { name: 'Настройки улья' })
    await userEvent.click(trigger)
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    const projectsTab = within(dialog).getByRole('tab', { name: 'Проекты' })
    const providersTab = within(dialog).getByRole('tab', { name: 'Провайдеры' })
    const limitsTab = within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' })
    expect(within(dialog).getByRole('heading', { name: 'repo-one' })).toBeTruthy()
    expect(within(dialog).getByRole('group', { name: 'Рабочая папка' })).toBeTruthy()
    expect(within(dialog).getByRole('group', { name: 'Версии и публикация' })).toBeTruthy()
    expect(within(dialog).getByRole('group', { name: 'Самостоятельная работа' })).toBeTruthy()
    expect(within(dialog).getByRole('checkbox', { name: 'Инструменты развития — D:/repo-one' })).toHaveProperty('checked', false)
    expect(within(dialog).queryByRole('checkbox', { name: 'Автономные циклы — D:/repo-one' })).toBeNull()
    expect(projectsTab.getAttribute('tabindex')).toBe('0')
    expect(providersTab.getAttribute('tabindex')).toBe('-1')
    projectsTab.focus()
    await userEvent.keyboard('{ArrowRight}')
    expect(document.activeElement).toBe(providersTab)
    expect(providersTab.getAttribute('aria-selected')).toBe('true')
    expect(within(dialog).getByRole('tabpanel', { name: 'Провайдеры' })).toBeTruthy()
    expect(within(dialog).getByRole('heading', { name: 'Основной маршрут' })).toBeTruthy()
    expect(within(dialog).getByRole('heading', { name: 'Резервный маршрут' })).toBeTruthy()
    expect(within(dialog).getByRole('tabpanel', { name: 'Провайдеры' }).getAttribute('data-hive-settings-tab')).toBe('providers')
    expect(within(dialog).getByRole('region', { name: 'Исполнитель Улья' })).toBeTruthy()
    expect(dialog.querySelectorAll('.hive-provider-route')).toHaveLength(3)
    await userEvent.keyboard('{End}')
    expect(document.activeElement).toBe(limitsTab)
    expect(limitsTab.getAttribute('aria-selected')).toBe('true')
    expect(screen.getByRole('dialog', { name: 'Настройки улья' })).toBe(dialog)
    const limitPanel = within(dialog).getByRole('tabpanel', { name: 'Лимиты и бюджет' })
    expect(limitPanel.getAttribute('data-hive-settings-tab')).toBe('limits')
    expect(limitPanel.querySelectorAll('.hive-limit-route')).toHaveLength(2)
    expect(limitPanel.querySelectorAll('.hive-settings-compact-card')).toHaveLength(2)
    for (const route of limitPanel.querySelectorAll('.hive-limit-route')) {
      expect(route.querySelectorAll('.hive-limit-route__rates input')).toHaveLength(4)
      expect(route.querySelector('.hive-limit-route__quota input')).toBeTruthy()
      expect(route.querySelectorAll('.hive-limit-route__weights input')).toHaveLength(2)
      expect(route.querySelectorAll('.hive-limit-route__reset input, .hive-limit-route__reset select')).toHaveLength(3)
    }
    await userEvent.keyboard('{Home}')
    expect(document.activeElement).toBe(projectsTab)
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Настройки улья' })).toBeNull())
    await waitFor(() => expect(document.activeElement).toBe(trigger))
  })

  it('ui_can_set_per_project_autonomy_permissions', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ watched_repositories: ['D:/repo-one'] }))]}
      />
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    const edit = within(dialog).getByRole('checkbox', { name: 'Редактирование — D:/repo-one' })
    await userEvent.click(edit)
    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: {
          key: 'project_permissions',
          value: JSON.stringify({
            'D:/repo-one': {
              read: true,
              edit: true,
              run_commands: false,
              commit: false,
              push: false,
              git_push_policy: 'manual',
              allow_self_tools: false,
              allow_autonomous_pulse: false
            }
          })
        }
      })
    })
  })

  it('ui_can_set_per_project_git_push_policy_and_enables_push_for_automatic_modes', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ watched_repositories: ['D:/repo-one'] }))]}
      />
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.selectOptions(
      within(dialog).getByRole('combobox', { name: 'Режим Git push — D:/repo-one' }),
      'after_each_commit'
    )

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: {
          key: 'project_permissions',
          value: JSON.stringify({
            'D:/repo-one': {
              read: true,
              edit: false,
              run_commands: false,
              commit: true,
              push: true,
              git_push_policy: 'after_each_commit',
              allow_self_tools: false,
              allow_autonomous_pulse: false
            }
          })
        }
      })
    })
  })

  it('ui_can_save_hive_api_key', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot())]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    const keyInput = screen.getByLabelText('API-ключ Улья (обязателен для работы Улья)') as HTMLInputElement
    expect(keyInput.type).toBe('password')

    await userEvent.type(keyInput, 'sk-hive-secret-123')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить ключ' }))

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: {
          key: 'hive_api_key',
          value: 'sk-hive-secret-123',
          provider: 'rout'
        }
      })
      expect(screen.getByText(/API-ключ Улья сохранён/)).toBeTruthy()
    })
  })

  it('ui_hides_api_key_when_configured', async () => {
    providerOverrides = { hiveApiKeyConfigured: true, hiveApiKeysConfigured: { rout: true } }
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    expect(within(dialog).queryByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeNull()
    expect(within(dialog).getByText('API-ключ сохранен ✓')).toBeTruthy()
    expect(within(dialog).getByRole('button', { name: 'Изменить' })).toBeTruthy()
  })

  it('ui_shows_hive_api_key_per_provider', async () => {
    providerOverrides = { hiveApiKeyConfigured: true, hiveApiKeysConfigured: { literouter: true } }
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ hive_provider_profile: 'literouter' }))]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    expect(within(dialog).getByText('API-ключ сохранен ✓')).toBeTruthy()
    expect(within(dialog).queryByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeNull()

    const providerSelect = within(dialog).getByLabelText('Провайдер Улья')
    await userEvent.selectOptions(providerSelect, 'deepseek')

    expect(within(dialog).queryByText('API-ключ сохранен ✓')).toBeNull()
    const keyInput = within(dialog).getByLabelText('API-ключ Улья (обязателен для работы Улья)') as HTMLInputElement
    await userEvent.type(keyInput, 'sk-deepseek-key')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить ключ' }))

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: {
          key: 'hive_api_key',
          value: 'sk-deepseek-key',
          provider: 'deepseek'
        }
      })
      expect(within(dialog).getByText('API-ключ сохранен ✓')).toBeTruthy()
    })

    await userEvent.selectOptions(providerSelect, 'openai_responses')
    expect(within(dialog).queryByText('API-ключ сохранен ✓')).toBeNull()
    expect(within(dialog).getByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeTruthy()
  })

  it('refreshes UnoRouter catalog after saving a primary key and switches free tier', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot({ hive_provider_profile: 'unorouter' }))]} />)
    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    const before = calls.filter((call) => call.command === 'core.listModelCatalog' && (call.payload as { profile?: string }).profile === 'unorouter:free').length
    await userEvent.type(within(dialog).getByLabelText('API-ключ Улья (обязателен для работы Улья)'), 'sk-uno-key')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить ключ' }))
    await waitFor(() => {
      expect(calls.filter((call) => call.command === 'core.listModelCatalog' && (call.payload as { profile?: string }).profile === 'unorouter:free').length).toBeGreaterThan(before)
    })
    await userEvent.selectOptions(within(dialog).getByLabelText('Режим моделей Улья'), 'paid')
    await waitFor(() => expect(calls).toContainEqual({
      command: 'core.listModelCatalog',
      payload: { mode: 'hive_catalog', profile: 'unorouter:paid' }
    }))
  })

  it('ui_switches_saved_model_and_limits_per_provider', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              hive_provider_profile: 'literouter',
              hive_model: 'glm-5.3-flash-cheap:free',
              hive_provider_limits: { rpm: 10, rph: 0, rp4h: 0, rpd: 720 },
              hive_provider_configs: {
                literouter: {
                  model: 'glm-5.3-flash-cheap:free',
                  limits: { rpm: 10, rph: 0, rp4h: 0, rpd: 720 },
                  model_settings: {
                    'glm-5.3-flash-cheap:free': {
                      limits: { rpm: 10, rph: 0, rp4h: 0, rpd: 720 },
                      daily_token_quota: 50000,
                      quota_reset_utc_midnight: false,
                      reset_schedule: { enabled: false, time_minutes: 0, utc_offset_hours: 0 },
                      token_quota_configured: true
                    },
                    'glm-5.3-flash-balanced:free': {
                      limits: { rpm: 3, rph: 90, rp4h: 360, rpd: 2160 },
                      daily_token_quota: 25000,
                      quota_reset_utc_midnight: true,
                      reset_schedule: { enabled: true, time_minutes: 0, utc_offset_hours: 0 },
                      token_quota_configured: true
                    }
                  },
                  daily_token_quota: 50000,
                  quota_reset_utc_midnight: false,
                  reset_schedule: { enabled: false, time_minutes: 0, utc_offset_hours: 0 },
                  token_quota_configured: true
                },
                deepseek: {
                  model: 'deepseek-chat',
                  limits: { rpm: 60, rph: 0, rp4h: 0, rpd: 0 },
                  daily_token_quota: 0,
                  quota_reset_utc_midnight: false,
                  reset_schedule: { enabled: false, time_minutes: 0, utc_offset_hours: 0 },
                  token_quota_configured: false
                }
              }
            })
          ),
          event('hive.model.catalog', {
            profile: 'literouter',
            tier: 'free',
            models: ['glm-5.3-flash-cheap:free', 'glm-5.3-flash-balanced:free'],
            error: null
          })
        ]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    const providerSelect = within(dialog).getByLabelText('Провайдер Улья') as HTMLSelectElement

    expect(providerSelect.value).toBe('literouter')
    expect(within(dialog).getByRole('button', { name: 'Модель Улья' }).textContent).toContain('glm-5.3-flash-cheap:free')

    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    const getPrimaryRpm = () => {
      const primaryLimitsGroup = within(dialog).getByRole('group', { name: 'Лимиты основного маршрута Улья' })
      return within(primaryLimitsGroup).getByLabelText('Лимиты основного маршрута Улья RPM') as HTMLInputElement
    }
    expect(getPrimaryRpm().value).toBe('10')

    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    await chooseHiveModel(dialog, 'Модель Улья', 'glm-5.3-flash-balanced:free')
    expect(within(dialog).getByRole('button', { name: 'Модель Улья' }).textContent).toContain('glm-5.3-flash-balanced:free')
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    await waitFor(() => expect(getPrimaryRpm().value).toBe('3'))

    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    await userEvent.selectOptions(within(dialog).getByLabelText('Провайдер Улья'), 'deepseek')
    expect(within(dialog).getByRole('button', { name: 'Модель Улья' }).textContent).toContain('deepseek-chat')
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    expect(getPrimaryRpm().value).toBe('60')

    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    await userEvent.selectOptions(within(dialog).getByLabelText('Провайдер Улья'), 'openai_responses')
    expect(within(dialog).getByRole('button', { name: 'Модель Улья' }).textContent).toContain('По умолчанию провайдера')
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    expect(getPrimaryRpm().value).toBe('0')

    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    await userEvent.selectOptions(within(dialog).getByLabelText('Провайдер Улья'), 'literouter')
    expect(within(dialog).getByRole('button', { name: 'Модель Улья' }).textContent).toContain('glm-5.3-flash-cheap:free')
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    expect(getPrimaryRpm().value).toBe('10')

    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    await chooseHiveModel(dialog, 'Модель Улья', 'glm-5.3-flash-balanced:free')
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))
    await waitFor(() => expect(getPrimaryRpm().value).toBe('3'))
  })

  it('ui_shows_api_key_input_when_editing', async () => {
    providerOverrides = { hiveApiKeyConfigured: true, hiveApiKeysConfigured: { rout: true } }
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))
    await userEvent.click(within(dialog).getByRole('button', { name: 'Изменить' }))

    expect(within(dialog).getByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeTruthy()
  })

  it('ui_can_save_hive_fallback_provider_and_api_key', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot()),
          event('hive.fallback_model.catalog', { profile: 'rout', models: ['openai/gpt-6-luna', 'deepseek/deepseek-v4.1-flash'], error: null })
        ]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    const fallbackProviderSelect = within(dialog).getByLabelText('Резервный провайдер Улья')
    await userEvent.selectOptions(fallbackProviderSelect, 'rout')
    await chooseHiveModel(dialog, 'Резервная модель Улья', 'openai/gpt-6-luna')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить резервный провайдер' }))

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: { key: 'hive_fallback_provider_profile', value: 'rout' }
      })
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: { key: 'hive_fallback_model', value: 'openai/gpt-6-luna' }
      })
      expect(within(dialog).getByText(/Резервный провайдер и модель Улья сохранены/)).toBeTruthy()
    })

    const fallbackKeyInput = within(dialog).getByLabelText('Резервный API-ключ Улья') as HTMLInputElement
    expect(fallbackKeyInput.type).toBe('password')
    await userEvent.type(fallbackKeyInput, 'sk-hive-fallback-456')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить резервный ключ' }))

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.setHiveSetting',
        payload: {
          key: 'hive_fallback_api_key',
          value: 'sk-hive-fallback-456',
          provider: 'rout'
        }
      })
      expect(within(dialog).getByText(/Резервный API-ключ Улья сохранён/)).toBeTruthy()
    })
  })

  it('ui_clears_fallback_catalog_error_on_save', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ hive_fallback_provider_profile: 'rout' }))
        ]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ hive_fallback_provider_profile: 'rout' })),
          event('hive.fallback_model.catalog', { profile: 'rout', models: [], error: 'provider_not_configured' })
        ]}
      />
    )

    expect(await within(dialog).findByText(/Провайдер не настроен для получения каталога моделей/)).toBeTruthy()

    const catalogCallsBeforeSave = calls.filter(
      (call) => call.command === 'core.listModelCatalog' && (call.payload as { mode?: string }).mode === 'hive_fallback_catalog'
    ).length

    const fallbackKeyInput = within(dialog).getByLabelText('Резервный API-ключ Улья') as HTMLInputElement
    await userEvent.type(fallbackKeyInput, 'sk-hive-fallback-456')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить резервный ключ' }))

    await waitFor(() => {
      expect(within(dialog).getByText(/Резервный API-ключ Улья сохранён/)).toBeTruthy()
      expect(within(dialog).queryByText(/Провайдер не настроен для получения каталога моделей/)).toBeNull()
      const catalogCallsAfterSave = calls.filter(
        (call) => call.command === 'core.listModelCatalog' && (call.payload as { mode?: string }).mode === 'hive_fallback_catalog'
      ).length
      expect(catalogCallsAfterSave).toBeGreaterThan(catalogCallsBeforeSave)
    })
  })

  it('ui_can_save_hive_request_limits_and_token_quota', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot())]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Лимиты и бюджет' }))

    const interval = within(dialog).getByLabelText('Минимальный интервал запросов Улья, мс (0 = авто)') as HTMLInputElement
    expect(interval.value).toBe('0')
    await userEvent.clear(interval)
    await userEvent.type(interval, '6500')
    const primary = within(dialog).getByRole('group', { name: 'Лимиты основного маршрута Улья' })
    const rpm = within(primary).getByLabelText('Лимиты основного маршрута Улья RPM') as HTMLInputElement
    await userEvent.clear(rpm)
    await userEvent.type(rpm, '12')
    const quota = within(primary).getByLabelText('Дневная квота токенов (0 — без лимита)') as HTMLInputElement
    await userEvent.clear(quota)
    await userEvent.type(quota, '500000')
    await userEvent.selectOptions(within(primary).getByLabelText('Сброс лимитов'), 'scheduled')
    const resetTime = within(primary).getByLabelText('Время сброса') as HTMLInputElement
    await userEvent.clear(resetTime)
    await userEvent.type(resetTime, '03:30')
    await userEvent.selectOptions(within(primary).getByLabelText('Часовой пояс'), '2')

    await userEvent.click(within(dialog).getByRole('button', { name: 'Сохранить лимиты Улья' }))

    await waitFor(() => {
      const save = calls.find((call) =>
        call.command === 'core.setHiveSetting'
        && (call.payload as { key?: string }).key === 'hive_request_limits')
      expect(save).toBeTruthy()
      expect(JSON.parse((save?.payload as { value: string }).value)).toEqual({
        primary_profile: 'rout',
        fallback_profile: null,
        primary_model: null,
        primary_model_provided: true,
        fallback_model: null,
        fallback_model_provided: true,
        primary_limits: { rpm: 12, rph: 720, rp4h: 2880, rpd: 17280 },
        hive_request_interval_ms: 6500,
        fallback_limits: { rpm: 0, rph: 0, rp4h: 0, rpd: 0 },
        primary_token_quota: 500_000,
        fallback_token_quota: 0,
        primary_quota_reset_utc_midnight: true,
        fallback_quota_reset_utc_midnight: false,
        primary_reset_schedule: { enabled: true, time_minutes: 210, utc_offset_hours: 2 },
        fallback_reset_schedule: { enabled: false, time_minutes: 0, utc_offset_hours: 0 }
      })
    })
  })

  it('does not treat literouter hive budget as rout when global chat provider is rout', async () => {
    const previousApi = window.evohime
    Object.defineProperty(window, 'evohime', {
      configurable: true,
      value: {
        ...previousApi,
        invoke: (async (command: RendererCommand, payload: unknown) => {
          calls.push({ command, payload })
          if (command === 'provider.get') {
            return ok({
              provider: 'openai_compatible',
              model: 'anthropic/claude-fable-5.1-cc',
              baseUrl: 'https://api.rout.my/v1',
              tier: 'free',
              configured: true,
              profileId: 'rout',
              compatibleProfiles: {
                rout: {
                  profileId: 'rout',
                  model: 'anthropic/claude-fable-5.1-cc',
                  baseUrl: 'https://api.rout.my/v1',
                  configured: true
                }
              }
            })
          }
          if (command === 'chat.open') {
            return ok({ chatId: '__hive__', messages: [] })
          }
          return ok({})
        }) as EvoHimeApiV1['invoke']
      }
    })

    render(
      <HiveDashboard
        connection="connected"
        events={[
          event(
            'hive_state.snapshot',
            snapshot({
              budget: {
                provider: 'literouter',
                model: 'glm-5.3-flash-cheap:free',
                daily_cost_nano_usd: null,
                daily_cost_available: false,
                daily_budget_usd: 0.5,
                requests_last_minute: 1,
                requests_last_hour: 2,
                requests_last_day: 3,
                limits: { rpm: 10, rph: 100, rpd: 500 },
                history_available: true,
                exhausted: false
              }
            })
          )
        ]}
      />
    )

    expect(await screen.findByText('LiteRouter (Free)')).toBeTruthy()
    expect(screen.queryByText(/Дневной лимит: 650 000 токенов/)).toBeNull()
  })

  it('позволяет выбрать режим бесплатных или платных моделей для LiteRouter в Настройках улья и оставляет в бесплатном режиме только модели с :free', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ hive_provider_profile: 'literouter', hive_model: '' }))]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    const tierSelect = within(dialog).getByLabelText('Режим моделей Улья') as HTMLSelectElement
    expect(tierSelect.value).toBe('free')

    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.listModelCatalog',
        payload: { mode: 'hive_catalog', profile: 'literouter:free' }
      })
    })

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ hive_provider_profile: 'literouter', hive_model: '' })),
          event('hive.model.catalog', {
            profile: 'literouter',
            tier: 'free',
            models: [
              'glm-5.3-flash-cheap:free',
              'llama-3.3-70b-instruct-turbo-free',
              'deepseek-r1:free',
              'claude-3-7-sonnet'
            ],
            error: null
          })
        ]}
      />
    )

    const freeOptionValues = await hiveModelOptions(dialog)
    expect(freeOptionValues).toEqual(['glm-5.3-flash-cheap:free', 'deepseek-r1:free'])
    expect(freeOptionValues.every((modelId) => modelId.endsWith(':free'))).toBe(true)

    await userEvent.selectOptions(tierSelect, 'paid')
    await waitFor(() => {
      expect(calls).toContainEqual({
        command: 'core.listModelCatalog',
        payload: { mode: 'hive_catalog', profile: 'literouter:paid' }
      })
    })

    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ hive_provider_profile: 'literouter', hive_model: '' })),
          event('hive.model.catalog', {
            profile: 'literouter',
            tier: 'paid',
            models: [
              'glm-5.3-flash-cheap:free',
              'claude-3-7-sonnet',
              'gpt-4.1'
            ],
            error: null
          })
        ]}
      />
    )

    expect(await hiveModelOptions(dialog)).toEqual(['claude-3-7-sonnet', 'gpt-4.1'])
  })

  it('не подставляет статический список моделей Улья при ошибке каталога и показывает причину', async () => {
    const { rerender } = render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ hive_provider_profile: 'literouter', hive_model: '' }))]}
      />
    )

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    rerender(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ hive_provider_profile: 'literouter', hive_model: '' })),
          event('hive.model.catalog', {
            profile: 'literouter',
            tier: 'free',
            models: [],
            error: 'provider_timeout'
          })
        ]}
      />
    )
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    const catalogError = await within(dialog).findByRole('alert')
    expect(catalogError.textContent).toContain('Провайдер не ответил вовремя.')
    expect(await hiveModelOptions(dialog)).toEqual([])
  })

  it('copies_hive_logs_with_context_and_payloads_to_clipboard', async () => {
    const copied: string[] = []
    const previousApi = window.evohime?.v1
    Object.defineProperty(window, 'evohime', {
      configurable: true,
      value: {
        v1: {
          ...(previousApi ?? {}),
          invoke: (async () => ok({})) as EvoHimeApiV1['invoke'],
          subscribe: () => () => undefined,
          writeClipboardText: async (text: string) => {
            copied.push(text)
            return true
          }
        }
      }
    })

    try {
      const user = userEvent.setup()
      const olderFailureAt = Date.UTC(2026, 11, 5, 18, 30)
      const newerFailureAt = olderFailureAt + 60_000
      const failedEvent = hiveConversationPage('history', [
        {
          kind: 'task_failed',
          taskId: 'task-hive-41',
          payload: { error_code: 'provider_rate_limit' },
          timestampMs: olderFailureAt
        },
        {
          kind: 'task_failed',
          taskId: 'task-hive-42',
          payload: { error_code: 'prompt_strategy_snapshot_unavailable' },
          timestampMs: newerFailureAt
        }
      ])
      render(
        <HiveDashboard
          connection="connected"
          events={[
            failedEvent,
            event(
              'hive_state.snapshot',
              snapshot({
                budget: {
                  provider: 'literouter',
                  model: 'llama-3.3-70b-instruct-turbo-free',
                  fallback_provider: 'rout',
                  fallback_tokens_remaining: 650000
                }
              })
            )
          ]}
          repair={null}
        />
      )

      await user.click(screen.getByText('Подробные логи'))
      const copyButton = await screen.findByRole('button', { name: 'Копировать' })
      await user.click(copyButton)

      await waitFor(() => {
        expect(copied).toHaveLength(1)
        expect(screen.getByRole('button', { name: 'Скопировано' })).toBeTruthy()
      })
      expect(copied[0]).toContain('=== Логи Улья (EvoHime) ===')
      expect(copied[0]).toContain('Провайдер: literouter | Модель: llama-3.3-70b-instruct-turbo-free | Резерв: rout (650000 токенов)')
      const newerLine = `[${new Date(newerFailureAt).toISOString()}] [WARNING] task.failed (seq=2, task=task-hive-42)`
      const olderLine = `[${new Date(olderFailureAt).toISOString()}] [WARNING] task.failed (seq=1, task=task-hive-41)`
      expect(copied[0]).toContain(newerLine)
      expect(copied[0]).toContain(olderLine)
      expect(copied[0].indexOf(newerLine)).toBeLessThan(copied[0].indexOf(olderLine))
      expect(copied[0]).toContain(
        'Задача остановлена с ошибкой: Не удалось восстановить сохранённый снимок стратегии запроса.'
      )
      expect(copied[0]).toContain('prompt_strategy_snapshot_unavailable')
      expect(copied[0]).toContain('provider_rate_limit')
    } finally {
      Object.defineProperty(window, 'evohime', {
        configurable: true,
        value: previousApi ? { v1: previousApi } : undefined
      })
    }
  })

  it('не показывает null токенов в резерве Rout при отсутствии fallback_tokens_remaining', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({
            budget: {
              ...snapshot().budget,
              provider: 'literouter',
              fallback_provider: 'rout',
              fallback_tokens_remaining: null
            }
          }))
        ]}
      />
    )

    expect(await screen.findByText(/Резерв: Rout \(0 токенов\)/)).toBeTruthy()
    expect(screen.queryByText(/null токенов/)).toBeNull()
  })

  it('показывает нейтральное Ожидание и скрывает пустую проверку окружения без данных наблюдения', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[event('hive_state.snapshot', snapshot({ active_agents: [], observation_status: '', next_wake_at_ms: null }))]}
      />
    )

    expect(await screen.findByText('Ожидание...', { selector: '.hive-toolbar__indicator' })).toBeTruthy()
    expect(screen.queryByText(/нет данных Core/)).toBeNull()
    expect(screen.queryByText('Следующая проверка окружения')).toBeNull()
  })

  it('показывает Наблюдение активно при активном цикле без next_wake_at_ms', async () => {
    render(
      <HiveDashboard
        connection="connected"
        events={[
          event('hive_state.snapshot', snapshot({ active_agents: [], next_wake_at_ms: null })),
          event('hive.observation_status', {
            schema_version: 1,
            owner: 'hive_observation',
            status: 'observing',
            enabled: true,
            next_wake_at_ms: null
          })
        ]}
      />
    )

    expect(await screen.findByText('Наблюдение активно')).toBeTruthy()
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-status')).toBe('observing')
  })

  it('ui_hides_api_key_input_while_provider_get_is_loading', async () => {
    let resolveProviderGet!: (value: CommandOutcome<'provider.get'>) => void
    const pendingProviderGet = new Promise<CommandOutcome<'provider.get'>>((resolve) => {
      resolveProviderGet = resolve
    })
    const previousApi = window.evohime
    Object.defineProperty(window, 'evohime', {
      configurable: true,
      value: Object.freeze({
        v1: {
          ...previousApi.v1,
          invoke: (async (command: RendererCommand, payload: unknown) => {
            calls.push({ command, payload })
            if (command === 'provider.get') return pendingProviderGet
            if (command === 'chat.open') return ok(null)
            return ok({ accepted: true })
          }) as EvoHimeApiV1['invoke']
        }
      })
    })

    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    expect(within(dialog).queryByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeNull()
    expect(within(dialog).getByText('Загрузка настроек API-ключа…')).toBeTruthy()

    await act(async () => {
      resolveProviderGet(ok(providerSummary({ hiveApiKeyConfigured: true, hiveApiKeysConfigured: { rout: true } })) as CommandOutcome<'provider.get'>)
    })

    await waitFor(() => {
      expect(within(dialog).getByText('API-ключ сохранен ✓')).toBeTruthy()
    })
    expect(within(dialog).queryByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeNull()
  })

  it('ui_shows_error_and_retry_when_provider_get_fails_and_recovers_on_retry', async () => {
    let attempt = 0
    const previousApi = window.evohime
    Object.defineProperty(window, 'evohime', {
      configurable: true,
      value: Object.freeze({
        v1: {
          ...previousApi.v1,
          invoke: (async (command: RendererCommand, payload: unknown) => {
            calls.push({ command, payload })
            if (command === 'provider.get') {
              attempt += 1
              if (attempt === 1) {
                return { ok: false, code: 'core_unavailable', message: 'Ошибка загрузки настроек провайдера' }
              }
              return ok(providerSummary({ hiveApiKeyConfigured: true, hiveApiKeysConfigured: { rout: true } }))
            }
            if (command === 'chat.open') return ok(null)
            return ok({ accepted: true })
          }) as EvoHimeApiV1['invoke']
        }
      })
    })

    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    expect(await within(dialog).findByText('Ошибка загрузки настроек провайдера')).toBeTruthy()
    expect(within(dialog).queryByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeNull()

    await userEvent.click(within(dialog).getByRole('button', { name: 'Повторить' }))

    await waitFor(() => {
      expect(within(dialog).getByText('API-ключ сохранен ✓')).toBeTruthy()
    })
  })

  it('ui_resets_editing_state_on_cancel', async () => {
    providerOverrides = { hiveApiKeyConfigured: true, hiveApiKeysConfigured: { rout: true } }
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Настройки улья' }))
    const dialog = await screen.findByRole('dialog', { name: 'Настройки улья' })
    await userEvent.click(within(dialog).getByRole('tab', { name: 'Провайдеры' }))

    await userEvent.click(within(dialog).getByRole('button', { name: 'Изменить' }))
    const keyInput = within(dialog).getByLabelText('API-ключ Улья (обязателен для работы Улья)') as HTMLInputElement
    await userEvent.type(keyInput, 'sk-temp')
    await userEvent.click(within(dialog).getByRole('button', { name: 'Отмена' }))

    expect(within(dialog).queryByLabelText('API-ключ Улья (обязателен для работы Улья)')).toBeNull()
    expect(within(dialog).getByText('API-ключ сохранен ✓')).toBeTruthy()
  })

  it('ui_opens_and_closes_queen_chat_drawer', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)

    expect(screen.queryByRole('textbox', { name: 'Сообщение Королеве Еве' })).toBeNull()

    await openQueenChatDrawer()
    expect(await screen.findByRole('textbox', { name: 'Сообщение Королеве Еве' })).toBeTruthy()

    await userEvent.click(screen.getByRole('button', { name: 'Закрыть диалог' }))
    expect(screen.queryByRole('textbox', { name: 'Сообщение Королеве Еве' })).toBeNull()

    await userEvent.click(screen.getByRole('button', { name: 'Написать Еве' }))
    expect(await screen.findByRole('textbox', { name: 'Сообщение Королеве Еве' })).toBeTruthy()

    await userEvent.keyboard('{Escape}')
    expect(screen.queryByRole('textbox', { name: 'Сообщение Королеве Еве' })).toBeNull()
  })

  it('ui_renders_department_scene_for_agent_filtering', async () => {
    render(<HiveDashboard connection="connected" events={[event('hive_state.snapshot', snapshot())]} />)

    const agents = within(screen.getByRole('region', { name: 'Активные агенты' }))
    expect(await agents.findByRole('button', { name: /Разработчик IPC · 1/ })).toBeTruthy()
    expect(agents.getByRole('button', { name: /Исследователь отчётов · 2/ })).toBeTruthy()
    expect(screen.getByTestId('hive-city-scene')).toBeTruthy()
  })

  it('ui_clears_hive_logs_and_chat_visually_without_deleting_backend_state', async () => {
    const events = [
      event('hive_state.snapshot', snapshot({ projects: manualHiveProjects })),
      event('hive.evolution_dispatched', { task_id: 'eva-pulse-1', items_count: 2 })
    ]

    render(<HiveDashboard connection="connected" events={events} />)

    await userEvent.click(screen.getByText('Подробные логи'))
    const logSection = screen.getByRole('region', { name: 'Логи улья' })
    expect(within(logSection).getByText(/hive\.evolution_dispatched/)).toBeTruthy()
    await userEvent.click(within(logSection).getByRole('button', { name: 'Очистить' }))
    expect(within(logSection).queryByText(/hive\.evolution_dispatched/)).toBeNull()
    expect(within(logSection).getByText('Событий пока нет.')).toBeTruthy()

    await openQueenChatDrawer()
    const input = await screen.findByLabelText('Сообщение Королеве Еве')
    await userEvent.type(input, 'Привет Королева{enter}')

    const chatDrawer = screen.getByRole('complementary', { name: 'Диалог с Королевой Евой' })
    expect(await within(chatDrawer).findByText('Привет Королева')).toBeTruthy()
    const callsAfterSend = calls.length
    await userEvent.click(within(chatDrawer).getByRole('button', { name: 'Очистить' }))
    expect(within(chatDrawer).queryByText('Привет Королева')).toBeNull()
    expect(
      calls
        .slice(callsAfterSend)
        .filter((call) => /clear|delete|reset/i.test(call.command))
    ).toEqual([])
  })

  it('hides_stale_approval_when_ledger_decision_or_recovery_blocked_exists', () => {
    const events = [
      event('hive_state.snapshot', snapshot()),
      hiveConversationPage('history', [
        {
          kind: 'approval_required',
          taskId: 'eva-pulse-stale-1',
          sequence: 10,
          payload: {
            approval_id: 'apr-stale-1',
            tool_name: 'bash',
            permission: 'ShellExecute',
            scope: 'workspace',
            preview: { summary: 'Запустить команду в workspace' }
          }
        },
        {
          kind: 'assistant_message_delta',
          taskId: 'eva-pulse-stale-1',
          sequence: 11,
          payload: { content: 'Проверяю...' }
        }
      ]),
      event('ledger.approval_decision', {
        body: {
          kind: 'approval_decision',
          approval_intent_id: 'apr-stale-1',
          decision: 'approved'
        }
      }, 'eva-pulse-stale-1'),
      event('run.recovery.blocked', {
        decision: 'blocked',
        reason: 'recovery_unknown_effect'
      }, 'eva-pulse-stale-1')
    ]

    render(<HiveDashboard connection="connected" events={events} />)

    expect(screen.queryByLabelText('Запрос подтверждения')).toBeNull()
    expect(screen.queryByText('Королева печатает')).toBeNull()
  })

  it('hides_approval_when_conversation_log_contains_approval_decision', () => {
    const events = [
      event('hive_state.snapshot', snapshot()),
      hiveConversationPage('history', [
        {
          kind: 'approval_required',
          taskId: 'eva-pulse-stale-2',
          sequence: 20,
          payload: {
            approval_id: 'apr-stale-2',
            tool_name: 'bash',
            permission: 'ShellExecute',
            scope: 'workspace',
            preview: { summary: 'Запустить команду в workspace' }
          }
        },
        {
          kind: 'approval_decision',
          taskId: 'eva-pulse-stale-2',
          sequence: 21,
          payload: {
            approval_id: 'apr-stale-2',
            granted: false
          }
        }
      ])
    ]

    render(<HiveDashboard connection="connected" events={events} />)

    expect(screen.queryByLabelText('Запрос подтверждения')).toBeNull()
  })

})


describe('Hive diagnostic export', () => {
  it('classifies legacy failed tool outputs and preserves cache usage without exporting raw text', () => {
    const failed = event('tool.output', { tool_name: 'hive_delegate_agent',
      output: "tool execution failed: unknown Hive role 'PRIVATE_ROLE'" }, 'eva-pulse-test')
    expect(hiveLogLevel(failed)).toBe('warning')
    expect(formatHiveLogDiagnostics(failed)).toContain('error_code=hive_role_not_registered')
    expect(formatHiveLogDiagnostics(failed)).toContain('ok=false')
    expect(formatHiveLogDiagnostics(failed)).not.toContain('PRIVATE_ROLE')
    const usage = event('model.usage', { input_tokens: 100, output_tokens: 10, cache_tokens: 80 }, 'eva-pulse-test')
    expect(formatHiveLogDiagnostics(usage)).toContain('cache_tokens=80')
    expect(hiveLogLevel(event('tool.output', { output: 'finished' }, 'eva-pulse-test'))).toBe('info')
  })

  it('marks a partial terminal result as a warning', () => {
    const partial = event('task.completed', { terminal_status: 'partial' }, 'eva-pulse-test')
    expect(hiveLogLevel(partial)).toBe('warning')
    expect(formatHiveLogDiagnostics(partial)).toContain('terminal_status=partial')
    expect(hiveLogLevel(event('task.completed', {}, 'eva-pulse-test'))).toBe('success')
    const pending = event('task.completed', { terminal_status: 'waiting_for_ci' }, 'eva-pulse-test')
    expect(hiveLogLevel(pending)).toBe('info')
    expect(formatHiveLogDiagnostics(pending)).toContain('terminal_status=waiting_for_ci')
    expect(hiveLogLevel(event('task.completed', {terminal_status: 'success'}, 'eva-pulse-test'))).toBe('success')
  })

  it('exports safe failure metadata and sequence without raw arguments or secrets', () => {
    const diagnostics = formatHiveLogDiagnostics({
      taskId: 'pulse', eventType: 'task.failed', sequenceId: 42, executionEvent: null, conversationEventLog: null,
      payload: JSON.stringify({ TaskFailed: { error_code: 'provider_rate_limited', http_status: 429,
        retryable: true, model: 'sk-secret-value', error: 'PRIVATE_ERROR', arguments: 'PRIVATE_ARGS' } })
    })
    expect(diagnostics).toContain('error_code=provider_rate_limited')
    expect(diagnostics).toContain('http_status=429')
    expect(diagnostics).toContain('retryable=true')
    const result = formatHiveLogsMarkdown([{ id: 'test', at: '', level: 'warning', text: 'PRIVATE_TEXT',
      reason: 'PRIVATE_REASON', taskId: 'pulse', eventType: 'task.failed', timestampMs: 0,
      sequenceId: 42, sessionEpoch: 3, diagnostics }], '2026-12-16T12:00:00Z')
    expect(result).toContain('| 3 | 42 | warning | task.failed | pulse |')
    expect(result).toContain('provider_rate_limited')
    expect(result).toContain('Origin | Clock')
    expect(result).not.toMatch(/PRIVATE_|sk-secret/)
  })
  it('shows exact task receipts, not an invented progress denominator, and filters run history', async () => {
    const now = Date.now()
    const root = 'eva-pulse-goal-fixture'
    const project = { project_id: 'p-goal', path: 'C:/goal', name: 'Goal', permissions: {}, queen: { status: 'active' } }
    const other = { project_id: 'p-other', path: 'C:/other', name: 'Other', permissions: {}, queen: { status: 'idle' } }
    const childRows = Array.from({ length: 5 }, (_, i) => ({
      id: `${root}:role-worker-${i}`, role: 'researcher', status: i < 2 ? 'accepted' : 'running', receipt_verified: true, updated_at_ms: now
    }))
    const scoped = (projectId: string, runs: unknown[], observed = now) => event('hive_project.detail', {
      project_id: projectId,
      history: { project_id: projectId, task_runs: {
        schema_version: 1, project_id: projectId, generated_at_ms: observed,
        live_available: true, truncated: false, runs
      } }
    })
    const run = { id: root, status: 'running', started_at_ms: now - 60_000, ended_at_ms: null,
      plan_complete: false, children_truncated: false, children: [...childRows, { id: 'eva-pulse-foreign', role: 'researcher', status: 'unknown', receipt_verified: false, updated_at_ms: now }] }
    const full = [
      event('hive_state.snapshot', snapshot({ projects: [project, other], active_agents: [], metrics: { active_tasks: 28 } })),
      scoped('p-goal', [run]),
      scoped('p-other', []),
      // Late obsolete response must not clear current receipts.
      scoped('p-goal', [], now - 500),
      event('task.started', { prompt: 'Проверить структуру проекта' }, root),
      event('tool.started', { tool_name: 'read', arguments: JSON.stringify({ path: 'actual.rs' }) }, childRows[2]!.id),
      event('tool.started', { tool_name: 'read', arguments: JSON.stringify({ path: 'unrelated.rs' }) }, 'eva-pulse-foreign')
    ]
    const rendered = render(<HiveDashboard connection="connected" events={full} />)
    const goal = screen.getByRole('region', { name: 'Текущая цель' })
    expect(within(goal).getByText('Проверить структуру проекта')).toBeTruthy()
    expect(goal.textContent).toContain('Полный план не подтверждён')
    expect(goal.textContent).not.toContain('2 из 5')
    fireEvent.click(within(goal).getByText('Открыть задачу', { selector: 'button' }))
    const taskTab = screen.getByRole('button', { name: 'Задача', exact: true })
    expect(taskTab.getAttribute('aria-pressed')).toBe('true')
    expect(document.activeElement).toBe(taskTab)
    const assignments = screen.getByRole('region', { name: 'Назначения агентов' })
    expect(within(assignments).getAllByText('Отчёт принят')).toHaveLength(2)
    expect(within(assignments).getAllByText('В работе')).toHaveLength(3)
    expect(within(assignments).getByText('Запись не подтверждена')).toBeTruthy()
    await userEvent.click(screen.getByRole('button', { name: 'Показать журнал запуска' }))
    const activity = screen.getByRole('region', { name: 'Ход работы Королевы' })
    expect(activity.textContent).toContain('actual.rs')
    expect(activity.textContent).not.toContain('unrelated.rs')
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Выбор проекта Улья' }), 'p-other')
    expect(screen.getByRole('region', { name: 'Текущая цель' }).textContent).not.toContain('Проверить структуру проекта')
    expect(screen.getByRole('region', { name: 'Текущая цель' }).textContent).toContain('Нет активной задачи')
    rendered.rerender(<HiveDashboard connection="fatal" events={full} />)
    expect(screen.getByRole('region', { name: 'Текущая цель' }).textContent).toContain('Данные задачи недоступны')
    expect(calls.some(({ command }) => command === 'core.startTask')).toBe(false)
  })

  it('keeps the same honest current-goal summary while right-hand task details are shown or hidden', () => {
    const onOpenTask = vi.fn()
    const base = { data: null, run: null, selectedId: null, title: null,
      connected: false, waiting: false }
    const renderViews = (props: {
      data: HiveTaskRuns | null; run: HiveTaskRun | null; selectedId: string | null;
      title: string | null; connected: boolean; waiting: boolean
    }, showTask: boolean) => <>
      <HiveCurrentGoal {...props} onOpenTask={onOpenTask} />
      <div hidden={!showTask}>
        <HiveTaskPanel {...props} onSelect={() => {}} onJournal={() => {}} nameForChild={() => null} />
      </div>
    </>
    const view = render(renderViews(base, true))
    const summary = () => view.container.querySelector('.hive-current-goal')!
    expect(summary().className).toBe('hive-current-goal')
    expect(summary().textContent).toContain('Данные задачи недоступны')
    const missingBefore = summary().textContent
    view.rerender(renderViews(base, false))
    expect(summary().textContent).toBe(missingBefore)
    const action = summary().querySelector('button')!
    expect(action.textContent).toBe('Открыть задачу')
    expect(action.getAttribute('aria-controls')).toBe('hive-work-panel')
    fireEvent.click(action)
    expect(onOpenTask).toHaveBeenCalledTimes(1)

    const now = Date.now()
    const run: HiveTaskRun = { id: 'real-run', status: 'running', startedAtMs: now - 60_000,
      endedAtMs: null, childrenTruncated: false, children: [
        { id: 'real-child', role: 'researcher', status: 'accepted', receiptVerified: true, updatedAtMs: now }
      ] }
    const data: HiveTaskRuns = { projectId: 'p', observedAtMs: now, liveAvailable: true, truncated: false, runs: [run] }
    const active = { ...base, data, run, connected: true }
    view.rerender(renderViews(active, true))
    expect(summary().textContent).toContain('Задача выполняется')
    expect(summary().textContent).toContain('В работе')
    expect(summary().textContent).toContain('Принято отчётов')
    const activeBefore = summary().textContent
    view.rerender(renderViews(active, false))
    expect(summary().textContent).toBe(activeBefore)
    view.rerender(renderViews({ ...active, title: 'Проверенная цель' }, true))
    expect(summary().textContent).toContain('Проверенная цель')
    const completed: HiveTaskRun = { ...run, status: 'successful', endedAtMs: now }
    view.rerender(renderViews({ ...active, run: completed, title: null, data: { ...data, runs: [completed] } }, true))
    expect(summary().textContent).toContain('Задача завершена')
    expect(summary().textContent).not.toContain('Цель недоступна')
    expect(summary().textContent).not.toContain('Полный план не подтверждён')
  })

  it('formats compact Hive timestamps using the selected application locale', () => {
    const value = new Date(2026, 11, 26, 18, 5).getTime()
    const ru = formatHiveTimestamp(value, 'ru')
    const en = formatHiveTimestamp(value, 'en')
    expect(ru).toMatch(/дек/i)
    expect(ru).toContain('18:05')
    expect(ru).not.toMatch(/AM|PM/i)
    expect(en).toMatch(/Dec/i)
    expect(en).toMatch(/06:05\s*PM/i)
    expect(formatHiveTimestamp(null, 'ru')).toBe('—')
  })

  it('rejects malformed, cross-project and duplicate run receipts without fabricating a plan', () => {
    const now = Date.now()
    const base = { project_id: 'p', schema_version: 1, generated_at_ms: now, live_available: true, truncated: false }
    const row = { id: 'root', status: 'partial', started_at_ms: now - 1000, ended_at_ms: now,
      plan_complete: false, children_truncated: false, children: [] }
    const detail = (runs: unknown[], projectId = 'p') => ({
      project_id: projectId, history: { project_id: projectId, task_runs: { ...base, runs } }
    })
    expect(readHiveTaskRuns(detail([row]), 'other')).toBeNull()
    expect(readHiveTaskRuns(detail([row, row]), 'p')).toBeNull()
    expect(readHiveTaskRuns(detail([{ ...row, plan_complete: true }]), 'p')).toBeNull()
    expect(readHiveTaskRuns(detail([{ ...row, children: [{ id: 'child', status: 'accepted', receipt_verified: false }] }]), 'p')).toBeNull()
    expect(readHiveTaskRuns(detail([{ ...row, children: Array.from({ length: 65 }, () => ({})) }]), 'p')).toBeNull()
    const legacy = readHiveTaskRuns(detail([{ ...row, children: [{ id: 'legacy', status: 'unknown' }] }]), 'p')
    expect(legacy?.runs[0]?.children[0]?.receiptVerified).toBe(false)
    const valid = readHiveTaskRuns(detail([row]), 'p')
    expect(selectHiveTaskRun(valid, null)?.status).toBe('partial')
    expect(selectHiveTaskRun(valid, 'missing')).toBeNull()
  })

})
