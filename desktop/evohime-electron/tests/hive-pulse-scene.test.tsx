// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'

import {
  clusterModuleOffset,
  fitPulseLayoutCamera,
  HivePulseScene,
  MAX_CAMERA_ZOOM,
  MIN_CAMERA_ZOOM,
  PULSE_LEG_SECONDS,
  PULSE_MODULE_RADIUS,
  buildJourney,
  buildPulseLayout,
  createPulseJourneyState,
  groupModulesIntoClusters,
  stepPulseJourneys,
  type PulseJourneyState
} from '../src/renderer/src/components/hive'
import { buildHoneycombStudioWorld } from '../src/renderer/src/hive-studio-simulation'
import { addActiveAgentHints, currentDashboardActivity, interpolateAccessRoutes, pendingFileGuides, limitPulseCameraToPaths, overviewAgentLabel, pulseCitySafePlanetRadius, pulseClusterFitExtent, pulsePathPresentation, agentHomeLinkVisible, focusedSectorConnections, uniqueGuideSegments, agentNameVisible, createPulseFrameScheduler, pulseNeedsContinuousFrames, overviewSceneInsets, overviewScenePadding, pulseSceneProjectIdentity } from '../src/renderer/src/components/hive/HivePulseScene'
import { rotatePulseCity, rotatePulseAgents, rotateCosmicSectors, planetAgentEnvelopes, pulseOverviewFitKey, cosmicDisplayPlanetRadius, cosmicClusterClearanceExtent } from '../src/renderer/src/components/hive/pulse-layout'
import { advanceCosmicTime, COSMIC_OVERSCAN, cosmicLayerShift, cosmicTextureSize, stationArmAngles, stationHullVertices, planetBodyRadius, stellarBodyRadius } from '../src/renderer/src/components/hive/cosmic-art'
import { anchorOrbitLabel, placePulseLabel, placePulseModuleLabel, wrapPulseLabel, admitOrbitLabels, cachedOrbitLabelVariant, ORBIT_LABEL_VARIANT_CACHE_LIMIT, compactOrbitLabel, orbitLabelOverlaps, planetLabelPriority, planetLabelGeometry, type OrbitLabelCandidate } from '../src/renderer/src/components/hive/pulse-label-layout'
import type { HoneycombWorldState, CityIsland } from '../src/shared/hive-city-map'
import { cityWorkspaceKey, syncLiveHiveWorld } from '../src/shared/hive-city-map'

function stepForSec(
  state: PulseJourneyState,
  world: HoneycombWorldState,
  totalSec: number,
  dtSec = 0.1
): readonly string[] {
  const layout = buildPulseLayout(world)
  const arrivals: string[] = []
  let elapsed = 0
  while (elapsed < totalSec - 1e-9) {
    const dt = Math.min(dtSec, totalSec - elapsed)
    arrivals.push(...stepPulseJourneys(state, world, layout.primary, dt, 1))
    elapsed += dt
  }
  return arrivals
}

describe('completed Hive agent return projection', () => {
  it('projects no stale outbound work on an empty roster or paused dashboard', () => {
    const world = buildHoneycombStudioWorld({ scenario: 'files', stage: 'pipeline', paused: false,
      primaryProjectConfigured: true, projectCount: 1, agentCount: 3, remodelSeed: 0 })
    const outboundOnly = { ...world, activeDispatches: world.activeDispatches.filter(dispatch => dispatch.pulseKind === 'file_access') }
    const empty = currentDashboardActivity(outboundOnly, new Map(), [])
    expect(empty.activeDispatches).toHaveLength(0)
    expect(buildPulseLayout(empty, true).primary.agents).toHaveLength(0)
    const busy = world.cities[0]!.sectors.flatMap(sector => sector.agents)[0]!
    const hint = { id: busy.id, role: busy.role, displayName: busy.name, currentAction: 'working' }
    const paused = currentDashboardActivity({ ...world, paused: true }, new Map([[busy.id, busy.id]]), [hint])
    expect(paused.activeDispatches).toHaveLength(0)
    expect(buildPulseLayout(paused, true).primary.agents).toHaveLength(0)
  })

  it('keeps only an exact authoritative return visible until arrival', () => {
    const base = buildHoneycombStudioWorld({ scenario: 'files', stage: 'pipeline', paused: false,
      primaryProjectConfigured: true, projectCount: 1, agentCount: 3, remodelSeed: 0 })
    const city = base.cities[0]!
    const agent = city.sectors.flatMap(sector => sector.agents)[0]!
    const trip = { id: 'real-return', cityId: city.id, agentId: agent.id, role: agent.role,
      pulseKind: 'report' as const, fromNodeId: agent.sectorId, toNodeId: `${city.id}:citadel`, startedAtMs: 42 }
    const world: HoneycombWorldState = {
      ...base,
      cities: [{ ...city, sectors: city.sectors.map(sector => ({ ...sector,
        agents: sector.agents.map(item => ({ ...item, busy: item.id === agent.id,
          activeTripId: item.id === agent.id ? trip.id : null }))
      })) }],
      activeDispatches: [trip]
    }
    const completed = { id: agent.id, role: agent.role, displayName: 'Completed worker', currentAction: 'completed' }
    const synced = syncLiveHiveWorld(world, [completed], { paused: false, queenWorking: false })
    const projected = addActiveAgentHints(synced, [completed])
    const visible = buildPulseLayout(projected.world, true).primary.agents
    expect(visible.map(item => item.id)).toEqual([agent.id])
    expect(projected.world.cities[0]!.sectors.flatMap(sector => sector.agents)
      .find(item => item.id === agent.id)).toMatchObject({ busy: true, activeTripId: trip.id, name: completed.displayName })
    expect(projected.liveIds.get(agent.id)).toBe(agent.id)
    expect(projected.world.activeDispatches).toEqual([trip])
    expect(completed.currentAction).toBe('completed')

    const invalid: HoneycombWorldState[] = [
      { ...world, paused: true },
      { ...world, activeDispatches: [] },
      { ...world, activeDispatches: [trip, trip] },
      { ...world, cities: world.cities.map(item => ({ ...item, sectors: item.sectors.map(sector => ({
        ...sector, agents: sector.agents.flatMap(worker => worker.id === agent.id ? [worker, worker] : [worker])
      })) })) },
      { ...world, cities: world.cities.map(item => ({ ...item, sectors: item.sectors.map(sector => ({
        ...sector, agents: sector.agents.map(worker => ({ ...worker, busy: false }))
      })) })) },
      { ...world, activeDispatches: [{ ...trip, id: 'stale' }] },
      { ...world, activeDispatches: [{ ...trip, agentId: 'other-agent' }] },
      { ...world, activeDispatches: [{ ...trip, role: 'wrong-role' }] },
      { ...world, activeDispatches: [{ ...trip, cityId: 'other-city' }] },
      { ...world, activeDispatches: [{ ...trip, fromNodeId: 'other-sector' }] },
      { ...world, activeDispatches: [{ ...trip, toNodeId: 'other-target' }] },
      { ...world, activeDispatches: [{ ...trip, pulseKind: 'file_access' }] }
    ]
    for (const stale of invalid) {
      const result = addActiveAgentHints(stale, [completed])
      expect(buildPulseLayout(result.world, true).primary.agents).toHaveLength(0)
      expect(result.liveIds.has(agent.id)).toBe(false)
    }
    const wrongRole = addActiveAgentHints(world, [{ ...completed, role: 'wrong-role' }])
    expect(buildPulseLayout(wrongRole.world, true).primary.agents).toHaveLength(0)
  })
})

describe('pulse frame scheduler', () => {
  it('coalesces repaint requests, stops when static, and cancels while hidden', () => {
    let nextId = 0
    let visible = true
    let animate = false
    const frames: number[] = []
    const pending = new Map<number, FrameRequestCallback>()
    const scheduler = createPulseFrameScheduler(now => {
      frames.push(now)
      return animate
    }, callback => {
      const id = ++nextId
      pending.set(id, callback)
      return id
    }, id => { pending.delete(id) }, () => visible)
    const flush = (now: number): void => {
      const callbacks = [...pending.values()]
      pending.clear()
      for (const callback of callbacks) callback(now)
    }

    scheduler.invalidate()
    scheduler.invalidate()
    expect(pending.size).toBe(1)
    flush(10)
    expect(frames).toEqual([10])
    expect(pending.size).toBe(0)
    // An input change wakes a static canvas on the next available frame.
    scheduler.invalidate()
    flush(20)
    expect(frames).toEqual([10, 20])
    expect(pending.size).toBe(0)

    animate = true
    scheduler.invalidate()
    flush(30)
    expect(pending.size).toBe(1)
    visible = false
    scheduler.visibilityChanged()
    scheduler.invalidate()
    expect(pending.size).toBe(0)
    flush(40)
    expect(frames).toEqual([10, 20, 30])
    visible = true
    scheduler.visibilityChanged()
    expect(pending.size).toBe(1)
    animate = false
    flush(50)
    expect(frames).toEqual([10, 20, 30, 50])
    expect(pending.size).toBe(0)
    scheduler.invalidate()
    scheduler.dispose()
    scheduler.invalidate()
    expect(pending.size).toBe(0)
  })

  it('keeps cosmic frames running through idle, paused, and limit states while reduced motion can stop', () => {
    expect(pulseNeedsContinuousFrames(true, false, 5)).toBe(true)
    expect(pulseNeedsContinuousFrames(true, true, 5)).toBe(false)
    expect(pulseNeedsContinuousFrames(true, false, 0)).toBe(true)
    expect(pulseNeedsContinuousFrames(false, false, 0)).toBe(true)
    expect(pulseNeedsContinuousFrames(false, true, 0)).toBe(false)
    expect(pulseNeedsContinuousFrames(false, true, 1)).toBe(true)

    let orbitTime = 0
    const observed = ['idle', 'paused', 'waiting_for_limits', 'active', 'idle'].map(() => {
      orbitTime = advanceCosmicTime(orbitTime, .1, true)
      return orbitTime
    })
    expect(observed.every((value, index) => index === 0 || value > observed[index - 1]!)).toBe(true)
    const reduced = advanceCosmicTime(orbitTime, 10, false)
    expect(reduced).toBe(orbitTime)
    expect(advanceCosmicTime(reduced, .1, true)).toBeGreaterThan(reduced)
  })

})

