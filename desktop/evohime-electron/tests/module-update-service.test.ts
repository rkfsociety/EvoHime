import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { beforeEach, describe, expect, it, vi } from 'vitest'

const { spawnMock } = vi.hoisted(() => ({
  spawnMock: vi.fn((_command?: string, _args?: readonly string[], _options?: unknown) => ({
    once: vi.fn((event: string, listener: (code?: number | null, signal?: NodeJS.Signals | null) => void) => {
      if (event === 'spawn') queueMicrotask(() => listener())
      if (event === 'close') queueMicrotask(() => listener(0, null))
    }),
    unref: vi.fn()
  }))
}))

vi.mock('node:child_process', () => ({ spawn: spawnMock }))

import {
  ModuleUpdateService,
  resolveInstalledUpdaterPath,
  shouldApplyBootstrap
} from '../src/main/update/module-update-service'

function mockCheckThenHoldApply(): { close: (code: number | null, signal: NodeJS.Signals | null) => void } {
  let closeApply: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
  spawnMock.mockImplementationOnce(() => ({
    once: vi.fn((event: string, listener: (code?: number | null, signal?: NodeJS.Signals | null) => void) => {
      if (event === 'close') queueMicrotask(() => listener(0, null))
    }),
    unref: vi.fn()
  })).mockImplementationOnce(() => ({
    once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
      if (event === 'close') closeApply = listener
    }),
    unref: vi.fn()
  }))
  return { close: (code, signal) => closeApply?.(code, signal) }
}

