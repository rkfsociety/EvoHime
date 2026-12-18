/**
 * Раскладка пульс-сцены Улья (без дорожной сети и машин).
 *
 * Три радиальных уровня вокруг Цитадели Королевы:
 * - Королева в центре;
 * - агенты на первом кольце, каждый соединён лучом с Королевой;
 * - кластеры модулей на втором кольце, в промежутках между агентами.
 *
 * Инвариант непересечения. У агента одновременно не бывает больше одной
 * активной файловой поездки, поэтому наборы агентов у кластеров не
 * пересекаются. Агенты расставляются по кольцу группами своих кластеров
 * (и меняются местами при смене активных задач — плавная анимация в
 * сцене), а кластер ставится в промежуток в середине дуги своих
 * агентов. Линия «агент → кластер» — прямая, если она не задевает чужие
 * лучи и кластеры; иначе — плавная дуга: сплайн от луча агента с
 * доворотом на орбиту кластера и проход по орбите к кластеру.
 * Лучи разных агентов не пересекаются по построению, а дуга лежит
 * только внутри углового диапазона своей группы агентов — поэтому
 * пересечений линий нет ни при каком числе агентов. Кластеры без
 * активных запросов занимают свободные промежутки, излишки выносятся
 * на внешний круг. Кластеры не накладываются друг на друга (проверка
 * расстояния между центрами), а города-сателлиты размещаются так,
 * чтобы не пересекать кластеры первичного города и друг друга.
 */

import type {
  HoneycombCity,
  HoneycombModuleNode,
  HoneycombPulseDispatch,
  HoneycombWorldState
} from '@shared/hive-city-map'

export const PULSE_QUEEN_RADIUS = 30
export const PULSE_AGENT_RING_RADIUS = 190
export const PULSE_CLUSTER_RING_RADIUS = 380
export const PULSE_CLUSTER_RING_STEP = 110
export const PULSE_OVERFLOW_RING_RADIUS = 640

export const ROLE_COLORS: Record<string, string> = {
  executor: '#38bdf8',
  analyst: '#a78bfa',
  strategist: '#fbbf24',
  decision_coordinator: '#f472b6'
}

export const PULSE_KIND_COLORS: Record<string, string> = {
  task: '#38bdf8',
  report: '#4ade80',
  analysis: '#a78bfa',
  decision: '#fbbf24',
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
  readonly accentHue: number
  readonly modules: readonly HoneycombModuleNode[]
  readonly fileCount: number
  /** Плавающий угол: кластер мигрирует при смене активных агентов. */
  angle: number
  x: number
  y: number
  radius: number
  /** Радиус орбиты кластера (по ней идут дуги линий «агент → кластер»). */
  orbitRadius: number
  /** Агенты, которые в данный момент читают этот кластер. */
  accessAgentIds: readonly string[]
  /** Поворот сетки модулей к агентам с активными файловыми запросами. */
  moduleRotation: number
}

export interface PulseCityLayout {
  readonly city: HoneycombCity
  readonly centerX: number
  readonly centerY: number
  readonly queenRadius: number
  /** Orthographic project blocks and streets instead of the legacy orbit view. */
  readonly cityBlocks?: boolean
  readonly agents: readonly PulseAgentNode[]
  readonly clusters: readonly PulseClusterNode[]
}

export interface PulseLayout {
  readonly primary: PulseCityLayout
  readonly secondary: readonly PulseCityLayout[]
}

export interface ClusterGroup {
  readonly id: string
  readonly cityId: string
  readonly label: string
  readonly accentHue: number
  readonly modules: readonly HoneycombModuleNode[]
}

/** Радиус кружка модуля внутри кластера. */
export const PULSE_MODULE_RADIUS = 12
const MODULE_GRID_GAP = 18

/** Базовый поворот сетки модулей без активных агентов. */
const DEFAULT_MODULE_ROTATION = Math.PI / 6

/**
 * Локальное смещение модуля внутри кластера: компактная сетка поворачивается
 * на `moduleRotation`. Единственный источник
 * формулы — сцена и маршруты пульсов используют её, чтобы линии заканчивались
 * точно на кружке модуля.
 */
