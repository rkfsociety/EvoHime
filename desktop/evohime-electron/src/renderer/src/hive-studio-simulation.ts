/**
 * Генератор сценария города Улья для dev-стенда Hive Studio (План 200).
 *
 * Позволяет в реальном времени (с HMR) проигрывать:
 * - нулевой старт (только Королева);
 * - рост кольца агентов с лимитом 3 агента на сектор;
 * - эстафету ролей и меж-агентное общение через Королеву (пульсы);
 * - мультипроектность (города-сателлиты);
 * - перестройку кластеров и режим паузы (пульсы остановлены).
 */

import {
  HONEYCOMB_SECTOR_CAPACITY,
  type HoneycombAgent,
  type HoneycombCity,
  type HoneycombEdge,
  type HoneycombIntercityLink,
  type HoneycombModuleNode,
  type HoneycombPulseDispatch,
  type HoneycombPulseKind,
  type HoneycombSector,
  type HoneycombWorldState
} from '@shared/hive-city-map'

export type StudioGrowthStage = 'zero' | 'scouting' | 'pipeline' | 'remodeled'

// Core ipc_bridge_hive_state.rs publishes at most 64 active agent details;
// hive-contract settings.rs validates explicit project parallel caps through 256.
// These are synthetic presentation limits, not a provider concurrency promise.
export const STUDIO_ACTIVE_AGENT_PROJECTION_LIMIT = 64
export const STUDIO_PROJECT_PARALLEL_CEILING = 256

export const STUDIO_SCENARIOS = {
  standard: 'Свободная настройка',
  solo: 'Один агент',
  team: '16 агентов',
  files: 'Массовое чтение и запись',
  retry: 'Ошибка и повторная попытка',
  cycle: 'От поручения до отчёта',
  large: 'Большой проект · 240 модулей',
  'many-sectors': 'Стресс-сценарий · 48 секторов проекта',
  'max-projection': 'Стресс-сценарий · 64 из 256 агентов (снимок)'
} as const

export type StudioScenario = keyof typeof STUDIO_SCENARIOS

export const STUDIO_STEPS = {
  cycle: ['task', 'thinking', 'read', 'waiting for approval', 'write', 'validating report', 'report', 'completed'],
  retry: ['task', 'read', 'failed', 'retry', 'read', 'validating report', 'report', 'completed']
} as const

export interface HoneycombStudioOptions {
  readonly scenario?: StudioScenario
  readonly step?: number
  readonly betweenEvents?: boolean
  readonly stage: StudioGrowthStage
  readonly paused: boolean
  readonly primaryProjectConfigured: boolean
  readonly projectCount: number
  readonly agentCount: number
  readonly remodelSeed: number
}

type StudioAgentRole = 'executor' | 'analyst' | 'strategist' | 'decision_coordinator'

const ROLE_SEQUENCE: readonly StudioAgentRole[] = [
  'executor',
  'analyst',
  'strategist',
  'decision_coordinator'
]

const AGENT_NAMES = [
  'Индексатор', 'Аналитик связей', 'Архитектор', 'Координатор', 'Разработчик IPC', 'Исследователь SQLite'
]

const AGENT_TOPICS: readonly string[] = [
  'Индексация модулей',
  'Анализ зависимостей',
  'План рефакторинга',
  'Координация релизов',
  'Контракт IPC',
  'Хранилище SQLite'
]

const PULSE_KIND_BY_ROLE: Record<StudioAgentRole, HoneycombPulseKind> = {
  executor: 'task',
  analyst: 'report',
  strategist: 'analysis',
  decision_coordinator: 'decision'
}

const EXTRA_PROJECT_NAMES: readonly string[] = ['CodexGUI', 'MemPulse', 'PCPulse']

const SECTOR_LABEL_BY_ROLE: Record<StudioAgentRole, string> = {
  executor: 'Исполнители',
  analyst: 'Аналитики',
  strategist: 'Стратеги',
  decision_coordinator: 'Координаторы'
}

const EXTRA_UNIQUE_SECTOR_SPECS: readonly { readonly label: string; readonly role: StudioAgentRole }[] = [
  { label: 'Разведчики', role: 'executor' },
  { label: 'Ревизоры', role: 'analyst' },
  { label: 'Архитекторы', role: 'strategist' },
  { label: 'Интеграторы', role: 'decision_coordinator' }
]

