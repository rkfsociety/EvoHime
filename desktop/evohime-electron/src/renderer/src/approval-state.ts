import type { CoreEvent } from '@shared/api'

function parsePayloadObject(rawPayload: string): Record<string, unknown> | null {
  try {
    const parsed = JSON.parse(rawPayload) as unknown
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null
    return parsed as Record<string, unknown>
  } catch {
    return null
  }
}

function readApprovalIdFromDecisionEvent(event: CoreEvent): string | null {
  if (
    event.eventType !== 'ledger.approval_decision'
    && event.eventType !== 'approval.decision'
    && event.eventType !== 'approval_decision'
  ) {
    return null
  }
  const parsed = parsePayloadObject(event.payload)
  if (!parsed) return null
  const body = parsed['body']
  if (body && typeof body === 'object' && !Array.isArray(body)) {
    const intentId = (body as Record<string, unknown>)['approval_intent_id']
    if (typeof intentId === 'string' && intentId.length > 0) return intentId
  }
  const direct = parsed['approval_id'] ?? parsed['approval_intent_id']
  return typeof direct === 'string' && direct.length > 0 ? direct : null
}

/**
 * Collects approval IDs already resolved either in the current UI session or
 * durably recorded by Core (`ledger.approval_decision`, `approval.decision`).
 */
export function collectResolvedApprovalIds(
  events: readonly CoreEvent[],
  extraResolvedIds: readonly string[] = []
): ReadonlySet<string> {
  const resolved = new Set<string>()
  for (const id of extraResolvedIds) {
    if (id.length > 0) resolved.add(id)
  }
  for (const event of events) {
    const id = readApprovalIdFromDecisionEvent(event)
    if (id !== null) resolved.add(id)
  }
  return resolved
}

/**
 * Collects task IDs whose interrupted run was permanently blocked during Core
 * startup recovery so stale approvals or typing indicators do not linger.
 */
export function collectRecoveryBlockedTaskIds(events: readonly CoreEvent[]): ReadonlySet<string> {
  const blocked = new Set<string>()
  for (const event of events) {
    if (!event.taskId) continue
    if (event.eventType === 'run.recovery.blocked') {
      blocked.add(event.taskId)
      continue
    }
    if (event.eventType === 'run.recovery.decision') {
      const parsed = parsePayloadObject(event.payload)
      if (parsed?.['decision'] === 'blocked') {
        blocked.add(event.taskId)
      }
    }
  }
  return blocked
}

/**
 * Sequence of the most recent Core (re)start marker in the journal.
 *
 * Core writes `ledger.recovery_decision` with decision `core_start` once per
 * process start, so a task whose newest journal event is below this marker
 * belonged to a previous session: its process is gone and the task can no
 * longer produce live signals. Zero means no marker was seen — the whole
 * buffer is then treated as the current session (fresh journal).
 */
export function collectSessionStartSequence(events: readonly CoreEvent[]): number {
  let marker = 0
  for (const event of events) {
    if (event.eventType !== 'ledger.recovery_decision') continue
    const parsed = parsePayloadObject(event.payload)
    const body = parsed?.['body']
    const decision = body !== null && typeof body === 'object' && !Array.isArray(body)
      ? (body as Record<string, unknown>)['decision']
      : parsed?.['decision']
    if (decision === 'core_start' && event.sequenceId > marker) marker = event.sequenceId
  }
  return marker
}

/**
 * True when the task has any journal event after the last Core restart marker,
 * i.e. it was alive in the current Core session. Without a marker every task
 * counts as current-session (see [`collectSessionStartSequence`]).
 */
export function taskSurvivesRestart(
  events: readonly CoreEvent[],
  taskId: string,
  sessionStartSequence: number
): boolean {
  if (sessionStartSequence === 0) return true
  return events.some((candidate) => candidate.taskId === taskId && candidate.sequenceId > sessionStartSequence)
}
