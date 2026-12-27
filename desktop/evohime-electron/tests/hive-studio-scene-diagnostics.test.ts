import { describe, expect, it } from 'vitest'
import { createStudioSceneProfile, projectStudioStationTarget, STUDIO_SCENE_PHASES, STUDIO_SCENE_SAMPLES, STUDIO_SCENE_WARMUP,
  type StudioSceneFrame, type StudioScenePhase, type StudioSceneProfileSummary } from '../src/renderer/src/components/hive/pulse-studio-diagnostics'

function sample(value: number, agents = 64): StudioSceneFrame {
  return { phases: Object.fromEntries(STUDIO_SCENE_PHASES.map(key => [key, value])) as Record<StudioScenePhase, number>,
    activity: { agents, dispatches: 64, journeys: 63 } }
}

describe('профиль кадров только синтетического Studio', () => {
  it('projects the real station role and existing bounded paint, not a new node', () => {
    const camera = { x: 10, y: -5, zoom: 2 }
    expect(projectStudioStationTarget({ id: 'real-agent-7', role: 'analyst', x: 25, y: 15 }, camera, 1000, 480))
      .toEqual({ kind: 'station', id: 'real-agent-7', role: 'analyst', radiusMeaning: 'station-paint-bound',
        x: 530, y: 280, radius: 48 })
  })
  it('исключает прогрев, считает ограниченный набор и прекращает измерение', () => {
    const results: StudioSceneProfileSummary[] = []
    const profile = createStudioSceneProfile(result => results.push(result))
    for (let frame = 0; frame < STUDIO_SCENE_WARMUP; frame++) profile.record(sample(999))
    for (let frame = 1; frame <= STUDIO_SCENE_SAMPLES; frame++) profile.record(sample(frame, frame === 1 ? 63 : 64))
    expect(profile.active()).toBe(false)
    expect(results).toHaveLength(1)
    expect(results[0]).toMatchObject({ status: 'ready', warmupFrames: 20, sampleCount: 120,
      phases: { routeBuild: { p50Ms: 60, p95Ms: 114, maxMs: 120 } },
      activity: { agents: { min: 63, max: 64 }, dispatches: { min: 64, max: 64 }, journeys: { min: 63, max: 63 } } })
    profile.record(sample(1000))
    expect(results).toHaveLength(1)
  })
  it('отдельно сообщает недостоверный кадр без выдуманной статистики', () => {
    const results: StudioSceneProfileSummary[] = []
    const profile = createStudioSceneProfile(result => results.push(result))
    profile.record(sample(NaN))
    expect(profile.active()).toBe(false)
    expect(results).toEqual([{ status: 'invalid', warmupFrames: 0, sampleCount: 0, reason: 'invalid_frame' }])
  })
})