/**
 * Реальная структура репозитория EvoHime: крейты workspace + Electron UI.
 * Числа файлов посчитаны по исходникам; рёбра — фактические зависимости
 * между крейтами из их Cargo.toml (UI связан с desktop-ipc по IPC).
 */
const REAL_MODULES: readonly {
  name: string
  path: string
  ring: number
  kind: HoneycombModuleNode['kind']
  files: number
}[] = [
  { name: 'evohime-core', path: 'crates/evohime-core', ring: 2, kind: 'citadel', files: 308 },
  { name: 'evohime-local-storage', path: 'crates/evohime-local-storage', ring: 2, kind: 'storage', files: 369 },
  { name: 'desktop-ipc', path: 'crates/desktop-ipc', ring: 2, kind: 'gateway', files: 7 },
  { name: 'model-gateway', path: 'crates/model-gateway', ring: 2, kind: 'gateway', files: 24 },
  { name: 'tool-runtime', path: 'crates/tool-runtime', ring: 2, kind: 'service', files: 47 },
  { name: 'permissions', path: 'crates/permissions', ring: 2, kind: 'service', files: 4 },
  { name: 'context-budget', path: 'crates/context-budget', ring: 2, kind: 'service', files: 14 },
  { name: 'receipts', path: 'crates/receipts', ring: 2, kind: 'storage', files: 25 },
  { name: 'service-contract', path: 'crates/evohime-service-contract', ring: 2, kind: 'gateway', files: 3 },
  { name: 'hive-contract', path: 'crates/evohime-hive-contract', ring: 2, kind: 'gateway', files: 11 },
  { name: 'evohime-hive', path: 'crates/evohime-hive', ring: 3, kind: 'worker', files: 12 },
  { name: 'evohime-supervisor', path: 'crates/evohime-supervisor', ring: 3, kind: 'service', files: 11 },
  { name: 'evohime-updater', path: 'crates/evohime-updater', ring: 3, kind: 'service', files: 5 },
  { name: 'evohime-update-agent', path: 'crates/evohime-update-agent', ring: 3, kind: 'service', files: 5 },
  { name: 'evohime-cli', path: 'crates/evohime-cli', ring: 3, kind: 'service', files: 24 },
  { name: 'cli-contract', path: 'crates/evohime-cli-contract', ring: 3, kind: 'gateway', files: 3 },
  { name: 'cli-protocol', path: 'crates/evohime-cli-protocol', ring: 3, kind: 'gateway', files: 10 },
  { name: 'evohime-listener', path: 'crates/evohime-listener', ring: 3, kind: 'worker', files: 11 },
  { name: 'listener-audio', path: 'crates/evohime-listener-audio', ring: 3, kind: 'worker', files: 1 },
  { name: 'listener-contract', path: 'crates/evohime-listener-contract', ring: 3, kind: 'gateway', files: 10 },
  { name: 'listener-ipc', path: 'crates/evohime-listener-ipc', ring: 3, kind: 'gateway', files: 2 },
  { name: 'evohime-eval', path: 'crates/evohime-eval', ring: 3, kind: 'service', files: 4 },
  { name: 'evals-service', path: 'crates/evohime-evals-service', ring: 3, kind: 'service', files: 6 },
  { name: 'media-voice', path: 'crates/evohime-media-voice', ring: 3, kind: 'service', files: 9 },
  { name: 'research', path: 'crates/evohime-research', ring: 3, kind: 'service', files: 8 },
  { name: 'ambient', path: 'crates/evohime-ambient', ring: 3, kind: 'service', files: 5 },
  { name: 'computer-use', path: 'crates/evohime-computer-use', ring: 3, kind: 'service', files: 6 },
  { name: 'workflow', path: 'crates/evohime-workflow', ring: 3, kind: 'service', files: 7 },
  { name: 'rag-memory', path: 'crates/evohime-rag-memory', ring: 3, kind: 'storage', files: 12 },
  { name: 'remote', path: 'crates/evohime-remote', ring: 3, kind: 'service', files: 9 },
  { name: 'tools-exec', path: 'crates/evohime-tools-exec', ring: 3, kind: 'service', files: 3 },
  { name: 'tools-workspace', path: 'crates/evohime-tools-workspace', ring: 3, kind: 'service', files: 7 },
  { name: 'model-adapters', path: 'crates/evohime-model-adapters', ring: 3, kind: 'gateway', files: 3 },
  { name: 'model-router', path: 'crates/evohime-model-router', ring: 3, kind: 'gateway', files: 8 },
  { name: 'model-provenance', path: 'crates/evohime-model-provenance', ring: 3, kind: 'service', files: 1 },
  { name: 'electron-ui', path: 'desktop/evohime-electron', ring: 3, kind: 'ui', files: 395 },
  { name: 'docs', path: 'docs', ring: 3, kind: 'docs', files: 96 }
]