describe('decorative cosmic background', () => {
  it('uses slow distinct depths and always keeps the cached image inside its overscan', () => {
    const time = 15000
    const nebula = cosmicLayerShift('nebula', 'x', time, 0)
    const far = cosmicLayerShift('far', 'x', time, 0)
    const near = cosmicLayerShift('near', 'x', time, 0)
    expect(nebula).toBeGreaterThan(0)
    expect(far).toBeGreaterThan(nebula)
    expect(near).toBeGreaterThan(far)
    expect(cosmicLayerShift('near', 'x', time, 1)).toBeLessThan(near)
    for (const layer of ['nebula', 'far', 'near'] as const) {
      for (const axis of ['x', 'y'] as const) {
        expect(cosmicLayerShift(layer, axis, 0, 0)).toBe(0)
        for (const ms of [1000, 15000, 30000, 90000, 600000]) {
          for (const pan of [-10, -1, 0, 1, 10]) {
            expect(Math.abs(cosmicLayerShift(layer, axis, ms, pan))).toBeLessThan(COSMIC_OVERSCAN)
          }
        }
      }
    }
  })

  it('freezes ambient time with motion disabled and resumes from the same phase', () => {
    const before = advanceCosmicTime(5000, .1, true)
    const frozen = advanceCosmicTime(before, 200, false)
    expect(frozen).toBe(before)
    expect(cosmicLayerShift('near', 'x', frozen, .2)).toBe(cosmicLayerShift('near', 'x', before, .2))
    expect(advanceCosmicTime(frozen, .1, true)).toBe(before + 100)
    expect(advanceCosmicTime(frozen, 200, true)).toBe(before + 120)
  })

  it('bounds cache allocation at high DPI while preserving aspect ratio', () => {
    const small = cosmicTextureSize(300, 200, 1, 1000000)
    expect(small).toEqual({ width: 300, height: 200 })
    const large = cosmicTextureSize(8000, 4000, 3, 1400000)
    expect(large.width * large.height).toBeLessThanOrEqual(1400000)
    expect(large.width).toBeLessThanOrEqual(4096)
    expect(large.width / large.height).toBeCloseTo(2, 2)
  })
})

describe('cosmic station material', () => {
  it('uses stable, evenly spaced but distinct station silhouettes for agent roles', () => {
    const roles = ['executor', 'analyst', 'strategist', 'decision_coordinator']
    const shapes = roles.map(stationArmAngles)
    expect(shapes.map(angles => angles.length)).toEqual([2, 3, 4, 5])
    expect(new Set(shapes.map(angles => JSON.stringify(angles))).size).toBe(4)
    for (const [index, angles] of shapes.entries()) {
      expect(stationArmAngles(roles[index]!)).toEqual(angles)
      for (let arm = 1; arm < angles.length; arm++) {
        expect(angles[arm]! - angles[arm - 1]!).toBeCloseTo(2 * Math.PI / angles.length)
      }
    }
    expect(stationArmAngles('unknown')).toEqual(shapes[0])
  })

  it('uses distinct bounded hulls for role silhouettes without changing station geometry', () => {
    const roles = ['executor', 'analyst', 'strategist', 'decision_coordinator']
    const hulls = roles.map(stationHullVertices)
    expect(hulls.map(hull => hull.length)).toEqual([6, 3, 4, 5])
    expect(new Set(hulls.map(hull => JSON.stringify(hull))).size).toBe(4)
    for (const [index, hull] of hulls.entries()) {
      expect(stationHullVertices(roles[index]!)).toEqual(hull)
      expect(hull.every(([x, y]) => Math.hypot(x, y) <= 24)).toBe(true)
    }
    expect(stationHullVertices('unknown')).toEqual(hulls[0])
  })
})

describe('contextual station names', () => {
  it('does not render a permanent agent name; hover and selection retain access', () => {
    expect(agentNameVisible(false, false)).toBe(false)
    expect(agentNameVisible(true, false)).toBe(true)
    expect(agentNameVisible(false, true)).toBe(true)
    expect(agentNameVisible(true, true)).toBe(true)
  })
})

describe('static Hive guides', () => {
  it('only shows orbital membership spokes in close working views or when selected', () => {
    expect(agentHomeLinkVisible(true, false, false)).toBe(false)
    expect(agentHomeLinkVisible(true, false, true)).toBe(false)
    expect(agentHomeLinkVisible(true, true, false)).toBe(true)
    expect(agentHomeLinkVisible(false, false, true)).toBe(true)
    expect(agentHomeLinkVisible(false, false, false)).toBe(false)
  })


  it('only shows inspected department topology and merges reciprocal dependencies', () => {
    const clusters = [
      { id: 'a', modules: [{ id: 'a1' }, { id: 'a2' }] },
      { id: 'b', modules: [{ id: 'b1' }] },
      { id: 'c', modules: [{ id: 'c1' }] }
    ]
    const edges = [
      { fromId: 'a1', toId: 'b1' }, { fromId: 'b1', toId: 'a1' },
      { fromId: 'a2', toId: 'b1' }, { fromId: 'a1', toId: 'a2' },
      { fromId: 'b1', toId: 'c1' }, { fromId: 'missing', toId: 'a1' }
    ]
    expect(focusedSectorConnections(clusters, edges, null)).toEqual([])
    expect(focusedSectorConnections(clusters, edges, 'a')).toEqual([
      { fromId: 'a', toId: 'b', forward: 2, reverse: 1 }
    ])
    expect(focusedSectorConnections(clusters, edges, 'c')).toEqual([
      { fromId: 'b', toId: 'c', forward: 1, reverse: 0 }
    ])
  })

  it('renders shared overview segments once without removing separate branches', () => {
    const a = { x: 0, y: 0 }, b = { x: 10, y: 0 }, c = { x: 10, y: 10 }, d = { x: 20, y: 0 }
    const paths = [[a, b, c], [c, b, d], [b, a], [d, d]]
    expect(uniqueGuideSegments(paths)).toEqual([
      { from: a, to: b }, { from: b, to: c }, { from: b, to: d }
    ])
    // The animation still uses all original per-dispatch paths.
    expect(paths[1]).toEqual([c, b, d])
  })

  it('uses exact dispatch routes without duplicates or completed journeys', () => {
    const world = buildHoneycombStudioWorld({ scenario: 'files', stage: 'pipeline', paused: false,
      primaryProjectConfigured: true, projectCount: 1, agentCount: 5, remodelSeed: 0 })
    const original = world.activeDispatches.find(dispatch => dispatch.pulseKind === 'file_access')!
    const pending = { ...original, id: 'pending' }
    const animated = { ...original, id: 'animated' }
    const completed = { ...original, id: 'completed' }
    const missing = { ...original, id: 'missing' }
    const first = [{ x: 0, y: 0 }, { x: 10, y: 0 }]
    const second = [{ x: 0, y: 0 }, { x: 0, y: 10 }]
    const routes = {
      byDispatch: new Map([['animated', first], ['pending', second], ['completed', first]]),
      byAgent: new Map([[original.agentId, first]])
    }
    const guides = pendingFileGuides([animated, pending, pending, completed, missing], routes,
      new Map([['animated', {}]]), new Set(['completed']))
    expect(guides).toEqual([{ dispatch: pending, path: second }])
    expect(guides[0]?.path).toBe(second)
  })
})

describe('Hive route transitions', () => {
  it('only morphs the same dispatch and preserves the first agent route identity', () => {
    const oldA = [{ x: 0, y: 0 }, { x: 0, y: 20 }]
    const oldB = [{ x: 0, y: 0 }, { x: 20, y: 0 }]
    const nextA = [{ x: 0, y: 0 }, { x: 0, y: 40 }]
    const nextB = [{ x: 0, y: 0 }, { x: 40, y: 0 }]
    const newC = [{ x: 0, y: 0 }, { x: -40, y: 0 }]
    const previous = { byDispatch: new Map([['a', oldA], ['b', oldB]]), byAgent: new Map([['agent', oldA]]) }
    const current = { byDispatch: new Map([['a', nextA], ['b', nextB], ['c', newC]]), byAgent: new Map([['agent', nextA]]) }
    const halfway = interpolateAccessRoutes(previous, current, 0.5)
    expect(halfway.byDispatch.get('a')?.at(-1)).toEqual({ x: 0, y: 30 })
    expect(halfway.byDispatch.get('b')?.at(-1)).toEqual({ x: 30, y: 0 })
    expect(halfway.byDispatch.get('c')).toBe(newC)
    expect(halfway.byAgent.get('agent')).toBe(halfway.byDispatch.get('a'))
    expect(interpolateAccessRoutes(previous, current, 1)).toBe(current)
  })
  it('does not resample unchanged routes on unrelated world updates', () => {
    const path = [{ x: 0, y: 0 }, { x: 10, y: 0 }]
    const old = { byDispatch: new Map([['a', [...path]]]), byAgent: new Map([['agent', path]]) }
    const current = { byDispatch: new Map([['a', path]]), byAgent: new Map([['agent', path]]) }
    const halfway = interpolateAccessRoutes(old, current, 0.5)
    expect(halfway.byDispatch.get('a')).toBe(path)
    expect(halfway.byAgent.get('agent')).toBe(path)
  })
})

