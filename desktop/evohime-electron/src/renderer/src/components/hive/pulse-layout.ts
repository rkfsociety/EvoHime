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
  HoneycombVehicleDispatch,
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
  /** Плавающий угол: кластер мигрирует при смене активных агентов. */
  angle: number
  x: number
  y: number
  radius: number
  /** Радиус орбиты кластера (по ней идут дуги линий «агент → кластер»). */
  orbitRadius: number
  /** Агенты, которые в данный момент читают этот кластер. */
  accessAgentIds: readonly string[]
  /**
   * Поворот кольца модулей внутри кластера: целевые модули разворачиваются
   * навстречу своим агентам, чтобы прямые линии входили без задевания соседей.
   */
  moduleRotation: number
}

export interface PulseCityLayout {
  readonly city: HoneycombCity
  readonly centerX: number
  readonly centerY: number
  readonly queenRadius: number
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
  readonly modules: readonly HoneycombModuleNode[]
}

/**
 * Группирует модули города в кластеры по рёбрам зависимостей:
 * связная компонента графа модулей = один кластер. Одиночные модули
 * образуют собственные кластеры.
 */
/** Максимальное число модулей в одном кластере: крупные компоненты дробятся. */
const MAX_CLUSTER_MODULES = 6

/** Радиус кружка модуля внутри кластера. */
export const PULSE_MODULE_RADIUS = 12

/** Базовый поворот кольца модулей кластера без активных агентов. */
const DEFAULT_MODULE_ROTATION = Math.PI / 6

/**
 * Локальное смещение модуля внутри кластера: кружки расположены по кругу от
 * центра кластера с поворотом `moduleRotation`. Единственный источник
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
  const angle =
    (moduleIndex / Math.max(1, cluster.modules.length)) * Math.PI * 2 +
    (cluster.moduleRotation ?? DEFAULT_MODULE_ROTATION)
  const distance = cluster.radius * 0.52
  return { x: Math.cos(angle) * distance, y: Math.sin(angle) * distance }
}

/**
 * Поворот кольца модулей, разворачивающий целевые модули навстречу агентам.
 * Для каждого доступа желаемый угол модуля — направление от центра кластера
 * на его агента; выбирается один поворот, минимизирующий суммарное угловое
 * отклонение (круговое среднее).
 */
export function chooseModuleRotation(
  moduleCount: number,
  accesses: readonly { readonly moduleIndex: number; readonly desiredAngle: number }[]
): number {
  if (moduleCount === 0 || accesses.length === 0) return DEFAULT_MODULE_ROTATION
  let sumSin = 0
  let sumCos = 0
  for (const access of accesses) {
    const baseAngle = (access.moduleIndex / moduleCount) * Math.PI * 2
    const diff = access.desiredAngle - baseAngle
    sumSin += Math.sin(diff)
    sumCos += Math.cos(diff)
  }
  const mean = Math.atan2(sumSin, sumCos)
  // Возвращаем среднее, но без потери базового сдвига: базовый угол модуля
  // уже учтён в формуле выше, поэтому прибавлять DEFAULT не нужно — среднее
  // само является искомым поворотом кольца.
  return Number.isFinite(mean) ? mean : DEFAULT_MODULE_ROTATION
}

/**
 * Группирует модули города в кластеры по рёбрам зависимостей. Связная
 * компонента — это модули, зависимые друг от друга (в том числе через
 * цепочки); крупная компонента дробится на кластеры не больше
 * `MAX_CLUSTER_MODULES` модулей в порядке близости по графу, чтобы сцена
 * показывала несколько читаемых кластеров, а не один гигантский.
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
    // Порядок обхода BFS — это близость по графу зависимостей: зависимые
    // модули остаются в одном куске. Дробим крупные компоненты.
    for (let offset = 0; offset < component.length; offset += MAX_CLUSTER_MODULES) {
      const chunk = component.slice(offset, offset + MAX_CLUSTER_MODULES)
      const chunkIndex = offset / MAX_CLUSTER_MODULES
      const suffix = component.length > MAX_CLUSTER_MODULES ? `:${chunkIndex + 1}` : ''
      groups.push({
        id: `${city.id}:cluster:${chunk[0]?.id ?? 'empty'}${suffix}`,
        cityId: city.id,
        modules: chunk
      })
    }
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
  city: HoneycombCity,
  dispatch: HoneycombVehicleDispatch
): HoneycombModuleNode | null {
  const modulesById = new Map(city.modules.map((m) => [m.id, m] as const))
  if (dispatch.filePath !== undefined) {
    for (const module of city.modules) {
      if (module.fileHouses?.includes(dispatch.filePath)) return module
    }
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

function fileDispatchesOf(world: HoneycombWorldState): readonly HoneycombVehicleDispatch[] {
  return world.activeDispatches.filter((d) => d.cargo === 'file_access')
}

/**
 * Раскладка первичного города: агенты группируются по кластерам, к которым
 * у них активные файловые поездки; кластеры — в промежутках посередине
 * дуги своей группы. Гарантирует непересечение линий (см. шапку файла).
 */