/** Рёбра зависимостей между реальными модулями (по name из REAL_MODULES). */
const REAL_DEPENDENCIES: readonly (readonly [string, string])[] = [
  ['evohime-core', 'cli-contract'],
  ['evohime-core', 'hive-contract'],
  ['evohime-core', 'model-adapters'],
  ['evohime-core', 'context-budget'],
  ['evohime-core', 'model-gateway'],
  ['evohime-core', 'tool-runtime'],
  ['evohime-core', 'permissions'],
  ['evohime-core', 'evohime-local-storage'],
  ['evohime-core', 'desktop-ipc'],
  ['evohime-core', 'listener-contract'],
  ['evohime-core', 'listener-ipc'],
  ['evohime-core', 'rag-memory'],
  ['evohime-core', 'receipts'],
  ['evohime-core', 'model-provenance'],
  ['evohime-core', 'remote'],
  ['evohime-core', 'service-contract'],
  ['evohime-eval', 'evohime-core'],
  ['evohime-eval', 'desktop-ipc'],
  ['evohime-eval', 'evohime-local-storage'],
  ['evohime-eval', 'model-gateway'],
  ['evohime-eval', 'permissions'],
  ['evohime-eval', 'tool-runtime'],
  ['evohime-hive', 'desktop-ipc'],
  ['evohime-hive', 'hive-contract'],
  ['evohime-hive', 'model-gateway'],
  ['evohime-hive', 'permissions'],
  ['evohime-hive', 'tool-runtime'],
  ['evohime-listener', 'listener-audio'],
  ['evohime-listener', 'listener-contract'],
  ['evohime-listener', 'listener-ipc'],
  ['evohime-listener', 'desktop-ipc'],
  ['evohime-supervisor', 'evohime-updater'],
  ['evohime-supervisor', 'desktop-ipc'],
  ['evohime-supervisor', 'receipts'],
  ['evohime-local-storage', 'context-budget'],
  ['evohime-local-storage', 'listener-contract'],
  ['evohime-local-storage', 'receipts'],
  ['evohime-local-storage', 'model-provenance'],
  ['receipts', 'permissions'],
  ['receipts', 'model-gateway'],
  ['receipts', 'service-contract'],
  ['model-adapters', 'model-gateway'],
  ['model-adapters', 'service-contract'],
  ['model-adapters', 'tool-runtime'],
  ['tool-runtime', 'permissions'],
  ['evohime-cli', 'cli-contract'],
  ['evohime-cli', 'cli-protocol'],
  ['evohime-cli', 'desktop-ipc'],
  ['cli-protocol', 'desktop-ipc'],
  ['hive-contract', 'model-gateway'],
  ['ambient', 'service-contract'],
  ['ambient', 'listener-contract'],
  ['computer-use', 'service-contract'],
  ['evals-service', 'service-contract'],
  ['media-voice', 'model-gateway'],
  ['media-voice', 'service-contract'],
  ['model-router', 'service-contract'],
  ['rag-memory', 'service-contract'],
  ['research', 'service-contract'],
  ['research', 'tool-runtime'],
  ['remote', 'model-gateway'],
  ['remote', 'service-contract'],
  ['tools-exec', 'service-contract'],
  ['tools-exec', 'tool-runtime'],
  ['tools-workspace', 'service-contract'],
  ['workflow', 'service-contract'],
  ['electron-ui', 'desktop-ipc']
]

