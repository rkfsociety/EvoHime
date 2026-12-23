import type { CoreEvent } from '@shared/api'

export interface ExecutionStep {
  readonly id: number
  readonly kind: 'lifecycle' | 'tool' | 'approval'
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
  let activeStartSeen = false
  for (const event of [...events].sort((a, b) => a.sequenceId - b.sequenceId)) {
    if (seen.has(event.sequenceId)) continue
    seen.add(event.sequenceId)
    const data = fields(event)
    const time = typeof event.timestampMs === 'number' && Number.isFinite(event.timestampMs) ? event.timestampMs : undefined
    if (event.eventType === 'task.started') {
      // The durable and live streams can replay the same start event with
      // distinct sequence IDs. Keep the first start for the active attempt.
      if (activeStartSeen && (state === 'running' || state === 'waiting')) {
        if (started === undefined) started = time
        continue
      }
      activeStartSeen = true
      started = time
      state = 'running'
      steps.push({ id: event.sequenceId, kind: 'lifecycle', label: 'Начало задачи', detail: '', started: time, ended: time })
    } else if (event.eventType === 'tool.started') {
      state = 'running'
      steps.push({ id: event.sequenceId, kind: 'tool', label: stringField(data, 'tool_name') || 'Инструмент', detail: '', pending: true, started: time, ended: undefined })
    } else if (event.eventType === 'tool.output') {
      if (state === 'waiting') state = 'running'
      const tool = stringField(data, 'tool_name') || 'Инструмент'
      const index = steps.findLastIndex(step => step.label === tool && step.pending === true && step.id !== event.sequenceId)
      if (index >= 0) {
        const step = steps[index]
        if (step) steps[index] = { ...step, pending: false, detail: stringField(data, 'output'), ended: time }
      } else {
        steps.push({ id: event.sequenceId, kind: 'tool', label: tool, detail: stringField(data, 'output'), started: undefined, ended: time })
      }
    } else if (event.eventType === 'approval.required') {
      state = 'waiting'
      steps.push({ id: event.sequenceId, kind: 'approval', label: 'Запрос разрешения', detail: stringField(data, 'tool_name'), started: time, ended: time })
    } else if (event.eventType === 'agent.message.delta' && state === 'unknown') {
      state = 'running'
    } else if (event.eventType === 'task.completed' || event.eventType === 'task.failed' || event.eventType === 'task.stopped') {
      const outcome = event.eventType === 'task.completed' ? 'completed' : event.eventType === 'task.failed' ? 'failed' : 'stopped'
      // The durable and live streams can replay the same terminal transition
      // under different sequence IDs. Do not list it twice or inflate elapsed time.
      if (state === outcome && steps.at(-1)?.kind === 'lifecycle') continue
      state = outcome
      activeStartSeen = false
      ended = time
      const label = state === 'completed' ? 'Задача завершена' : state === 'failed' ? 'Ошибка задачи' : 'Задача остановлена'
      steps.push({ id: event.sequenceId, kind: 'lifecycle', label, detail: state === 'failed' ? stringField(data, 'error_code') : '', started: time, ended: time })
    }
  }
  return { state, started, ended, steps }
}

export function executionDuration(start: number | undefined, end: number | undefined): string {
  if (start === undefined || end === undefined || end < start) return ''
  const seconds = Math.floor((end - start) / 1000)
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`
}

/** Tool details already present in the chronological transcript need no second copy. */
export function executionStepsWithoutTranscriptDuplicates(steps: readonly ExecutionStep[], transcriptTools: readonly string[]): readonly ExecutionStep[] {
  const remaining = new Map<string, number>()
  for (const name of transcriptTools) remaining.set(name, (remaining.get(name) ?? 0) + 1)
  return steps.filter(step => {
    if (step.kind !== 'tool') return true
    const count = remaining.get(step.label) ?? 0
    if (count === 0) return true
    remaining.set(step.label, count - 1)
    return false
  })
}
