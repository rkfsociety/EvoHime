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
import { planetLabelGeometry, PLANET_MAX_RADIUS } from './pulse-label-layout'

export const PULSE_QUEEN_RADIUS = 30
export const PULSE_AGENT_RING_RADIUS = 190
export const PULSE_CLUSTER_RING_RADIUS = 380
export const PULSE_CLUSTER_RING_STEP = 110
export const PULSE_OVERFLOW_RING_RADIUS = 640

export const ROLE_COLORS: Record<string, string> = {
  executor: '#38bdf8',
  analyst: '#a78bfa',
  strategist: '#fbbf24',
  researcher: '#42cdb4',
  decision_coordinator: '#f472b6',
  // Live Hive roles are not the legacy visualization's role aliases.
  architect: '#a3e635',
  implementer: '#2dd4bf',
  reviewer: '#c084fc',
  tester: '#fb923c',
  releaser: '#60a5fa'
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
  /** Geometry of the real module cells; the same coordinates are used for routing and hit tests. */
  readonly modulePattern?: 'honeycomb' | 'orbital'
}

/** Stable decorative station orbit derived from one actual role. */
export interface PulseAgentOrbit {
  readonly role: string
  /** Radius in normalized ellipse coordinates, not screen pixels. */
  readonly radius: number
}

export interface PulseCityLayout {
  readonly city: HoneycombCity
  readonly centerX: number
  readonly centerY: number
  readonly queenRadius: number
  /** Stable radial constellation used by the dashboard instead of the legacy layout. */
  readonly cityBlocks?: boolean
  /** Ellipse projection preserves non-overlap when the module ring turns. */
  readonly orbitStretch?: { readonly x: number; readonly y: number }
  /** Present only in the cosmic layout; no rings for absent roles. */
  readonly agentOrbits?: readonly PulseAgentOrbit[]
  /** Minimum normalized planet clearance retained for the current project view. */
  readonly planetAgentEnvelope?: number
  /** Phase-independent planet radius cap from the initial packing, before extending orbit clearance. */
  readonly planetSafeRadius?: number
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
    readonly modulePattern?: 'honeycomb' | 'orbital'
  },
  moduleIndex: number
): { x: number; y: number } {
  const moduleCount = Math.max(1, cluster.modules.length)
  const { x, y } = cluster.modulePattern === 'orbital'
    ? orbitalModulePosition(cluster.radius, moduleIndex, moduleCount)
    : cluster.modulePattern === 'honeycomb'
      ? honeycombModulePosition(moduleIndex)
      : moduleGridPosition(moduleCount, moduleIndex)
  const angle = cluster.moduleRotation ?? DEFAULT_MODULE_ROTATION
  return {
    x: x * Math.cos(angle) - y * Math.sin(angle),
    y: x * Math.sin(angle) + y * Math.cos(angle)
  }
}

/** The central planet is surrounded by actual modules, laid out on local moon orbits. */
export function orbitalModulePosition(radius: number, index: number, count: number): { x: number; y: number } {
  const maxRadius = Math.max(1, radius - PULSE_MODULE_RADIUS - 4)
  let orbit = Math.min(maxRadius, Math.max(radius * 0.48 + 20, 32))
  let remaining = Math.max(1, count)
  let slot = Math.max(0, index)
  let ring = 0
  while (orbit < maxRadius) {
    const capacity = Math.max(1, Math.floor(Math.PI / Math.asin(Math.min(1, 17 / orbit))))
    const slots = Math.min(remaining, capacity)
    if (slot < slots) {
      const angle = -Math.PI / 2 + (slot + ring * .5) * 2 * Math.PI / slots
      return { x: orbit * Math.cos(angle), y: orbit * Math.sin(angle) }
    }
    remaining -= slots
    slot -= slots
    orbit = Math.min(maxRadius, orbit + 34)
    ring += 1
  }
  const angle = -Math.PI / 2 + (slot + ring * .5) * 2 * Math.PI / Math.max(1, remaining)
  return { x: orbit * Math.cos(angle), y: orbit * Math.sin(angle) }
}
/** Радиус видимого тела: даже внутренние спутники должны оставаться снаружи. */
export function cosmicPlanetRadius(cluster: PulseClusterNode): number {
  const moon = clusterModuleOffset(cluster, 0)
  const firstOrbit = cluster.modules.length ? Math.hypot(moon.x, moon.y) : cluster.radius
  return Math.max(12, Math.min(cluster.radius * .60, firstOrbit - PULSE_MODULE_RADIUS - 5))
}