describe('HivePulseScene (2D Canvas, пульсы)', () => {
  afterEach(() => {
    cleanup()
  })

  it('renders 2D canvas in fallback mode when world is omitted', () => {
    const { rerender } = render(<HivePulseScene status="observing" />)
    const scene = screen.getByTestId('hive-city-scene')
    expect(scene.getAttribute('data-mode')).toBe('2d-canvas')
    expect(scene.getAttribute('data-map-style')).toBe('project-network')
    expect(scene.getAttribute('data-status')).toBe('observing')
    expect(screen.getByTestId('hive-city-canvas')).toBeTruthy()
    const loading = screen.getByTestId('hive-map-loading')
    expect(loading.textContent).toBe('Сканирование карты…')
    expect(loading.getAttribute('title')).toBe('Сканирование карты проекта…')
    expect(loading.getAttribute('aria-label')).toBe('Сканирование карты проекта…')

    rerender(<HivePulseScene status="active" />)
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-status')).toBe('active')
  })

  it('clamps zoom within [MIN_CAMERA_ZOOM, MAX_CAMERA_ZOOM] and supports MMB pan', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 2,
      agentCount: 4,
      remodelSeed: 0
    })

    render(<HivePulseScene status="active" world={world} queenWorking />)
    const canvas = screen.getByTestId('hive-city-canvas')
    const zoomLabel = screen.getByTestId('hive-camera-zoom')
    expect(screen.getByRole('button', { name: 'Вписать карту' })).toBeTruthy()

    for (let i = 0; i < 20; i += 1) {
      fireEvent.wheel(canvas, { deltaY: -100, clientX: 200, clientY: 200 })
    }
    expect(Number.parseInt(zoomLabel.textContent ?? '0', 10)).toBeLessThanOrEqual(
      Math.round(MAX_CAMERA_ZOOM * 100)
    )

    for (let i = 0; i < 30; i += 1) {
      fireEvent.wheel(canvas, { deltaY: 100, clientX: 200, clientY: 200 })
    }
    expect(Number.parseInt(zoomLabel.textContent ?? '0', 10)).toBeGreaterThanOrEqual(
      Math.round(MIN_CAMERA_ZOOM * 100)
    )

    // Панорамирование по СКМ не вызывает ошибок и переключает класс.
    fireEvent.pointerDown(canvas, { button: 1, clientX: 100, clientY: 100, pointerId: 1 })
    expect(screen.getByTestId('hive-city-scene').className).toContain('hive-city-scene--panning')
    fireEvent.pointerMove(canvas, { clientX: 140, clientY: 130, pointerId: 1 })
    fireEvent.pointerUp(canvas, { pointerId: 1 })
    expect(screen.getByTestId('hive-city-scene').className).not.toContain('hive-city-scene--panning')
  })

  it('retains user zoom across a new live snapshot and permits explicit refitting', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 16, remodelSeed: 0
    })
    const { rerender } = render(<HivePulseScene status="active" world={world} overview activeAgentsOnly />)
    const canvas = screen.getByTestId('hive-city-canvas')
    Object.defineProperties(canvas, { clientWidth: { configurable: true, value: 1004 }, clientHeight: { configurable: true, value: 476 } })
    const zoomLabel = screen.getByTestId('hive-camera-zoom')
    fireEvent.click(screen.getByRole('button', { name: 'Вписать карту' }))
    for (let i = 0; i < 10; i += 1) fireEvent.wheel(canvas, { deltaY: -100, clientX: 200, clientY: 200 })
    const manualZoom = zoomLabel.textContent
    const city = world.cities[0]!
    const added = { ...city.modules[0]!, id: 'real-added-module', relativePath: 'new-module', name: 'New module' }
    const updated = { ...world, revision: world.revision + 1,
      cities: [{ ...city, modules: [...city.modules, added] }] }
    rerender(<HivePulseScene status="active" world={updated} overview activeAgentsOnly />)
    expect(zoomLabel.textContent).toBe(manualZoom)
    fireEvent.click(screen.getByRole('button', { name: 'Вписать карту' }))
    expect(zoomLabel.textContent).not.toBe(manualZoom)
  })

  it('does not retain an unavailable fallback envelope or share it between workspace keys with the same city id', () => {
    const map = (workspaceKey: string): CityIsland => ({
      id: 'capital-evohime', name: 'same-name', role: 'capital', source: 'live_workspace',
      workspace_key: workspaceKey, status: 'ready', reason: null, ecosystem: 'rust',
      structure_hash: 'a', revision_hash: 'b', accent_hue: 200,
      districts: [{ id: 'core', label: 'Core', kind: 'core' }],
      buildings: [{ id: 'crate', name: 'crate', district_id: 'core', kind: 'library',
        relative_path: 'crate', file_count: 0, line_count: 0, height_weight_bp: 150, language: 'rust' }],
      edges: [], total_files: 0, total_lines: 0
    })
    const mapA = map('a'.repeat(32)), mapB = map('b'.repeat(32))
    const busy = Array.from({ length: 64 }, (_, n) => ({
      id: 'live-worker-' + n, role: 'executor', currentAction: 'executing'
    }))
    const { rerender } = render(<HivePulseScene status="active" projectName="same-name" projectMap={mapA}
      mapAvailability="loading" activeAgents={busy} overview activeAgentsOnly />)
    const canvas = screen.getByTestId('hive-city-canvas')
    Object.defineProperties(canvas, { clientWidth: { configurable: true, value: 1004 }, clientHeight: { configurable: true, value: 476 } })
    fireEvent(window, new Event('resize'))
    const zoomLabel = screen.getByTestId('hive-camera-zoom')
    const fit = () => {
      fireEvent.click(screen.getByRole('button', { name: 'Вписать карту' }))
      return Number.parseInt(zoomLabel.textContent ?? '0', 10)
    }
    rerender(<HivePulseScene status="active" projectName="same-name" projectMap={mapA}
      mapAvailability="available" activeAgents={[]} overview activeAgentsOnly />)
    const firstConfirmed = fit()
    rerender(<HivePulseScene status="active" projectName="same-name" projectMap={mapA}
      mapAvailability="available" activeAgents={busy} overview activeAgentsOnly />)
    const expanded = fit()
    expect(expanded).toBeLessThan(firstConfirmed)
    rerender(<HivePulseScene status="active" projectName="same-name" projectMap={mapA}
      mapAvailability="available" activeAgents={[]} overview activeAgentsOnly />)
    expect(fit()).toBe(expanded)
    rerender(<HivePulseScene status="active" projectName="same-name" projectMap={mapB}
      mapAvailability="available" activeAgents={[]} overview activeAgentsOnly />)
    expect(fit()).toBe(firstConfirmed)

    const fixture = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 1, remodelSeed: 0
    })
    const city = { ...fixture.cities[0]!, id: 'city-eva', projectName: 'same-name' }
    const fallback = { ...fixture, primaryCityId: 'city-eva', cities: [city] }
    expect(pulseSceneProjectIdentity(fallback, mapA, 'same-name')).not.toBe(pulseSceneProjectIdentity(fallback, mapB, 'same-name'))
    const path = 'C:\\Projects\\SameName'
    const authoritative = { ...fallback, cities: [{ ...city, projectPath: path }] }
    expect(pulseSceneProjectIdentity(authoritative, null, 'renamed')).toBe(
      pulseSceneProjectIdentity(fallback, map(cityWorkspaceKey(path)), 'same-name'))
    // The configured selection remains authoritative even if a later
    // authoritative Survey snapshot causes the scan prop to disappear.
    expect(pulseSceneProjectIdentity(fallback, map(cityWorkspaceKey(path)), 'same-name', path)).toBe(
      pulseSceneProjectIdentity(fallback, null, 'same-name', path))
  })

  it('fits the complete layout to the available viewport', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 3,
      agentCount: 15,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world)
    const fitted = fitPulseLayoutCamera(layout, 1200, 800)
    const fittedToSmallViewport = fitPulseLayoutCamera(layout, 600, 400)

    expect(fitted.zoom).toBeGreaterThanOrEqual(MIN_CAMERA_ZOOM)
    expect(fitted.zoom).toBeLessThanOrEqual(MAX_CAMERA_ZOOM)
    expect(fittedToSmallViewport.zoom).toBeLessThan(fitted.zoom)
    expect(fitted.x).toBeCloseTo(fittedToSmallViewport.x, 6)
    expect(fitted.y).toBeCloseTo(fittedToSmallViewport.y, 6)
  })

  it('centers full planet, satellite, and label bounds with at least a 10% edge reserve at real viewport sizes', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 3, agentCount: 16, remodelSeed: 0
    })
    const layout = buildPulseLayout(world, true, true, true)
    for (const [width, height] of [[1280, 1032], [900, 720], [640, 720], [390, 720]] as const) {
      const camera = fitPulseLayoutCamera(layout, width, height, overviewSceneInsets(width, height), undefined, true, true)
      for (let phase = 0; phase < 8; phase++) {
        const rotated = [layout.primary, ...layout.secondary].map(city => rotatePulseAgents(rotateCosmicSectors(city, phase * Math.PI / 4), phase * Math.PI / 4))
        const extents = rotated.flatMap(city => [
          ...city.clusters.map(cluster => ({ x: cluster.x, y: cluster.y,
            radius: pulseClusterFitExtent(cluster, pulseCitySafePlanetRadius(city)) })),
          ...city.agents.map(agent => ({ x: agent.x, y: agent.y, radius: 46 })),
          { x: city.centerX, y: city.centerY, radius: city.queenRadius + 18 }
        ])
        const left = Math.min(...extents.map(item => width / 2 + (item.x - camera.x) * camera.zoom - item.radius * camera.zoom))
        const right = Math.max(...extents.map(item => width / 2 + (item.x - camera.x) * camera.zoom + item.radius * camera.zoom))
        const top = Math.min(...extents.map(item => height / 2 + (item.y - camera.y) * camera.zoom - item.radius * camera.zoom))
        const bottom = Math.max(...extents.map(item => height / 2 + (item.y - camera.y) * camera.zoom + item.radius * camera.zoom))
        expect(left).toBeGreaterThanOrEqual(width * .1 - 1)
        expect(width - right).toBeGreaterThanOrEqual(width * .1 - 1)
        expect(top).toBeGreaterThanOrEqual(height * .1 - 1)
        expect(height - bottom).toBeGreaterThanOrEqual(height * .1 - 1)
      }
    }
  })

  it('keeps dense multi-project planet and label bounds apart through independent orbital phases', () => {
    const world = buildHoneycombStudioWorld({
      scenario: 'large', stage: 'pipeline', paused: true, primaryProjectConfigured: true,
      projectCount: 3, agentCount: 64, remodelSeed: 7
    })
    const layout = buildPulseLayout(world, true, true, true, 1280 / 1032, true)
    const cities = [layout.primary, ...layout.secondary]
    expect(cities.length).toBeGreaterThan(1)
    expect(cities.some(city => city.clusters.length >= 6)).toBe(true)
    const phaseCity = cities.find(city => new Set(city.clusters.map(cluster =>
      Math.round(Math.hypot((cluster.x - city.centerX) / (city.orbitStretch?.x ?? 1),
        (cluster.y - city.centerY) / (city.orbitStretch?.y ?? 1))))).size > 1)
    expect(phaseCity).toBeDefined()
    const phaseStart = phaseCity!.clusters.map(cluster => cluster.angle)
    const phaseTurn = rotateCosmicSectors(phaseCity!, Math.PI / 4)
    expect(new Set(phaseTurn.clusters.map((cluster, index) =>
      Math.round((cluster.angle - phaseStart[index]!) * 1e6) / 1e6)).size).toBeGreaterThan(1)
    const safeLimits = new Map(cities.map(city => [city.city.id, pulseCitySafePlanetRadius(city)]))
    // Sampling one revolution is not enough for rings with independent periods:
    // directly verify their phase-independent lower bound.
    for (const city of cities) {
      const sx = city.orbitStretch?.x ?? 1, sy = city.orbitStretch?.y ?? 1
      const points = city.clusters.map(cluster => ({
        x: (cluster.x - city.centerX) / sx, y: (cluster.y - city.centerY) / sy,
        extent: pulseClusterFitExtent(cluster, safeLimits.get(city.city.id)!)
      }))
      for (let i = 0; i < points.length; i++) {
        const a = points[i]!
        for (const b of points.slice(i + 1)) {
          const radialGap = Math.abs(Math.hypot(a.x, a.y) - Math.hypot(b.x, b.y))
          const minimum = radialGap < 1e-5 ? Math.hypot(a.x - b.x, a.y - b.y) : radialGap
          expect(minimum * Math.min(sx, sy)).toBeGreaterThan(a.extent + b.extent)
        }
      }
    }

    for (let phaseIndex = 0; phaseIndex < 64; phaseIndex += 1) {
      const phase = phaseIndex * Math.PI / 32
      for (const city of cities) {
        const turned = rotateCosmicSectors(city, phase)
        const extent = (cluster: (typeof city.clusters)[number]): number =>
          pulseClusterFitExtent(cluster, safeLimits.get(city.city.id)!)
        for (let left = 0; left < turned.clusters.length; left += 1) {
          const a = turned.clusters[left]!
          for (const b of turned.clusters.slice(left + 1)) {
            expect(Math.hypot(a.x - b.x, a.y - b.y)).toBeGreaterThan(extent(a) + extent(b))
          }
        }
      }
    }

    const fitViewports = [[1280, 1032], [1440, 900], [900, 720], [640, 720]] as const
    for (const [width, height] of fitViewports) {
      const camera = fitPulseLayoutCamera(layout, width, height, overviewSceneInsets(width, height), undefined, true, true)
      for (let phaseIndex = 0; phaseIndex < 8; phaseIndex += 1) {
        const turnedCities = cities.map(city => rotateCosmicSectors(city, phaseIndex * Math.PI / 4))
        const extents = turnedCities.flatMap(city => city.clusters.map(cluster => ({
          x: cluster.x, y: cluster.y, radius: pulseClusterFitExtent(cluster, safeLimits.get(city.city.id)!)
        })))
        const left = Math.min(...extents.map(item => width / 2 + (item.x - camera.x) * camera.zoom - item.radius * camera.zoom))
        const right = Math.max(...extents.map(item => width / 2 + (item.x - camera.x) * camera.zoom + item.radius * camera.zoom))
        const top = Math.min(...extents.map(item => height / 2 + (item.y - camera.y) * camera.zoom - item.radius * camera.zoom))
        const bottom = Math.max(...extents.map(item => height / 2 + (item.y - camera.y) * camera.zoom + item.radius * camera.zoom))
        expect(left).toBeGreaterThanOrEqual(width * .1 - 1)
        expect(width - right).toBeGreaterThanOrEqual(width * .1 - 1)
        expect(top).toBeGreaterThanOrEqual(height * .1 - 1)
        expect(height - bottom).toBeGreaterThanOrEqual(height * .1 - 1)
      }
    }
  })

  it('fits actual overview node extents without reserving the full imaginary agent ring', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 2, remodelSeed: 0
    })
    const layout = buildPulseLayout(world, true, true, true)
    const legacy = fitPulseLayoutCamera(layout, 980, 740, 30)
    const overview = fitPulseLayoutCamera(layout, 980, 740, 30, undefined, true)
    expect(legacy.zoom).toBeGreaterThan(0)
    expect(overview.zoom).toBeGreaterThan(0)
    for (const cluster of layout.primary.clusters) {
      const x = 490 + (cluster.x - overview.x) * overview.zoom
      const y = 370 + (cluster.y - overview.y) * overview.zoom
      const extent = cluster.radius / Math.SQRT2 * overview.zoom
      expect(x - extent).toBeGreaterThanOrEqual(0)
      expect(x + extent).toBeLessThanOrEqual(980)
      expect(y - extent).toBeGreaterThanOrEqual(0)
      expect(y + extent).toBeLessThanOrEqual(740)
    }
  })

  it('fits every angular position of the rotating ring with a stationary overview camera', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 16, remodelSeed: 0
    })
    const layout = buildPulseLayout(world, true, true, true)
    const camera = fitPulseLayoutCamera(layout, 1200, 800, 38, undefined, true, true)
    for (let i = 0; i < 24; i += 1) {
      const primary = rotatePulseCity(layout.primary, i * Math.PI / 12)
      const other = fitPulseLayoutCamera({ ...layout, primary }, 1200, 800, 38, undefined, true, true)
      expect(other.x).toBeCloseTo(camera.x, 6)
      expect(other.y).toBeCloseTo(camera.y, 6)
      expect(Math.abs(other.zoom - camera.zoom)).toBeLessThanOrEqual(0.011)
      for (const cluster of primary.clusters) {
        const extent = (cluster.radius * 1.03 + 16) * camera.zoom
        const x = 600 + (cluster.x - camera.x) * camera.zoom
        const y = 400 + (cluster.y - camera.y) * camera.zoom
        expect(x - extent).toBeGreaterThanOrEqual(0)
        expect(x + extent).toBeLessThanOrEqual(1200)
        expect(y - extent).toBeGreaterThanOrEqual(0)
        expect(y + extent).toBeLessThanOrEqual(800)
      }
    }
  })

  it('widens automatic framing for a long detour without altering the camera center', () => {
    const camera = { x: 0, y: 0, zoom: 1 }
    expect(limitPulseCameraToPaths(camera, 1000, 800, [])).toBe(1)
    const path = [{ x: 0, y: 0 }, { x: 900, y: -500 }]
    const zoom = limitPulseCameraToPaths(camera, 1000, 800, [path])
    expect(zoom).toBeCloseTo(472 / 900, 6)
    expect(camera).toEqual({ x: 0, y: 0, zoom: 1 })
    expect(limitPulseCameraToPaths({ ...camera, zoom }, 1000, 800, [])).toBe(zoom)
  })

  it('puts two agents on opposite sides of the Queen on the overview map', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 2,
      remodelSeed: 0
    })
    const { primary } = buildPulseLayout(world, false, true)
    expect(primary.agents).toHaveLength(2)
    expect(primary.agents[0]!.x).toBeGreaterThan(primary.centerX)
    expect(primary.agents[1]!.x).toBeLessThan(primary.centerX)
    for (const agent of primary.agents) expect(agent.y).toBeCloseTo(primary.centerY)
  })

  it('lays out compact real district cards and fixed agent homes around the Queen', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 5, remodelSeed: 0
    })
    const { primary } = buildPulseLayout(world, false, true, true)
    const withoutDispatches = buildPulseLayout({ ...world, activeDispatches: [] }, false, true, true).primary
    expect(primary.cityBlocks).toBe(true)
    expect(primary.clusters.length).toBeGreaterThan(0)
    expect(primary.clusters.map(({ id, x, y }) => ({ id, x, y })))
      .toEqual(withoutDispatches.clusters.map(({ id, x, y }) => ({ id, x, y })))
    expect(primary.agents.map(({ id, x, y }) => ({ id, x, y })))
      .toEqual(withoutDispatches.agents.map(({ id, x, y }) => ({ id, x, y })))
    for (const [index, district] of primary.clusters.entries()) {
      expect(district.moduleRotation).toBe(0)
      expect(district.modulePattern).toBe('honeycomb')
      const half = district.radius / Math.SQRT2
      const centerDistance = Math.hypot(district.x - primary.centerX, district.y - primary.centerY)
      expect(centerDistance).toBeGreaterThan(district.radius + primary.queenRadius)
      for (const agent of primary.agents) {
        expect(Math.hypot(district.x - agent.x, district.y - agent.y)).toBeGreaterThan(district.radius + 20)
      }
      if (district.modules.length === 1) expect(half).toBe(49)
      district.modules.forEach((_, moduleIndex) => {
        const offset = clusterModuleOffset(district, moduleIndex)
        expect(Math.max(Math.abs(offset.x), Math.abs(offset.y)) + PULSE_MODULE_RADIUS).toBeLessThan(half)
      })
      for (const other of primary.clusters.slice(index + 1)) {
        const separation = half + other.radius / Math.SQRT2
        expect(Math.max(Math.abs(district.x - other.x), Math.abs(district.y - other.y))).toBeGreaterThan(separation)
      }
    }
  })

  it('keeps the planet envelope and satellite identities across worker churn and reordered polls', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 16, remodelSeed: 0
    })
    const build = (state: HoneycombWorldState, floors?: ReadonlyMap<string, number>) =>
      buildPulseLayout(state, true, true, true, 1, true, floors)
    const initial = build(world)
    const geometry = (layout: ReturnType<typeof build>) => layout.primary.clusters.map(cluster => ({
      id: cluster.id, x: cluster.x, y: cluster.y, radius: cluster.radius,
      modules: cluster.modules.map(module => module.id)
    }))
    const idle = { ...world, activeDispatches: [], revision: world.revision + 1,
      cities: world.cities.map(city => ({ ...city,
        modules: [...city.modules].reverse(),
        sectors: city.sectors.map(sector => ({ ...sector, agents: sector.agents.map(agent => ({ ...agent, busy: false, activeTripId: null })) }))
      })) }
    const quiet = build(idle)
    expect(quiet.primary.agents).toHaveLength(0)
    // Retained inactive agents reserve only clearance, not fake visible homes.
    expect(geometry(quiet)).toEqual(geometry(initial))
    expect(pulseOverviewFitKey(quiet)).toBe(pulseOverviewFitKey(initial))
    const retired = { ...idle, cities: idle.cities.map(city => ({ ...city, sectors: [] })) }
    const afterRetirement = build(retired, planetAgentEnvelopes(quiet))
    expect(geometry(afterRetirement)).toEqual(geometry(initial))
    expect(pulseOverviewFitKey(afterRetirement)).toBe(pulseOverviewFitKey(initial))
    const restarted = build({ ...world, revision: world.revision + 2 }, planetAgentEnvelopes(afterRetirement))
    expect(geometry(restarted)).toEqual(geometry(initial))
    expect(restarted.primary.agents).toHaveLength(initial.primary.agents.length)
    for (const agent of restarted.primary.agents) {
      expect(Math.hypot(agent.x - restarted.primary.centerX, agent.y - restarted.primary.centerY))
        .toBeGreaterThan(stellarBodyRadius(restarted.primary.queenRadius) + 46)
    }
    for (const planet of restarted.primary.clusters) for (const agent of restarted.primary.agents) {
      expect(Math.hypot(planet.x - agent.x, planet.y - agent.y))
        .toBeGreaterThan(cosmicClusterClearanceExtent(planet, cosmicDisplayPlanetRadius(planet)) + 36)
    }
    const city = world.cities[0]!
    const added = { ...city.modules[0]!, id: 'real-added-module', relativePath: 'new-module', name: 'New module' }
    const changed = build({ ...world, cities: [{ ...city, modules: [...city.modules, added] }] }, planetAgentEnvelopes(restarted))
    expect(changed.primary.clusters.flatMap(cluster => cluster.modules).some(module => module.id === added.id)).toBe(true)
    for (const [index, planet] of changed.primary.clusters.entries()) for (const other of changed.primary.clusters.slice(index + 1)) {
      expect(Math.hypot(planet.x - other.x, planet.y - other.y)).toBeGreaterThan(planet.radius + other.radius)
    }
  })

  it('separates all real district cards for the large constellation', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 16, remodelSeed: 0, scenario: 'large'
    })
    const { primary } = buildPulseLayout(world, false, true, true)
    expect(primary.clusters.flatMap((cluster) => cluster.modules)).toHaveLength(240)
    for (const [index, district] of primary.clusters.entries()) {
      for (const other of primary.clusters.slice(index + 1)) {
        const separation = district.radius + other.radius
        expect(Math.hypot(district.x - other.x, district.y - other.y)).toBeGreaterThan(separation)
      }
    }
  })

  it('packs individual modules in an axial honeycomb without overlap', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 5, remodelSeed: 0, scenario: 'large'
    })
    const { primary } = buildPulseLayout(world, false, true, true)
    for (const district of primary.clusters) {
      expect(district.modulePattern).toBe('honeycomb')
      const offsets = district.modules.map((_, index) => clusterModuleOffset(district, index))
      expect(offsets[0]).toEqual({ x: 0, y: 0 })
      for (const [index, node] of offsets.entries()) {
        for (const other of offsets.slice(index + 1)) {
          expect(Math.hypot(node.x - other.x, node.y - other.y)).toBeGreaterThan(PULSE_MODULE_RADIUS * 2)
        }
      }
    }
  })

  it('adapts the fixed constellation to wide and tall viewports without shrinking node separation', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 16, remodelSeed: 0
    })
    const normal = buildPulseLayout(world, false, true, true, 1).primary
    const wide = buildPulseLayout(world, false, true, true, 2).primary
    const tall = buildPulseLayout(world, false, true, true, 0.5).primary
    for (const [i, node] of normal.clusters.entries()) {
      expect(wide.clusters[i]!.radius).toBe(node.radius)
      expect(tall.clusters[i]!.radius).toBe(node.radius)
      expect(Math.abs(wide.clusters[i]!.x)).toBeGreaterThanOrEqual(Math.abs(node.x))
      expect(Math.abs(tall.clusters[i]!.y)).toBeGreaterThanOrEqual(Math.abs(node.y))
    }
    const withoutDispatches = buildPulseLayout({ ...world, activeDispatches: [] }, false, true, true, 2).primary
    expect(wide.agents.map(({ id, x, y }) => ({ id, x, y }))).toEqual(withoutDispatches.agents.map(({ id, x, y }) => ({ id, x, y })))
  })

  it('fits eight idle sectors onto a compact, phase-safe overview', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: true, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 2, remodelSeed: 0
    })
    const city = world.cities[0]!
    const modules = Array.from({ length: 8 }, (_, index) => ({
      ...city.modules[0]!, id: `sector-module-${index}`, relativePath: `sector-${index}`,
      sectorId: `sector-${index}`, sectorLabel: `Core ${index + 1}`
    }))
    const layout = buildPulseLayout({ ...world, activeDispatches: [],
      cities: [{ ...city, sectors: [], modules }] }, true, true, true, 2.4, true)
    const { primary } = layout
    expect(primary.clusters).toHaveLength(8)
    const sx = primary.orbitStretch!.x, sy = primary.orbitStretch!.y
    const rings = new Set(primary.clusters.map(cluster =>
      Math.round(Math.hypot(cluster.x / sx, cluster.y / sy))))
    expect(rings.size).toBe(1)
    const camera = fitPulseLayoutCamera(layout, 1640, 625, overviewSceneInsets(1640, 625), undefined, true, true)
    expect(camera.zoom).toBeGreaterThan(.20)
    const safe = pulseCitySafePlanetRadius(primary)
    for (const cluster of primary.clusters) {
      expect(safe).toBeGreaterThanOrEqual(cosmicDisplayPlanetRadius(cluster))
      expect(stellarBodyRadius(primary.queenRadius)).toBeGreaterThan(planetBodyRadius(cosmicDisplayPlanetRadius(cluster)))
    }
  })

  it('sizes labelled planets by full multiline names and keeps the Queen largest', () => {
    const short = planetLabelGeometry('Core')
    const label = 'Governance and Quality Assurance'
    const long = planetLabelGeometry(label)
    expect(long.lines.length).toBeGreaterThan(1)
    expect(long.lines.join(' ')).toBe(label)
    expect(long.radius).toBeGreaterThan(short.radius)
    const oneWord = 'PresentationArchitectureSynchronization'
    expect(planetLabelGeometry(oneWord).lines.join('')).toBe(oneWord)
    expect(planetLabelGeometry(oneWord).lines.join('')).not.toContain('…')

    const world = buildHoneycombStudioWorld({
      scenario: 'large', stage: 'pipeline', paused: true, primaryProjectConfigured: true,
      projectCount: 2, agentCount: 16, remodelSeed: 7
    })
    const layout = buildPulseLayout(world, true, true, true, 1.8, true)
    for (const city of [layout.primary, ...layout.secondary]) {
      const cap = pulseCitySafePlanetRadius(city)
      for (const cluster of city.clusters) {
        expect(cap).toBeGreaterThanOrEqual(cosmicDisplayPlanetRadius(cluster))
        if (city.city.hasQueenCitadel) expect(stellarBodyRadius(city.queenRadius))
          .toBeGreaterThan(planetBodyRadius(cosmicDisplayPlanetRadius(cluster)))
      }
    }
  })

  it('wraps full names without ellipses, even when a word is wider than one line', () => {
    const measure = (value: string): number => Array.from(value).length
    expect(wrapPulseLabel('Исследователь правил проекта', 16, measure))
      .toEqual(['Исследователь', 'правил проекта'])
    const word = 'АвтоматизированныйИсследователь'
    const lines = wrapPulseLabel(word, 8, measure)
    expect(lines.join('')).toBe(word)
    expect(lines.every((line) => measure(line) <= 8)).toBe(true)
  })

  it('keeps long district captions fully inside both edges of an overview viewport', () => {
    const viewport = { x: 8, y: 12, width: 420, height: 260 }
    const measure = (value: string): number => Array.from(value).length * 7
    const label = 'АвтоматизированныйМодульСинхронизацииИндексации проекта'
    for (const anchor of [{ x: 26, y: 100, radius: 20 }, { x: 407, y: 100, radius: 20 }]) {
      const occupied = [{ x: anchor.x - 20, y: anchor.y - 20, width: 40, height: 40 }]
      const placed = placePulseModuleLabel(anchor, label, '135 файлов', viewport, occupied, measure, measure)
      expect(placed).not.toBeNull()
      if (!placed) throw new Error('No room for district caption')
      expect(placed.box.x).toBeGreaterThanOrEqual(viewport.x)
      expect(placed.box.x + placed.box.width).toBeLessThanOrEqual(viewport.x + viewport.width)
      expect(placed.box.y).toBeGreaterThanOrEqual(viewport.y)
      expect(placed.box.y + placed.box.height).toBeLessThanOrEqual(viewport.y + viewport.height)
      expect(placed.lines.join('').replace(/\s/g, '')).toBe(label.replace(/\s/g, ''))
      expect(placed.detail).toBe('135 файлов')
    }
  })

  it('places a crowded group of labels within the viewport without overlaps', () => {
    const viewport = { x: 8, y: 10, width: 352, height: 238 }
    const anchor = { x: 182, y: 121, radius: 12 }
    const occupied = [{ x: 170, y: 109, width: 24, height: 24 }]
    for (let index = 0; index < 6; index += 1) {
      const label = placePulseLabel(anchor, { width: 136, height: 27 }, viewport, occupied)
      expect(label).not.toBeNull()
      if (!label) throw new Error('No room for the label')
      expect(label.x).toBeGreaterThanOrEqual(viewport.x)
      expect(label.y).toBeGreaterThanOrEqual(viewport.y)
      expect(label.x + label.width).toBeLessThanOrEqual(viewport.x + viewport.width)
      expect(label.y + label.height).toBeLessThanOrEqual(viewport.y + viewport.height)
      for (const box of occupied) {
        const overlaps = label.x < box.x + box.width && label.x + label.width > box.x
          && label.y < box.y + box.height && label.y + label.height > box.y
        expect(overlaps).toBe(false)
      }
      occupied.push(label)
    }
  })

  it('shows active work separately from EvaPulse waiting for limits', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 1,
      remodelSeed: 0
    })

    render(
      <HivePulseScene
        status="waiting_for_limits"
        world={world}
        activeAgents={[{ id: 'agent-1', role: 'executor', currentAction: 'executing' }]}
      />
    )

    expect(screen.getByTestId('hive-active-work-status').textContent).toContain('Агенты выполняют задачи')
    const limit = screen.getByTestId('hive-observation-waiting-status')
    expect(limit.textContent).toBe('Ожидание лимита')
    expect(limit.getAttribute('title')).toBe('Фоновое наблюдение ждёт лимита')
    expect(limit.getAttribute('aria-label')).toBe('Фоновое наблюдение ждёт лимита')
    expect(screen.queryByTestId('hive-pulse-paused')).toBeNull()
  })

  it.each([
    ['partial', 'Неполная карта', 'Сканирование неполное; счётчики могут быть неполными'],
    ['stale', 'Карта устарела', 'Показана последняя доступная карта; данные могли измениться']
  ] as const)('renders actual %s modules on a cold empty city with compact status', (status, label, detail) => {
    render(
      <HivePulseScene status="active" mapAvailability="available" projectMap={{
        id: 'capital-evohime', name: 'fixture', role: 'capital', source: 'live_workspace',
        status, reason: 'scan_timeout', ecosystem: 'rust',
        structure_hash: 'a', revision_hash: 'b', accent_hue: 200,
        districts: [{ id: 'core', label: 'Core', kind: 'core' }],
        buildings: [{ id: 'crate', name: 'crate', district_id: 'core', kind: 'library',
          relative_path: 'crate', file_count: 0, line_count: 0, height_weight_bp: 150, language: 'rust' }],
        edges: [], total_files: 0, total_lines: 0
      }} />
    )
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-project-building-count')).toBe('1')
    const partial = screen.getByTestId('hive-map-partial')
    expect(partial.textContent).toBe(label)
    expect(partial.getAttribute('title')).toBe(detail)
    expect(partial.getAttribute('aria-label')).toBe(detail)
    expect(partial.tabIndex).toBe(0)
    expect(screen.queryByTestId('hive-map-unavailable')).toBeNull()
  })

  it('visualizes active agents from the Hive snapshot while the project map is unavailable', () => {
    render(
      <HivePulseScene
        status="active"
        mapAvailability="unavailable"
        activeAgents={[{ id: 'agent-1', role: 'executor', currentAction: 'executing' }]}
      />
    )

    const unavailable = screen.getByTestId('hive-map-unavailable')
    expect(unavailable.textContent).toBe('Карта недоступна')
    expect(unavailable.getAttribute('title')).toBe('Карта проекта недоступна')
    expect(unavailable.getAttribute('aria-label')).toBe('Карта проекта недоступна')
    expect(screen.getByTestId('hive-active-work-status').textContent).toContain('Агенты выполняют задачи')
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-visible-active-agents')).toBe('1')
    expect(screen.queryByTestId('hive-pulse-paused')).toBeNull()
  })

  it('draws one node per active agent when the live task id differs from the map node id', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: true,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 1,
      remodelSeed: 0
    })
    const mapAgent = world.cities[0]!.sectors.flatMap((sector) => sector.agents)[0]!
    const activeAgents = [{
      id: 'child-task-1',
      displayName: mapAgent.name,
      role: mapAgent.role,
      currentAction: 'researching'
    }]
    const syncedWorld = syncLiveHiveWorld(world, activeAgents, { paused: false, queenWorking: true })

    render(
      <HivePulseScene
        status="active"
        world={syncedWorld}
        activeAgents={activeAgents}
        activeAgentsOnly
      />
    )

    expect(screen.getByTestId('hive-city-scene').getAttribute('data-visible-active-agents')).toBe('1')
  })

  it('stops journeys without a redundant lower pause badge when the hive is paused', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: true,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 3,
      remodelSeed: 0
    })

    const { rerender } = render(<HivePulseScene status="disabled" world={world} />)
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-paused')).toBe('true')
    expect(screen.queryByTestId('hive-pulse-paused')).toBeNull()
    expect(document.querySelector('.hive-city-scene__status-badges')).toBeNull()

    const state = createPulseJourneyState()
    expect(stepForSec(state, world, 5)).toHaveLength(0)
    expect(state.journeys.size).toBe(0)

    rerender(<HivePulseScene status="idle" world={{ ...world, paused: false }} overview activeAgentsOnly activeAgents={[]} />)
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-paused')).toBe('false')
    expect(document.querySelector('.hive-city-scene__status-badges')).toBeNull()
  })
})

