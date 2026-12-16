import { describe, expect, it } from 'vitest'
import { CoreTaskActivity } from '../src/main/task-activity'

describe('Core task activity for updates', () => {
  it('releases descendants when their parent ends but preserves unrelated tasks', () => {
    const state = new CoreTaskActivity()
    for (const taskId of ['root', 'root:role-a', 'root:role-a:role-b', 'other']) {
      state.observe({ taskId, eventType: 'task.started', sequenceId: 1, payload: '{}', executionEvent: null, conversationEventLog: null })
    }
    state.observe({ taskId: 'root', eventType: 'task.failed', sequenceId: 2, payload: '{}', executionEvent: null, conversationEventLog: null })
    expect(state.size).toBe(1)
    state.observe({ taskId: 'other', eventType: 'task.stopped', sequenceId: 3, payload: '{}', executionEvent: null, conversationEventLog: null })
    expect(state.size).toBe(0)
  })

  it('clears stale tasks on restart and keeps new approvals', () => {
    const state = new CoreTaskActivity()
    const base = { taskId: 'old', sequenceId: 1, payload: '{}', coreInstanceId: 'first', sessionEpoch: 1, executionEvent: null, conversationEventLog: null }
    state.observe({ ...base, eventType: 'task.started' })
    state.observe({ ...base, taskId: '', eventType: 'ledger.recovery_decision', payload: '{"body":{"decision":"core_start"}}' })
    expect(state.size).toBe(0)
    state.observe({ ...base, eventType: 'task.started' })
    state.observe({ ...base, coreInstanceId: 'second', sessionEpoch: 2, taskId: 'new', eventType: 'approval.required' })
    expect(state.size).toBe(1)
    state.observe({ ...base, coreInstanceId: 'second', sessionEpoch: 2, taskId: 'new', eventType: 'run.recovery.blocked' })
    expect(state.size).toBe(0)
  })
})
