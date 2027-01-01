import { readFileSync } from 'node:fs'
import { spawn } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { join, win32 } from 'node:path'

import { disabledUpdateStatus, initialUpdateSteps, type UpdateStatus } from '@shared/update'
import { parsePercent } from '@shared/updater'
import { redactError, redactText } from '../diagnostics/redact'
import { readInstalledModules, readInstalledModulesObservation } from './installed-modules'
import { SHELL_FILE_UNAVAILABLE, WAITING_FOR_SHELL_FILE, type UpdaterApplyBlock } from '../updater-install-preflight'

// Native updater exit code for a bounded lock acquisition timeout. The
// active staging worker may still be writing updater.json, so its status must
// not be treated as this apply attempt's error or success.
const UPDATER_APPLY_BUSY_EXIT_CODE = 75

export interface ModuleUpdaterStatus {
  readonly schema?: string
  readonly phase?: string
  readonly message?: string
  readonly error?: string | null
  readonly modules?: readonly string[]
  readonly available?: readonly {
    readonly module?: string
    readonly installed?: string
    readonly available?: string
    readonly summary?: string
    readonly changes?: readonly string[]
  }[]
  readonly requires_exit?: boolean
  readonly handoff_id?: string
  readonly recovery?: UpdateStatus['recovery']
  readonly active_module?: string | null
  readonly downloaded_bytes?: number | null
  readonly total_bytes?: number | null
  readonly speed_bytes_per_sec?: number | null
  readonly completed_modules?: readonly string[]
}

/** Fixed reasons for a staged update not reaching the application-idle predicate. */
export type AutoApplyWorkerBlocker = 'updater_worker_busy' | 'updater_not_ready' | 'updater_no_modules' | 'updater_retry_backoff'

export interface ModuleUpdateServiceOptions {
  readonly dataDirectory: string
  readonly branch: string
  readonly enabled: boolean
  readonly updaterPath: string
  readonly installDirectory: string
  readonly emit: (status: UpdateStatus) => void
  readonly intervalMs: number
  /** Run `evohime-updater.exe --check` on each interval tick instead of only polling `updater.json`. */
  readonly periodicCheck?: boolean
  /** Automatically download and verify available updates in the background (`--stage`). */
  readonly autoStage?: boolean
  /** Automatically apply already-staged updates (`--apply`) when the app and user are idle. */
  readonly autoApplyOnIdle?: boolean
  /** Polling interval for idle-apply readiness checks (defaults to 60_000 ms). */
  readonly idleCheckIntervalMs?: number
  /** Predicate returning true only when Core, voice, and user are idle enough for restart. */
  readonly canAutoApplyOnIdle?: () => boolean
  readonly onAutoApplyWorkerBlocked?: (reason: AutoApplyWorkerBlocker) => void
  /** Called right before an idle-triggered `--apply` starts. */
  readonly onBeforeAutoApply?: () => void
  /** Skip only the first launch check when a transaction has just relaunched the shell. */
  readonly skipLaunchGate?: boolean
  /** Closes the visible updater only after downloads finish and file replacement must begin. */
  readonly quitForApply?: () => void
  /** Notifies the host when an `--apply` worker exits without requesting app exit. */
  readonly onApplyComplete?: (succeeded: boolean) => void
  /** Launches the standalone updater UI and exits the shell instead of applying in-process. */
  readonly launchUpdaterOnApply?: (automatic: boolean) => boolean
  /** Standalone updater only: fail before starting the apply worker if shell files are still in use. */
  readonly beforeBlockingApply?: () => Promise<UpdaterApplyBlock | null>
}

function joinNativePath(root: string, ...parts: string[]): string {
  return /^[A-Za-z]:[\\/]|^\\\\/.test(root) ? win32.join(root, ...parts) : join(root, ...parts)
}

/** The native updater worker is installed beside the packaged shell binary. */
export function resolveInstalledUpdaterPath(installDirectory: string): string {
  return joinNativePath(installDirectory, 'evohime-updater.exe')
}

/** A bootstrap install has no shell to launch until its first module apply. */
export function shouldApplyBootstrap(shellExists: boolean, availableModules?: readonly string[]): boolean {
  return !shellExists && Boolean(availableModules?.length)
}

/**
 * Production-side view of the independent headless Rust updater worker.
 *
 * The Electron shell never checks commits, downloads releases, or applies
 * files. The Rust worker owns those operations and publishes this small
 * status contract for the renderer. The old source-build service remains
 * available only for explicit development runs.
 */
