/**
 * Движок пульсов — информация, визуально идущая по линиям сцены.
 *
 * Каждая активная операция Улья (dispatch) — это пульс, идущий по линии:
 * - задача: Королева → агент;
 * - ответ (`report`, `analysis`, `decision`): агент → Королева;
 * - файловый доступ: агент → кластер или Цитадель, затем обратно к агенту.
 *
 * Время одного прямого плеча задаёт PULSE_LEG_SECONDS. Live-маршрут повторяет
 * направление реального dispatch; файловый вызов содержит оба плеча, потому
 * что Core ждёт возвращения результата. При паузе пульсы замирают.
 */

import type { HoneycombPulseDispatch, HoneycombWorldState } from '@shared/hive-city-map'
import type { PulseCityLayout, PulseClusterNode } from './pulse-layout'
import { PULSE_MODULE_RADIUS, clusterModuleOffset, cosmicPlanetRadius, dispatchTargetModule, fileSatelliteOffset, resolveDispatchCluster, rotatePulseCity } from './pulse-layout'

/** Минимальная длительность одного плеча пульса, секунд. */
export const PULSE_LEG_SECONDS = 0.85

export type PulseLegKind = 'queen_to_agent' | 'agent_to_queen' | 'agent_to_cluster' | 'cluster_to_agent'

export interface PulseJourney {
  readonly dispatchId: string
  readonly agentId: string
  readonly role: string
  readonly pulseKind: string
  /** Полный путь направления «туда» (для отрисовки статичной линии). */
  path: { x: number; y: number }[]
  /** Индекс текущего плеча маршрута реального dispatch. */
  legIndex: number
  /** Прошедшее время текущего плеча, секунды. */
  legElapsedSec: number
  /** Плечи маршрута; обновляются при миграции кластера. */
  legs: {
    readonly kind: PulseLegKind
    readonly from: { x: number; y: number }
    readonly to: { x: number; y: number }
    readonly durationSec: number
  }[]
  done: boolean
}

export interface PulseJourneyState {
  readonly journeys: Map<string, PulseJourney>
  /** Одноразово завершившиеся dispatch'ы (полный цикл пройден). */
  readonly completed: Set<string>
  /** Кеш маршрутов «агент → модуль»: перестраивается при смене мира/раскладки. */
  routes?: { readonly world: HoneycombWorldState; readonly layout: PulseCityLayout; readonly bundle: ClusterAccessRoutes }
}

export function createPulseJourneyState(): PulseJourneyState {
  return { journeys: new Map(), completed: new Set() }
}

function pointOf(x: number, y: number): { x: number; y: number } {
  return { x, y }
}

/**
 * Готовые маршруты «агент → модуль кластера» для всех активных файловых
 * поездок. Первичная трассировка учитывает уже проведённые линии; в обзоре
 * ограниченная повторная трассировка уменьшает остаточные пересечения.
 */
export interface ClusterAccessRoutes {
  /** Путь «туда» по id поездки (dispatch). */
  readonly byDispatch: ReadonlyMap<string, readonly { x: number; y: number }[]>
  /** Первый активный файловый путь по id агента. */
  readonly byAgent: ReadonlyMap<string, readonly { x: number; y: number }[]>
  /** Визуальная скорость в мировых координатах; контракты Core не меняются. */
  readonly spaceSpeed?: number
}

type RoutePoint = { x: number; y: number }
interface PlannedAccessRoute {
  readonly dispatchId: string
  readonly agent: { id: string; x: number; y: number; angle: number }
  readonly cluster: PulseClusterNode
  readonly target: RoutePoint
  readonly targetModuleId: string | null
  path: RoutePoint[]
}

/** Дополнительные радиусы дуг-обходов вокруг орбиты кластеров. */
const ARC_EXTRA_RADII = [0, 70, 140, 220]
const MAX_CROSSING_REFINEMENTS = 3
const MAX_GROUP_REROUTES = 6

/**
 * Строит все маршруты «агент → модуль» одного города в стабильном порядке.
 * При остаточных пересечениях пробует перестроить только наиболее конфликтные
 * пути; ни одна категория безопасности не может ухудшиться.
 */
export function buildClusterAccessRoutes(
  world: HoneycombWorldState,
  layout: PulseCityLayout,
  options: { readonly refineCrossings?: boolean; readonly regroupCrossings?: boolean; readonly direct?: boolean; readonly avoidObstacles?: boolean; readonly previous?: ClusterAccessRoutes | undefined } = {}
): ClusterAccessRoutes {
  const planned: PlannedAccessRoute[] = []
  const routed: RoutePoint[][] = []
  const spaceObstacles = options.avoidObstacles ? spaceFlightObstacles(layout) : []

  const agentOrder = new Map(layout.agents.map((agent, index) => [agent.id, index] as const))
  const fileDispatches = world.activeDispatches
    .filter((dispatch) => dispatch.pulseKind === 'file_access' && dispatch.cityId === layout.city.id)
    .sort(
      (a, b) => (agentOrder.get(a.agentId) ?? 9999) - (agentOrder.get(b.agentId) ?? 9999)
    )

  for (const dispatch of fileDispatches) {
    const cluster = resolveDispatchCluster(layout, dispatch)
    const agent = layout.agents.find((candidate) => candidate.id === dispatch.agentId)
    if (!cluster || !agent) continue
    const module = dispatchTargetModule(cluster, dispatch)
    const filePath = options.direct && cluster.modulePattern === 'orbital' ? dispatch.filePath : undefined
    const offset = module
      ? filePath
        ? fileSatelliteOffset(cluster, cluster.modules.indexOf(module), filePath)
        : clusterModuleOffset(cluster, cluster.modules.indexOf(module))
      : { x: 0, y: 0 }
    const target = { x: cluster.x + offset.x, y: cluster.y + offset.y }
    const targetModuleId = module?.id ?? null
    const direct = options.avoidObstacles
      ? spaceFlightPath(pointOf(agent.x, agent.y), target, spaceObstacles.filter(obstacle => obstacle.id !== agent.id), routed, options.previous?.byDispatch.get(dispatch.id))
      : [pointOf(agent.x, agent.y), target]
    const path = options.direct
      ? trimPathEnd(direct, targetModuleId ? filePath ? 5 : PULSE_MODULE_RADIUS + 3 : 0)
      : clusterAccessPath(layout, agent, cluster, target, targetModuleId, routed)
    routed.push(path)
    planned.push({ dispatchId: dispatch.id, agent, cluster, target, targetModuleId, path })
  }

  const moduleCount = layout.clusters.reduce((sum, cluster) => sum + cluster.modules.length, 0)
  if (!options.direct && options.refineCrossings !== false && layout.cityBlocks && planned.length > 1 &&
      planned.length <= 16 && moduleCount <= 180) {
    refineAccessCrossings(layout, planned)
    if (options.regroupCrossings !== false) regroupAccessCrossings(layout, planned)
  }

  const byDispatch = new Map<string, RoutePoint[]>()
  const byAgent = new Map<string, RoutePoint[]>()
  for (const route of planned) {
    byDispatch.set(route.dispatchId, route.path)
    if (!byAgent.has(route.agent.id)) byAgent.set(route.agent.id, route.path)
  }
  return { byDispatch, byAgent }
}

export interface SpaceFlightObstacle {
  readonly id: string
  readonly center: RoutePoint
  readonly radius: number
}

/** Реальные видимые тела; орбитальные линии не являются препятствиями. */
export function spaceFlightObstacles(layout: PulseCityLayout): SpaceFlightObstacle[] {
  return [
    { id: `${layout.city.id}:sun`, center: pointOf(layout.centerX, layout.centerY), radius: layout.queenRadius * 1.22 + 10 },
    ...layout.agents.map(agent => ({ id: agent.id, center: pointOf(agent.x, agent.y), radius: 27 })),
    ...layout.clusters.map(cluster => ({ id: cluster.id, center: pointOf(cluster.x, cluster.y), radius: cosmicPlanetRadius(cluster) + 6 }))
  ]
}

/** Точка стыковки снаружи тела, обращённая к другому концу маршрута. */
function dockPoint(center: RoutePoint, towards: RoutePoint, radius: number): RoutePoint {
  const dx = towards.x - center.x, dy = towards.y - center.y
  const length = Math.hypot(dx, dy)
  return length > .001 ? pointOf(center.x + dx / length * radius, center.y + dy / length * radius)
    : pointOf(center.x + radius, center.y)
}

