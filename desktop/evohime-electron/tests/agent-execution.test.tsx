import { describe, expect, it } from 'vitest'
import type { CoreEvent } from '../src/shared/api'
import { executionDuration, projectExecution } from '../src/renderer/src/agent-execution'

function event(sequenceId: number, eventType: string, data: Record<string, unknown>, timestampMs?: number): CoreEvent {
  return {
    executionEvent: null, sequenceId, eventType, taskId: 'task',
    payload: JSON.stringify({ Event: { task_id: 'task', ...data } }),
    ...(timestampMs === undefined ? {} : { timestampMs })
  }
}

describe('execution projection', () => {
  it('uses observed timestamps, outputs and terminal state', () => {
    const start = event(1, 'task.started', {}, 1000)
    const result = projectExecution([
      event(4, 'task.failed', { error_code: 'failure' }, 9000),
      event(3, 'tool.output', { tool_name: 'read', output: 'contents' }, 5000),
      event(2, 'tool.started', { tool_name: 'read' }, 2000),
      start, start
    ])
    expect(result.state).toBe('failed')
    expect(result.steps).toHaveLength(3)
    expect(result.steps[1]?.detail).toBe('contents')
    expect(executionDuration(result.started, result.ended)).toBe('0:08')
  })

  it('does not invent duration or completion for missing events', () => {
    const result = projectExecution([event(1, 'tool.started', { tool_name: 'read' })])
    expect(result.state).toBe('running')
    expect(executionDuration(result.started, result.ended)).toBe('')
    expect(projectExecution([]).state).toBe('unknown')
  })

  it('shows permission requests as waiting', () => {
    expect(projectExecution([event(1, 'approval.required', { tool_name: 'read' })]).state).toBe('waiting')
  })
})
