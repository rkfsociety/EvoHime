/**
 * Раскладка пульс-сцены Улья (без дорожной сети и машин).
 *
 * Три радиальных уровня вокруг Цитадели Королевы:
 * - Королева в центре;
 * - агенты на первом кольце, каждый соединён лучом с Королевой;
 * - кластеры модулей (связанные зависимостями) на втором кольце.
 *
 * Инвариант непересечения: каждый кластер размещается строго внутри
 * углового сектора своего якорного агента (между серединами дуг до
 * соседних агентов), поэтому линия «агент → кластер» не может пересечь
 * чужой луч «королева → агент» или линию другого агента. При смене
 * активного агента кластер мигрирует в его сектор (плавная анимация
 * в сцене), а незаякоренные кластеры заполняют свободные секторы
 * или выносятся на внешний резервный круг.
 */

import type {
  HoneycombCity,
  HoneycombModuleNode,
  HoneycombVehicleDispatch,
  HoneycombWorldState
} from '@shared/hive-city-map'

export const PULSE_QUEEN_RADIUS = 30
export const PULSE_AGENT_RING_RADIUS = 190
export const PULSE_CLUSTER_RING_RADIUS = 400
export const PULSE_OVERFLOW_RING_RADIUS = 610

export const ROLE_COLORS: Record<string, string> = {
  executor: '#38bdf8',
  analyst: '#a78bfa',
  strategist: '#fbbf24',
  decision_coordinator: '#f472b6'
}

export const CARGO_COLORS: Record<string, string> = {
  task: '#38bdf8',
  report: '#4ade80',
  analysis: '#a78bfa',
  decision: '#fbbf24',
  comms_request: '#f472b6',
  comms_approved: '#f472b6',
  file_access: '#fb923c'
}

export interface PulseAgentNode {
  readonly id: string
  readonly name: string
  readonly role: string
  readonly topic: string
  readonly busy: boolean
  readonly sectorId: string
  readonly sectorLabel: string
  /** Угловое положение на кольце агентов (радианы). */
  readonly angle: number
  readonly x: number
  readonly y: number
}

export interface PulseClusterNode {
  readonly id: string
  readonly cityId: string
  readonly label: string
  readonly modules: readonly HoneycombModuleNode[]
  readonly fileCount: number
  /** Плавающий угол: кластер мигрирует при смене якорного агента. */
  angle: number
  x: number
  y: number
  radius: number
  /** Якорный агент (активная файловая поездка) либо null. */
  anchorAgentId: string | null
}

export interface PulseCityLayout {
  readonly city: HoneycombCity
  readonly centerX: number
  readonly centerY: number
  readonly queenRadius: number
  readonly agents: readonly PulseAgentNode[]
  readonly clusters: readonly PulseClusterNode[]
  /** Сектор каждого агента: [angleStart, angleEnd]. */
  readonly agentSectors: ReadonlyMap<string, { start: number; end: number }>
}

export interface PulseLayout {
  readonly primary: PulseCityLayout
  readonly secondary: readonly PulseCityLayout[]
}

/** Максимальное число кластеров в секторе одного агента на основном кольце. */
const MAX_CLUSTERS_PER_SECTOR = 3
/** Секторы распределяются по кругу, даже если агентов мало. */
const MIN_RING_SLOTS = 8

export interface ClusterGroup {
  readonly id: string
  readonly cityId: string
  readonly modules: readonly HoneycombModuleNode[]
}

/**
 * Группирует модули города в кластеры по рёбрам зависимостей:
 * связная компонента графа модулей (dependency/ipc/runtime) = один кластер.
 * Одиночные модули образуют собственные кластеры.
 */