/** Реальные корабли идут от порта отправителя к порту адресата, не в центр препятствия. */
export function buildCosmicFlightRoutes(
  world: HoneycombWorldState,
  layout: PulseCityLayout,
  previous?: ClusterAccessRoutes
): ClusterAccessRoutes {
  const obstacles = spaceFlightObstacles(layout)
  const queen = obstacles[0]!
  const byDispatch = new Map<string, RoutePoint[]>()
  const byAgent = new Map<string, RoutePoint[]>()
  const routed: RoutePoint[][] = []
  for (const dispatch of world.activeDispatches.filter(item => item.cityId === layout.city.id)
    .sort((a, b) => a.id.localeCompare(b.id))) {
    const agent = layout.agents.find(item => item.id === dispatch.agentId)
    const station = agent && obstacles.find(item => item.id === agent.id)
    if (!agent || !station) continue
    const citadel = `${dispatch.cityId}:citadel`
    const fromQueen = dispatch.fromNodeId === dispatch.cityId || dispatch.fromNodeId === citadel
    const toQueen = dispatch.toNodeId === dispatch.cityId || dispatch.toNodeId === citadel
    const fromAgent = dispatch.fromNodeId === agent.id || dispatch.fromNodeId === agent.sectorId
    const toAgent = dispatch.toNodeId === agent.id || dispatch.toNodeId === agent.sectorId
    let origin = station
    let target: { center: RoutePoint; radius: number } | undefined
    let outward: RoutePoint | undefined
    if (dispatch.pulseKind === 'task' && fromQueen && toAgent) {
      origin = queen
      target = station
    } else if (['report', 'analysis', 'decision'].includes(dispatch.pulseKind) && fromAgent && toQueen) {
      target = queen
    } else if (dispatch.pulseKind === 'file_access') {
      if (toQueen) target = queen
      else {
        const cluster = resolveDispatchCluster(layout, dispatch)
        if (!cluster) continue
        const module = dispatchTargetModule(cluster, dispatch)
        if (module) {
          const index = cluster.modules.indexOf(module)
          const offset = dispatch.filePath ? fileSatelliteOffset(cluster, index, dispatch.filePath) : clusterModuleOffset(cluster, index)
          const center = pointOf(cluster.x + offset.x, cluster.y + offset.y)
          target = { center, radius: dispatch.filePath ? 5 : PULSE_MODULE_RADIUS + 5 }
          outward = pointOf(center.x + offset.x, center.y + offset.y)
        } else if (!dispatch.filePath) {
          target = obstacles.find(item => item.id === cluster.id)
        }
      }
    }
    if (!target) continue
    const bodyTarget = obstacles.some(item => item === target)
    const start = dockPoint(origin.center, target.center, origin.radius + 4)
    const endRadius = target.radius + (bodyTarget ? 4 : 0)
    // У спутника порт со стороны планеты может оказаться закрыт; пробуем внешний порт.
    const candidates = [dockPoint(target.center, origin.center, endRadius)]
    if (outward) candidates.push(dockPoint(target.center, outward, endRadius))
    let path: RoutePoint[] = []
    for (const end of candidates) {
      path = spaceFlightPath(start, end, obstacles, routed, previous?.byDispatch.get(dispatch.id))
      if (path.length >= 2) break
    }
    byDispatch.set(dispatch.id, path)
    if (path.length > 1) {
      routed.push(path)
      if (dispatch.pulseKind === 'file_access' && !byAgent.has(agent.id)) byAgent.set(agent.id, path)
    }
  }
  return { byDispatch, byAgent, spaceSpeed: 360 }
}

/** Кратчайший прямой сегмент по возможности; в помехе — ограниченный касательный обход. */
export function spaceFlightPath(from: RoutePoint, to: RoutePoint, obstacles: readonly SpaceFlightObstacle[],
  peers: readonly (readonly RoutePoint[])[] = [], previous?: readonly RoutePoint[]): RoutePoint[] {
  let path = [from, to]
  // Peer paths are immutable within this call. Recompute bounds from current
  // coordinates, never from a previous frame. Direct/continuous paths need no preparation.
  let preparedPeers: PreparedCrossingPath[] | undefined
  const clearance = (route: readonly RoutePoint[]): number => {
    let penetration = 0
    for (let i = 1; i < route.length; i++) {
      const a = route[i - 1]!, b = route[i]!
      const box = segmentBounds(a, b)
      for (const obstacle of obstacles) penetration += routeCirclePenetration(obstacle, a, b, box)
    }
    return penetration
  }
  // Preserve a still-clear detour across frames, instead of changing its side
  // whenever a rotating body moves by a fraction of a unit.
  if (previous && previous.length > 2) {
    const continuity = [from, ...previous.slice(1, -1), to]
    const directLength = Math.hypot(to.x - from.x, to.y - from.y)
    if (clearance(continuity) <= .001 && routeLength(continuity) < directLength * 1.65 + 35) return continuity
  }
  for (let attempt = 0; attempt < 5; attempt++) {
    let blocked: { index: number; obstacle: SpaceFlightObstacle } | undefined
    for (let i = 1; i < path.length && !blocked; i++) {
      const a = path[i - 1]!, b = path[i]!
      const box = segmentBounds(a, b)
      // Same nearest hit and stable input-order ties as the previous stable sort.
      let hit: SpaceFlightObstacle | undefined
      let distance = Infinity
      for (const obstacle of obstacles) {
        if (!(routeCirclePenetration(obstacle, a, b, box) > .001)) continue
        const next = Math.hypot(obstacle.center.x - a.x, obstacle.center.y - a.y)
        if (!hit || next < distance) { hit = obstacle; distance = next }
      }
      if (hit) blocked = { index: i, obstacle: hit }
    }
    if (!blocked) return path
    const a = path[blocked.index - 1]!, b = path[blocked.index]!, o = blocked.obstacle
    const r = o.radius + 3.5
    const da = Math.hypot(a.x - o.center.x, a.y - o.center.y)
    const db = Math.hypot(b.x - o.center.x, b.y - o.center.y)
    if (da <= r || db <= r) return []
    const aa = Math.atan2(a.y - o.center.y, a.x - o.center.x)
    const ab = Math.atan2(b.y - o.center.y, b.x - o.center.x)
    let best: RoutePoint[] | undefined
    let bestViolation = Infinity, bestCost = Infinity
    for (const sideFrom of [-1, 1]) for (const sideTo of [-1, 1]) {
      const start = aa + sideFrom * Math.acos(r / da)
      const end = ab + sideTo * Math.acos(r / db)
      for (const direction of [-1, 1]) {
        const tau = Math.PI * 2
        const positive = (angle: number): number => ((angle % tau) + tau) % tau
        const angular = direction > 0 ? positive(end - start) : -positive(start - end)
        if (Math.abs(angular) > Math.PI * 1.6) continue
        const steps = Math.max(1, Math.ceil(Math.abs(angular) / .20))
        const arc = Array.from({ length: steps + 1 }, (_, index) => {
          const angle = start + angular * index / steps
          return pointOf(o.center.x + r * Math.cos(angle), o.center.y + r * Math.sin(angle))
        })
        const segment = [a, ...arc, b]
        if (segment.some((p, index) => index > 0 && routeCirclePenetration(o, segment[index - 1]!, p) > .001)) continue
        const candidate = [...path.slice(0, blocked.index), ...arc, ...path.slice(blocked.index)]
        const violation = clearance(candidate)
        const improves = violation < bestViolation - .001
        const ties = Math.abs(violation - bestViolation) <= .001
        // Neither the length nor crossing score can rescue a worse clearance.
        if (!improves && !ties) continue
        preparedPeers ??= peers.map(prepareCrossingPath)
        const prepared = preparedPeers.length ? prepareCrossingPath(candidate) : undefined
        const cost = routeLength(candidate) + (prepared
          ? preparedPeers.reduce((sum, peer) => sum + preparedCrossings(prepared, peer) * 24, 0) : 0)
        if (improves || (ties && cost < bestCost)) {
          best = candidate; bestViolation = violation; bestCost = cost
        }
      }
    }
    if (!best) return []
    path = best
  }
  // Никакой корабль не изображается внутри препятствия, даже если свободный путь пока отсутствует.
  return clearance(path) <= .001 ? path : []
}
/** Визуальная диспетчеризация: безопасный соседний эшелон либо отсутствие видимого корабля. */
export function separateSpaceFlight(
  pose: { x: number; y: number; from: RoutePoint; to: RoutePoint },
  radius: number,
  obstacles: readonly SpaceFlightObstacle[],
  occupied: readonly RoutePoint[]
): typeof pose | undefined {
  const dx = pose.to.x - pose.from.x, dy = pose.to.y - pose.from.y
  const length = Math.max(1, Math.hypot(dx, dy))
  const offsets = [0, radius * 2.4, -radius * 2.4, radius * 4.8, -radius * 4.8]
  return offsets.map(offset => ({
    ...pose, x: pose.x - dy / length * offset, y: pose.y + dx / length * offset
  })).find(candidate => obstacles.every(obstacle =>
    Math.hypot(candidate.x - obstacle.center.x, candidate.y - obstacle.center.y) >= obstacle.radius) &&
    occupied.every(other => Math.hypot(candidate.x - other.x, candidate.y - other.y) >= radius * 3.5))
}
export interface SpaceFlightPose {
  readonly x: number
  readonly y: number
  readonly from: RoutePoint
  readonly to: RoutePoint
}