describe('pulse layout (кластеры без пересечений)', () => {
  it('shows only working agents in the live layout and removes them after completion', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 3, remodelSeed: 0
    })
    const city = world.cities[0]!
    const agentIds = city.sectors.flatMap((sector) => sector.agents.map((agent) => agent.id))
    const withOneActive = {
      ...world,
      cities: world.cities.map((item) => ({
        ...item,
        sectors: item.sectors.map((sector) => ({
          ...sector,
          agents: sector.agents.map((agent) => ({ ...agent, busy: agent.id === agentIds[0] }))
        }))
      }))
    }
    expect(buildPulseLayout(withOneActive, true).primary.agents.map((agent) => agent.id)).toEqual([agentIds[0]])
    const completed = {
      ...withOneActive,
      cities: withOneActive.cities.map((item) => ({
        ...item,
        sectors: item.sectors.map((sector) => ({
          ...sector, agents: sector.agents.map((agent) => ({ ...agent, busy: false }))
        }))
      }))
    }
    expect(buildPulseLayout(completed, true).primary.agents).toHaveLength(0)
    expect(buildPulseLayout(withOneActive).primary.agents).toHaveLength(3)
  })

  it('uses the architect-selected district even when dependency edges connect all modules', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 2,
      remodelSeed: 0
    })
    const city = world.cities[0]!
    const designedCity = {
      ...city,
      modules: city.modules.map((module) => ({
        ...module,
        sectorId: 'architecture',
        sectorLabel: 'Архитектура',
        sectorHue: 214
      }))
    }
    const groups = groupModulesIntoClusters(designedCity)

    expect(groups).toHaveLength(1)
    expect(groups[0]?.modules).toHaveLength(city.modules.length)
    expect(groups[0]?.label).toBe('Архитектура')
    expect(groups[0]?.accentHue).toBe(214)
  })

  it('groups accessing agents contiguously and places their cluster inside the group arc', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 15,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world)
    const primary = layout.primary
    expect(primary.agents.length).toBe(15)
    expect(primary.clusters.length).toBeGreaterThan(0)

    const byAngle = [...primary.agents].sort((a, b) => a.angle - b.angle)
    let checked = 0
    for (const cluster of primary.clusters) {
      if (cluster.accessAgentIds.length === 0) continue
      checked += 1
      // Агенты кластера стоят на кольце подряд (без чужих агентов между ними).
      const indices = cluster.accessAgentIds
        .map((id) => byAngle.findIndex((agent) => agent.id === id))
        .sort((a, b) => a - b)
      expect(indices.length).toBeGreaterThan(0)
      expect(indices[indices.length - 1]! - indices[0]! + 1).toBe(indices.length)
      // Кластер лежит внутри угловой дуги своей группы.
      const angles = indices.map((i) => byAngle[i]!.angle)
      expect(cluster.angle).toBeGreaterThanOrEqual(Math.min(...angles) - 1e-9)
      expect(cluster.angle).toBeLessThanOrEqual(Math.max(...angles) + 1e-9)
    }
    expect(checked).toBeGreaterThan(0)
  })

  it('routes file pulses directly when possible and uses detours when needed', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 15,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world)
    const state = createPulseJourneyState()
    let straightChecked = 0
    let detourChecked = 0
    for (const dispatch of world.activeDispatches) {
      if (dispatch.pulseKind !== 'file_access') continue
      const agent = layout.primary.agents.find((a) => a.id === dispatch.agentId)
      expect(agent).toBeDefined()
      const cluster = layout.primary.clusters.find((c) =>
        c.modules.some((module) => module.id === dispatch.toNodeId)
      )
      expect(cluster).toBeDefined()
      expect(cluster!.accessAgentIds).toContain(dispatch.agentId)

      const journey = buildJourney(dispatch, layout.primary)
      expect(journey).not.toBeNull()
      const path = journey!.path
      expect(path.length).toBeGreaterThanOrEqual(2)
      if (path.length === 2) {
        // Прямая проведена от агента к кружку целевого модуля внутри
        // кластера и ничего не пересекает.
        expect(path[0]!.x).toBeCloseTo(agent!.x, 6)
        expect(path[0]!.y).toBeCloseTo(agent!.y, 6)
        const module = cluster!.modules.find((m) => m.id === dispatch.toNodeId)
        expect(module).toBeDefined()
        const offset = clusterModuleOffset(cluster!, cluster!.modules.indexOf(module!))
        const moduleX = cluster!.x + offset.x
        const moduleY = cluster!.y + offset.y
        // Конец пути — на краю кружка модуля (зазор PULSE_MODULE_RADIUS + 3).
        expect(Math.hypot(path[1]!.x - moduleX, path[1]!.y - moduleY)).toBeCloseTo(
          PULSE_MODULE_RADIUS + 3,
          0
        )
        // И заведомо внутри круга кластера, а не в его центре.
        expect(Math.hypot(path[1]!.x - cluster!.x, path[1]!.y - cluster!.y)).toBeLessThan(
          cluster!.radius
        )
        straightChecked += 1
      } else {
        // Обход может использовать радиальный вход, мягкую дугу или орбиту.
        expect(path[0]!.x).toBeCloseTo(agent!.x, 6)
        expect(path[0]!.y).toBeCloseTo(agent!.y, 6)
        const module = cluster!.modules.find((m) => m.id === dispatch.toNodeId)
        expect(module).toBeDefined()
        const offset = clusterModuleOffset(cluster!, cluster!.modules.indexOf(module!))
        const moduleX = cluster!.x + offset.x
        const moduleY = cluster!.y + offset.y
        const end = path[path.length - 1]!
        expect(Math.hypot(end.x - moduleX, end.y - moduleY)).toBeCloseTo(
          PULSE_MODULE_RADIUS + 3,
          0
        )
        detourChecked += 1
      }
      void state
    }
    // В этой симуляции прямых линий достаточно — дуги появляются лишь при блокировке.
    expect(straightChecked).toBeGreaterThan(0)
    expect(detourChecked).toBeGreaterThan(0)
  })

  it('keeps clusters and satellite cities from overlapping', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 3,
      agentCount: 15,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world)
    const all = [layout.primary, ...layout.secondary]
    expect(all.length).toBe(3)

    // Кластеры внутри одного города не пересекаются и не лежат в Королеве.
    for (const cityLayout of all) {
      for (let i = 0; i < cityLayout.clusters.length; i += 1) {
        for (let j = i + 1; j < cityLayout.clusters.length; j += 1) {
          const a = cityLayout.clusters[i]!
          const b = cityLayout.clusters[j]!
          const dist = Math.hypot(a.x - b.x, a.y - b.y)
          expect(dist).toBeGreaterThanOrEqual(a.radius + b.radius - 0.5)
        }
        const cluster = cityLayout.clusters[i]!
        const queenDist = Math.hypot(
          cluster.x - cityLayout.centerX,
          cluster.y - cityLayout.centerY
        )
        expect(queenDist).toBeGreaterThanOrEqual(
          cityLayout.queenRadius + cluster.radius - 0.5
        )
      }
    }

    // Города-сателлиты не пересекаются друг с другом и с кластерами первичного.
    const outerOf = (cityLayout: (typeof all)[number]): number =>
      cityLayout.clusters.reduce(
        (acc, cluster) =>
          Math.max(
            acc,
            Math.hypot(cluster.x - cityLayout.centerX, cluster.y - cityLayout.centerY) +
              cluster.radius
          ),
        0
      )
    const primaryOuterClusters = layout.primary.clusters
    for (let i = 0; i < layout.secondary.length; i += 1) {
      const satellite = layout.secondary[i]!
      const satelliteOuter = outerOf(satellite)
      for (const cluster of primaryOuterClusters) {
        const dist = Math.hypot(
          cluster.x - satellite.centerX,
          cluster.y - satellite.centerY
        )
        expect(dist).toBeGreaterThanOrEqual(satelliteOuter + cluster.radius - 0.5)
      }
      for (let j = i + 1; j < layout.secondary.length; j += 1) {
        const other = layout.secondary[j]!
        const dist = Math.hypot(
          satellite.centerX - other.centerX,
          satellite.centerY - other.centerY
        )
        expect(dist).toBeGreaterThanOrEqual(satelliteOuter + outerOf(other) - 0.5)
      }
    }
  })
})

