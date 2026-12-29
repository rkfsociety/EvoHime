/**
 * Hive Studio — dev-only стенд 2D-сцены города Улья (План 200).
 *
 * Запускается через `npm run studio` (http://localhost:5178/hive-studio.html)
 * с HMR без Electron и без пересборки Евы.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { createStudioSceneProfile, STUDIO_SCENE_WARMUP, STUDIO_SCENE_SAMPLES, type StudioSceneTargets } from './components/hive/pulse-studio-diagnostics'

import { BrandLotus } from './BrandLotus'
import { HiveDashboard } from './OperationsPanel'
import { translate } from './i18n'
import { ProviderStateProvider } from './provider-state'
import {
  buildHoneycombStudioWorld,
  STUDIO_SCENARIOS, STUDIO_STEPS, STUDIO_ACTIVE_AGENT_PROJECTION_LIMIT, STUDIO_PROJECT_PARALLEL_CEILING, type StudioScenario,
  type StudioGrowthStage
} from './hive-studio-simulation'
import './styles.css'
import './window-theme.css'
import './workspace-theme.css'
import './hive-studio.css'
import { UiIcon } from './UiIcon'
import { SidebarAccount } from './SidebarAccount'

const STAGE_OPTIONS: readonly { value: StudioGrowthStage; label: string }[] = [
  { value: 'zero', label: '0. Нулевой старт (только Королева)' },
  { value: 'scouting', label: '1. Разведка проекта' },
  { value: 'pipeline', label: '2. Полный конвейер и общение' },
  { value: 'remodeled', label: '3. Перестроенная система' }
]

/** Экспортирован для smoke-тестов стенда (tests/hive-studio.test.tsx). */
export function StudioApp(): React.JSX.Element {
  const [panelOpen, setPanelOpen] = useState(false)
  const [stage, setStage] = useState<StudioGrowthStage>('pipeline')
  const [paused, setPaused] = useState(false)
  const [rateLimited, setRateLimited] = useState(false)
  const [primaryProjectConfigured, setEvaSourceConfigured] = useState(true)
  const [projectCount, setProjectCount] = useState(2)
  const [agentCount, setAgentCount] = useState(5)
  const [remodelSeed, setRemodelSeed] = useState(0)
  const [timeScale, setTimeScale] = useState<1 | 10 | 100>(1)

  const [betweenEvents, setBetweenEvents] = useState(false)
  const [scenario, setScenario] = useState<StudioScenario>('standard')
  const [step, setStep] = useState(0)
  const timeline = scenario === 'cycle' || scenario === 'retry' ? STUDIO_STEPS[scenario] : null
  const phase = timeline?.[step]
  const [hold, setHold] = useState(false)
  const chooseScenario = (next: StudioScenario): void => {
    setScenario(next)
    setStep(0)
    setHold(false)
    setPaused(false)
    setRateLimited(false)
    setBetweenEvents(next === 'solo')
    setStage('pipeline')
    setAgentCount(next === 'max-projection' ? STUDIO_ACTIVE_AGENT_PROJECTION_LIMIT : next === 'files' || next === 'team' ? 16 : next === 'standard' || next === 'large' ? 5 : 1)
  }
  useEffect(() => {
    if (!timeline || paused || rateLimited || hold || betweenEvents || stage === 'zero') return
    const timer = window.setTimeout(() => setStep((value) => (value + 1) % timeline.length),
      Math.max(400, 3400 / timeScale))
    return () => window.clearTimeout(timer)
  }, [timeline, step, paused, rateLimited, hold, timeScale, betweenEvents, stage])
  const world = useMemo(
    () =>
      buildHoneycombStudioWorld({
        scenario, step, betweenEvents,
        stage,
        paused: paused || rateLimited,
        primaryProjectConfigured,
        projectCount,
        agentCount,
        remodelSeed
      }),
    [scenario, step, betweenEvents, stage, paused, rateLimited, primaryProjectConfigured, projectCount, agentCount, remodelSeed]
  )

  // Только синтетическая страница и раздельные опции: диагностический
  // профиль не смешивается со снимком крупного плана или обычным rAF-тестом.
  const profileEnabled = new URLSearchParams(window.location.search).get('sceneProfile') === '1'
  const captureEnabled = !profileEnabled && new URLSearchParams(window.location.search).get('sceneCapture') === '1'
  const profileOutput = useRef<HTMLOutputElement>(null)
  const targetOutput = useRef<HTMLOutputElement>(null)
  const sceneProfile = useMemo(() => profileEnabled && scenario === 'max-projection'
    ? createStudioSceneProfile(result => {
        if (profileOutput.current) profileOutput.current.textContent = JSON.stringify(result)
      }) : undefined, [profileEnabled, scenario, world, timeScale])
  useEffect(() => {
    if (profileOutput.current) profileOutput.current.textContent = JSON.stringify(sceneProfile
      ? { status: 'pending', warmupFrames: STUDIO_SCENE_WARMUP, sampleCount: STUDIO_SCENE_SAMPLES }
      : { status: 'invalid', reason: 'select_max_projection' })
  }, [sceneProfile])
  const writeTargets = useCallback((targets: StudioSceneTargets): void => {
    if (targetOutput.current) targetOutput.current.textContent = JSON.stringify(targets)
  }, [])

  const primaryCity = world.cities[0]
  const primaryAgents = primaryCity?.sectors.flatMap((sector) => sector.agents) ?? []
  const events = useMemo(() => {
    const city = world.cities[0]!
    const agents = city.sectors.flatMap((sector) => sector.agents.filter((agent) => agent.busy))
    const history = timeline?.slice(0, step + 1) ?? []
    const activeCount = phase === 'completed' || phase === 'failed' ? 0 : agents.length
    // Synthetic presentation fixture only: no shell API, repository, credential
    // or persistent configuration is touched by the studio page.
    // Only the aggregate is synthesized for the omitted 192 agents.
    // Actual detail records and scene nodes remain capped to the Core projection.
    const atProjectionLimit = scenario === 'max-projection' && activeCount === STUDIO_ACTIVE_AGENT_PROJECTION_LIMIT
    const aggregateActiveCount = atProjectionLimit ? STUDIO_PROJECT_PARALLEL_CEILING : activeCount
    const demoProjects = world.cities.map((project, index) => ({
      project_id: project.id,
      name: project.projectName,
      path: `D:/Repos/${project.projectName}`,
      paused: index > 0,
      permissions: {
        read: true, edit: index === 0, run_commands: index === 0,
        commit: false, push: false, git_push_policy: 'manual',
        allow_self_tools: index === 0, allow_autonomous_pulse: index === 0
      },
      queen: { status: index > 0 || paused ? 'paused' : rateLimited ? 'budget_exhausted' : 'active' },
      active_agents_count: project.id === city.id ? (scenario === 'max-projection' ? aggregateActiveCount : agents.length) : 0,
      ...(scenario === 'max-projection' && index === 0 ? { max_parallel_subagents: STUDIO_PROJECT_PARALLEL_CEILING } : {})
    }))

    const phaseEvents = agents.flatMap((agent, index) => history.flatMap((action, position) => {
      const file = action === 'read' || action === 'write'
      const eventType = action === 'failed' ? 'task.failed' : action === 'completed' ? 'task.completed'
        : action === 'retry' ? 'task.started' : file ? 'tool.started' : null
      if (!eventType) return []
      const filePath = city.modules[index % Math.max(1, city.modules.length)]?.relativePath
      if (file && !filePath) return []
      return [{
        sequenceId: 100 + index * 10 + position,
        taskId: `eva-pulse-studio-${agent.id}`,
        eventType,
        executionEvent: null,
        timestampMs: Date.now() - (step - position) * 3400,
        payload: JSON.stringify(file ? {
          tool_name: action,
          arguments: JSON.stringify({ path: `${filePath}/sample-file-${index}.rs` })
        } : action === 'failed' ? { error_code: 'permission_denied' } : {})
      }]
    }))
    const taskFixtureAt = Date.now()
    const taskFixtureId = 'eva-pulse-studio-root'
    const taskFixtureStatus = phase === 'completed' ? 'successful' : phase === 'failed' ? 'failed' : paused ? 'unknown' : 'running'
    const taskFixtureEvents = demoProjects.map((project, index) => ({
      sequenceId: 10_000 + index,
      taskId: '',
      eventType: 'hive_project.detail',
      executionEvent: null,
      payload: JSON.stringify({
        project_id: project.project_id,
        history: { project_id: project.project_id, task_runs: {
          schema_version: 1, project_id: project.project_id, generated_at_ms: taskFixtureAt,
          live_available: true, truncated: false,
          runs: index === 0 && agents.length > 0 ? [{
            id: taskFixtureId, status: taskFixtureStatus,
            started_at_ms: taskFixtureAt - 24 * 60_000,
            ended_at_ms: phase === 'completed' || phase === 'failed' ? taskFixtureAt : null,
            plan_complete: false, children_truncated: atProjectionLimit,
            children: agents.slice(0, 64).map((agent, childIndex) => ({
              id: `eva-pulse-studio-${agent.id}`,
              role: ['researcher', 'architect', 'implementer', 'reviewer'][childIndex % 4],
              status: taskFixtureStatus === 'successful' ? 'accepted' :
                taskFixtureStatus === 'failed' ? 'failed' : paused ? 'unknown' :
                  childIndex < 2 ? 'accepted' : 'running',
              receipt_verified: true,
              updated_at_ms: taskFixtureAt
            }))
          }] : []
        }}
      })
    }))
    return [{
      sequenceId: 1,
      taskId: '',
      eventType: 'hive_state.snapshot',
      executionEvent: null,
      payload: JSON.stringify({
        schema_version: 9,
        metrics: { total_agents_online: scenario === 'max-projection' ? aggregateActiveCount : agents.length, active_tasks: aggregateActiveCount },
        limits: { max_subagents_per_worker: 16, ...(scenario === 'max-projection' ? { max_parallel_subagents: STUDIO_PROJECT_PARALLEL_CEILING, parallel_subagents_scope: 'project' } : {}) },
        queen: rateLimited
          ? { status: 'budget_exhausted', name: 'EvoHime', reason: 'provider_minute_cap_reached', wake_at_ms: taskFixtureAt + 60_000 }
          : { status: paused ? 'paused' : 'active', name: 'EvoHime' },
        ...(rateLimited ? { budget: { history_available: true, requests_last_minute: 9,
          minute_exhausted: true, limits: { rpm: 9, rph: 300, rp4h: 1_200, rpd: 2_500 } } } : {}),
        proactive_evolution_enabled: !paused,
        pulse_status: rateLimited ? 'waiting_for_limits' : paused ? 'paused' : 'active',
        projects: demoProjects,
        watched_repositories: demoProjects.map((project) => ({ path: project.path, status: project.paused ? 'idle' : 'working' })),
        project_permissions: Object.fromEntries(demoProjects.map((project) => [project.path, project.permissions])),
        hive_provider_profile: 'literouter',
        hive_model: 'studio-primary:free',
        hive_fallback_provider_profile: 'rout',
        hive_fallback_model: 'studio-reserve',
        hive_provider_limits: { rpm: 9, rph: 300, rp4h: 1_200, rpd: 2_500 },
        hive_fallback_provider_limits: { rpm: 4, rph: 120, rp4h: 480, rpd: 1_000 },
        hive_daily_token_quota: 1_000_000,
        hive_fallback_daily_token_quota: 250_000,
        hive_token_quota_configured: true,
        hive_fallback_token_quota_configured: true,
        hive_reset_schedule: { enabled: true, time_minutes: 480, utc_offset_hours: 2 },
        hive_fallback_reset_schedule: { enabled: false, time_minutes: 0, utc_offset_hours: 0 },
        hive_max_context_tokens: 32_000,
        hive_context_compression_tokens: 24_000,
        active_agents: agents.map((agent) => ({
          project_id: city.id, id: `eva-pulse-studio-${agent.id}`, display_name: agent.name, role: agent.role,
          current_action: phase ?? (scenario === 'solo' && betweenEvents ? 'thinking' : agent.topic), depth: 1
        }))
      })
    }, ...agents.map((agent, index) => ({
      sequenceId: index + 2,
      taskId: `eva-pulse-studio-${agent.id}`,
      eventType: 'tool.started',
      executionEvent: null,
      timestampMs: Date.now() - (agents.length - index) * 1000 - step * 3400,
      payload: JSON.stringify({
        tool_name: 'hive_delegate_agent',
        arguments: JSON.stringify({ role: agent.role, agent_name: agent.name, prompt: agent.topic })
      })
    })), ...phaseEvents, ...taskFixtureEvents, ...(agents.length > 0 ? [{
      sequenceId: 9_999, taskId: taskFixtureId, eventType: 'task.started', executionEvent: null,
      timestampMs: taskFixtureAt - 24 * 60_000,
      payload: JSON.stringify({ prompt: 'Построить актуальную карту проекта (пример Studio)' })
    }] : [])]
  }, [world, paused, rateLimited, phase, scenario, timeline, step, betweenEvents])

  return (
    <div className="shell shell--sidebar-collapsed shell--hive hive-studio">
      {profileEnabled ? <output hidden ref={profileOutput} data-testid="studio-scene-profile" /> : null}
      {captureEnabled ? <output hidden ref={targetOutput} data-testid="studio-scene-targets" /> : null}
      <aside className="sidebar" aria-hidden="true" inert>
        <div className="sidebar__brand">
          <span className="sidebar__brand-toggle"><span className="sidebar__logo"><BrandLotus size={20} /></span></span>
        </div>
        <div className="sidebar__nav">
          {(['sparkles', 'history', 'check-circle', 'workflow', 'pulse', 'mic'] as const).map((icon) => (
            <span key={icon} className="nav-item" aria-current={icon === 'workflow' ? 'page' : undefined}>
              <UiIcon name={icon} size={19} />
            </span>
          ))}
        </div>
        <SidebarAccount name="Studio" identityTooltip="Studio fixture" settingsOpen={false} onOpenSettings={() => {}} />
      </aside>
      <main className="main">
        <header className="topbar">
          <h2 className="topbar__title">Улей</h2>
          <span className="topbar__path">Hive Studio</span>
          <span className="topbar__spacer" />
          <button
            type="button"
            className="hive-studio__toggle"
            aria-expanded={panelOpen}
            aria-label={panelOpen ? 'Скрыть пульт' : 'Открыть пульт'}
            onClick={() => setPanelOpen((open) => !open)}
          >
            {panelOpen ? '× Закрыть' : 'Пульт симуляции'}
          </button>

          <div className="hive-studio__speed" role="group" aria-label="Скорость симуляции">
            {([1, 10, 100] as const).map((speed) => (
              <button
                key={speed}
                type="button"
                className={`hive-studio__speed-btn${timeScale === speed ? ' hive-studio__speed-btn--active' : ''}`}
                aria-pressed={timeScale === speed}
                onClick={() => setTimeScale(speed)}
              >
                x{speed}
              </button>
            ))}
          </div>
        </header>
        <div className="main__workspace">
          <div className="main__body">
            <div className="main__scroll">
              <ProviderStateProvider>
                <HiveDashboard connection="connected" events={events} simulation={{ world, timeScale, singlePass: Boolean(timeline),
                  sceneProfile, sceneCapture: captureEnabled ? writeTargets : undefined }} />
              </ProviderStateProvider>
            </div>
          </div>
        </div>
      </main>
      {panelOpen ? (
        <aside className="hive-studio__panel" aria-label="Пульт Hive Studio">
          <div className="hive-studio__brand">
            <BrandLotus size={18} />
            <div>
              <h1>Hive Studio · Пульсы</h1>
              <p>Королева ⇄ агенты ⇄ модули проекта</p>
            </div>
          </div>

          <fieldset className="hive-studio__group">
            <legend>Визуальная оценка</legend>
            <label className="hive-studio__row">
              <span>Режим</span>
              <select value={scenario} onChange={(event) => chooseScenario(event.target.value as StudioScenario)}>
                {Object.entries(STUDIO_SCENARIOS).map(([id, name]) => <option key={id} value={id}>{name}</option>)}
              </select>
            </label>
            {timeline ? (
              <div className="hive-studio__row">
                <button type="button" onClick={() => setHold(!hold)}>{hold ? 'Продолжить' : 'Задержать этап'}</button>
                <span>{step + 1} / {timeline.length}</span>
                <button type="button" onClick={() => {
                  setHold(true)
                  setStep((step + 1) % timeline.length)
                }}>Следующий этап</button>
              </div>
            ) : null}
          </fieldset>
          <fieldset className="hive-studio__group">
            <legend>{translate('Этап развития системы')}</legend>
            <label className="hive-studio__row">
              <span>Сценарий</span>
              <select
                value={stage}
                onChange={(e) => setStage(e.target.value as StudioGrowthStage)}
              >
                {STAGE_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {translate(opt.label)}
                  </option>
                ))}
              </select>
            </label>
            <label className="hive-studio__checkbox">
              <input
                type="checkbox"
                checked={paused}
                onChange={(e) => setPaused(e.target.checked)}
              />
              <span>Пауза Улья (пульсы остановлены)</span>
            </label>
            <label className="hive-studio__checkbox">
              <input type="checkbox" checked={rateLimited} onChange={(e) => setRateLimited(e.target.checked)} />
              <span>Лимит RPM (симуляция)</span>
            </label>
            <label className="hive-studio__checkbox">
              <input type="checkbox" checked={betweenEvents} onChange={(e) => setBetweenEvents(e.target.checked)} />
              <span>Работа между событиями</span>
            </label>
            <div className="hive-studio__row">
              <button
                type="button"
                onClick={() => {
                  setStage('remodeled')
                  setRemodelSeed((s) => s + 1)
                }}
              >
                {translate('Перестроить систему (анимация)')}
              </button>
            </div>
          </fieldset>

          <fieldset className="hive-studio__group">
            <legend>Агенты и сектора (3 места / сота)</legend>
            <div className="hive-studio__row">
              <button
                type="button"
                onClick={() => setAgentCount((v) => Math.max(0, v - 1))}
                aria-label="Убрать агента"
              >
                − агент
              </button>
              <span className="hive-studio__count" data-testid="studio-agent-summary">
                агентов: {primaryAgents.length} · секторов: {primaryCity?.sectors.length ?? 0}
              </span>
              <button
                type="button"
                onClick={() => setAgentCount((v) => Math.min(scenario === 'max-projection' ? STUDIO_ACTIVE_AGENT_PROJECTION_LIMIT : 16, v + 1))}
                aria-label="Добавить агента"
              >
                + агент
              </button>
            </div>
            <p className="hive-studio__hint" data-testid="studio-project-sector-count">
              Секторов проекта: {new Set(primaryCity?.modules.map((module) => module.sectorId) ?? []).size}
            </p>
          </fieldset>

          <fieldset className="hive-studio__group">
            <legend>Мультипроектность</legend>
            <label className="hive-studio__checkbox">
              <input
                type="checkbox"
                checked={primaryProjectConfigured}
                onChange={(e) => setEvaSourceConfigured(e.target.checked)}
              />
              <span>Основной проект зарегистрирован</span>
            </label>
            <div className="hive-studio__row">
              <button
                type="button"
                onClick={() => setProjectCount((v) => Math.max(1, v - 1))}
                aria-label="Убрать проект"
              >
                − проект
              </button>
              <span className="hive-studio__count">{translate('проектов:')} {projectCount}</span>
              <button
                type="button"
                onClick={() => setProjectCount((v) => Math.min(4, v + 1))}
                aria-label="Добавить проект"
              >
                + проект
              </button>
            </div>
            <p className="hive-studio__hint">
              Проект выбирается на верхней панели Улья. СКМ — перемещение, колёсико — зум.
            </p>
          </fieldset>
        </aside>
      ) : null}
    </div>
  )
}
