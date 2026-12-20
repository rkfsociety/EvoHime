import { describe, expect, it, vi } from 'vitest'
import { confirmCoreRestart, missingSupervisorContext, SupervisorRecovery } from '../src/main/ipc/supervisor-recovery'

describe('supervisor recovery', () => {
  it('recovers missing context only when a supervisor is expected', () => {
    expect(missingSupervisorContext(true, { developerLaunch: true })).toBe(true)
    expect(missingSupervisorContext(true, { developerLaunch: false })).toBe(true)
    expect(missingSupervisorContext(false, { developerLaunch: true })).toBe(false)
    expect(missingSupervisorContext(true, { developerLaunch: false, supervisorPid: 42 })).toBe(false)
  })
  it('allows one attempt at a time and backs off even after failure', async () => {
    let now = 0
    const recovery = new SupervisorRecovery(100, () => now)
    let complete!: (value: boolean) => void
    const restart = vi.fn(() => new Promise<boolean>((resolve) => { complete = resolve }))
    const first = recovery.attempt(restart)
    const joined = recovery.attempt(restart)
    await Promise.resolve()
    complete(false)
    expect(await first).toBe(false)
    expect(await joined).toBe(false)
    expect(await recovery.attempt(restart)).toBeNull()
    now = 100
    expect(recovery.canAttempt).toBe(true)
    recovery.stop()
    expect(await recovery.attempt(restart)).toBeNull()
    expect(restart).toHaveBeenCalledTimes(1)
  })

  it('applies an explicit settings restart after an automatic restart', async () => {
    const recovery = new SupervisorRecovery()
    let complete!: (value: boolean) => void
    const automatic = recovery.attempt(() => new Promise<boolean>((resolve) => { complete = resolve }))
    const restart = vi.fn(async () => true)
    const explicit = recovery.attempt(restart, true)
    await Promise.resolve()
    expect(restart).not.toHaveBeenCalled()
    complete(true)
    expect(await automatic).toBe(true)
    expect(await explicit).toBe(true)
    expect(restart).toHaveBeenCalledOnce()
  })

  it('reports a failed handshake and invokes failure handling', async () => {
    const failure = vi.fn()
    expect(await confirmCoreRestart(Promise.resolve(false), failure)).toBe(false)
    expect(failure).toHaveBeenCalledOnce()
    expect(await confirmCoreRestart(Promise.resolve(true), failure)).toBe(true)
    expect(failure).toHaveBeenCalledOnce()
  })
})
