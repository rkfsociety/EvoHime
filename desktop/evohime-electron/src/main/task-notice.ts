import type { CoreEvent } from '@shared/api'

export type TaskNoticeKind = 'completed' | 'failed' | 'attention' | 'approval'
export type TaskNoticeDelivery = 'toast' | 'silent-toast' | 'beep' | null

/** Existing native notifications own the sound when the window is not shown. */
export function notificationDelivery(hidden: boolean, supported: boolean, enabled: boolean): TaskNoticeDelivery {
  if (hidden && supported) return enabled ? 'toast' : 'silent-toast'
  return enabled ? 'beep' : null
}

const MAX_SESSIONS = 16
const MAX_SEEN = 2048

function object(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null
}

function payload(event: CoreEvent, variant: string): Record<string, unknown> {
  if (event.payload.length > 1024 * 1024) return {}
  try {
    const raw = object(JSON.parse(event.payload))
    return object(raw?.[variant]) ?? raw ?? {}
  } catch {
    return {}
  }
}

/**
 * Only live terminal/approval events produce a notice. History is still
 * observed to suppress its duplicate delivery after reconnect. The native
 * delivery path is independent of renderer mounting and conversation polling.
 */
export class TaskNoticeTracker {
  private readonly highWater = new Map<string, number>()
  private readonly seen = new Set<string>()

  observe(event: CoreEvent, live: boolean): TaskNoticeKind | null {
    if (!Number.isSafeInteger(event.sequenceId) || event.sequenceId <= 0) return null
    const scope = JSON.stringify([event.coreInstanceId ?? '', event.sessionEpoch ?? 0])
    if (event.sequenceId <= (this.highWater.get(scope) ?? 0)) return null
    this.highWater.delete(scope)
    this.highWater.set(scope, event.sequenceId)
    if (this.highWater.size > MAX_SESSIONS) {
      const oldest = this.highWater.keys().next().value
      if (oldest !== undefined) this.highWater.delete(oldest)
    }
    // Hive role tools belong to a parent task, not independent user results.
    if (!event.taskId || event.taskId.length > 256 || event.taskId.includes(':role-')) return null
    const terminalKey = JSON.stringify(['terminal', scope, event.taskId])
    if (event.eventType === 'task.started') {
      // An actual new attempt may deliberately reuse a task ID.
      this.seen.delete(terminalKey)
      return null
    }
    let kind: TaskNoticeKind
    let key: string
    if (event.eventType === 'approval.required') {
      const id = payload(event, 'ApprovalRequired')['approval_id']
      if (typeof id !== 'string' || id.length === 0 || id.length > 256) return null
      kind = 'approval'
      key = JSON.stringify(['approval', id])
    } else if (event.eventType === 'task.completed') {
      const info = payload(event, 'TaskCompleted')
      const status = info['terminal_status'] ?? info['status']
      kind = status === 'partial' || status === 'budget_exhausted' ? 'attention' : 'completed'
      key = terminalKey
    } else if (event.eventType === 'task.failed') {
      kind = 'failed'
      key = terminalKey
    } else {
      return null
    }
    if (this.seen.has(key)) return null
    this.seen.add(key)
    if (this.seen.size > MAX_SEEN) {
      const oldest = this.seen.values().next().value
      if (oldest !== undefined) this.seen.delete(oldest)
    }
    return live ? kind : null
  }
}
