export interface AutoApplyIdleSnapshot {
  readonly connected: boolean
  /** `null`/missing is an unknown Core/Hive/task projection and blocks apply. */
  readonly activeTaskIds: readonly string[] | null | undefined
  readonly rendererWorkBusy: boolean | null
  readonly windowFocused: boolean | null
  readonly repairPhase: string | null
  readonly repairStatusKnown: boolean
  readonly hiveSnapshotHasNoActiveWork: boolean | null
  readonly hiveSnapshotObservedAtMs: number | null
  readonly hiveSnapshotMaxAgeMs: number
  readonly nowMs: number
  readonly lastEvaActivityAtMs: number
  readonly lastCoreEventAtMs: number
  readonly lastVoiceCommandAtMs: number
  readonly quietMs: number
}

const SAFE_REPAIR_PHASES = new Set(['idle', 'available', 'ready_to_update', 'failed', 'cancelled'])
const READ_ONLY_CORE_EVENTS = new Set(['hive_state.snapshot', 'hive.observation_status', 'hive_project.detail'])

/** Read-only Hive projections refresh UI state but do not count as user work. */
export function coreEventCountsAsEvaActivity(eventType: string): boolean {
  return !READ_ONLY_CORE_EVENTS.has(eventType)
}

/** Terminal repair history and a ready update do not mean delivery is still in flight. */
export function repairAllowsAutoApply(known: boolean, phase: string | null): boolean {
  return known && phase !== null && SAFE_REPAIR_PHASES.has(phase)
}

export interface RendererWorkSnapshot {
  readonly view: 'chat' | 'hive' | 'operations' | 'scheduled' | 'listening'
  readonly passivePanelOpen: boolean
  readonly composerSafe: boolean | null
  readonly hiddenDraftBusy: boolean
  readonly hiveComposerBusy: boolean | null
  readonly pendingApprovals: number | null
  readonly settingsOpen: boolean
  readonly reportRequestOpen: boolean
}

/** Passive navigation/panels do not count as work; unresolved renderer state does. */
export function rendererHasUnsafeWork(snapshot: RendererWorkSnapshot): boolean {
  if (snapshot.hiddenDraftBusy || snapshot.hiveComposerBusy === true) return true
  if (snapshot.view === 'chat' && snapshot.composerSafe !== true) return true
  if (snapshot.view === 'hive' && snapshot.hiveComposerBusy === null) return true
  if (snapshot.pendingApprovals === null || !Number.isSafeInteger(snapshot.pendingApprovals) || snapshot.pendingApprovals < 0) return true
  return snapshot.pendingApprovals > 0 || snapshot.settingsOpen || snapshot.reportRequestOpen
}

/** Returns true only when Eva's own UI and authoritative Core state are idle. */
export function isEvaIdleForAutoApply(snapshot: AutoApplyIdleSnapshot): boolean {
  if (!snapshot.connected || !Array.isArray(snapshot.activeTaskIds) || snapshot.activeTaskIds.length > 0) return false
  if (snapshot.rendererWorkBusy !== false || snapshot.windowFocused !== false) return false
  if (!repairAllowsAutoApply(snapshot.repairStatusKnown, snapshot.repairPhase)) return false
  if (snapshot.hiveSnapshotHasNoActiveWork !== true || snapshot.hiveSnapshotObservedAtMs === null) return false
  if (snapshot.nowMs < snapshot.hiveSnapshotObservedAtMs || snapshot.nowMs - snapshot.hiveSnapshotObservedAtMs > snapshot.hiveSnapshotMaxAgeMs) return false
  if (snapshot.nowMs - snapshot.lastEvaActivityAtMs < snapshot.quietMs) return false
  if (snapshot.lastCoreEventAtMs > 0 && snapshot.nowMs - snapshot.lastCoreEventAtMs < snapshot.quietMs) return false
  if (snapshot.lastVoiceCommandAtMs > 0 && snapshot.nowMs - snapshot.lastVoiceCommandAtMs < snapshot.quietMs) return false
  return true
}
