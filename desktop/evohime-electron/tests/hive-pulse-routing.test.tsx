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
import { acceptsCrossingRefinement, chooseOrbitAlignment, clusterAccessPath, ellipticRelayPaths, journeyTrail, routeCirclePenetration, routeCrossingCount, routeObstacleGeometry, roundRouteCorners, spaceFlightPath, separateSpaceFlight, smoothSpaceFlight, buildCosmicFlightRoutes, spaceFlightObstacles, spaceFlightReachedLeg, journeyPulsePose, type SpaceFlightObstacle } from '../src/renderer/src/components/hive/pulse-journeys'
import { agentOrbitRole, buildCosmicAgentOrbits, cosmicPlanetRadius, dispatchTargetModule, easeCosmicAgentPosition, fileSatelliteOffset, orbitalModulePosition, resolveDispatchCluster, rotatePulseCity, rotatePulseAgents, rotateCosmicSectors, type PulseAgentNode } from '../src/renderer/src/components/hive/pulse-layout'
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

describe('направление пульса соответствует реальному dispatch', () => {
  it('показывает вызов Королевы к агенту и отдельный ответ агента', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 2,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world).primary
    const agent = layout.agents[0]!
    const queen = { x: layout.centerX, y: layout.centerY }
    const citadelId = `${layout.city.id}:citadel`
    const taskDispatch = {
      id: 'real-task-dispatch',
      cityId: layout.city.id,
      agentId: agent.id,
      role: 'executor' as const,
      pulseKind: 'task' as const,
      fromNodeId: citadelId,
      toNodeId: agent.sectorId,
      startedAtMs: 1_700_000_001_000
    }

    const taskJourney = buildJourney(taskDispatch, layout)
    expect(taskJourney?.legs).toHaveLength(1)
    expect(taskJourney?.legs[0]).toMatchObject({
      kind: 'queen_to_agent',
      from: queen,
      to: { x: agent.x, y: agent.y }
    })

    const reportJourney = buildJourney({
      ...taskDispatch,
      id: 'real-report-dispatch',
      pulseKind: 'report',
      fromNodeId: agent.sectorId,
      toNodeId: citadelId
    }, layout)
    expect(reportJourney?.legs).toHaveLength(1)
    expect(reportJourney?.legs[0]).toMatchObject({
      kind: 'agent_to_queen',
      from: { x: agent.x, y: agent.y },
      to: queen
    })
  })

  it('не выдумывает маршрут, если узлы dispatch противоречат его типу', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 2,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world).primary
    const agent = layout.agents[0]!

    expect(buildJourney({
      id: 'contradictory-dispatch',
      cityId: layout.city.id,
      agentId: agent.id,
      role: 'executor',
      pulseKind: 'task',
      fromNodeId: agent.sectorId,
      toNodeId: agent.sectorId,
      startedAtMs: 1_700_000_001_000
    }, layout)).toBeNull()
  })

  it('показывает чтение корня проекта через Цитадель', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 2,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world).primary
    const agent = layout.agents[0]!
    const queen = { x: layout.centerX, y: layout.centerY }
    const citadelId = `${layout.city.id}:citadel`
    const journey = buildJourney({
      id: 'real-workspace-read',
      cityId: layout.city.id,
      agentId: agent.id,
      role: 'executor',
      pulseKind: 'file_access',
      fromNodeId: agent.sectorId,
      toNodeId: citadelId,
      filePath: 'workspace',
      accessKind: 'read',
      startedAtMs: 1_700_000_001_000
    }, layout)

    expect(journey?.legs.map((leg) => leg.kind)).toEqual(['agent_to_queen', 'queen_to_agent'])
    expect(journey?.legs[0]?.from).toEqual({ x: agent.x, y: agent.y })
    expect(journey?.legs[0]?.to).toEqual(queen)
  })

  it('studio-конвейер задаёт endpoints по направлению реальных типов dispatch', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 8,
      remodelSeed: 1
    })
    const sceneLayout = buildPulseLayout(world)
    const layouts = [sceneLayout.primary, ...sceneLayout.secondary]
    const byCity = new Map(layouts.map((layout) => [layout.city.id, layout] as const))

    for (const dispatch of world.activeDispatches) {
      const layout = byCity.get(dispatch.cityId)
      expect(layout).toBeDefined()
      expect(buildJourney(dispatch, layout!)).not.toBeNull()
    }
  })
})

/**
 * Главный инвариант сцены: линии не пересекаются ни при каком числе агентов.
 * Проверяет для всех количеств агентов и зёрен перестройки:
 * - линии «агент → модуль» не заходят в чужие кластеры;
 * - не задевают чужие кружки-модули (включая соседние в своём кластере);
 * - не пересекают чужие лучи «королева ↔ агент»;
 * - не пересекают друг друга.
 */
