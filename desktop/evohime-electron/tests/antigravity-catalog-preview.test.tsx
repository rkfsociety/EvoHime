// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { AntigravityCatalogPreview, antigravityCatalogPosition } from '../src/renderer/src/AntigravityCatalogPreview'

afterEach(() => {
  cleanup()
  Reflect.deleteProperty(window, 'evohime')
})

describe('Antigravity catalog preview', () => {
  it('clamps the popup inside a narrow vertical viewport and opens upwards at the bottom composer',()=>{
    expect(antigravityCatalogPosition({left:310,top:850,bottom:880},360,900)).toEqual({left:8,width:344,maxHeight:560,bottom:56})
    expect(antigravityCatalogPosition({left:12,top:16,bottom:46},360,900)).toEqual({left:8,width:344,maxHeight:560,top:52})
  })
  it('shows the full exact catalog ID and Core execution block without starting a task', async () => {
    const exactId = `catalog.model.${'x'.repeat(96)}`
    const invoke = vi.fn(async () => ({ ok: true, value: {
      installed: true, cli_version: '1.6.5', models: [{ id: exactId }],
      catalog_digest: 'a'.repeat(64), catalog_kind: 'flat_cli',
      acp_protocol_version: null, probe_error: null, execution_available: false,
      execution_block_reason: 'antigravity_execution_policy_unverified'
    } }))
    Object.defineProperty(window, 'evohime', { configurable: true, value: { v1: { invoke } } })
    render(<AntigravityCatalogPreview connected contextKey="project-chat" />)
    expect(invoke).not.toHaveBeenCalled()
    expect(screen.getByRole('button',{name:'Antigravity CLI'}).closest('.antigravity-catalog-preview')).toBeTruthy()
    expect(screen.getAllByRole('button')).toHaveLength(1)
    expect(screen.queryByLabelText('Статус нативного исполнения')).toBeNull()
    fireEvent.click(screen.getByRole('button',{name:'Antigravity CLI'}))
    expect(screen.getAllByRole('button')).toHaveLength(2)
    expect(screen.getByText('Предпросмотр каталога: выбор ID ничего не запускает, не отправляет prompt и не меняет модель чата.')).toBeTruthy()
    fireEvent.click(screen.getByText('Проверить и показать модели'))
    await waitFor(() => expect(invoke).toHaveBeenCalledExactlyOnceWith('core.antigravityProbe', {}))
    const preview = await screen.findByLabelText('Предпросмотр модели Antigravity')
    fireEvent.change(preview, { target: { value: exactId } })
    expect(screen.getByLabelText('Полный точный ID CLI').textContent).toBe(exactId)
    const executionStatus = screen.getByLabelText('Статус нативного исполнения')
    expect(executionStatus.textContent).toContain('Core сообщил: исполнение недоступно.')
    expect(executionStatus.textContent).toContain('antigravity_execution_policy_unverified')
    expect(executionStatus.textContent).toContain('Разовое native-authority подтверждение не запрашивается')
    expect(screen.getAllByRole('button')).toHaveLength(2)
    fireEvent.keyDown(document,{key:'Escape'})
    expect(screen.queryByLabelText('Статус нативного исполнения')).toBeNull()
    expect(screen.getAllByRole('button')).toHaveLength(1)
    expect(invoke).toHaveBeenCalledTimes(1)
  })
})