/** The displayed radius is fixed by the full label and satellite geometry. */
export function cosmicDisplayPlanetRadius(cluster: PulseClusterNode): number {
  return Math.min(PLANET_MAX_RADIUS, Math.max(cosmicPlanetRadius(cluster), planetLabelGeometry(cluster.label).radius))
}

/** Максимальный безопасный мировой радиус планеты для данного города.
 * Считается в нерастянутых круговых координатах орбиты и масштабируется на min(sx, sy),
 * поэтому абсолютно НЕ зависит от фазы вращения (планеты не меняют размер туда-сюда)
 * и гарантирует зазор между соседями и звездой в любой точке эллипса.
 * Планеты на одной полосе сохраняют общий угловой ход; разные полосы могут
 * встретиться по фазе, поэтому для них учитывается именно разница радиусов.
 */
export function pulseCitySafePlanetRadius(
  city: {
    readonly planetSafeRadius?: number
    readonly centerX: number
    readonly centerY: number
    readonly orbitStretch?: { readonly x: number; readonly y: number } | undefined
    readonly clusters: readonly { readonly id: string; readonly x: number; readonly y: number }[]
  }
): number {
  const pts = city.clusters
  if (pts.length === 0) return Number.POSITIVE_INFINITY
  const sx = city.orbitStretch?.x ?? 1
  const sy = city.orbitStretch?.y ?? 1
  const minScale = Math.min(sx, sy)
  const unstretched = pts.map(p => ({
    x: (p.x - city.centerX) / sx,
    y: (p.y - city.centerY) / sy
  }))
  const radii = unstretched.map(point => Math.hypot(point.x, point.y))
  let minPair = Number.POSITIVE_INFINITY
  for (let i = 0; i < unstretched.length; i += 1) {
    for (let j = i + 1; j < unstretched.length; j += 1) {
      const radialGap = Math.abs(radii[i]! - radii[j]!)
      // Same-radius planets keep their initial angular separation because
      // their orbital rates match. Different lanes can align, so their
      // guaranteed minimum is the radial gap, regardless of current phase.
      const normalizedGap = radialGap < 1e-5
        ? Math.hypot(unstretched[i]!.x - unstretched[j]!.x, unstretched[i]!.y - unstretched[j]!.y)
        : radialGap
      const d = normalizedGap * minScale
      if (d < minPair) minPair = d
    }
  }
  let minSun = Number.POSITIVE_INFINITY
  for (const p of unstretched) {
    const d = Math.hypot(p.x, p.y) * minScale
    if (d < minSun) minSun = d
  }
  // Leave room for the planet's outer bevel/halo and its fixed sector label.
  // Their conservative bound is 1.52 platform radii plus a small edge.
  const byPair = Number.isFinite(minPair) ? minPair * 0.30 : Number.POSITIVE_INFINITY
  const bySun = Number.isFinite(minSun) ? minSun * 0.42 : Number.POSITIVE_INFINITY
  return Math.max(22, Math.min(byPair, bySun, city.planetSafeRadius ?? Number.POSITIVE_INFINITY))
}

