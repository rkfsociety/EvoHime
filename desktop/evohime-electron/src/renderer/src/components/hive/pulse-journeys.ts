/**
 * Движок пульсов — информация, визуально идущая по линиям сцены.
 *
 * Каждая активная операция Улья (dispatch) — это пульс, идущий по линии:
 * - делегирование: Королева → агент (1 c), затем агент → Королева (1 c);
 * - файловый доступ: агент → кластер (1 c), затем кластер → агент (1 c).
 *
 * Минимальное время одного плеча — ровно 1 секунда, полный цикл
 * «туда-сюда» — 2 секунды. Пока dispatch активен в мире, пульс идёт
 * циклами; в одноразовом режиме (live-данные с `oneShotDispatches`)
 * после полного цикла «туда-обратно» пульс завершается и сообщает
 * о прибытии. При паузе пульсы замирают.
 */

import type { HoneycombVehicleDispatch, HoneycombWorldState } from '@shared/hive-city-map'
import type { PulseCityLayout, PulseClusterNode } from './pulse-layout'
import { PULSE_MODULE_RADIUS, clusterModuleOffset, dispatchTargetModule, resolveDispatchCluster } from './pulse-layout'

/** Минимальная длительность одного плеча пульса, секунд. */
export const PULSE_LEG_SECONDS = 1

export type PulseLegKind = 'queen_to_agent' | 'agent_to_queen' | 'agent_to_cluster' | 'cluster_to_agent'

export interface PulseJourney {
  readonly dispatchId: string
  readonly agentId: string
  readonly role: string
  readonly cargo: string
  /** Полный путь направления «туда» (для отрисовки статичной линии). */
  path: { x: number; y: number }[]
  /** Индекс текущего плеча: 0 — «туда», 1 — «обратно». */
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
}

export function createPulseJourneyState(): PulseJourneyState {
  return { journeys: new Map(), completed: new Set() }
}

function pointOf(x: number, y: number): { x: number; y: number } {
  return { x, y }
}

/**
 * Путь «агент → кластер». Конечная точка — кружок конкретного модуля внутри
 * кластера (линия заходит внутрь кластера до края кружка модуля, с зазором).
 * Прямая линия — если она ничего не пересекает (чужие лучи «королева ↔ агент»
 * и чужие кластеры); иначе — плавная дуга: сплайн от луча агента с доворотом
 * на орбиту кластера и проход по орбите к углу кластера (пересечений дуга
 * не создаёт: у каждой группы агентов — свой угловой промежуток, кластеры
 * ставятся в промежутки групп).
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
  target: { x: number; y: number } = { x: cluster.x, y: cluster.y }
): { x: number; y: number }[] {
  const straight = [pointOf(agent.x, agent.y), pointOf(target.x, target.y)]
  if (!accessPathBlocked(layout, agent, cluster, straight[0]!, straight[1]!)) {
    return straight
  }
  const tau = Math.PI * 2
  let delta = (cluster.angle - agent.angle) % tau
  if (delta > Math.PI) delta -= tau
  if (delta < -Math.PI) delta += tau
  const orbit = cluster.orbitRadius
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
    14
  )
  if (Math.abs(delta) > 1e-3) {
    const steps = Math.max(2, Math.ceil(Math.abs(delta) / 0.12))
    for (let i = 1; i <= steps; i += 1) {
      const angle = agent.angle + delta * (i / steps)
      points.push(pointOf(Math.cos(angle) * orbit, Math.sin(angle) * orbit))
    }
    points.push(pointOf(target.x, target.y))
  } else {
    points.push(pointOf(target.x, target.y))
  }
  return points
}

/**
 * Пересекает ли прямая «агент → кластер» чужие пути: лучи «королева ↔ агент»
 * других агентов и круги чужих кластеров. Касания в общих концах и старт на
 * собственном луче пересечением не считаются.
 */