describe('pulse journeys (тайминги 1с / 1с)', () => {
  it('survives a migration that shrinks the route (leg index clamp)', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 2,
      remodelSeed: 0
    })
    const module = world.cities[0]!.modules[0]!
    const dispatch = {
      id: 'trip-migration',
      cityId: world.primaryCityId,
      agentId: 'agent-1',
      role: 'executor',
      pulseKind: 'file_access',
      fromNodeId: 'anywhere',
      toNodeId: module.id,
      startedAtMs: 0
    } as const
    const worldWithDispatch = { ...world, paused: false, activeDispatches: [dispatch] }
    const layout = buildPulseLayout(worldWithDispatch)
    const state = createPulseJourneyState()
    const built = buildJourney(dispatch, layout.primary)
    expect(built).not.toBeNull()
    // Пульс «уехал» далеко по маршруту, после миграции маршрут короче.
    built!.legIndex = Math.max(1, built!.legs.length - 1)
    built!.legElapsedSec = 999
    state.journeys.set(dispatch.id, built!)
    expect(() =>
      stepPulseJourneys(state, worldWithDispatch, layout.primary, 0.1, 1)
    ).not.toThrow()
    const survived = state.journeys.get(dispatch.id)!
    expect(survived.legIndex).toBeLessThan(survived.legs.length)
  })

  it('removes all travelling visuals when there is no current active dispatch assignment', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline', paused: false, primaryProjectConfigured: true,
      projectCount: 1, agentCount: 2, remodelSeed: 0
    })
    const dispatch = world.activeDispatches[0]!
    const layout = buildPulseLayout(world)
    const state = createPulseJourneyState()
    const journey = buildJourney(dispatch, layout.primary)
    expect(journey).not.toBeNull()
    state.journeys.set(dispatch.id, journey!)

    const idleWorld = { ...world, activeDispatches: [] }
    expect(stepPulseJourneys(state, idleWorld, layout.primary, .1, 1)).toEqual([])
    expect(state.journeys.size).toBe(0)
    expect(pendingFileGuides([], { byDispatch: new Map(), byAgent: new Map() }, state.journeys, state.completed)).toEqual([])
  })

  it('completes each one-shot route once and fires arrival once', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 2,
      remodelSeed: 0
    })
    expect(world.activeDispatches.length).toBeGreaterThan(0)

    const state = createPulseJourneyState()
    const arrivals: string[] = []
    let arrivedCallbacks = 0

    // Чуть меньше одного плеча: ни один пульс не должен завершиться.
    let partial = stepForSec(state, world, PULSE_LEG_SECONDS - 0.2)
    expect(partial).toHaveLength(0)

    // Файловая поездка состоит из двух плеч PULSE_LEG_SECONDS.
    const layout = buildPulseLayout(world)
    let elapsed = PULSE_LEG_SECONDS - 0.2
    while (elapsed < PULSE_LEG_SECONDS * 2 + 0.05) {
      arrivals.push(
        ...stepPulseJourneys(state, world, layout.primary, 0.1, 1, {
          oneShot: true,
          onArrived: () => {
            arrivedCallbacks += 1
          }
        })
      )
      elapsed += 0.1
    }

    expect(arrivals.length).toBeGreaterThan(0)
    // Каждый пульс сообщил о прибытии ровно один раз.
    const uniqueArrivals = new Set(arrivals)
    expect(uniqueArrivals.size).toBe(arrivals.length)
    expect(arrivedCallbacks).toBe(arrivals.length)
  })

  it('routes task, reply and file pulses according to their dispatch endpoints', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 5,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world)

    // This pipeline fixture has five busy agents, each with one active trip.
    // Require every route class under test before checking its endpoints.
    expect(world.activeDispatches).toHaveLength(5)
    expect(new Set(world.activeDispatches.map((dispatch) => dispatch.agentId)).size).toBe(5)
    expect(world.activeDispatches.map((dispatch) => dispatch.pulseKind).sort()).toEqual(
      ['analysis', 'decision', 'file_access', 'task', 'task']
    )
    const reply = world.activeDispatches.find((dispatch) => dispatch.pulseKind === 'analysis')!
    // A report uses the same explicit agent-to-queen endpoints as an analysis reply.
    expect(buildJourney({ ...reply, pulseKind: 'report' }, layout.primary)?.legs.map((leg) => leg.kind)).toEqual([
      'agent_to_queen'
    ])

    for (const dispatch of world.activeDispatches) {
      const agent = layout.primary.agents.find((a) => a.id === dispatch.agentId)
      expect(agent).toBeDefined()
      if (dispatch.pulseKind === 'file_access') {
        const cluster = layout.primary.clusters.find((cluster) =>
          cluster.modules.some((module) => module.id === dispatch.toNodeId)
        )
        expect(cluster).toBeDefined()
        expect(cluster!.accessAgentIds).toContain(dispatch.agentId)
      } else if (dispatch.pulseKind === 'task') {
        expect(buildJourney(dispatch, layout.primary)?.legs.map((leg) => leg.kind)).toEqual([
          'queen_to_agent'
        ])
      } else {
        expect(buildJourney(dispatch, layout.primary)?.legs.map((leg) => leg.kind)).toEqual([
          'agent_to_queen'
        ])
      }
      // Линия королева→агент существует для каждого активного агента.
      expect(agent!.busy).toBe(true)
    }
  })
})