export function clusterModuleOffset(
  cluster: {
    readonly modules: readonly unknown[]
    readonly radius: number
    readonly moduleRotation?: number
  },
  moduleIndex: number
): { x: number; y: number } {
  const moduleCount = Math.max(1, cluster.modules.length)
  const { x, y } = moduleGridPosition(moduleCount, moduleIndex)
  const angle = cluster.moduleRotation ?? DEFAULT_MODULE_ROTATION
  return {
    x: x * Math.cos(angle) - y * Math.sin(angle),
    y: x * Math.sin(angle) + y * Math.cos(angle)
  }
}

function moduleGridPosition(moduleCount: number, moduleIndex: number): { x: number; y: number } {
  const columns = Math.ceil(Math.sqrt(moduleCount))
  const rows = Math.ceil(moduleCount / columns)
  const spacing = PULSE_MODULE_RADIUS * 2 + MODULE_GRID_GAP
  return {
    x: (moduleIndex % columns - (columns - 1) / 2) * spacing,
    y: (Math.floor(moduleIndex / columns) - (rows - 1) / 2) * spacing
  }
}

/**
 * Поворачивает сетку так, чтобы запрошенные модули были обращены к своим
 * агентам; выбирается ориентация с минимальным суммарным угловым отклонением.
 */
export function chooseModuleRotation(
  moduleCount: number,
  accesses: readonly { readonly moduleIndex: number; readonly desiredAngle: number }[]
): number {
  if (moduleCount === 0 || accesses.length === 0) return DEFAULT_MODULE_ROTATION
  let sumSin = 0
  let sumCos = 0
  let usableAccesses = 0
  for (const access of accesses) {
    const position = moduleGridPosition(moduleCount, access.moduleIndex)
    if (position.x === 0 && position.y === 0) continue
    const baseAngle = Math.atan2(position.y, position.x)
    const diff = access.desiredAngle - baseAngle
    sumSin += Math.sin(diff)
    sumCos += Math.cos(diff)
    usableAccesses += 1
  }
  if (usableAccesses === 0) return DEFAULT_MODULE_ROTATION
  const mean = Math.atan2(sumSin, sumCos)
  // Возвращаем среднее, но без потери базового сдвига: базовый угол модуля
  // уже учтён в формуле выше, поэтому прибавлять DEFAULT не нужно — среднее
  // само является искомым поворотом кольца.
  return Number.isFinite(mean) ? mean : DEFAULT_MODULE_ROTATION
}

/**
 * Группирует модули ровно по районам, выбранным архитектором в Survey.
 * Связи отображаются отдельными соединителями районов и не переопределяют
 * выбранные визуальные границы.
 */
export function groupModulesIntoClusters(city: HoneycombCity): readonly ClusterGroup[] {
  const groups = new Map<
    string,
    { readonly label: string; readonly accentHue: number; readonly modules: HoneycombModuleNode[] }
  >()
  for (const module of city.modules) {
    const rawSectorId = typeof module.sectorId === 'string' ? module.sectorId.trim() : ''
    const sectorId = rawSectorId || `module:${module.id}`
    const current = groups.get(sectorId)
    if (current) {
      current.modules.push(module)
    } else {
      const hue = Number.isFinite(module.sectorHue)
        ? ((Math.trunc(module.sectorHue) % 360) + 360) % 360
        : 0
      const sectorLabel = typeof module.sectorLabel === 'string' ? module.sectorLabel.trim() : ''
      groups.set(sectorId, {
        label: sectorLabel || module.name,
        accentHue: hue,
        modules: [module]
      })
    }
  }
  return [...groups].map(([sectorId, group]) => ({
    id: `${city.id}:cluster:${sectorId}`,
    cityId: city.id,
    label: group.label,
    accentHue: group.accentHue,
    modules: group.modules
  }))
}

function clusterLabel(group: ClusterGroup): string {
  return group.label
}