describe('module slots stay stable only in the cosmic renderer', () => {
  it('preserves legacy relay slot order and sorts actual cosmic satellite IDs across polls', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 16, remodelSeed: 0
    })
    const city = world.cities[0]!
    const reversed = { ...world, cities: [{ ...city, modules: [...city.modules].reverse() }] }
    const moduleIds = (layout: ReturnType<typeof buildPulseLayout>['primary']) =>
      new Map(layout.clusters.map(cluster => [cluster.id, cluster.modules.map(module => module.id)]))
    const legacy = buildPulseLayout(reversed).primary
    const originalLegacy = buildPulseLayout(world).primary
    const legacySlots = moduleIds(legacy)
    expect(originalLegacy.clusters.some(cluster => cluster.modules.length > 1)).toBe(true)
    for (const cluster of originalLegacy.clusters) {
      expect(legacySlots.get(cluster.id)).toEqual(cluster.modules.map(module => module.id).reverse())
    }
    const cosmic = (state: typeof world) => buildPulseLayout(state, false, true, true, 1.8, true).primary
    expect(moduleIds(cosmic(reversed))).toEqual(moduleIds(cosmic(world)))
    for (const ids of moduleIds(cosmic(world)).values()) {
      expect(ids).toEqual([...ids].sort())
    }
  })
})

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
                const obstacleCenter = { x: cluster.x + offset.x, y: cluster.y + offset.y }
                const context = [
                  `agentCount=${agentCount}`,
                  `remodelSeed=${remodelSeed}`,
                  `dispatch=${dispatch.id}`,
                  `target=${dispatch.toNodeId}`,
                  `obstacle=${module.id}`,
                  `segment=${i}`,
                  `from=${JSON.stringify(from)}`,
                  `to=${JSON.stringify(to)}`,
                  `obstacleCenter=${JSON.stringify(obstacleCenter)}`
                ].join(', ')
                expect(distance, context).toBeGreaterThanOrEqual(
                  PULSE_MODULE_RADIUS + 6 - 1e-6
                )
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

it('след огибает поворот, пропускает нулевой отрезок и затухает по длине пути', () => {
  const origin = { x: 0, y: 0 }
  const corner = { x: 20, y: 0 }
  const head = { x: 20, y: 5 }
  const leg = { kind: 'agent_to_cluster', durationSec: 1 } as const
  const journey = {
    legIndex: 2,
    legs: [
      { ...leg, from: origin, to: corner },
      { ...leg, from: corner, to: corner },
      { ...leg, from: corner, to: { x: 20, y: 10 } }
    ]
  }
  expect(journeyTrail(journey, head, 10)).toEqual([
    { ...head, opacity: 1 },
    { ...corner, opacity: 0.5 },
    { x: 15, y: 0, opacity: 0 }
  ])
  expect(journeyTrail(journey, head, 0)).toEqual([{ ...head, opacity: 1 }])
})


describe('constellation routes', () => {
  const world = buildHoneycombStudioWorld({ stage: 'pipeline', paused: false,
    primaryProjectConfigured: true, projectCount: 1, agentCount: 1, remodelSeed: 0 })
  const base = buildPulseLayout(world, false, true, true).primary
  const agent = { ...base.agents[0]!, x: 120, y: 0, angle: 0 }

  it('uses the shorter straight lane when no actual obstacle exists', () => {
    const cluster = { ...base.clusters[0]!, x: 260, y: 40, angle: Math.atan2(40, 260),
      orbitRadius: Math.hypot(260, 40), radius: 45, modules: [] }
    const layout = { ...base, agents: [agent], clusters: [cluster] }
    expect(clusterAccessPath(layout, agent, cluster)).toEqual([{ x: 120, y: 0 }, { x: 260, y: 40 }])
  })

  it('takes a lane around the queen instead of crossing the core', () => {
    const cluster = { ...base.clusters[0]!, x: -260, y: 0, angle: Math.PI,
      orbitRadius: 260, radius: 45, modules: [] }
    const layout = { ...base, agents: [agent], clusters: [cluster] }
    const route = clusterAccessPath(layout, agent, cluster)
    expect(route.length).toBeGreaterThan(2)
    expect(route[0]).toEqual({ x: 120, y: 0 })
    expect(route.at(-1)).toEqual({ x: -260, y: 0 })
    for (let i = 1; i < route.length; i += 1) {
      expect(pointSegmentDistance({ x: base.centerX, y: base.centerY }, route[i - 1]!, route[i]!))
        .toBeGreaterThanOrEqual(base.queenRadius * 1.35 + 6 - 1e-6)
    }
  })
})


describe('visual orbit alignment', () => {
  const world = buildHoneycombStudioWorld({ stage: 'pipeline', paused: false,
    primaryProjectConfigured: true, projectCount: 1, agentCount: 1, remodelSeed: 0 })
  const base = buildPulseLayout(world, false, true, true).primary
  const agent = { ...base.agents[0]!, x: 120, y: 0, angle: 0 }
  const module = base.clusters[0]!.modules[0]!
  const target = { ...base.clusters[0]!, x: -260, y: 0, radius: 45, angle: Math.PI, orbitRadius: 260, modules: [module] }
  const other = { ...base.clusters[1]!, x: 0, y: 320, radius: 45, angle: Math.PI / 2, orbitRadius: 320, modules: [] }
  const layout = { ...base, agents: [agent], clusters: [target, other], orbitStretch: { x: 1, y: 1 } }
  const dispatch = { id: 'real-orbit-read', cityId: layout.city.id, agentId: agent.id, role: 'executor' as const,
    pulseKind: 'file_access' as const, fromNodeId: agent.sectorId, toNodeId: module.id, startedAtMs: 1_700_000_001_000 }
  const active = { ...world, activeDispatches: [dispatch] }

  it('turns the module orbit only for a verified shorter actual route', () => {
    const result = chooseOrbitAlignment(layout, active, 0)
    expect(result).not.toBeNull()
    expect(result!.nextLength).toBeLessThan(result!.previousLength * 0.92)
    const turned = rotatePulseCity(layout, result!.phase)
    expect(turned.agents).toEqual(layout.agents)
    expect(turned.clusters.map((entry) => entry.id)).toEqual(layout.clusters.map((entry) => entry.id))
    expect(turned.clusters[0]!.x).toBeCloseTo(260)
    expect(chooseOrbitAlignment(layout, active, result!.phase)).toBeNull()
  })

  it('does not drop completed IDs or start a new file pulse while targets rotate', () => {
    const state = createPulseJourneyState()
    const done = { ...dispatch, id: 'already-arrived' }
    state.completed.add(done.id)
    const snapshot = { ...world, activeDispatches: [dispatch, done] }
    stepPulseJourneys(state, snapshot, layout, 0.01, 1, { oneShot: true, deferFileAccessCityId: layout.city.id })
    expect(state.completed.has(done.id)).toBe(true)
    expect(state.journeys.has(dispatch.id)).toBe(false)
    stepPulseJourneys(state, snapshot, layout, 0.01, 1, { oneShot: true })
    expect(state.journeys.has(dispatch.id)).toBe(true)
    expect(state.journeys.has(done.id)).toBe(false)
  })
})

