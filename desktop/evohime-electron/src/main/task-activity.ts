import type { CoreEvent } from '@shared/api'

const starts = new Set(['task.started', 'task.queued', 'task.running', 'approval.required'])
const ends = new Set(['task.completed', 'task.failed', 'task.cancelled', 'task.stopped', 'run.recovery.blocked'])

/** Tracks live task ownership across Core restarts without retaining completed role agents. */
export class CoreTaskActivity {
  private readonly active = new Set<string>()
  private scope: string | null = null

  get size(): number {
    return this.active.size
  }

  observe(event: CoreEvent): void {
    if (event.coreInstanceId || event.sessionEpoch) {
      const scope = `${event.coreInstanceId ?? ''}:${event.sessionEpoch ?? 0}`
      if (this.scope !== null && scope !== this.scope) this.active.clear()
      this.scope = scope
    }
    let decision: unknown
    if (event.eventType === 'ledger.recovery_decision' || event.eventType === 'run.recovery.decision') {
      try {
        const payload = JSON.parse(event.payload)
        decision = payload?.body?.decision ?? payload?.decision
      } catch {
        // Malformed recovery events cannot clear active work.
      }
    }
    if (event.eventType === 'ledger.recovery_decision' && decision === 'core_start') {
      this.active.clear()
      return
    }
    if (!event.taskId) return
    if (ends.has(event.eventType) || (event.eventType === 'run.recovery.decision' && decision === 'blocked')) {
      for (const id of this.active) {
        if (id === event.taskId || id.startsWith(`${event.taskId}:role-`)) this.active.delete(id)
      }
    } else if (starts.has(event.eventType)) {
      this.active.add(event.taskId)
    }
  }
}
