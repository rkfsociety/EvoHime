// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'

import {
  HivePulseScene,
  MAX_CAMERA_ZOOM,
  MIN_CAMERA_ZOOM,
  PULSE_LEG_SECONDS,
  buildPulseLayout,
  createPulseJourneyState,
  groupModulesIntoClusters,
  stepPulseJourneys,
  type PulseJourneyState
} from '../src/renderer/src/components/hive'
import { buildHoneycombStudioWorld } from '../src/renderer/src/hive-studio-simulation'
import type { HoneycombWorldState } from '../src/shared/hive-city-map'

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

describe('HivePulseScene (2D Canvas, пульсы)', () => {
  afterEach(() => {
    cleanup()
  })

  it('renders 2D canvas in fallback mode when world is omitted', () => {
    const { rerender } = render(<HivePulseScene status="observing" />)
    const scene = screen.getByTestId('hive-city-scene')
    expect(scene.getAttribute('data-mode')).toBe('2d-canvas')
    expect(scene.getAttribute('data-status')).toBe('observing')
    expect(screen.getByTestId('hive-city-canvas')).toBeTruthy()

    rerender(<HivePulseScene status="active" />)
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-status')).toBe('active')
  })

  it('clamps zoom within [MIN_CAMERA_ZOOM, MAX_CAMERA_ZOOM] and supports MMB pan', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      evaSourceConfigured: true,
      projectCount: 2,
      agentCount: 4,
      exitsOverride: 'auto',
      remodelSeed: 0
    })

    render(<HivePulseScene status="active" world={world} queenWorking />)
    const canvas = screen.getByTestId('hive-city-canvas')
    const zoomLabel = screen.getByTestId('hive-camera-zoom')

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

  it('shows the pause badge and stops journeys when the hive is paused', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: true,
      evaSourceConfigured: true,
      projectCount: 1,
      agentCount: 3,
      exitsOverride: 'auto',
      remodelSeed: 0
    })

    render(<HivePulseScene status="disabled" world={world} />)
    expect(screen.getByTestId('hive-pulse-paused')).toBeTruthy()

    const state = createPulseJourneyState()
    expect(stepForSec(state, world, 5)).toHaveLength(0)
    expect(state.journeys.size).toBe(0)
  })
})

describe('pulse layout (кластеры без пересечений)', () => {
  it('groups modules connected by dependency edges into one cluster', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      evaSourceConfigured: true,
      projectCount: 1,
      agentCount: 2,
      exitsOverride: 'auto',
      remodelSeed: 0
    })
    const city = world.cities[0]!
    const groups = groupModulesIntoClusters(city)
    // Пайплайн строит цепочку рёбер модуль→модуль: всё связывается в один кластер.
    expect(groups).toHaveLength(1)
    expect(groups[0]!.modules.length).toBe(city.modules.length)
  })

  it('keeps every anchored cluster strictly inside its anchor agent sector (no line crossings)', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      evaSourceConfigured: true,
      projectCount: 1,
      agentCount: 6,
      exitsOverride: 'auto',
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world)
    const primary = layout.primary
    expect(primary.agents.length).toBeGreaterThan(0)
    expect(primary.clusters.length).toBeGreaterThan(0)

    const normalize = (angle: number): number => {
      const tau = Math.PI * 2
      const wrapped = angle % tau
      return wrapped < 0 ? wrapped + tau : wrapped
    }
    const inSector = (angle: number, start: number, end: number): boolean => {
      const a = normalize(angle)
      const s = normalize(start)
      const e = normalize(end)
      return s <= e ? a >= s && a <= e : a >= s || a <= e
    }

    for (const cluster of primary.clusters) {
      if (cluster.anchorAgentId === null) continue
      const sector = primary.agentSectors.get(cluster.anchorAgentId)
      expect(sector).toBeDefined()
      // Кластер якорного агента не покидает его сектор: линия агент→кластер
      // не может пересечь лучи соседних агентов.
      expect(inSector(cluster.angle, sector!.start, sector!.end)).toBe(true)
    }
  })
})

describe('pulse journeys (тайминги 1с / 1с)', () => {
  it('completes a one-shot round trip in exactly 2 seconds and fires arrival once', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      evaSourceConfigured: true,
      projectCount: 1,
      agentCount: 2,
      exitsOverride: 'auto',
      remodelSeed: 0
    })
    expect(world.activeDispatches.length).toBeGreaterThan(0)

    const state = createPulseJourneyState()
    const arrivals: string[] = []
    let arrivedCallbacks = 0

    // Чуть меньше одного плеча: ни один пульс не должен завершиться.
    let partial = stepForSec(state, world, PULSE_LEG_SECONDS - 0.2)
    expect(partial).toHaveLength(0)

    // Полное «туда-обратно»: 2 секунды.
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

  it('routes delegation pulses queen→agent→queen and file pulses agent→cluster→agent', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      evaSourceConfigured: true,
      projectCount: 1,
      agentCount: 5,
      exitsOverride: 'auto',
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world)

    for (const dispatch of world.activeDispatches) {
      const agent = layout.primary.agents.find((a) => a.id === dispatch.agentId)
      expect(agent).toBeDefined()
      if (dispatch.cargo === 'file_access') {
        const cluster = layout.primary.clusters.find((cluster) =>
          cluster.modules.some((module) => module.id === dispatch.toNodeId)
        )
        expect(cluster).toBeDefined()
        expect(cluster!.anchorAgentId).toBe(dispatch.agentId)
      }
      // Линия королева→агент существует для каждого активного агента.
      expect(agent!.busy).toBe(true)
    }
  })
})
