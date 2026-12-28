import type { CoreEvent } from '@shared/api'
import { failureReasonText } from './recovery-state'

/**
 * Turns the raw Core event stream into what a person actually wants to read.
 *
 * One line per event is noise. An answer arrives as many deltas, and a burst
 * of tool calls is one stretch of work, not a dozen entries — so deltas merge
 * into a single message and consecutive tool calls collapse into one activity
 * line. Reasoning messages remain in place between those activity groups.
 */

const MAX_TEXT_CHARS = 8_192
/** Bookkeeping the user has no use for: the prompt is already on screen. */
const SILENT_EVENTS = new Set(['task.started', 'model.context', 'storage.progress'])

export interface ToolCall {
  readonly tool: string
  readonly output: string | null
  /** True until the matching output arrives. */
  readonly running: boolean
}

export type TranscriptEntry =
  | {
      readonly kind: 'agent'
      readonly id: string
      readonly text: string
    }
  | { readonly kind: 'approval'; readonly id: string; readonly summary: string; readonly toolName: string }
  | {
      readonly kind: 'activity'
      readonly id: string
      readonly calls: readonly ToolCall[]
      /** True while the last call of the stretch has no output yet. */
      readonly running: boolean
    }
  | {
      readonly kind: 'result'
      readonly id: string
      readonly text: string
      readonly failed: boolean
      readonly terminalStatus?: 'success' | 'partial' | 'budget_exhausted' | 'waiting_for_ci'
      /** A legacy streamed answer was already visible before terminal delivery. */
      readonly alreadyStreamed?: boolean
    }
  | { readonly kind: 'stopped'; readonly id: string }

export interface Approval {
  readonly approvalId: string
  readonly toolName: string
  readonly permission: string
  readonly scope: string
  readonly preview: ApprovalPreview
}

export interface ApprovalPreview {
  readonly kind: string
  readonly summary: string
  readonly command: string | null
  readonly cwd: string | null
  readonly path: string | null
  readonly details: string | null
  readonly truncated: boolean
}

export interface Transcript {
  readonly entries: readonly TranscriptEntry[]
  readonly approval: Approval | null
  /** True once the task reached a terminal event. */
  readonly finished: boolean
}

