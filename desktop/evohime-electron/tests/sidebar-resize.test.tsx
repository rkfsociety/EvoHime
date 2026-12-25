// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { SidebarResizeHandle, sidebarWidthBounds, useSidebarWidth } from '../src/renderer/src/SidebarResizeHandle'
import { setAppLocale } from '../src/renderer/src/i18n'

const storageKey = 'evohime.sidebar-width.v1'
const initialViewport = Object.getOwnPropertyDescriptor(window, 'innerWidth')
let previousStorage: string | null

function resizeWindow(width: number): void {
  Object.defineProperty(window, 'innerWidth', { value: width, configurable: true, writable: true })
  window.dispatchEvent(new Event('resize'))
}

beforeEach(() => {
  previousStorage = window.localStorage.getItem(storageKey)
  window.localStorage.removeItem(storageKey)
  setAppLocale('ru')
  resizeWindow(1920)
})

afterEach(() => {
  cleanup()
  if (initialViewport) Object.defineProperty(window, 'innerWidth', initialViewport)
  if (previousStorage === null) window.localStorage.removeItem(storageKey)
  else window.localStorage.setItem(storageKey, previousStorage)
  setAppLocale('ru')
})

function Harness() {
  const sidebar = useSidebarWidth()
  return <div style={sidebar.style}>
    <div id="sidebar-projects" />
    <SidebarResizeHandle width={sidebar.width} maxWidth={sidebar.maxWidth} onWidthChange={sidebar.changeWidth} />
  </div>
}

describe('sidebar resize', () => {
  it('keeps current responsive defaults and protects the available workspace', () => {
    expect(sidebarWidthBounds(1920)).toEqual({ defaultWidth: 304, maxWidth: 560 })
    expect(sidebarWidthBounds(1160)).toEqual({ defaultWidth: 288, maxWidth: 560 })
    expect(sidebarWidthBounds(1024)).toEqual({ defaultWidth: 280, maxWidth: 544 })
    expect(sidebarWidthBounds(900)).toEqual({ defaultWidth: 272, maxWidth: 420 })
    expect(sidebarWidthBounds(700)).toEqual({ defaultWidth: 248, maxWidth: 248 })
  })

  it('restores a saved width after restart and after a temporary narrow window', () => {
    window.localStorage.setItem(storageKey, '520')
    const { result, unmount } = renderHook(() => useSidebarWidth())
    expect(result.current.width).toBe(520)
    act(() => resizeWindow(700))
    expect(result.current.width).toBe(248)
    expect(window.localStorage.getItem(storageKey)).toBe('520')
    act(() => resizeWindow(1920))
    expect(result.current.width).toBe(520)
    unmount()
    expect(renderHook(() => useSidebarWidth()).result.current.width).toBe(520)
  })

  it('ignores corrupt persisted values and bounds stale numeric preferences', () => {
    window.localStorage.setItem(storageKey, 'oops')
    const first = renderHook(() => useSidebarWidth())
    expect(first.result.current.width).toBe(304)
    first.unmount()
    window.localStorage.setItem(storageKey, '99999')
    expect(renderHook(() => useSidebarWidth()).result.current.width).toBe(560)
  })

  it('allows keyboard resizing with bounded, accessible values and persistence', () => {
    render(<Harness />)
    const handle = screen.getByRole('separator', { name: 'Ширина боковой панели' })
    expect(handle.getAttribute('aria-orientation')).toBe('vertical')
    expect(handle.getAttribute('aria-valuenow')).toBe('304')
    fireEvent.keyDown(handle, { key: 'ArrowRight' })
    expect(handle.getAttribute('aria-valuenow')).toBe('320')
    expect(window.localStorage.getItem(storageKey)).toBe('320')
    fireEvent.keyDown(handle, { key: 'End' })
    expect(handle.getAttribute('aria-valuenow')).toBe('560')
    fireEvent.keyDown(handle, { key: 'Home' })
    expect(handle.getAttribute('aria-valuenow')).toBe('220')
    fireEvent.keyDown(handle, { key: 'ArrowLeft' })
    expect(handle.getAttribute('aria-valuenow')).toBe('220')
  })

  it('captures pointer dragging, updates the width live, and saves once on release', () => {
    render(<Harness />)
    const handle = screen.getByRole('separator')
    const capture = vi.fn()
    Object.defineProperty(handle, 'setPointerCapture', { value: capture, configurable: true })
    fireEvent.pointerDown(handle, { pointerId: 7, button: 0, isPrimary: true, clientX: 304 })
    expect(capture).toHaveBeenCalledWith(7)
    fireEvent.pointerMove(handle, { pointerId: 7, clientX: 420 })
    expect(handle.getAttribute('aria-valuenow')).toBe('420')
    expect(window.localStorage.getItem(storageKey)).toBeNull()
    fireEvent.pointerUp(handle, { pointerId: 7, clientX: 420 })
    expect(window.localStorage.getItem(storageKey)).toBe('420')
    expect(handle.classList.contains('sidebar__resize--active')).toBe(false)
  })

  it('does not overwrite a wide saved preference by clicking the constrained grip', () => {
    window.localStorage.setItem(storageKey, '520')
    resizeWindow(700)
    render(<Harness />)
    const handle = screen.getByRole('separator')
    Object.defineProperty(handle, 'setPointerCapture', { value: vi.fn(), configurable: true })
    expect(handle.getAttribute('aria-valuenow')).toBe('248')
    fireEvent.pointerDown(handle, { pointerId: 1, button: 0, isPrimary: true, clientX: 248 })
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 248 })
    expect(window.localStorage.getItem(storageKey)).toBe('520')
  })

  it('exposes an English name for the resize control', () => {
    setAppLocale('en')
    render(<Harness />)
    expect(screen.getByRole('separator', { name: 'Sidebar width' })).toBeTruthy()
  })
})