function clusterRadius(group: ClusterGroup): number {
  const moduleCount = Math.max(1, group.modules.length)
  const columns = Math.ceil(Math.sqrt(moduleCount))
  const rows = Math.ceil(moduleCount / columns)
  const spacing = PULSE_MODULE_RADIUS * 2 + MODULE_GRID_GAP
  const halfWidth = ((columns - 1) * spacing) / 2 + PULSE_MODULE_RADIUS + 14
  const halfHeight = ((rows - 1) * spacing) / 2 + PULSE_MODULE_RADIUS + 14
  const gridRadius = Math.hypot(halfWidth, halfHeight)
  const fileBoost = Math.min(20, Math.floor(Math.sqrt(group.modules[0]?.fileCount ?? 0)) * 2)
  return Math.max(46 + fileBoost, gridRadius)
}

function toClusterNode(
  group: ClusterGroup,
  angle: number,
  orbitRadius: number,
  accessAgentIds: readonly string[],
  moduleRotation: number = DEFAULT_MODULE_ROTATION
): PulseClusterNode {
  return {
    id: group.id,
    cityId: group.cityId,
    label: clusterLabel(group),
    accentHue: group.accentHue,
    modules: group.modules,
    fileCount: group.modules.reduce((acc, m) => acc + m.fileCount, 0),
    angle,
    x: Math.cos(angle) * orbitRadius,
    y: Math.sin(angle) * orbitRadius,
    radius: clusterRadius(group),
    orbitRadius,
    accessAgentIds,
    moduleRotation
  }
}

/** Активные файловые поездки: агент → кластер (по модулю-владельцу файла). */
function resolveDispatchModule(
  group: Pick<HoneycombCity, 'modules'>,
  dispatch: HoneycombPulseDispatch
): HoneycombModuleNode | null {
  const path = dispatch.filePath
  if (path !== undefined) {
    const owner = group.modules.find((module) => module.fileHouses?.includes(path))
    if (owner) return owner
  }
  const direct = group.modules.find((module) => module.id === dispatch.toNodeId)
  if (direct || path === undefined) return direct ?? null
  const normalized = path.replace(/\\/g, '/')
  let closest: HoneycombModuleNode | null = null
  for (const module of group.modules) {
    const root = module.relativePath.replace(/\\/g, '/')
    if (normalized.startsWith(`${root}/`) && (!closest || root.length > closest.relativePath.length)) closest = module
  }
  return closest
}

function fileDispatchesOf(world: HoneycombWorldState): readonly HoneycombPulseDispatch[] {
  return world.activeDispatches.filter((d) => d.pulseKind === 'file_access')
}

/**
 * Раскладка первичного города: агенты группируются по кластерам, к которым
 * у них активные файловые поездки; кластеры — в промежутках посередине
 * дуги своей группы. Гарантирует непересечение линий (см. шапку файла).
 */
