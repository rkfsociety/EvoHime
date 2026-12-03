import { describe, expect, it } from 'vitest'

import {
  PULSE_MODULE_RADIUS,
  buildPulseLayout,
  clusterModuleOffset
} from '../src/renderer/src/components/hive'
import {
  buildClusterAccessRoutes,
  buildJourney,
  createPulseJourneyState,
  stepPulseJourneys
} from '../src/renderer/src/components/hive'
import { buildHoneycombStudioWorld } from '../src/renderer/src/hive-studio-simulation'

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

function segmentsCross(a1, a2, b1, b2): boolean {
  const side = (p1, p2, p) => (p2.x - p1.x) * (p.y - p1.y) - (p2.y - p1.y) * (p.x - p1.x)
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

/**
 * Главный инвариант сцены: линии не пересекаются ни при каком числе агентов.
 * Проверяет для всех количеств агентов и зёрен перестройки:
 * - линии «агент → модуль» не заходят в чужие кластеры;
 * - не задевают чужие кружки-модули (включая соседние в своём кластере);
 * - не пересекают чужие лучи «королева ↔ агент»;
 * - не пересекают друг друга.
 */
describe('маршруты линий «агент → модуль» без пересечений', () => {
  it('линии чисты для всех чисел агентов и зёрен перестройки', () => {
    let checkedTrips = 0
    for (let agentCount = 1; agentCount <= 16; agentCount += 1) {
      for (let remodelSeed = 0; remodelSeed < 6; remodelSeed += 1) {
        const world = buildHoneycombStudioWorld({
          stage: 'pipeline',
          paused: false,
          primaryProjectConfigured: true,
          projectCount: 1,
          agentCount,
          remodelSeed
        })
        const layout = buildPulseLayout(world)
        const routes = buildClusterAccessRoutes(world, layout.primary)
        const primary = layout.primary
        const queen = { x: primary.centerX, y: primary.centerY }

        for (const dispatch of world.activeDispatches) {
          if (dispatch.pulseKind !== 'file_access') continue
          const path = routes.byDispatch.get(dispatch.id)
          expect(path).toBeDefined()
          if (!path) continue
          checkedTrips += 1

          const ownCluster = primary.clusters.find((c) =>
            c.modules.some((m) => m.id === dispatch.toNodeId)
          )
          expect(ownCluster).toBeDefined()

          for (let i = 1; i < path.length; i += 1) {
            const from = path[i - 1]!
            const to = path[i]!
            for (const cluster of primary.clusters) {
              if (cluster.id === ownCluster!.id) continue
              const distance = pointSegmentDistance(
                { x: cluster.x, y: cluster.y },
                from,
                to
              )
              expect(distance).toBeGreaterThanOrEqual(cluster.radius + 12 - 1e-6)
            }
            for (const cluster of primary.clusters) {
              cluster.modules.forEach((module, index) => {
                if (module.id === dispatch.toNodeId) return
                const offset = clusterModuleOffset(cluster, index)
                const distance = pointSegmentDistance(
                  { x: cluster.x + offset.x, y: cluster.y + offset.y },
                  from,
                  to
                )
                expect(distance).toBeGreaterThanOrEqual(PULSE_MODULE_RADIUS + 6 - 1e-6)
              })
            }
            for (const other of primary.agents) {
              if (other.id === dispatch.agentId) continue
              expect(
                segmentsCross(from, to, queen, { x: other.x, y: other.y })
              ).toBe(false)
            }
          }

          // Конец пути — у кружка целевого модуля.
          const module = ownCluster!.modules.find((m) => m.id === dispatch.toNodeId)
          if (module) {
            const offset = clusterModuleOffset(ownCluster!, ownCluster!.modules.indexOf(module))
            const end = path[path.length - 1]!
            const distance = Math.hypot(
              end.x - (ownCluster!.x + offset.x),
              end.y - (ownCluster!.y + offset.y)
            )
            expect(distance).toBeLessThanOrEqual(PULSE_MODULE_RADIUS + 4)
          }
        }

        // Линии разных агентов не пересекаются между собой.
        const paths = [...routes.byDispatch.values()]
        for (let i = 0; i < paths.length; i += 1) {
          for (let j = i + 1; j < paths.length; j += 1) {
            for (let a = 1; a < paths[i]!.length; a += 1) {
              for (let b = 1; b < paths[j]!.length; b += 1) {
                expect(
                  segmentsCross(
                    paths[i]![a - 1]!,
                    paths[i]![a]!,
                    paths[j]![b - 1]!,
                    paths[j]![b]!
                  )
                ).toBe(false)
              }
            }
          }
        }
      }
    }
    // Проверка действительно покрывает поездки, а не проходит впустую.
    expect(checkedTrips).toBeGreaterThan(100)
  })

  it('пульсы едут по общим маршрутам и доходят до модуля и обратно', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 9,
      remodelSeed: 2
    })
    const layout = buildPulseLayout(world)
    const state = createPulseJourneyState()
    for (let step = 0; step < 600; step += 1) {
      stepPulseJourneys(state, world, layout.primary, 1 / 60, 1)
    }
    // За 10 секунд циклические пульсы не исчезают и не застревают.
    expect(state.journeys.size).toBeGreaterThan(0)
    for (const dispatch of world.activeDispatches) {
      if (dispatch.cargo !== 'file_access') continue
      const journey = buildJourney(dispatch, layout.primary)
      expect(journey).not.toBeNull()
      expect(journey!.legs.length).toBeGreaterThan(0)
      expect(Number.isFinite(journey!.legs[0]!.durationSec)).toBe(true)
    }
  })
})