/** Shared conservative painter extent for the platform halo and displaced moons. */
export function cosmicClusterClearanceExtent(cluster: PulseClusterNode, platformRadius: number): number {
  const outerPlanet = platformRadius * 1.52 // Reserve the largest possible current-access halo without camera jumps.
  // Use the painter's real orbital offsets and its outward displacement when
  // the planet grows. Include the moon body and its active-file beacon.
  const radii = cluster.modules.map((_, index) => {
    const offset = clusterModuleOffset({ ...cluster, modulePattern: 'orbital' }, index)
    return Math.hypot(offset.x, offset.y)
  })
  const closest = radii.length ? Math.min(...radii) : 0
  const push = closest > 0 ? Math.max(0, platformRadius * 1.04 + 18 - closest) : 0
  const outerMoon = radii.length ? Math.max(...radii) + Math.max(push + 24, 28) : 0
  return Math.max(cluster.radius + 24, outerPlanet + 4, outerMoon)
}

/** Real files use fixed local positions near their owning module moon. */
export function fileSatelliteOffset(cluster: PulseClusterNode, moduleIndex: number, path: string): { x: number; y: number } {
  const moon = clusterModuleOffset(cluster, moduleIndex)
  let hash = 2166136261
  for (const char of path) hash = Math.imul(hash ^ char.charCodeAt(0), 16777619) >>> 0
  const radial = Math.atan2(moon.y, moon.x)
  const angle = radial + ((hash % 257) / 256 - 0.5) * Math.PI
  return { x: moon.x + Math.cos(angle) * 19, y: moon.y + Math.sin(angle) * 19 }
}
/** Deterministic axial spiral; existing module indices never move when a dispatch changes. */
function honeycombModulePosition(moduleIndex: number): { x: number; y: number } {
  if (moduleIndex <= 0) return { x: 0, y: 0 }
  let ring = 1
  let offset = moduleIndex - 1
  while (offset >= ring * 6) {
    offset -= ring * 6
    ring += 1
  }
  const directions = [[1, 0], [1, -1], [0, -1], [-1, 0], [-1, 1], [0, 1]] as const
  let q = -ring
  let r = ring
  const side = Math.floor(offset / ring)
  for (let i = 0; i < side; i += 1) {
    q += directions[i]![0] * ring
    r += directions[i]![1] * ring
  }
  const step = offset % ring
  q += directions[side]![0] * step
  r += directions[side]![1] * step
  const spacing = 32
  return { x: spacing * (q + r / 2), y: spacing * Math.sqrt(3) / 2 * r }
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
export function groupModulesIntoClusters(city: HoneycombCity, stableModuleOrder = false): readonly ClusterGroup[] {
  const groups = new Map<
    string,
    { readonly label: string; readonly accentHue: number; readonly modules: HoneycombModuleNode[] }
  >()
  // Stable satellite slots are specific to the cosmic renderer. The relay
  // planner's original module order is part of its non-crossing geometry.
  const modules = stableModuleOrder
    ? [...city.modules].sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
    : city.modules
  for (const module of modules) {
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
const AGENT_ROLE_ORDER = ['decision_coordinator', 'strategist', 'analyst', 'researcher', 'executor'] as const
const COSMIC_AGENT_HOME_RADIUS = 138
const COSMIC_STATION_CLEARANCE = 72

/** Canonical actual role; unknown roles remain distinct rather than becoming executors. */
export function agentOrbitRole(role: string): string {
  return role.trim().toLowerCase() || 'unknown'
}

function roleOrder(a: string, b: string): number {
  const rank = (role: string): number => {
    const index = (AGENT_ROLE_ORDER as readonly string[]).indexOf(role)
    return index < 0 ? AGENT_ROLE_ORDER.length : index
  }
  return rank(a) - rank(b) || (a < b ? -1 : a > b ? 1 : 0)
}

/** Fixed angular phase by role; adding another role does not change it. */
function roleStartAngle(role: string): number {
  let hash = 2166136261
  for (let i = 0; i < role.length; i++) hash = Math.imul(hash ^ role.charCodeAt(i), 16777619) >>> 0
  return -Math.PI / 2 + (hash / 4294967296) * Math.PI * 2
}

function cosmicAgentRingRadius(outerRadius: number, count: number): number {
  const chordRadius = count > 1 ? COSMIC_STATION_CLEARANCE / (2 * Math.sin(Math.PI / count)) : 0
  return Math.max(COSMIC_AGENT_HOME_RADIUS, outerRadius + COSMIC_STATION_CLEARANCE, chordRadius)
}

/** The true retained agents reserve clearance even when hidden by the active
 * view. No extra agents or empty role orbits are rendered. */
function retainedCosmicAgentEnvelope(city: HoneycombCity, firstOrbit = COSMIC_AGENT_HOME_RADIUS): number {
  const counts = new Map<string, number>()
  for (const sector of city.sectors) for (const agent of sector.agents) {
    const role = agentOrbitRole(agent.role)
    counts.set(role, (counts.get(role) ?? 0) + 1)
  }
  let outer = firstOrbit - COSMIC_STATION_CLEARANCE
  for (const role of [...counts.keys()].sort(roleOrder)) outer = cosmicAgentRingRadius(outer, counts.get(role)!)
  return Math.max(firstOrbit, outer)
}

/** Compact concentric stations. Distances are guaranteed in normalized
 * coordinates; ellipse stretching only increases them. The visible agents
 * determine how many rings actually exist, not the total number of roles.
 */
export function buildCosmicAgentOrbits(
  agents: readonly PulseAgentNode[], stretchX: number, stretchY: number,
  firstOrbit = COSMIC_AGENT_HOME_RADIUS
): { readonly homes: readonly PulseAgentNode[]; readonly orbits: readonly PulseAgentOrbit[]; readonly outerRadius: number } {
  const byRole = new Map<string, PulseAgentNode[]>()
  for (const agent of agents) {
    const role = agentOrbitRole(agent.role)
    const group = byRole.get(role) ?? []
    group.push(agent)
    byRole.set(role, group)
  }
  const orbits: PulseAgentOrbit[] = []
  const byId = new Map<string, PulseAgentNode>()
  let outerRadius = firstOrbit - COSMIC_STATION_CLEARANCE
  for (const role of [...byRole.keys()].sort(roleOrder)) {
    const group = byRole.get(role)!.sort((a, b) => a.id < b.id ? -1 : a.id > b.id ? 1 : 0)
    // Chord length between adjacent stations is at least the station obstacle
    // diameters plus a docking gap. Separate rings have the same radial gap.
    const radius = cosmicAgentRingRadius(outerRadius, group.length)
    orbits.push({ role, radius })
    const start = roleStartAngle(role), step = Math.PI * 2 / group.length
    group.forEach((agent, index) => {
      const slot = start + step * index
      const x = Math.cos(slot) * radius * stretchX
      const y = Math.sin(slot) * radius * stretchY
      byId.set(agent.id, { ...agent, x, y, angle: Math.atan2(y, x) })
    })
    outerRadius = radius
  }
  return { homes: agents.map(agent => byId.get(agent.id)!), orbits,
    outerRadius: Math.max(firstOrbit, outerRadius) }
}

export function buildPrimaryPulseLayout(
  city: HoneycombCity,
  world: HoneycombWorldState,
  activeAgentsOnly = false,
  spreadAgents = false,
  cityBlocks = false,
  viewportAspect = 1,
  cosmicOrbits = false,
  minimumPlanetAgentEnvelope = 0
): PulseCityLayout {
  const flatAgents = city.sectors.flatMap((sector) =>
    sector.agents.filter((agent) => !activeAgentsOnly || agent.busy).map((agent) => ({ agent, sectorLabel: sector.label }))
  )

  const groups = groupModulesIntoClusters(city, cityBlocks && cosmicOrbits)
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
    // Stable constellation: the same agent homes and project districts survive
    // file dispatch changes. Card area is determined by the actual module grid,
    // not by a file count that can create a huge empty rectangle.
    const stableAgents = [...agents].sort((a, b) =>
      (naturalOrder.get(a.id) ?? 0) - (naturalOrder.get(b.id) ?? 0))
    const homeRadius = Math.max(120, stableAgents.length * 11)
    // Stretch only the long dimension; distances never shrink and modules
    // retain their actual honeycomb cell spacing. No dispatch can change the aspect.
    const aspect = Number.isFinite(viewportAspect) ? Math.max(0.45, Math.min(2.4, viewportAspect)) : 1
    const stretchX = Math.max(1, aspect ** 0.82)
    const stretchY = Math.max(1, (1 / aspect) ** 0.82)
    const homeStep = 2 * Math.PI / Math.max(1, stableAgents.length)
    const homeStart = stableAgents.length === 2 ? 0 : -Math.PI / 2
    const sortedGroups = [...groups].sort((a, b) => a.id.localeCompare(b.id))
    const blockRadius = (group: ClusterGroup): number => {
      let halfGrid = 49
      for (let index = 0; index < group.modules.length; index += 1) {
        const { x, y } = honeycombModulePosition(index)
        halfGrid = Math.max(halfGrid, Math.max(Math.abs(x), Math.abs(y)) + PULSE_MODULE_RADIUS + 14)
      }
      return Math.SQRT2 * halfGrid
    }
    // Determine stable world geometry before placing stations. The sun
    // must remain clear of the innermost station ring even for a long name.
    const planetSafeRadius = cosmicOrbits
      ? Math.max(22, ...sortedGroups.map(group => cosmicDisplayPlanetRadius({
        ...toClusterNode(group, 0, 0, [], 0), radius: blockRadius(group), modulePattern: 'honeycomb'
      })))
      : undefined
    const queenRadius = planetSafeRadius === undefined || !sortedGroups.length
      ? PULSE_QUEEN_RADIUS * 1.25
      : Math.min(280, Math.max(PULSE_QUEEN_RADIUS * 1.25, Math.ceil(planetSafeRadius * 1.12 / 8) * 8))
    const firstOrbit = Math.max(COSMIC_AGENT_HOME_RADIUS,
      city.hasQueenCitadel ? queenRadius + 9 + COSMIC_STATION_CLEARANCE : 0)
    const cosmicHomes = cosmicOrbits ? buildCosmicAgentOrbits(stableAgents, stretchX, stretchY, firstOrbit) : null
    const homes = cosmicHomes?.homes ?? stableAgents.map((agent, index) => {
      const slot = homeStart + index * homeStep
      const x = Math.cos(slot) * homeRadius * stretchX
      const y = Math.sin(slot) * homeRadius * stretchY
      return { ...agent, angle: Math.atan2(y, x), x, y }
    })
    const cityClusters: PulseClusterNode[] = []
    // Agent activity is ephemeral; expansion may be necessary for clearance,
    // but contraction must not move every planet when a worker finishes.
    const actualAgentEnvelope = cosmicHomes
      ? Math.max(cosmicHomes.outerRadius, retainedCosmicAgentEnvelope(city, firstOrbit)) : homeRadius
    const planetAgentEnvelope = Math.max(actualAgentEnvelope,
      Number.isFinite(minimumPlanetAgentEnvelope) ? Math.max(0, minimumPlanetAgentEnvelope) : 0)
    if (planetSafeRadius !== undefined && sortedGroups.length) {
      // Pack real clearances directly instead of inflating every ring by the
      // worst gap on a single pair. Compare a few deterministic ring counts.
      const planets = sortedGroups.map(group => {
        const cluster = {
          ...toClusterNode(group, 0, 0, agentsByGroup.get(group.id) ?? [], 0),
          radius: blockRadius(group), modulePattern: 'honeycomb' as const
        }
        return { cluster, extent: cosmicClusterClearanceExtent(cluster, cosmicDisplayPlanetRadius(cluster)) }
      })
      const minStretch = Math.min(stretchX, stretchY)
      const capGap = (planetSafeRadius + 1) / .30
      const gap = (a: number, b: number): number => Math.max(a + b + 12, capGap) / minStretch
      const centerClearance = Math.max(queenRadius + 9, planetAgentEnvelope)
      const minRingCount = Math.min(planets.length, planets.length > 8 || city.modules.length > 48 ? 2 : 1)
      const maxRingCount = Math.min(3, planets.length)
      let best: PulseClusterNode[] = []
      let bestOuter = Infinity
      for (let ringCount = minRingCount; ringCount <= maxRingCount; ringCount += 1) {
        const candidate: PulseClusterNode[] = []
        const completed: { radius: number; extent: number }[] = []
        let outer = 0
        const chunkSize = Math.ceil(planets.length / ringCount)
        for (let offset = 0, layer = 0; offset < planets.length; offset += chunkSize, layer += 1) {
          const chunk = planets.slice(offset, offset + chunkSize)
          const step = 2 * Math.PI / chunk.length
          const maxExtent = Math.max(...chunk.map(planet => planet.extent))
          let radius = Math.max(
            (centerClearance + maxExtent + 46) / minStretch,
            (planetSafeRadius + 1) / (.42 * minStretch)
          )
          for (const previous of completed) {
            radius = Math.max(radius, previous.radius + gap(previous.extent, maxExtent))
          }
          for (let i = 0; i < chunk.length; i += 1) {
            for (let j = i + 1; j < chunk.length; j += 1) {
              const chord = 2 * Math.sin((j - i) * step / 2)
              if (chord > 0) radius = Math.max(radius, gap(chunk[i]!.extent, chunk[j]!.extent) / chord)
            }
          }
          chunk.forEach(({ cluster }, index) => {
            const slot = -Math.PI / 2 + (index + (layer % 2) * .5) * step
            const x = Math.cos(slot) * radius * stretchX
            const y = Math.sin(slot) * radius * stretchY
            candidate.push({ ...cluster, x, y, angle: Math.atan2(y, x), orbitRadius: Math.hypot(x, y) })
          })
          completed.push({ radius, extent: maxExtent })
          outer = Math.max(outer, radius * Math.max(stretchX, stretchY) + maxExtent)
        }
        if (outer < bestOuter) {
          best = candidate
          bestOuter = outer
        }
      }
      cityClusters.push(...best)
    } else {
      let previousOuter = planetAgentEnvelope + 36
      let offset = 0
      let layer = 0
      while (offset < sortedGroups.length) {
        // Bounded ring sizes keep large workspaces legible without one enormous
        // circumference. The radius is derived from every pair of actual bounds.
        const chunkSize = Math.min(16, 8 + layer * 4)
        const chunk = sortedGroups.slice(offset, offset + chunkSize)
        const radii = chunk.map(blockRadius)
        const maxRadius = Math.max(...radii, 32)
        const step = Math.PI * 2 / chunk.length
        let ringRadius = previousOuter + maxRadius + 60
        for (let a = 0; a < radii.length; a += 1) {
          for (let b = a + 1; b < radii.length; b += 1) {
            const chord = 2 * Math.sin((b - a) * step / 2)
            if (chord > 0) ringRadius = Math.max(ringRadius, (radii[a]! + radii[b]! + 60) / chord)
          }
        }
        chunk.forEach((group, index) => {
          const angle = -Math.PI / 2 + (index + (layer % 2) * 0.5) * step
          const x = Math.cos(angle) * ringRadius * stretchX
          const y = Math.sin(angle) * ringRadius * stretchY
          cityClusters.push({
            ...toClusterNode(group, Math.atan2(y, x), Math.hypot(x, y), agentsByGroup.get(group.id) ?? [], 0),
            x, y, radius: radii[index]!, modulePattern: 'honeycomb'
          })
        })
        previousOuter = ringRadius + maxRadius
        offset += chunk.length
        layer += 1
      }
    }
    return { city, centerX: 0, centerY: 0, queenRadius, cityBlocks: true, orbitStretch: { x: stretchX, y: stretchY }, ...(cosmicHomes ? { agentOrbits: cosmicHomes.orbits } : {}), planetAgentEnvelope, ...(planetSafeRadius !== undefined ? { planetSafeRadius } : {}), agents: homes, clusters: cityClusters }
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
    const sx = layout.orbitStretch?.x ?? 1
    const sy = layout.orbitStretch?.y ?? 1
    const x = cluster.x - layout.centerX, y = cluster.y - layout.centerY
    const orbitBound = layout.planetSafeRadius !== undefined
      ? Math.hypot(x / sx, y / sy) * Math.max(sx, sy) + cosmicClusterClearanceExtent(cluster, Math.min(cosmicDisplayPlanetRadius(cluster), layout.planetSafeRadius))
      : Math.hypot(x, y) + cluster.radius
    maxR = Math.max(maxR, orbitBound)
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

/** Ease a station along its ellipse instead of taking a chord through the
 * inner rings when a role gains/loses members. Rendering and docking use
 * this same position; the existing flight collision guard stays authoritative.
 */
export function easeCosmicAgentPosition(
  current: { x: number; y: number }, target: { x: number; y: number },
  centerX: number, centerY: number, stretchX: number, stretchY: number, factor: number
): { x: number; y: number } {
  if (factor >= 1) return { x: target.x, y: target.y }
  const t = Math.max(0, Math.min(1, factor))
  const cx = (current.x - centerX) / stretchX, cy = (current.y - centerY) / stretchY
  const tx = (target.x - centerX) / stretchX, ty = (target.y - centerY) / stretchY
  const currentRadius = Math.hypot(cx, cy), targetRadius = Math.hypot(tx, ty)
  if (currentRadius < 1e-6 || targetRadius < 1e-6) {
    return { x: current.x + (target.x - current.x) * t, y: current.y + (target.y - current.y) * t }
  }
  const currentAngle = Math.atan2(cy, cx), targetAngle = Math.atan2(ty, tx)
  const delta = ((targetAngle - currentAngle + 3 * Math.PI) % (2 * Math.PI)) - Math.PI
  const angle = currentAngle + delta * t
  const radius = currentRadius + (targetRadius - currentRadius) * t
  return { x: centerX + radius * Math.cos(angle) * stretchX, y: centerY + radius * Math.sin(angle) * stretchY }
}

/**
 * Полная раскладка сцены: каждый проект — независимая песочница
 * со своей Королевой, агентами и кластерами, без связей между проектами.
 */
export function buildPulseLayout(
  world: HoneycombWorldState,
  activeAgentsOnly = false,
  spreadAgents = false,
  cityBlocks = false,
  viewportAspect = 1,
  cosmicOrbits = false,
  minimumPlanetAgentEnvelopes: ReadonlyMap<string, number> = new Map()
): PulseLayout {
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

  const localLayouts = orderedCities.map((city) => buildPrimaryPulseLayout(city, world, activeAgentsOnly, spreadAgents, cityBlocks, viewportAspect, cosmicOrbits, minimumPlanetAgentEnvelopes.get(city.id) ?? 0))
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

/** Retain only current cities' actual clearance floors; never keep old
 * project geometry or allocate phantom station nodes to fill empty rings. */
export function planetAgentEnvelopes(layout: PulseLayout): ReadonlyMap<string, number> {
  const values = new Map<string, number>()
  for (const city of [layout.primary, ...layout.secondary]) {
    const radius = city.planetAgentEnvelope
    if (radius !== undefined && Number.isFinite(radius) && radius > 0) values.set(city.city.id, radius)
  }
  return values
}

/** Camera fitting tracks the stable planet boundary rather than individual
 * stations' transient positions. With no planets, the real stations still
 * participate in fit whenever their outer ring changes. */
export function pulseOverviewFitKey(layout: PulseLayout): string {
  return JSON.stringify([layout.primary, ...layout.secondary].map(city => [
    city.city.id, city.centerX, city.centerY, city.queenRadius, city.planetAgentEnvelope, city.planetSafeRadius,
    city.orbitStretch?.x, city.orbitStretch?.y,
    city.clusters.map(cluster => [cluster.id, cluster.x, cluster.y, cluster.radius]),
    city.clusters.length === 0 ? city.agents.map(agent => [agent.id, agent.x, agent.y]) : []
  ]))
}

/** Rigid rotation in normalized orbit coordinates. Agent homes and module-cell
 * offsets stay fixed; no activity, module identity or task data changes. */
export function rotatePulseCity(layout: PulseCityLayout, phase: number): PulseCityLayout {
  if (!layout.cityBlocks || !layout.orbitStretch || !Number.isFinite(phase) || Math.abs(phase) < 1e-8) return layout
  const { x: stretchX, y: stretchY } = layout.orbitStretch
  const cos = Math.cos(phase)
  const sin = Math.sin(phase)
  return { ...layout, clusters: layout.clusters.map((cluster) => {
    const x = (cluster.x - layout.centerX) / stretchX
    const y = (cluster.y - layout.centerY) / stretchY
    const rx = (x * cos - y * sin) * stretchX
    const ry = (x * sin + y * cos) * stretchY
    return { ...cluster, x: layout.centerX + rx, y: layout.centerY + ry,
      angle: Math.atan2(ry, rx), orbitRadius: Math.hypot(rx, ry) }
  }) }
}

/** Внутренние и внешние планетные орбиты вращаются в одном направлении с разным периодом. */
export function rotateCosmicSectors(layout: PulseCityLayout, phase: number): PulseCityLayout {
  if (!layout.cityBlocks || !layout.orbitStretch || !Number.isFinite(phase) || Math.abs(phase) < 1e-8) return layout
  const { x: sx, y: sy } = layout.orbitStretch
  const radii = layout.clusters.map(cluster => Math.hypot((cluster.x - layout.centerX) / sx, (cluster.y - layout.centerY) / sy))
  const inner = Math.min(...radii, Infinity)
  return { ...layout, clusters: layout.clusters.map((cluster, index) => {
    const x = (cluster.x - layout.centerX) / sx, y = (cluster.y - layout.centerY) / sy
    const angular = phase * Math.pow(inner / Math.max(1, radii[index]!), .72)
    const c = Math.cos(angular), s = Math.sin(angular)
    const rx = (x * c - y * s) * sx, ry = (x * s + y * c) * sy
    return { ...cluster, x: layout.centerX + rx, y: layout.centerY + ry,
      angle: Math.atan2(ry, rx), orbitRadius: Math.hypot(rx, ry) }
  }) }
}
/** Агентские корабли движутся в собственном кольце; идентификаторы и задачи неизменны. */
export function rotatePulseAgents(layout: PulseCityLayout, phase: number): PulseCityLayout {
  if (!layout.cityBlocks || !layout.orbitStretch || !Number.isFinite(phase) || Math.abs(phase) < 1e-8) return layout
  const { x: sx, y: sy } = layout.orbitStretch
  const c = Math.cos(phase), s = Math.sin(phase)
  return { ...layout, agents: layout.agents.map(agent => {
    const x = (agent.x - layout.centerX) / sx, y = (agent.y - layout.centerY) / sy
    const rx = (x * c - y * s) * sx, ry = (x * s + y * c) * sy
    return { ...agent, x: layout.centerX + rx, y: layout.centerY + ry, angle: Math.atan2(ry, rx) }
  }) }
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
