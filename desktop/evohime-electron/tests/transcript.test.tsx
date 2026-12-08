import { describe, expect, it } from 'vitest'

import type { CoreEvent } from '../src/shared/api'
import { buildTranscript, collapseTurnProgress } from '../src/renderer/src/transcript'

/**
 * The transcript is what turns a raw event stream into a readable chat. These
 * tests pin the collapsing rules: one message per answer, one line per stretch
 * of tool work, and no bookkeeping events leaking into the conversation.
 */

let sequence = 0

/** Core serialises CoreEvent as an externally tagged enum. */
function event(variant: string, fields: Record<string, unknown>): CoreEvent {
  sequence += 1
  const eventType = {
    TaskStarted: 'task.started',
    ModelContext: 'model.context',
    AssistantDelta: 'agent.message.delta',
    ToolStarted: 'tool.started',
    ToolOutput: 'tool.output',
    ApprovalRequired: 'approval.required',
    TaskCompleted: 'task.completed',
    TaskFailed: 'task.failed',
    TaskStopped: 'task.stopped'
  }[variant]
  return {
    sequenceId: sequence,
    taskId: 'task-1',
    eventType: eventType ?? variant,
    payload: JSON.stringify({ [variant]: { task_id: 'task-1', ...fields } })
  }
}

/** The shell keeps events newest-first. */
function stream(...events: CoreEvent[]): CoreEvent[] {
  return [...events].reverse()
}