export function buildPrimaryPulseLayout(
  city: HoneycombCity,
  world: HoneycombWorldState,
  activeAgentsOnly = false,
  spreadAgents = false,
  cityBlocks = false
): PulseCityLayout {
  const flatAgents = city.sectors.flatMap((sector) =>
    sector.agents.filter((agent) => !activeAgentsOnly || agent.busy).map((agent) => ({ agent, sectorLabel: sector.label }))
  )

  const groups = groupModulesIntoClusters(city)
  const groupById = new Map(groups.map((g) => [g.id, g] as const))

  // Кому какой кластер сейчас нужен (и какой модуль в нём целевой).
  const accessByAgent = new Map<string, string>()
  const agentsByGroup = new Map<string, string[]>()
  const moduleIndexByAgent = new Map<string, number>()
  for (const dispatch of fileDispatchesOf(world)) {
    if (dispatch.cityId !== city.id) continue
    if (!flatAgents.some(({ agent }) => agent.id === dispatch.agentId)) continue
    if (accessByAgent.has(dispatch.agentId)) continue
    const module = resolveDispatchModule(city, dispatch)
    if (!module) continue
    const group = groups.find((candidate) => candidate.modules.some((m) => m.id === module.id))
    if (!group) continue
    accessByAgent.set(dispatch.agentId, group.id)
    moduleIndexByAgent.set(dispatch.agentId, group.modules.findIndex((m) => m.id === module.id))
    const list = agentsByGroup.get(group.id) ?? []
    list.push(dispatch.agentId)
    agentsByGroup.set(group.id, list)
  }

  // Естественный порядок агентов (по секторам) — база для сортировки.
  const naturalOrder = new Map(flatAgents.map(({ agent }, index) => [agent.id, index] as const))
  // Кластеры упорядочиваем по первому естественному агенту группы,
  // чтобы перестановки агентов были минимальными.
  const orderedGroupIds = [...agentsByGroup.keys()].sort((a, b) => {
    const firstA = Math.min(...(agentsByGroup.get(a) ?? []).map((id) => naturalOrder.get(id) ?? 0))
    const firstB = Math.min(...(agentsByGroup.get(b) ?? []).map((id) => naturalOrder.get(id) ?? 0))
    return firstA - firstB
  })

  const orderedAgentIds: string[] = []
  for (const groupId of orderedGroupIds) {
    const members = [...(agentsByGroup.get(groupId) ?? [])].sort(
      (a, b) => (naturalOrder.get(a) ?? 0) - (naturalOrder.get(b) ?? 0)
    )
    orderedAgentIds.push(...members)
  }
  for (const { agent } of flatAgents) {
    if (!accessByAgent.has(agent.id)) orderedAgentIds.push(agent.id)
  }

  // На обзорной карте малые группы занимают всю орбиту.
  const agentById = new Map(flatAgents.map(({ agent }) => [agent.id, agent] as const))
  const sectorLabelById = new Map(flatAgents.map(({ agent, sectorLabel }) => [agent.id, sectorLabel] as const))
  const slotCount = Math.max(spreadAgents ? 1 : 8, orderedAgentIds.length)
  const slotStep = (Math.PI * 2) / slotCount
  const agentStartAngle = spreadAgents && orderedAgentIds.length === 2 ? 0 : -Math.PI / 2
  const angleById = new Map<string, number>()
  orderedAgentIds.forEach((agentId, index) => {
    angleById.set(agentId, agentStartAngle + index * slotStep)
  })

  const agents: PulseAgentNode[] = orderedAgentIds.map((agentId) => {
    const agent = agentById.get(agentId)
    const angle = angleById.get(agentId) ?? 0
    const radius = PULSE_AGENT_RING_RADIUS
    const rawName = agent?.name?.trim() ?? ''
    const topicName = agent?.topic?.trim() ?? ''
    const isTechnicalName =
      !rawName || rawName.startsWith('Агент agent-') || rawName.startsWith('agent-')
    const displayName = isTechnicalName && topicName ? topicName : rawName || topicName || agentId
    return {
      id: agentId,
      name: displayName,
      role: agent?.role ?? 'executor',
      topic: agent?.topic ?? '',
      busy: agent?.busy ?? false,
      sectorId: agent?.sectorId ?? '',
      sectorLabel: sectorLabelById.get(agentId) ?? '',
      angle,
      x: Math.cos(angle) * radius,
      y: Math.sin(angle) * radius
    }
  })

  if (cityBlocks) {
    // Stable district order is independent of task/dispatch order. Grow the
    // central street plaza with the number of agent homes, never overlap blocks.
    const sortedGroups = [...groups].sort((a, b) => a.id.localeCompare(b.id))
    const blockRadius = (group: ClusterGroup): number => {
      const count = Math.max(1, group.modules.length)
      const columns = Math.ceil(Math.sqrt(count))
      const halfGrid = (columns - 1) * (PULSE_MODULE_RADIUS * 2 + MODULE_GRID_GAP) / 2 + 25
      const files = group.modules.reduce((sum, module) => sum + module.fileCount, 0)
      return Math.SQRT2 * Math.max(halfGrid, 48 + Math.min(95, Math.sqrt(Math.max(0, files)) * 1.5))
    }
    const halfPlaza = Math.max(100, agents.length * 9)
    const homes = agents.map((agent) => {
      const dx = Math.cos(agent.angle)
      const dy = Math.sin(agent.angle)
      const distance = halfPlaza / Math.max(Math.abs(dx), Math.abs(dy), 0.001)
      return { ...agent, x: dx * distance, y: dy * distance }
    })
    const largestHalf = Math.max(48, ...sortedGroups.map((group) => blockRadius(group) / Math.SQRT2))
    const pitch = largestHalf * 2 + 34
    const base = halfPlaza + largestHalf + 48
    const slots: { x: number; y: number }[] = []
    // Four first blocks surround the Queen; additional blocks grow outward.
    for (let layer = 0; slots.length < sortedGroups.length; layer += 1) {
      for (let row = 0; row <= layer; row += 1) {
        for (let col = 0; col <= layer; col += 1) {
          if (Math.max(row, col) !== layer) continue
          for (const [sx, sy] of [[-1, -1], [1, -1], [-1, 1], [1, 1]] as const) {
            slots.push({ x: sx * (base + col * pitch), y: sy * (base + row * pitch) })
          }
        }
      }
    }
    const cityClusters = sortedGroups.map((group, index): PulseClusterNode => {
      const slot = slots[index]!
      const angle = Math.atan2(slot.y, slot.x)
      const orbitRadius = Math.hypot(slot.x, slot.y)
      return {
        ...toClusterNode(group, angle, orbitRadius, agentsByGroup.get(group.id) ?? [], 0),
        x: slot.x, y: slot.y, radius: blockRadius(group)
      }
    })
    return { city, centerX: 0, centerY: 0, queenRadius: PULSE_QUEEN_RADIUS, cityBlocks: true, agents: homes, clusters: cityClusters }
  }

  const pulseNodeById = new Map(agents.map((node) => [node.id, node] as const))

  // Кластеры с активными запросами: в промежутке посередине дуги группы.
  const clusters: PulseClusterNode[] = []
  const placedOrbits: { angle: number; radius: number; blobRadius: number }[] = []
  // Диапазоны слотов, которые накрывают дуги активных кластеров:
  // свободные кластеры не должны попадать на чужую дугу.
  const anchoredSlotSpans: { from: number; to: number }[] = []
  for (const groupId of orderedGroupIds) {
    const group = groupById.get(groupId)
    if (!group) continue
    const memberAngles = (agentsByGroup.get(groupId) ?? [])
      .map((id) => angleById.get(id) ?? 0)
      .sort((a, b) => a - b)
    let angle: number
    if (memberAngles.length === 1) {
      angle = memberAngles[0]!
    } else {
      // Промежуток между двумя агентами в середине группы.
      const middle = Math.floor(memberAngles.length / 2)
      angle = (memberAngles[middle - 1]! + memberAngles[middle]!) / 2
    }
    // Орбита: базовое кольцо с гарантированным зазором от кольца агентов
    // (кластер не нависает над агентом); при наложении на уже размещённые
    // кластеры (по расстоянию между центрами, на любой орбите) — следующая.
    const blobRadius = clusterRadius(group)
    const minOrbit = PULSE_AGENT_RING_RADIUS + blobRadius + 50
    let orbitRadius = Math.max(PULSE_CLUSTER_RING_RADIUS, minOrbit)
    for (let attempt = 0; attempt < 6; attempt += 1) {
      if (!orbitSpotCrowded(placedOrbits, angle, orbitRadius, blobRadius)) break
      orbitRadius += PULSE_CLUSTER_RING_STEP
    }
    placedOrbits.push({ angle, radius: orbitRadius, blobRadius })
    // Поворот кольца модулей: целевые модули разворачиваются навстречу
    // своим агентам — прямые линии входят в кластер радиально, не задевая
    // соседние кружки.
    const clusterX = Math.cos(angle) * orbitRadius
    const clusterY = Math.sin(angle) * orbitRadius
    const accesses = (agentsByGroup.get(groupId) ?? [])
      .filter((agentId) => (moduleIndexByAgent.get(agentId) ?? -1) >= 0)
      .map((agentId) => {
        const node = pulseNodeById.get(agentId)
        return {
          moduleIndex: moduleIndexByAgent.get(agentId) ?? 0,
          desiredAngle: Math.atan2(
            (node?.y ?? 0) - clusterY,
            (node?.x ?? 0) - clusterX
          )
        }
      })
    const moduleRotation = chooseModuleRotation(group.modules.length, accesses)
    clusters.push(
      toClusterNode(group, angle, orbitRadius, agentsByGroup.get(groupId) ?? [], moduleRotation)
    )
    const memberSlots = (agentsByGroup.get(groupId) ?? []).map(
      (id) => Math.round(((angleById.get(id) ?? agentStartAngle) - agentStartAngle) / slotStep)
    )
    if (memberSlots.length > 1) {
      anchoredSlotSpans.push({
        from: Math.min(...memberSlots),
        to: Math.max(...memberSlots)
      })
    }
  }

  // Свободные кластеры (нет активных запросов): свободные промежутки,
  // при тесноте — внешний резервный круг. Линий у них нет, пересекать нечего.
  const floating = groups.filter((group) => !agentsByGroup.has(group.id))
  const floatingSlotCount = Math.max(8, slotCount)
  let cursor = 0
  let overflow = 0
  for (const group of floating) {
    const blobRadius = clusterRadius(group)
    const freeOrbit = Math.max(PULSE_CLUSTER_RING_RADIUS, PULSE_AGENT_RING_RADIUS + blobRadius + 50)
    let placed = false
    for (let attempt = 0; attempt < floatingSlotCount; attempt += 1) {
      const slot = (cursor + attempt) % floatingSlotCount
      const angle = -Math.PI / 2 + slot * (2 * Math.PI / floatingSlotCount)
      const agentSlot = ((angle - agentStartAngle) / slotStep + slotCount) % slotCount
      const onArc = anchoredSlotSpans.some(
        (span) => agentSlot >= span.from && agentSlot <= span.to && span.to - span.from >= 2
      )
      if (onArc) continue
      if (orbitSpotCrowded(placedOrbits, angle, freeOrbit, blobRadius)) continue
      placedOrbits.push({ angle, radius: freeOrbit, blobRadius })
      clusters.push(toClusterNode(group, angle, freeOrbit, []))
      cursor = slot + 1
      placed = true
      break
    }
    if (!placed) {
      const angle =
        -Math.PI / 2 + ((overflow + 0.5) * Math.PI * 2) / Math.max(1, floating.length)
      let orbitRadius = Math.max(freeOrbit, PULSE_OVERFLOW_RING_RADIUS + (overflow % 2) * 80)
      for (let attempt = 0; attempt < 6; attempt += 1) {
        if (!orbitSpotCrowded(placedOrbits, angle, orbitRadius, blobRadius)) break
        orbitRadius += PULSE_CLUSTER_RING_STEP
      }
      placedOrbits.push({ angle, radius: orbitRadius, blobRadius })
      clusters.push(toClusterNode(group, angle, orbitRadius, []))
      overflow += 1
    }
  }

  return {
    city,
    centerX: 0,
    centerY: 0,
    queenRadius: PULSE_QUEEN_RADIUS,
    agents,
    clusters
  }
}