export function groupModulesIntoClusters(city: HoneycombCity): readonly ClusterGroup[] {
  const modulesById = new Map(city.modules.map((m) => [m.id, m] as const))
  const adjacency = new Map<string, Set<string>>()
  for (const module of city.modules) {
    adjacency.set(module.id, new Set())
  }
  for (const edge of city.edges) {
    const from = edge.fromId
    const to = edge.toId
    if (!modulesById.has(from) || !modulesById.has(to) || from === to) continue
    adjacency.get(from)?.add(to)
    adjacency.get(to)?.add(from)
  }

  const visited = new Set<string>()
  const groups: ClusterGroup[] = []
  for (const module of city.modules) {
    if (visited.has(module.id)) continue
    // Обход связной компоненты.
    const component: HoneycombModuleNode[] = []
    const queue = [module.id]
    visited.add(module.id)
    while (queue.length > 0) {
      const current = queue.shift()!
      const currentModule = modulesById.get(current)
      if (currentModule) component.push(currentModule)
      for (const neighbor of adjacency.get(current) ?? []) {
        if (!visited.has(neighbor)) {
          visited.add(neighbor)
          queue.push(neighbor)
        }
      }
    }
    component.sort((a, b) => a.relativePath.localeCompare(b.relativePath))
    groups.push({
      id: `${city.id}:cluster:${component[0]?.id ?? 'empty'}`,
      cityId: city.id,
      modules: component
    })
  }
  return groups
}

function clusterLabel(group: ClusterGroup): string {
  const first = group.modules[0]
  if (group.modules.length === 1) return first?.name ?? 'Модуль'
  return `${first?.name ?? 'Модуль'} +${group.modules.length - 1}`
}

function clusterRadius(group: ClusterGroup): number {
  const base = 46
  const extra = Math.min(48, (group.modules.length - 1) * 12)
  const fileBoost = Math.min(20, Math.floor(Math.sqrt(group.modules[0]?.fileCount ?? 0)) * 2)
  return base + extra + fileBoost
}

interface AgentPlacement {
  readonly node: PulseAgentNode
  readonly halfSector: number
}

function buildAgentsRing(
  city: HoneycombCity,
  centerX: number,
  centerY: number
): { agents: PulseAgentNode[]; sectors: Map<string, { start: number; end: number }> } {
  const agents: PulseAgentNode[] = []
  const sectors = new Map<string, { start: number; end: number }>()
  const flatAgents = city.sectors.flatMap((sector) =>
    sector.agents.map((agent) => ({ agent, sector }))
  )
  const count = flatAgents.length
  if (count === 0) return { agents, sectors }

  const ringSlots = Math.max(MIN_RING_SLOTS, count)
  const slotStep = (Math.PI * 2) / ringSlots
  // Стабильный порядок: по сектору и порядку внутри сектора.
  const ordered = [...flatAgents].sort(
    (a, b) => a.sector.label.localeCompare(b.sector.label) || a.agent.id.localeCompare(b.agent.id)
  )
  const halfSector = slotStep * 0.5
  ordered.forEach(({ agent, sector }, index) => {
    const angle = -Math.PI / 2 + index * slotStep
    agents.push({
      id: agent.id,
      name: agent.name,
      role: agent.role,
      topic: agent.topic,
      busy: agent.busy,
      sectorId: sector.id,
      sectorLabel: sector.label,
      angle,
      x: centerX + Math.cos(angle) * PULSE_AGENT_RING_RADIUS,
      y: centerY + Math.sin(angle) * PULSE_AGENT_RING_RADIUS
    })
    sectors.set(agent.id, { start: angle - halfSector, end: angle + halfSector })
  })
  return { agents, sectors }
}

/**
 * Назначает кластеры секторам агентов без пересечений:
 * кластер с активной файловой поездкой якорится к сектору этого агента,
 * остальные занимают свободные секторы по кругу; излишки выносятся
 * на внешний резервный круг.
 */
