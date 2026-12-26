import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, expect, it, vi } from 'vitest'

import {
  classifyShellAccessError,
  preflightStandaloneApply,
  SHELL_FILE_ACCESS_DENIED,
  SHELL_FILE_CHECK_CANCELLED,
  SHELL_FILE_IN_USE,
  SHELL_FILE_UNAVAILABLE
} from '../src/main/updater-install-preflight'

describe('standalone updater early shell preflight', () => {
  it('distinguishes missing, sharing, permissions and other errors without guessing ownership', () => {
    expect(classifyShellAccessError({ code: 'ENOENT' })).toBe('missing')
    expect(classifyShellAccessError({ code: 'EBUSY' })).toBe('sharing')
    expect(classifyShellAccessError({ code: 'ETXTBSY' })).toBe('sharing')
    expect(classifyShellAccessError({ code: 'EACCES' })).toBe('denied')
    expect(classifyShellAccessError({ code: 'EPERM' })).toBe('denied')
    expect(classifyShellAccessError({ code: 'EIO' })).toBe('unavailable')
    expect(classifyShellAccessError(new Error('unknown'))).toBe('unavailable')
  })

  it('gives a legitimate handoff time to release the shell and then allows apply', async () => {
    const probe = vi.fn<() => Promise<'sharing' | 'denied' | 'ready'>>()
      .mockResolvedValueOnce('sharing').mockResolvedValueOnce('denied').mockResolvedValue('ready')
    const sleep = vi.fn(async (_ms: number) => {})
    await expect(preflightStandaloneApply('/install', { probe, sleep })).resolves.toBeNull()
    expect(probe).toHaveBeenCalledTimes(3)
    expect(sleep.mock.calls).toEqual([[250], [250]])
  })

  it('bounds a persistent sharing violation and keeps a distinct permission failure', async () => {
    const sharing = vi.fn(async () => 'sharing' as const)
    const sleep = vi.fn(async (_ms: number) => {})
    const blocked = await preflightStandaloneApply('/install', { probe: sharing, sleep, attempts: 1000 })
    expect(blocked?.message).toBe(SHELL_FILE_IN_USE)
    expect(sharing).toHaveBeenCalledTimes(40)
    expect(sleep).toHaveBeenCalledTimes(39)
    const denied = await preflightStandaloneApply('/install', {
      probe: async () => 'denied', sleep, attempts: 2
    })
    expect(denied?.message).toBe(SHELL_FILE_ACCESS_DENIED)
  })

  it('allows missing bootstrap and fails other filesystem errors without retry', async () => {
    const sleep = vi.fn(async (_ms: number) => {})
    await expect(preflightStandaloneApply('/install', { probe: async () => 'missing', sleep })).resolves.toBeNull()
    await expect(preflightStandaloneApply('/install', { probe: async () => 'unavailable', sleep }))
      .resolves.toMatchObject({ message: SHELL_FILE_UNAVAILABLE })
    expect(sleep).not.toHaveBeenCalled()
  })

  it('never applies after the standalone window is closing', async () => {
    let closed = false
    const probe = vi.fn(async () => { closed = true; return 'ready' as const })
    const sleep = vi.fn(async (_ms: number) => {})
    await expect(preflightStandaloneApply('/install', { probe, sleep, isCancelled: () => closed }))
      .resolves.toMatchObject({ message: SHELL_FILE_CHECK_CANCELLED })
    expect(sleep).not.toHaveBeenCalled()
  })

  it('rejects a nonregular shell entry rather than opening it', async () => {
    const root = await mkdtemp(join(tmpdir(), 'evohime-shell-nonregular-'))
    try {
      const file = join(root, 'EvoHime.exe')
      await mkdir(file)
      await expect(preflightStandaloneApply(root)).resolves.toMatchObject({ message: SHELL_FILE_UNAVAILABLE })
      await rm(file, { recursive: true })
      // Windows file-symlink creation can require developer mode or higher
      // privileges; the directory fixture above is portable.
      if (process.platform !== 'win32') {
        const target = join(root, 'other-file')
        await writeFile(target, 'unchanged')
        await symlink(target, file)
        await expect(preflightStandaloneApply(root)).resolves.toMatchObject({ message: SHELL_FILE_UNAVAILABLE })
        expect(await readFile(target, 'utf8')).toBe('unchanged')
      }
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })

  it('uses a non-creating, non-truncating access probe for the actual fixture', async () => {
    const root = await mkdtemp(join(tmpdir(), 'evohime-shell-preflight-'))
    try {
      const file = join(root, 'EvoHime.exe')
      await expect(preflightStandaloneApply(root)).resolves.toBeNull()
      await expect(readFile(file)).rejects.toMatchObject({ code: 'ENOENT' })
      const expected = Buffer.from([0x4d, 0x5a, 0x00, 0xff])
      await writeFile(file, expected)
      await expect(preflightStandaloneApply(root)).resolves.toBeNull()
      expect(await readFile(file)).toEqual(expected)
    } finally {
      await rm(root, { recursive: true, force: true })
    }
  })
})
