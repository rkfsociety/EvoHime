// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { ConnectionState } from '../src/shared/api'
import { STARTUP_PROBLEM_STABLE_MS, STARTUP_READY_STABLE_MS, useStartupPresentation } from '../src/renderer/src/startup-presentation'

type Snapshot = { connection: ConnectionState; ready: boolean }
function setup() {
  return renderHook(({ connection, ready }: Snapshot) => useStartupPresentation(connection, ready), {
    initialProps: { connection: 'starting', ready: false } as Snapshot
  })
}
const advance = (ms: number) => act(() => vi.advanceTimersByTime(ms))
beforeEach(() => vi.useFakeTimers())
afterEach(() => { cleanup(); vi.useRealTimers() })

describe('stable startup presentation', () => {
  it('keeps one label through short recovery phases and transient ready', () => {
    const { result, rerender } = setup()
    for (const connection of ['connecting', 'degraded', 'reconnecting', 'replaying', 'state-gap', 'resyncing'] as const) {
      rerender({ connection, ready: false })
      advance(100)
      expect(result.current).toEqual({ everConnected: false, displayConnection: 'starting' })
    }
    rerender({ connection: 'connected', ready: true })
    advance(STARTUP_READY_STABLE_MS - 1)
    rerender({ connection: 'reconnecting', ready: false })
    advance(STARTUP_READY_STABLE_MS)
    expect(result.current.everConnected).toBe(false)
    rerender({ connection: 'connected', ready: true })
    advance(STARTUP_READY_STABLE_MS)
    expect(result.current).toEqual({ everConnected: true, displayConnection: 'connected' })
    rerender({ connection: 'degraded', ready: false })
    expect(result.current).toEqual({ everConnected: true, displayConnection: 'degraded' })
  })

  it('does not hide persistent or terminal connection errors', () => {
    const { result, rerender } = setup()
    rerender({ connection: 'degraded', ready: false })
    advance(STARTUP_PROBLEM_STABLE_MS - 1)
    expect(result.current.displayConnection).toBe('starting')
    advance(1)
    expect(result.current.displayConnection).toBe('degraded')
    rerender({ connection: 'state-gap', ready: false })
    expect(result.current.displayConnection).toBe('starting')
    rerender({ connection: 'degraded', ready: false })
    expect(result.current.displayConnection).toBe('starting')
    advance(STARTUP_PROBLEM_STABLE_MS)
    expect(result.current.displayConnection).toBe('degraded')
    rerender({ connection: 'fatal', ready: false })
    expect(result.current.displayConnection).toBe('fatal')
    rerender({ connection: 'version-mismatch', ready: false })
    expect(result.current.displayConnection).toBe('version-mismatch')
  })

  it('does not reveal the shell while providers or identity are still loading', () => {
    const { result, rerender } = setup()
    rerender({ connection: 'connected', ready: false })
    advance(5_000)
    expect(result.current).toEqual({ everConnected: false, displayConnection: 'starting' })
  })
})
