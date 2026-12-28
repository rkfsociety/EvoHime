// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { CommandOutcome, ConversationEventProjection, CoreEvent, EvoHimeApiV1, RendererCommand } from '../src/shared/api'
import { disabledUpdateStatus, type UpdateStatus } from '../src/shared/update'
import { formatConversationTranscript, formatTrace, formatTraceJsonl, TracePanel } from '../src/renderer/src/TracePanel'

let taskIds = ['task-1']

it('exports a versioned JSONL header and redacts credential fields', () => {
  const events = [conversationEvent(1, 'user_message_accepted', { password: 'private-value' })]
  const lines = formatTraceJsonl('chat-1', [], events).trim().split('\n').map(line => JSON.parse(line) as Record<string, unknown>)
  expect(lines[0]).toMatchObject({ schema: 1, kind: 'export_summary', taskStates: { 'task-1': 'accepted' } })
  expect(JSON.stringify(lines)).not.toContain('private-value')
})

function conversationEvent(
  sequence: number,
  kind: string,
  payload: unknown,
  taskId = 'task-1'
): ConversationEventProjection {
  return {
    schemaVersion: 1,
    conversationId: 'chat-1',
    eventId: `event-${sequence}`,
    sequence,
    timestampMs: sequence,
    kind,
    category: 'message',
    payload,
    correlationId: '',
    causationId: '',
    taskId,
    runId: taskId,
    turnId: taskId,
    clientMessageId: '',
    persistenceClass: kind === 'assistant_message_delta' ? 'transient_stream' : 'durable',
    sensitivity: 'internal'
  }
}

function conversationPage(events: readonly ConversationEventProjection[]): CoreEvent {
  return {
    sequenceId: 900,
    taskId: '',
    eventType: 'conversation.event',
    payload: '',
    executionEvent: null,
    conversationEventLog: {
      schemaVersion: 1,
      operation: 'history',
      conversationId: 'chat-1',
      events,
      oldestSequence: events[0]?.sequence ?? 0,
      newestSequence: events.at(-1)?.sequence ?? 0,
      hasOlder: false,
      hasNewer: false,
      earliestAvailableSequence: events[0]?.sequence ?? 0,
      errorCode: ''
    }
  }
}

function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}

beforeEach(() => {
  taskIds = ['task-1']
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand) => {
      if (command === 'chat.open') {
        return ok({
          id: 'chat-1',
          workspacePath: 'G:/github/EvoHime',
          title: 'Чат',
          createdMs: 0,
          updatedMs: 0,
          taskIds,
          messages: []
        })
      }
      return ok(null)
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true
  }
  Object.defineProperty(window, 'evohime', { value: Object.freeze({ v1: api }), configurable: true })
})

afterEach(() => cleanup())

async function openRawTrace(): Promise<void> {
  await userEvent.click(await screen.findByRole('button', { name: 'Raw-трейс' }))
}

