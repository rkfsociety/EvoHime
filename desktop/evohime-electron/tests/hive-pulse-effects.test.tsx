import { describe, expect, it } from 'vitest'

import { activityFor, heatOpacity, moduleTouches, pulseColor, HIVE_PULSE_COLORS } from '../src/renderer/src/components/hive/pulse-effects'
import { buildPulseLayout, PULSE_AGENT_RING_RADIUS } from '../src/renderer/src/components/hive/pulse-layout'
import { buildHoneycombStudioWorld, STUDIO_STEPS } from '../src/renderer/src/hive-studio-simulation'

const base = {
  stage: 'pipeline', paused: false, primaryProjectConfigured: true,
  projectCount: 1, agentCount: 1, remodelSeed: 0
} as const

describe('индикация активности Улья', () => {
  it('не приписывает размышление агенту с общим признаком работы', () => {
    expect(activityFor('executing', true)).toBe('work')
    expect(activityFor('thinking', true)).toBe('think')
    expect(activityFor('validating report', true)).toBe('verify')
    expect(activityFor('waiting for approval', true)).toBe('wait')
    expect(activityFor('completed', false)).toBe('done')
    expect(activityFor('failed', false)).toBe('error')
    expect(activityFor('', false)).toBe('idle')
  })

  it('подсвечивает модули 16 файловых обращений с различием чтения и записи', () => {
    const world = buildHoneycombStudioWorld({ ...base, agentCount: 16, scenario: 'files' })
    const targets = moduleTouches(buildPulseLayout(world).primary, world.activeDispatches)
    expect(targets.size).toBe(16)
    for (const item of world.activeDispatches) {
      expect(targets.get(item.id)).toBe(item.toNodeId)
      expect(activityFor('executing', true, item)).toBe(item.accessKind)
      expect(activityFor('failed', true, item)).toBe('error')
    }
    expect(new Set(world.activeDispatches.map((item) => pulseColor(item, ''))).size).toBe(2)
    expect(new Set(world.activeDispatches.map((item) => pulseColor(item, ''))))
      .toEqual(new Set([HIVE_PULSE_COLORS.read, HIVE_PULSE_COLORS.write]))
    expect(heatOpacity(0)).toBe(1)
    expect(heatOpacity(6000)).toBe(0.25)
    expect(heatOpacity(12001)).toBe(0)
  })

  it('оставляет зазор между большими кластерами и кольцом агентов', () => {
    const world = buildHoneycombStudioWorld({ ...base, scenario: 'large', agentCount: 5 })
    const city = buildPulseLayout(world, true, true).primary
    expect(city.city.modules).toHaveLength(240)
    for (const cluster of city.clusters) {
      expect(Math.hypot(cluster.x, cluster.y) - cluster.radius).toBeGreaterThan(PULSE_AGENT_RING_RADIUS + 49)
    }
  })

  it('в полном цикле посылает только поручение, чтение, запись и отчёт', () => {
    const transfers = STUDIO_STEPS.cycle.flatMap((_, step) =>
      buildHoneycombStudioWorld({ ...base, scenario: 'cycle', step }).activeDispatches)
    expect(transfers.map((item) => item.accessKind ?? item.pulseKind)).toEqual(['task', 'read', 'write', 'report'])
    expect(new Set(transfers.map((item) => item.id)).size).toBe(4)
    expect(pulseColor(transfers.find((item) => item.pulseKind === 'report'), '#000000')).toBe(HIVE_PULSE_COLORS.report)
  })
})