export function placeClusters(
  city: HoneycombCity,
  centerX: number,
  centerY: number,
  agentPlacements: readonly AgentPlacement[],
  activeFileDispatches: readonly HoneycombVehicleDispatch[]
): PulseClusterNode[] {
  const groups = groupModulesIntoClusters(city)
  if (groups.length === 0) return []

  const modulesById = new Map(city.modules.map((m) => [m.id, m] as const))
  const moduleByFile = new Map<string, HoneycombModuleNode>()
  for (const module of city.modules) {
    for (const file of module.fileHouses ?? []) {
      moduleByFile.set(file, module)
    }
  }

  // Якорь кластера: активная файловая поездка, чей файл/модуль принадлежит кластеру.
  const anchorByGroup = new Map<string, string>()
  const resolveDispatchModule = (dispatch: HoneycombVehicleDispatch): HoneycombModuleNode | null => {
    if (dispatch.filePath !== undefined) {
      const byFile = moduleByFile.get(dispatch.filePath)
      if (byFile) return byFile
    }
    const direct = modulesById.get(dispatch.toNodeId)
    if (direct) return direct
    if (dispatch.filePath !== undefined) {
      const normalized = dispatch.filePath.replace(/\\/g, '/')
      for (const module of city.modules) {
        if (normalized.startsWith(`${module.relativePath.replace(/\\/g, '/')}/`)) return module
      }
    }
    return null
  }
  for (const dispatch of activeFileDispatches) {
    if (dispatch.cityId !== city.id) continue
    const module = resolveDispatchModule(dispatch)
    if (!module) continue
    const group = groups.find((candidate) => candidate.modules.some((m) => m.id === module.id))
    if (group && !anchorByGroup.has(group.id)) {
      anchorByGroup.set(group.id, dispatch.agentId)
    }
  }

  const anchored: { group: ClusterGroup; anchor: string }[] = []
  const floating: ClusterGroup[] = []
  for (const group of groups) {
    const anchor = anchorByGroup.get(group.id)
    if (anchor !== undefined) {
      anchored.push({ group, anchor })
    } else {
      floating.push(group)
    }
  }

  // Внутри одного сектора кластеры расходятся веером и по радиусу.
  const sectorLoad = new Map<string, number>()
  const nodes: PulseClusterNode[] = []
  const agentByPlacementId = new Map(agentPlacements.map((p) => [p.node.id, p] as const))

  for (const { group, anchor } of anchored) {
    const placement = agentByPlacementId.get(anchor)
    if (!placement) {
      floating.push(group)
      continue
    }
    const load = sectorLoad.get(anchor) ?? 0
    sectorLoad.set(anchor, load + 1)
    const withinSector = (load - 1) * placement.halfSector * 0.6
    const angle = placement.node.angle + withinSector * (load % 2 === 0 ? 1 : -1)
    const radius =
      PULSE_CLUSTER_RING_RADIUS + Math.floor(load / 2) * (placement.halfSector * 220)
    nodes.push(toClusterNode(group, centerX, centerY, angle, radius, anchor))
  }

  // Свободные кластеры заполняют свободные секторы по кругу.
  const slotCount = Math.max(MIN_RING_SLOTS, agentPlacements.length)
  const slotStep = (Math.PI * 2) / slotCount
  let cursor = 0
  let overflow = 0
  const totalForOverflow = floating.length
  for (const group of floating) {
    let placed = false
    for (let attempt = 0; attempt < slotCount; attempt += 1) {
      const slot = (cursor + attempt) % slotCount
      const anchorAgent = agentPlacements.find(
        (p) => Math.round((p.node.angle + Math.PI / 2) / slotStep) === slot
      )
      const load = anchorAgent ? (sectorLoad.get(anchorAgent.node.id) ?? 0) : 0
      if (load < MAX_CLUSTERS_PER_SECTOR) {
        if (anchorAgent) sectorLoad.set(anchorAgent.node.id, load + 1)
        const angle = -Math.PI / 2 + slot * slotStep
        const jitter = load * 0.22 * (attempt % 2 === 0 ? 1 : -1)
        nodes.push(
          toClusterNode(
            group,
            centerX,
            centerY,
            angle + jitter,
            PULSE_CLUSTER_RING_RADIUS + (load % 2) * 60,
            null
          )
        )
        cursor = slot + 1
        placed = true
        break
      }
    }
    if (!placed) {
      // Внешний резервный круг: кластеры без линий, пересечений нет.
      const angle = -Math.PI / 2 + ((overflow + 0.5) * Math.PI * 2) / Math.max(1, totalForOverflow)
      nodes.push(
        toClusterNode(
          group,
          centerX,
          centerY,
          angle,
          PULSE_OVERFLOW_RING_RADIUS + (overflow % 2) * 70,
          null
        )
      )
      overflow += 1
    }
  }
  return nodes
}

function toClusterNode(
  group: ClusterGroup,
  centerX: number,
  centerY: number,
  angle: number,
  radius: number,
  anchorAgentId: string | null
): PulseClusterNode {
  const nodeRadius = clusterRadius(group)
  const x = centerX + Math.cos(angle) * radius
  const y = centerY + Math.sin(angle) * radius
  return {
    id: group.id,
    cityId: group.cityId,
    label: clusterLabel(group),
    modules: group.modules,
    fileCount: group.modules.reduce((acc, m) => acc + m.fileCount, 0),
    angle,
    x,
    y,
    radius: nodeRadius,
    anchorAgentId
  }
}

