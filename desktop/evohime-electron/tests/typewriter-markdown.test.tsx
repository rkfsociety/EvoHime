// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { TypewriterMarkdown } from '../src/renderer/src/TypewriterMarkdown'

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('public message typewriter', () => {
  it('reveals only new arrivals, keeps history immediately rendered as Markdown', () => {
    vi.useFakeTimers()
    const now = Date.now()
    const text = '**Готово** — [отчёт](https://example.test/)'
    const view = render(<TypewriterMarkdown text={text} startedAt={now}/>)
    expect(screen.getByRole('button', {name: 'Показать полностью'})).toBeTruthy()
    act(() => vi.advanceTimersByTime(900))
    expect(screen.getByText('Готово').tagName).toBe('STRONG')
    expect(screen.getByText('отчёт').tagName).toBe('A')
    view.unmount()
    render(<TypewriterMarkdown text={text} startedAt={now}/>)
    expect(screen.queryByRole('button', {name: 'Показать полностью'})).toBeNull()
  })
  it('can immediately reveal the complete answer', () => {
    vi.useFakeTimers()
    render(<TypewriterMarkdown text="**Финал**" startedAt={Date.now()}/>)
    fireEvent.click(screen.getByRole('button', {name: 'Показать полностью'}))
    expect(screen.getByText('Финал').tagName).toBe('STRONG')
  })
  it('honors reduced motion', () => {
    vi.stubGlobal('matchMedia', () => ({ matches: true }))
    render(<TypewriterMarkdown text="**История**" startedAt={Date.now()}/>)
    expect(screen.getByText('История').tagName).toBe('STRONG')
    expect(screen.queryByRole('button', {name: 'Показать полностью'})).toBeNull()
  })
})