describe('transcript', () => {
  it('shows one failure per task when history repeats the terminal event', () => {
    const failure = { error_code: 'task_failed' }
    const { entries, finished } = buildTranscript(stream(
      event('TaskFailed', failure),
      event('TaskFailed', failure),
      { ...event('TaskFailed', failure), taskId: 'task-2' }
    ))

    expect(finished).toBe(true)
    expect(entries).toHaveLength(2)
    expect(entries.every((entry) => entry.kind === 'result' && entry.failed)).toBe(true)
  })

  it('merges answer deltas into one message', () => {
    const { entries } = buildTranscript(
      stream(
        event('AssistantDelta', { content: 'Смотрю ' }),
        event('AssistantDelta', { content: 'структуру ' }),
        event('AssistantDelta', { content: 'проекта.' })
      )
    )

    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ kind: 'agent', text: 'Смотрю структуру проекта.' })
  })

  it('reads newest-first events without changing the source order', () => {
    const events = stream(
      event('AssistantDelta', { content: 'Первый ответ.' }),
      event('AssistantDelta', { content: 'Второй ответ.' })
    )
    const newestFirst = events.map((item) => item.sequenceId)

    const { entries } = buildTranscript(events)

    expect(events.map((item) => item.sequenceId)).toEqual(newestFirst)
    expect(entries).toEqual([
      expect.objectContaining({ kind: 'agent', text: 'Первый ответ.Второй ответ.' })
    ])
  })

  it('keeps approval requests as explicit entries in chat history', () => {
    const { entries, approval } = buildTranscript(stream(
      event('ApprovalRequired', {
        approval_id: 'approval-history',
        tool_name: 'deepseek_route',
        preview: { kind: 'route_change', summary: 'Переключиться на платную модель за ~$0.05' }
      })
    ))

    expect(entries).toContainEqual(expect.objectContaining({
      kind: 'approval',
      id: 'approval-history',
      toolName: 'deepseek_route',
      summary: 'Переключиться на платную модель за ~$0.05'
    }))
    expect(approval?.approvalId).toBe('approval-history')
  })

  it('keeps completed long Codex messages instead of replacing the first one', () => {
    const first = 'Первое сообщение Codex. ' + 'а'.repeat(260)
    const second = 'Второе сообщение Codex. ' + 'б'.repeat(260)
    const { entries } = buildTranscript(
      stream(
        event('AssistantDelta', { content: first }),
        event('AssistantDelta', { content: second })
      )
    )

    expect(entries).toHaveLength(2)
    expect(entries[0]).toMatchObject({ kind: 'agent', text: first })
    expect(entries[1]).toMatchObject({ kind: 'agent', text: second })
  })

  it('collapses a run of tool calls into one activity line', () => {
    const { entries } = buildTranscript(
      stream(
        event('ToolStarted', { tool_name: 'glob' }),
        event('ToolOutput', { tool_name: 'glob', output: 'src\nCargo.toml' }),
        event('ToolStarted', { tool_name: 'read' }),
        event('ToolOutput', { tool_name: 'read', output: '# EvoHime' })
      )
    )

    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ kind: 'activity', running: false })
    const activity = entries[0] as Extract<(typeof entries)[number], { kind: 'activity' }>
    expect(activity.calls).toEqual([
      { tool: 'glob', output: 'src\nCargo.toml', running: false },
      { tool: 'read', output: '# EvoHime', running: false }
    ])
  })

  it('starts a new activity line after the model speaks', () => {
    const { entries } = buildTranscript(
      stream(
        event('ToolStarted', { tool_name: 'glob' }),
        event('ToolOutput', { tool_name: 'glob', output: '.' }),
        event('AssistantDelta', { content: 'Вижу Rust-проект.' }),
        event('ToolStarted', { tool_name: 'read' })
      )
    )

    expect(entries.map((entry) => entry.kind)).toEqual(['activity', 'agent', 'activity'])
    expect(entries.at(-1)).toMatchObject({ kind: 'activity', running: true })
  })

  it('keeps a running call visible until its output arrives', () => {
    const { entries, finished } = buildTranscript(
      stream(event('ToolStarted', { tool_name: 'bash' }))
    )

    expect(finished).toBe(false)
    expect(entries[0]).toMatchObject({ kind: 'activity', running: true })
  })

  it('drops bookkeeping the user has no use for', () => {
    const { entries } = buildTranscript(
      stream(
        event('TaskStarted', { prompt: 'Изучи проект' }),
        event('ModelContext', { model: 'x', system_prompt: 'y', user_prompt: 'z' })
      )
    )

    expect(entries).toEqual([])
  })

  it('reports a failure as a readable message', () => {
    const { entries, finished } = buildTranscript(
      stream(event('TaskFailed', { error_code: 'provider_denied', error: 'must not render' }))
    )

    expect(finished).toBe(true)
    expect(entries[0]).toMatchObject({
      kind: 'result',
      failed: true,
      text: 'provider_denied'
    })
  })

  it('does not render a raw failure error when Core has no safe code', () => {
    const { entries } = buildTranscript(
      stream(event('TaskFailed', { error: 'https://provider.test?token=secret prompt text' }))
    )

    expect(entries[0]).toMatchObject({
      kind: 'result',
      failed: true,
      text: 'Задача завершилась ошибкой.'
    })
    expect(JSON.stringify(entries)).not.toContain('provider.test')
  })

  it('does not repeat an empty completion after the answer', () => {
    const { entries } = buildTranscript(
      stream(
        event('AssistantDelta', { content: 'Готово.' }),
        event('TaskCompleted', { final_message: '' })
      )
    )

    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ kind: 'agent', text: 'Готово.' })
  })

  it('does not repeat a streamed final answer when task.completed carries the same text', () => {
    const answer = `## Отчёт\n\n${'Подробности исследования. '.repeat(120)}`
    const { entries, finished } = buildTranscript(
      stream(
        event('AssistantDelta', { content: answer }),
        event('TaskCompleted', { final_message: answer })
      )
    )

    expect(finished).toBe(true)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ kind: 'agent', text: answer })
  })

  it('keeps a completion that was not streamed as the visible answer', () => {
    const answer = 'Итог задачи без потоковой передачи.'
    const { entries } = buildTranscript(
      stream(event('TaskCompleted', { final_message: answer }))
    )

    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ kind: 'result', text: answer, failed: false })
  })

  it('surfaces a pending approval and clears it once the task ends', () => {
    const pending = buildTranscript(
      stream(
        event('ApprovalRequired', {
          approval_id: 'approval-1',
          tool_name: 'write',
          permission: 'write',
          scope: 'src/main.rs'
        })
      )
    )
    expect(pending.approval).toMatchObject({ approvalId: 'approval-1', toolName: 'write' })

    const done = buildTranscript(
      stream(
        event('ApprovalRequired', {
          approval_id: 'approval-1',
          tool_name: 'write',
          permission: 'write',
          scope: 'src/main.rs'
        }),
        event('TaskCompleted', { final_message: 'Готово' })
      )
    )
    expect(done.approval).toBeNull()
  })

  it('keeps the structured approval preview for the safety UI', () => {
    const { approval } = buildTranscript(stream(event('ApprovalRequired', {
      approval_id: 'approval-2',
      tool_name: 'bash',
      permission: 'ShellExecute',
      scope: 'crates',
      preview: {
        kind: 'command',
        summary: 'Запустить команду',
        command: 'cargo test -p evohime-core',
        cwd: 'crates',
        truncated: false
      }
    })))

    expect(approval).toMatchObject({
      approvalId: 'approval-2',
      preview: {
        kind: 'command',
        command: 'cargo test -p evohime-core',
        cwd: 'crates'
      }
    })
  })
})