export class ModuleUpdateService {
  private current: UpdateStatus
  private timer: NodeJS.Timeout | null = null
  private applyPollTimer: NodeJS.Timeout | null = null
  private idleApplyTimer: NodeJS.Timeout | null = null
  private lastSerialized = ''
  private availableInstalledBaseline: Readonly<Record<string, string>> = {}
  private exitRequested = false
  private applyHandoffId: string | null = null
  private applyStatusBaseline: string | null = null
  private checkInFlight = false
  private stageInFlight = false
  private applyInFlight = false
  private autoApplyInFlight = false
  private autoApplyDeferredAtHandoff = false
  private retainStandaloneApplyFailure = false
  private stageFailureCount = 0
  private stageBackoffUntilMs = 0
  private lastStageFingerprint = ''
  private applyFailureCount = 0
  private applyBackoffUntilMs = 0
  private lastApplyFingerprint = ''

  constructor(private readonly options: ModuleUpdateServiceOptions) {
    this.current = options.enabled
      ? {
          ...disabledUpdateStatus(options.branch),
          phase: 'idle',
          message: 'Состояние модульных обновлений ещё не прочитано.',
          installedModules: readInstalledModules(options.installDirectory)
        }
      : {
          ...disabledUpdateStatus(options.branch),
          installedModules: readInstalledModules(options.installDirectory)
        }
  }

  get status(): UpdateStatus {
    return this.current
  }

  get applyInProgress(): boolean {
    return this.applyInFlight
  }

  async runLaunchGate(retryBootstrap = false): Promise<'continue' | 'applying' | 'failed'> {
    // A repeated Retry while the same native apply waits for the stage lock
    // must not stop its status polling or preflight a second handoff.
    if (this.applyInFlight) return 'applying'
    if (!this.options.enabled) {
      this.scheduleRefresh()
      return 'continue'
    }

    // The transaction worker starts the new shell before it can commit its
    // state. Running the normal gate here would observe that still-open
    // transaction, launch another updater, and prevent the health handshake.
    // Resume periodic checks after the shell has authenticated with Core.
    if (this.options.skipLaunchGate) {
      this.scheduleRefresh()
      return 'continue'
    }

    this.patchLocal({ blocking: true })
    const checked = await this.check(retryBootstrap)
    if (checked.phase === 'failed') {
      this.patchLocal({ blocking: false })
      this.scheduleRefresh()
      return 'failed'
    }

    const availableModules = checked.availableModules ?? []
    if (availableModules.length === 0) return this.releaseGate()

    if (this.options.beforeBlockingApply) {
      // A retry may have left polling active after a prior worker failure.
      // Do not let a stale worker status overwrite this local, pre-apply block.
      this.stop()
      this.patchLocal({ phase: 'checking', message: WAITING_FOR_SHELL_FILE, detail: '', error: null })
      let blocked: UpdaterApplyBlock | null
      try {
        blocked = await this.options.beforeBlockingApply()
      } catch {
        blocked = { message: SHELL_FILE_UNAVAILABLE, detail: 'EvoHime.exe · unavailable' }
      }
      if (blocked) {
        this.patchLocal({ phase: 'failed', blocking: false, message: blocked.message,
          error: blocked.message, detail: blocked.detail })
        return 'failed'
      }
    }

    // A module update is part of launching EvoHime. There is deliberately no
    // user choice here: the regular shell remains closed until the detached
    // worker has taken ownership of the apply transaction.
    await this.prepareComponents(availableModules)
    return this.current.phase === 'failed' ? 'failed' : 'applying'
  }

  async check(retryBootstrap = false): Promise<UpdateStatus> {
    if (this.checkInFlight || this.stageInFlight || this.applyInFlight) return this.current
    this.checkInFlight = true
    // An explicit check/Retry is the only way to dismiss a failed standalone
    // apply; the previous stage may have published a newer successful status.
    this.retainStandaloneApplyFailure = false
    try {
      this.lastSerialized = ''
      this.patchLocal({ phase: 'checking', message: 'Проверяю версии и целостность модулей…', detail: '', error: null })
      await this.startUpdater('--check', retryBootstrap)
    } finally {
      this.checkInFlight = false
    }
    if (!this.current.blocking && this.options.autoStage && this.current.phase === 'available' && (this.current.availableModules?.length ?? 0) > 0) {
      void this.stageInBackground()
    }
    return this.current
  }