describe('shared ellipse transit lane', () => {
  it('uses the same exact junctions in a translated, stretched city', () => {
    const world = buildHoneycombStudioWorld({ stage: 'pipeline', paused: false,
      primaryProjectConfigured: true, projectCount: 1, agentCount: 2, remodelSeed: 0 })
    const base = buildPulseLayout(world, false, true, true).primary
    const cx = 210, cy = -120
    const a = { ...base.agents[0]!, x: cx - 180, y: cy, angle: Math.PI }
    const b = { ...base.agents[1]!, x: cx + 180 * Math.cos(5 * Math.PI / 4),
      y: cy + 100 * Math.sin(5 * Math.PI / 4), angle: 5 * Math.PI / 4 }
    const cluster = { ...base.clusters[0]!, x: cx + 540, y: cy,
      radius: 40, angle: 0, orbitRadius: 540 }
    const layout = { ...base, centerX: cx, centerY: cy, cityBlocks: true,
      agents: [a, b], clusters: [cluster], orbitStretch: { x: 1.8, y: 1 } }
    const first = ellipticRelayPaths(layout, a, cluster, cluster)[0]!
    const second = ellipticRelayPaths(layout, b, cluster, cluster)[0]!
    expect(first[0]).toEqual({ x: a.x, y: a.y })
    expect(second[0]).toEqual({ x: b.x, y: b.y })
    expect(first.at(-1)).toEqual({ x: cluster.x, y: cluster.y })
    expect(first.at(-2)).toEqual(second.at(-2))
    expect(first.slice(1, -1)).toContainEqual(second[1])
    expect(first.length).toBeLessThanOrEqual(39)
    for (const p of [...first.slice(1, -1), ...second.slice(1, -1)]) {
      expect(Math.hypot((p.x - cx) / 1.8, p.y - cy)).toBeCloseTo(178, 8)
    }
    const narrow = { ...layout, clusters: [{ ...cluster, x: cx + 180 }] }
    expect(ellipticRelayPaths(narrow, a, narrow.clusters[0]!, cluster)).toEqual([])
  })
})

describe('cached collision geometry', () => {
  it('keeps the original circle clearance for diagonal, tangent and degenerate segments', () => {
    const segments = [
      [{ x: 0, y: 0 }, { x: 100, y: 100 }],
      [{ x: 0, y: 0 }, { x: 100, y: 0 }],
      [{ x: -40, y: 80 }, { x: -40, y: 80 }],
      [{ x: 71.2, y: -19.3 }, { x: -13.1, y: 111.5 }]
    ] as const
    for (const [from, to] of segments) {
      for (let x = -80; x <= 180; x += 17) {
        for (let y = -80; y <= 180; y += 13) {
          const center = { x, y }
          const radius = 18
          expect(routeCirclePenetration({ center, radius }, from, to))
            .toBeCloseTo(Math.max(0, radius - pointSegmentDistance(center, from, to)), 10)
        }
      }
    }
    expect(routeCirclePenetration({ center: { x: 10, y: 18 }, radius: 18 },
      { x: 0, y: 0 }, { x: 20, y: 0 })).toBe(0)
    expect(routeCirclePenetration({ center: { x: 10, y: 18 - 0.00001 }, radius: 18 },
      { x: 0, y: 0 }, { x: 20, y: 0 })).toBeCloseTo(0.00001, 10)
  })

  it('reuses absolute module centers only for the same immutable layout', () => {
    const world = buildHoneycombStudioWorld({ stage: 'pipeline', paused: false,
      primaryProjectConfigured: true, projectCount: 1, agentCount: 5, remodelSeed: 0 })
    const layout = buildPulseLayout(world, false, true, true).primary
    const geometry = routeObstacleGeometry(layout)
    expect(routeObstacleGeometry(layout)).toBe(geometry)
    for (const [index, group] of geometry.groups.entries()) {
      const cluster = layout.clusters[index]!
      expect(group.cluster.center).toEqual({ x: cluster.x, y: cluster.y })
      expect(group.cluster.radius).toBe(cluster.radius + 12)
      for (const [moduleIndex, module] of group.modules.entries()) {
        const offset = clusterModuleOffset(cluster, moduleIndex)
        expect(module.id).toBe(cluster.modules[moduleIndex]!.id)
        expect(module.center).toEqual({ x: cluster.x + offset.x, y: cluster.y + offset.y })
        expect(module.radius).toBe(PULSE_MODULE_RADIUS + 6)
      }
    }
    const turned = rotatePulseCity(layout, Math.PI / 3)
    const next = routeObstacleGeometry(turned)
    expect(next).not.toBe(geometry)
    expect(next.groups[0]!.cluster.center).toEqual({ x: turned.clusters[0]!.x, y: turned.clusters[0]!.y })
    expect(next.groups[0]!.cluster.center).not.toEqual(geometry.groups[0]!.cluster.center)
  })
})

