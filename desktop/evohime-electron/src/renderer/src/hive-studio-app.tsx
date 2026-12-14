/**
 * Hive Studio — dev-only стенд 2D-сцены города Улья (План 200).
 *
 * Запускается через `npm run studio` (http://localhost:5178/hive-studio.html)
 * с HMR без Electron и без пересборки Евы.
 */

import { useMemo, useState } from 'react'

import { BrandLotus } from './BrandLotus'
import { HiveDashboard } from './OperationsPanel'
import { ProviderStateProvider } from './provider-state'
import {
  buildHoneycombStudioWorld,
  type StudioGrowthStage
} from './hive-studio-simulation'
import './styles.css'
import './window-theme.css'
import './workspace-theme.css'
import './hive-studio.css'
import { UiIcon } from './UiIcon'

const STAGE_OPTIONS: readonly { value: StudioGrowthStage; label: string }[] = [
  { value: 'zero', label: '0. Нулевой старт (только Цитадель)' },
  { value: 'scouting', label: '1. Разведка проекта' },
  { value: 'pipeline', label: '2. Полный конвейер и общение' },
  { value: 'remodeled', label: '3. Перестроенный город' }
]

/** Экспортирован для smoke-тестов стенда (tests/hive-studio.test.tsx). */
export function StudioApp(): React.JSX.Element {
  const [panelOpen, setPanelOpen] = useState(false)
  const [stage, setStage] = useState<StudioGrowthStage>('pipeline')
  const [paused, setPaused] = useState(false)
  const [primaryProjectConfigured, setEvaSourceConfigured] = useState(true)
  const [projectCount, setProjectCount] = useState(2)
  const [agentCount, setAgentCount] = useState(5)
  const [remodelSeed, setRemodelSeed] = useState(0)
  const [timeScale, setTimeScale] = useState<1 | 10 | 100>(1)

  const [betweenEvents, setBetweenEvents] = useState(false)
  const world = useMemo(
    () =>
      buildHoneycombStudioWorld({
        betweenEvents,
        stage,
        paused,
        primaryProjectConfigured,
        projectCount,
        agentCount,
        remodelSeed
      }),
    [betweenEvents, stage, primaryProjectConfigured, projectCount, agentCount, remodelSeed]
  )

  const primaryCity = world.cities[0]
  const primaryAgents = primaryCity?.sectors.flatMap((sector) => sector.agents) ?? []
  const events = useMemo(() => {
    const city = world.cities[0]!
    const agents = city.sectors.flatMap((sector) => sector.agents.filter((agent) => agent.busy))
    return [{
      sequenceId: 1,
      taskId: '',
      eventType: 'hive_state.snapshot',
      executionEvent: null,
      payload: JSON.stringify({
        schema_version: 9,
        metrics: { total_agents_online: agents.length, active_tasks: agents.length },
        limits: { max_subagents_per_worker: 15 },
        queen: { status: paused ? 'paused' : 'active', name: 'EvoHime' },
        proactive_evolution_enabled: !paused,
        pulse_status: paused ? 'paused' : 'active',
        projects: world.cities.map((project) => ({
          project_id: project.id,
          name: project.projectName,
          path: `D:/Repos/${project.projectName}`,
          queen: { status: paused ? 'paused' : 'active' },
          active_agents_count: project.id === city.id ? agents.length : 0
        })),
        active_agents: agents.map((agent) => ({
          project_id: city.id, id: `eva-pulse-studio-${agent.id}`, display_name: agent.name, role: agent.role,
          current_action: agent.topic, depth: 1
        }))
      })
    }, ...agents.map((agent, index) => ({
      sequenceId: index + 2,
      taskId: `eva-pulse-studio-${agent.id}`,
      eventType: 'tool.started',
      executionEvent: null,
      timestampMs: Date.now() - (agents.length - index) * 1000,
      payload: JSON.stringify({
        tool_name: 'hive_delegate_agent',
        arguments: JSON.stringify({ role: agent.role, agent_name: agent.name, prompt: agent.topic })
      })
    }))]
  }, [world, paused])

  return (
    <div className="shell shell--sidebar-collapsed shell--hive hive-studio">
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
          <span className="nav-item nav-settings"><UiIcon name="settings" size={20} /></span>
        </div>
        <div className="account">
          <span className="account__user"><span className="account__avatar">S</span></span>
        </div>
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
                <HiveDashboard connection="connected" events={events} simulation={{ world, timeScale }} />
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
            <legend>Этап роста города</legend>
            <label className="hive-studio__row">
              <span>Сценарий</span>
              <select
                value={stage}
                onChange={(e) => setStage(e.target.value as StudioGrowthStage)}
              >
                {STAGE_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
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
                Перестроить город (анимация)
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
                onClick={() => setAgentCount((v) => Math.min(15, v + 1))}
                aria-label="Добавить агента"
              >
                + агент
              </button>
            </div>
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
              <span className="hive-studio__count">городов: {projectCount}</span>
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