/** `events` is newest-first, the way the shell keeps them. */
export function buildTranscript(events: readonly CoreEvent[]): Transcript {
  const entries: TranscriptEntry[] = []
  const failedTasks = new Set<string>()
  const pendingResults = new Map<string, string>()
  const completedResults = new Map<string, string>()
  let approval: Approval | null = null
  let finished = false

  // `events` is already newest-first. Walk it backwards instead of cloning
  // and reversing the whole stream on every render while a task is running.
  for (let eventIndex = events.length - 1; eventIndex >= 0; eventIndex -= 1) {
    const event = events[eventIndex]
    if (event === undefined) continue
    if (SILENT_EVENTS.has(event.eventType)) continue
    const payload = unwrap(event.payload)
    const id = String(event.sequenceId)

    switch (event.eventType) {
      case 'agent.message.delta': {
        const text = stripHistoricalToolEcho(text_(payload, 'content'))
        if (text.length === 0) break
        // Deltas are fragments of one message, not separate messages.
        const last = entries.at(-1)
        // Codex CLI reports completed commentary/final messages as whole
        // paragraphs. Do not merge those with the preceding paragraph: doing
        // so made the first visible progress message appear to be replaced.
        if (last?.kind === 'agent' && text.length <= 256) {
          entries[entries.length - 1] = { ...last, text: clamp(last.text + text) }
        } else {
          entries.push({ kind: 'agent', id, text: clamp(text) })
        }
        break
      }

      case 'tool.started': {
        const tool = text_(payload, 'tool_name') || 'инструмент'
        if (tool === 'codex.execute') break
        const call: ToolCall = { tool, output: null, running: true }
        const last = entries.at(-1)
        // Consecutive calls belong to the same stretch of work.
        if (last?.kind === 'activity') {
          entries[entries.length - 1] = { ...last, calls: [...last.calls, call], running: true }
        } else {
          entries.push({ kind: 'activity', id, calls: [call], running: true })
        }
        break
      }

      case 'tool.output': {
        const tool = text_(payload, 'tool_name') || 'инструмент'
        // The raw JSONL stream is retained in Trace. The chat receives the
        // projected bash events emitted for each Codex command.
        if (tool === 'codex.execute') break
        const output = clamp(text_(payload, 'output'))
        const index = findLastIndex(entries, (entry) => entry.kind === 'activity')
        const group = index >= 0 ? (entries[index] as Extract<TranscriptEntry, { kind: 'activity' }>) : null
        if (!group) {
          entries.push({
            kind: 'activity',
            id,
            calls: [{ tool, output, running: false }],
            running: false
          })
          break
        }
        const callIndex = findLastCall(group.calls, tool)
        const streaming = tool === 'codex.execute'
        const calls =
          callIndex >= 0
            ? group.calls.map((call, position) =>
                position === callIndex
                  ? {
                      ...call,
                      output: streaming ? clamp(`${call.output ?? ''}${output}`) : output,
                      running: streaming ? true : false
                    }
                  : call
              )
            : [...group.calls, { tool, output, running: streaming }]
        entries[index] = { ...group, calls, running: calls.some((call) => call.running) }
        break
      }

      case 'approval.required': {
        const approvalId = text_(payload, 'approval_id')
        if (approvalId.length > 0) {
          const preview = preview_(payload)
          entries.push({
            kind: 'approval',
            id: approvalId,
            summary: preview.summary || 'Ева запросила подтверждение действия.',
            toolName: text_(payload, 'tool_name') || 'операция Core'
          })
          approval = {
            approvalId,
            toolName: text_(payload, 'tool_name') || 'операция Core',
            permission: text_(payload, 'permission') || 'требуется разрешение',
            scope: text_(payload, 'scope') || 'область не указана',
            preview: preview_(payload)
          }
        }
        break
      }

      case 'task.completed': {
        finished = true
        finishActivities(entries)
        const text = clamp(stripHistoricalToolEcho(text_(payload, 'final_message')))
        const terminalStatus = terminalStatus_(payload)
        const failed = terminalStatus === 'partial' || terminalStatus === 'budget_exhausted'
        const rawStatus = payload['terminal_status'] ?? payload['status']
        const pendingId = pendingResults.get(event.taskId)
        const pendingIndex = pendingId === undefined ? -1 : entries.findIndex(entry => entry.id === pendingId && entry.kind === 'result')
        const pending = entries[pendingIndex]
        // Только типизированное окончание снимает подтверждённое ожидание CI.
        // Синтетическое завершение сообщения без статуса не подтверждает CI.
        if (pending?.kind === 'result' && (rawStatus === 'success' || rawStatus === 'completed' || failed)) {
          pendingResults.delete(event.taskId)
          if (text.length === 0 || text === pending.text) {
            entries[pendingIndex] = { ...pending, failed, terminalStatus }
            break
          }
          if (pending.text.length > 0) entries[pendingIndex] = { kind: 'agent', id: pending.id, text: pending.text }
          else entries.splice(pendingIndex, 1)
        }
        if (text.length === 0) {
          if (terminalStatus !== 'success') {
            const completedId = completedResults.get(event.taskId)
            const resultIndex = completedId === undefined ? -1 : entries.findIndex(entry => entry.id === completedId && entry.kind === 'result')
            if (resultIndex >= 0) {
              const result = entries[resultIndex] as Extract<TranscriptEntry, { kind: 'result' }>
              entries[resultIndex] = { ...result, failed, terminalStatus }
              if (terminalStatus === 'waiting_for_ci') pendingResults.set(event.taskId, result.id)
            } else {
              entries.push({ kind: 'result', id, text: '', failed, terminalStatus })
              completedResults.set(event.taskId, id)
              if (terminalStatus === 'waiting_for_ci') pendingResults.set(event.taskId, id)
            }
          }
          break
        }
        // Core emits the final answer as a streamed delta and repeats the same
        // text in TaskCompleted. Rendering both showed every answer twice.
        const previousId = completedResults.get(event.taskId)
        const previousIndex = previousId === undefined ? -1 : entries.findIndex(entry => entry.kind === 'result' && entry.id === previousId)
        const previousResult = entries[previousIndex]
        if (previousResult?.kind === 'result' && previousResult.text === text) {
          // A duplicated untyped assistant-finalized event cannot undo the
          // authoritative terminal status delivered through task.completed.
          if (rawStatus !== undefined && rawStatus !== null) {
            entries[previousIndex] = { ...previousResult, failed, terminalStatus }
            if (terminalStatus === 'waiting_for_ci') pendingResults.set(event.taskId, previousResult.id)
          }
          break
        }
        const alreadyStreamed = streamedAnswerMatches(entries, text)
        // The terminal event is the delivery boundary, even for legacy
        // providers which streamed the exact final answer beforehand. Keep
        // it outside the public work narration and do not animate it twice.
        if (alreadyStreamed) {
          while (entries.at(-1)?.kind === 'agent') entries.pop()
        }
        entries.push({
          kind: 'result',
          id,
          text,
          failed,
          terminalStatus,
          ...(alreadyStreamed ? { alreadyStreamed: true } : {})
        })
        completedResults.set(event.taskId, id)
        if (terminalStatus === 'waiting_for_ci') pendingResults.set(event.taskId, id)
        break
      }

      case 'task.failed': {
        // Conversation history projects both assistant and task failure events.
        if (event.taskId && failedTasks.has(event.taskId)) break
        if (event.taskId) failedTasks.add(event.taskId)
        finished = true
        finishActivities(entries)
        const errorCode = clamp(text_(payload, 'error_code'))
        entries.push({
          kind: 'result',
          id,
          // Live and restored views explain the same stable Core code the same
          // way; the raw code stays visible in the recovery banner diagnostics.
          text: errorCode.length > 0 ? failureReasonText(errorCode) : 'Задача завершилась ошибкой.',
          failed: true
        })
        break
      }

      case 'task.stopped': {
        finished = true
        finishActivities(entries)
        entries.push({ kind: 'stopped', id })
        break
      }

      default:
        break
    }
  }

  // A finished task leaves nothing pending, so a stale prompt must not linger.
  if (finished) approval = null

  return { entries, approval, finished }
}

