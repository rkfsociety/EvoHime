// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { AntigravityCatalogPreview } from '../src/renderer/src/AntigravityCatalogPreview'

afterEach(() => {
  cleanup()
  Reflect.deleteProperty(window, 'evohime')
})

describe('Antigravity catalog preview', () => {
  it('probes only on explicit click and never changes the active backend or starts a task', async () => {
    const invoke = vi.fn(async () => ({ ok: true, value: {
      installed: true, cli_version: '1.6.5', models: [{ id: 'gemini-carbon-medium' }],
      catalog_digest: 'a'.repeat(64), catalog_kind: 'flat_cli',
      acp_protocol_version: null, probe_error: null, execution_available: false,
      execution_block_reason: 'antigravity_execution_policy_unverified'
    } }))
    Object.defineProperty(window, 'evohime', { configurable: true, value: { v1: { invoke } } })
    render(<AntigravityCatalogPreview connected contextKey="project-chat" />)
    expect(invoke).not.toHaveBeenCalled()
    fireEvent.click(screen.getByText('Antigravity CLI'))
    fireEvent.click(screen.getByText('Проверить и показать модели'))
    await waitFor(() => expect(invoke).toHaveBeenCalledExactlyOnceWith('core.antigravityProbe', {}))
    const preview = await screen.findByLabelText('Предпросмотр модели Antigravity')
    fireEvent.change(preview, { target: { value: 'gemini-carbon-medium' } })
    expect(screen.getByText('Исполнение пока недоступно')).toBeTruthy()
    expect(screen.getByText(/Идентификатор CLI: gemini-carbon-medium/)).toBeTruthy()
    expect(invoke).toHaveBeenCalledTimes(1)
  })
})