describe('trace panel', () => {
  it('shows recent redacted events and closes from the header', async () => {
    const onClose = vi.fn()
    render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace="G:/github/EvoHime"
        onClose={onClose}
        events={[{
          sequenceId: 12,
          taskId: 'task-1',
          eventType: 'tool.output',
          payload: '{"output":"готово"}'
        }]}
      />
    )

    expect(screen.getByRole('complementary', { name: 'Контекст текущего чата' })).toBeTruthy()
    await openRawTrace()
    await waitFor(() => {
      expect(screen.getByText('tool.output')).toBeTruthy()
      expect(screen.getByText('task: task-1')).toBeTruthy()
      expect(screen.getByText((text) => text.includes('"output": "готово"'))).toBeTruthy()
    })

    await userEvent.click(screen.getByRole('complementary', { name: 'Контекст текущего чата' }).querySelector('.trace-panel__close')!)
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  it('closes on Escape', async () => {
    const onClose = vi.fn()
    render(<TracePanel chatId={null} events={[]} state={null} workspace={null} onClose={onClose} />)

    await userEvent.keyboard('{Escape}')
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  it('shows safe terminal diagnostics as separate fields', async () => {
    render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 13,
          taskId: 'task-1',
          eventType: 'task.failed',
          payload: '{"redacted":true,"conversation_projection":true,"terminal":true,"error_code":"client_blocked","source":"electron_transport","operation":"network.request"}'
        }]}
      />
    )

    await openRawTrace()
    expect(await screen.findByText('Код ошибки')).toBeTruthy()
    expect(screen.getByText('client_blocked')).toBeTruthy()
    expect(screen.getByText('electron_transport')).toBeTruthy()
    expect(screen.getByText('network.request')).toBeTruthy()
  })

  it('shows bounded memory reentrancy diagnostics as separate fields', async () => {
    render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 18,
          taskId: 'task-1',
          eventType: 'memory.extraction.skipped',
          payload: '{"error_code":"memory_extraction_reentrant","source":"core.memory_extraction","operation":"dialog","reason":"reentrant"}'
        }]}
      />
    )

    await openRawTrace()
    expect(await screen.findByText('Код ошибки')).toBeTruthy()
    expect(screen.getByText('memory_extraction_reentrant')).toBeTruthy()
    expect(screen.getByText('core.memory_extraction')).toBeTruthy()
    expect(screen.getByText('dialog')).toBeTruthy()
  })

  it('shows and exports the Ollama fallback marker separately', async () => {
    const diagnostic = {
      event: 'shell.ollama_download_fallback' as const,
      errorCode: 'client_blocked' as const,
      source: 'electron_transport' as const,
      operation: 'ollama.download' as const
    }
    const trace = formatTrace(null, null, [{
      sequenceId: 20,
      taskId: 'task-1',
      eventType: 'task.failed',
      payload: '{"error_code":"client_blocked","source":"electron_transport","operation":"ollama.download"}'
    }], null, [diagnostic])
    expect(trace).toContain('event=shell.ollama_download_fallback observed=yes')
    expect(trace).toContain('error_code=client_blocked source=electron_transport operation=ollama.download')
    expect(trace).not.toContain('ollama.com')

    render(
      <TracePanel chatId="chat-1" state={null} workspace={null} shellDiagnostics={[diagnostic]} onClose={() => {}}
        events={[{ sequenceId: 20, taskId: 'task-1', eventType: 'task.failed', payload: '{"error_code":"client_blocked","source":"electron_transport","operation":"ollama.download"}' }]} />
    )
    await openRawTrace()
    expect(await screen.findByText('Ollama download fallback: подтверждён')).toBeTruthy()
    expect(screen.getByRole('region', { name: 'События оболочки' }).textContent).toContain('shell.ollama_download_fallback')
  })

  it('does not infer a fallback call from an Ollama failure alone', () => {
    const trace = formatTrace(null, null, [{
      sequenceId: 21,
      taskId: 'task-1',
      eventType: 'task.failed',
      payload: '{"error_code":"client_blocked","source":"electron_transport","operation":"ollama.download"}'
    }])
    expect(trace).toContain('event=shell.ollama_download_fallback observed=no')
    expect(trace).not.toContain('shell_diagnostics:')
  })

  it('normalizes a legacy failure payload before display', async () => {
    const view = render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 14,
          taskId: 'task-1',
          eventType: 'task.failed',
          payload: '{"error":"net::ERR_BLOCKED_BY_CLIENT https://example.test/download","prompt":"secret context","secret":"sk-test"}'
        }]}
      />
    )

    await openRawTrace()
    await waitFor(() => expect(screen.getByText('task.failed')).toBeTruthy())
    expect(view.container.textContent).toContain('task_failed')
    expect(view.container.textContent).toContain('task.execute')
    expect(view.container.textContent).not.toContain('example.test')
    expect(view.container.textContent).not.toContain('secret context')
    expect(view.container.textContent).not.toContain('sk-test')
  })

  it('displays safe legacy diagnostic aliases as canonical fields', async () => {
    render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 17,
          taskId: 'task-1',
          eventType: 'task.failed',
          payload: '{"error_code":"timeout","error_source":"provider","operation_name":"model.fetch"}'
        }]}
      />
    )

    await openRawTrace()
    expect(await screen.findByText('timeout')).toBeTruthy()
    expect(screen.getByText('provider')).toBeTruthy()
    expect(screen.getByText('model.fetch')).toBeTruthy()
  })

  it('redacts URLs and sensitive fields from ordinary event payloads', async () => {
    const view = render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 15,
          taskId: 'task-1',
          eventType: 'tool.output',
          payload: '{"url":"https://example.test/run","prompt":"private context","secret":"sk-test","result":"ok"}'
        }]}
      />
    )

    await openRawTrace()
    await waitFor(() => expect(screen.getByText('tool.output')).toBeTruthy())
    expect(view.container.textContent).toContain('[URL]')
    expect(view.container.textContent).toContain('[REDACTED]')
    expect(view.container.textContent).toContain('"result": "ok"')
    expect(view.container.textContent).not.toContain('example.test')
    expect(view.container.textContent).not.toContain('private context')
    expect(view.container.textContent).not.toContain('sk-test')
  })

  it('fails closed for malformed ordinary payloads', async () => {
    const view = render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 16,
          taskId: 'task-1',
          eventType: 'tool.output',
          payload: 'private prompt https://example.test secret-token'
        }]}
      />
    )

    await openRawTrace()
    await waitFor(() => expect(screen.getByText('tool.output')).toBeTruthy())
    expect(view.container.textContent).toContain('[REDACTED]')
    expect(view.container.textContent).not.toContain('private prompt')
    expect(view.container.textContent).not.toContain('example.test')
    expect(view.container.textContent).not.toContain('secret-token')
  })

  it('saves the complete trace through the main-process bridge', async () => {
    const invoke = vi.fn(async (command: RendererCommand) => {
      if (command === 'chat.open') {
        return ok({
          id: 'chat-1', workspacePath: 'G:/github/EvoHime', title: 'Чат',
          createdMs: 0, updatedMs: 0, taskIds: ['task-1'], messages: []
        })
      }
      return ok({ cancelled: false, path: 'G:/trace.md' })
    })
    const current = window.evohime.v1
    Object.defineProperty(window, 'evohime', {
      value: Object.freeze({ v1: { ...current, invoke } }), configurable: true
    })
    render(
      <TracePanel chatId="chat-1" state={null} workspace="G:/github/EvoHime" onClose={() => {}}
        events={[{ sequenceId: 12, taskId: 'task-1', eventType: 'tool.output', payload: '{"output":"готово"}' }]} />
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Сохранить .md' }))
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('trace.export', expect.objectContaining({ content: expect.stringContaining('[12] tool.output') })))
    expect(await screen.findByText('Трейс сохранён в Markdown-файл.')).toBeTruthy()
  })

  it('saves ordinary events after renderer redaction', async () => {
    const invoke = vi.fn(async (command: RendererCommand, payload?: unknown) => {
      if (command === 'chat.open') {
        return ok({
          id: 'chat-1', workspacePath: 'G:/github/EvoHime', title: 'Чат',
          createdMs: 0, updatedMs: 0, taskIds: ['task-1'], messages: []
        })
      }
      if (command === 'trace.export') {
        expect((payload as { content: string }).content).toContain('"prompt": "[REDACTED]"')
      }
      return ok({ cancelled: false, path: 'G:/trace.md' })
    })
    const current = window.evohime.v1
    Object.defineProperty(window, 'evohime', {
      value: Object.freeze({ v1: { ...current, invoke } }), configurable: true
    })
    render(
      <TracePanel chatId="chat-1" state={null} workspace="G:/github/EvoHime" onClose={() => {}}
        events={[{ sequenceId: 12, taskId: 'task-1', eventType: 'tool.output', payload: '{"prompt":"private context","result":"ok"}' }]} />
    )
    await userEvent.click(await screen.findByRole('button', { name: 'Сохранить .md' }))
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('trace.export', expect.anything()))
    expect(await screen.findByText('Трейс сохранён в Markdown-файл.')).toBeTruthy()
  })

  it('reloads task ids after the chat receives a new task', async () => {
    const view = render(
      <TracePanel
        chatId="chat-1"
        chatRevision={0}
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 12,
          taskId: 'task-1',
          eventType: 'tool.output',
          payload: '{}'
        }]}
      />
    )

    await openRawTrace()
    expect(await screen.findByText('tool.output')).toBeTruthy()

    taskIds = ['task-2']
    view.rerender(
      <TracePanel
        chatId="chat-1"
        chatRevision={1}
        state={null}
        workspace="G:/github/EvoHime"
        onClose={() => {}}
        events={[{
          sequenceId: 13,
          taskId: 'task-2',
          eventType: 'task.failed',
          payload: '{"error":"boom"}'
        }]}
      />
    )

    await waitFor(() => expect(screen.getByText('task.failed')).toBeTruthy())
    expect(screen.queryByText('tool.output')).toBeNull()
  })

  it('formats diagnostics and every event for sharing', () => {
    const update: UpdateStatus = { ...disabledUpdateStatus('main'), installedModules: { core: '0.0.000243' } }
    const trace = formatTrace({
      connection: 'connected',
      protocol: { major: 1, minor: 0 },
      capabilities: [],
      coreVersion: '0.1.0',
      lastSequence: 4,
      reason: 'net::ERR_BLOCKED_BY_CLIENT https://example.test/download',
      availability: null,
      reconnectAttempts: 0
    }, 'G:/github/EvoHime', [{
      sequenceId: 4,
      taskId: 'task-1',
      eventType: 'task.failed',
      payload: '{"redacted":true,"conversation_projection":true,"terminal":true,"error_code":"client_blocked","source":"electron_transport","operation":"network.request"}'
    }], update)

    expect(trace).toContain('workspace: G:/github/EvoHime')
    expect(trace).toContain('core_module_version: 0.0.000243')
    expect(trace).toContain('core_runtime_version: 0.1.0')
    expect(trace).toContain('[4] task.failed task=task-1')
    expect(trace).toContain('diagnostics:')
    expect(trace).toContain('error_code=client_blocked source=electron_transport operation=network.request')
    expect(trace).toContain('reason: client_blocked')
    expect(trace).not.toContain('example.test')
    expect(trace).not.toContain('"error"')
  })

  it('adds bounded event and tool summaries without exporting tool payloads', () => {
    const trace = formatTrace(null, 'G:/github/EvoHime', [
      { sequenceId: 10, taskId: 'task-1', eventType: 'tool.started', payload: '{"tool_name":"grep"}' },
      { sequenceId: 11, taskId: 'task-1', eventType: 'tool.output', payload: '{"tool_name":"grep","output":"private context"}' },
      { sequenceId: 12, taskId: 'task-1', eventType: 'tool.telemetry', payload: '{"tool_name":"grep","iteration":1,"ok":true}' },
      { sequenceId: 13, taskId: 'task-1', eventType: 'task.completed', payload: '{"final_message":"готово"}' }
    ])

    expect(trace).toContain('summary:')
    expect(trace).toContain('sequence_range=10..13 unique=4 contiguous=yes')
    expect(trace).toContain('task_outcome=success:1 partial:0 budget_exhausted:0 failed:0 stopped:0')
    expect(trace).toContain('tool=grep started=1 outputs=1 telemetry=1 ok=1 failed=0 pending=0')
    expect(trace).toContain('tool.output=1')
    expect(trace).toContain('explicit_tool_unavailability=not_observed')
    expect(trace).toContain('model_text_claims_are_evidence=no')
  })

  it('records when Core intentionally disables tools for the iteration-limit answer', () => {
    const trace = formatTrace(null, null, [{
      sequenceId: 30,
      taskId: 'task-1',
      eventType: 'model.context',
      payload: JSON.stringify({
        model: 'safe-model',
        iteration: 32,
        max_iterations: 32,
        tool_calls_allowed: false,
        terminal_reason: 'iteration_limit_final_answer'
      })
    }])

    expect(trace).toContain('tool_calls_allowed=no terminal_reason=iteration_limit_final_answer')
    expect(trace).toContain('model_text_claims_are_evidence=no')
  })

  it('separates partial and budget-exhausted task completions', () => {
    const trace = formatTrace(null, null, [
      { sequenceId: 1, taskId: 'partial', eventType: 'task.completed', payload: '{"terminal_status":"partial","final_message":"неполно"}' },
      { sequenceId: 2, taskId: 'budget', eventType: 'task.completed', payload: '{"terminal_status":"budget_exhausted","final_message":"лимит"}' }
    ])

    expect(trace).toContain('task_outcome=success:0 partial:1 budget_exhausted:1 failed:0 stopped:0')
  })

  it('counts waiting for CI separately from passed and failed task outcomes', () => {
    const events: CoreEvent[] = [
      { sequenceId: 1, taskId: 'pending', eventType: 'task.completed', payload: '{"terminal_status":"waiting_for_ci"}' },
      { sequenceId: 2, taskId: 'green', eventType: 'task.completed', payload: '{"terminal_status":"waiting_for_ci"}' },
      { sequenceId: 3, taskId: 'green', eventType: 'task.completed', payload: '{"terminal_status":"success"}' },
      { sequenceId: 4, taskId: 'red', eventType: 'task.completed', payload: '{"terminal_status":"waiting_for_ci"}' },
      { sequenceId: 5, taskId: 'red', eventType: 'task.failed', payload: '{}' }
    ]
    const trace = formatTrace(null, null, events)
    expect(trace).toContain('task_outcome=success:1 partial:0 budget_exhausted:0 failed:1 stopped:0 unknown:0 waiting_for_ci:1')
  })

  it('exports the typed durable outcome once, including projected partial status', () => {
    const events: CoreEvent[] = [
      { sequenceId: 1, taskId: 'partial', eventType: 'task.completed', payload: '{"conversation_projection":true,"status":"partial","terminal":true}' },
      { sequenceId: 2, taskId: 'partial', eventType: 'task.completed', payload: '{"conversation_projection":true,"status":"partial","terminal":true}' },
      { sequenceId: 3, taskId: 'success', eventType: 'task.completed', payload: '{"terminal_status":"success"}' }
    ]
    const conversation = [
      conversationEvent(1, 'user_message_accepted', {}, 'partial'),
      conversationEvent(2, 'assistant_message_finalized', { content: 'Частично' }, 'partial'),
      conversationEvent(3, 'task_completed', { terminal_status: 'partial' }, 'partial'),
      conversationEvent(4, 'assistant_message_finalized', { content: 'Ответ' }, 'unconfirmed'),
      conversationEvent(5, 'task_completed', { terminal_status: 'budget_exhausted' }, 'budget')
    ]
    const trace = formatTrace(null, null, events, null, [], conversation)
    expect(trace).toContain('task_outcome=success:1 partial:1 budget_exhausted:1 failed:0 stopped:0 unknown:1')
    const header = JSON.parse(formatTraceJsonl('chat-1', events, conversation).split('\n')[0]!)
    expect(header.taskStates).toEqual({ partial: 'partial', success: 'completed', unconfirmed: 'finalized', budget: 'budget_exhausted' })
  })

  it('exports safe filesystem boundary diagnostics without the requested path', () => {
    const trace = formatTrace(null, 'D:/github/Bombox', [
      {
        sequenceId: 20,
        taskId: 'task-1',
        eventType: 'tool.telemetry',
        payload: '{"tool_name":"read","iteration":3,"ok":false,"failure_kind":"denied_policy","path_form":"absolute","path_scope":"outside_workspace","path_boundary_reason":"absolute_path_not_allowed"}'
      },
      {
        sequenceId: 21,
        taskId: 'task-1',
        eventType: 'task.failed',
        payload: '{"error_code":"permission_denied","source":"core","operation":"task.execute","path_form":"absolute","path_scope":"outside_workspace","path_boundary_reason":"absolute_path_not_allowed"}'
      }
    ])

    expect(trace).toContain('tool_failures:')
    expect(trace).toContain('tool=read iteration=3 failure_kind=denied_policy path_form=absolute path_scope=outside_workspace path_boundary_reason=absolute_path_not_allowed')
    expect(trace).toContain('"path_form": "absolute"')
    expect(trace).not.toContain('C:\\Users\\roman')
  })
})