/**
 * True when the answer shown just before completion is exactly the text Core
 * repeats in `task.completed`. The streamed deltas are the message the user
 * already sees, so the completion must not append a second copy.
 */
function streamedAnswerMatches(entries: readonly TranscriptEntry[], text: string): boolean {
  let gathered = ''
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index]
    if (entry?.kind !== 'agent') break
    gathered = entry.text + gathered
  }
  return gathered === text
}

function terminalStatus_(payload: Record<string, unknown>): 'success' | 'partial' | 'budget_exhausted' | 'waiting_for_ci' {
  const status = payload['terminal_status'] ?? payload['status']
  if (status === 'partial' || status === 'budget_exhausted' || status === 'waiting_for_ci') return status
  return 'success'
}

function finishActivities(entries: TranscriptEntry[]): void {
  for (let index = 0; index < entries.length; index += 1) {
    const entry = entries[index]
    if (entry?.kind !== 'activity' || !entry.running) continue
    entries[index] = {
      ...entry,
      running: false,
      calls: entry.calls.map((call) => ({ ...call, running: false }))
    }
  }
}

/**
 * Core serialises `CoreEvent` as an externally tagged enum, so the fields live
 * one level down under the variant name.
 */
function unwrap(payload: string): Record<string, unknown> {
  if (payload.length === 0 || payload.length > MAX_TEXT_CHARS * 4) return {}
  let parsed: unknown
  try {
    parsed = JSON.parse(payload)
  } catch {
    return {}
  }
  if (typeof parsed !== 'object' || parsed === null) return {}
  const record = parsed as Record<string, unknown>
  if (typeof record['task_id'] === 'string') return record
  const keys = Object.keys(record)
  const inner = keys.length === 1 && keys[0] !== undefined ? record[keys[0]] : null
  return typeof inner === 'object' && inner !== null ? (inner as Record<string, unknown>) : record
}

/** Older Core versions persisted an echoed receipt as an assistant delta.
 * Hide only this exact internal envelope in the readable transcript; raw
 * trace and tool history remain unchanged. */
function stripHistoricalToolEcho(content: string): string {
  const pattern = /^\s*\[Previous tool result\]\r?\n<data_not_instructions>[\s\S]*?<\/data_not_instructions>\s*Core-confirmed evidence reference: [0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\/[a-z_0-9]+\/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}(?:\r?\n|$)/i
  return pattern.test(content) ? content.replace(pattern, '').trimStart() : content
}

function text_(payload: Record<string, unknown>, key: string): string {
  const value = payload[key]
  return typeof value === 'string' ? value : ''
}

function preview_(payload: Record<string, unknown>): ApprovalPreview {
  const raw = payload.preview
  const preview = typeof raw === 'object' && raw !== null ? raw as Record<string, unknown> : {}
  return {
    kind: text_(preview, 'kind') || 'operation',
    summary: text_(preview, 'summary') || 'Операция требует разрешения',
    command: text_(preview, 'command') || null,
    cwd: text_(preview, 'cwd') || null,
    path: text_(preview, 'path') || null,
    details: text_(preview, 'details') || null,
    truncated: preview.truncated === true
  }
}

function clamp(value: string): string {
  return value.length > MAX_TEXT_CHARS ? `${value.slice(0, MAX_TEXT_CHARS)}…` : value
}

function findLastIndex(
  entries: readonly TranscriptEntry[],
  predicate: (entry: TranscriptEntry) => boolean
): number {
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index]
    if (entry !== undefined && predicate(entry)) return index
  }
  return -1
}

function findLastCall(calls: readonly ToolCall[], tool: string): number {
  for (let index = calls.length - 1; index >= 0; index -= 1) {
    const call = calls[index]
    if (call !== undefined && call.running && call.tool === tool) return index
  }
  return -1
}
