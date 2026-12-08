import type { CoreEvent } from '@shared/api'
import { failureReasonText } from './recovery-state'

/**
 * Turns the raw Core event stream into what a person actually wants to read.
 *
 * One line per event is noise. An answer arrives as many deltas, and a burst
 * of tool calls is one stretch of work, not a dozen entries — so deltas merge
 * into a single message and consecutive tool calls collapse into one activity
 * line that updates in place. Text from the model ends the current stretch, so
 * the transcript reads as: work → answer → work → answer.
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
      /** True for the single collapsed reasoning line of a turn. */
      readonly thoughtGroup?: boolean
      /** Text of the latest reasoning message inside the collapsed group. */
      readonly thoughtPreview?: string
    }
  | { readonly kind: 'approval'; readonly id: string; readonly summary: string; readonly toolName: string }
  | {
      readonly kind: 'activity'
      readonly id: string
      readonly calls: readonly ToolCall[]
      /** True while the last call of the stretch has no output yet. */
      readonly running: boolean
    }
  | { readonly kind: 'result'; readonly id: string; readonly text: string; readonly failed: boolean }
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
        const text = text_(payload, 'content')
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
        const text = clamp(text_(payload, 'final_message'))
        // Core emits the final answer as a streamed delta and repeats the same
        // text in TaskCompleted. Rendering both showed every answer twice.
        const alreadyStreamed = text.length > 0 && streamedAnswerMatches(entries, text)
        if (text.length > 0 && !alreadyStreamed) {
          entries.push({ kind: 'result', id, text, failed: false })
        }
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

/**
 * The live tail of a turn reads as spam once the model alternates between
 * reasoning and tool work: every stretch used to get its own pair of rows. All
 * stretches of a turn collapse into two dynamic lines that update in place —
 * one for the tool work ("5 действий · …"), one for the reasoning
 * ("Разуждения · …") — while the final answer stays a full message. Expanding
 * a line still reveals every individual step and thought.
 *
 * A thought joins the reasoning line from its first delta, so it never appears
 * as a full bubble only to collapse a moment later. A trailing streamed text
 * still renders as a full message while the turn has had no tool work yet
 * (plain dialogue) or once the task reached a terminal event (the answer).
 */
export function collapseTurnProgress(
  entries: readonly TranscriptEntry[],
  finished: boolean
): TranscriptEntry[] {
  let lastActivityIndex = -1
  let lastAgentIndex = -1
  for (let index = entries.length - 1; index >= 0; index -= 1) {
    const entry = entries[index]
    if (entry === undefined) continue
    if (lastActivityIndex === -1 && entry.kind === 'activity') lastActivityIndex = index
    if (lastAgentIndex === -1 && entry.kind === 'agent') lastAgentIndex = index
    if (lastActivityIndex !== -1 && lastAgentIndex !== -1) break
  }
  // The final answer is the last reasoning message, shown in full only once
  // the task finished — or while the turn is pure dialogue with no tool work.
  // While work continues after tool use, streaming text belongs to the
  // reasoning line, so it never flashes as a full message and then collapses.
  const finalAgentIndex = lastAgentIndex > lastActivityIndex && (finished || lastActivityIndex === -1)
    ? lastAgentIndex
    : -1

  let firstDynamicIndex = -1
  let activityId = ''
  let activityRunning = false
  const calls: ToolCall[] = []
  const thoughts: string[] = []
  let thoughtId = ''
  let latestThought = ''
  for (let index = 0; index < entries.length; index += 1) {
    const entry = entries[index]
    if (entry === undefined) continue
    if (entry.kind === 'activity') {
      if (firstDynamicIndex === -1) firstDynamicIndex = index
      if (calls.length === 0) activityId = entry.id
      for (const call of entry.calls) calls.push(call)
      activityRunning = entry.running
      continue
    }
    if (entry.kind === 'agent' && index !== finalAgentIndex) {
      if (firstDynamicIndex === -1) firstDynamicIndex = index
      if (thoughts.length === 0) thoughtId = entry.id
      thoughts.push(entry.text)
      latestThought = entry.text
      continue
    }
  }
  if (firstDynamicIndex === -1) return [...entries]

  // The two dynamic lines sit where the first collapsed stretch appeared, in
  // the order the chat already used: actions above, reasoning below.
  const merged: TranscriptEntry[] = []
  if (calls.length > 0) {
    merged.push({ kind: 'activity', id: activityId, calls, running: activityRunning })
  }
  if (thoughts.length > 0) {
    merged.push({
      kind: 'agent',
      id: thoughtId,
      text: clampMergedThoughts(thoughts),
      thoughtGroup: true,
      thoughtPreview: latestThought
    })
  }

  const tail: TranscriptEntry[] = []
  for (let index = firstDynamicIndex + 1; index < entries.length; index += 1) {
    const entry = entries[index]
    if (entry === undefined) continue
    if (entry.kind === 'activity') continue
    if (entry.kind === 'agent' && index !== finalAgentIndex) continue
    tail.push(entry)
  }
  return [...entries.slice(0, firstDynamicIndex), ...merged, ...tail]
}

/** Keep the newest thoughts within the same budget a single message has. */
function clampMergedThoughts(thoughts: readonly string[]): string {
  const kept: string[] = []
  let total = 0
  for (let index = thoughts.length - 1; index >= 0; index -= 1) {
    const thought = thoughts[index] ?? ''
    if (kept.length > 0 && total + thought.length > MAX_TEXT_CHARS) break
    kept.unshift(thought)
    total += thought.length + 2
  }
  return kept.join('\n\n')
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