/** Непрерывное положение и поворот корабля; смена визуального маршрута не телепортирует его. */
export function smoothSpaceFlight(
  desired: SpaceFlightPose,
  previous: SpaceFlightPose | undefined,
  dtSec: number,
  radius: number,
  obstacles: readonly SpaceFlightObstacle[],
  occupied: readonly RoutePoint[],
  timeScale = 1,
  exactTarget = false
): SpaceFlightPose | undefined {
  const safe = (point: RoutePoint): boolean => obstacles.every(obstacle =>
    Math.hypot(point.x - obstacle.center.x, point.y - obstacle.center.y) >= obstacle.radius) &&
    occupied.every(other => Math.hypot(point.x - other.x, point.y - other.y) >= radius * 3.5)
  const target = exactTarget ? (safe(desired) ? desired : undefined) : separateSpaceFlight(desired, radius, obstacles, occupied)
  if (!previous) return target
  if (!target) return safe(previous) ? previous : undefined
  const dx = target.x - previous.x, dy = target.y - previous.y
  const distance = Math.hypot(dx, dy)
  const dt = Math.max(0, Math.min(.12, dtSec))
  const speed = 440 * Math.max(1, Math.min(4, timeScale))
  const fraction = distance > .001 ? Math.min(1, speed * dt / distance, 1 - Math.exp(-dt * 22)) : 1
  const next = pointOf(previous.x + dx * fraction, previous.y + dy * fraction)
  const valid = safe(next) && obstacles.every(obstacle =>
    routeCirclePenetration(obstacle, previous, next) <= .001)
  if (!valid) return safe(previous) ? previous : undefined
  const oldHeading = Math.atan2(previous.to.y - previous.from.y, previous.to.x - previous.from.x)
  const targetHeading = Math.hypot(next.x - previous.x, next.y - previous.y) > .05
    ? Math.atan2(next.y - previous.y, next.x - previous.x)
    : Math.atan2(desired.to.y - desired.from.y, desired.to.x - desired.from.x)
  const difference = Math.atan2(Math.sin(targetHeading - oldHeading), Math.cos(targetHeading - oldHeading))
  const heading = oldHeading + difference * (1 - Math.exp(-dt * 12))
  return { ...next, from: next, to: pointOf(next.x + Math.cos(heading), next.y + Math.sin(heading)) }
}
/** Counts strict intersections only. Shared transit junctions are not crossings. */
export function routeCrossingCount(
  paths: readonly (readonly RoutePoint[])[]
): number {
  const prepared = paths.map(prepareCrossingPath)
  let total = 0
  for (let i = 0; i < prepared.length; i++) {
    for (let j = i + 1; j < prepared.length; j++) total += preparedCrossings(prepared[i]!, prepared[j]!)
  }
  return total
}

interface PreparedCrossingPath {
  readonly bounds: SegmentBounds
  readonly segments: readonly { readonly from: RoutePoint; readonly to: RoutePoint; readonly bounds: SegmentBounds }[]
}

/** A conservative broad phase only. Touching boxes still use the original strict predicate. */
function disjointSegmentBounds(a: SegmentBounds, b: SegmentBounds): boolean {
  const padding = 1e-6
  return a.maxX + padding < b.minX || b.maxX + padding < a.minX ||
    a.maxY + padding < b.minY || b.maxY + padding < a.minY
}

function prepareCrossingPath(path: readonly RoutePoint[]): PreparedCrossingPath {
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity
  const segments: { from: RoutePoint; to: RoutePoint; bounds: SegmentBounds }[] = []
  for (let i = 1; i < path.length; i++) {
    const from = path[i - 1]!, to = path[i]!
    const bounds = segmentBounds(from, to)
    minX = Math.min(minX, bounds.minX); maxX = Math.max(maxX, bounds.maxX)
    minY = Math.min(minY, bounds.minY); maxY = Math.max(maxY, bounds.maxY)
    segments.push({ from, to, bounds })
  }
  return { bounds: { minX, minY, maxX, maxY }, segments }
}

function preparedCrossings(a: PreparedCrossingPath, b: PreparedCrossingPath): number {
  if (disjointSegmentBounds(a.bounds, b.bounds)) return 0
  let count = 0
  for (const one of a.segments) for (const two of b.segments) {
    if (!disjointSegmentBounds(one.bounds, two.bounds) && segmentsCross(one.from, one.to, two.from, two.to)) count++
  }
  return count
}

function pairCrossings(a: readonly RoutePoint[], b: readonly RoutePoint[]): number {
  let count = 0
  for (let i = 1; i < a.length; i++) {
    for (let j = 1; j < b.length; j++) {
      if (segmentsCross(a[i - 1]!, a[i]!, b[j - 1]!, b[j]!)) count++
    }
  }
  return count
}

/** A reroute may reduce crossings, but must never sacrifice obstacles or make a long detour. */
export function acceptsCrossingRefinement(
  before: AccessPenalty,
  after: AccessPenalty,
  previousLength: number,
  nextLength: number
): boolean {
  return after.routedPaths < before.routedPaths &&
    noWorseAccessPenalty(after, before) &&
    nextLength <= previousLength * 1.35 + 12
}

function crossingPriority(routes: readonly PlannedAccessRoute[]) {
  const scores = routes.map(() => 0)
  for (let i = 0; i < routes.length; i++) {
    for (let j = i + 1; j < routes.length; j++) {
      const crossings = pairCrossings(routes[i]!.path, routes[j]!.path)
      scores[i] = scores[i]! + crossings
      scores[j] = scores[j]! + crossings
    }
  }
  // Stable index tie-break preserves deterministic priority.
  return routes.map((route, index) => ({ route, index, crossings: scores[index]! }))
    .filter(entry => entry.crossings > 0)
    .sort((a, b) => b.crossings - a.crossings || a.index - b.index)
}

function refineAccessCrossings(layout: PulseCityLayout, routes: PlannedAccessRoute[]): void {
  const worst = crossingPriority(routes).slice(0, MAX_CROSSING_REFINEMENTS)
  for (const { route } of worst) {
    const peers = routes.filter(other => other !== route).map(other => other.path)
    const before = accessPenalty(layout, route.agent, route.cluster, route.targetModuleId, route.path, peers)
    if (before.routedPaths === 0) continue
    const candidate = clusterAccessPath(layout, route.agent, route.cluster, route.target, route.targetModuleId, peers)
    const after = accessPenalty(layout, route.agent, route.cluster, route.targetModuleId, candidate, peers)
    if (acceptsCrossingRefinement(before, after, routeLength(route.path), routeLength(candidate))) {
      route.path = candidate
    }
  }
}

/**
 * A local minimum can require moving several mutually blocking routes together.
 * Keep the unaffected routes fixed, then rebuild at most six contested routes
 * in crossing-priority order. Commit the group atomically, never a partial
 * candidate that could degrade clearance or trade crossings for long detours.
 */
function regroupAccessCrossings(layout: PulseCityLayout, routes: PlannedAccessRoute[]): void {
  const priority = crossingPriority(routes).slice(0, MAX_GROUP_REROUTES)
  if (priority.length < 2) return
  const indices = new Set(priority.map(entry => entry.index))
  const previous = routes.map(route => route.path)
  const before = routeCrossingCount(previous)
  if (before < 2) return
  const candidates = [...previous]
  const peers = previous.filter((_, index) => !indices.has(index))
  let previousLength = 0
  let nextLength = 0
  for (const { route, index } of priority) {
    const candidate = clusterAccessPath(layout, route.agent, route.cluster, route.target, route.targetModuleId, peers)
    const oldPenalty = accessPenalty(layout, route.agent, route.cluster, route.targetModuleId, route.path, [])
    const newPenalty = accessPenalty(layout, route.agent, route.cluster, route.targetModuleId, candidate, [])
    const oldLength = routeLength(route.path)
    const newLength = routeLength(candidate)
    if (!noWorseAccessPenalty(newPenalty, oldPenalty) || newLength > oldLength * 1.35 + 12) return
    previousLength += oldLength
    nextLength += newLength
    candidates[index] = candidate
    peers.push(candidate)
  }
  if (nextLength > previousLength * 1.2 + 12 || routeCrossingCount(candidates) >= before) return
  for (const { index, route } of priority) route.path = candidates[index]!
}

/**
 * Путь «агент → кластер»: конечная точка — кружок целевого модуля (с зазором),
 * форма — первая чистая из кандидатов: прямая; прямая с радиальным заходом
 * к модулю снаружи кластера; дуги-обходы по орбите с увеличивающимся радиусом.
 * Если чистых нет, берётся кандидат с наименьшим суммарным нарушением.
 */