describe('overview traffic presentation', () => {
  it('keeps quiet guides and focused routes without a dense web of full paths', () => {
    expect(pulsePathPresentation(true, false, false, 5)).toBe('guide')
    expect(pulsePathPresentation(true, false, false, 6)).toBe('trail')
    expect(pulsePathPresentation(true, true, false, 16)).toBe('full')
    expect(pulsePathPresentation(true, false, true, 16)).toBe('full')
    expect(pulsePathPresentation(false, false, false, 16)).toBe('full')
  })
})

describe('radial overview labels', () => {
  it('prefers the direction away from the city center', () => {
    const anchor = { x: 200, y: 180, radius: 15 }
    const size = { width: 100, height: 24 }
    const viewport = { x: 0, y: 0, width: 500, height: 400 }
    expect(placePulseLabel(anchor, size, viewport, [], { x: 1, y: 0 }))
      .toEqual({ x: 220, y: 168, ...size })
    expect(placePulseLabel(anchor, size, viewport, [], { x: -1, y: 0 }))
      .toEqual({ x: 80, y: 168, ...size })
    const occupied = [{ x: 220, y: 168, ...size }]
    const fallback = placePulseLabel(anchor, size, viewport, occupied, { x: 1, y: 0 })!
    expect(fallback).not.toEqual(occupied[0])
    expect(fallback.x + fallback.width <= occupied[0]!.x ||
      fallback.x >= occupied[0]!.x + occupied[0]!.width ||
      fallback.y + fallback.height <= occupied[0]!.y ||
      fallback.y >= occupied[0]!.y + occupied[0]!.height).toBe(true)
  })
})