describe('ModuleUpdateService', () => {
  beforeEach(() => spawnMock.mockClear())

  it('routes the launch action into apply while a bootstrap shell is missing', () => {
    expect(shouldApplyBootstrap(false, ['shell-host'])).toBe(true)
    expect(shouldApplyBootstrap(true, ['shell-host'])).toBe(false)
    expect(shouldApplyBootstrap(false, [])).toBe(false)
  })

  it('resolves the native worker beside the installed shell', () => {
    expect(resolveInstalledUpdaterPath('C:\\Program Files\\EvoHime'))
      .toBe('C:\\Program Files\\EvoHime\\evohime-updater.exe')
  })

  it('starts the native worker directly with paths kept as separate arguments', async () => {
    let quitForApply = false
    const service = new ModuleUpdateService({
      dataDirectory: 'C:\\data\\EvoHime',
      branch: 'main',
      enabled: true,
      updaterPath: 'C:\\Program Files\\EvoHime\\evohime-updater.exe',
      installDirectory: 'C:\\Program Files\\EvoHime',
      emit: () => {},
      intervalMs: 60_000,
      quitForApply: () => { quitForApply = true }
    })

    await service.prepareComponents(['listener-runtime'])

    expect(spawnMock).toHaveBeenCalledWith(
      'C:\\Program Files\\EvoHime\\evohime-updater.exe',
      ['--apply', '--install-dir', 'C:\\Program Files\\EvoHime', '--wait-pid', String(process.pid), '--relaunch', 'C:\\Program Files\\EvoHime\\EvoHime.exe', '--health-file', 'C:\\data\\EvoHime\\update-state\\health.json', '--handoff-id', expect.any(String)],
      expect.objectContaining({
        detached: true,
        windowsHide: true,
        shell: false,
        stdio: ['ignore', 'ignore', 'pipe']
      })
    )
    expect(quitForApply).toBe(false)
  })

  it('does not acknowledge detached bootstrap failure on startup; explicit Retry sends the acknowledgement', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-bootstrap-failure-'))
    let service: ModuleUpdateService | undefined
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'failed',
        message: 'Самообновление не завершилось',
        available: []
      }))
      service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000
      })
      await expect(service.runLaunchGate()).resolves.toBe('failed')
      expect(spawnMock.mock.calls[0]?.[1]).toEqual(['--check', '--install-dir', join(root, 'install')])
      expect(service.status.phase).toBe('failed')

      writeFileSync(join(state, 'updater.json'), JSON.stringify({ phase: 'ready', available: [] }))
      await expect(service.runLaunchGate(true)).resolves.toBe('continue')
      expect(spawnMock.mock.calls[1]?.[1]).toEqual(['--check', '--install-dir', join(root, 'install'), '--retry-bootstrap'])
      expect(spawnMock.mock.calls.map(call => call[1]?.[0])).toEqual(['--check', '--check'])
    } finally {
      service?.stop()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('does not spawn an apply worker until standalone shell access is confirmed; Retry rechecks', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-early-shell-access-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'available',
        available: [{ module: 'shell-host', installed: '1', available: '2' }]
      }))
      const probeGate: { resolve?: (value: { message: string; detail: string } | null) => void } = {}
      const beforeBlockingApply = vi.fn(() => new Promise<{ message: string; detail: string } | null>((resolve) => {
        probeGate.resolve = resolve
      }))
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000,
        beforeBlockingApply
      })
      const blockedGate = service.runLaunchGate()
      await vi.waitFor(() => expect(beforeBlockingApply).toHaveBeenCalledTimes(1))
      expect(spawnMock.mock.calls.map(call => call[1]?.[0])).toEqual(['--check'])
      const resolveProbe = probeGate.resolve
      expect(resolveProbe).toBeTypeOf('function')
      if (!resolveProbe) throw new Error('Standalone preflight did not start')
      resolveProbe({ message: 'EvoHime.exe занят', detail: 'sharing violation' })
      await expect(blockedGate).resolves.toBe('failed')
      expect(service.status.phase).toBe('failed')
      expect(service.status.error).toBe('EvoHime.exe занят')
      expect(service.status.detail).toBe('sharing violation')
      expect(service.status.blocking).toBe(false)
      expect(spawnMock.mock.calls.map(call => call[1]?.[0])).toEqual(['--check'])

      beforeBlockingApply.mockResolvedValueOnce(null)
      const pendingApply = mockCheckThenHoldApply()
      await expect(service.runLaunchGate()).resolves.toBe('applying')
      expect(beforeBlockingApply).toHaveBeenCalledTimes(2)
      expect(spawnMock.mock.calls.map(call => call[1]?.[0])).toEqual(['--check', '--check', '--apply'])
      writeFileSync(join(state, 'updater.json'), JSON.stringify({ phase: 'ready', available: [] }))
      pendingApply.close(0, null)
      await Promise.resolve()
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('skips the recursive launch gate after a transaction relaunch', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-post-update-launch-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'available',
        available: [{ module: 'core', installed: '0.0.000243', available: '0.0.000244' }]
      }))
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000,
        skipLaunchGate: true
      })

      await expect(service.runLaunchGate()).resolves.toBe('continue')
      expect(spawnMock).not.toHaveBeenCalled()
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('marks a crashed worker failed when no status file was written', async () => {
    let close: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
    spawnMock.mockImplementationOnce(() => ({
      once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
        if (event === 'close') close = listener
      }),
      unref: vi.fn()
    }))
    const service = new ModuleUpdateService({
      dataDirectory: 'C:\\missing-update-state',
      branch: 'main',
      enabled: true,
      updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
      installDirectory: 'C:\\EvoHime',
      emit: () => {},
      intervalMs: 60_000
    })

    await service.prepareComponents(['shell-host'])
    close?.(1, null)

    expect(service.status.phase).toBe('failed')
    expect(service.status.error).toContain('без диагностического статуса')
  })

  it('reports redacted worker stderr when no structured status is available', async () => {
    let close: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
    let stderr: ((chunk: string) => void) | undefined
    spawnMock.mockImplementationOnce(() => ({
      stderr: { on: (_event: string, listener: (chunk: string) => void) => { stderr = listener } },
      once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
        if (event === 'close') close = listener
      }),
      unref: vi.fn()
    }))
    const service = new ModuleUpdateService({
      dataDirectory: 'C:\\missing-update-state', branch: 'main', enabled: true,
      updaterPath: 'C:\\EvoHime\\evohime-updater.exe', installDirectory: 'C:\\EvoHime',
      emit: () => {}, intervalMs: 60_000
    })
    await service.prepareComponents(['shell-host'])
    stderr?.('updater: failed to open C:\\Users\\roman\\missing.exe')
    close?.(1, null)
    expect(service.status.error).toContain('[PATH]')
    expect(service.status.error).not.toContain('roman')
    service.stop()
  })

  it('accepts a successful updater self-replacement handoff', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-updater-handoff-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying',
        message: 'Загрузка завершена. Перезапускаю updater для применения…',
        requires_exit: true,
        available: [{ module: 'updater', installed: '0.0.000123', available: '0.0.000124' }]
      }))
      let close: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
      spawnMock.mockImplementationOnce(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') close = listener
        }),
        unref: vi.fn()
      }))
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: 'C:\\EvoHime',
        emit: () => {},
        intervalMs: 60_000
      })

      await service.prepareComponents(['updater'])
      const args = spawnMock.mock.calls[0]?.[1] ?? []
      const handoffId = args[args.indexOf('--handoff-id') + 1]
      expect(typeof handoffId).toBe('string')
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying',
        message: 'Загрузка завершена. Перезапускаю updater для применения…',
        requires_exit: true,
        handoff_id: handoffId,
        available: [{ module: 'updater', installed: '0.0.000123', available: '0.0.000124' }]
      }))
      close?.(0, null)

      expect(service.status.phase).toBe('applying')
      expect(service.status.error).toBeNull()
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('keeps the window open when the previous self-update left requires_exit and check wrote nothing', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-stale-handoff-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying', requires_exit: true,
        available: [{ module: 'updater', installed: '0.0.0171', available: '0.0.0173' }]
      }))
      const quit = vi.fn()
      const service = new ModuleUpdateService({
        dataDirectory: root, branch: 'main', enabled: true,
        updaterPath: 'C:/Eva/evohime-updater.exe', installDirectory: 'C:/Eva',
        emit: () => {}, intervalMs: 60_000, quitForApply: quit
      })
      expect(await service.runLaunchGate()).toBe('failed')
      expect(quit).not.toHaveBeenCalled()
      expect(spawnMock).toHaveBeenCalledTimes(1)
      service.stop()
    } finally { rmSync(root, { recursive: true, force: true }) }
  })

  it('ignores a foreign handoff and accepts only its own apply request once', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-owned-handoff-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      let close: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
      spawnMock.mockImplementationOnce(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') close = listener
        }),
        unref: vi.fn()
      }))
      const quit = vi.fn()
      const service = new ModuleUpdateService({
        dataDirectory: root, branch: 'main', enabled: true,
        updaterPath: 'C:/Eva/evohime-updater.exe', installDirectory: 'C:/Eva',
        emit: () => {}, intervalMs: 60_000, quitForApply: quit
      })
      const refresh = () => (service as unknown as { refresh(): void }).refresh()
      await service.prepareComponents(['updater'])
      const args = spawnMock.mock.calls[0]?.[1] ?? []
      const handoffId = args[args.indexOf('--handoff-id') + 1]
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying', requires_exit: true, handoff_id: 'old-attempt'
      }))
      refresh()
      expect(quit).not.toHaveBeenCalled()
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying', requires_exit: true, handoff_id: handoffId
      }))
      refresh()
      refresh()
      expect(quit).toHaveBeenCalledTimes(1)
      close?.(0, null)
      service.stop()
    } finally { rmSync(root, { recursive: true, force: true }) }
  })

  it('reads the structured worker error and keeps failed status authoritative', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-module-status-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'failed',
        message: 'Обновление не применено.',
        error: 'updater: встроенное применение модулей не удалось: invalid shell-host archive',
        available: [{ module: 'shell-host', installed: '0.0.000052', available: '0.0.000053' }]
      }))
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: 'C:\\EvoHime',
        emit: () => {},
        intervalMs: 60_000
      })

      await service.runLaunchGate()

      expect(service.status.phase).toBe('failed')
      expect(service.status.message).toBe('Обновление не применено.')
      expect(service.status.error).toContain('invalid shell-host archive')
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('automatically applies available modules during the launch gate', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-module-launch-gate-'))
    try {
      const state = join(root, 'update-state')
      const install = join(root, 'install')
      mkdirSync(state)
      mkdirSync(install)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'available',
        message: 'Доступны обновления модулей.',
        available: [{ module: 'core', installed: '0.0.000243', available: '0.0.000244' }]
      }))
      let quitForApply = false
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: install,
        emit: () => {},
        intervalMs: 60_000,
        quitForApply: () => { quitForApply = true }
      })

      const pendingApply = mockCheckThenHoldApply()
      await expect(service.runLaunchGate()).resolves.toBe('applying')

      expect(quitForApply).toBe(false)
      expect(spawnMock).toHaveBeenCalledTimes(2)
      const applyCall = spawnMock.mock.calls[1] as unknown as [string, readonly string[]] | undefined
      const expectedInstall = install
      const expectedRelaunch = join(install, 'EvoHime.exe')
      const expectedHealth = join(root, 'update-state', 'health.json')
      expect(applyCall?.[1]).toEqual([
        '--apply',
        '--install-dir',
        expectedInstall,
        '--wait-pid',
        String(process.pid),
        '--relaunch',
        expectedRelaunch,
        '--health-file',
        expectedHealth,
        '--handoff-id',
        expect.any(String)
      ])
      writeFileSync(join(state, 'updater.json'), JSON.stringify({ phase: 'ready', available: [] }))
      pendingApply.close(0, null)
      await Promise.resolve()
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('keeps the updater visible while downloading and exits only for file replacement', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-visible-download-'))
    try {
      const state = join(root, 'update-state')
      const install = join(root, 'install')
      mkdirSync(state)
      mkdirSync(install)
      let close: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
      spawnMock.mockImplementationOnce(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') close = listener
        }),
        unref: vi.fn()
      }))
      let quitCount = 0
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: install,
        emit: () => {},
        intervalMs: 60_000,
        quitForApply: () => { quitCount += 1 }
      })

      await service.prepareComponents(['updater'])
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying',
        message: 'Скачивание updater — 58%',
        requires_exit: false,
        available: [{ module: 'updater', installed: '0.0.000106', available: '0.0.000107' }]
      }))
      ;(service as unknown as { refresh(): void }).refresh()
      expect(service.status.message).toBe('Скачивание updater — 58%')
      expect(service.status.downloadProgress).toBeCloseTo(0.58)
      expect(quitCount).toBe(0)

      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying',
        message: 'Загрузка завершена. Перезапускаю updater для применения…',
        requires_exit: true,
        available: [{ module: 'updater', installed: '0.0.000106', available: '0.0.000107' }]
      }))
      ;(service as unknown as { refresh(): void }).refresh()
      ;(service as unknown as { refresh(): void }).refresh()
      expect(quitCount).toBe(1)
      close?.(0, null)
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('re-reads committed installed versions instead of stale startup or updater availability metadata', () => {
    const root=mkdtempSync(join(tmpdir(),'evohime-fresh-installed-'))
    try {
      const state=join(root,'update-state'), install=join(root,'install')
      mkdirSync(state);mkdirSync(install)
      const manifest=join(install,'evohime.components.json')
      const old={core:'0.0.1007',shell:'0.0.255',ui:'0.0.570',cli:'0.0.116'}
      const fresh={core:'0.0.1008',shell:'0.0.256',ui:'0.0.571',cli:'0.0.117'}
      const writeManifest=(versions:Record<string,string>)=>writeFileSync(manifest,JSON.stringify({components:Object.entries(versions).map(([id,version])=>({id,version}))}))
      writeManifest(old)
      const service=new ModuleUpdateService({dataDirectory:root,branch:'main',enabled:true,updaterPath:'C:\\EvoHime\\evohime-updater.exe',
        installDirectory:install,emit:()=>{},intervalMs:60000})
      expect(service.status.installedModules).toEqual(old)
      // New Shell may start before updater commits the installed manifest.
      writeManifest(fresh)
      expect(service.statusForLocalAssistant().installedModules).toEqual(fresh)
      writeFileSync(join(state,'updater.json'),JSON.stringify({phase:'staged',available:Object.entries(fresh).map(([module,available])=>({module,installed:old[module as keyof typeof old],available}))}))
      ;(service as unknown as {refresh():void}).refresh()
      expect(service.statusForLocalAssistant()).toMatchObject({installedModules:fresh,availableModules:[],restartRequired:false})
      expect(service.status.installedModules).toEqual(fresh)
      // Preserve an explicit same-version integrity repair from a current
      // native observation; filtering stale pre-install metadata must never
      // disable an ordinary repair.
      writeFileSync(join(state,'updater.json'),JSON.stringify({phase:'staged',available:[{module:'core',installed:fresh.core,available:fresh.core}]}))
      ;(service as unknown as {refresh():void}).refresh()
      expect(service.statusForLocalAssistant()).toMatchObject({availableModules:['core'],restartRequired:true})
      // A broken/ambiguous new manifest cannot be reported as a successful
      // observation containing old cached versions.
      writeFileSync(manifest,JSON.stringify({components:[{id:'core',version:'0.0.1008'},{id:'core',version:'0.0.1007'}]}))
      expect(service.statusForLocalAssistant()).toMatchObject({phase:'failed',installedModules:{},availableModules:[],restartRequired:false})
      service.stop()
    } finally { rmSync(root,{recursive:true,force:true}) }
  })

  it('keeps installed module versions when no update is available', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-module-version-'))
    try {
      const state = join(root, 'update-state')
      const install = join(root, 'install')
      mkdirSync(state)
      mkdirSync(install)
      writeFileSync(join(install, 'evohime.components.json'), JSON.stringify({
        components: [{ id: 'core', version: '0.0.000243' }]
      }))
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'up-to-date',
        message: 'Модули актуальны.',
        available: []
      }))

      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: install,
        emit: () => {},
        intervalMs: 60_000
      })

      await service.runLaunchGate()

      expect(service.status.installedModules).toEqual({ core: '0.0.000243' })
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('runs background --check on each interval when periodicCheck is enabled without flashing checking', async () => {
    vi.useFakeTimers()
    const root = mkdtempSync(join(tmpdir(), 'evohime-periodic-check-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'ready',
        message: 'Модули актуальны.',
        available: []
      }))
      const phases: string[] = []
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: (status) => { phases.push(status.phase) },
        intervalMs: 60_000,
        periodicCheck: true,
        skipLaunchGate: true
      })

      await service.runLaunchGate()
      expect(spawnMock).not.toHaveBeenCalled()

      await vi.advanceTimersByTimeAsync(60_000)
      expect(spawnMock).toHaveBeenCalledTimes(1)
      expect(spawnMock).toHaveBeenCalledWith(
        expect.any(String),
        expect.arrayContaining(['--check']),
        expect.any(Object)
      )
      expect(phases).not.toContain('checking')

      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'available',
        message: 'Доступны обновления.',
        available: [{ module: 'core', installed: '0.0.000243', available: '0.0.000244' }]
      }))

      await vi.advanceTimersByTimeAsync(60_000)
      expect(spawnMock).toHaveBeenCalledTimes(2)
      expect(service.status.phase).toBe('available')
      service.stop()
    } finally {
      vi.useRealTimers()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('skips overlapping periodic checks while a check is still running', async () => {
    vi.useFakeTimers()
    const root = mkdtempSync(join(tmpdir(), 'evohime-periodic-overlap-'))
    try {
      let closeCheck: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
      spawnMock.mockImplementationOnce(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') closeCheck = listener
        }),
        unref: vi.fn()
      }))
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000,
        periodicCheck: true,
        skipLaunchGate: true
      })

      await service.runLaunchGate()
      await vi.advanceTimersByTimeAsync(60_000)
      expect(spawnMock).toHaveBeenCalledTimes(1)

      await vi.advanceTimersByTimeAsync(60_000)
      expect(spawnMock).toHaveBeenCalledTimes(1)

      closeCheck?.(0, null)
      await Promise.resolve()
      await vi.advanceTimersByTimeAsync(60_000)
      expect(spawnMock).toHaveBeenCalledTimes(2)
      service.stop()
    } finally {
      vi.useRealTimers()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('polls updater.json rapidly during prepareComponents even with periodicCheck enabled and deduplicates clicks', async () => {
    vi.useFakeTimers()
    const root = mkdtempSync(join(tmpdir(), 'evohime-apply-poll-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      let closeApply: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
      spawnMock.mockImplementationOnce(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') closeApply = listener
        }),
        unref: vi.fn()
      }))
      let quitCount = 0
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000,
        periodicCheck: true,
        quitForApply: () => { quitCount += 1 }
      })

      await service.prepareComponents(['core'])
      await service.prepareComponents(['core'])
      expect(spawnMock).toHaveBeenCalledTimes(1)

      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying',
        message: 'Загрузка завершена. Закрываю окно на время применения…',
        requires_exit: true,
        available: [{ module: 'core', installed: '0.0.000243', available: '0.0.000244' }]
      }))

      await vi.advanceTimersByTimeAsync(350)
      expect(quitCount).toBe(1)

      closeApply?.(0, null)
      await Promise.resolve()
      service.stop()
    } finally {
      vi.useRealTimers()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('returns failed from runLaunchGate when check fails instead of continuing into shell', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-failed-gate-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'failed',
        message: 'Сервер обновлений недоступен.',
        error: 'network error',
        available: []
      }))
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000
      })

      await expect(service.runLaunchGate()).resolves.toBe('failed')
      expect(service.status.phase).toBe('failed')
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('notifies onApplyComplete when apply finishes without requesting exit', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-apply-complete-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      let closeApply: ((code: number | null, signal: NodeJS.Signals | null) => void) | undefined
      spawnMock.mockImplementationOnce(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') closeApply = listener
        }),
        unref: vi.fn()
      }))
      let completed: boolean | null = null
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000,
        onApplyComplete: (succeeded) => { completed = succeeded }
      })

      await service.prepareComponents(['listener-runtime'])
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'ready',
        message: 'Обновления модулей применены.',
        available: []
      }))
      closeApply?.(0, null)
      await Promise.resolve()
      await Promise.resolve()

      expect(completed).toBe(true)
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('keeps launch-gate updates in the blocking worker instead of staging or opening another updater', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-launch-stage-'))
    const closes: Array<(code: number | null, signal: NodeJS.Signals | null) => void> = []
    let launchStandalone = false
    spawnMock.mockImplementation(() => ({
      once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
        if (event === 'close') closes.push(listener)
      }),
      unref: vi.fn()
    }))
    const service = new ModuleUpdateService({
      dataDirectory: root,
      branch: 'main',
      enabled: true,
      autoStage: true,
      updaterPath: 'updater.exe',
      installDirectory: join(root, 'install'),
      emit: () => {},
      intervalMs: 60_000,
      launchUpdaterOnApply: () => { launchStandalone = true; return true }
    })
    try {
      const gate = service.runLaunchGate()
      mkdirSync(join(root, 'update-state'))
      writeFileSync(join(root, 'update-state', 'updater.json'), JSON.stringify({
        phase: 'available',
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))
      closes.shift()?.(0, null)
      await expect(gate).resolves.toBe('applying')
      expect(launchStandalone).toBe(false)
      expect(spawnMock.mock.calls.map((call) => call[1]?.[0])).toEqual(['--check', '--apply'])
      closes.shift()?.(0, null)
    } finally {
      service.stop()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('starts background --stage when autoStage is enabled and maps staged to ready without quitting', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-auto-stage-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      let quitForApply = false
      const closes: Array<(code: number | null, signal: NodeJS.Signals | null) => void> = []
      spawnMock.mockImplementation(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') closes.push(listener)
        }),
        unref: vi.fn()
      }))

      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        autoStage: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000,
        quitForApply: () => { quitForApply = true }
      })

      const checkPromise = service.check()
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'available',
        message: 'Доступны обновления модулей.',
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))
      closes.shift()?.(0, null)
      await checkPromise
      await Promise.resolve()

      expect(spawnMock).toHaveBeenCalledTimes(2)
      expect(spawnMock.mock.calls[1]?.[1]?.[0]).toBe('--stage')

      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'staged',
        message: 'Обновление скачано в фоне и готово к установке.',
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))
      closes.shift()?.(0, null)
      await Promise.resolve()

      expect(service.status.phase).toBe('ready')
      expect(service.status.restartRequired).toBe(true)
      expect(quitForApply).toBe(false)
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('keeps available status and applies backoff when background --stage fails', async () => {
    const root = mkdtempSync(join(tmpdir(), 'evohime-auto-stage-backoff-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      const closes: Array<(code: number | null, signal: NodeJS.Signals | null) => void> = []
      spawnMock.mockImplementation(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') closes.push(listener)
        }),
        unref: vi.fn()
      }))

      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        autoStage: true,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000
      })

      const firstCheck = service.check()
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'available',
        message: 'Доступны обновления модулей.',
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))
      closes.shift()?.(0, null)
      await firstCheck
      await Promise.resolve()

      expect(spawnMock).toHaveBeenCalledTimes(2)
      expect(spawnMock.mock.calls[1]?.[1]?.[0]).toBe('--stage')

      // Background --stage exits with error without overwriting phase to failed
      closes.shift()?.(1, null)
      await Promise.resolve()
      expect(service.status.phase).toBe('available')

      // Immediate re-check for the same version must not re-spawn --stage during backoff
      const secondCheck = service.check()
      closes.shift()?.(0, null)
      await secondCheck
      await Promise.resolve()

      expect(spawnMock).toHaveBeenCalledTimes(3)
      expect(spawnMock.mock.calls[2]?.[1]?.[0]).toBe('--check')
      service.stop()
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('triggers --apply on idle only when canAutoApplyOnIdle returns true and backs off on failure', async () => {
    vi.useFakeTimers()
    const root = mkdtempSync(join(tmpdir(), 'evohime-idle-apply-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      let idleReady = false
      let beforeAutoApplyCalls = 0
      const blocked = vi.fn()
      const closes: Array<(code: number | null, signal: NodeJS.Signals | null) => void> = []
      spawnMock.mockImplementation(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') closes.push(listener)
        }),
        unref: vi.fn()
      }))

      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        autoStage: true,
        autoApplyOnIdle: true,
        idleCheckIntervalMs: 1_000,
        canAutoApplyOnIdle: () => idleReady,
        onAutoApplyWorkerBlocked: blocked,
        onBeforeAutoApply: () => { beforeAutoApplyCalls += 1 },
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000
      })

      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'staged',
        message: 'Обновление скачано в фоне и готово к установке.',
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))

      const checkPromise = service.check()
      closes.shift()?.(0, null)
      await checkPromise
      expect(service.status.phase).toBe('ready')

      // While not idle, timer ticks must not start --apply
      await vi.advanceTimersByTimeAsync(2_500)
      expect(spawnMock).toHaveBeenCalledTimes(1)
      expect(beforeAutoApplyCalls).toBe(0)
      expect(blocked).not.toHaveBeenCalled()

      // Once idle, next tick invokes onBeforeAutoApply and --apply
      idleReady = true
      await vi.advanceTimersByTimeAsync(1_000)
      expect(beforeAutoApplyCalls).toBe(1)
      expect(spawnMock).toHaveBeenCalledTimes(2)
      expect(spawnMock.mock.calls[1]?.[1]?.[0]).toBe('--apply')

      // Simulate failed --apply -> phase becomes failed or stays ready with backoff
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'staged',
        message: 'Обновление скачано в фоне и готово к установке.',
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))
      closes.shift()?.(1, null)
      await Promise.resolve()
      await Promise.resolve()

      // Subsequent idle ticks within backoff must not re-spawn --apply
      await vi.advanceTimersByTimeAsync(5_000)
      expect(spawnMock).toHaveBeenCalledTimes(2)
      expect(blocked).toHaveBeenCalled()
      expect(blocked.mock.calls.some(([reason]) => ['updater_retry_backoff', 'updater_not_ready'].includes(reason))).toBe(true)
      service.stop()
    } finally {
      vi.useRealTimers()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('does not quit when Eva becomes busy between auto-apply and the updater handoff', async () => {
    vi.useFakeTimers()
    const root = mkdtempSync(join(tmpdir(), 'evohime-idle-apply-race-'))
    try {
      const state = join(root, 'update-state')
      mkdirSync(state)
      let idleReady = true
      let quitForApplyCalls = 0
      const closes: Array<(code: number | null, signal: NodeJS.Signals | null) => void> = []
      spawnMock.mockImplementation(() => ({
        once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
          if (event === 'close') closes.push(listener)
        }),
        unref: vi.fn()
      }))
      const service = new ModuleUpdateService({
        dataDirectory: root,
        branch: 'main',
        enabled: true,
        autoApplyOnIdle: true,
        idleCheckIntervalMs: 1_000,
        canAutoApplyOnIdle: () => idleReady,
        updaterPath: 'C:\\EvoHime\\evohime-updater.exe',
        installDirectory: join(root, 'install'),
        emit: () => {},
        intervalMs: 60_000,
        quitForApply: () => { quitForApplyCalls += 1 }
      })
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'staged',
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))

      const check = service.check()
      closes.shift()?.(0, null)
      await check
      await Promise.resolve()
      await vi.advanceTimersByTimeAsync(1_000)
      expect(spawnMock).toHaveBeenCalledTimes(2)

      const applyArgs = spawnMock.mock.calls[1]?.[1] ?? []
      const handoffIndex = applyArgs.indexOf('--handoff-id')
      const handoffId = applyArgs[handoffIndex + 1]
      expect(typeof handoffId).toBe('string')
      idleReady = false
      writeFileSync(join(state, 'updater.json'), JSON.stringify({
        phase: 'applying',
        requires_exit: true,
        handoff_id: handoffId,
        available: [{ module: 'core', installed: '0.1.0', available: '0.2.0' }]
      }))
      closes.shift()?.(0, null)
      await Promise.resolve()
      await Promise.resolve()

      expect(quitForApplyCalls).toBe(0)
      expect(service.status.phase).toBe('ready')
      expect(service.status.error).toBeNull()
      expect(service.status.message).toBe('Обновление готово. Установка отложена после активности в Еве.')
      service.stop()
    } finally {
      vi.useRealTimers()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('lets a detached stage finish after fifteen seconds without starting a second apply', async () => {
    vi.useFakeTimers()
    const root = mkdtempSync(join(tmpdir(), 'evohime-standalone-stage-handoff-'))
    const state = join(root, 'update-state')
    mkdirSync(state)
    const statusPath = join(state, 'updater.json')
    const available = [{ module: 'core', installed: '1', available: '2' }]
    const closes: Array<(code: number | null, signal: NodeJS.Signals | null) => void> = []
    spawnMock.mockImplementation(() => ({
      once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
        if (event === 'close') closes.push(listener)
      }),
      unref: vi.fn()
    }))
    const quitForApply = vi.fn()
    const completed = vi.fn()
    const preflight = vi.fn(async () => null)
    const service = new ModuleUpdateService({
      dataDirectory: root,
      branch: 'main',
      enabled: true,
      updaterPath: 'updater.exe',
      installDirectory: join(root, 'install'),
      emit: () => {},
      intervalMs: 1_000,
      beforeBlockingApply: preflight,
      quitForApply,
      onApplyComplete: completed
    })
    try {
      const gate = service.runLaunchGate()
      // The standalone check saw the old shell's detached stage and its
      // available modules. The new native apply waits on the same lock.
      writeFileSync(statusPath, JSON.stringify({ phase: 'preparing', available }))
      closes.shift()?.(0, null)
      await expect(gate).resolves.toBe('applying')
      expect(spawnMock.mock.calls.map(call => call[1]?.[0])).toEqual(['--check', '--apply'])

      await vi.advanceTimersByTimeAsync(16_000)
      expect(service.status.phase).toBe('preparing')
      expect(quitForApply).not.toHaveBeenCalled()
      expect(completed).not.toHaveBeenCalled()

      // A stale Retry event while waiting must not clear the apply poller.
      await expect(service.runLaunchGate()).resolves.toBe('applying')
      expect(preflight).toHaveBeenCalledTimes(1)
      expect(spawnMock).toHaveBeenCalledTimes(2)
      expect(service.status.phase).toBe('preparing')

      // Terminal status from the other owner cannot enable Retry/Skip or
      // claim completion while our native apply process is still waiting.
      writeFileSync(statusPath, JSON.stringify({ phase: 'failed', error: 'foreign stage failed', available }))
      await vi.advanceTimersByTimeAsync(350)
      expect(service.status.phase).toBe('preparing')
      expect(service.status.error).toBeNull()
      expect(service.applyInProgress).toBe(true)
      writeFileSync(statusPath, JSON.stringify({ phase: 'ready', available: [] }))
      await vi.advanceTimersByTimeAsync(350)
      expect(service.status.phase).toBe('preparing')
      expect(service.applyInProgress).toBe(true)

      writeFileSync(statusPath, JSON.stringify({ phase: 'staged', available }))
      await vi.advanceTimersByTimeAsync(9_000)
      expect(service.status.phase).toBe('preparing')
      expect(service.restart()).toBe(false)
      expect(spawnMock).toHaveBeenCalledTimes(2)

      const args = spawnMock.mock.calls[1]?.[1] ?? []
      const handoffId = args[args.indexOf('--handoff-id') + 1]
      expect(handoffId).toBeTruthy()
      writeFileSync(statusPath, JSON.stringify({
        phase: 'applying', available, requires_exit: true, handoff_id: handoffId
      }))
      await vi.advanceTimersByTimeAsync(350)
      expect(quitForApply).toHaveBeenCalledTimes(1)
      closes.shift()?.(0, null)
      await Promise.resolve()
      expect(completed).toHaveBeenCalledWith(true)
      expect(spawnMock).toHaveBeenCalledTimes(2)
    } finally {
      service.stop()
      vi.useRealTimers()
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('preserves a busy apply diagnostic when a late stage overwrites status until explicit Retry', async () => {
    vi.useFakeTimers()
    const root = mkdtempSync(join(tmpdir(), 'evohime-standalone-apply-lock-timeout-'))
    const state = join(root, 'update-state')
    mkdirSync(state)
    const statusPath = join(state, 'updater.json')
    const available = [{ module: 'core', installed: '1', available: '2' }]
    const closes: Array<(code: number | null, signal: NodeJS.Signals | null) => void> = []
    spawnMock.mockImplementation(() => ({
      once: vi.fn((event: string, listener: (code: number | null, signal: NodeJS.Signals | null) => void) => {
        if (event === 'close') closes.push(listener)
      }),
      unref: vi.fn()
    }))
    const quitForApply = vi.fn()
    const completed = vi.fn()
    const service = new ModuleUpdateService({
      dataDirectory: root,
      branch: 'main',
      enabled: true,
      updaterPath: 'updater.exe',
      installDirectory: join(root, 'install'),
      emit: () => {},
      intervalMs: 1_000,
      beforeBlockingApply: async () => null,
      quitForApply,
      onApplyComplete: completed
    })
    try {
      const gate = service.runLaunchGate()
      writeFileSync(statusPath, JSON.stringify({ phase: 'preparing', available }))
      closes.shift()?.(0, null)
      await expect(gate).resolves.toBe('applying')
      await vi.advanceTimersByTimeAsync(120_000)
      // A foreign legacy owner publishes a handoff immediately before the
      // busy exit. This apply never held the lock, so it must not parse it.
      writeFileSync(statusPath, JSON.stringify({
        phase: 'applying', available, requires_exit: true
      }))
      closes.shift()?.(75, null)
      await Promise.resolve()
      expect(service.status.phase).toBe('failed')
      expect(service.status.blocking).toBe(false)
      expect(service.status.error).toContain('повторите')
      expect(completed).toHaveBeenCalledWith(false)
      expect(service.applyInProgress).toBe(false)

      // The stage still owns the updater status and can finish later.
      writeFileSync(statusPath, JSON.stringify({ phase: 'staged', available }))
      await vi.advanceTimersByTimeAsync(60_000)
      expect(service.status.phase).toBe('failed')
      expect(spawnMock).toHaveBeenCalledTimes(2)
      expect(quitForApply).not.toHaveBeenCalled()

      const retry = service.runLaunchGate()
      closes.shift()?.(0, null)
      await expect(retry).resolves.toBe('applying')
      expect(spawnMock.mock.calls.map(call => call[1]?.[0])).toEqual(['--check', '--apply', '--check', '--apply'])
      writeFileSync(statusPath, JSON.stringify({ phase: 'ready', available: [] }))
      closes.shift()?.(0, null)
      await Promise.resolve()
      expect(completed).toHaveBeenLastCalledWith(true)
      expect(service.status.phase).toBe('up-to-date')
    } finally {
      service.stop()
      vi.useRealTimers()
      rmSync(root, { recursive: true, force: true })
    }
  })
})