describe('collapseTurnProgress', () => {
  it('collapses alternating reasoning and tool work into two dynamic lines plus the answer', () => {
    const { entries, finished } = buildTranscript(
      stream(
        event('AssistantDelta', { content: 'Мысль 1.' }),
        event('ToolStarted', { tool_name: 'glob' }),
        event('ToolOutput', { tool_name: 'glob', output: 'a' }),
        event('AssistantDelta', { content: 'Мысль 2.' }),
        event('ToolStarted', { tool_name: 'read' }),
        event('ToolOutput', { tool_name: 'read', output: 'b' }),
        event('TaskCompleted', { final_message: 'Финальный ответ.' })
      )
    )
    expect(finished).toBe(true)

    const collapsed = collapseTurnProgress(entries, finished)

    expect(collapsed.map((entry) => entry.kind)).toEqual(['activity', 'agent', 'result'])
    const activity = collapsed[0] as Extract<(typeof collapsed)[number], { kind: 'activity' }>
    expect(activity.calls.map((call) => call.tool)).toEqual(['glob', 'read'])
    expect(activity.running).toBe(false)
    expect(collapsed[1]).toMatchObject({
      kind: 'agent',
      thoughtGroup: true,
      thoughtPreview: 'Мысль 2.',
      text: 'Мысль 1.\n\nМысль 2.'
    })
    expect(collapsed[2]).toMatchObject({ kind: 'result', text: 'Финальный ответ.' })
  })

  it('collapses reasoning while a tool still runs after it', () => {
    const { entries, finished } = buildTranscript(
      stream(
        event('AssistantDelta', { content: 'Мысль.' }),
        event('ToolStarted', { tool_name: 'glob' })
      )
    )

    const collapsed = collapseTurnProgress(entries, finished)

    expect(collapsed.map((entry) => entry.kind)).toEqual(['activity', 'agent'])
    expect(collapsed[0]).toMatchObject({ kind: 'activity', running: true })
    expect(collapsed[1]).toMatchObject({ kind: 'agent', thoughtGroup: true })
  })

  it('joins streaming text to the reasoning line while work continues after tool use', () => {
    // После начала работы с инструментами потоковый текст — это разуждение:
    // оно живёт в строке разуждений с первого символа и не мигает пузырём.
    const { entries, finished } = buildTranscript(
      stream(
        event('AssistantDelta', { content: 'Мысль 1.' }),
        event('ToolStarted', { tool_name: 'glob' }),
        event('ToolOutput', { tool_name: 'glob', output: 'a' }),
        event('AssistantDelta', { content: 'Думаю дальше…' })
      )
    )
    expect(finished).toBe(false)

    const collapsed = collapseTurnProgress(entries, finished)

    expect(collapsed.map((entry) => entry.kind)).toEqual(['activity', 'agent'])
    expect(collapsed[0]).toMatchObject({ kind: 'activity', running: false })
    expect(collapsed[1]).toMatchObject({
      kind: 'agent',
      thoughtGroup: true,
      thoughtPreview: 'Думаю дальше…',
      text: 'Мысль 1.\n\nДумаю дальше…'
    })
  })

  it('shows the streamed final answer in full once the task completes', () => {
    const { entries, finished } = buildTranscript(
      stream(
        event('AssistantDelta', { content: 'Мысль 1.' }),
        event('ToolStarted', { tool_name: 'glob' }),
        event('ToolOutput', { tool_name: 'glob', output: 'a' }),
        event('AssistantDelta', { content: 'Подробный финальный ответ.' }),
        event('TaskCompleted', { final_message: 'Подробный финальный ответ.' })
      )
    )
    expect(finished).toBe(true)

    const collapsed = collapseTurnProgress(entries, finished)

    expect(collapsed.map((entry) => entry.kind)).toEqual(['activity', 'agent', 'agent'])
    expect(collapsed[1]).toMatchObject({ kind: 'agent', thoughtGroup: true, thoughtPreview: 'Мысль 1.' })
    expect(collapsed[2]).toMatchObject({ kind: 'agent', text: 'Подробный финальный ответ.' })
    expect((collapsed[2] as { thoughtGroup?: boolean }).thoughtGroup).toBeUndefined()
  })

  it('keeps streaming dialogue text as a full message while no tool work happened', () => {
    const { entries, finished } = buildTranscript(
      stream(event('AssistantDelta', { content: 'Думаю над задачей…' }))
    )
    expect(finished).toBe(false)

    expect(collapseTurnProgress(entries, finished)).toEqual(entries)
  })

  it('keeps entries without reasoning or tool work unchanged', () => {
    const { entries, finished } = buildTranscript(stream(event('TaskFailed', { error_code: 'provider_denied' })))

    expect(collapseTurnProgress(entries, finished)).toEqual(entries)
  })
})