describe('bounded crossing refinement for the overview', () => {
  it('counts genuine intersections but not shared transit junctions', () => {
    const a = [{ x: 0, y: 0 }, { x: 10, y: 10 }]
    const b = [{ x: 0, y: 10 }, { x: 10, y: 0 }]
    const shared = [{ x: 0, y: 0 }, { x: 10, y: 10 }, { x: 20, y: 10 }]
    expect(routeCrossingCount([a, b])).toBe(1)
    expect(routeCrossingCount([a, shared])).toBe(0)
    expect(routeCrossingCount([a, b, shared])).toBe(2)
  })

  it('accepts a strictly cleaner route only when clearance and length are preserved', () => {
    const before = { modules: 0, clusters: 0, queenRays: 0, routedPaths: 2 }
    const clean = { ...before, routedPaths: 0 }
    expect(acceptsCrossingRefinement(before, clean, 100, 130)).toBe(true)
    expect(acceptsCrossingRefinement(before, before, 100, 90)).toBe(false)
    expect(acceptsCrossingRefinement(before, { ...clean, modules: 1 }, 100, 110)).toBe(false)
    expect(acceptsCrossingRefinement(before, { ...clean, clusters: 1 }, 100, 110)).toBe(false)
    expect(acceptsCrossingRefinement(before, { ...clean, queenRays: 1 }, 100, 110)).toBe(false)
    expect(acceptsCrossingRefinement(before, clean, 100, 160)).toBe(false)
  })

  it('keeps dense dispatch identities and never adds crossing pairs after refinement', () => {
    const seeded = buildHoneycombStudioWorld({ stage: 'pipeline', paused: false,
      primaryProjectConfigured: true, projectCount: 1, agentCount: 16, remodelSeed: 2 })
    const layout = buildPulseLayout(seeded, false, true, true).primary
    const clusters = layout.clusters.filter(cluster => cluster.modules.length > 0)
    const activeDispatches = layout.agents.map((agent, index) => {
      const cluster = clusters[(index * 5 + 2) % clusters.length]!
      const module = cluster.modules[index % cluster.modules.length]!
      return { id: `dense-file-${index}`, cityId: layout.city.id, agentId: agent.id,
        role: 'executor' as const, pulseKind: 'file_access' as const, fromNodeId: agent.sectorId,
        toNodeId: module.id, startedAtMs: 1_700_000_001_000 + index }
    })
    const world = { ...seeded, activeDispatches }
    const baseline = buildClusterAccessRoutes(world, layout, { refineCrossings: false })
    const local = buildClusterAccessRoutes(world, layout, { regroupCrossings: false })
    const refined = buildClusterAccessRoutes(world, layout)
    expect(refined.byDispatch.size).toBe(layout.agents.length)
    expect([...refined.byDispatch.keys()]).toEqual([...baseline.byDispatch.keys()])
    expect([...refined.byAgent.keys()]).toEqual([...baseline.byAgent.keys()])
    const before = routeCrossingCount([...baseline.byDispatch.values()])
    const after = routeCrossingCount([...refined.byDispatch.values()])
    const localCount = routeCrossingCount([...local.byDispatch.values()])
    expect(localCount).toBeLessThanOrEqual(before)
    expect(after).toBeLessThanOrEqual(localCount)
    console.info(`Hive dense routing: strict intersections ${before} -> ${localCount} -> ${after}`)
    for (const [index, agent] of layout.agents.entries()) {
      const path = refined.byDispatch.get(`dense-file-${index}`)!
      expect(path[0]).toEqual({ x: agent.x, y: agent.y })
      expect(refined.byAgent.get(agent.id)).toBe(path)
      expect(path.every(point => Number.isFinite(point.x) && Number.isFinite(point.y))).toBe(true)
    }
  }, 30_000)
})

describe('orbital junction smoothing', () => {
  it('softens long transit entrances and exits without resampling the shared arc', () => {
    const arc = Array.from({ length: 19 }, (_, i) => {
      const angle = i * Math.PI / 36
      return { x: Math.cos(angle) * 100, y: Math.sin(angle) * 100 }
    })
    const start = { x: 40, y: 0 }, end = { x: 0, y: 160 }
    const points = [start, ...arc, end]
    const rounded = roundRouteCorners(points)
    expect(rounded[0]).toBe(start)
    expect(rounded.at(-1)).toBe(end)
    expect(rounded.length).toBeGreaterThan(points.length)
    expect(rounded.length).toBeLessThanOrEqual(points.length + 30)
    expect(rounded).not.toContain(arc[0])
    expect(rounded).not.toContain(arc.at(-1))
    for (const point of arc.slice(1, -1)) expect(rounded).toContain(point)
  })

  it('keeps already-straight guide points unchanged', () => {
    const points = Array.from({ length: 40 }, (_, i) => ({ x: i * 10, y: i * 2 }))
    expect(roundRouteCorners(points)).toEqual(points)
  })
})