/**
 * Занято ли место на орбите: расстояние между центрами кластеров меньше
 * суммы радиусов с запасом. Проверяется против всех уже размещённых
 * кластеров, на любой орбите — наложения кругов невозможны.
 */
function orbitSpotCrowded(
  placedOrbits: readonly { angle: number; radius: number; blobRadius: number }[],
  angle: number,
  radius: number,
  blobRadius: number
): boolean {
  const nx = Math.cos(angle) * radius
  const ny = Math.sin(angle) * radius
  return placedOrbits.some((existing) => {
    const ex = Math.cos(existing.angle) * existing.radius
    const ey = Math.sin(existing.angle) * existing.radius
    return Math.hypot(nx - ex, ny - ey) < existing.blobRadius + blobRadius + 30
  })
}

/** Внешний радиус города-песочницы (с учётом агентов и кластеров). */
function cityOuterRadius(layout: PulseCityLayout): number {
  let maxR = PULSE_AGENT_RING_RADIUS + 40
  for (const agent of layout.agents) {
    maxR = Math.max(maxR, Math.hypot(agent.x - layout.centerX, agent.y - layout.centerY) + 40)
  }
  for (const cluster of layout.clusters) {
    maxR = Math.max(
      maxR,
      Math.hypot(cluster.x - layout.centerX, cluster.y - layout.centerY) + cluster.radius
    )
  }
  return maxR
}

