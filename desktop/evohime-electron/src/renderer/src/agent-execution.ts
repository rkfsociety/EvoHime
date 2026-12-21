import type { CoreEvent } from '@shared/api'

export interface ExecutionStep {
  readonly id: number
  readonly label: string
  readonly detail: string
  readonly pending?: boolean
  readonly started: number | undefined
  readonly ended: number | undefined
}

export interface ExecutionDetails {
  readonly state: 'running' | 'waiting' | 'completed' | 'failed' | 'stopped' | 'unknown'
  readonly started: number | undefined
  readonly ended: number | undefined
  readonly steps: readonly ExecutionStep[]
}

function fields(event: CoreEvent): Record<string, unknown> {
  try {
    const value: unknown = JSON.parse(event.payload)
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
    const record = value as Record<string, unknown>
    if ('task_id' in record) return record
    const inner = Object.values(record)[0]
    return inner && typeof inner === 'object' && !Array.isArray(inner) ? inner as Record<string, unknown> : record
  } catch {
    return {}
  }
}

function stringField(record: Record<string, unknown>, key: string): string {
  return typeof record[key] === 'string' ? (record[key] as string).slice(0, 8192) : ''
}

/** Project only observed events. Missing timestamps and results remain unknown. */
export function projectExecution(events: readonly CoreEvent[]): ExecutionDetails {
  let state: ExecutionDetails['state'] = 'unknown'
  let started: number | undefined
  let ended: number | undefined
  const steps: ExecutionStep[] = []
  const seen = new Set<number>()
  for (const event of [...events].sort((a, b) => a.sequenceId - b.sequenceId)) {
    if (seen.has(event.sequenceId)) continue
    seen.add(event.sequenceId)
    const data = fields(event)
    const time = typeof event.timestampMs === 'number' && Number.isFinite(event.timestampMs) ? event.timestampMs : undefined
    if (event.eventType === 'task.started') {
      started = time
      state = 'running'
      steps.push({ id: event.sequenceId, label: 'Начало задачи', detail: '', started: time, ended: time })
    } else if (event.eventType === 'tool.started') {
      state = 'running'
      steps.push({ id: event.sequenceId, label: stringField(data, 'tool_name') || 'Инструмент', detail: '', pending: true, started: time, ended: undefined })
    } else if (event.eventType === 'tool.output') {
      if (state === 'waiting') state = 'running'
      const tool = stringField(data, 'tool_name') || 'Инструмент'
      const index = steps.findLastIndex(step => step.label === tool && step.pending === true && step.id !== event.sequenceId)
      if (index >= 0) {
        const step = steps[index]
        if (step) steps[index] = { ...step, pending: false, detail: stringField(data, 'output'), ended: time }
      } else {
        steps.push({ id: event.sequenceId, label: tool, detail: stringField(data, 'output'), started: undefined, ended: time })
      }
    } else if (event.eventType === 'approval.required') {
      state = 'waiting'
      steps.push({ id: event.sequenceId, label: 'Запрос разрешения', detail: stringField(data, 'tool_name'), started: time, ended: time })
    } else if (event.eventType === 'agent.message.delta' && state === 'unknown') {
      state = 'running'
    } else if (event.eventType === 'task.completed' || event.eventType === 'task.failed' || event.eventType === 'task.stopped') {
      state = event.eventType === 'task.completed' ? 'completed' : event.eventType === 'task.failed' ? 'failed' : 'stopped'
      ended = time
      const label = state === 'completed' ? 'Задача завершена' : state === 'failed' ? 'Ошибка задачи' : 'Задача остановлена'
      steps.push({ id: event.sequenceId, label, detail: stringField(data, 'error_code') || stringField(data, 'final_message'), started: time, ended: time })
    }
  }
  return { state, started, ended, steps }
}

export function executionDuration(start: number | undefined, end: number | undefined): string {
  if (start === undefined || end === undefined || end < start) return ''
  const seconds = Math.floor((end - start) / 1000)
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`
}