describe('Космическая карта: прямые лучи и спутники', () => {
  it('держит спутники за пределами поверхности планеты, включая один модуль', () => {
    for (const [radius, count] of [[70, 1], [92, 3], [180, 18], [460, 110]] as const) {
      const points = Array.from({ length: count }, (_, index) => orbitalModulePosition(radius, index, count))
      for (const point of points) {
        expect(Math.hypot(point.x, point.y)).toBeGreaterThan(radius * .48 + 10)
        expect(Math.hypot(point.x, point.y)).toBeLessThanOrEqual(radius - PULSE_MODULE_RADIUS + .001)
      }
      for (let i = 0; i < points.length; i++) {
        for (let j = i + 1; j < points.length; j++) {
          expect(Math.hypot(points[i]!.x - points[j]!.x, points[i]!.y - points[j]!.y)).toBeGreaterThanOrEqual(PULSE_MODULE_RADIUS * 2)
        }
      }
    }
  })

  it('отправляет информацию прямо к реальному файловому спутнику на движущейся орбите', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true, projectCount: 1,
      agentCount: 16, remodelSeed: 0
    })
    const base = buildPulseLayout(world, false, true, true, 1.8).primary
    const rotated = rotatePulseCity(base, Math.PI / 3)
    const layout = { ...rotated, clusters: rotated.clusters.map(cluster => ({
      ...cluster, modulePattern: 'orbital' as const, moduleRotation: cluster.moduleRotation + .7
    })) }
    const routes = buildClusterAccessRoutes(world, layout, { direct: true })
    let checked = 0
    for (const dispatch of world.activeDispatches) {
      if (dispatch.pulseKind !== 'file_access' || !dispatch.filePath) continue
      const cluster = resolveDispatchCluster(layout, dispatch)
      const module = cluster && dispatchTargetModule(cluster, dispatch)
      const path = routes.byDispatch.get(dispatch.id)
      if (!cluster || !module || !path) continue
      const agent = layout.agents.find(item => item.id === dispatch.agentId)!
      const offset = fileSatelliteOffset(cluster, cluster.modules.indexOf(module), dispatch.filePath)
      expect(path).toHaveLength(2)
      expect(path[0]).toEqual({ x: agent.x, y: agent.y })
      expect(Math.hypot(path[1]!.x - cluster.x - offset.x, path[1]!.y - cluster.y - offset.y)).toBeLessThanOrEqual(5.001)
      const journey = buildJourney(dispatch, layout, routes)!
      expect(journey.legs).toHaveLength(2)
      expect(journey.legs[0]!.kind).toBe('agent_to_cluster')
      expect(journey.legs[1]!.kind).toBe('cluster_to_agent')
      expect(journey.legs[0]!.durationSec).toBeLessThan(1)
      checked++
    }
    expect(checked).toBeGreaterThan(0)
  })
})
describe('Космическое движение: безопасность отображения', () => {
  it('летит непосредственно при отсутствии препятствий и коротко огибает видимое тело', () => {
    const from = { x: -90, y: 0 }, to = { x: 90, y: 0 }
    const planet = { id: 'planet', center: { x: 0, y: 0 }, radius: 25 }
    expect(spaceFlightPath(from, to, [])).toEqual([from, to])
    const detour = spaceFlightPath(from, to, [planet])
    expect(detour.length).toBeGreaterThan(2)
    expect(detour[0]).toEqual(from)
    expect(detour.at(-1)).toEqual(to)
    let length = 0
    for (let i = 1; i < detour.length; i++) {
      expect(routeCirclePenetration(planet, detour[i - 1]!, detour[i]!)).toBeLessThanOrEqual(.001)
      length += Math.hypot(detour[i]!.x - detour[i - 1]!.x, detour[i]!.y - detour[i - 1]!.y)
    }
    expect(length).toBeLessThan(220)
    expect(spaceFlightPath({ x: 0, y: 0 }, to, [planet])).toEqual([])
  })

  it('не рисует два корабля в одной точке и не размещает корабль внутри сектора', () => {
    const pose = { x: 0, y: 0, from: { x: -30, y: 0 }, to: { x: 30, y: 0 } }
    expect(separateSpaceFlight(pose, 6, [], [])).toEqual(pose)
    const other = separateSpaceFlight(pose, 6, [], [pose])!
    expect(Math.hypot(other.x - pose.x, other.y - pose.y)).toBeGreaterThanOrEqual(21)
    expect(separateSpaceFlight(pose, 6, [{ id: 'sun', center: pose, radius: 100 }], [])).toBeUndefined()
  })

  it('вращает агентов вокруг ядра независимо от сектора, сохраняя идентификаторы', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true, projectCount: 1,
      agentCount: 16, remodelSeed: 0
    })
    const base = buildPulseLayout(world, false, true, true, 1.8).primary
    const rotated = rotatePulseAgents(base, Math.PI / 3)
    expect(rotated.agents.map(agent => agent.id)).toEqual(base.agents.map(agent => agent.id))
    expect(rotated.clusters).toBe(base.clusters)
    expect(rotated.agents[0]!.x).not.toBe(base.agents[0]!.x)
    const sx = base.orbitStretch!.x, sy = base.orbitStretch!.y
    expect(Math.hypot(rotated.agents[0]!.x / sx, rotated.agents[0]!.y / sy))
      .toBeCloseTo(Math.hypot(base.agents[0]!.x / sx, base.agents[0]!.y / sy), 6)
  })
})
describe('Плавное движение в Солнечной системе', () => {
  it('при перестроении маршрута не телепортирует корабль и постепенно разворачивает его', () => {
    const prev = { x: 0, y: 0, from: { x: 0, y: 0 }, to: { x: 1, y: 0 } }
    const target = { x: 90, y: 55, from: { x: 90, y: 0 }, to: { x: 90, y: 70 } }
    const next = smoothSpaceFlight(target, prev, 1 / 60, 6, [], [])!
    expect(next).toBeDefined()
    expect(Math.hypot(next.x, next.y)).toBeLessThanOrEqual(440 / 60 + .001)
    expect(next.x).toBeGreaterThan(0)
    expect(next.y).toBeGreaterThan(0)
    const heading = Math.atan2(next.to.y - next.from.y, next.to.x - next.from.x)
    expect(heading).toBeGreaterThan(0)
    expect(heading).toBeLessThan(Math.PI / 2)
  })

  it('не пролетает через видимое препятствие при сглаживании', () => {
    const prev = { x: -40, y: 0, from: { x: -40, y: 0 }, to: { x: -39, y: 0 } }
    const target = { x: 80, y: 0, from: { x: 80, y: 0 }, to: { x: 81, y: 0 } }
    const obstacle = { id: 'planet', center: { x: 0, y: 0 }, radius: 25 }
    const point = smoothSpaceFlight(target, prev, .12, 6, [obstacle], [])!
    expect(routeCirclePenetration(obstacle, prev, point)).toBeLessThanOrEqual(.001)
  })

  it('размещает сектора на двух и более орбитах с неизменными расстояниями', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true, projectCount: 1,
      agentCount: 16, remodelSeed: 0
    })
    // Compact systems may fit on one ring; use a genuinely dense system here.
    const city = world.cities[0]!
    const modules = Array.from({ length: 12 }, (_, index) => ({
      ...city.modules[0]!, id: `dense-module-${index}`, relativePath: `dense-sector-${index}`,
      sectorId: `dense-sector-${index}`, sectorLabel: `Sector ${index + 1}`
    }))
    const home = buildPulseLayout({ ...world, activeDispatches: [],
      cities: [{ ...city, sectors: [], modules }] }, false, true, true, 1.8, true).primary
    expect(home.clusters).toHaveLength(12)
    const sx = home.orbitStretch!.x, sy = home.orbitStretch!.y
    const radius = (node: { x: number; y: number }) => Math.hypot(node.x / sx, node.y / sy)
    expect(new Set(home.clusters.map(node => Math.round(radius(node)))).size).toBeGreaterThan(1)
    const turned = rotateCosmicSectors(home, Math.PI / 4)
    for (const [index, node] of turned.clusters.entries()) {
      expect(node.id).toBe(home.clusters[index]!.id)
      expect(radius(node)).toBeCloseTo(radius(home.clusters[index]!), 6)
    }
    const angles = turned.clusters.map((node, index) =>
      Math.atan2(node.y / sy, node.x / sx) - Math.atan2(home.clusters[index]!.y / sy, home.clusters[index]!.x / sx))
    expect(new Set(angles.map(angle => Math.round(angle * 100))).size).toBeGreaterThan(1)
  })
})

