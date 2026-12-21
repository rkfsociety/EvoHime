/** @vitest-environment jsdom */

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

import { latestRecoveryNotice } from '../src/renderer/src/recovery-state'
import { RecoveryBanner } from '../src/renderer/src/RecoveryBanner'

const event = (eventType: string, payload: Record<string, unknown>, sequenceId = 1) => ({
  sequenceId,
  taskId: 'task-1',
  eventType,
  payload: JSON.stringify(payload)
})

/** Мост preload с управляемым ответом на shell.requestResync. */
function installApi(outcome: unknown): ReturnType<typeof vi.fn> {
  const invoke = vi.fn().mockResolvedValue(outcome)
  ;(window as unknown as { evohime: unknown }).evohime = {
    v1: { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: async () => true }
  }
  return invoke
}

afterEach(() => {
  cleanup()
  delete (window as unknown as { evohime?: unknown }).evohime
})

describe('recovery contract', () => {
  it('maps Core recovery events to safe UI states', () => {
    expect(latestRecoveryNotice([event('storage.progress', { phase: 'restore', message: 'reopen' })])).toMatchObject({
      state: 'RECOVERING',
      phase: 'restore',
      reasonCode: 'storage.progress',
      canCancel: false
    })
    expect(latestRecoveryNotice([event('approval.required', { approval_id: 'approval-1' })])?.state).toBe('WAITING_APPROVAL')
    expect(latestRecoveryNotice([event('run.recovery.blocked', { reason: 'reconcile' })])?.state).toBe('BLOCKED')
    expect(latestRecoveryNotice([event('run.reconciliation.completed', { run_id: 'run-1' })])?.state).toBe('RESUMABLE')
    expect(latestRecoveryNotice([event('task.failed', { error: 'safe error', request_id: 'request-1' })])?.state).toBe('FAILED')
    expect(latestRecoveryNotice([event('run.unknown_outcome', { reason_code: 'dispatch_marker_present', reason: 'unknown' })])?.state).toBe('UNKNOWN_OUTCOME')
    expect(latestRecoveryNotice([event('storage.progress', { operation_id: 'op-1', can_cancel: true })])?.canCancel).toBe(true)
  })

  it('takes the newest event, so a stale failure does not outlive recovery', () => {
    // App хранит события новыми вперёд.
    const events = [
      event('storage.progress', { phase: 'restore', message: 'reopen' }, 2),
      event('task.failed', { error: 'safe error', request_id: 'request-1' }, 1)
    ]
    expect(latestRecoveryNotice(events)?.state).toBe('RECOVERING')
  })

  it('does not resurrect approval after the task was stopped', () => {
    const events = [
      event('task.stopped', {}, 3),
      event('approval.required', { approval_id: 'approval-1' }, 2)
    ]
    expect(latestRecoveryNotice(events)).toBeNull()
  })

  it('shows a new approval after a resumed task and ignores older recovery after cancellation', () => {
    expect(latestRecoveryNotice([
      event('approval.required', { approval_id: 'new' }, 5),
      event('task.stopped', {}, 4)
    ])).toMatchObject({ state: 'WAITING_APPROVAL', correlationId: 'new' })
    expect(latestRecoveryNotice([
      event('task.cancelled', {}, 5),
      event('run.recovery.blocked', {}, 4),
      event('approval.required', {}, 3)
    ])).toBeNull()
  })

  it('reads externally tagged Core approval payloads', () => {
    const tagged = event('approval.required', {}, 4)
    tagged.payload = JSON.stringify({
      ApprovalRequired: {
        approval_id: 'approval-tagged',
        can_cancel: true
      }
    })
    expect(latestRecoveryNotice([tagged])).toMatchObject({
      state: 'WAITING_APPROVAL',
      correlationId: 'approval-tagged',
      canCancel: true
    })
  })

  it('maps stable failure codes to an actionable reason', () => {
    const notice = latestRecoveryNotice([event('task.failed', {
      error_code: 'tool_iteration_limit',
      operation: 'task.execute',
      source: 'core'
    })])
    expect(notice?.state).toBe('FAILED')
    expect(notice?.reason).toContain('лимит шагов')
    expect(notice?.reasonCode).toBe('tool_iteration_limit')

    const unknown = latestRecoveryNotice([event('task.failed', { error_code: 'future_code' })])
    expect(unknown?.reason).toBe('future_code')
  })

  it('explains provider failures without exposing provider text', () => {
    const cases: Array<[string, string]> = [
      ['provider_auth_rejected', 'ключ доступа'],
      ['provider_quota_exhausted', 'квота'],
      ['provider_model_not_found', 'модель'],
      ['provider_context_length_exceeded', 'контекст'],
      ['provider_unsupported_parameter', 'параметр'],
      ['provider_unavailable', 'недоступен']
    ]
    for (const [errorCode, expected] of cases) {
      const notice = latestRecoveryNotice([event('task.failed', {
        error_code: errorCode,
        operation: 'task.execute',
        source: 'core'
      })])
      expect(notice?.state).toBe('FAILED')
      expect(notice?.reason).toContain(expected)
      expect(notice?.reason).not.toContain(errorCode)
    }
  })

  it('keeps only bounded safe fields in recovery details', () => {
    const notice = latestRecoveryNotice([event('task.failed', {
      request_id: 'request-1',
      secret: 'must-not-render',
      path: 'C:\\Users\\roman\\repo',
      status: 'failed',
      phase: 'diagnose',
      oversized: 'x'.repeat(2_000)
    })])

    expect(notice?.details).toEqual({ request_id: 'request-1', phase: 'diagnose', status: 'failed' })
    expect(JSON.stringify(notice?.details)).not.toContain('must-not-render')
    expect(JSON.stringify(notice?.details)).not.toContain('roman')
  })

  it('offers an explicit continuation only for permission denial', () => {
    const prepare = vi.fn()
    const { rerender } = render(<RecoveryBanner connection="connected"
      events={[event('task.failed', { error_code: 'permission_denied' })]}
      onOpenTask={vi.fn()} onPrepareContinuation={prepare} />)
    fireEvent.click(screen.getByText('Подготовить продолжение'))
    expect(prepare).toHaveBeenCalledWith('task-1')
    rerender(<RecoveryBanner connection="connected"
      events={[event('task.failed', { error_code: 'provider_timeout' })]}
      onOpenTask={vi.fn()} onPrepareContinuation={prepare} />)
    expect(screen.queryByText('Подготовить продолжение')).toBeNull()
  })

  it('shows only actions supported by the state', () => {
    render(<RecoveryBanner connection="connected" events={[event('task.failed', { error: 'safe error', request_id: 'request-1' })]} onOpenTask={vi.fn()} />)
    expect(screen.getByText('FAILED')).toBeTruthy()
    expect(screen.getByText('Перезапросить состояние')).toBeTruthy()
    expect(screen.getByText('Отправить диагностику в issue')).toBeTruthy()
    expect(screen.getByText('Открыть детали')).toBeTruthy()
    expect(screen.queryByText('Открыть подтверждение')).toBeNull()
  })

  it('does not surface task history in the shell-wide banner', () => {
    const { container } = render(
      <RecoveryBanner
        connection="connected"
        events={[event('task.failed', { error: 'old task failure', request_id: 'request-1' })]}
        onOpenTask={vi.fn()}
        taskScoped={false}
      />
    )
    expect(container.querySelector('.recovery-banner')).toBeNull()
  })

  it('opens the redacted details of the failed event', () => {
    const onOpenTask = vi.fn()
    render(<RecoveryBanner connection="connected" events={[event('task.failed', { error: 'safe error', request_id: 'request-1' })]} onOpenTask={onOpenTask} />)

    fireEvent.click(screen.getByText('Открыть детали'))

    expect(onOpenTask).toHaveBeenCalled()
    expect(screen.getByText(/task\.failed · seq/)).toBeTruthy()
    expect(screen.getByText('request_id')).toBeTruthy()
    fireEvent.click(screen.getByText('Скрыть детали'))
    expect(screen.queryByText('request_id')).toBeNull()
  })

  it('reports the outcome of a resync request', async () => {
    const invoke = installApi({ ok: true, value: { accepted: true } })
    render(<RecoveryBanner connection="connected" events={[event('task.failed', { error: 'safe error', request_id: 'request-1' })]} onOpenTask={vi.fn()} />)

    fireEvent.click(screen.getByText('Перезапросить состояние'))

    expect(invoke).toHaveBeenCalledWith('shell.requestResync', {})
    expect(await screen.findByText('Состояние запрошено — жду события от Core.')).toBeTruthy()
  })

  it('explains why a resync is impossible instead of staying silent', async () => {
    const invoke = installApi({ ok: true, value: { accepted: true } })
    render(<RecoveryBanner connection="fatal" events={[event('task.failed', { error: 'safe error', request_id: 'request-1' })]} onOpenTask={vi.fn()} />)

    fireEvent.click(screen.getByText('Перезапросить состояние'))

    expect(invoke).not.toHaveBeenCalled()
    expect(await screen.findByText('Core не подключён: запрос состояния невозможен.')).toBeTruthy()
  })

  it('can be dismissed, because the failed event stays in the stream', () => {
    const { container } = render(
      <RecoveryBanner connection="connected" events={[event('task.failed', { error: 'safe error', request_id: 'request-1' })]} onOpenTask={vi.fn()} />
    )

    fireEvent.click(screen.getByLabelText('Скрыть уведомление'))

    expect(container.querySelector('.recovery-banner')).toBeNull()
  })
})