  /** The updater may launch the new Shell before committing the installed
   * manifest. Constructor state or an old updater.json can therefore contain
   * the previous versions. Signed observations always re-read the installed
   * manifest at the observation boundary; never use cached availability as
   * evidence of installed versions. */
  statusForLocalAssistant(): UpdateStatus {
    const installed=readInstalledModulesObservation(this.options.installDirectory)
    if (!installed) {
      return {...this.current,phase:'failed',installedModules:{},availableModules:[],
        availableModuleVersions:{},restartRequired:false,message:'Не удалось прочитать список установленных модулей.'}
    }
    const available=(this.current.availableModules ?? []).filter(module => {
      const target=this.current.availableModuleVersions?.[module]
      const baseline=this.availableInstalledBaseline[module] ?? this.current.installedModules?.[module]
      const current=installed[module]
      // Same-version repair can be legitimate. Discard availability only
      // when the worker observed an older installed baseline and the new
      // manifest now meets/exceeds that target.
      return typeof target==='string' && !(typeof baseline==='string'
        && installedAtLeast(current,target) && !installedAtLeast(baseline,current ?? ''))
    })
    const removed=available.length!==(this.current.availableModules ?? []).length
    const staleReady=removed&&available.length===0&&['ready','available','preparing'].includes(this.current.phase)
    return {...this.current,installedModules:installed,availableModules:available,
      availableModuleVersions:Object.fromEntries(available.map(module=>[module,this.current.availableModuleVersions?.[module] ?? ''])),
      restartRequired:this.current.restartRequired===true&&available.length>0,
      ...(staleReady?{phase:'idle' as const}: {})}
  }

  /** Local-assistant check never accepts paths, versions or worker arguments.
   * Keep all ordinary worker locks, retry behavior and idle auto-apply policy.
   * A busy worker is an observation, not a successful fresh check. */
  async checkForLocalAssistant(): Promise<{status: UpdateStatus; outcome: 'observed' | 'busy' | 'unavailable'}> {
    if (!this.options.enabled) return { status: this.statusForLocalAssistant(), outcome: 'unavailable' }
    if (this.checkInFlight || this.stageInFlight || this.applyInFlight) return { status: this.statusForLocalAssistant(), outcome: 'busy' }
    await this.check()
    const status=this.statusForLocalAssistant()
    if (status.phase==='failed' && Object.keys(status.installedModules ?? {}).length===0) return {status,outcome:'unavailable'}
    return { status, outcome: ['up-to-date', 'available', 'ready', 'preparing', 'failed'].includes(status.phase) ? 'observed' : 'unavailable' }
  }

  async prepare(): Promise<UpdateStatus> {
    return this.check()
  }

  async prepareComponents(_selected: readonly string[], automatic = false): Promise<UpdateStatus> {
    if (this.applyInFlight || this.current.phase === 'applying') return this.current
    if (automatic && this.options.canAutoApplyOnIdle?.() !== true) return this.current
    if (!this.current.blocking && this.options.launchUpdaterOnApply?.(automatic)) {
      return this.current
    }
    if (automatic) this.options.onBeforeAutoApply?.()
    this.applyInFlight = true
    this.autoApplyInFlight = automatic
    this.lastSerialized = ''
    this.exitRequested = false
    this.applyHandoffId = randomUUID()
    this.applyStatusBaseline = this.readStatusText()
    this.patchLocal(this.options.beforeBlockingApply
      ? { phase: 'preparing', message: 'Ожидаю завершения фоновой загрузки и готовлю установку…' }
      : { phase: 'applying', message: 'Передаю обновление updater worker…' })
    this.scheduleRefresh()
    this.startApplyPolling()
    void this.startUpdater('--apply').then(
      (succeeded) => this.finishApply(succeeded),
      () => this.finishApply(false)
    )
    return this.current
  }