describe('Космическая стыковка с действительным адресатом', () => {
  function fixture() {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true, projectCount: 1,
      agentCount: 1, remodelSeed: 0
    })
    const base = buildPulseLayout(world, false, true, true, 1.8, true).primary
    const agent = { ...base.agents[0]!, x: 300, y: 0 }
    const original = base.clusters[0]!
    const cluster = { ...original, x: 620, y: 0, radius: 90, modules: [original.modules[0]!],
      modulePattern: 'orbital' as const, moduleRotation: 0 }
    const layout = { ...base, centerX: 0, centerY: 0, agents: [agent], clusters: [cluster] }
    const request = {
      id: 'real-task-dock', cityId: layout.city.id, agentId: agent.id,
      role: 'executor' as const, pulseKind: 'task' as const, fromNodeId: `${layout.city.id}:citadel`,
      toNodeId: agent.sectorId, startedAtMs: 1
    }
    const file = {
      ...request, id: 'file-dock', pulseKind: 'file_access' as const,
      fromNodeId: agent.id, toNodeId: cluster.modules[0]!.id,
      filePath: cluster.modules[0]!.fileHouses?.[0] ?? 'real-file.rs'
    }
    return { world, layout, agent, cluster, request, file }
  }

  it('поручение и ответ завершаются у видимого порта, а не в центре тела', () => {
    const { world, layout, request, agent } = fixture()
    const reply = { ...request, id: 'real-reply-dock', pulseKind: 'report' as const,
      fromNodeId: agent.id, toNodeId: request.fromNodeId }
    const snapshot = { ...world, activeDispatches: [request, reply] }
    const routes = buildCosmicFlightRoutes(snapshot, layout)
    const outbound = routes.byDispatch.get(request.id)!
    const inbound = routes.byDispatch.get(reply.id)!
    expect(outbound).toHaveLength(2)
    expect(inbound).toHaveLength(2)
    const bodies = spaceFlightObstacles(layout)
    expect(Math.hypot(outbound[0]!.x, outbound[0]!.y)).toBeCloseTo(bodies[0]!.radius + 4)
    expect(Math.hypot(outbound.at(-1)!.x - agent.x, outbound.at(-1)!.y - agent.y)).toBeCloseTo(bodies[1]!.radius + 4)
    expect(inbound[0]).toEqual(outbound.at(-1))
    expect(inbound.at(-1)).toEqual(outbound[0])
    for (const body of bodies) for (const path of [outbound, inbound]) {
      for (let i = 1; i < path.length; i++) expect(routeCirclePenetration(body, path[i - 1]!, path[i]!)).toBeLessThanOrEqual(.001)
    }
  })

  it('файловый корабль летит к самому файловому спутнику и затем к своему порту', () => {
    const { world, layout, file, cluster, agent } = fixture()
    const snapshot = { ...world, activeDispatches: [file] }
    const routes = buildCosmicFlightRoutes(snapshot, layout)
    const path = routes.byDispatch.get(file.id)!
    expect(path.length).toBeGreaterThanOrEqual(2)
    const satellite = fileSatelliteOffset(cluster, 0, file.filePath)
    expect(Math.hypot(path.at(-1)!.x - cluster.x - satellite.x, path.at(-1)!.y - cluster.y - satellite.y)).toBeCloseTo(5)
    expect(Math.hypot(path[0]!.x - agent.x, path[0]!.y - agent.y)).toBeCloseTo(31)
    for (const body of spaceFlightObstacles(layout)) {
      for (let i = 1; i < path.length; i++) expect(routeCirclePenetration(body, path[i - 1]!, path[i]!)).toBeLessThanOrEqual(.001)
    }
    const moon = clusterModuleOffset(cluster, 0)
    expect(cosmicPlanetRadius(cluster) + PULSE_MODULE_RADIUS).toBeLessThan(Math.hypot(moon.x, moon.y))
    const journey = buildJourney(file, layout, routes)!
    expect(journey.legs.filter(leg => leg.kind === 'agent_to_cluster').at(-1)?.to).toEqual(path.at(-1))
    expect(journey.legs.at(-1)?.to).toEqual(path[0])
  })

  it('не сообщает прибытие по таймеру, пока корабль ещё далеко, и учитывает переместившийся порт', () => {
    const { world, layout, request, agent } = fixture()
    const snapshot = { ...world, activeDispatches: [request] }
    const state = createPulseJourneyState()
    let pose: { x: number; y: number } | undefined
    const options = { oneShot: true, routes: buildCosmicFlightRoutes(snapshot, layout),
      canAdvanceLeg: (journey: NonNullable<ReturnType<typeof buildJourney>>) => spaceFlightReachedLeg(journey, pose) }
    expect(stepPulseJourneys(state, snapshot, layout, 4, 1, options)).toEqual([])
    const waiting = state.journeys.get(request.id)!
    expect(waiting.legElapsedSec).toBeCloseTo(waiting.legs[0]!.durationSec)
    expect(state.completed.has(request.id)).toBe(false)
    pose = journeyPulsePose(waiting)!
    const moved = { ...layout, agents: [{ ...agent, y: 40 }] }
    const nextOptions = { ...options, routes: buildCosmicFlightRoutes(snapshot, moved) }
    expect(stepPulseJourneys(state, snapshot, moved, .1, 1, nextOptions)).toEqual([])
    pose = journeyPulsePose(state.journeys.get(request.id)!)!
    expect(stepPulseJourneys(state, snapshot, moved, .1, 1, nextOptions)).toEqual([request.id])
    expect(stepPulseJourneys(state, snapshot, moved, .1, 1, nextOptions)).toEqual([])
  })

  it('удаляет визуальный маршрут, когда реальный адресат исчезает из снимка', () => {
    const { world, layout, request } = fixture()
    const snapshot = { ...world, activeDispatches: [request] }
    const state = createPulseJourneyState()
    stepPulseJourneys(state, snapshot, layout, .1, 1, { routes: buildCosmicFlightRoutes(snapshot, layout) })
    expect(state.journeys.has(request.id)).toBe(true)
    const noAgent = { ...layout, agents: [] }
    expect(stepPulseJourneys(state, snapshot, noAgent, 4, 1, { routes: buildCosmicFlightRoutes(snapshot, noAgent) })).toEqual([])
    expect(state.journeys.has(request.id)).toBe(false)
  })
})