/** Сдвигает все координаты города-песочницы на `(offsetX, offsetY)`. */
function shiftCityLayout(
  layout: PulseCityLayout,
  offsetX: number,
  offsetY: number
): PulseCityLayout {
  if (offsetX === 0 && offsetY === 0) return layout
  return {
    ...layout,
    centerX: layout.centerX + offsetX,
    centerY: layout.centerY + offsetY,
    agents: layout.agents.map((agent) => ({
      ...agent,
      x: agent.x + offsetX,
      y: agent.y + offsetY
    })),
    clusters: layout.clusters.map((cluster) => ({
      ...cluster,
      x: cluster.x + offsetX,
      y: cluster.y + offsetY
    }))
  }
}

/**
 * Полная раскладка сцены: каждый проект — независимая песочница
 * со своей Королевой, агентами и кластерами, без связей между проектами.
 */
export function buildPulseLayout(world: HoneycombWorldState, activeAgentsOnly = false, spreadAgents = false, cityBlocks = false): PulseLayout {
  if (world.cities.length === 0) {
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
        clusters: []
      },
      secondary: []
    }
  }

  const orderedCities = [...world.cities].sort((a, b) => {
    if (a.id === world.primaryCityId) return -1
    if (b.id === world.primaryCityId) return 1
    return 0
  })

  const localLayouts = orderedCities.map((city) => buildPrimaryPulseLayout(city, world, activeAgentsOnly, spreadAgents, cityBlocks))
  if (localLayouts.length === 1) {
    return {
      primary: localLayouts[0]!,
      secondary: []
    }
  }

  const maxOuter = localLayouts.reduce((acc, item) => Math.max(acc, cityOuterRadius(item)), 420)
  const minDist = maxOuter * 2 + 160
  const extCount = localLayouts.length - 1
  const ringDist =
    extCount >= 2 ? minDist / (2 * Math.sin(Math.PI / extCount)) : minDist
  const orbitDist = Math.max(minDist, ringDist)

  const placed = localLayouts.map((layout, index) => {
    if (index === 0) return layout
    const angle = -Math.PI / 2 + ((index - 1) * Math.PI * 2) / extCount
    return shiftCityLayout(layout, Math.cos(angle) * orbitDist, Math.sin(angle) * orbitDist)
  })

  return {
    primary: placed[0]!,
    secondary: placed.slice(1)
  }
}

/** Модуль кластера, к которому относится файловая поездка (для линии «агент → кластер»). */
export function resolveDispatchCluster(
  layout: PulseCityLayout,
  dispatch: HoneycombPulseDispatch
): PulseClusterNode | null {
  if (layout.city.id !== dispatch.cityId) return null
  const module = resolveDispatchModule(layout.city, dispatch)
  if (!module) return null
  return layout.clusters.find((cluster) => cluster.modules.some((entry) => entry.id === module.id)) ?? null
}

/**
 * Конкретный модуль кластера, в который идёт файловая поездка:
 * по id модуля или по пути файла. null — если модуль определить не удалось
 * (линия тогда ведёт к центру кластера).
 */
export function dispatchTargetModule(
  cluster: PulseClusterNode,
  dispatch: HoneycombPulseDispatch
): HoneycombModuleNode | null {
  return resolveDispatchModule(cluster, dispatch)
}