export function clusterAccessPath(
  layout: PulseCityLayout,
  agent: { id: string; x: number; y: number; angle: number },
  cluster: {
    id: string
    x: number
    y: number
    angle: number
    orbitRadius: number
    radius: number
  },
  target: { x: number; y: number } = { x: cluster.x, y: cluster.y },
  targetModuleId: string | null = null,
  routed: readonly (readonly { x: number; y: number }[])[] = []
): { x: number; y: number }[] {
  const candidates: { x: number; y: number }[][] = [
    [pointOf(agent.x, agent.y), pointOf(target.x, target.y)]
  ]
  if (layout.cityBlocks) {
    // Prefer the shortest unobstructed line. Orthogonal lanes are alternatives,
    // not a reason to take a detour when the direct path is clear.
    candidates.push([pointOf(agent.x, agent.y), pointOf(agent.x, target.y), pointOf(target.x, target.y)])
    candidates.push([pointOf(agent.x, agent.y), pointOf(target.x, agent.y), pointOf(target.x, target.y)])
  }

  const dx = target.x - cluster.x
  const dy = target.y - cluster.y
  const offsetLength = Math.hypot(dx, dy)
  const approachAngle = offsetLength > 1e-6 ? Math.atan2(dy, dx) : cluster.angle
  const approachCount = 24
  for (let index = 0; index < approachCount; index += 1) {
    const angle = approachAngle + (index / approachCount) * Math.PI * 2
    // Проверяем входы со всех сторон: у целевого модуля может быть свободен
    // только один проход между соседними кружками внутри его кластера.
    const gate = pointOf(
      cluster.x + Math.cos(angle) * (cluster.radius + 12),
      cluster.y + Math.sin(angle) * (cluster.radius + 12)
    )
    candidates.push([pointOf(agent.x, agent.y), gate, pointOf(target.x, target.y)])
  }
  for (let index = 0; index < approachCount; index += 1) {
    const angle = approachAngle + (index / approachCount) * Math.PI * 2
    const gate = pointOf(
      target.x + Math.cos(angle) * (cluster.radius + 12),
      target.y + Math.sin(angle) * (cluster.radius + 12)
    )
    candidates.push([pointOf(agent.x, agent.y), gate, pointOf(target.x, target.y)])
  }
  const clusterRadius = cluster.radius + 12
  const targetOffsetSq = dx * dx + dy * dy
  for (let index = 0; index < approachCount; index += 1) {
    const angle = approachAngle + (index / approachCount) * Math.PI * 2
    const dirX = Math.cos(angle)
    const dirY = Math.sin(angle)
    const projection = dx * dirX + dy * dirY
    const distanceToBoundary =
      -projection +
      Math.sqrt(Math.max(0, projection * projection - (targetOffsetSq - clusterRadius * clusterRadius)))
    const outerGate = pointOf(
      target.x + dirX * distanceToBoundary,
      target.y + dirY * distanceToBoundary
    )
    const targetGate = pointOf(
      target.x + dirX * (PULSE_MODULE_RADIUS * 2),
      target.y + dirY * (PULSE_MODULE_RADIUS * 2)
    )
    candidates.push([pointOf(agent.x, agent.y), outerGate, targetGate, pointOf(target.x, target.y)])
  }

  // Мягкие дуги-обходы вбок: скользят между препятствиями, когда прямая
  // задевает чужой кружок или чужой кластер, а полная орбитальная дуга
  // слишком крутая.
  const straightLength = Math.max(1, Math.hypot(target.x - agent.x, target.y - agent.y))
  const normalX = -(target.y - agent.y) / straightLength
  const normalY = (target.x - agent.x) / straightLength
  for (const side of [1, -1] as const) {
    const bow = 44 * side
    candidates.push(
      sampleQuadraticBezier(
        pointOf(agent.x, agent.y),
        pointOf(
          (agent.x + target.x) / 2 + normalX * bow,
          (agent.y + target.y) / 2 + normalY * bow
        ),
        pointOf(target.x, target.y),
        16
      )
    )
  }

  // The legacy circular detours can run around the outside of an elliptical
  // workspace. Overview uses the shared inner corridor instead.
  if (!layout.cityBlocks || !layout.orbitStretch) for (const extra of ARC_EXTRA_RADII) {
    candidates.push(orbitArcCandidate(agent, cluster, target, extra))
  }

  const relayPaths = layout.cityBlocks ? ellipticRelayPaths(layout, agent, cluster, target) : []
  candidates.push(...relayPaths)
  let best = candidates[0]!
  let bestPenalty = accessPenalty(layout, agent, cluster, targetModuleId, best, routed)
  let bestLength = routeLength(best)
  // A clear direct segment is the shortest possible route. If it is blocked,
  // choose the shortest equally clear candidate rather than the first detour.
  const directClear = isClearAccessPenalty(bestPenalty)
  for (let index = 1; index < candidates.length && !directClear; index += 1) {
    if (!layout.cityBlocks && isClearAccessPenalty(bestPenalty)) break
    const candidate = candidates[index]!
    const length = routeLength(candidate)
    if (layout.cityBlocks && isClearAccessPenalty(bestPenalty) && length >= bestLength) continue
    const penalty = accessPenalty(layout, agent, cluster, targetModuleId, candidate, routed)
    const comparison = compareAccessPenalty(penalty, bestPenalty)
    if (comparison < 0 || (layout.cityBlocks && comparison === 0 && length < bestLength)) {
      bestPenalty = penalty
      best = candidate
      bestLength = length
    }
  }
  // A clean orbital transit lane is visually easier to follow than a diagonal
  // shortcut. Prefer it only with equal or better clearance in every category.
  // The extra distance is bounded so the route never makes a gratuitous full lap.
  if (layout.cityBlocks && !directClear && isClearAccessPenalty(bestPenalty)) {
    let preferred: { x: number; y: number }[] | null = null
    let preferredLength = bestLength * 1.45 + 12
    for (const candidate of relayPaths) {
      const length = routeLength(candidate)
      if (length >= preferredLength) continue
      const penalty = accessPenalty(layout, agent, cluster, targetModuleId, candidate, routed)
      if (isClearAccessPenalty(penalty)) { preferred = candidate; preferredLength = length }
    }
    if (preferred) { best = preferred; bestLength = preferredLength }
  }
  if (!isClearAccessPenalty(bestPenalty) && targetModuleId) {
    const clearPath = findClearAccessPath(layout, agent, cluster, target, targetModuleId, routed)
    if (clearPath) return layout.cityBlocks
      ? smoothAccessPath(layout, agent, cluster, targetModuleId, clearPath, routed) : clearPath
  }
  // Линия заканчивается на краю кружка модуля, а не в его центре.
  const path = targetModuleId ? trimPathEnd(best, PULSE_MODULE_RADIUS + 3) : best
  return layout.cityBlocks ? smoothAccessPath(layout, agent, cluster, targetModuleId, path, routed) : path
}

/** A visual orientation decision based on real current file dispatches. */
export interface OrbitAlignment {
  readonly phase: number
  readonly previousLength: number
  readonly nextLength: number
}

/** Test candidate angles cheaply, then compare actual routed paths for the
 * most promising angle. No new direction is adopted with worse clearance.
 * Do not turn large/congested maps merely for cosmetic movement. */
export function chooseOrbitAlignment(
  layout: PulseCityLayout,
  world: HoneycombWorldState,
  previousPhase: number
): OrbitAlignment | null {
  if (!layout.cityBlocks || !layout.orbitStretch || layout.clusters.length < 2) return null
  const requests = world.activeDispatches.filter((dispatch) => dispatch.pulseKind === 'file_access' && dispatch.cityId === layout.city.id)
    .flatMap((dispatch) => {
      const agent = layout.agents.find((candidate) => candidate.id === dispatch.agentId)
      const cluster = resolveDispatchCluster(layout, dispatch)
      if (!agent || !cluster) return []
      const module = dispatchTargetModule(cluster, dispatch)
      return [{ dispatch, agent, cluster, module, offset: module ? clusterModuleOffset(cluster, cluster.modules.indexOf(module)) : pointOf(0, 0) }]
    })
  const modules = layout.clusters.reduce((sum, cluster) => sum + cluster.modules.length, 0)
  // Rotation is an optional UI optimization; bound work on very large maps.
  if (requests.length === 0 || requests.length > 8 || modules > 180) return null
  const projection = (phase: number): number => {
    const turned = rotatePulseCity(layout, phase)
    const byId = new Map(turned.clusters.map((cluster) => [cluster.id, cluster]))
    return requests.reduce((sum, request) => {
      const target = byId.get(request.cluster.id)!
      return sum + Math.hypot(target.x + request.offset.x - request.agent.x, target.y + request.offset.y - request.agent.y)
    }, 0)
  }
  const beforeDirect = projection(previousPhase)
  let candidate = previousPhase
  let bestDirect = beforeDirect
  for (let index = 0; index < 24; index += 1) {
    const angle = index * Math.PI / 12
    const length = projection(angle)
    if (length < bestDirect) { bestDirect = length; candidate = angle }
  }
  if (beforeDirect - bestDirect < Math.max(24, beforeDirect * 0.08)) return null
  const requestWorld: HoneycombWorldState = { ...world, activeDispatches: requests.map((r) => r.dispatch) }
  const score = (phase: number): { length: number; penalty: AccessPenalty } | null => {
    const turned = rotatePulseCity(layout, phase)
    const paths = buildClusterAccessRoutes(requestWorld, turned)
    let length = 0
    const routed: (readonly { x: number; y: number }[])[] = []
    const penalty = { modules: 0, clusters: 0, queenRays: 0, routedPaths: 0 }
    const agentOrder = new Map(turned.agents.map((agent, index) => [agent.id, index]))
    for (const request of [...requests].sort((a, b) => (agentOrder.get(a.agent.id) ?? 0) - (agentOrder.get(b.agent.id) ?? 0))) {
      const path = paths.byDispatch.get(request.dispatch.id)
      const cluster = turned.clusters.find((entry) => entry.id === request.cluster.id)
      if (!path || !cluster) return null
      const value = accessPenalty(turned, request.agent, cluster, request.module?.id ?? null, path, routed)
      length += routeLength(path)
      penalty.modules += value.modules
      penalty.clusters += value.clusters
      penalty.queenRays += value.queenRays
      penalty.routedPaths += value.routedPaths
      routed.push(path)
    }
    return { length, penalty }
  }
  const before = score(previousPhase)
  const after = score(candidate)
  if (!before || !after) return null
  // A shorter total route must not increase any collision/crossing category.
  for (const kind of ['modules', 'clusters', 'queenRays', 'routedPaths'] as const) {
    if (after.penalty[kind] > before.penalty[kind] + 1e-6) return null
  }
  if (before.length - after.length < Math.max(24, before.length * 0.08)) return null
  return { phase: candidate, previousLength: before.length, nextLength: after.length }
}

/** Actual arc length, used only to choose between equally safe routes. */
function routeLength(points: readonly { x: number; y: number }[]): number {
  let total = 0
  for (let index = 1; index < points.length; index += 1) {
    total += Math.hypot(points[index]!.x - points[index - 1]!.x, points[index]!.y - points[index - 1]!.y)
  }
  return total
}

/**
 * Round only substantial direction changes. A shared sampled orbital arc stays
 * exact, even when it contains dozens of points; its tangent entry and exit may
 * be softened without resampling the rest of the route.
 */