describe('Role-specific cosmic station orbits', () => {
  const agent = (id: string, role: string): PulseAgentNode => ({
    id, role, name: id, topic: '', sectorId: id, sectorLabel: role, busy: true,
    x: 0, y: 0, angle: 0
  })

  it('uses only present roles, includes researcher and keeps unknown types separate', () => {
    const nodes = [
      agent('a', 'executor'), agent('b', 'researcher'), agent('c', 'external-reviewer'),
      agent('d', 'custom-agent'), agent('e', 'RESEARCHER'), agent('f', 'analyst')
    ]
    const layout = buildCosmicAgentOrbits(nodes, 1.8, 1)
    expect(layout.orbits.map(orbit => orbit.role)).toEqual([
      'analyst', 'researcher', 'executor', 'custom-agent', 'external-reviewer'
    ])
    const radius = (node: PulseAgentNode): number => Math.hypot(node.x / 1.8, node.y)
    for (const home of layout.homes) {
      expect(radius(home)).toBeCloseTo(layout.orbits.find(orbit => orbit.role === agentOrbitRole(home.role))!.radius, 6)
    }
    const reversed = buildCosmicAgentOrbits([...nodes].reverse(), 1.8, 1)
    expect(reversed.orbits).toEqual(layout.orbits)
    for (const home of reversed.homes) expect(home).toEqual(layout.homes.find(node => node.id === home.id))
    const small = buildCosmicAgentOrbits([nodes[0]!], 1, 1)
    expect(small.orbits).toHaveLength(1)
    expect(small.outerRadius).toBeLessThan(160)
  })

  it('keeps station clearance throughout the shared rotation and ignores dispatch changes', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true, projectCount: 1,
      agentCount: 16, remodelSeed: 0
    })
    const home = buildPulseLayout(world, false, true, true, 1.8, true).primary
    const noDispatch = buildPulseLayout({ ...world, activeDispatches: [] }, false, true, true, 1.8, true).primary
    expect(home.agentOrbits).toEqual(noDispatch.agentOrbits)
    expect(home.agents).toEqual(noDispatch.agents)
    const stretch = home.orbitStretch!
    for (const phase of [0, Math.PI / 3, Math.PI, Math.PI * 1.7]) {
      const current = rotatePulseAgents(home, phase)
      expect(current.agentOrbits).toEqual(home.agentOrbits)
      for (let i = 0; i < current.agents.length; i++) {
        const first = current.agents[i]!
        const ring = current.agentOrbits!.find(orbit => orbit.role === agentOrbitRole(first.role))!
        expect(Math.hypot(first.x / stretch.x, first.y / stretch.y)).toBeCloseTo(ring.radius, 6)
        for (let j = i + 1; j < current.agents.length; j++) {
          const second = current.agents[j]!
          expect(Math.hypot(first.x - second.x, first.y - second.y)).toBeGreaterThanOrEqual(72 - .000001)
        }
      }
    }
  })

  it('eases an antipodal station around its own ellipse, not through the star', () => {
    const current = { x: 360, y: 0 }, target = { x: -360, y: 0 }
    const halfway = easeCosmicAgentPosition(current, target, 0, 0, 1.8, 1, .5)
    expect(Math.hypot(halfway.x / 1.8, halfway.y)).toBeCloseTo(200, 6)
    expect(Math.abs(halfway.y)).toBeCloseTo(200, 6)
    expect(easeCosmicAgentPosition(current, target, 0, 0, 1.8, 1, 1)).toEqual(target)
  })
})

