import { describe, expect, it } from 'vitest'

import { autoApplyIdleBlocker, coreEventCountsAsEvaActivity, isEvaIdleForAutoApply, repairAllowsAutoApply, rendererHasUnsafeWork, type AutoApplyIdleSnapshot } from '../src/shared/auto-apply-idle'

const quietSnapshot = (overrides: Partial<AutoApplyIdleSnapshot> = {}): AutoApplyIdleSnapshot => ({
  connected: true,
  activeTaskIds: [],
  rendererWorkBusy: false,
  windowFocused: false,
  repairPhase: 'idle',
  repairStatusKnown: true,
  hiveSnapshotHasNoActiveWork: true,
  hiveSnapshotObservedAtMs: 195_000,
  hiveSnapshotMaxAgeMs: 8_000,
  nowMs: 200_000,
  lastEvaActivityAtMs: 100_000,
  lastCoreEventAtMs: 100_000,
  lastVoiceCommandAtMs: 100_000,
  quietMs: 60_000,
  ...overrides
})

describe('Eva-local staged update idle gate', () => {
  it('does not reset Eva idle for repeated read-only Hive telemetry polling', () => {
    for (const eventType of ['hive_state.snapshot', 'hive.observation_status', 'hive_project.detail']) {
      expect(coreEventCountsAsEvaActivity(eventType)).toBe(false)
    }
    expect(coreEventCountsAsEvaActivity('task.running')).toBe(true)
    expect(coreEventCountsAsEvaActivity('approval.required')).toBe(true)
  })

  it('allows Eva idle while another application keeps the PC active', () => {
    expect(isEvaIdleForAutoApply(quietSnapshot())).toBe(true)
  })

  it.each([
    ['the window is focused', { windowFocused: true }],
    ['the renderer reports composer work', { rendererWorkBusy: true }],
    ['the renderer state is unknown', { rendererWorkBusy: null }],
    ['Eva activity is too recent', { lastEvaActivityAtMs: 150_001 }],
    ['Core activity is too recent', { lastCoreEventAtMs: 150_001 }],
    ['voice activity is too recent', { lastVoiceCommandAtMs: 150_001 }],
    ['Hive is active in the fresh daemon snapshot', { hiveSnapshotHasNoActiveWork: false }],
    ['Hive state is unavailable', { hiveSnapshotHasNoActiveWork: null, hiveSnapshotObservedAtMs: null }],
    ['Hive state is stale', { hiveSnapshotObservedAtMs: 190_000 }],
    ['repair state is unknown', { repairStatusKnown: false }]
  ])('blocks when %s', (_label, overrides) => {
    expect(isEvaIdleForAutoApply(quietSnapshot(overrides))).toBe(false)
  })

  it('reports only a stable admission reason and never task or draft content', () => {
    const cases: Array<[Partial<AutoApplyIdleSnapshot>, string]> = [
      [{ connected: false }, 'core_state_unknown'],
      [{ activeTaskIds: ['PRIVATE-TASK'] }, 'core_active_tasks'],
      [{ rendererWorkBusy: null }, 'renderer_state_unknown'],
      [{ rendererWorkBusy: true }, 'renderer_busy'],
      [{ windowFocused: true }, 'window_focused_or_unknown'],
      [{ repairStatusKnown: false }, 'repair_state_not_safe'],
      [{ hiveSnapshotHasNoActiveWork: false }, 'hive_state_not_idle'],
      [{ hiveSnapshotObservedAtMs: 190_000 }, 'hive_state_stale'],
      [{ lastEvaActivityAtMs: 150_001 }, 'eva_recent_activity'],
      [{ lastCoreEventAtMs: 150_001 }, 'core_recent_activity'],
      [{ lastVoiceCommandAtMs: 150_001 }, 'voice_recent_activity']
    ]
    for (const [overrides, expected] of cases) {
      const snapshot = quietSnapshot(overrides)
      expect(autoApplyIdleBlocker(snapshot)).toBe(expected)
      expect(isEvaIdleForAutoApply(snapshot)).toBe(false)
    }
    expect(autoApplyIdleBlocker(quietSnapshot())).toBeNull()
    expect(isEvaIdleForAutoApply(quietSnapshot())).toBe(true)
  })

  it('blocks if Core task status is disconnected or unknown', () => {
    expect(isEvaIdleForAutoApply(quietSnapshot({ connected: false }))).toBe(false)
    expect(isEvaIdleForAutoApply(quietSnapshot({ activeTaskIds: null }))).toBe(false)
    expect(isEvaIdleForAutoApply(quietSnapshot({ activeTaskIds: undefined }))).toBe(false)
  })

  it('blocks active repair work and unknown phases', () => {
    for (const repairPhase of ['preparing', 'diagnosing', 'ready_to_commit', 'committing', 'ready_to_push', 'pushing', 'waiting_ci', 'unknown']) {
      expect(isEvaIdleForAutoApply(quietSnapshot({ repairPhase }))).toBe(false)
    }
  })

  it('allows historical repair failure or ready-to-update only when the phase is known', () => {
    expect(repairAllowsAutoApply(true, 'failed')).toBe(true)
    expect(repairAllowsAutoApply(true, 'ready_to_update')).toBe(true)
    expect(repairAllowsAutoApply(false, 'failed')).toBe(false)
    expect(isEvaIdleForAutoApply(quietSnapshot({ repairPhase: 'failed' }))).toBe(true)
    expect(isEvaIdleForAutoApply(quietSnapshot({ repairPhase: 'ready_to_update' }))).toBe(true)
  })

  it('becomes safe only after activity quiets and fresh Core/repair/Hive states confirm idle', () => {
    expect(isEvaIdleForAutoApply(quietSnapshot({ rendererWorkBusy: true }))).toBe(false)
    expect(isEvaIdleForAutoApply(quietSnapshot())).toBe(true)
  })
})

describe('renderer app-local busy state', () => {
  const passive = {
    passivePanelOpen: false,
    composerSafe: null,
    hiddenDraftBusy: false,
    hiveComposerBusy: false,
    pendingApprovals: 0,
    settingsOpen: false,
    reportRequestOpen: false
  } as const

  it.each(['operations', 'scheduled', 'listening', 'hive'] as const)('does not block on a passive %s view or open panel', (view) => {
    expect(rendererHasUnsafeWork({ ...passive, view, passivePanelOpen: true })).toBe(false)
  })

  it('keeps a hidden draft busy independently of the current view', () => {
    expect(rendererHasUnsafeWork({ ...passive, view: 'operations', hiddenDraftBusy: true })).toBe(true)
  })

  it('blocks on reload or a view that has not reported its composer state yet', () => {
    expect(rendererHasUnsafeWork({ ...passive, view: 'chat', composerSafe: null })).toBe(true)
    expect(isEvaIdleForAutoApply(quietSnapshot({ rendererWorkBusy: null }))).toBe(false)
  })

  it('blocks on an actual pending approval while allowing historical Hive attention', () => {
    expect(rendererHasUnsafeWork({ ...passive, view: 'operations', pendingApprovals: 1 })).toBe(true)
    expect(rendererHasUnsafeWork({ ...passive, view: 'operations', pendingApprovals: null })).toBe(true)
    expect(isEvaIdleForAutoApply(quietSnapshot({
      rendererWorkBusy: rendererHasUnsafeWork({ ...passive, view: 'hive', pendingApprovals: 1 })
    }))).toBe(false)
  })
})