export function roundRouteCorners(path: readonly RoutePoint[]): RoutePoint[] {
  if (path.length <= 2 || path.length > 96) return [...path]
  const rounded = [path[0]!]
  const maxCorners = 6
  let corners = 0
  for (let i = 1; i < path.length - 1; i += 1) {
    const prev = path[i - 1]!
    const corner = path[i]!
    const next = path[i + 1]!
    const before = Math.hypot(corner.x - prev.x, corner.y - prev.y)
    const after = Math.hypot(next.x - corner.x, next.y - corner.y)
    if (before < 1e-4 || after < 1e-4) continue
    const cosine = ((corner.x - prev.x) * (next.x - corner.x) +
      (corner.y - prev.y) * (next.y - corner.y)) / (before * after)
    // Keep gentle arc samples and straight runs unchanged. Avoid doubling
    // back through both adjacent segments of a reversing route.
    if (corners >= maxCorners || cosine > Math.cos(Math.PI / 7) || cosine < -0.98) {
      rounded.push(corner)
      continue
    }
    const cut = Math.min(20, before / 3, after / 3)
    const entry = pointOf(corner.x + (prev.x - corner.x) * cut / before,
      corner.y + (prev.y - corner.y) * cut / before)
    const exit = pointOf(corner.x + (next.x - corner.x) * cut / after,
      corner.y + (next.y - corner.y) * cut / after)
    rounded.push(...sampleQuadraticBezier(entry, corner, exit, 5))
    corners += 1
  }
  rounded.push(path[path.length - 1]!)
  return rounded
}

/** Use the same rounded route for rendering and pulse timing. Reject any
 * transition that worsens module, cluster, Queen or peer-route clearance. */
function smoothAccessPath(
  layout: PulseCityLayout,
  agent: { id: string },
  cluster: { id: string },
  targetModuleId: string | null,
  path: RoutePoint[],
  routed: readonly (readonly RoutePoint[])[]
): RoutePoint[] {
  const rounded = roundRouteCorners(path)
  if (rounded.length === path.length && rounded.every((point, index) => point === path[index])) return path
  const before = accessPenalty(layout, agent, cluster, targetModuleId, path, routed)
  const after = accessPenalty(layout, agent, cluster, targetModuleId, rounded, routed)
  return noWorseAccessPenalty(after, before) ? rounded : path
}

/**
 * Дуга-обход: сплайн от агента по его лучу с доворотом касательно орбиты,
 * проход по орбите (с увеличенным радиусом `extra`) до угла кластера,
 * затем конечный отрезок к цели.
 */
/**
 * Transfer through the free annular corridor between agent homes and districts.
 * Normalize the ellipse first so its curved lanes follow the visual topology,
 * including wide viewports and non-origin cities. No additional event is created.
 */
export function ellipticRelayPaths(
  layout: PulseCityLayout,
  agent: { x: number; y: number },
  cluster: { x: number; y: number; radius: number },
  target: { x: number; y: number }
): { x: number; y: number }[][] {
  const stretch = layout.orbitStretch
  if (!stretch || stretch.x <= 0 || stretch.y <= 0) return []
  const cx = layout.centerX, cy = layout.centerY
  const normalize = (p: { x: number; y: number }) => pointOf((p.x - cx) / stretch.x, (p.y - cy) / stretch.y)
  const a = normalize(agent), c = normalize(cluster), q = normalize(target)
  const homeRadius = layout.agents.reduce((max, entry) => {
    const n = normalize(entry)
    return Math.max(max, Math.hypot(n.x, n.y))
  }, Math.hypot(a.x, a.y))
  const low = homeRadius + 16
  const high = layout.clusters.reduce((min, item) => {
    const n = normalize(item)
    return Math.min(min, Math.hypot(n.x, n.y) - (item.radius + 12) / Math.min(stretch.x, stretch.y) - 8)
  }, Infinity)
  if (!Number.isFinite(high) || high < low) return []
  // One shared transit ring per city. Exact indexed junctions let multiple
  // journeys share the same segment instead of drawing crossing freehand arcs.
  const radius = (low + high) / 2
  const count = 72
  const step = 2 * Math.PI / count
  const wrap = (index: number) => ((index % count) + count) % count
  const junction = (p: { x: number; y: number }) => wrap(Math.round(Math.atan2(p.y, p.x) / step))
  const entry = junction(a)
  const exits = new Set([junction(q), junction(c), wrap(junction(q)+1), wrap(junction(q)-1)])
  const polar = (index: number) => {
    const angle = wrap(index) * step
    return pointOf(cx + Math.cos(angle) * radius * stretch.x, cy + Math.sin(angle) * radius * stretch.y)
  }
  const paths: { x: number; y: number }[][] = []
  for (const exit of exits) {
    let delta = wrap(exit - entry)
    if (delta > count / 2) delta -= count
    if (Math.abs(delta) < 2) continue
    const points = [pointOf(agent.x, agent.y), polar(entry)]
    for (let i = 1; i <= Math.abs(delta); i++) points.push(polar(entry + Math.sign(delta) * i))
    points.push(pointOf(target.x, target.y))
    paths.push(points)
  }
  return paths
}

function orbitArcCandidate(
  agent: { x: number; y: number; angle: number },
  cluster: { x: number; y: number; angle: number; orbitRadius: number },
  target: { x: number; y: number },
  extra: number
): { x: number; y: number }[] {
  const tau = Math.PI * 2
  const orbit = cluster.orbitRadius + extra
  let delta = (cluster.angle - agent.angle) % tau
  if (delta > Math.PI) delta -= tau
  if (delta < -Math.PI) delta += tau
  const entry = pointOf(Math.cos(agent.angle) * orbit, Math.sin(agent.angle) * orbit)
  // Сплайн выхода: из агента строго по лучу, с доворотом касательно орбите.
  const reach = 0.45 * Math.max(1, Math.hypot(entry.x - agent.x, entry.y - agent.y))
  const side = delta >= 0 ? 1 : -1
  const tangentX = -Math.sin(agent.angle) * side
  const tangentY = Math.cos(agent.angle) * side
  const points = sampleCubicBezier(
    pointOf(agent.x, agent.y),
    pointOf(agent.x + Math.cos(agent.angle) * reach, agent.y + Math.sin(agent.angle) * reach),
    pointOf(entry.x - tangentX * reach, entry.y - tangentY * reach),
    entry,
    12
  )
  if (Math.abs(delta) > 1e-3) {
    const steps = Math.min(48, Math.max(2, Math.ceil(Math.abs(delta) / 0.18)))
    for (let i = 1; i <= steps; i += 1) {
      const angle = agent.angle + delta * (i / steps)
      points.push(pointOf(Math.cos(angle) * orbit, Math.sin(angle) * orbit))
    }
  }
  points.push(pointOf(target.x, target.y))
  return points
}

interface AccessPenalty {
  readonly modules: number
  readonly clusters: number
  readonly queenRays: number
  readonly routedPaths: number
}

/** Сравнивает безопасность геометрии до учёта пересечений линий. */
function compareAccessPenalty(a: AccessPenalty, b: AccessPenalty): number {
  return (
    a.modules - b.modules ||
    a.clusters - b.clusters ||
    a.queenRays - b.queenRays ||
    a.routedPaths - b.routedPaths
  )
}

function noWorseAccessPenalty(next: AccessPenalty, previous: AccessPenalty): boolean {
  return next.modules <= previous.modules + 1e-6 &&
    next.clusters <= previous.clusters + 1e-6 &&
    next.queenRays <= previous.queenRays + 1e-6 &&
    next.routedPaths <= previous.routedPaths + 1e-6
}

function isClearAccessPenalty(penalty: AccessPenalty): boolean {
  return (
    penalty.modules === 0 &&
    penalty.clusters === 0 &&
    penalty.queenRays === 0 &&
    penalty.routedPaths === 0
  )
}

interface AccessCircle {
  readonly center: { readonly x: number; readonly y: number }
  readonly radius: number
  readonly clusterId: string
  readonly id: string
  readonly kind: 'cluster' | 'module'
}

interface AccessGeometry {
  readonly groups: readonly { readonly cluster: AccessCircle; readonly modules: readonly AccessCircle[] }[]
}

// PulseCityLayout is immutable; an orbit rotation returns a different layout.
// Keep expensive module-grid transforms out of every segment/candidate check.
const accessGeometryCache = new WeakMap<PulseCityLayout, AccessGeometry>()

export function routeObstacleGeometry(layout: PulseCityLayout): AccessGeometry {
  const cached = accessGeometryCache.get(layout)
  if (cached) return cached
  const groups = layout.clusters.map((cluster) => ({
    cluster: { id: cluster.id, clusterId: cluster.id,
      center: pointOf(cluster.x, cluster.y), radius: cluster.radius + 12, kind: 'cluster' as const },
    modules: cluster.modules.map((module, index) => {
      const offset = clusterModuleOffset(cluster, index)
      return { id: module.id, clusterId: cluster.id,
        center: pointOf(cluster.x + offset.x, cluster.y + offset.y),
        radius: PULSE_MODULE_RADIUS + 6, kind: 'module' as const }
    })
  }))
  const geometry = { groups }
  accessGeometryCache.set(layout, geometry)
  return geometry
}

interface SegmentBounds { readonly minX: number; readonly maxX: number; readonly minY: number; readonly maxY: number }

function segmentBounds(from: { x: number; y: number }, to: { x: number; y: number }): SegmentBounds {
  return { minX: Math.min(from.x, to.x), maxX: Math.max(from.x, to.x),
    minY: Math.min(from.y, to.y), maxY: Math.max(from.y, to.y) }
}

