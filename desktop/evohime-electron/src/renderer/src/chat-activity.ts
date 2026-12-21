import type { ConversationEventProjection } from '@shared/api'

export interface ChatActivity {
  readonly running: number
  readonly queued: number
  readonly completed: number
  readonly failed: number
  readonly latestResult: number
}

/** Derive status from durable conversation events, retaining the latest state per task. */
export function projectChatActivity(events: readonly ConversationEventProjection[]): ChatActivity {
  const tasks = new Map<string, string>()
  let latestResult = 0
  for (const event of [...events].sort((a, b) => a.sequence - b.sequence)) {
    if (!event.taskId) continue
    if (['task_queued', 'task_started', 'task_completed', 'task_failed', 'task_stopped'].includes(event.kind)) {
      tasks.set(event.taskId, event.kind)
    }
    if (['task_completed', 'task_failed', 'task_stopped'].includes(event.kind)) {
      latestResult = Math.max(latestResult, event.sequence)
    }
  }
  const states = [...tasks.values()]
  return {
    running: states.filter(state => state === 'task_started').length,
    queued: states.filter(state => state === 'task_queued').length,
    completed: states.filter(state => state === 'task_completed').length,
    failed: states.filter(state => state === 'task_failed').length,
    latestResult
  }
}
