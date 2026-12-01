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
import { resolveDispatchCluster } from './pulse-layout'

/** Минимальная длительность одного плеча пульса, секунд. */
export const PULSE_LEG_SECONDS = 1

export type PulseLegKind = 'queen_to_agent' | 'agent_to_queen' | 'agent_to_cluster' | 'cluster_to_agent'

export interface PulseJourney {
  readonly dispatchId: string
  readonly agentId: string
  readonly role: string
  readonly cargo: string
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
 * Строит маршрут пульса для dispatch. Делегирование идёт через Королеву
 * (центр), файловый доступ — напрямую к кластеру модуля.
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
    return {
      dispatchId: dispatch.id,
      agentId: agent.id,
      role: agent.role,
      cargo: dispatch.cargo,
      legIndex: 0,
      legElapsedSec: 0,
      done: false,
      legs: [
        {
          kind: 'agent_to_cluster',
          from: pointOf(agent.x, agent.y),
          to: pointOf(cluster.x, cluster.y),
          durationSec: PULSE_LEG_SECONDS
        },
        {
          kind: 'cluster_to_agent',
          from: pointOf(cluster.x, cluster.y),
          to: pointOf(agent.x, agent.y),
          durationSec: PULSE_LEG_SECONDS
        }
      ]
    }
  }

  return {
    dispatchId: dispatch.id,
    agentId: agent.id,
    role: agent.role,
    cargo: dispatch.cargo,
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
  for (const journey of state.journeys.values()) {
    const dispatch = activeById.get(journey.dispatchId)
    if (!dispatch) continue
    const rebuilt = buildJourney(dispatch, layout)
    if (rebuilt) {
      journey.legs = rebuilt.legs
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