  private finishApply(succeeded: boolean): void {
    const deferredAtHandoff = this.autoApplyDeferredAtHandoff
    this.autoApplyDeferredAtHandoff = false
    this.applyInFlight = false
    this.autoApplyInFlight = false
    this.applyHandoffId = null
    this.stopApplyPolling()
    if (deferredAtHandoff) {
      this.patchLocal({
        phase: 'ready',
        blocking: false,
        message: 'Обновление готово. Установка отложена после активности в Еве.',
        error: null
      })
      this.scheduleIdleApplyCheck()
      return
    }
    if (succeeded) {
      this.applyFailureCount = 0
      this.applyBackoffUntilMs = 0
    } else {
      this.applyFailureCount += 1
      const backoffMs = Math.min(30 * 60_000, 300_000 * 2 ** (this.applyFailureCount - 1))
      this.applyBackoffUntilMs = Date.now() + backoffMs
      if (this.options.beforeBlockingApply) {
        // A detached stage can finish *after* our apply failed and publish
        // staged/ready. Do not lose the local apply error or re-enter the gate
        // from a periodic refresh. Retry rechecks the verified stage.
        this.retainStandaloneApplyFailure = true
        this.stop()
        this.patchLocal(this.current.phase === 'failed'
          ? { blocking: false }
          : { phase: 'failed', blocking: false, message: 'Не удалось установить обновление.', error: 'Повторите проверку и установку обновления.' })
      }
    }
    this.options.onApplyComplete?.(succeeded)
  }

  restart(): boolean {
    if (!this.options.enabled || this.applyInFlight || this.current.phase !== 'ready') return false
    const modules = this.current.availableModules ?? []
    if (modules.length === 0) return false
    void this.prepareComponents(modules)
    return true
  }

  skip(): UpdateStatus {
    return this.current
  }

  stop(): void {
    if (this.timer !== null) {
      clearInterval(this.timer)
      this.timer = null
    }
    this.stopApplyPolling()
    this.stopIdleApplyCheck()
  }

  private scheduleIdleApplyCheck(): void {
    if (!this.options.enabled || !this.options.autoApplyOnIdle || this.idleApplyTimer !== null) return
    const checkMs = this.options.idleCheckIntervalMs ?? 60_000
    this.idleApplyTimer = setInterval(() => {
      this.tryAutoApplyOnIdle()
    }, checkMs)
    this.idleApplyTimer.unref?.()
  }

  private stopIdleApplyCheck(): void {
    if (this.idleApplyTimer !== null) {
      clearInterval(this.idleApplyTimer)
      this.idleApplyTimer = null
    }
  }

  private tryAutoApplyOnIdle(): void {
    if (!this.options.enabled || !this.options.autoApplyOnIdle) return
    if (this.checkInFlight || this.stageInFlight || this.applyInFlight) {
      this.options.onAutoApplyWorkerBlocked?.('updater_worker_busy')
      return
    }
    if (this.current.phase !== 'ready') {
      this.options.onAutoApplyWorkerBlocked?.('updater_not_ready')
      return
    }
    const modules = this.current.availableModules ?? []
    if (modules.length === 0) {
      this.options.onAutoApplyWorkerBlocked?.('updater_no_modules')
      return
    }

    const versions = this.current.availableModuleVersions ?? {}
    const fingerprint = modules.map((module) => `${module}:${versions[module] ?? ''}`).join(',')
    if (fingerprint !== this.lastApplyFingerprint) {
      this.applyFailureCount = 0
      this.applyBackoffUntilMs = 0
      this.lastApplyFingerprint = fingerprint
    }
    if (Date.now() < this.applyBackoffUntilMs) {
      this.options.onAutoApplyWorkerBlocked?.('updater_retry_backoff')
      return
    }
    if (this.options.canAutoApplyOnIdle?.() !== true) return

    void this.prepareComponents(modules, true)
  }

  private startApplyPolling(): void {
    if (!this.options.enabled || this.applyPollTimer !== null) return
    const pollMs = Math.min(this.options.intervalMs, 350)
    this.applyPollTimer = setInterval(() => {
      this.refresh()
    }, pollMs)
    this.applyPollTimer.unref?.()
  }

  private stopApplyPolling(): void {
    if (this.applyPollTimer !== null) {
      clearInterval(this.applyPollTimer)
      this.applyPollTimer = null
    }
  }

  private scheduleRefresh(): void {
    if (this.options.enabled && this.timer === null) {
      this.timer = setInterval(() => {
        if (this.options.periodicCheck) {
          void this.runPeriodicCheck()
        } else {
          this.refresh()
        }
      }, this.options.intervalMs)
      this.timer.unref?.()
    }
  }

