import { describe, expect, it } from 'vitest'
import type { CoreEvent } from '../src/shared/api'
import { executionDuration, executionStepsWithoutTranscriptDuplicates, projectExecution } from '../src/renderer/src/agent-execution'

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

  it('keeps one terminal transition across replayed sequence IDs and no duplicated transcript output', () => {
    const result = projectExecution([
      event(1, 'task.started', {}, 1000),
      event(2, 'tool.started', { tool_name: 'read' }, 2000),
      event(3, 'tool.output', { tool_name: 'read', output: 'contents' }, 3000),
      event(4, 'tool.started', { tool_name: 'grep' }, 4000),
      event(5, 'tool.output', { tool_name: 'grep', output: 'matches' }, 4500),
      event(6, 'task.completed', {}, 5000),
      event(7, 'task.completed', {}, 5500)
    ])
    expect(result.steps.filter(step => step.label === 'Задача завершена')).toHaveLength(1)
    expect(result.ended).toBe(5000)
    const visible = executionStepsWithoutTranscriptDuplicates(result.steps, ['read'])
    expect(visible.some(step => step.detail === 'contents')).toBe(false)
    expect(visible.some(step => step.detail === 'matches')).toBe(true)
    expect(visible.filter(step => step.kind === 'lifecycle')).toHaveLength(2)
  })

  it('deduplicates replayed starts during a live task without moving the elapsed anchor', () => {
    const result = projectExecution([
      event(1, 'task.started', {}, 1000),
      event(2, 'tool.started', { tool_name: 'read' }, 1500),
      event(3, 'task.started', {}, 2000)
    ])
    expect(result.state).toBe('running')
    expect(result.started).toBe(1000)
    expect(result.steps.filter(step => step.label === 'Начало задачи')).toHaveLength(1)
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
