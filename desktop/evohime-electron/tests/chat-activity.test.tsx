import { describe, expect, it } from 'vitest'
import type { ConversationEventProjection } from '../src/shared/api'
import { projectChatActivity } from '../src/renderer/src/chat-activity'

function event(sequence: number, taskId: string, kind: string): ConversationEventProjection {
  return {
    schemaVersion: 1, conversationId: 'chat', eventId: String(sequence), sequence,
    timestampMs: sequence, kind, category: 'task', payload: {}, correlationId: '',
    causationId: '', taskId, runId: '', turnId: '', clientMessageId: '',
    persistenceClass: 'durable', sensitivity: 'internal'
  }
}

describe('chat activity', () => {
  it('uses the latest observed state of each task', () => {
    expect(projectChatActivity([
      event(4, 'a', 'task_completed'), event(1, 'a', 'task_started'),
      event(3, 'b', 'task_started'), event(2, 'c', 'task_failed')
    ])).toEqual({ running: 1, queued: 0, completed: 1, failed: 1, latestResult: 4 })
  })

  it('does not infer work from message events', () => {
    expect(projectChatActivity([event(1, 'a', 'assistant_message_delta')]).running).toBe(0)
  })
})