export function buildPrimaryPulseLayout(city: HoneycombCity, world: HoneycombWorldState): PulseCityLayout {
  const flatAgents = city.sectors.flatMap((sector) =>
    sector.agents.map((agent) => ({ agent, sectorLabel: sector.label }))
  )

  const groups = groupModulesIntoClusters(city)
  const groupById = new Map(groups.map((g) => [g.id, g] as const))

  // Кому какой кластер сейчас нужен (и какой модуль в нём целевой).
  const accessByAgent = new Map<string, string>()
  const agentsByGroup = new Map<string, string[]>()
  const moduleIndexByAgent = new Map<string, number>()
  for (const dispatch of fileDispatchesOf(world)) {
    if (dispatch.cityId !== city.id) continue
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

  // Углы: равномерные слоты по числу агентов (минимум 8 слотов).
  const agentById = new Map(flatAgents.map(({ agent }) => [agent.id, agent] as const))
  const sectorLabelById = new Map(flatAgents.map(({ agent, sectorLabel }) => [agent.id, sectorLabel] as const))
  const slotCount = Math.max(8, orderedAgentIds.length)
  const slotStep = (Math.PI * 2) / slotCount
  const angleById = new Map<string, number>()
  orderedAgentIds.forEach((agentId, index) => {
    angleById.set(agentId, -Math.PI / 2 + index * slotStep)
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
      (id) => Math.round(((angleById.get(id) ?? 0) + Math.PI / 2) / slotStep)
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
  let cursor = 0
  let overflow = 0
  for (const group of floating) {
    const blobRadius = clusterRadius(group)
    let placed = false
    for (let attempt = 0; attempt < slotCount; attempt += 1) {
      const slot = (cursor + attempt) % slotCount
      const angle = -Math.PI / 2 + slot * slotStep
      const onArc = anchoredSlotSpans.some(
        (span) => slot >= span.from && slot <= span.to && span.to - span.from >= 2
      )
      if (onArc) continue
      if (orbitSpotCrowded(placedOrbits, angle, PULSE_CLUSTER_RING_RADIUS, blobRadius)) continue
      placedOrbits.push({ angle, radius: PULSE_CLUSTER_RING_RADIUS, blobRadius })
      clusters.push(toClusterNode(group, angle, PULSE_CLUSTER_RING_RADIUS, []))
      cursor = slot + 1
      placed = true
      break
    }
    if (!placed) {
      const angle =
        -Math.PI / 2 + ((overflow + 0.5) * Math.PI * 2) / Math.max(1, floating.length)
      let orbitRadius = PULSE_OVERFLOW_RING_RADIUS + (overflow % 2) * 80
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

/** Вторичные города-проекты: кольцо кластеров вокруг собственного хаба. */
function buildSecondaryLayout(city: HoneycombCity, centerX: number, centerY: number): PulseCityLayout {
  const groups = groupModulesIntoClusters(city)
  const { ringRadius } = secondaryRingRadius(city)
  const clusters = groups.map((group, index) => {
    const angle = -Math.PI / 2 + (index * Math.PI * 2) / Math.max(1, groups.length)
    const node = toClusterNode(group, angle, ringRadius, [])
    // Координаты кластеров — абсолютные, как у первичного города:
    // без смещения сателлитные кластеры спавнились внутри первичного.
    return { ...node, x: centerX + node.x, y: centerY + node.y }
  })
  return {
    city,
    centerX,
    centerY,
    queenRadius: PULSE_QUEEN_RADIUS * 0.7,
    agents: [],
    clusters
  }
}

/**
 * Радиус кольца кластеров вторичного города: круги кластеров не слипаются
 * между собой (хорда между соседями не меньше суммы радиусов с запасом)
 * и не налезают на хаб города. `outer` — внешний радиус города-сателлита.
 */
function secondaryRingRadius(city: HoneycombCity): { ringRadius: number; outer: number } {
  const groups = groupModulesIntoClusters(city)
  const maxBlob = groups.reduce((acc, group) => Math.max(acc, clusterRadius(group)), 0)
  const hubRadius = PULSE_QUEEN_RADIUS * 0.7
  const count = Math.max(1, groups.length)
  const chordNeed = count > 1 ? (maxBlob + 30) / Math.sin(Math.PI / count) : 0
  const ringRadius = Math.max(
    PULSE_CLUSTER_RING_RADIUS * 0.8,
    hubRadius + maxBlob + 50,
    chordNeed
  )
  return { ringRadius, outer: ringRadius + maxBlob }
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
        clusters: []
      },
      secondary: []
    }
  }

  const primaryLayout = buildPrimaryPulseLayout(primary, world)

  // Города-сателлиты: радиус каждого подбирается так, чтобы город не
  // пересекал кластеры первичного города; затем города разводятся между
  // собой. Круги городов и кластеров нигде не накладываются.
  const secondaryCities = world.cities.filter((city) => city.id !== primary.id)
  const secondary = secondaryCities.map((city, index) => {
    const angle =
      (-Math.PI / 2 + (index * Math.PI * 2) / Math.max(1, secondaryCities.length)) %
      (Math.PI * 2)
    const { outer } = secondaryRingRadius(city)
    let radius = PULSE_OVERFLOW_RING_RADIUS + 260 + (city.modules.length > 4 ? 140 : 0)
    for (const cluster of primaryLayout.clusters) {
      const projection = Math.cos(angle) * cluster.x + Math.sin(angle) * cluster.y
      const centerSq = cluster.x * cluster.x + cluster.y * cluster.y
      const clearance = outer + cluster.radius + 40
      const need =
        projection +
        Math.sqrt(Math.max(0, clearance * clearance - centerSq + projection * projection))
      radius = Math.max(radius, need)
    }
    return { city, angle, radius, outer }
  })
  for (let pass = 0; pass < 8; pass += 1) {
    let moved = false
    for (let i = 0; i < secondary.length; i += 1) {
      for (let j = i + 1; j < secondary.length; j += 1) {
        const a = secondary[i]!
        const b = secondary[j]!
        const dist = Math.hypot(
          Math.cos(a.angle) * a.radius - Math.cos(b.angle) * b.radius,
          Math.sin(a.angle) * a.radius - Math.sin(b.angle) * b.radius
        )
        const need = a.outer + b.outer + 60
        if (dist >= need) continue
        const push = (need - dist) / 2 + 10
        a.radius += push
        b.radius += push
        moved = true
      }
    }
    if (!moved) break
  }

  return {
    primary: primaryLayout,
    secondary: secondary.map(({ city, angle, radius }) =>
      buildSecondaryLayout(city, Math.cos(angle) * radius, Math.sin(angle) * radius)
    )
  }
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

/**
 * Конкретный модуль кластера, в который идёт файловая поездка:
 * по id модуля или по пути файла. null — если модуль определить не удалось
 * (линия тогда ведёт к центру кластера).
 */
export function dispatchTargetModule(
  cluster: PulseClusterNode,
  dispatch: HoneycombVehicleDispatch
): HoneycombModuleNode | null {
  const direct = cluster.modules.find((module) => module.id === dispatch.toNodeId)
  if (direct) return direct
  if (dispatch.filePath !== undefined) {
    const normalizedFile = dispatch.filePath.replace(/\\/g, '/')
    for (const module of cluster.modules) {
      if (module.fileHouses?.includes(dispatch.filePath)) return module
      const normalizedRoot = module.relativePath.replace(/\\/g, '/')
      if (normalizedFile.startsWith(`${normalizedRoot}/`)) return module
    }
  }
  return null
}