const SECONDARY_MODULES: readonly { name: string; path: string; ring: number; kind: HoneycombModuleNode['kind']; files: number }[] = [
  { name: 'app-core', path: 'src/core', ring: 2, kind: 'service', files: 22 },
  { name: 'api-bridge', path: 'src/bridge', ring: 2, kind: 'gateway', files: 14 },
  { name: 'ui-views', path: 'src/ui', ring: 3, kind: 'ui', files: 19 }
]

function buildModulesForProject(
  cityId: string,
  stage: StudioGrowthStage,
  remodelSeed: number,
  isPrimary: boolean,
  large = false,
  manySectors = false
): { readonly modules: readonly HoneycombModuleNode[]; readonly edges: readonly HoneycombEdge[]; readonly maxRing: number } {
  if (stage === 'zero') {
    return { modules: [], edges: [], maxRing: 0 }
  }

  const baseModules = isPrimary ? REAL_MODULES : SECONDARY_MODULES

  const limit = stage === 'scouting' ? Math.min(3, baseModules.length) : manySectors ? 48 : large ? 240 : baseModules.length
  const shift = stage === 'remodeled' ? (remodelSeed % 5) + 1 : 0

  const modules: HoneycombModuleNode[] = []
  for (let i = 0; i < limit; i += 1) {
    const spec = baseModules[(i + shift) % baseModules.length]!
    const ring = stage === 'remodeled' && i % 2 === 1 && spec.ring === 2 ? 3 : spec.ring
    modules.push({
      id: `${cityId}:mod:${i}`,
      cityId,
      coord: { q: i + shift, r: ring },
      ring,
      name: i < baseModules.length ? spec.name : `${spec.name}-${i}`,
      kind: spec.kind,
      // Visual planets group by module.sectorId, not by worker-role sectors.
      // The stress fixture creates distinct project groups only, no new agents.
      sectorId: manySectors ? `${cityId}:synthetic-project-sector:${i}` : `${cityId}:project-sector:${spec.kind}`,
      sectorLabel: manySectors ? `Сектор стенда ${String(i + 1).padStart(2, '0')} · ${spec.name}` : spec.kind.replace(/[_-]/g, ' '),
      sectorHue: (i * 37 + 180) % 360,
      relativePath: i < baseModules.length ? spec.path : `packages/${i}/${spec.path}`,
      fileCount: spec.files,
      lineCount: spec.files * 220,
      language: isPrimary ? 'rust' : 'typescript'
    })
  }

  // Рёбра — реальные зависимости: пара попадает в сцену, только если оба
  // модуля присутствуют (при урезанном наборе модулей часть рёбер уходит).
  const idByName = new Map(modules.map((m) => [m.name, m.id] as const))
  const edges: HoneycombEdge[] = []
  let edgeCounter = 0
  for (const [fromName, toName] of REAL_DEPENDENCIES) {
    if (!isPrimary) continue
    const fromId = idByName.get(fromName)
    const toId = idByName.get(toName)
    if (!fromId || !toId) continue
    edgeCounter += 1
    edges.push({
      id: `${cityId}:edge:${edgeCounter}`,
      cityId,
      fromId,
      toId,
      kind: fromName === 'desktop-ipc' || toName === 'desktop-ipc' ? 'ipc' : 'dependency',
      active: stage === 'pipeline' || stage === 'remodeled'
    })
  }
  if (!isPrimary) {
    for (let i = 1; i < modules.length; i += 1) {
      edges.push({
        id: `${cityId}:edge:${i}`,
        cityId,
        fromId: modules[i - 1]!.id,
        toId: modules[i]!.id,
        kind: 'dependency',
        active: stage === 'pipeline' || stage === 'remodeled'
      })
    }
  }

  const maxRing = modules.reduce((acc, item) => Math.max(acc, item.ring), 1)
  return { modules, edges, maxRing }
}