describe('trace transcript', () => {
  it('renders the prompt, assistant text, tool call with arguments, output and failure', () => {
    const lines = formatConversationTranscript([
      conversationEvent(1, 'user_message_accepted', { content: 'проверь репозиторий' }),
      conversationEvent(2, 'assistant_message_delta', { content: 'смотрю ' }),
      conversationEvent(3, 'assistant_message_delta', { content: 'файлы' }),
      conversationEvent(4, 'tool_started', { tool_name: 'grep', arguments: '{"query":"retry"}' }),
      conversationEvent(5, 'tool_output', { tool_name: 'grep', output: 'src/retry.rs' }),
      conversationEvent(6, 'assistant_message_failed', {
        error_code: 'permission_denied',
        source: 'core',
        operation: 'task.execute'
      }),
      // Duplicate terminal projection: must not be rendered twice.
      conversationEvent(7, 'task_failed', {
        error_code: 'permission_denied',
        source: 'core',
        operation: 'task.execute'
      })
    ])
    const transcript = lines.join('\n')

    expect(transcript).toContain('### Пользователь (task=task-1)')
    expect(transcript).toContain('проверь репозиторий')
    expect(transcript).toContain('### Ассистент\nсмотрю файлы')
    expect(transcript).toContain('#### → grep')
    expect(transcript).toContain('{"query":"retry"}')
    expect(transcript).toContain('#### ← grep')
    expect(transcript).toContain('src/retry.rs')
    expect(transcript).toContain('error_code=permission_denied source=core operation=task.execute')
    expect(transcript.match(/Ошибка задачи/g)).toHaveLength(1)
  })

  it('does not duplicate a finalized answer that was already streamed', () => {
    const lines = formatConversationTranscript([
      conversationEvent(1, 'assistant_message_delta', { content: 'о' }),
      conversationEvent(2, 'assistant_message_delta', { content: 'к' }),
      conversationEvent(3, 'assistant_message_finalized', { content: 'ок' })
    ])
    const transcript = lines.join('\n')
    expect(transcript).toContain('### Ассистент\nок')
    expect(transcript).not.toContain('итог')
    expect(transcript.match(/ок/g)).toHaveLength(1)
  })

  it('masks URLs and secret assignments before the transcript is exported', () => {
    const lines = formatConversationTranscript([
      conversationEvent(1, 'user_message_accepted', {
        content: 'открой https://example.test/private и token=sk-live-abcdef'
      })
    ])
    const transcript = lines.join('\n')
    expect(transcript).not.toContain('example.test')
    expect(transcript).not.toContain('sk-live-abcdef')
    expect(transcript).toContain('[URL]')
    expect(transcript).toContain('[REDACTED]')
  })

  it('adds the transcript to the exported trace and reports its size', () => {
    const trace = formatTrace(null, 'G:/github/EvoHime', [], null, [], [
      conversationEvent(1, 'user_message_accepted', { content: 'привет' }),
      conversationEvent(2, 'tool_started', { tool_name: 'glob', arguments: '{"path":"."}' }),
      conversationEvent(3, 'tool_output', { tool_name: 'glob', output: 'Cargo.toml' })
    ])
    expect(trace).toContain('conversation_events: 3')
    expect(trace).toContain('transcript:')
    expect(trace).toContain('### Пользователь (task=task-1)')
    expect(trace).toContain('{"path":"."}')
    expect(trace).toContain('Cargo.toml')
  })

  it('keeps the export boundary: a URL in tool output is masked, not rejected', () => {
    const trace = formatTrace(null, null, [], null, [], [
      conversationEvent(1, 'tool_output', { tool_name: 'browser_open_page', output: 'opened https://example.test/page' })
    ])
    expect(trace).toContain('opened [URL]')
    expect(trace).not.toContain('example.test')
  })

  it('shows the transcript section in the panel from conversation log pages', async () => {
    render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace={null}
        onClose={() => {}}
        events={[conversationPage([
          conversationEvent(1, 'user_message_accepted', { content: 'проверь репозиторий' }),
          conversationEvent(2, 'tool_started', { tool_name: 'glob', arguments: '{"path":"."}' })
        ])]}
      />
    )

    await openRawTrace()
    expect(await screen.findByRole('region', { name: 'Транскрипт беседы' })).toBeTruthy()
    expect(screen.getByText((text) => text.includes('проверь репозиторий'))).toBeTruthy()
    expect(screen.getByText((text) => text.includes('{"path":"."}'))).toBeTruthy()
  })

  it('shows context analytics, expands category details and keeps export inside the panel', async () => {
    render(
      <TracePanel
        chatId="chat-1"
        state={null}
        workspace={null}
        onClose={() => {}}
        events={[conversationPage([
          conversationEvent(1, 'usage_snapshot', {
            model: 'gpt-5',
            estimated_tokens: 244_000,
            context_limit_tokens: 1_050_000,
            iteration: 0,
            context: {
              hard_limit_tokens: 1_050_000,
              categories: [
                { key: 'files', tokens: 152_000, items: 12, sources: [{ source: 'read', tokens: 120_000, items: 8 }] },
                { key: 'terminal', tokens: 78_000, items: 5, sources: [{ source: 'shell', tokens: 78_000, items: 5 }] },
                { key: 'reasoning', tokens: 4_200, items: 10, sources: [{ source: 'assistant', tokens: 4_200, items: 10 }] },
                { key: 'messages', tokens: 122, items: 122, sources: [{ source: 'user', tokens: 122, items: 122 }] },
                { key: 'instructions_tools', tokens: 9_700, items: 6, sources: [{ source: 'tool_schemas', tokens: 9_700, items: 6 }] }
              ],
              compression: [{ summary_id: 'summary-1', source_count: 3, compression_ratio_permille: 250, fallback: false }],
              loadout: { schema_tokens: 9_700, tool_ids: ['read', 'shell'] }
            }
          }),
          conversationEvent(2, 'model_trace', {
            phase: 'response', iteration: 0, model: 'gpt-5',
            input_tokens: 244_000, output_tokens: 500, cache_tokens: 223_000
          })
        ])]}
      />
    )

    expect((await screen.findAllByText('Файлы')).length).toBeGreaterThan(0)
    expect(screen.getAllByText('Терминал').length).toBeGreaterThan(0)
    expect(screen.getByText('23%')).toBeTruthy()
    expect(screen.getByText('Входные токены · факт')).toBeTruthy()
    expect(screen.getByText(/Оценка распределения ·/)).toBeTruthy()
    expect(screen.getAllByText('223k').length).toBeGreaterThan(0)
    expect(screen.getAllByText('Кеш').some(label => label.parentElement?.textContent?.includes('91.39%'))).toBe(true)
    expect(screen.getByRole('heading', { name: 'Динамика контекста' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Сохранить .md' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Сохранить .jsonl' })).toBeTruthy()
    expect(screen.queryByText('tool.output')).toBeNull()
    expect(screen.queryByRole('button', { name: /Глобальный AGENTS/ })).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: /Показать пустые категории/ }))
    expect((screen.getByRole('button', { name: /Глобальный AGENTS/ }) as HTMLButtonElement).disabled).toBe(true)
    await userEvent.click(screen.getByRole('button', { name: /Скрыть пустые категории/ }))

    await userEvent.click(screen.getAllByRole('button', { name: /Файлы/ }).find(button=>button.classList.contains('context-category-row'))!)
    expect(await screen.findByText('read')).toBeTruthy()
    expect(screen.getByText('120k')).toBeTruthy()
  })
})