/** An obstacle outside the expanded segment box contributes exactly zero. */
export function routeCirclePenetration(
  circle: { center: { x: number; y: number }; radius: number },
  from: { x: number; y: number }, to: { x: number; y: number },
  bounds = segmentBounds(from, to)
): number {
  const { center, radius } = circle
  const padding = radius + 1e-6
  if (center.x < bounds.minX - padding || center.x > bounds.maxX + padding ||
      center.y < bounds.minY - padding || center.y > bounds.maxY + padding) return 0
  return Math.max(0, radius - pointSegmentDistance(center, from, to))
}

/** Measures module and cluster clearance before line crossings. */
function accessPenalty(
  layout: PulseCityLayout,
  agent: { id: string },
  cluster: { id: string },
  targetModuleId: string | null,
  points: readonly { x: number; y: number }[],
  routed: readonly (readonly { x: number; y: number }[])[]
): AccessPenalty {
  let modules = 0
  let clusters = 0
  let queenRays = 0
  let routedPaths = 0
  const queen = pointOf(layout.centerX, layout.centerY)
  const geometry = routeObstacleGeometry(layout)
  for (let i = 1; i < points.length; i += 1) {
    const from = points[i - 1]!
    const to = points[i]!
    const bounds = segmentBounds(from, to)
    if (layout.cityBlocks) {
      queenRays += Math.max(0, layout.queenRadius * 1.35 + 6 - pointSegmentDistance(queen, from, to))
    }
    for (const other of layout.agents) {
      if (other.id === agent.id) continue
      if (segmentsCross(from, to, queen, pointOf(other.x, other.y))) queenRays += 1
    }
    for (const group of geometry.groups) {
      if (group.cluster.id === cluster.id) continue
      clusters += routeCirclePenetration(group.cluster, from, to, bounds)
    }
    for (const group of geometry.groups) {
      for (const module of group.modules) {
        if (module.id === targetModuleId && i === points.length - 1) continue
        modules += routeCirclePenetration(module, from, to, bounds)
      }
    }
    for (const otherPath of routed) {
      for (let j = 1; j < otherPath.length; j += 1) {
        if (segmentsCross(from, to, otherPath[j - 1]!, otherPath[j]!)) {
          routedPaths += 1
        }
      }
    }
  }
  return { modules, clusters, queenRays, routedPaths }
}

/** Finds a polyline through visible points when the direct route candidates collide. */
function findClearAccessPath(
  layout: PulseCityLayout,
  agent: { id: string; x: number; y: number },
  cluster: { id: string; radius: number },
  target: { x: number; y: number },
  targetModuleId: string,
  routed: readonly (readonly { x: number; y: number }[])[]
): { x: number; y: number }[] | null {
  type Point = { x: number; y: number }
  const obstacles: {
    center: Point
    radius: number
    clusterId: string
    kind: 'cluster' | 'module'
  }[] = []
  for (const group of routeObstacleGeometry(layout).groups) {
    if (group.cluster.id !== cluster.id) obstacles.push(group.cluster)
    for (const module of group.modules) {
      if (module.id !== targetModuleId) obstacles.push(module)
    }
  }

  const lineObstacles: { from: Point; to: Point }[] = []
  const queen = pointOf(layout.centerX, layout.centerY)
  if (layout.cityBlocks) obstacles.push({ center: queen, radius: layout.queenRadius * 1.35 + 6, clusterId: 'queen', kind: 'cluster' })
  for (const other of layout.agents) {
    if (other.id !== agent.id) {
      lineObstacles.push({ from: queen, to: pointOf(other.x, other.y) })
    }
  }
  for (const path of routed) {
    for (let index = 1; index < path.length; index += 1) {
      lineObstacles.push({ from: path[index - 1]!, to: path[index]! })
    }
  }

  const pointIsClear = (point: Point): boolean =>
    obstacles.every(
      (obstacle) =>
        pointSegmentDistance(obstacle.center, point, point) >= obstacle.radius - 1e-6
    )
  const segmentIsClear = (from: Point, to: Point): boolean => {
    for (const obstacle of obstacles) {
      if (
        pointSegmentDistance(obstacle.center, from, to) <
        obstacle.radius - 1e-6
      ) {
        return false
      }
    }
    return lineObstacles.every((line) => !segmentsCross(from, to, line.from, line.to))
  }

  const start = pointOf(agent.x, agent.y)
  const directTarget = pointOf(target.x, target.y)
  const nearbyObstacles = obstacles.filter(
    (obstacle) =>
      (obstacle.kind === 'module' && obstacle.clusterId === cluster.id) ||
      pointSegmentDistance(obstacle.center, start, directTarget) <=
        obstacle.radius + cluster.radius + 96
  )
  const nodes: Point[] = [start]
  const addObstacleNode = (point: Point): void => {
    if (
      pointIsClear(point) &&
      !nodes.some((existing) => Math.hypot(existing.x - point.x, existing.y - point.y) < 1e-3)
    ) {
      nodes.push(point)
    }
  }
  for (const obstacle of nearbyObstacles) {
    const radius = obstacle.radius + 6
    for (let index = 0; index < 8; index += 1) {
      const angle = (index / 8) * Math.PI * 2
      addObstacleNode(pointOf(
        obstacle.center.x + Math.cos(angle) * radius,
        obstacle.center.y + Math.sin(angle) * radius
      ))
    }
  }
  for (let firstIndex = 0; firstIndex < nearbyObstacles.length; firstIndex += 1) {
    const first = nearbyObstacles[firstIndex]!
    for (let secondIndex = firstIndex + 1; secondIndex < nearbyObstacles.length; secondIndex += 1) {
      const second = nearbyObstacles[secondIndex]!
      const dx = second.center.x - first.center.x
      const dy = second.center.y - first.center.y
      const distance = Math.hypot(dx, dy)
      if (distance > first.radius + second.radius + 24 || distance < 1e-6) continue
      const angle = Math.atan2(dy, dx)
      addObstacleNode(
        pointOf(
          first.center.x + Math.cos(angle) * (first.radius + 6),
          first.center.y + Math.sin(angle) * (first.radius + 6)
        )
      )
      addObstacleNode(
        pointOf(
          second.center.x - Math.cos(angle) * (second.radius + 6),
          second.center.y - Math.sin(angle) * (second.radius + 6)
        )
      )
    }
  }

  const goalIndices = new Set<number>()
  const goalRadius = PULSE_MODULE_RADIUS + 3
  for (let index = 0; index < 24; index += 1) {
    const angle = (index / 24) * Math.PI * 2
    const point = pointOf(
      target.x + Math.cos(angle) * goalRadius,
      target.y + Math.sin(angle) * goalRadius
    )
    if (pointIsClear(point)) {
      goalIndices.add(nodes.length)
      nodes.push(point)
    }
  }
  if (goalIndices.size === 0) return null

  const edges: { node: number; cost: number }[][] = nodes.map(() => [])
  for (let fromIndex = 0; fromIndex < nodes.length; fromIndex += 1) {
    for (let toIndex = fromIndex + 1; toIndex < nodes.length; toIndex += 1) {
      const from = nodes[fromIndex]!
      const to = nodes[toIndex]!
      if (!segmentIsClear(from, to)) continue
      const cost = Math.hypot(to.x - from.x, to.y - from.y)
      edges[fromIndex]!.push({ node: toIndex, cost })
      edges[toIndex]!.push({ node: fromIndex, cost })
    }
  }

  const distances = nodes.map(() => Number.POSITIVE_INFINITY)
  const previous = nodes.map(() => -1)
  const visited = nodes.map(() => false)
  distances[0] = 0
  let reachedGoal = -1
  for (let step = 0; step < nodes.length; step += 1) {
    let current = -1
    for (let index = 0; index < nodes.length; index += 1) {
      if (
        !visited[index] &&
        (current < 0 || distances[index]! < distances[current]!)
      ) {
        current = index
      }
    }
    if (current < 0 || !Number.isFinite(distances[current])) break
    if (goalIndices.has(current)) {
      reachedGoal = current
      break
    }
    visited[current] = true
    for (const edge of edges[current]!) {
      const distance = distances[current]! + edge.cost
      if (distance < distances[edge.node]!) {
        distances[edge.node] = distance
        previous[edge.node] = current
      }
    }
  }
  if (reachedGoal < 0) return null

  const path: Point[] = []
  for (let index = reachedGoal; index >= 0; index = previous[index]!) {
    path.push(nodes[index]!)
    if (index === 0) break
  }
  return path.length > 1 ? path.reverse() : null
}

/** Строгое пересечение отрезков (касания в концах не считаются). */
function segmentsCross(
  a1: { x: number; y: number },
  a2: { x: number; y: number },
  b1: { x: number; y: number },
  b2: { x: number; y: number }
): boolean {
  const side = (p1: { x: number; y: number }, p2: { x: number; y: number }, p: { x: number; y: number }): number =>
    (p2.x - p1.x) * (p.y - p1.y) - (p2.y - p1.y) * (p.x - p1.x)
  const eps = 1e-9
  const d1 = side(b1, b2, a1)
  const d2 = side(b1, b2, a2)
  const d3 = side(a1, a2, b1)
  const d4 = side(a1, a2, b2)
  return (
    ((d1 > eps && d2 < -eps) || (d1 < -eps && d2 > eps)) &&
    ((d3 > eps && d4 < -eps) || (d3 < -eps && d4 > eps))
  )
}

/** Расстояние от точки до отрезка. */
function pointSegmentDistance(
  p: { x: number; y: number },
  a: { x: number; y: number },
  b: { x: number; y: number }
): number {
  const abx = b.x - a.x
  const aby = b.y - a.y
  const lengthSq = abx * abx + aby * aby
  if (lengthSq < 1e-9) return Math.hypot(p.x - a.x, p.y - a.y)
  const t = Math.min(1, Math.max(0, ((p.x - a.x) * abx + (p.y - a.y) * aby) / lengthSq))
  return Math.hypot(p.x - (a.x + abx * t), p.y - (a.y + aby * t))
}