export function buildHoneycombStudioWorld(options: HoneycombStudioOptions): HoneycombWorldState {
  const projectCount = Math.max(1, Math.min(4, options.projectCount))
  const scenario = options.scenario
  const phase = scenario === 'cycle' || scenario === 'retry'
    ? STUDIO_STEPS[scenario][options.step ?? 0] : undefined
  const transfer = phase === 'task' || phase === 'retry' || phase === 'read' || phase === 'write' || phase === 'report'
  const effectiveAgentCount =
    options.stage === 'zero'
      ? 0
      : options.stage === 'scouting'
        ? Math.min(3, Math.max(0, options.agentCount))
        : Math.max(0, options.agentCount)

  const primaryProjectName = options.primaryProjectConfigured
    ? 'EvoHime'
    : (EXTRA_PROJECT_NAMES[0] ?? 'Project-1')
  const primaryCityId = 'city-primary'

  // Создаём сектора с лимитом 3 агента на сектор, одной ролью и уникальным названием (без #1/#2).
  const sectorSlots: { label: string; role: StudioAgentRole; indices: number[] }[] = [
    ...ROLE_SEQUENCE.map((role) => ({ label: SECTOR_LABEL_BY_ROLE[role], role, indices: [] as number[] })),
    ...EXTRA_UNIQUE_SECTOR_SPECS.map((spec) => ({ label: spec.label, role: spec.role, indices: [] as number[] }))
  ]

  // Extend only this stress fixture. Keep ordinary studio growth and names.
  if (scenario === 'max-projection') {
    const slotCount = Math.ceil(effectiveAgentCount / (ROLE_SEQUENCE.length * HONEYCOMB_SECTOR_CAPACITY)) * ROLE_SEQUENCE.length
    for (let i = sectorSlots.length; i < slotCount; i += 1) {
      const role = ROLE_SEQUENCE[i % ROLE_SEQUENCE.length]!
      sectorSlots.push({ label: `Группа стенда ${i + 1}`, role, indices: [] })
    }
  }

  for (let i = 0; i < effectiveAgentCount; i += 1) {
    const tier = Math.floor(i / (ROLE_SEQUENCE.length * HONEYCOMB_SECTOR_CAPACITY))
    const roleIdx = i % ROLE_SEQUENCE.length
    const targetIdx = Math.min(sectorSlots.length - 1, tier * ROLE_SEQUENCE.length + roleIdx)
    const target = sectorSlots[targetIdx]
    if (target && target.indices.length < HONEYCOMB_SECTOR_CAPACITY) {
      target.indices.push(i)
    }
  }

  const sectors: HoneycombSector[] = []
  const allAgents: HoneycombAgent[] = []
  let sectorCounter = 0

  for (const spec of sectorSlots) {
    if (spec.indices.length === 0) continue
    const sectorId = `${primaryCityId}:sector:${sectorCounter}`
    const agentsInSector: HoneycombAgent[] = spec.indices.map((globalIdx) => {
      const agent: HoneycombAgent = {
        id: `agent-${globalIdx + 1}`,
        name: `${AGENT_NAMES[globalIdx % AGENT_NAMES.length]} · ${globalIdx + 1}`,
        role: spec.role,
        sectorId,
        topic: AGENT_TOPICS[globalIdx % AGENT_TOPICS.length]!,
        busy: !options.paused,
        activeTripId: options.paused || options.betweenEvents || (phase && !transfer)
          ? null : `trip-${globalIdx + 1}${phase ? '-' + options.step : ''}`
      }
      allAgents.push(agent)
      return agent
    })

    sectors.push({
      id: sectorId,
      cityId: primaryCityId,
      coord: { q: sectorCounter, r: 1 },
      ring: 1,
      label: spec.label,
      role: spec.role,
      capacity: HONEYCOMB_SECTOR_CAPACITY,
      agents: agentsInSector
    })
    sectorCounter += 1
  }

  const primaryLayout = buildModulesForProject(
    primaryCityId,
    options.stage,
    options.remodelSeed,
    true,
    options.scenario === 'large',
    options.scenario === 'many-sectors'
  )
  const primaryMaxRing = Math.max(
    sectors.length > 0 ? 1 : 0,
    primaryLayout.maxRing
  )

  const primaryCityDraft: HoneycombCity = {
    id: primaryCityId,
    projectName: primaryProjectName,
    isPrimary: true,
    hasQueenCitadel: true,
    // Поле осталось в контракте данных демона; сценой пульсов не используется.
    citadelExitsCount: 2,
    worldCenterX: 0,
    worldCenterY: 0,
    maxRing: primaryMaxRing,
    sectors,
    modules: primaryLayout.modules,
    edges: primaryLayout.edges
  }

  const cities: HoneycombCity[] = [primaryCityDraft]

  const intercityLinks: HoneycombIntercityLink[] = []
  const secondaryNames = options.primaryProjectConfigured
    ? EXTRA_PROJECT_NAMES
    : EXTRA_PROJECT_NAMES.slice(1)

  // Приблизительный внешний радиус города: кластеры раскладываются по кругу.
  const approximateOuterRadius = (moduleCount: number): number => 300 + moduleCount * 42
  const primaryOuterR = approximateOuterRadius(primaryLayout.modules.length)
  const extLayouts = Array.from({ length: Math.max(0, projectCount - 1) }, (_, i) => {
    const cityId = `city-ext-${i + 1}`
    const extLayout = buildModulesForProject(cityId, options.stage, options.remodelSeed + i + 1, false)
    const extMaxRing = Math.max(1, extLayout.maxRing)
    return { cityId, extLayout, extMaxRing, outerR: approximateOuterRadius(extLayout.modules.length) }
  })
  const maxExtOuterR = extLayouts.reduce((acc, item) => Math.max(acc, item.outerR), 0)
  const gapPx = 180
  const minDistFromPrimary = primaryOuterR + maxExtOuterR + gapPx
  const extCount = extLayouts.length
  const minDistBetweenExts =
    extCount >= 2 ? (maxExtOuterR * 2 + gapPx) / (2 * Math.sin(Math.PI / extCount)) : 0
  const distance = Math.max(minDistFromPrimary, minDistBetweenExts)

  for (let idx = 1; idx < projectCount; idx += 1) {
    const item = extLayouts[idx - 1]!
    const angle = ((idx - 1) * Math.PI * 2) / Math.max(1, projectCount - 1)
    cities.push({
      id: item.cityId,
      projectName: secondaryNames[idx - 1] ?? `Project-${idx}`,
      isPrimary: false,
      hasQueenCitadel: true,
      citadelExitsCount: 1,
      worldCenterX: Math.cos(angle) * distance,
      worldCenterY: Math.sin(angle) * distance,
      maxRing: item.extMaxRing,
      sectors: [],
      modules: item.extLayout.modules,
      edges: item.extLayout.edges
    })
  }

  // Генерируем активные импульсы конвейера (при паузе список пуст).
  const activeDispatches: HoneycombPulseDispatch[] = []
  if (!options.paused && options.stage !== 'zero') {
    allAgents.forEach((agent, idx) => {
      if (!agent.activeTripId) return
      const targetModules = primaryLayout.modules
      const moduleTarget = targetModules[idx % Math.max(1, targetModules.length)]
      const queenHubId = `${primaryCityId}:citadel`

      const fileTrip = scenario === 'files' || phase === 'read' || phase === 'write' || (!phase && idx % 3 === 2)
      if (options.stage !== 'scouting' && moduleTarget && fileTrip) {
        // Файловое обращение: пульс «агент → кластер → агент».
        activeDispatches.push({
          id: agent.activeTripId,
          cityId: primaryCityId,
          agentId: agent.id,
          role: agent.role,
          pulseKind: 'file_access',
          fromNodeId: agent.sectorId,
          toNodeId: moduleTarget.id,
          filePath: `${moduleTarget.relativePath}/sample-file-${idx}.rs`,
          accessKind: phase === 'write' || idx % 2 === 1 ? 'write' : 'read',
          startedAtMs: 1_000 + idx
        })
      } else {
        const pulseKind = phase === 'report' ? 'report' : phase ? 'task' : PULSE_KIND_BY_ROLE[agent.role as StudioAgentRole]
        const isTaskDispatch = pulseKind === 'task'
        activeDispatches.push({
          id: agent.activeTripId,
          cityId: primaryCityId,
          agentId: agent.id,
          role: agent.role,
          pulseKind,
          fromNodeId: isTaskDispatch ? queenHubId : agent.sectorId,
          toNodeId: isTaskDispatch ? agent.sectorId : queenHubId,
          startedAtMs: 1_000 + idx
        })
      }
    })
  }

  return {
    schemaVersion: 3,
    paused: options.paused,
    queenWorking: !options.paused && options.stage !== 'zero',
    primaryCityId,
    cities,
    intercityLinks,
    activeDispatches,
    revision: options.remodelSeed + options.agentCount * 10 + projectCount * 100
  }
}
