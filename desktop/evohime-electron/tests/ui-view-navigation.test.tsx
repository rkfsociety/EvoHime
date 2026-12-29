// @vitest-environment jsdom
import { act, cleanup, render, renderHook, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { EvoHimeApiV1, ShellEvent, UiViewRequest, UiViewTarget } from '../src/shared/api'
import { canNavigateUiView, matchesUiView, parseUiViewRequest, UiViewPresented, useUiViewNavigation, type UiViewSnapshot } from '../src/renderer/src/ui-view-navigation'

const CHAT = 'local-assistant-chat-12345678-1234-4234-8234-123456789abc'
const WORKSPACE = String.raw`C:\work\repo`
const snapshot: UiViewSnapshot = { view: 'chat', chatId: CHAT, workspace: WORKSPACE, auxPanel: null,
  settingsOpen: false, settingsTab: 'appearance', protectedState: false, composerSafe: true }
function request(target: UiViewTarget, generation = '12345678-1234-4234-8234-123456789abd'): UiViewRequest {
  return { operationId: '12345678-1234-4234-8234-123456789abc', viewGeneration: generation,
    expiresAtMs: Date.now() + 5000, target }
}
function setup(chats: unknown[] = []) {
  let listener: ((event: ShellEvent) => void) | null = null
  const invoke = vi.fn(async (command: string) => command === 'chat.listAll'
    ? { ok: true, value: chats } : { ok: true, value: { accepted: true } })
  const api = { invoke, subscribe: (receive: (event: ShellEvent) => void) => {
    listener = receive; return () => { listener = null }
  } } as unknown as Pick<EvoHimeApiV1, 'invoke' | 'subscribe'>
  return { api, invoke, emit: (req: UiViewRequest) => { listener?.({ kind: 'ui-view-request', request: req }) } }
}
beforeEach(() => { vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible'); vi.spyOn(document, 'hasFocus').mockReturnValue(true) })
afterEach(() => { cleanup(); vi.restoreAllMocks() })

describe('owner-only typed UI presentation', () => {
  it('accepts only finite targets and exact bounded ordinary chat identity', () => {
    expect(parseUiViewRequest(request({ view: 'chat_context', chatId: CHAT }))).not.toBeNull()
    for (const target of [{ view: 'provider' }, { view: 'settings', tab: 'provider' },
      { view: 'chat', chatId: 'raw-chat' }, { view: 'hive', chatId: CHAT }, { view: 'chat_summary' }]) {
      expect(parseUiViewRequest({ ...request({ view: 'hive' }), target })).toBeNull()
    }
    expect(parseUiViewRequest({ ...request({ view: 'hive' }), viewGeneration: 'old' })).toBeNull()
  })
  it('requires a clean composer or an untouched remotely presented pane, never modal or unsafe aux', () => {
    expect(canNavigateUiView(snapshot, false)).toBe(true)
    expect(canNavigateUiView({ ...snapshot, composerSafe: false }, true)).toBe(false)
    expect(canNavigateUiView({ ...snapshot, protectedState: true }, true)).toBe(false)
    expect(canNavigateUiView({ ...snapshot, settingsOpen: true }, true)).toBe(false)
    expect(canNavigateUiView({ ...snapshot, view: 'hive' }, false)).toBe(false)
    expect(canNavigateUiView({ ...snapshot, view: 'hive' }, true)).toBe(true)
    expect(canNavigateUiView({ ...snapshot, auxPanel: 'browser' }, true)).toBe(false)
    expect(matchesUiView({ ...snapshot, settingsOpen: true, settingsTab: 'provider' }, { view: 'settings' })).toBe(false)
  })
  it('acknowledges exact application only after matching rendered marker, and never starts tasks or selects workspace', async () => {
    const { api, invoke, emit } = setup()
    const apply = vi.fn()
    const req = request({ view: 'hive' })
    const { result, rerender } = renderHook(({ state }: { state: UiViewSnapshot }) =>
      useUiViewNavigation(api, state, apply), { initialProps: { state: snapshot } })
    act(() => emit(req))
    await waitFor(() => expect(apply).toHaveBeenCalledWith(req.target))
    expect(invoke).not.toHaveBeenCalled()
    rerender({ state: { ...snapshot, view: 'hive' } })
    expect(invoke).not.toHaveBeenCalled()
    act(() => result.current.presented(req))
    expect(invoke).toHaveBeenCalledWith('uiView.ack', {
      operationId: req.operationId, viewGeneration: req.viewGeneration, target: req.target, outcome: 'applied'
    })
    act(() => emit(req))
    expect(invoke).toHaveBeenCalledTimes(1)
  })
  it('blocks a draft or an exact chat outside the selected workspace and never applies it', async () => {
    const first = setup()
    const apply = vi.fn()
    const req = request({ view: 'scheduled' })
    const hook = renderHook(() => useUiViewNavigation(first.api, { ...snapshot, composerSafe: false }, apply))
    act(() => first.emit(req))
    expect(first.invoke).toHaveBeenCalledWith('uiView.ack', expect.objectContaining({ outcome: 'blocked' }))
    expect(apply).not.toHaveBeenCalled()
    hook.unmount()
    const second = setup([{ id: CHAT, workspacePath: String.raw`C:\work\other` }])
    const target = request({ view: 'chat_summary', chatId: CHAT })
    renderHook(() => useUiViewNavigation(second.api, snapshot, apply))
    act(() => second.emit(target))
    await waitFor(() => expect(second.invoke).toHaveBeenCalledWith('uiView.ack', expect.objectContaining({ outcome: 'blocked' })))
    expect(apply).not.toHaveBeenCalled()
    expect(second.invoke.mock.calls.map(([command]) => command)).toEqual(['chat.listAll', 'uiView.ack'])
  })
  it('ignores a mismatched receipt and refuses an expired or locally superseded view', async () => {
    const { api, invoke, emit } = setup()
    const req = request({ view: 'operations' })
    const apply = vi.fn()
    const { result, rerender } = renderHook(({ state }: { state: UiViewSnapshot }) =>
      useUiViewNavigation(api, state, apply), { initialProps: { state: snapshot } })
    act(() => emit(req))
    await waitFor(() => expect(apply).toHaveBeenCalledTimes(1))
    act(() => result.current.presented(request({ view: 'operations' }, '12345678-1234-4234-8234-123456789abe')))
    expect(invoke).not.toHaveBeenCalled()
    rerender({ state: { ...snapshot, view: 'operations' } })
    act(() => window.dispatchEvent(new Event('beforeinput')))
    act(() => result.current.presented(req))
    expect(invoke).toHaveBeenCalledWith('uiView.ack', expect.objectContaining({ outcome: 'stale' }))
    const expired = { ...request({ view: 'hive' }, '12345678-1234-4234-8234-123456789abf'), expiresAtMs: Date.now() - 1 }
    act(() => emit(expired))
    expect(invoke).toHaveBeenCalledWith('uiView.ack', expect.objectContaining({ outcome: 'stale' }))
    expect(apply).toHaveBeenCalledTimes(1)
  })
  it('blocks while local text composition or a fresh input event may still be committing', () => {
    const { api, invoke, emit } = setup()
    const apply = vi.fn()
    renderHook(() => useUiViewNavigation(api, snapshot, apply))
    act(() => window.dispatchEvent(new Event('compositionstart')))
    const req = request({ view: 'scheduled' })
    act(() => emit(req))
    expect(invoke).toHaveBeenCalledWith('uiView.ack', expect.objectContaining({ outcome: 'blocked' }))
    expect(apply).not.toHaveBeenCalled()
  })
  it('retains a settings generation only after the actual appearance tab and accepted ack, then invalidates it on scroll', async () => {
    const { api, invoke, emit } = setup()
    const req = request({ view: 'settings' })
    const apply = vi.fn()
    const { result, rerender } = renderHook(({ state }: { state: UiViewSnapshot }) =>
      useUiViewNavigation(api, state, apply), { initialProps: { state: snapshot } })
    act(() => emit(req))
    await waitFor(() => expect(apply).toHaveBeenCalledWith(req.target))
    rerender({ state: { ...snapshot, settingsOpen: true, settingsTab: 'provider' } })
    expect(result.current.getSettingsPresentation()).toBeNull()
    expect(invoke).not.toHaveBeenCalled()
    rerender({ state: { ...snapshot, settingsOpen: true, settingsTab: 'appearance' } })
    act(() => result.current.presented(req))
    await waitFor(() => expect(result.current.getSettingsPresentation()).toEqual({
      navigationOperationId: req.operationId, viewGeneration: req.viewGeneration
    }))
    act(() => window.dispatchEvent(new Event('scroll')))
    expect(result.current.getSettingsPresentation()).toBeNull()
    rerender({ state: { ...snapshot, settingsOpen: true, settingsTab: 'appearance' } })
    expect(result.current.getSettingsPresentation()).toBeNull()
  })

  it('does not retain an appearance generation after a rejected ack or an intervening protected state', async () => {
    const { api, invoke, emit } = setup()
    const req = request({ view: 'settings' })
    invoke.mockResolvedValueOnce({ ok: true, value: { accepted: false } })
    const apply = vi.fn()
    const { result, rerender } = renderHook(({ state }: { state: UiViewSnapshot }) =>
      useUiViewNavigation(api, state, apply), { initialProps: { state: snapshot } })
    act(() => emit(req))
    await waitFor(() => expect(apply).toHaveBeenCalledWith(req.target))
    rerender({ state: { ...snapshot, settingsOpen: true, settingsTab: 'appearance' } })
    await act(async () => result.current.presented(req))
    expect(result.current.getSettingsPresentation()).toBeNull()

    rerender({ state: snapshot })
    const second = request({ view: 'settings' }, '12345678-1234-4234-8234-123456789abf')
    act(() => emit(second))
    await waitFor(() => expect(apply).toHaveBeenCalledTimes(2))
    rerender({ state: { ...snapshot, settingsOpen: true, settingsTab: 'appearance' } })
    act(() => result.current.presented(second))
    await waitFor(() => expect(result.current.getSettingsPresentation()).not.toBeNull())
    rerender({ state: { ...snapshot, settingsOpen: true, settingsTab: 'appearance', protectedState: true } })
    expect(result.current.getSettingsPresentation()).toBeNull()
    rerender({ state: { ...snapshot, settingsOpen: true, settingsTab: 'appearance' } })
    expect(result.current.getSettingsPresentation()).toBeNull()
  })

  it('presentation marker does not report before the destination is ready', () => {
    const req = request({ view: 'chat_summary', chatId: CHAT })
    const presented = vi.fn()
    const { rerender } = render(<UiViewPresented request={req} ready={false} onPresented={presented} />)
    expect(presented).not.toHaveBeenCalled()
    rerender(<UiViewPresented request={req} ready onPresented={presented} />)
    expect(presented).toHaveBeenCalledWith(req)
  })
})