/** Точки квадратичной кривой Безье (равномерно по параметру). */
function sampleQuadraticBezier(
  p0: { x: number; y: number },
  p1: { x: number; y: number },
  p2: { x: number; y: number },
  steps: number
): { x: number; y: number }[] {
  const points: { x: number; y: number }[] = []
  for (let i = 0; i <= steps; i += 1) {
    const t = i / steps
    const u = 1 - t
    points.push(pointOf(
      u * u * p0.x + 2 * u * t * p1.x + t * t * p2.x,
      u * u * p0.y + 2 * u * t * p1.y + t * t * p2.y
    ))
  }
  return points
}

/** Точки кубической кривой Безье (равномерно по параметру). */
function sampleCubicBezier(  p0: { x: number; y: number },
  p1: { x: number; y: number },
  p2: { x: number; y: number },
  p3: { x: number; y: number },
  steps: number
): { x: number; y: number }[] {
  const points: { x: number; y: number }[] = []
  for (let i = 0; i <= steps; i += 1) {
    const t = i / steps
    const u = 1 - t
    const w0 = u * u * u
    const w1 = 3 * u * u * t
    const w2 = 3 * u * t * t
    const w3 = t * t * t
    points.push(pointOf(
      p0.x * w0 + p1.x * w1 + p2.x * w2 + p3.x * w3,
      p0.y * w0 + p1.y * w1 + p2.y * w2 + p3.y * w3
    ))
  }
  return points
}

/**
 * Укорачивает путь в конце: последняя точка отступает назад по последнему
 * сегменту на `trim`. Линия заканчивается на краю кружка модуля, а не в его
 * центре — центр не перекрывается линией.
 */
function trimPathEnd(
  path: readonly { x: number; y: number }[],
  trim: number
): { x: number; y: number }[] {
  if (trim <= 0 || path.length < 2) return [...path]
  const last = path[path.length - 1]!
  const prev = path[path.length - 2]!
  const dx = last.x - prev.x
  const dy = last.y - prev.y
  const length = Math.hypot(dx, dy)
  if (length <= trim + 1) return [...path]
  const t = (length - trim) / length
  return [...path.slice(0, -1), pointOf(prev.x + dx * t, prev.y + dy * t)]
}

/** Делит путь на плечи суммарной длительностью durationSec, пропорционально длине. */
function legsFromPath(
  points: readonly { x: number; y: number }[],
  durationSec: number
): { readonly kind: PulseLegKind; readonly from: { x: number; y: number }; readonly to: { x: number; y: number }; readonly durationSec: number }[] {
  const lengths: number[] = []
  let total = 0
  for (let i = 1; i < points.length; i += 1) {
    const len = Math.max(
      1,
      Math.hypot(points[i]!.x - points[i - 1]!.x, points[i]!.y - points[i - 1]!.y)
    )
    lengths.push(len)
    total += len
  }
  return points.slice(1).map((to, index) => ({
    kind: 'agent_to_cluster',
    from: points[index]!,
    to,
    durationSec: Math.max(0.05, (lengths[index]! / total) * durationSec)
  }))
}

/**
 * Строит маршрут пульса для dispatch. Делегирование идёт через Королеву
 * (центр), файловый доступ — к конкретному модулю внутри кластера.
 */
export function buildJourney(
  dispatch: HoneycombPulseDispatch,
  layout: PulseCityLayout,
  routes?: ClusterAccessRoutes
): PulseJourney | null {
  const agent = layout.agents.find((a) => a.id === dispatch.agentId)
  if (!agent) return null
  const queen = pointOf(layout.centerX, layout.centerY)
  const travelTime = (path: readonly RoutePoint[]): number => routes?.spaceSpeed && routes.spaceSpeed > 0
    ? Math.max(PULSE_LEG_SECONDS, routeLength(path) / routes.spaceSpeed) : PULSE_LEG_SECONDS

  // На космической сцене маршруты уже содержат безопасные порты всех типов.
  // Пустой маршрут означает, что полёт пока закрыт, а не повод лететь к центру.
  if (routes?.spaceSpeed) {
    const path = routes.byDispatch.get(dispatch.id)
    if (!path || path.length < 2) return null
    const toQueen = dispatch.toNodeId === dispatch.cityId || dispatch.toNodeId === `${dispatch.cityId}:citadel`
    const kind = dispatch.pulseKind === 'task' ? 'queen_to_agent'
      : dispatch.pulseKind === 'file_access' && !toQueen ? 'agent_to_cluster' : 'agent_to_queen'
    const forward = legsFromPath(path, travelTime(path)).map(leg => ({ ...leg, kind } as const))
    const reverse = [...path].reverse()
    const backKind = toQueen ? 'queen_to_agent' : 'cluster_to_agent'
    const backward = dispatch.pulseKind === 'file_access'
      ? legsFromPath(reverse, travelTime(reverse)).map(leg => ({ ...leg, kind: backKind } as const)) : []
    return { dispatchId: dispatch.id, agentId: agent.id, role: agent.role, pulseKind: dispatch.pulseKind,
      path: [...path], legIndex: 0, legElapsedSec: 0, done: false, legs: [...forward, ...backward] }
  }

  if (dispatch.pulseKind === 'file_access') {
    const agentPoint = pointOf(agent.x, agent.y)
    const citadelNodeId = `${dispatch.cityId}:citadel`
    if (dispatch.toNodeId === dispatch.cityId || dispatch.toNodeId === citadelNodeId) {
      return {
        dispatchId: dispatch.id,
        agentId: agent.id,
        role: agent.role,
        pulseKind: dispatch.pulseKind,
        path: [agentPoint, queen],
        legIndex: 0,
        legElapsedSec: 0,
        done: false,
        legs: [
          { kind: 'agent_to_queen', from: agentPoint, to: queen, durationSec: travelTime([agentPoint, queen]) },
          { kind: 'queen_to_agent', from: queen, to: agentPoint, durationSec: travelTime([queen, agentPoint]) }
        ]
      }
    }

    // Маршрут берётся из общего набора (построен с учётом непересечения
    // всех линий); без набора — строится одиночно.
    const routed = routes?.byDispatch.get(dispatch.id)
    let forward: { x: number; y: number }[]
    if (routed) {
      forward = [...routed]
    } else {
      const cluster = resolveDispatchCluster(layout, dispatch)
      if (!cluster) return null
      const module = dispatchTargetModule(cluster, dispatch)
      const offset = module
        ? clusterModuleOffset(cluster, cluster.modules.indexOf(module))
        : { x: 0, y: 0 }
      forward = clusterAccessPath(
        layout,
        agent,
        cluster,
        { x: cluster.x + offset.x, y: cluster.y + offset.y },
        module?.id ?? null
      )
    }
    const backward = [...forward].reverse()
    return {
      dispatchId: dispatch.id,
      agentId: agent.id,
      role: agent.role,
      pulseKind: dispatch.pulseKind,
      path: forward,
      legIndex: 0,
      legElapsedSec: 0,
      done: false,
      legs: [
        ...legsFromPath(forward, travelTime(forward)).map((leg) => ({
          ...leg,
          kind: 'agent_to_cluster' as const
        })),
        ...legsFromPath(backward, travelTime(backward)).map((leg) => ({
          ...leg,
          kind: 'cluster_to_agent' as const
        }))
      ]
    }
  }

  const citadelNodeId = `${dispatch.cityId}:citadel`
  const fromQueen = dispatch.fromNodeId === dispatch.cityId || dispatch.fromNodeId === citadelNodeId
  const toQueen = dispatch.toNodeId === dispatch.cityId || dispatch.toNodeId === citadelNodeId
  const fromAgent = dispatch.fromNodeId === agent.id || dispatch.fromNodeId === agent.sectorId
  const toAgent = dispatch.toNodeId === agent.id || dispatch.toNodeId === agent.sectorId
  const agentPoint = pointOf(agent.x, agent.y)

  if (dispatch.pulseKind === 'task' && fromQueen && toAgent) {
    return oneWayJourney(dispatch, agent, queen, agentPoint, 'queen_to_agent', travelTime([queen, agentPoint]))
  }
  if (
    (dispatch.pulseKind === 'report' || dispatch.pulseKind === 'analysis' || dispatch.pulseKind === 'decision') &&
    fromAgent &&
    toQueen
  ) {
    return oneWayJourney(dispatch, agent, agentPoint, queen, 'agent_to_queen', travelTime([agentPoint, queen]))
  }
  return null
}

function oneWayJourney(
  dispatch: HoneycombPulseDispatch,
  agent: PulseCityLayout['agents'][number],
  from: { x: number; y: number },
  to: { x: number; y: number },
  kind: 'queen_to_agent' | 'agent_to_queen',
  durationSec = PULSE_LEG_SECONDS
): PulseJourney {
  return {
    dispatchId: dispatch.id,
    agentId: agent.id,
    role: agent.role,
    pulseKind: dispatch.pulseKind,
    path: [from, to],
    legIndex: 0,
    legElapsedSec: 0,
    done: false,
    legs: [{ kind, from, to, durationSec }]
  }
}

