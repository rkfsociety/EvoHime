// @vitest-environment jsdom

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'

import type { CoreEvent, EvoHimeApiV1 } from '../src/shared/api'
import { DiagnosticsAndSupportBundlePanel } from '../src/renderer/src/DiagnosticsAndSupportBundlePanel'

afterEach(() => {
  cleanup()
  delete (window as unknown as { evohime?: unknown }).evohime
})

describe('diagnostics and support bundle panel', () => {
  it('uses the shared updater to check module versions', async () => {
    const status = {
      phase: 'available', installedModules: { core: '0.0.000866' },
      availableModules: ['core'], availableModuleVersions: { core: '0.0.000867' }
    }
    const invoke = vi.fn().mockResolvedValue({ ok: true, value: status })
    const onUpdate = vi.fn()
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal: vi.fn(), pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
    render(<DiagnosticsAndSupportBundlePanel connection="connected" events={[]} onUpdate={onUpdate} />)
    await userEvent.click(screen.getByRole('button', { name: 'Проверить совместимость' }))
    expect(invoke).toHaveBeenCalledWith('update.check', {})
    expect(onUpdate).toHaveBeenCalledWith(status)
    expect((await screen.findByRole('alert')).textContent).toContain('доступны обновления модулей')
  })

  it('shows a failed compatibility check accurately', async () => {
    const invoke = vi.fn().mockResolvedValue({ ok: true, value: { phase: 'failed', error: 'Каталог недоступен', availableModules: ['core'] } })
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal: vi.fn(), pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
    render(<DiagnosticsAndSupportBundlePanel connection="connected" events={[]} />)
    await userEvent.click(screen.getByRole('button', { name: 'Проверить совместимость' }))
    expect((await screen.findByRole('alert')).textContent).toContain('Каталог недоступен')
  })

  it('requests an application report without sending empty optional identifiers', async () => {
    const invoke = vi.fn().mockResolvedValue({ ok: true, value: {} })
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal: vi.fn(), pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
    render(<DiagnosticsAndSupportBundlePanel connection="connected" events={[]} />)
    invoke.mockClear()
    await userEvent.click(screen.getByText('Дополнительные сведения и отправка'))
    await userEvent.click(screen.getByRole('button', { name: 'Обновить preview' }))
    expect(invoke).toHaveBeenCalledWith('core.createDiagnosticsSnapshot', { maxEventCount: 200, maxLogBytes: 65536 })
  })

  it('saves retained history without a selected chat or Core connection', async () => {
    const invoke = vi.fn().mockResolvedValue({ ok: true, value: { cancelled: false, path: 'report.zip' } })
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal: vi.fn(), pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
    render(<DiagnosticsAndSupportBundlePanel connection="degraded" events={[]} />)
    await userEvent.selectOptions(screen.getByLabelText('Период отчёта'), '168')
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить диагностический отчёт' }))
    expect(invoke).toHaveBeenCalledWith('shell.exportDiagnostics', { hours: 168 })
    expect(invoke).not.toHaveBeenCalledWith('shell.submitDiagnostics', {})
    expect((await screen.findByRole('alert')).textContent).toContain('report.zip')
  })

  it('sends the redacted bundle only after explicit confirmation', async () => {
    const invoke = vi.fn().mockResolvedValue({ ok: true, value: { url: 'https://github.com/rkfsociety/EvoHime/issues/2' } })
    const openExternal = vi.fn().mockResolvedValue(true)
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal, pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
    vi.spyOn(window, 'confirm').mockReturnValue(true)

    render(<DiagnosticsAndSupportBundlePanel connection="connected" events={[{ eventType: 'diagnostics.snapshot', payload: '{}' } as CoreEvent]} />)
    await userEvent.click(screen.getByText('Дополнительные сведения и отправка'))
    await userEvent.click(screen.getByRole('button', { name: 'Отправить в GitHub issue' }))

    expect(invoke).toHaveBeenCalledWith('shell.submitDiagnostics', {})
    expect(openExternal).toHaveBeenCalledWith('https://github.com/rkfsociety/EvoHime/issues/2')
    expect(screen.getByRole('alert').textContent).toContain('Issue создан и открыт')
  })
})
