import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { EventEmitter } from 'node:events'
import type { spawn } from 'node:child_process'

import { afterEach, describe, expect, it, vi } from 'vitest'

import type { CoreEvent, ShellState } from '../src/shared/api'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import { CodexService, normalizeModels, resolveCodexExecutableForEnvironment } from '../src/main/codex-service'
import { applyCodexModelSelection } from '../src/main/codex-model-selection'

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

describe('Codex CLI model selection', () => {
  it('persists consecutive model selections only after exact Core acknowledgements', async () => {
    const saved: string[] = []
    const sent: Array<{ readonly requestId: string; readonly updateProviderConfig: { readonly envJson: Buffer } }> = []
    const log = vi.fn()
    const identity = { coreInstanceId: 'core-current', sessionEpoch: 7 }
    const client = Object.assign(new EventEmitter(), {
      state: { connection: 'connected' } as ShellState,
      sessionIdentity: identity,
      sendConnectedOnly: vi.fn((command: { requestId: string; updateProviderConfig: { envJson: Buffer } }) => {
        sent.push(command)
        queueMicrotask(() => client.emit('core-event', {
          sequenceId: 0,
          coreInstanceId: identity.coreInstanceId,
          sessionEpoch: identity.sessionEpoch,
          taskId: '',
          eventType: 'provider.config.updated',
          payload: JSON.stringify({ request_id: command.requestId, applied: true }),
          executionEvent: null
        } satisfies CoreEvent))
        return true
      })
    }) as unknown as CorePipeClient
    const dependencies = {
      saveModel: (next: string) => { saved.push(next) },
      client,
      log
    }

    await applyCodexModelSelection('gpt-5.5', dependencies)
    await applyCodexModelSelection('gpt-5.6-sol', dependencies)

    expect(saved).toEqual(['gpt-5.5', 'gpt-5.6-sol'])
    expect(sent.map(command => JSON.parse(command.updateProviderConfig.envJson.toString('utf8')))).toEqual([
      { CODEX_MODEL: 'gpt-5.5' },
      { CODEX_MODEL: 'gpt-5.6-sol' }
    ])
    expect(log).toHaveBeenCalledTimes(2)
  })

  it('does not save when the command is rejected by the IPC queue', async () => {
    let saved = false
    const identity = { coreInstanceId: 'core-current', sessionEpoch: 7 }
    const client = Object.assign(new EventEmitter(), {
      state: { connection: 'connected' } as ShellState,
      sessionIdentity: identity,
      sendConnectedOnly: vi.fn(() => false)
    }) as unknown as CorePipeClient
    await expect(applyCodexModelSelection('gpt-5.6-sol', {
      saveModel: () => { saved = true },
      client,
      log: () => undefined
    })).rejects.toThrow('Команда обновления модели Codex не принята Core.')
    expect(saved).toBe(false)
  })

  it('ignores an old-session acknowledgement after an epoch change drains the command', async () => {
    let saved = false
    const identity = { coreInstanceId: 'core-current', sessionEpoch: 7 }
    let client!: CorePipeClient
    client = Object.assign(new EventEmitter(), {
      state: { connection: 'connected' } as ShellState,
      sessionIdentity: identity,
      sendConnectedOnly: vi.fn((command: { requestId: string }) => {
        queueMicrotask(() => {
          identity.sessionEpoch = 8
          const state = { connection: 'resyncing' } as ShellState
          Object.assign(client, { state })
          client.emit('state', state)
          client.emit('core-event', {
            sequenceId: 0,
            coreInstanceId: 'core-current',
            sessionEpoch: 7,
            taskId: '',
            eventType: 'provider.config.updated',
            payload: JSON.stringify({ request_id: command.requestId, applied: true }),
            executionEvent: null
          } satisfies CoreEvent)
        })
        return true
      })
    }) as unknown as CorePipeClient

    await expect(applyCodexModelSelection('gpt-5.6-sol', {
      saveModel: () => { saved = true },
      client,
      log: () => undefined
    })).rejects.toThrow('Сессия Core изменилась; подтверждение модели Codex не получено.')
    expect(saved).toBe(false)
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