  private async runPeriodicCheck(): Promise<void> {
    if (!this.options.enabled || this.checkInFlight || this.stageInFlight || this.applyInFlight) return
    if (this.current.phase === 'checking' || this.current.phase === 'preparing' || this.current.phase === 'applying') return
    this.checkInFlight = true
    try {
      await this.startUpdater('--check')
    } finally {
      this.checkInFlight = false
    }
    if (this.options.autoStage && this.current.phase === 'available' && (this.current.availableModules?.length ?? 0) > 0) {
      void this.stageInBackground()
    }
  }

  private async stageInBackground(): Promise<void> {
    if (!this.options.enabled || !this.options.autoStage) return
    if (this.checkInFlight || this.stageInFlight || this.applyInFlight) return
    if (this.current.phase !== 'available') return
    const modules = this.current.availableModules ?? []
    if (modules.length === 0) return

    const versions = this.current.availableModuleVersions ?? {}
    const fingerprint = modules.map((module) => `${module}:${versions[module] ?? ''}`).join(',')
    if (fingerprint !== this.lastStageFingerprint) {
      this.stageFailureCount = 0
      this.stageBackoffUntilMs = 0
      this.lastStageFingerprint = fingerprint
    }
    if (Date.now() < this.stageBackoffUntilMs) return

    this.stageInFlight = true
    this.startApplyPolling()
    try {
      const succeeded = await this.startUpdater('--stage')
      if (succeeded) {
        this.stageFailureCount = 0
        this.stageBackoffUntilMs = 0
      } else {
        this.stageFailureCount += 1
        const backoffMs = Math.min(15 * 60_000, 60_000 * 2 ** (this.stageFailureCount - 1))
        this.stageBackoffUntilMs = Date.now() + backoffMs
      }
    } finally {
      this.stageInFlight = false
      if (!this.applyInFlight) {
        this.stopApplyPolling()
      }
    }
  }

  private releaseGate(): 'continue' {
    this.patchLocal({ blocking: false })
    this.scheduleRefresh()
    return 'continue'
  }

  private startUpdater(mode: '--check' | '--stage' | '--apply', retryBootstrap = false): Promise<boolean> {
    if (!this.options.enabled) return Promise.resolve(false)
    const args = [
      mode,
      '--install-dir',
      this.options.installDirectory
    ]
    if (mode === '--check' && retryBootstrap) args.push('--retry-bootstrap')
    if (mode === '--apply') {
      args.push(
        '--wait-pid', String(process.pid),
        '--relaunch', joinNativePath(this.options.installDirectory, 'EvoHime.exe'),
        '--health-file', joinNativePath(this.options.dataDirectory, 'update-state', 'health.json'),
        '--handoff-id', this.applyHandoffId ?? randomUUID()
      )
    }
    let resolveCompletion: (succeeded: boolean) => void = () => {}
    const completion = new Promise<boolean>((resolve) => { resolveCompletion = resolve })
    try {
      const child = spawn(this.options.updaterPath, args, {
        detached: true, stdio: ['ignore', 'ignore', 'pipe'], windowsHide: true, shell: false
      })
      let diagnostic = ''
      let spawnFailed = false
      child.stderr?.on('data', (chunk: Buffer | string) => {
        diagnostic = (diagnostic + chunk.toString()).slice(0, 2_000)
      })
      child.once('error', (error) => {
        spawnFailed = true
        if (mode === '--stage') {
          this.refresh()
          resolveCompletion(false)
          return
        }
        this.patchLocal({ phase: 'failed', message: 'Не удалось запустить updater worker.', error: redactError(error) })
        resolveCompletion(false)
      })
      child.once('close', (code: number | null, signal: NodeJS.Signals | null) => {
        if (spawnFailed) return
        if (mode === '--apply' && code === UPDATER_APPLY_BUSY_EXIT_CODE) {
          // The worker never acquired the lock: even a changed status file
          // belongs to the other owner, not to this attempt.
          this.patchLocal({
            phase: 'failed',
            message: 'Другой процесс обновления ещё выполняется.',
            error: diagnostic.trim() ? redactText(diagnostic.trim()) : 'Другой процесс обновления ещё выполняется. Дождитесь его завершения и повторите установку.'
          })
          resolveCompletion(false)
          return
        }
        const workerStatus = this.refresh(mode === '--apply')
        if (mode === '--stage') {
          resolveCompletion(code === 0)
          return
        }
        // The worker deliberately exits with code 0 after writing
        // requires_exit=true for updater self-replacement. The bootstrap
        // script then waits for this UI to close before replacing files.
        const applyFinished = workerStatus?.phase === 'ready' &&
          (workerStatus.available ?? []).length === 0
        if (code === 0 && (mode === '--apply'
          ? (applyFinished || (workerStatus?.phase === 'applying' && this.exitRequested))
          : !['checking', 'applying'].includes(this.current.phase)
        )) {
          resolveCompletion(true)
          return
        }
        // A structured failed status is authoritative even when the worker
        // also reports a non-zero process exit code. Preserve the diagnostic
        // instead of replacing it with the generic fallback below.
        if (workerStatus?.phase === 'failed' || this.current.phase === 'failed') {
          resolveCompletion(false)
          return
        }
        // A correctly written Rust status is richer and is picked up above by
        // refresh(). This fallback still makes a worker crash or an unwritable
        // status file visible instead of leaving the UI in "applying" forever.
        const reason = code === null
          ? `сигналом ${signal ?? 'неизвестным'}`
          : code === 0 ? 'успешно, но без диагностического статуса' : `кодом ${code}`
        const action = mode === '--apply' ? 'применить' : 'проверить'
        this.patchLocal({
          phase: 'failed',
          message: `Не удалось ${action} модульные обновления.`,
          error: diagnostic.trim() ? redactText(diagnostic.trim()) : code === 0
            ? `updater: worker завершился ${reason}.`
            : `updater: worker завершился с ${reason} без диагностического статуса.`
        })
        resolveCompletion(false)
      })
      child.unref()
      return completion
    } catch {
      this.patchLocal({ phase: 'failed', message: 'Не удалось запустить updater worker.' })
      resolveCompletion(false)
      return completion
    }
  }