/**
 * Шаг конечного автомата пульсов. Возвращает id завершившихся dispatch'ей.
 *
 * Инварианты:
 * - пульс существует только для активных dispatch мира;
 * - при паузе время не движется;
 * - маршрут сохраняет направление backend dispatch;
 * - минимальная длительность плеча — PULSE_LEG_SECONDS;
 * - маршрут перестраивается, если кластер мигрировал.
 */
export function stepPulseJourneys(
  state: PulseJourneyState,
  world: HoneycombWorldState,
  layout: PulseCityLayout | readonly PulseCityLayout[],
  dtSec: number,
  timeScale: number,
  options: {
    readonly oneShot?: boolean;
    readonly onArrived?: (dispatchId: string) => void;
    /** Визуальный корабль должен достигнуть текущего порта/точки обхода до перехода. */
    readonly canAdvanceLeg?: (journey: PulseJourney) => boolean;
    /** Готовые маршруты (сцена строит их один раз на смену мира и передаёт сюда). */
    readonly routes?: ClusterAccessRoutes
    /** A ring is aligning before new file journeys begin; never discard completed IDs. */
    readonly deferFileAccessCityId?: string | undefined
  } = {}
): readonly string[] {
  const layouts: readonly PulseCityLayout[] = Array.isArray(layout) ? layout : [layout]
  const arrivals: string[] = []
  if (world.paused) {
    state.journeys.clear()
    state.completed.clear()
    return arrivals
  }

  const activeById = new Map(world.activeDispatches.map((d) => [d.id, d] as const))
  for (const existingId of state.journeys.keys()) {
    if (!activeById.has(existingId)) state.journeys.delete(existingId)
  }
  for (const completedId of state.completed) {
    if (!activeById.has(completedId)) state.completed.delete(completedId)
  }

  // Маршруты «агент → модуль»: либо переданы сценой, либо кешируются до смены
  // мира или раскладки; каждая линия обходит уже проведённые.
  let routes = options.routes
  if (!routes) {
    const primaryLayout = layouts[0]
    if (!primaryLayout) return arrivals
    if (!state.routes || state.routes.world !== world || state.routes.layout !== primaryLayout) {
      const byDispatch = new Map<string, readonly { x: number; y: number }[]>()
      const byAgent = new Map<string, readonly { x: number; y: number }[]>()
      for (const cityLayout of layouts) {
        const cityBundle = buildClusterAccessRoutes(world, cityLayout)
        for (const [k, v] of cityBundle.byDispatch) byDispatch.set(k, v)
        for (const [k, v] of cityBundle.byAgent) byAgent.set(k, v)
      }
      state.routes = { world, layout: primaryLayout, bundle: { byDispatch, byAgent } }
    }
    routes = state.routes.bundle
  }

  // Сначала обновляем движущиеся порты, затем проверяем физическое прибытие.
  // При перестройке маршрута позиции плеч обновляются,
  // прогресс плеча сохраняется (пульс «доезжает» до новой точки).
  // Индекс плеча зажимается под новую длину: после смены раскладки плеч
  // может стать меньше (дуга-обход сменилась прямой), иначе цикл падает.
  const refreshJourneys = (routeBundle: ClusterAccessRoutes): void => {
    for (const journey of state.journeys.values()) {
      const dispatch = activeById.get(journey.dispatchId)
      if (!dispatch || routeBundle.byDispatch.get(dispatch.id)?.length === 0 || (routeBundle.spaceSpeed && !routeBundle.byDispatch.has(dispatch.id))) continue
      const targetLayout =
        layouts.find((l) => l.city.id === dispatch.cityId) ??
        layouts.find((l) => l.agents.some((a) => a.id === dispatch.agentId))
      if (!targetLayout) continue
      const rebuilt = buildJourney(dispatch, targetLayout, routeBundle)
      if (rebuilt && rebuilt.legs.length > 0) {
        // The number of tangent segments can change as a planet moves. Preserve
        // normalized progress on the same outbound/return leg, rather than jumping.
        const currentKind = journey.legs[journey.legIndex]?.kind
        const oldLegs = journey.legs.filter(leg => leg.kind === currentKind)
        const before = journey.legs.slice(0, journey.legIndex).filter(leg => leg.kind === currentKind)
        const oldDuration = oldLegs.reduce((sum, leg) => sum + leg.durationSec, 0)
        const progress = oldDuration > 0
          ? Math.min(1, (before.reduce((sum, leg) => sum + leg.durationSec, 0) + journey.legElapsedSec) / oldDuration)
          : 0
        const newDuration = rebuilt.legs.filter(leg => leg.kind === currentKind).reduce((sum, leg) => sum + leg.durationSec, 0)
        journey.legs = rebuilt.legs
        journey.path = [...rebuilt.path]
        if (newDuration > 0) {
          let remaining = progress * newDuration
          for (let i = 0; i < rebuilt.legs.length; i++) {
            const leg = rebuilt.legs[i]!
            if (leg.kind !== currentKind) continue
            journey.legIndex = i
            journey.legElapsedSec = Math.min(remaining, leg.durationSec)
            if (remaining <= leg.durationSec) break
            remaining -= leg.durationSec
          }
        } else {
          journey.legIndex = 0
          journey.legElapsedSec = 0
        }
      }
    }
  }
  if (options.canAdvanceLeg) refreshJourneys(routes)

  const scale = Math.min(20, Math.max(1, timeScale))
  for (const dispatch of world.activeDispatches) {
    if (options.oneShot && state.completed.has(dispatch.id)) continue
    if (routes.spaceSpeed && !routes.byDispatch.has(dispatch.id)) {
      // Адресат больше не разрешается в текущем снимке мира.
      state.journeys.delete(dispatch.id)
      continue
    }
    if (routes.byDispatch.get(dispatch.id)?.length === 0) continue
    let journey = state.journeys.get(dispatch.id)
    if (!journey) {
      if (options.deferFileAccessCityId === dispatch.cityId && dispatch.pulseKind === 'file_access') continue
      const targetLayout =
        layouts.find((l) => l.city.id === dispatch.cityId) ??
        layouts.find((l) => l.agents.some((a) => a.id === dispatch.agentId))
      if (!targetLayout) continue
      const built = buildJourney(dispatch, targetLayout, routes)
      if (!built) continue
      state.journeys.set(dispatch.id, built)
      journey = built
    }

    if (journey.done) continue
    if (journey.legs.length === 0) continue

    journey.legElapsedSec += dtSec * scale
    while (journey.legElapsedSec >= journey.legs[journey.legIndex]!.durationSec) {
      if (options.canAdvanceLeg && !options.canAdvanceLeg(journey)) {
        journey.legElapsedSec = journey.legs[journey.legIndex]!.durationSec
        break
      }
      journey.legElapsedSec -= journey.legs[journey.legIndex]!.durationSec
      if (journey.legIndex + 1 < journey.legs.length) {
        journey.legIndex += 1
      } else {
        // Полный цикл «туда-обратно» пройден.
        if (options.oneShot) {
          journey.done = true
          state.journeys.delete(dispatch.id)
          state.completed.add(dispatch.id)
          options.onArrived?.(dispatch.id)
        } else {
          // Циклический режим (Studio): пульс идёт снова «туда».
          journey.legIndex = 0
          journey.legElapsedSec = 0
        }
        arrivals.push(dispatch.id)
        break
      }
    }
  }

  if (!options.canAdvanceLeg) refreshJourneys(routes)
  return arrivals
}

/** Только видимая позиция рядом с концом текущего плеча считается прибытием. */
export function spaceFlightReachedLeg(journey: PulseJourney, pose: RoutePoint | undefined): boolean {
  const leg = journey.legs[journey.legIndex]
  return !!leg && !!pose && Math.hypot(pose.x - leg.to.x, pose.y - leg.to.y) <= 5
}

/** Позиция пульса на текущем плече (0..1) для отрисовки. */
export function journeyPulsePose(
  journey: PulseJourney
): { x: number; y: number; from: { x: number; y: number }; to: { x: number; y: number } } | null {
  const leg = journey.legs[journey.legIndex]
  if (!leg || journey.done) return null
  const t = Math.min(1, Math.max(0, journey.legElapsedSec / leg.durationSec))
  return {
    x: leg.from.x + (leg.to.x - leg.from.x) * t,
    y: leg.from.y + (leg.to.y - leg.from.y) * t,
    from: leg.from,
    to: leg.to
  }
}

/** Линия, подсвечиваемая активным пульсом (для отрисовки соединений). */
export function journeyActiveLine(journey: PulseJourney): { x1: number; y1: number; x2: number; y2: number } | null {
  const leg = journey.legs[journey.legIndex]
  if (!leg || journey.done) return null
  return { x1: leg.from.x, y1: leg.from.y, x2: leg.to.x, y2: leg.to.y }
}

export type { PulseClusterNode }

/** Точки следа от головы импульса назад по уже пройденным участкам. */
export function journeyTrail(
  journey: Pick<PulseJourney, 'legs' | 'legIndex'>,
  head: { x: number; y: number },
  limit: number
): { x: number; y: number; opacity: number }[] {
  const points = [{ x: head.x, y: head.y, opacity: 1 }]
  let remaining = limit
  for (let i = journey.legIndex; i >= 0 && remaining > 0; i -= 1) {
    const end = points[points.length - 1]!
    const start = journey.legs[i]!.from
    const dx = start.x - end.x
    const dy = start.y - end.y
    const length = Math.hypot(dx, dy)
    if (length === 0) continue
    const fraction = Math.min(1, remaining / length)
    remaining -= Math.min(remaining, length)
    points.push({ x: end.x + dx * fraction, y: end.y + dy * fraction, opacity: remaining / limit })
  }
  return points
}