describe('compact overview agent labels', () => {
  it('uses initials and the authentic suffix only in dense compact mode', () => {
    expect(overviewAgentLabel('Индексатор · 1', true, false)).toBe('И · 1')
    expect(overviewAgentLabel('Исследователь SQLite · 6', true, false)).toBe('ИS · 6')
    expect(overviewAgentLabel('Release Coordinator #12', true, false)).toBe('RC · 12')
    expect(overviewAgentLabel('Release Coordinator', true, false)).toBe('RC')
    expect(overviewAgentLabel('Индексатор · 1', true, true)).toBe('Индексатор · 1')
    expect(overviewAgentLabel('Индексатор · 1', false, false)).toBe('Индексатор · 1')
  })
})

it('сохраняет относительное положение имени движущегося агента до реального конфликта', () => {
  const viewport = { x: 0, y: 0, width: 800, height: 600 }
  const size = { width: 90, height: 18 }
  const anchor = { x: 300, y: 250, radius: 15 }
  const previous = { x: -45, y: -40 }
  expect(placePulseLabel(anchor, size, viewport, [], undefined, previous))
    .toEqual({ x: 255, y: 210, width: 90, height: 18 })
  const occupied = [{ x: 250, y: 200, width: 110, height: 40 }]
  const next = placePulseLabel(anchor, size, viewport, occupied, undefined, previous)
  expect(next).not.toEqual({ x: 255, y: 210, width: 90, height: 18 })
  expect(next).not.toBeNull()
})
it('зафиксированный радиальный якорь подписи движется непрерывно при повороте', () => {
  const size = { width: 90, height: 20 }
  const viewport = { x: 0, y: 0, width: 800, height: 600 }
  const first = anchorOrbitLabel({ x: 300, y: 250, radius: 20 }, size, viewport, { x: 1, y: .1 })
  const next = anchorOrbitLabel({ x: 301, y: 251, radius: 20 }, size, viewport, { x: 1, y: .12 })
  expect(Math.hypot(first.x - next.x, first.y - next.y)).toBeLessThan(5)
})