  private patchLocal(patch: Partial<UpdateStatus>): void {
    this.current = { ...this.current, ...patch }
    this.options.emit(this.current)
  }

  private readStatusText(): string | null {
    const path = join(this.options.dataDirectory, 'update-state', 'updater.json')
    try { return readFileSync(path, 'utf8') } catch { return null }
  }

  private refresh(readApplyResult = false): ModuleUpdaterStatus | null {
    if (!this.options.enabled || this.retainStandaloneApplyFailure) return null
    const raw = this.readStatusText()
    if (raw === null) return null
    let parsed: ModuleUpdaterStatus
    try {
      parsed = JSON.parse(raw) as ModuleUpdaterStatus
    } catch {
      return null
    }
    // Записанный до запуска текущего окна requires_exit не является
    // разрешением на его закрытие. Новый worker отвечает идентификатором
    // именно этой попытки; legacy worker должен хотя бы записать новый статус.
    const ownedHandoff = this.applyInFlight && this.applyHandoffId !== null &&
      parsed.phase === 'applying' && parsed.requires_exit === true &&
      (parsed.handoff_id === this.applyHandoffId ||
        (parsed.handoff_id === undefined && raw !== this.applyStatusBaseline))
    if (parsed.requires_exit === true && !ownedHandoff) return null
    // A detached stage (or the apply worker just finishing) may publish a
    // terminal status while our own native process is still alive. Do not
    // expose Retry, Skip or a completed view until its close event.
    if (!readApplyResult && this.applyInFlight && this.options.beforeBlockingApply &&
        (parsed.phase === 'ready' || parsed.phase === 'failed')) return parsed
    const installedObservation=readInstalledModulesObservation(this.options.installDirectory)
    const available = (parsed.available ?? []).filter(
      (item): item is Required<Pick<typeof item, 'module' | 'installed' | 'available'>> & typeof item =>
        typeof item.module === 'string' && typeof item.installed === 'string' && typeof item.available === 'string'
    )
    this.availableInstalledBaseline=Object.fromEntries(available.map(item=>[item.module,item.installed]))
    // Native availability's installed value is historical check metadata.
    // It may predate a completed component transaction; never overwrite a
    // valid installed manifest with it. Legacy UI fallback has no authority
    // in the signed observation method above.
    const installedModules = installedObservation ?? {
      ...readInstalledModules(this.options.installDirectory),
      ...Object.fromEntries(available.map((item) => [item.module, item.installed]))
    }
    // The standalone apply may be waiting for an earlier stage's exclusive
    // native lock. Show preparation/actual download status, never an install
    // in progress or an enabled Apply button based on the other worker.
    const waitingForStage = this.applyInFlight && Boolean(this.options.beforeBlockingApply) &&
      ['checking', 'preparing', 'available', 'staged'].includes(parsed.phase ?? '')
    const phase = waitingForStage ? 'preparing' : toUpdatePhase(parsed.phase, available.length > 0)
    const message = waitingForStage && parsed.phase !== 'preparing'
      ? 'Ожидаю завершения фоновой загрузки и освобождения установщика…'
      : parsed.message ?? 'Состояние модульных обновлений обновлено.'
    const parsedPercent = phase === 'applying' ? parsePercent(message) : null
    const downloadedBytes = asNonNegativeNumber(parsed.downloaded_bytes)
    const totalBytes = asPositiveNumber(parsed.total_bytes)
    const downloadSpeedBytesPerSec = asNonNegativeNumber(parsed.speed_bytes_per_sec)
    const activeModule = typeof parsed.active_module === 'string' && parsed.active_module.length > 0
      ? parsed.active_module
      : null
    const completedModules = Array.isArray(parsed.completed_modules)
      ? parsed.completed_modules.filter((item): item is string => typeof item === 'string' && item.length > 0)
      : []
    const downloadProgress = downloadedBytes !== null && totalBytes !== null
      ? Math.min(1, downloadedBytes / totalBytes)
      : parsedPercent === null ? null : parsedPercent / 100
    const next: UpdateStatus = {
      phase,
      blocking: this.current.blocking,
      message,
      detail: '',
      steps: initialUpdateSteps().map((step) => ({ ...step, state: 'skipped' as const })),
      installedCommit: null,
      installedModules,
      remoteCommit: null,
      branch: this.options.branch,
      error: phase === 'failed' ? parsed.error ?? parsed.message ?? 'Проверка модулей не удалась.' : null,
      checkedAtMs: Date.now(),
      downloadProgress,
      selectedComponents: [],
      availableModules: available.map((item) => item.module),
      availableModuleVersions: Object.fromEntries(available.map((item) => [item.module, item.available])),
      availableModuleSummaries: Object.fromEntries(
        available.map((item) => [item.module, item.summary ?? 'Описание изменений доступно в релизе.'])
      ),
      availableModuleChanges: Object.fromEntries(
        available.map((item) => [item.module, Array.isArray(item.changes) ? item.changes : []])
      ),
      downloadedBytes,
      totalBytes,
      downloadSpeedBytesPerSec,
      activeModule,
      completedModules,
      restartRequired: phase === 'ready',
      evidence: [],
      ...(parsed.recovery ? { recovery: parsed.recovery } : {})
    }
    const serialized = JSON.stringify(next)
    if (serialized === this.lastSerialized) return parsed
    this.lastSerialized = serialized
    this.current = next
    this.options.emit(next)
    if (next.phase === 'ready' && this.options.autoApplyOnIdle) {
      this.scheduleIdleApplyCheck()
    } else if (next.phase !== 'ready') {
      this.stopIdleApplyCheck()
    }
    if (ownedHandoff && !this.exitRequested) {
      if (this.autoApplyInFlight && this.options.canAutoApplyOnIdle?.() !== true) {
        this.autoApplyDeferredAtHandoff = true
        this.stopIdleApplyCheck()
        return parsed
      }
      this.exitRequested = true
      this.options.quitForApply?.()
    }
    return parsed
  }
}

