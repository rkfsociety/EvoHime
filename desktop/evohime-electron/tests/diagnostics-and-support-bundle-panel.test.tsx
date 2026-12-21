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
  it('checks module compatibility and shows installed and available versions', async () => {
    const invoke = vi.fn((command: string) => {
      if (command === 'update.getStatus') {
        return Promise.resolve({
          ok: true,
          value: {
            phase: 'idle',
            blocking: false,
            message: '',
            detail: '',
            steps: [],
            installedModules: { core: '0.0.000522', 'ui-bundle': '0.0.0225' },
            remoteCommit: null,
            branch: 'main',
            error: null,
            checkedAtMs: null,
            downloadProgress: null,
            restartRequired: false
          }
        })
      }
      if (command === 'update.check') {
        return Promise.resolve({
          ok: true,
          value: {
            phase: 'available',
            blocking: false,
            message: 'Доступны обновления модулей.',
            detail: '',
            steps: [],
            installedModules: { core: '0.0.000522', 'ui-bundle': '0.0.0225' },
            remoteCommit: 'abc1234',
            branch: 'main',
            error: null,
            checkedAtMs: Date.now(),
            downloadProgress: null,
            availableModules: ['core'],
            availableModuleVersions: { core: '0.0.000523' },
            restartRequired: false
          }
        })
      }
      return Promise.resolve({ ok: true, value: {} })
    })
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal: vi.fn(), pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })

    render(<DiagnosticsAndSupportBundlePanel connection="connected" events={[]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Проверить совместимость' }))

    expect(invoke).toHaveBeenCalledWith('update.check', {})
    expect(await screen.findByText(/доступно обновлений модулей/i)).toBeTruthy()
    expect(screen.getByText('0.0.000522 → 0.0.000523')).toBeTruthy()
  })

  it('does not report modules as current when the compatibility check fails', async () => {
    const invoke = vi.fn((command: string) => Promise.resolve({
      ok: true,
      value: command === 'update.check'
        ? {
            phase: 'failed',
            blocking: false,
            message: 'Проверка версий не удалась.',
            detail: '',
            steps: [],
            installedModules: { core: '0.0.000522' },
            remoteCommit: null,
            branch: 'main',
            error: 'Не удалось связаться с каталогом обновлений.',
            checkedAtMs: Date.now(),
            downloadProgress: null,
            restartRequired: false
          }
        : {
            phase: 'idle',
            blocking: false,
            message: '',
            detail: '',
            steps: [],
            installedModules: { core: '0.0.000522' },
            remoteCommit: null,
            branch: 'main',
            error: null,
            checkedAtMs: null,
            downloadProgress: null,
            restartRequired: false
          }
    }))
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal: vi.fn(), pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })

    render(<DiagnosticsAndSupportBundlePanel connection="connected" events={[]} />)

    await userEvent.click(await screen.findByRole('button', { name: 'Проверить совместимость' }))

    expect((await screen.findByRole('alert')).textContent).toContain('Не удалось связаться с каталогом обновлений.')
    expect(screen.queryByText('Проверка завершена: установленные модули актуальны.')).toBeNull()
  })

  it('sends the redacted bundle only after explicit confirmation', async () => {
    const invoke = vi.fn().mockResolvedValue({ ok: true, value: { url: 'https://github.com/rkfsociety/EvoHime/issues/2' } })
    const openExternal = vi.fn().mockResolvedValue(true)
    const api = { apiVersion: 1, invoke, subscribe: () => () => {}, writeClipboardText: vi.fn(), openExternal, pathForFile: () => '' } as unknown as EvoHimeApiV1
    Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
    vi.spyOn(window, 'confirm').mockReturnValue(true)

    render(<DiagnosticsAndSupportBundlePanel connection="connected" events={[{ eventType: 'diagnostics.snapshot', payload: '{}' } as CoreEvent]} />)
    await userEvent.click(screen.getByRole('button', { name: 'Отправить в GitHub issue' }))

    expect(invoke).toHaveBeenCalledWith('shell.submitDiagnostics', {})
    expect(openExternal).toHaveBeenCalledWith('https://github.com/rkfsociety/EvoHime/issues/2')
    expect(screen.getByRole('alert').textContent).toContain('Issue создан и открыт')
  })
})
