import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { EventEmitter } from 'node:events'
import type { spawn } from 'node:child_process'

import { afterEach, describe, expect, it, vi } from 'vitest'

import { CodexService, normalizeModels, resolveCodexExecutableForEnvironment } from '../src/main/codex-service'

const directories: string[] = []

afterEach(() => {
  for (const directory of directories.splice(0)) rmSync(directory, { recursive: true, force: true })
})

describe('Codex CLI installation', () => {
  it('finds the versioned WinGet installation under LocalAppData', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-codex-'))
    directories.push(directory)
    const executable = join(directory, 'OpenAI', 'Codex', 'bin', 'versioned', 'codex.exe')
    mkdirSync(join(executable, '..'), { recursive: true })
    writeFileSync(executable, 'codex')

    expect(resolveCodexExecutableForEnvironment({ LOCALAPPDATA: directory, PATH: '' })).toBe(executable)
  })

  it('keeps the Codex 5.6 family visible when app-server has not published it yet', () => {
    const models = normalizeModels({ data: [{ id: 'gpt-5.5', model: 'gpt-5.5', displayName: 'GPT-5.5', hidden: false }] })

    expect(models.slice(0, 3).map((model) => [model.id, model.displayName])).toEqual([
      ['gpt-5.6-sol', '5.6 Sol'],
      ['gpt-5.6-terra', '5.6 Terra'],
      ['gpt-5.6-luna', '5.6 Luna']
    ])
  })

  it('uses the pinned winget package and reports a bounded failure', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-codex-'))
    directories.push(directory)
    const calls: { file: string; args: readonly string[] }[] = []
    const service = new CodexService(join(directory, 'codex.json'), () => undefined, undefined, async (options) => {
      calls.push({ file: options.file, args: options.args })
      return { code: 1, tail: ['winget unavailable'], raw: [], timedOut: false }
    }, undefined, { LOCALAPPDATA: directory, APPDATA: directory, PATH: '' })

    const status = await service.install()
    expect(calls[0]).toEqual(expect.objectContaining({ file: 'winget' }))
    expect(calls[0]?.args).toContain('OpenAI.Codex')
    expect(calls[0]?.args).toContain('--disable-interactivity')
    expect(status.installing).toBe(false)
    expect(status.error).toContain('Установка Codex CLI не выполнена')
  })
})

describe('Codex app-server lifecycle', () => {
  it('deduplicates initialization, ignores stale child events, and can refresh after failure', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-codex-'))
    directories.push(directory)
    const makeChild = () => {
      const child = new EventEmitter() as EventEmitter & Record<string, unknown>
      const stdout = new EventEmitter() as EventEmitter & { setEncoding: (encoding: string) => void }
      const stderr = new EventEmitter() as EventEmitter & { setEncoding: (encoding: string) => void }
      const writes: Array<{ id?: number; method?: string }> = []
      const initializeResponse: { current: (() => void) | null } = { current: null }
      stdout.setEncoding = () => undefined
      stderr.setEncoding = () => undefined
      const stdin = {
        writable: true,
        write: (line: string) => {
          const request = JSON.parse(line) as { id?: number; method?: string }
          writes.push(request)
          if (request.method === 'initialize') {
            initializeResponse.current = () => stdout.emit('data', `${JSON.stringify({ id: request.id, result: {} })}\n`)
            return true
          }
          const result = request.method === 'model/list' ? { data: [] } : { rateLimitsByLimitId: {} }
          stdout.emit('data', `${JSON.stringify({ id: request.id, result })}\n`)
          return true
        }
      }
      Object.assign(child, { stdin, stdout, stderr, kill: () => true })
      return { child, stdout, writes, initializeResponse }
    }
    const old = makeChild()
    const current = makeChild()
    const children = [old, current]
    let spawnCount = 0
    const spawnProcess = vi.fn(() => children[Math.min(spawnCount++, children.length - 1)]!.child as unknown as ReturnType<typeof spawn>)
    const service = new CodexService(join(directory, 'codex.json'), () => undefined, undefined, undefined, undefined,
      { LOCALAPPDATA: directory, PATH: '' }, spawnProcess as unknown as typeof spawn)

    const first = service.getStatus()
    const concurrent = service.refresh()
    expect(spawnProcess).toHaveBeenCalledTimes(1)
    expect(old.writes.filter(request => request.method === 'initialize')).toHaveLength(1)
    service.dispose()
    expect((await first).available).toBe(false)
    expect((await concurrent).available).toBe(false)

    const retry = service.refresh()
    expect(spawnProcess).toHaveBeenCalledTimes(2)
    old.stdout.emit('data', `${JSON.stringify({ id: 2, error: { message: 'stale response' } })}\n`)
    old.child.emit('error', new Error('stale child error'))
    old.child.emit('close', 1, null)
    current.initializeResponse.current?.()

    expect((await retry).available).toBe(true)
    expect(current.writes.filter(request => request.method === 'initialize')).toHaveLength(1)
    expect(current.writes.filter(request => request.method === 'model/list')).toHaveLength(1)
    expect((await service.refresh()).available).toBe(true)
    expect(spawnProcess).toHaveBeenCalledTimes(2)
    expect(current.writes.filter(request => request.method === 'model/list')).toHaveLength(2)
    service.dispose()
  })
})
