// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { CodexStatus, CoreEvent } from '../src/shared/api'
import { HiveExecutionBackendSettings, observedHiveCodexLimits, type HiveBackendSelection, type HiveCodexStatusView } from '../src/renderer/src/HiveExecutionBackendSettings'

const apiSettings: HiveBackendSelection = { backend: 'model_gateway', model: null, effort: null }

function codexStatus(): CodexStatus {
  return {
    installed: true, installing: false, loggingIn: false, available: true, loggedIn: true,
    selectedModel: 'global-model-id',
    models: [
      { id: 'id-1', model: 'canonical-one', displayName: 'One', description: '', isDefault: true,
        defaultReasoningEffort: 'medium', supportedReasoningEfforts: ['medium', 'high'] },
      { id: 'id-2', model: 'canonical-two', displayName: 'Two', description: '', isDefault: false,
        defaultReasoningEffort: 'high', supportedReasoningEfforts: ['high', 'xhigh'] }
    ],
    lastUpdatedMs: 1800000000000, error: null,
    rateLimits: [{ limitId: 'codex', planType: 'plus',
      primary: { remainingPercent: 70, usedPercent: 30, resetsAt: 1800000000, windowDurationMins: 300 },
      secondary: null, individualRemainingPercent: null, individualResetsAt: null, reached: false }]
  }
}

function event(seq: number, accepted: boolean): CoreEvent {
  return { sequenceId: seq, taskId: '', eventType: 'hive_settings.saved', payload: JSON.stringify({
    setting_key: 'hive_execution_backend', accepted, ...(accepted ? {} : { error_code: 'codex_unavailable' })
  }) } as CoreEvent
}

function setup(saved = apiSettings, draftBackend: HiveBackendSelection['backend'] = 'codex_cli') {
  const invoke = vi.fn(async (_command: string, _payload: unknown) => ({ ok: true, value: { accepted: true } }))
  Object.defineProperty(window, 'evohime', { configurable: true, value: { v1: { invoke } } })
  const view: HiveCodexStatusView = { status: codexStatus(), busy: false, failed: false, enabled: true, refresh: vi.fn() }
  const props = { connected: true, saved, draftBackend, onBackendChange: vi.fn(), view, admission: null,
    resultEvent: undefined as CoreEvent | undefined, requestSnapshot: vi.fn() }
  const rendered = render(<HiveExecutionBackendSettings {...props} />)
  return { invoke, props, rendered }
}

afterEach(() => {
  cleanup()
  Reflect.deleteProperty(window, 'evohime')
})

describe('Hive Codex executor settings', () => {
  it('uses the canonical model slug and waits for a new Core acknowledgement and snapshot', async () => {
    const { invoke, props, rendered } = setup()
    const model = screen.getByRole('combobox', { name: 'Модель Codex Улья' })
    fireEvent.change(model, { target: { value: 'canonical-two' } })
    fireEvent.change(screen.getByRole('combobox', { name: 'Рассуждения Codex Улья' }), { target: { value: 'xhigh' } })
    fireEvent.click(screen.getByRole('button', { name: 'Применить исполнителя' }))
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('core.setHiveSetting', {
      key: 'hive_execution_backend', value: JSON.stringify({ backend: 'codex_cli', model: 'canonical-two', reasoning_effort: 'xhigh' })
    }))
    expect(invoke.mock.calls.some((call) => call[0] === 'codex.selectModel')).toBe(false)
    expect(screen.queryByText('Исполнитель Улья сохранён')).toBeNull()
    const ack = event(2, true)
    rendered.rerender(<HiveExecutionBackendSettings {...props} resultEvent={ack} />)
    await waitFor(() => expect(props.requestSnapshot).toHaveBeenCalled())
    expect(screen.queryByText('Исполнитель Улья сохранён')).toBeNull()
    rendered.rerender(<HiveExecutionBackendSettings {...props} resultEvent={ack}
      saved={{ backend: 'codex_cli', model: 'canonical-two', effort: 'xhigh' }} />)
    expect(await screen.findByText('Исполнитель Улья сохранён')).toBeTruthy()
  })

  it('reports the rejected request without claiming the executor changed', async () => {
    const { invoke, props, rendered } = setup()
    const apply = screen.getByRole('button', { name: 'Применить исполнителя' })
    await waitFor(() => expect((apply as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(apply)
    await waitFor(() => expect(invoke).toHaveBeenCalled())
    rendered.rerender(<HiveExecutionBackendSettings {...props} resultEvent={event(2, false)} />)
    expect((await screen.findByRole('alert')).textContent).toContain('Core отклонил исполнителя Улья.')
    expect(screen.queryByText('Исполнитель Улья сохранён')).toBeNull()
  })

  it('ignores a stale acknowledgement from before the Apply action', async () => {
    const { props, rendered } = setup()
    const old = event(5, true)
    rendered.rerender(<HiveExecutionBackendSettings {...props} resultEvent={old} />)
    const apply = screen.getByRole('button', { name: 'Применить исполнителя' })
    await waitFor(() => expect((apply as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(apply)
    rendered.rerender(<HiveExecutionBackendSettings {...props} resultEvent={old} />)
    expect(props.requestSnapshot).not.toHaveBeenCalled()
    expect(screen.queryByText('Исполнитель Улья сохранён')).toBeNull()
  })

  it('returning to API does not modify global or stored API/Codex model choices', async () => {
    const { invoke } = setup({ backend: 'codex_cli', model: 'canonical-one', effort: 'medium' }, 'model_gateway')
    fireEvent.click(screen.getByRole('button', { name: 'Применить исполнителя' }))
    await waitFor(() => expect(invoke).toHaveBeenCalledWith('core.setHiveSetting', {
      key: 'hive_execution_backend', value: JSON.stringify({ backend: 'model_gateway' })
    }))
    expect(invoke).toHaveBeenCalledTimes(1)
  })

  it('does not present unavailable or unobserved account limits as zero', () => {
    const status = codexStatus()
    expect(observedHiveCodexLimits(status)[0]?.primary?.remainingPercent).toBe(70)
    expect(observedHiveCodexLimits({ ...status, lastUpdatedMs: null })).toEqual([])
    expect(observedHiveCodexLimits({ ...status, loggedIn: false })).toEqual([])
    expect(observedHiveCodexLimits({ ...status, error: 'unavailable' })).toEqual([])
    expect(observedHiveCodexLimits({ ...status, rateLimits: [{ ...status.rateLimits[0]!,
      primary: { remainingPercent: -1, usedPercent: 101, resetsAt: null, windowDurationMins: null } }] })).toEqual([])
  })
})