function installedAtLeast(installed: string | undefined, target: string): boolean {
  if (typeof installed !== 'string' || !/^[0-9]+\.[0-9]+\.[0-9]+$/.test(installed) || !/^[0-9]+\.[0-9]+\.[0-9]+$/.test(target)) return false
  const parts=(value:string)=>value.split('.').map(part=>part.replace(/^0+(?=[0-9])/,''))
  const left=parts(installed),right=parts(target)
  for(let i=0;i<3;i++){
    const a=left[i]!,b=right[i]!
    if(a.length!==b.length)return a.length>b.length
    if(a!==b)return a>b
  }
  return true
}

function asNonNegativeNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : null
}

function asPositiveNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : null
}

function toUpdatePhase(value: string | undefined, hasAvailable: boolean): UpdateStatus['phase'] {
  switch (value) {
    case 'failed':
    case 'check-failed':
      return 'failed'
    case 'available':
      return 'available'
    case 'checking':
      return 'checking'
    case 'preparing':
      return 'preparing'
    case 'staged':
      return hasAvailable ? 'ready' : 'up-to-date'
    case 'applying':
      return 'applying'
    case 'ready':
      return hasAvailable ? 'available' : 'up-to-date'
    default:
      return hasAvailable ? 'available' : 'up-to-date'
  }
}