describe('плотная космическая карта: admission подписей', () => {
  const viewport = { x: 8, y: 8, width: 900, height: 360 }
  function candidates(): OrbitLabelCandidate[] {
    return Array.from({ length: 48 }, (_, n) => {
      const angle = n * Math.PI * 2 / 48
      return { id: `sector-${String(n).padStart(2, '0')}`,
        anchor: { x: 458 + Math.cos(angle) * 295, y: 188 + Math.sin(angle) * 125, radius: 5 },
        outward: { x: Math.cos(angle), y: Math.sin(angle) }, priority: n === 47 ? 7 : 0,
        variants: [{ width: 110, height: 30 }, { width: 70, height: 18 }] }
    })
  }
  it('при 48 секторах сохраняет приоритет, не пересекает подписи или тела и скрывает тесные', () => {
    const all = candidates()
    const reserved = all.map(({ anchor }) => ({ x: anchor.x - 5, y: anchor.y - 5, width: 10, height: 10 }))
    const placed = admitOrbitLabels(all, viewport, reserved, new Map(), 20)
    expect(placed[0]?.id).toBe('sector-47')
    expect(placed.length).toBeGreaterThan(5)
    expect(placed.length).toBeLessThan(48)
    for (const [i, item] of placed.entries()) {
      expect(item.box.x).toBeGreaterThanOrEqual(viewport.x)
      expect(item.box.y).toBeGreaterThanOrEqual(viewport.y)
      expect(item.box.x + item.box.width).toBeLessThanOrEqual(viewport.x + viewport.width)
      expect(item.box.y + item.box.height).toBeLessThanOrEqual(viewport.y + viewport.height)
      expect(placed.slice(i + 1).some(other => orbitLabelOverlaps(item.box, other.box))).toBe(false)
      expect(reserved.some(box => orbitLabelOverlaps(item.box, box))).toBe(false)
    }
    expect(admitOrbitLabels([...all].reverse(), viewport, reserved, new Map(), 20)).toEqual(placed)
  })
  it('удерживает свободный прежний слот при движении и использует компактный размер при необходимости', () => {
    const one = candidates()[0]!
    const placed = admitOrbitLabels([one], viewport, [], new Map(), 2)[0]!
    const previous = new Map([[one.id, { variant: placed.variant, slot: placed.slot }]])
    const moved = { ...one, anchor: { ...one.anchor, x: one.anchor.x + 1, y: one.anchor.y + 1 } }
    const next = admitOrbitLabels([moved], viewport, [], previous, 2)[0]!
    expect(next.slot).toBe(placed.slot)
    expect(next.variant).toBe(placed.variant)
    expect(admitOrbitLabels([{ ...one, variants: [{ width: 1000, height: 20 }, { width: 50, height: 16 }] }],
      viewport, [], new Map(), 2)[0]?.variant).toBe(1)
    expect(compactOrbitLabel('Модуль документации', 8, value => value.length)).toBe('Модуль…')
  })
  it('keeps a previously compact planet label without upgrading until explicit inspection', () => {
    const one = candidates()[0]!
    const previous = new Map([[one.id, { variant: 1, slot: 2, priority: 0 }]])
    const stable = admitOrbitLabels([one], viewport, [], previous, 2)[0]!
    expect(stable.variant).toBe(1)
    expect(stable.slot).toBe(2)
    expect(planetLabelPriority(false, false)).toBe(0)
    expect(planetLabelPriority(false, true)).toBe(6)
    expect(planetLabelPriority(true, false)).toBe(7)
    const hovered = admitOrbitLabels([{ ...one, priority: planetLabelPriority(false, true) }], viewport, [], previous, 2)[0]!
    expect(hovered.variant).toBe(0)
    const conflict = admitOrbitLabels([one], viewport, [stable.box], previous, 2)[0]!
    expect(conflict.box).not.toEqual(stable.box)
    expect(orbitLabelOverlaps(conflict.box, stable.box)).toBe(false)
  })
  it('адаптивный отступ увеличивает полезное поле и остаётся ограниченным', () => {
    expect(overviewScenePadding(968, 380)).toBe(11)
    expect(overviewScenePadding(2560, 1440)).toBe(20)
    expect(overviewScenePadding(250, 200)).toBe(10)
    expect(overviewScenePadding(0, 0)).toBe(18)
    expect(overviewSceneInsets(1280, 1032)).toEqual({ x: 141, y: 114 })
    expect(overviewSceneInsets(900, 720)).toEqual({ x: 99, y: 79 })
    expect(overviewSceneInsets(640, 720)).toEqual({ x: 70, y: 79 })
    expect(overviewSceneInsets(390, 720)).toEqual({ x: 43, y: 79 })
  })
})

describe('ограниченный кеш размеров подписей', () => {
  it('повторные кадры 48 секторов не измеряют тот же текст заново', () => {
    const cache = new Map<string, { width: number }>()
    let measures = 0
    const read = (name: string, detail = '', compact = true, width = 208) =>
      cachedOrbitLabelVariant(cache, name, detail, compact, width, () => ({ width: ++measures }))
    const first = Array.from({ length: 48 }, (_, index) => read(`Сектор ${index}`))
    const next = Array.from({ length: 48 }, (_, index) => read(`Сектор ${index}`))
    expect(next).toEqual(first)
    expect(measures).toBe(48)
    read('Сектор 0', '', true, 140)
    read('Сектор 0', '', false)
    read('Сектор 0', '2 модуля', false)
    expect(measures).toBe(51)
    cache.clear()
    read('Сектор 0')
    expect(measures).toBe(52)
  })
  it('ограничивает кеш и сохраняет недавно использованные и пустые результаты', () => {
    const cache = new Map<string, number | null>()
    let calls = 0
    const read = (name: string) => cachedOrbitLabelVariant(cache, name, '', true, 208, () => {
      calls += 1
      return name === 'empty' ? null : calls
    })
    expect(read('empty')).toBeNull()
    expect(read('empty')).toBeNull()
    expect(calls).toBe(1)
    for (let index = 0; index < ORBIT_LABEL_VARIANT_CACHE_LIMIT - 1; index++) read(String(index))
    read('empty')
    read('new')
    expect(cache.size).toBe(ORBIT_LABEL_VARIANT_CACHE_LIMIT)
    const before = calls
    expect(read('empty')).toBeNull()
    expect(calls).toBe(before)
    read('0')
    expect(calls).toBe(before + 1)
  })
})