type RoutePoint = { x: number; y: number }
const referencePoint = (x: number, y: number): RoutePoint => ({ x, y })
function referenceRouteLength(path: readonly RoutePoint[]): number {
  let total = 0
  for (let i = 1; i < path.length; i++) total += Math.hypot(path[i]!.x - path[i - 1]!.x, path[i]!.y - path[i - 1]!.y)
  return total
}
function referencePairCrossings(a: readonly RoutePoint[], b: readonly RoutePoint[]): number {
  let count = 0
  for (let i = 1; i < a.length; i++) for (let j = 1; j < b.length; j++) {
    if (segmentsCross(a[i - 1]!, a[i]!, b[j - 1]!, b[j]!)) count++
  }
  return count
}

// Reference oracle: pre-optimization tangent search, stable sort and exhaustive
// strict crossing scoring. Keep this independent of the broad phase.
function referenceSpaceFlightPath(from: RoutePoint, to: RoutePoint, obstacles: readonly SpaceFlightObstacle[],
  peers: readonly (readonly RoutePoint[])[] = [], previous?: readonly RoutePoint[]): RoutePoint[] {
  let path = [from, to]
  const clearance = (route: readonly RoutePoint[]): number => {
    let penetration = 0
    for (let i = 1; i < route.length; i++) {
      const a = route[i - 1]!, b = route[i]!
      for (const obstacle of obstacles) penetration += routeCirclePenetration(obstacle, a, b)
    }
    return penetration
  }
  // Preserve a still-clear detour across frames, instead of changing its side
  // whenever a rotating body moves by a fraction of a unit.
  if (previous && previous.length > 2) {
    const continuity = [from, ...previous.slice(1, -1), to]
    const directLength = Math.hypot(to.x - from.x, to.y - from.y)
    if (clearance(continuity) <= .001 && referenceRouteLength(continuity) < directLength * 1.65 + 35) return continuity
  }
  for (let attempt = 0; attempt < 5; attempt++) {
    let blocked: { index: number; obstacle: SpaceFlightObstacle } | undefined
    for (let i = 1; i < path.length && !blocked; i++) {
      const a = path[i - 1]!, b = path[i]!
      const hits = obstacles.filter(obstacle => routeCirclePenetration(obstacle, a, b) > .001)
      if (hits.length) {
        hits.sort((one, two) => Math.hypot(one.center.x - a.x, one.center.y - a.y) -
          Math.hypot(two.center.x - a.x, two.center.y - a.y))
        blocked = { index: i, obstacle: hits[0]! }
      }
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
          return referencePoint(o.center.x + r * Math.cos(angle), o.center.y + r * Math.sin(angle))
        })
        const segment = [a, ...arc, b]
        if (segment.some((p, index) => index > 0 && routeCirclePenetration(o, segment[index - 1]!, p) > .001)) continue
        const candidate = [...path.slice(0, blocked.index), ...arc, ...path.slice(blocked.index)]
        const violation = clearance(candidate)
        const cost = referenceRouteLength(candidate) + peers.reduce((sum, peer) => sum + referencePairCrossings(candidate, peer) * 24, 0)
        if (violation < bestViolation - .001 || (Math.abs(violation - bestViolation) <= .001 && cost < bestCost)) {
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

describe('Оптимизация космических маршрутов без изменения геометрии', () => {
  it('считает те же строгие пересечения на плотных, раздельных и касающихся путях', () => {
    const paths = Array.from({ length: 64 }, (_, i) =>
      Array.from({ length: 5 }, (_, j) => ({ x: (j - 2) * 70 + i % 4, y: ((i * 13 + j * 23) % 80) - 40 })))
    paths.push([], [{ x: 0, y: 0 }], [{ x: 0, y: 0 }, { x: 0, y: 0 }],
      [{ x: 0, y: 0 }, { x: 100, y: 0 }], [{ x: 100, y: 0 }, { x: 200, y: 0 }],
      [{ x: 25, y: 0 }, { x: 75, y: 0 }], [{ x: 500, y: 500 }, { x: 600, y: 600 }])
    const expected = paths.reduce((sum, path, i) =>
      sum + paths.slice(i + 1).reduce((count, peer) => count + referencePairCrossings(path, peer), 0), 0)
    expect(routeCrossingCount(paths)).toBe(expected)
    expect(routeCrossingCount(paths.map(path => [...path].reverse()).reverse())).toBe(expected)
  })

  it('сохраняет точный выбор обхода, равные расстояния и повторную проверку движущихся тел', () => {
    const peers = Array.from({ length: 24 }, (_, i) =>
      [{ x: -40 + i * 4, y: -80 }, { x: -40 + i * 4, y: 0 }, { x: 40 - i * 4, y: 80 }])
    for (const direction of [-1, 1]) {
      const from = { x: -120, y: 0 }, to = { x: 120, y: 0 }
      const obstacles = [
        { id: 'tie-first', center: { x: -20, y: 12 * direction }, radius: 22 },
        { id: 'tie-second', center: { x: -20, y: -12 * direction }, radius: 22 },
        { id: 'planet', center: { x: 48, y: 5 * direction }, radius: 18 }
      ]
      const before = referenceSpaceFlightPath(from, to, obstacles, peers)
      expect(spaceFlightPath(from, to, obstacles, peers)).toEqual(before)
      const moved = obstacles.map((o, i) => ({ ...o, center: { x: o.center.x + i * 5, y: o.center.y + 8 } }))
      const next = { x: 130, y: 5 * direction }
      expect(spaceFlightPath(from, next, moved, peers, before)).toEqual(referenceSpaceFlightPath(from, next, moved, peers, before))
      const simple = [{ id: 'one', center: { x: 0, y: 0 }, radius: 24 }]
      const detour = referenceSpaceFlightPath(from, to, simple, peers)
      expect(detour.length).toBeGreaterThan(2)
      expect(spaceFlightPath(from, to, simple, peers)).toEqual(detour)
    }
  })
})
