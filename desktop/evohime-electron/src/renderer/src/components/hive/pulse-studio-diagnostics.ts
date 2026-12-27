/** Диагностика только по явной опции синтетического Hive Studio.
 * Измеряется синхронное время JS/Canvas API, не GPU и не интервал rAF.
 */
export const STUDIO_SCENE_PHASES = ['layoutPose', 'routeBuild', 'journeyStep', 'backdropAndGuides',
  'shipPlacement', 'scenePaint', 'labelPaint', 'total'] as const
export type StudioScenePhase = typeof STUDIO_SCENE_PHASES[number]
export const STUDIO_SCENE_WARMUP = 20
export const STUDIO_SCENE_SAMPLES = 120
export interface StudioSceneFrame {
  readonly phases: Readonly<Record<StudioScenePhase, number>>
  readonly activity: { readonly agents: number; readonly dispatches: number; readonly journeys: number }
}
export interface StudioSceneProfile {
  readonly active: () => boolean
  readonly record: (frame: StudioSceneFrame) => void
}
interface StudioSceneTargetGeometry {
  readonly id: string
  readonly x: number
  readonly y: number
  readonly radius: number
}
export interface StudioStationTarget extends StudioSceneTargetGeometry {
  readonly kind: 'station'
  readonly role: string
  // The hull fits inside the existing 24 world-unit paint envelope, not a
  // physical radius, hit-test radius, or the larger activity halo.
  readonly radiusMeaning: 'station-paint-bound'
}
export interface StudioSceneTargets {
  readonly width: number
  readonly height: number
  readonly zoom: number
  readonly targets: readonly (StudioStationTarget | (StudioSceneTargetGeometry & { readonly kind: 'queen' | 'cluster' }))[]
}

/** Project one actual station's existing paint bound. Called only by opt-in Studio capture. */
export function projectStudioStationTarget(agent: { readonly id: string; readonly role: string; readonly x: number; readonly y: number },
  camera: { readonly x: number; readonly y: number; readonly zoom: number }, width: number, height: number): StudioStationTarget {
  return { kind: 'station', id: agent.id, role: agent.role, radiusMeaning: 'station-paint-bound',
    x: width / 2 + (agent.x - camera.x) * camera.zoom,
    y: height / 2 + (agent.y - camera.y) * camera.zoom,
    radius: 24 * camera.zoom }
}
interface PhaseSummary { readonly p50Ms: number; readonly p95Ms: number; readonly maxMs: number }
interface CountRange { readonly min: number; readonly max: number }
export type StudioSceneProfileSummary = {
  readonly status: 'ready'
  readonly warmupFrames: number
  readonly sampleCount: number
  readonly phases: Readonly<Record<StudioScenePhase, PhaseSummary>>
  readonly activity: Readonly<Record<keyof StudioSceneFrame['activity'], CountRange>>
} | {
  readonly status: 'invalid'
  readonly warmupFrames: number
  readonly sampleCount: number
  readonly reason: string
}
function summary(values: number[]): PhaseSummary {
  values.sort((a, b) => a - b)
  const percentile = (fraction: number): number => values[Math.max(0, Math.ceil(values.length * fraction) - 1)]!
  return { p50Ms: percentile(.5), p95Ms: percentile(.95), maxMs: values[values.length - 1]! }
}
function range(values: number[]): CountRange { return { min: Math.min(...values), max: Math.max(...values) } }

/** Один конечный замер; по завершении даже performance.now() в сцене больше не вызывается. */
export function createStudioSceneProfile(onComplete: (result: StudioSceneProfileSummary) => void): StudioSceneProfile {
  const samples: StudioSceneFrame[] = []
  let warmup = 0, finished = false
  return {
    active: () => !finished,
    record(frame) {
      if (finished) return
      if (STUDIO_SCENE_PHASES.some(key => !Number.isFinite(frame.phases[key]) || frame.phases[key] < 0) ||
          Object.values(frame.activity).some(value => !Number.isSafeInteger(value) || value < 0)) {
        finished = true
        onComplete({ status: 'invalid', warmupFrames: warmup, sampleCount: samples.length, reason: 'invalid_frame' })
        return
      }
      if (warmup < STUDIO_SCENE_WARMUP) { warmup++; return }
      samples.push(frame)
      if (samples.length < STUDIO_SCENE_SAMPLES) return
      finished = true
      const phases = Object.fromEntries(STUDIO_SCENE_PHASES.map(key =>
        [key, summary(samples.map(sample => sample.phases[key]))])) as Record<StudioScenePhase, PhaseSummary>
      const activity = {
        agents: range(samples.map(sample => sample.activity.agents)),
        dispatches: range(samples.map(sample => sample.activity.dispatches)),
        journeys: range(samples.map(sample => sample.activity.journeys))
      }
      onComplete({ status: 'ready', warmupFrames: warmup, sampleCount: samples.length, phases, activity })
      samples.length = 0
    }
  }
}
