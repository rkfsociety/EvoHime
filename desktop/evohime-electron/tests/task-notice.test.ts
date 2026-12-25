import { describe, expect, it } from 'vitest'

import type { CoreEvent } from '../src/shared/api'
import { notificationDelivery, TaskNoticeTracker } from '../src/main/task-notice'

function event(sequenceId: number, eventType: string, taskId = 'task-1', data: Record<string, unknown> = {}, sessionEpoch = 1): CoreEvent {
  return { sequenceId, eventType, taskId, coreInstanceId: 'core-a', sessionEpoch, payload: JSON.stringify(data), executionEvent: null }
}

describe('native task notices', () => {
  it('only considers live completion, failure and a new approval', () => {
    const tracker = new TaskNoticeTracker()
    expect(tracker.observe(event(1, 'task.started'), true)).toBeNull()
    expect(tracker.observe(event(2, 'agent.message.delta'), true)).toBeNull()
    expect(tracker.observe(event(3, 'tool.started'), true)).toBeNull()
    expect(tracker.observe(event(4, 'tool.output'), true)).toBeNull()
    expect(tracker.observe(event(5, 'approval.required', 'task-1', { ApprovalRequired: { approval_id: 'a-1' } }), true)).toBe('approval')
    expect(tracker.observe(event(6, 'task.completed'), true)).toBe('completed')
    expect(tracker.observe(event(7, 'task.failed', 'task-2'), true)).toBe('failed')
    expect(tracker.observe(event(8, 'task.stopped', 'task-3'), true)).toBeNull()
    expect(tracker.observe(event(9, 'task.completed', 'task-1:role-1'), true)).toBeNull()
    expect(tracker.observe(event(10, 'task.completed', 'task-4', { TaskCompleted: { terminal_status: 'partial' } }), true)).toBe('attention')
  })

  it('does not replay old outcomes or signal duplicates after reconnect', () => {
    const tracker = new TaskNoticeTracker()
    expect(tracker.observe(event(1, 'task.completed'), false)).toBeNull()
    expect(tracker.observe(event(1, 'task.completed'), true)).toBeNull()
    expect(tracker.observe(event(2, 'task.completed'), true)).toBeNull()
    expect(tracker.observe(event(3, 'approval.required', 'task-2', { approval_id: 'a-2' }), false)).toBeNull()
    expect(tracker.observe(event(4, 'approval.required', 'task-2', { approval_id: 'a-2' }), true)).toBeNull()
    expect(tracker.observe(event(5, 'approval.required', 'task-2', { approval_id: 'a-3' }), true)).toBe('approval')
    expect(tracker.observe(event(6, 'task.failed', 'task-2'), true)).toBe('failed')
    expect(tracker.observe(event(7, 'task.failed', 'task-2'), true)).toBeNull()
    expect(tracker.observe(event(8, 'task.started', 'task-2'), true)).toBeNull()
    expect(tracker.observe(event(9, 'task.completed', 'task-2'), true)).toBe('completed')
  })

  it('rejects malformed or unsequenced notices and accepts a new Core session', () => {
    const tracker = new TaskNoticeTracker()
    expect(tracker.observe(event(0, 'task.completed'), true)).toBeNull()
    expect(tracker.observe(event(1, 'approval.required'), true)).toBeNull()
    expect(tracker.observe(event(2, 'task.completed', ''), true)).toBeNull()
    expect(tracker.observe(event(3, 'task.completed'), true)).toBe('completed')
    expect(tracker.observe(event(1, 'task.completed', 'task-2', {}, 2), true)).toBe('completed')
  })

  it('uses only one audio path and preserves quiet native notices when disabled', () => {
    expect(notificationDelivery(false, true, true)).toBe('beep')
    expect(notificationDelivery(true, true, true)).toBe('toast')
    expect(notificationDelivery(true, true, false)).toBe('silent-toast')
    expect(notificationDelivery(true, false, true)).toBe('beep')
    expect(notificationDelivery(false, true, false)).toBeNull()
    expect(notificationDelivery(true, false, false)).toBeNull()
  })
})