/** Вторичные города-проекты: кольцо кластеров вокруг собственного хаба. */
function buildSecondaryLayout(
  city: HoneycombCity,
  centerX: number,
  centerY: number
): PulseCityLayout {
  const groups = groupModulesIntoClusters(city)
  const clusters = groups.map((group, index) => {
    const angle = -Math.PI / 2 + (index * Math.PI * 2) / Math.max(1, groups.length)
    return toClusterNode(group, centerX, centerY, angle, PULSE_CLUSTER_RING_RADIUS * 0.8, null)
  })
  return {
    city,
    centerX,
    centerY,
    queenRadius: PULSE_QUEEN_RADIUS * 0.7,
    agents: [],
    clusters,
    agentSectors: new Map()
  }
}

function fileDispatchesOf(world: HoneycombWorldState): readonly HoneycombVehicleDispatch[] {
  return world.activeDispatches.filter((d) => d.cargo === 'file_access')
}

/**
 * Полная раскладка сцены: первичный город с Королевой и агентами,
 * вторичные города-сателлиты по кругу вокруг.
 */
export function buildPulseLayout(world: HoneycombWorldState): PulseLayout {
  const primary =
    world.cities.find((city) => city.id === world.primaryCityId) ?? world.cities[0]
  if (!primary) {
    return {
      primary: {
        city: {
          id: 'city-empty',
          projectName: '—',
          isPrimary: true,
          hasQueenCitadel: false,
          citadelExitsCount: 0,
          worldCenterX: 0,
          worldCenterY: 0,
          maxRing: 0,
          sectors: [],
          modules: [],
          edges: []
        },
        centerX: 0,
        centerY: 0,
        queenRadius: PULSE_QUEEN_RADIUS,
        agents: [],
        clusters: [],
        agentSectors: new Map()
      },
      secondary: []
    }
  }

  const { agents, sectors } = buildAgentsRing(primary, 0, 0)
  const placements: AgentPlacement[] = agents.map((node) => {
    const sector = sectors.get(node.id)
    return {
      node,
      halfSector: sector ? (sector.end - sector.start) / 2 : Math.PI / 8
    }
  })
  const fileDispatches = fileDispatchesOf(world)
  const clusters = placeClusters(primary, 0, 0, placements, fileDispatches)

  const primaryLayout: PulseCityLayout = {
    city: primary,
    centerX: 0,
    centerY: 0,
    queenRadius: PULSE_QUEEN_RADIUS,
    agents,
    clusters,
    agentSectors: sectors
  }

  // Сателлиты по кругу вокруг первичного города.
  const secondary = world.cities
    .filter((city) => city.id !== primary.id)
    .map((city, index, all) => {
      const angle = (-Math.PI / 2 + (index * Math.PI * 2) / Math.max(1, all.length)) % (Math.PI * 2)
      const radius =
        PULSE_OVERFLOW_RING_RADIUS + 260 + (city.modules.length > 4 ? 140 : 0)
      return buildSecondaryLayout(city, Math.cos(angle) * radius, Math.sin(angle) * radius)
    })

  return { primary: primaryLayout, secondary }
}

/** Модуль кластера, к которому относится файловая поездка (для линии «агент → кластер»). */
export function resolveDispatchCluster(
  layout: PulseCityLayout,
  dispatch: HoneycombVehicleDispatch
): PulseClusterNode | null {
  for (const cluster of layout.clusters) {
    if (cluster.cityId !== dispatch.cityId) continue
    for (const module of cluster.modules) {
      if (module.id === dispatch.toNodeId) return cluster
      if (dispatch.filePath !== undefined) {
        if (module.fileHouses?.includes(dispatch.filePath)) return cluster
        const normalizedFile = dispatch.filePath.replace(/\\/g, '/')
        const normalizedRoot = module.relativePath.replace(/\\/g, '/')
        if (normalizedFile.startsWith(`${normalizedRoot}/`)) return cluster
      }
    }
  }
  return null
}