function accessPathBlocked(
  layout: PulseCityLayout,
  agent: { id: string },
  cluster: { id: string; radius: number },
  from: { x: number; y: number },
  to: { x: number; y: number }
): boolean {
  const queen = pointOf(layout.centerX, layout.centerY)
  for (const other of layout.agents) {
    if (other.id === agent.id) continue
    if (
      segmentsCross(from, to, queen, pointOf(other.x, other.y))
    ) {
      return true
    }
  }
  for (const otherCluster of layout.clusters) {
    if (otherCluster.id === cluster.id) continue
    const distance = pointSegmentDistance(
      pointOf(otherCluster.x, otherCluster.y),
      from,
      to
    )
    if (distance < otherCluster.radius + 12) return true
  }
  return false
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

/** Точки кубической кривой Безье (равномерно по параметру). */
function sampleCubicBezier(
  p0: { x: number; y: number },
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

/** Делит путь на плечи суммарной длительностью durationSec, пропорционально длине. */function legsFromPath(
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
  dispatch: HoneycombVehicleDispatch,
  layout: PulseCityLayout
): PulseJourney | null {
  const agent = layout.agents.find((a) => a.id === dispatch.agentId)
  if (!agent) return null
  const queen = pointOf(layout.centerX, layout.centerY)

  if (dispatch.cargo === 'file_access') {
    const cluster = resolveDispatchCluster(layout, dispatch)
    if (!cluster) return null
    // Линия ведёт к конкретному модулю внутри кластера; если модуль
    // определить не удалось — к центру кластера (как раньше).
    const module = dispatchTargetModule(cluster, dispatch)
    const target = module
      ? clusterModuleOffset(cluster, cluster.modules.indexOf(module))
      : { x: 0, y: 0 }
    const trim = module ? PULSE_MODULE_RADIUS + 3 : 0
    const forward = trimPathEnd(
      clusterAccessPath(layout, agent, cluster, {
        x: cluster.x + target.x,
        y: cluster.y + target.y
      }),
      trim
    )
    const backward = [...forward].reverse()
    return {
      dispatchId: dispatch.id,
      agentId: agent.id,
      role: agent.role,
      cargo: dispatch.cargo,
      path: forward,
      legIndex: 0,
      legElapsedSec: 0,
      done: false,
      legs: [
        ...legsFromPath(forward, PULSE_LEG_SECONDS).map((leg) => ({
          ...leg,
          kind: 'agent_to_cluster' as const
        })),
        ...legsFromPath(backward, PULSE_LEG_SECONDS).map((leg) => ({
          ...leg,
          kind: 'cluster_to_agent' as const
        }))
      ]
    }
  }

  return {
    dispatchId: dispatch.id,
    agentId: agent.id,
    role: agent.role,
    cargo: dispatch.cargo,
    path: [queen, pointOf(agent.x, agent.y)],
    legIndex: 0,
    legElapsedSec: 0,
    done: false,
    legs: [
      {
        kind: 'queen_to_agent',
        from: queen,
        to: pointOf(agent.x, agent.y),
        durationSec: PULSE_LEG_SECONDS
      },
      {
        kind: 'agent_to_queen',
        from: pointOf(agent.x, agent.y),
        to: queen,
        durationSec: PULSE_LEG_SECONDS
      }
    ]
  }
}

/**
 * Шаг конечного автомата пульсов. Возвращает id завершившихся
 * dispatch'ей (полный цикл «туда-обратно» пройден).
 *
 * Инварианты:
 * - пульс существует только для активных dispatch мира;
 * - при паузе время не движется;
 * - минимальная длительность плеча — PULSE_LEG_SECONDS (1 секунда);
 * - маршрут перестраивается, если кластер мигрировал.
 */
export function stepPulseJourneys(
  state: PulseJourneyState,
  world: HoneycombWorldState,
  layout: PulseCityLayout,
  dtSec: number,
  timeScale: number,
  options: { readonly oneShot?: boolean; readonly onArrived?: (dispatchId: string) => void } = {}
): readonly string[] {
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

  const scale = Math.min(20, Math.max(1, timeScale))
  for (const dispatch of world.activeDispatches) {
    if (options.oneShot && state.completed.has(dispatch.id)) continue
    let journey = state.journeys.get(dispatch.id)
    if (!journey) {
      const built = buildJourney(dispatch, layout)
      if (!built) continue
      state.journeys.set(dispatch.id, built)
      journey = built
    }

    if (journey.done) continue
    if (journey.legs.length === 0) continue

    journey.legElapsedSec += dtSec * scale
    while (journey.legElapsedSec >= journey.legs[journey.legIndex]!.durationSec) {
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

  // Перестройка маршрута при миграции кластера: позиции плеч обновляются,
  // прогресс плеча сохраняется (пульс «доезжает» до новой точки).
  // Индекс плеча зажимается под новую длину: после смены раскладки плеч
  // может стать меньше (дуга-обход сменилась прямой), иначе цикл падает.
  for (const journey of state.journeys.values()) {
    const dispatch = activeById.get(journey.dispatchId)
    if (!dispatch) continue
    const rebuilt = buildJourney(dispatch, layout)
    if (rebuilt && rebuilt.legs.length > 0) {
      journey.legs = rebuilt.legs
      journey.path = [...rebuilt.path]
      if (journey.legIndex >= rebuilt.legs.length) {
        journey.legIndex = rebuilt.legs.length - 1
        journey.legElapsedSec = 0
      }
    }
  }

  return arrivals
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
