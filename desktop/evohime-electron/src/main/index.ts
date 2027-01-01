import { app, BrowserWindow, dialog, globalShortcut, ipcMain, Notification, safeStorage, session, shell } from 'electron'
import { existsSync, mkdirSync, renameSync, unlinkSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { execFile, execFileSync, spawn, type ChildProcess } from 'node:child_process'

import type { AmbientHotkeyStatus, AppLocale, ListeningState, ShellDiagnostic, ShellState } from '@shared/api'

import { ChatStore } from './chat-store'
import { OrdinaryChatQueue } from './ordinary-chat-queue'
import { LocalAssistantOrdinaryTasks, OWNER_TASK_REPLY } from './local-assistant-ordinary-tasks'
import { LocalAssistantOwnerEffects } from './local-assistant-owner-effects'
import { LocalAssistantUiView, OWNER_UI_VIEW_REPLY } from './local-assistant-ui-view'
import { LocalAssistantUiSnapshot, OWNER_SNAPSHOT_REPLY } from './local-assistant-ui-snapshot'
import { LocalAssistantChatLifecycle, OWNER_CHAT_LIFECYCLE_REPLY } from './local-assistant-chat-lifecycle'
import { materializeDelegatedChatReceipt } from './delegated-chat-receipt'
import { CodexService } from './codex-service'
import { applyCodexModelSelection } from './codex-model-selection'
import { JsonlLogger } from './diagnostics/logger'
import { guardDiagnosticStdio } from './diagnostics/stdio-guard'
import { diagnosticDeviceId } from './diagnostics/device-id'
import { buildSupportBundleFiles, serializeSupportBundle } from './diagnostics/support-bundle'
import { collectRunHistory, type DiagnosticHours } from './diagnostics/run-history'
import { hasLiveSupervisorAsync, isSupervisorImageName, readLaunchContext } from './ipc/launch-context'
import { confirmCoreRestart, missingSupervisorContext, SupervisorRecovery } from './ipc/supervisor-recovery'
import { CorePipeClient } from './ipc/pipe-client'
import { CoreTaskActivity } from './task-activity'
import { autoApplyIdleBlocker, coreEventCountsAsEvaActivity, type AutoApplyIdleBlocker } from '@shared/auto-apply-idle'
import { hiveAutoApplyBlocker, type HiveAutoApplyBlocker } from './hive-auto-apply'
import { TaskNoticeTracker, notificationDelivery, type TaskNoticeKind } from './task-notice'
import { createHiveDaemonClient } from './hive-daemon-client'
import { scheduleHiveAutonomyRestore } from './hive-autonomy-session'
import { dataDirectory, logDirectory } from './paths'
import { ProviderStore } from './provider-store'
import { RepairService } from './repair-service'
import { ReloadLimiter } from './recovery'
import { hardenProcess, hardenSession, isProduction, type HardeningOptions } from './security'
import { broadcast, registerShellBridge, startSavedProjectRegistration } from './shell-bridge'
import { OrdinaryProjectCreateQueue } from './ordinary-project-create-queue'
import { supervisorEnvironment } from './supervisor-env'
import { createTray, type TrayController } from './tray'
import { BuildLog } from './update/build-log'
import { BUILD_WORKER_FLAG, runBuildWorkerProcess } from './update/build-worker'
import { loadUpdateConfig } from './update/config'
import { resolveGithubToken } from './update/github-token'
import { ListenerRuntimeService } from './update/listener-runtime'
import { OllamaRuntimeService } from './ollama-runtime'
import { ModuleUpdateService, resolveInstalledUpdaterPath, type AutoApplyWorkerBlocker } from './update/module-update-service'
import { isLocalAssistantUpdateReply, startLocalAssistantUpdateControl } from './update/local-assistant-update'
import { UpdateService, type UpdateController } from './update/update-service'
import { reportSupportBundle, reportTaskTraceIssue } from './update/update-issue-reporter'
import { createOverlay, type OverlayController } from './overlay'
import { applyWindowTheme, createMainWindow, focusWindow, loadRenderer } from './window'
import { WorkspaceService, windowChooser } from './workspace-service'
import { WorkspaceStore } from './workspace-store'
import { WindowStateStore } from './window-state'
import { runBrowserBackend } from './browser-backend'
import { AUTO_APPLY_WORK_STATE_CHANNEL } from '@shared/channels'

/**
 * Electron main process.
 *
 * It owns the window, the tray and the transport to Core — nothing else. The
 * supervisor owns Core lifecycle, the mutex and the Job Object; Core owns every
 * security decision (plan 0, target architecture).
 */

let lastWindowTheme: string | undefined
const deviceId = diagnosticDeviceId(dataDirectory())
const logger = new JsonlLogger({ directory: logDirectory(), stream: 'main', deviceId })
const log: HardeningOptions['log'] = (level, event, fields) => logger.write(level, event, fields)
// The durable logger is independent from inherited console pipes. Install
// before Electron safeStorage, worker entry points or provider initialization.
// Worker stdout can carry an actual protocol, not merely diagnostics. Leave
// worker I/O semantics unchanged; the guard belongs to the interactive shell.
const diagnosticStdio = process.argv.includes('--evohime-browser-backend') || process.argv.includes(BUILD_WORKER_FLAG)
  ? { writeStderr: (message: string) => { process.stderr.write(message) } }
  : guardDiagnosticStdio(process.stdout, process.stderr, console, (channel, code) => {
    log('warn', 'shell.stdio_pipe_closed', { channel, code })
  })

// Core >= dated-log-layout writes its current-day logs into logs/<YYYY-MM-DD>/;
// the UTC day string matches the Rust cores' catalogue naming.
function coreLogDayDirectory(): string {
  return new Date().toISOString().slice(0, 10)
}

function exitAfterLoggerFlush(code: number): void {
  void logger.flush().then((flushed) => {
    if (!flushed) diagnosticStdio.writeStderr('EvoHime diagnostics flush timed out; exiting with a bounded log tail.\n')
    app.exit(code)
  })
}

const reloadLimiter = new ReloadLimiter()

let mainWindow: BrowserWindow | null = null
let tray: TrayController | null = null
let overlay: OverlayController | null = null
let client: CorePipeClient | null = null
let shellChats: ChatStore | null = null
let ordinaryTasks: LocalAssistantOrdinaryTasks | null = null
let ownerEffects: LocalAssistantOwnerEffects | null = null
let ordinaryQueue: OrdinaryChatQueue | null = null
let ordinaryProjectCreateQueue: OrdinaryProjectCreateQueue | null = null
let ownerUiView: LocalAssistantUiView | null = null
let ownerUiSnapshot: LocalAssistantUiSnapshot | null = null
let ownerChatLifecycle: LocalAssistantChatLifecycle | null = null
let supervisorProcess: ChildProcess | null = null
let supervisorLivenessTimer: NodeJS.Timeout | null = null
const supervisorRecovery = new SupervisorRecovery()
let recoveryMode = false
let updates: UpdateController | null = null
let listenerRuntime: ListenerRuntimeService | null = null
let ollamaRuntime: OllamaRuntimeService | null = null
let codex: CodexService | null = null
let repair: RepairService | null = null
const recentCoreEvents: import('@shared/api').CoreEvent[] = []
const diagnosticSnapshotWaiters = new Set<{
  readonly resolve: (event: import('@shared/api').CoreEvent) => void
  readonly reject: (error: Error) => void
  timer?: NodeJS.Timeout
}>()
let lastShellState: ShellState | null = null
let shellLocale: AppLocale = 'ru'
// The renderer restores the saved preference; remain quiet until then.
let notificationSounds = false
const taskNotices = new TaskNoticeTracker()
let lastRepairStatus: import('@shared/api').RepairStatus | null = null
let lastRepairStatusKnown = false
let lastUpdateStatus: import('@shared/update').UpdateStatus | null = null
let stopLocalAssistantUpdateControl: (() => void) | null = null
const activeCoreTaskIds = new CoreTaskActivity()
let lastCoreEventAtMs = 0
let lastVoiceCommandAtMs = 0
let lastEvaActivityAtMs = Date.now()
let rendererWorkBusy: boolean | null = null
let hiveIdleObservation: { readonly hasNoActiveWork: boolean; readonly observedAtMs: number; readonly blocker: HiveAutoApplyBlocker | null } | null = null
let lastAutoApplyBlocker: AutoApplyIdleBlocker | HiveAutoApplyBlocker | AutoApplyWorkerBlocker | 'window_unavailable' | null | undefined
let hiveIdlePollTimer: NodeJS.Timeout | null = null
let hiveIdlePollInFlight = false
let relaunchHiddenOnStart = false

const IDLE_APPLY_QUIET_MS = 60_000
const HIVE_IDLE_POLL_INTERVAL_MS = 5_000
const HIVE_IDLE_MAX_AGE_MS = 12_000

/** Passed only by the transaction worker while validating a fresh install. */
const POST_UPDATE_ARGUMENT = '--evohime-post-update'
/** Passed by the standalone updater once it has verified that modules are current. */
const UPDATER_CHECKED_ARGUMENT = '--evohime-updater-checked'
const postUpdateLaunch = process.argv.includes(POST_UPDATE_ARGUMENT)
const updaterCheckedLaunch = process.argv.includes(UPDATER_CHECKED_ARGUMENT)

// safeStorage is only usable after the app is ready, so the store is created
// lazily inside whenReady rather than at module scope.
let providers: ProviderStore | null = null

const rendererOrigin = isProduction()
  ? 'file://'
  : (process.env['ELECTRON_RENDERER_URL'] ?? 'file://')

const hardening: HardeningOptions = { rendererOrigin, log }

if (process.argv.includes('--evohime-browser-backend')) {
  void runBrowserBackend().catch((error: unknown) => {
    console.error(error instanceof Error ? error.message : String(error))
    exitAfterLoggerFlush(1)
  })
} else if (process.argv.includes(BUILD_WORKER_FLAG)) {
  void runBuildWorkerProcess(process.argv.slice(2))
    .then(() => exitAfterLoggerFlush(0))
    .catch((error: unknown) => {
      console.error(error instanceof Error ? error.message : String(error))
      exitAfterLoggerFlush(1)
    })
} else if (!app.requestSingleInstanceLock()) {
  // The supervisor owns single-instance for Core; this lock only prevents a
  // second shell. The first instance focuses its window instead.
  log('info', 'shell.second_instance_exit', {})
  exitAfterLoggerFlush(0)
} else {
  hardenProcess(hardening)

  app.on('second-instance', () => {
    if (mainWindow) {
      focusWindow(mainWindow)
    }
  })

  app.whenReady().then(async () => {
    const startupStarted = performance.now()
  shellLocale = app.getLocale().toLowerCase().startsWith('en') ? 'en' : 'ru'
    hardenSession(hardening)

    providers = new ProviderStore(ProviderStore.defaultPath(dataDirectory()), {
      isAvailable: () => safeStorage.isEncryptionAvailable(),
      encrypt: (value) => safeStorage.encryptString(value),
      decrypt: (value) => safeStorage.decryptString(value)
    })
    codex = new CodexService(CodexService.defaultPath(dataDirectory()), log, async (model) => {
      if (!client) throw new Error('Core не подключён; модель Codex не сохранена.')
      await applyCodexModelSelection(model, {
        saveModel: (selectedModel) => providers?.saveCodexModel(selectedModel),
        client,
        log
      })
    })

    // The client is created before the supervisor exists: it re-reads the launch
    // context on every connection attempt, so nothing is lost by connecting
    // after the update gate has finished with the installed files.
    client = new CorePipeClient({
      launch: readLaunchContext(),
      refreshLaunch: () => readLaunchContext(),
      log
    })

    const updateConfig = loadUpdateConfig({
      dataDirectory: dataDirectory(),
      executablePath: app.getPath('exe'),
      packaged: app.isPackaged
    })
    const updateHealthFile = join(updateConfig.stateDirectory, 'health.json')
    repair = new RepairService({
      filePath: join(dataDirectory(), 'shell', 'repair.json'),
      repairRoot: join(dataDirectory(), 'repair'),
      coreVersion: () => lastUpdateStatus?.installedModules?.core ?? lastShellState?.coreVersion ?? null,
      config: updateConfig,
      startTask: (taskId, workspacePath, prompt, selection) => client?.send({
        startTask: {
          taskId,
          prompt,
          workspacePath,
          preferredRouteHint: selection.provider === 'codex_cli' ? 'codex_cli' : 'cloud',
          executionKind: selection.provider === 'codex_cli' ? 'coding' : 'dialogue'
        }
      }) === 'queued',
      stopTask: (taskId) => client?.send({ stopTask: { taskId } }) === 'queued',
      emit: (status) => {
        lastRepairStatus = status
        lastRepairStatusKnown = true
        broadcast({ kind: 'repair', status })
      },
      log,
      fetch: mainFetch
    })
    lastRepairStatus = repair.status
    lastRepairStatusKnown = repair.statusKnown

    let initialConnectionLogged = false
    let previousConnectionState: ShellState['connection'] | null = null
    client.on('state', (state: ShellState) => {
      const becameConnected =
        state.connection === 'connected' && previousConnectionState !== 'connected'
      previousConnectionState = state.connection
      lastShellState = state
      broadcast({ kind: 'state', state })
      if (state.connection === 'connected' && client instanceof CorePipeClient) {
        if (!initialConnectionLogged) {
          initialConnectionLogged = true
          log('info', 'shell.startup_connected', { elapsedMs: Math.round(performance.now() - startupStarted) })
        }
        writeUpdateHealth(updateHealthFile)
        if (becameConnected) {
          // Демон при своём старте сбрасывает автономность Улья; если пользователь
          // включал её в этой сессии Евы, шелл возвращает выбор после перезапуска Core.
          scheduleHiveAutonomyRestore(client, log)
        }
      }
    })
    client.on('core-event', (event) => {
      if (event.eventType === 'conversation.turn_queue.result' || event.eventType === 'workspace.source_preview' || event.eventType === 'local_assistant_owner_effect.result' || event.eventType === 'local_assistant_owner_project_create.result' || event.eventType === OWNER_TASK_REPLY || event.eventType === OWNER_UI_VIEW_REPLY || event.eventType === OWNER_SNAPSHOT_REPLY || event.eventType === OWNER_CHAT_LIFECYCLE_REPLY || isLocalAssistantUpdateReply(event)) return
      if (coreEventCountsAsEvaActivity(event.eventType)) lastCoreEventAtMs = Date.now()
      // Project instructions travel only through the correlated private IPC
      // request in main; never retain/broadcast the raw instruction text.
      if (event.eventType === 'hive.project_instruction.result' || event.eventType === 'hive.project_specialists.result' || event.eventType === 'antigravity.metadata.result') return
      if (event.eventType === 'typed_agent_handoff_contract.result') {
        // Source history is consumed only by the correlated main-process
        // request. Never broadcast final answer excerpts to other windows.
        try { if (JSON.parse(event.payload)?.status === 'source_history') return } catch { /* existing invalid-receipt path */ }
        // The authenticated direct receipt may carry an exact child seed.
        // Persist it in ChatStore before projecting status to the renderer,
        // never retain the seed in general diagnostic/recent-event buffers.
        void materializeDelegatedChatReceipt(event.payload, shellChats).then(payload => {
          broadcast({ kind: 'core-event', event: { ...event, payload } })
        })
        return
      }
      if (event.eventType === 'agentic_browser_session.result') {
        // Live browser previews are a transient projection, not diagnostics
        // or conversation history. Never retain their image bytes.
        broadcast({ kind: 'core-event', event })
        return
      }
      activeCoreTaskIds.observe(event)
      recentCoreEvents.unshift(event)
      if (recentCoreEvents.length > 2_000) recentCoreEvents.length = 2_000
      if (event.eventType === 'diagnostics.snapshot') {
        for (const waiter of diagnosticSnapshotWaiters) {
          if (waiter.timer) clearTimeout(waiter.timer)
          diagnosticSnapshotWaiters.delete(waiter)
          waiter.resolve(event)
        }
      }
      repair?.observe(event, lastShellState?.connection === 'connected', recentCoreEvents)
      broadcast({ kind: 'core-event', event })
      observeAmbientEvent(event.eventType, event.payload)
      observeAutomationChatEvent(event)
      const notice = taskNotices.observe(event, lastShellState?.connection === 'connected')
      if (notice) notifyTask(notice)
      // Индикатор поверх всех окон коротко вспыхивает, когда ядро распознало
      // обращение «Ева, …» — тот же сигнал, что панель показывает карточкой.
      if (event.eventType === 'ambient.voice_command') {
        lastVoiceCommandAtMs = Date.now()
        overlay?.flashHeard()
      }
      // Public diagnostic reports are sent only by an explicit user action.

    })

    // Start the launch gate before Core and supervisor. The standalone updater
    // owns the visible blocking progress surface; the shell only receives
    // non-blocking status for its compact background-update control.
    relaunchHiddenOnStart = consumeRelaunchHiddenFlag()
    const hiveDaemon = createHiveDaemonClient()
    updates = createUpdateService(hiveDaemon)
    const gateStarted = performance.now()
    const launchGate = updates.runLaunchGate()
    let launchGateCompleted = false
    let launchGateOutcome: Awaited<ReturnType<UpdateController['runLaunchGate']>> = 'continue'

    const windowStateStore = new WindowStateStore(WindowStateStore.defaultPath(dataDirectory()))
    let windowStateWriteFailed = false
    let savedWindowState: ReturnType<WindowStateStore['read']> = null
    try {
      savedWindowState = windowStateStore.read()
    } catch (error) {
      log('warn', 'shell.window_state_read_failed', { error })
    }

    mainWindow = createMainWindow({
      ...hardening,
      onRendererFailure: handleRendererFailure,
      getLocale: () => shellLocale,
      restoreState: savedWindowState,
      onWindowStateChanged: (state) => {
        try {
          windowStateStore.write(state)
          windowStateWriteFailed = false
        } catch (error) {
          if (!windowStateWriteFailed) {
            log('warn', 'shell.window_state_write_failed', { error })
          }
          windowStateWriteFailed = true
        }
      },
      shouldShowOnReady: () => launchGateCompleted && launchGateOutcome !== 'applying' && !relaunchHiddenOnStart
    })
    mainWindow.on('focus', () => { lastEvaActivityAtMs = Date.now() })
    mainWindow.on('blur', () => { lastEvaActivityAtMs = Date.now() })
    mainWindow.webContents.on('before-input-event', () => { lastEvaActivityAtMs = Date.now() })
    mainWindow.webContents.on('did-start-loading', () => { rendererWorkBusy = null })
    mainWindow.webContents.on('render-process-gone', () => { rendererWorkBusy = null })
    ipcMain.on(AUTO_APPLY_WORK_STATE_CHANNEL, (event, busy: unknown) => {
      if (!mainWindow || event.sender !== mainWindow.webContents || event.senderFrame !== mainWindow.webContents.mainFrame || typeof busy !== 'boolean') return
      rendererWorkBusy = busy
    })
    tray = createTray({
      window: mainWindow,
      log,
      initialLocale: shellLocale,
      onToggleListening: requestAmbientListening
    })
    overlay = createOverlay()
    listenerRuntime = createListenerRuntimeService()
    ollamaRuntime = createOllamaRuntimeService()

    const requestDiagnosticSnapshot = (): Promise<import('@shared/api').CoreEvent> => new Promise((resolve, reject) => {
      if (!client || lastShellState?.connection !== 'connected') {
        reject(new Error('Core diagnostic snapshot is unavailable while IPC is not connected.'))
        return
      }
      const waiter: {
        readonly resolve: (event: import('@shared/api').CoreEvent) => void
        readonly reject: (error: Error) => void
        timer?: NodeJS.Timeout
      } = { resolve, reject }
      waiter.timer = setTimeout(() => {
        diagnosticSnapshotWaiters.delete(waiter)
        reject(new Error('Core diagnostic snapshot was not received before the timeout.'))
      }, 5_000)
      waiter.timer.unref?.()
      diagnosticSnapshotWaiters.add(waiter)
      if (client.send({ createDiagnosticsSnapshot: { maxEventCount: 200, maxLogBytes: 64 * 1024 } }) !== 'queued') {
        clearTimeout(waiter.timer)
        diagnosticSnapshotWaiters.delete(waiter)
        reject(new Error('Core diagnostic snapshot request could not be queued.'))
      }
    })

    const buildCurrentSupportBundle = async (snapshotEvent: import('@shared/api').CoreEvent | null, hours?: DiagnosticHours): Promise<{ readonly archive: Buffer; readonly issueDraft: string }> => {
      const shellLogsFlushed = await logger.flush()
      let snapshot: unknown = { snapshotAvailable: false }
      if (snapshotEvent) {
        try { snapshot = JSON.parse(snapshotEvent.payload) as unknown } catch { throw new Error('Core diagnostic snapshot was malformed.') }
      }
      const files = buildSupportBundleFiles({
        snapshot,
        ...(hours !== undefined ? { runHistory: await collectRunHistory(logDirectory(), hours) } : {}),
        runtime: {
          appVersion: app.getVersion(), platform: process.platform, architecture: process.arch,
          state: lastShellState, update: lastUpdateStatus, repair: lastRepairStatus,
          shellDiagnostics: { ...logger.status, snapshotAvailable: shellLogsFlushed }
        },
        events: recentCoreEvents,
        // Include shell files only after a complete drain so the bundle never
        // races an in-progress JSONL append. Core/Supervisor remain bounded by
        // the bundle reader. Core >= log-dated layout writes current-day logs
        // into logs/<YYYY-MM-DD>/; legacy flat files remain for older cores.
        logs: [
          ...(shellLogsFlushed ? [logger.path, `${logger.path}.1`] : []),
          join(logDirectory(), coreLogDayDirectory(), 'core.jsonl'),
          join(logDirectory(), coreLogDayDirectory(), 'supervisor.jsonl'),
          join(logDirectory(), 'core.jsonl'),
          join(logDirectory(), 'supervisor.jsonl')
        ]
      })
      return { archive: serializeSupportBundle(files), issueDraft: files.issueDraft }
    }

    const submitSupportBundle = async (): Promise<string> => {
      const bundle = await buildCurrentSupportBundle(await requestDiagnosticSnapshot())
      const token = await resolveGithubToken({ configured: updateConfig.githubToken })
      const url = await reportSupportBundle(updateConfig, bundle, {
        token: token?.token ?? null,
        fetch: mainFetch
      })
      log('info', 'shell.diagnostics_issue_created', { url })
      return url
    }

    // The picker dialog is owned by the main process and opens modal to the
    // shell window; the renderer only ever receives the chosen path.
    const workspaces = new WorkspaceService({
      store: new WorkspaceStore(WorkspaceStore.defaultPath(dataDirectory())),
      chooseDirectory: windowChooser(mainWindow)
    })
    if (app.isPackaged) startSavedProjectRegistration(client, workspaces)
    registerShellBridge({
      client,
      deviceId,
      diagnosticCoreVersion: () => lastUpdateStatus?.installedModules?.core ?? null,
      workspaces,
      providers,
      codex: codex!,
      repair: repair!,
      chats: (shellChats = new ChatStore(ChatStore.defaultPath(dataDirectory()))),
      ownerEffects:()=>ownerEffects,
      ownerProjectCreateQueue:()=>ordinaryProjectCreateQueue,
      ownerProjectCreateLocale:()=>shellLocale,
      ownerProjectSpecialistsWindow: () => mainWindow,
      acknowledgeUiView: (event, payload) => ownerUiView?.acknowledge(event, payload) ?? false,
      acknowledgeUiSnapshot: (event, payload) => ownerUiSnapshot?.acknowledge(event, payload) ?? false,
      acknowledgeChatLifecycle: (event,payload)=>ownerChatLifecycle?.acknowledge(event,payload)??false,
      restartCore,
      updates,
      listenerRuntime: listenerRuntime!,
      ollamaRuntime: ollamaRuntime!,
      hiveDaemon,
      ambientHotkey: ambientHotkeyStatus,
      setLocale: (locale) => {
        shellLocale = locale
        tray?.setLocale(locale)
      },
      setNotificationSounds: (enabled) => { notificationSounds = enabled },
      setTheme: (theme, palette) => {
        applyWindowTheme(theme)
        if (!palette) return
        const json = JSON.stringify({ theme, ...palette })
        if (lastWindowTheme === json) return
        const path = join(dataDirectory(), 'window-theme.json')
        try {
          writeFileSync(path + '.tmp', json, 'utf8')
          renameSync(path + '.tmp', path)
          lastWindowTheme = json
        } catch {
          log('warn', 'shell.window_theme_save_failed', {})
        }
      },
      exportDiagnostics: async (hours = 24) => {
        const window = BrowserWindow.getFocusedWindow()
        const save = window
          ? await dialog.showSaveDialog(window, { defaultPath: 'evohime-support-bundle.zip', filters: [{ name: 'ZIP archive', extensions: ['zip'] }] })
          : await dialog.showSaveDialog({ defaultPath: 'evohime-support-bundle.zip', filters: [{ name: 'ZIP archive', extensions: ['zip'] }] })
        if (save.canceled || !save.filePath) return { cancelled: true, path: '' }
        // A restart/disconnection must not prevent access to retained run history.
        const snapshot = await requestDiagnosticSnapshot().catch(() => null)
        writeFileSync(save.filePath, (await buildCurrentSupportBundle(snapshot, hours)).archive, { mode: 0o600 })
        return { cancelled: false, path: save.filePath }
      },
      submitDiagnostics: async () => ({ url: await submitSupportBundle() }),
      submitTraceIssue: async (input) => {
        const token = await resolveGithubToken({ configured: updateConfig.githubToken })
        const url = await reportTaskTraceIssue(input, { token: token?.token ?? null, fetch: mainFetch })
        log('info', 'shell.task_trace_issue_created', { url })
        return { url }
      },
      log
    })

    if (app.isPackaged && shellChats) {
      ordinaryTasks = new LocalAssistantOrdinaryTasks(client, workspaces, shellChats, chatId => {
        broadcast({ kind: 'ordinary-chat-admitted', chatId })
      })
      ordinaryTasks.start()
      ownerEffects = new LocalAssistantOwnerEffects(client,workspaces,shellChats)
      ownerEffects.start()
      ordinaryQueue = new OrdinaryChatQueue(client,workspaces,shellChats,()=>providers!.summary(),()=>codex?.getStatus()??Promise.resolve(null),()=>mainWindow)
      ordinaryQueue.start()
      ordinaryProjectCreateQueue = new OrdinaryProjectCreateQueue(client, workspaces, () => {
        broadcast({ kind: 'ordinary-project-created' })
      })
      ordinaryProjectCreateQueue.start()
      ownerUiView = new LocalAssistantUiView(client, workspaces, shellChats, () => mainWindow)
      ownerUiView.start()
      ownerUiSnapshot = new LocalAssistantUiSnapshot(client, ownerUiView, () => mainWindow)
      ownerUiSnapshot.start()
      ownerChatLifecycle=new LocalAssistantChatLifecycle(client,workspaces,shellChats,()=>mainWindow)
      ownerChatLifecycle.start()
    }

    // Третья точка входа поднимается здесь, а не в панели: она глобальная и
    // должна работать при скрытом окне.
    registerAmbientHotkey()

    // Nothing may hold the installed binaries open while a staged rebuild is
    // swapped in, so the gate runs before the supervisor is started. An
    // available module release keeps the regular shell closed until the
    // detached updater worker takes ownership of the apply transaction.
    let gate: Awaited<ReturnType<UpdateController['runLaunchGate']>> = 'continue'
    try {
      gate = await launchGate
    } catch (error) {
      log('error', 'shell.update_gate_failed', { error })
    }
    log('info', 'shell.startup_update_gate', { elapsedMs: Math.round(performance.now() - gateStarted), outcome: gate })
    launchGateOutcome = gate
    launchGateCompleted = true
    if (gate === 'applying') {
      log('info', 'shell.update_applying', {})
      return
    }

    // If the renderer finished loading while the gate was running, focus the
    // regular shell after the process-level safety gate has released startup.
    if (mainWindow && !mainWindow.isDestroyed() && !relaunchHiddenOnStart) {
      focusWindow(mainWindow)
    }

    const supervisorStarted = performance.now()
    const launch = await ensureSupervisorSession()
    log('info', 'shell.startup_supervisor', { elapsedMs: Math.round(performance.now() - supervisorStarted) })
    supervisorLivenessTimer = monitorSupervisorLiveness(
      !launch.developerLaunch || supervisorProcess !== null || process.env['EVOHIME_DEV_MODE'] !== '1'
    )

    log('info', 'shell.started', {
      developerLaunch: launch.developerLaunch,
      packaged: app.isPackaged
    })
    client.start()
    if (app.isPackaged && updates instanceof ModuleUpdateService) {
      stopLocalAssistantUpdateControl = startLocalAssistantUpdateControl(client, updates, log)
    }
    // Состояние слушания спрашивается сразу: панель может быть закрыта, а
    // трей обязан показывать правду с первой секунды.
    requestAmbientStatus()
    // Состояние речевого рантайма выясняется на старте, чтобы «Слух» не
    // предлагал включить микрофон при неустановленном движке.
    void listenerRuntime.check().catch((error: unknown) => {
      log('warn', 'shell.listener_runtime_check_failed', { error })
    })
    void ollamaRuntime.check().catch((error: unknown) => {
      log('warn', 'shell.ollama_runtime_check_failed', { error })
    })
  })

  app.on('window-all-closed', () => {
    if (!tray?.isKeepAlive()) {
      app.quit()
    }
  })

  app.on('will-quit', () => {
    // Хоткей снимается явно: незанятая комбинация после выхода — часть
    // контракта с другими приложениями.
    globalShortcut.unregisterAll()
    ambientHotkeyRegistered = false
  })

  let shutdownStarted = false
  let allowQuitAfterFlush = false
  app.on('before-quit', (event) => {
    if (allowQuitAfterFlush) return
    event.preventDefault()
    if (shutdownStarted) return
    shutdownStarted = true
    supervisorRecovery.stop()
    ordinaryTasks?.stop()
    ownerEffects?.stop()
    ownerUiSnapshot?.stop()
    ownerUiSnapshot = null
    ordinaryQueue?.stop()
    ordinaryQueue=null
    ordinaryProjectCreateQueue?.stop()
    ordinaryProjectCreateQueue=null
    ownerUiView?.stop()
    ownerUiView = null
    ownerChatLifecycle?.stop()
    ownerChatLifecycle=null
    stopLocalAssistantUpdateControl?.()
    stopLocalAssistantUpdateControl = null
    client?.stop()
    codex?.dispose()
    updates?.stop()
    if (ambientStatusTimer) {
      clearTimeout(ambientStatusTimer)
      ambientStatusTimer = null
    }
    if (supervisorLivenessTimer) {
      clearInterval(supervisorLivenessTimer)
      supervisorLivenessTimer = null
    }
    if (supervisorProcess && !supervisorProcess.killed) {
      supervisorProcess.kill()
      supervisorProcess = null
    }
    tray?.destroy()
    overlay?.destroy()
    log('info', 'shell.stopping', {})
    void logger.flush().then((flushed) => {
      if (!flushed) diagnosticStdio.writeStderr('EvoHime diagnostics flush timed out; exiting with a bounded log tail.\n')
      allowQuitAfterFlush = true
      app.quit()
    })
  })
}

/**
 * Глобальный хоткей паузы микрофона.
 *
 * Третья точка входа наравне с треем и панелью. Комбинацию может занять
 * другое приложение — тогда `register` возвращает `false`, и оболочка
 * говорит об этом, а не делает вид, что хоткей работает.
 */
const AMBIENT_HOTKEY = 'Control+Alt+M'

/**
 * Сколько ждать ответа на `GetAmbientStatus`, прежде чем считать состояние
 * неизвестным. Молчание дольше этого — не «выключено», а «неизвестно».
 */
const AMBIENT_STATUS_TIMEOUT_MS = 5_000

let ambientState: ListeningState | null = null
let ambientStatusTimer: NodeJS.Timeout | null = null
let ambientHotkeyRegistered = false

/** Доступность хоткея в том виде, в каком её показывает панель «Слух». */
function ambientHotkeyStatus(): AmbientHotkeyStatus {
  return { combination: AMBIENT_HOTKEY, registered: ambientHotkeyRegistered }
}

/**
 * Регистрирует хоткей паузы.
 *
 * Занятая комбинация — штатный исход, а не ошибка запуска: приложение
 * работает дальше, а панель показывает, что третья точка входа недоступна.
 */
function registerAmbientHotkey(): void {
  try {
    ambientHotkeyRegistered = globalShortcut.register(AMBIENT_HOTKEY, () => {
      const paused = ambientState === 'listening' || ambientState === 'starting'
      log('info', 'shell.ambient_hotkey', { paused })
      requestAmbientListening(paused)
    })
  } catch (error) {
    ambientHotkeyRegistered = false
    log('warn', 'shell.ambient_hotkey_failed', { error })
  }
  if (!ambientHotkeyRegistered) {
    log('warn', 'shell.ambient_hotkey_taken', { combination: AMBIENT_HOTKEY })
  }
}

/**
 * Единственный путь к смене состояния слушания из main-процесса.
 *
 * Трей и хоткей не меняют состояние сами: они отправляют команду и ждут
 * `ambient.state`. Локальной копии, способной разойтись с панелью, нет.
 */
function requestAmbientListening(paused: boolean): void {
  client?.send({ setAmbientListening: { enabled: true, paused, deviceId: '' } })
}

/**
 * Спрашивает состояние слушания и заводит таймер недоверия.
 *
 * Ответ приходит событием `ambient.status`; если он не пришёл за отведённое
 * время, состояние становится неизвестным, а индикатор — предупреждающим.
 */
function requestAmbientStatus(): void {
  if (client?.send({ getAmbientStatus: {} }) !== 'queued') {
    setAmbientState(null)
    return
  }
  if (ambientStatusTimer) clearTimeout(ambientStatusTimer)
  ambientStatusTimer = setTimeout(() => {
    ambientStatusTimer = null
    log('warn', 'shell.ambient_status_timeout', {})
    setAmbientState(null)
  }, AMBIENT_STATUS_TIMEOUT_MS)
  ambientStatusTimer.unref?.()
}

function setAmbientState(state: ListeningState | null): void {
  ambientState = state
  tray?.setListeningState(state)
  overlay?.setListeningState(state)
}

/**
 * Разбирает ambient-событие Core.
 *
 * Ответ с ошибкой или неразбираемая полезная нагрузка означают «состояние
 * неизвестно», а не «выключено»: это ровно тот случай, когда индикатор
 * обязан предупреждать.
 */
function observeAmbientEvent(eventType: string, payload: string): void {
  if (eventType !== 'ambient.state' && eventType !== 'ambient.status') return
  if (ambientStatusTimer) {
    clearTimeout(ambientStatusTimer)
    ambientStatusTimer = null
  }
  try {
    const value = JSON.parse(payload) as { state?: unknown }
    setAmbientState(typeof value.state === 'string' ? (value.state as ListeningState) : null)
  } catch {
    setAmbientState(null)
  }
}

function observeAutomationChatEvent(event: import('@shared/api').CoreEvent): void {
  if (!shellChats || !['automation.run_started', 'automation.run_finished'].includes(event.eventType)) return
  try {
    const value = JSON.parse(event.payload) as Record<string, unknown>
    const scheduleId = typeof value['schedule_id'] === 'string' ? value['schedule_id'] : ''
    const runId = typeof value['run_id'] === 'string' ? value['run_id'] : ''
    const workspacePath = typeof value['workspace_path'] === 'string' ? value['workspace_path'] : ''
    if (!scheduleId || !runId || !workspacePath) return
    const modern = typeof value['owner_scope'] === 'string'
    // New journal entries are exact run-scoped immutable linkage. The old
    // event format was schedule-scoped and only the known Windows UI ID
    // shape can be recovered without inventing a project association.
    if (modern) {
      if (value['owner_scope'] !== workspacePath || event.taskId !== runId || (value['chat_mode'] !== 'shared' && value['chat_mode'] !== 'new_per_run')) return
    } else if (event.taskId !== scheduleId || !scheduleId.startsWith(`schedule:${workspacePath}:`) || value['chat_mode'] !== undefined) return
    const chatMode = value['chat_mode'] === 'shared' ? 'shared' : 'new_per_run'
    const prompt = typeof value['prompt'] === 'string' ? value['prompt'] : undefined
    if (event.eventType === 'automation.run_finished') {
      // Old drivers could label a nonterminal Ok as success. Only the new
      // exact persisted workflow state is accepted as terminal evidence.
      if (!modern) return
      const outcome = value['outcome']
      const state = value['workflow_state']
      if ((outcome === 'succeeded' && state === 'completed') ||
          (outcome === 'failed' && (state === 'failed' || state === 'degraded')) ||
          (outcome === 'cancelled' && state === 'cancelled')) {
        const errorCode = typeof value['error_code'] === 'string' ? value['error_code'] : undefined
        void shellChats.completeAutomationChat(workspacePath, scheduleId, runId, chatMode, outcome, errorCode, prompt).catch(() => undefined)
      }
      return
    }
    void shellChats.createAutomationChat(workspacePath, scheduleId, runId, prompt ?? `Запуск расписания ${scheduleId}`, chatMode).catch(() => undefined)
  } catch {
    // Keep the durable lifecycle event visible on a malformed projection.
  }
}

/**
 * Source updater.
 *
 * A development run is never updated: it already builds from the developer's own
 * checkout, and `app.getPath('exe')` there points at the Electron binary in
 * `node_modules` rather than at an installation.
 */
/**
 * Набор рантайма распознавания речи.
 *
 * Сервис живёт отдельно от `UpdateService`: обновление продукта и загрузка
 * речевого рантайма — разные решения пользователя и разные релизные ассеты.
 * Общими остаются только репозиторий и способ добыть токен GitHub.
 */
let mainEgressSession: Electron.Session | null = null

function mainFetch(input: string | Request | URL, init?: RequestInit): Promise<Response> {
  if (!mainEgressSession) {
    // Use an isolated partition without renderer webRequest blocks while keeping
    // Chromium's network stack (Windows proxy and certificate store).
    mainEgressSession = session.fromPartition('evohime-main-egress', { cache: false })
  }
  const target = input instanceof URL ? input.toString() : input
  return mainEgressSession.fetch(target, init)
}

function createListenerRuntimeService(): ListenerRuntimeService {
  const config = loadUpdateConfig({
    dataDirectory: dataDirectory(),
    executablePath: app.getPath('exe'),
    packaged: app.isPackaged
  })
  return new ListenerRuntimeService({
    toolsDirectory: join(dataDirectory(), 'tools', 'listener'),
    // Electron's network stack honours the Windows proxy/certificate store;
    // Node/undici fetch does not reliably do so on a desktop installation.
    fetch: mainFetch,
    repositoryUrl: config.repositoryUrl,
    // Токен только повышает лимит анонимных запросов к GitHub; его отсутствие
    // не ошибка, поэтому неудачный поиск даёт `null`, а не отказ.
    resolveToken: () =>
      resolveGithubToken({ configured: config.githubToken })
        .then((found) => found?.token ?? null)
        .catch(() => null),
    emit: (status) => broadcast({ kind: 'listener-runtime', status }),
    log
  })
}

function createOllamaRuntimeService(): OllamaRuntimeService {
  return new OllamaRuntimeService({
    // Electron's network stack honours the Windows proxy/certificate store.
    fetch: mainFetch,
    // A Chromium client/filter can reject executable downloads before an HTTP
    // response exists. Node's transport provides a narrow fallback for that
    // specific error while the URL/redirect allowlist remains in the service.
    fallbackFetch: globalThis.fetch,
    emit: (status) => broadcast({ kind: 'ollama-runtime', status }),
    log: (level, event, fields) => {
      log(level, event, fields)
      if (event === 'shell.ollama_download_fallback') {
        const diagnostic: ShellDiagnostic = {
          event,
          errorCode: 'client_blocked',
          source: 'electron_transport',
          operation: 'ollama.download'
        }
        broadcast({ kind: 'diagnostic', diagnostic })
      }
    }
  })
}

function relaunchHiddenFlagPath(): string {
  return join(dataDirectory(), 'update-state', 'relaunch-hidden.flag')
}

function consumeRelaunchHiddenFlag(): boolean {
  const flagPath = relaunchHiddenFlagPath()
  if (!existsSync(flagPath)) return false
  try {
    unlinkSync(flagPath)
  } catch {
    // ignore cleanup failure
  }
  return postUpdateLaunch
}

function markRelaunchHiddenIfNeeded(): void {
  if (!mainWindow || mainWindow.isDestroyed() || mainWindow.isVisible()) return
  try {
    const flagPath = relaunchHiddenFlagPath()
    mkdirSync(dirname(flagPath), { recursive: true })
    writeFileSync(flagPath, '1', { encoding: 'utf8' })
  } catch {
    // non-fatal
  }
}

function startHiveIdlePolling(hiveDaemon: ReturnType<typeof createHiveDaemonClient>): void {
  if (hiveIdlePollTimer !== null) return
  const refresh = async (): Promise<void> => {
    if (hiveIdlePollInFlight) return
    hiveIdlePollInFlight = true
    try {
      const result = await hiveDaemon.getHiveState?.()
      const blocker: HiveAutoApplyBlocker | null = result?.available === true
        ? hiveAutoApplyBlocker(result.snapshot) : 'hive_daemon_unavailable'
      hiveIdleObservation = { hasNoActiveWork: blocker === null, observedAtMs: Date.now(), blocker }
    } catch {
      hiveIdleObservation = { hasNoActiveWork: false, observedAtMs: Date.now(), blocker: 'hive_daemon_unavailable' }
    } finally {
      hiveIdlePollInFlight = false
    }
  }
  void refresh()
  hiveIdlePollTimer = setInterval(() => { void refresh() }, HIVE_IDLE_POLL_INTERVAL_MS)
  hiveIdlePollTimer.unref?.()
}

function isShellBusy(requireAuthoritativeState = false): boolean {
  const state = client?.state
  if (requireAuthoritativeState && (!state || state.connection !== 'connected' || !Array.isArray(state.activeTaskIds))) return true
  const ids = state?.activeTaskIds
  if (ids !== undefined ? ids === null || ids.length > 0 : activeCoreTaskIds.size > 0) return true
  if (requireAuthoritativeState) return !lastRepairStatusKnown
  return lastRepairStatus !== null && ['diagnosing', 'repairing', 'committing', 'pushing'].includes(lastRepairStatus.phase)
}

// Only emit at state transitions, and only a fixed reason code. The check stays read-only.
function recordAutoApplyDecision(blocker: AutoApplyIdleBlocker | HiveAutoApplyBlocker | AutoApplyWorkerBlocker | 'window_unavailable' | null): boolean {
  if (lastAutoApplyBlocker !== blocker) {
    log('info', 'updater.auto_apply_decision', { reason: blocker ?? 'eligible', eligible: blocker === null })
    lastAutoApplyBlocker = blocker
  }
  return blocker === null
}

function isIdleForAutoApply(): boolean {
  if (isShellBusy(true)) {
    const state = client?.state
    if (!state || state.connection !== 'connected' || !Array.isArray(state.activeTaskIds)) return recordAutoApplyDecision('core_state_unknown')
    if (state.activeTaskIds.length > 0) return recordAutoApplyDecision('core_active_tasks')
    return recordAutoApplyDecision('repair_state_not_safe')
  }
  const now = Date.now()
  if (!mainWindow || mainWindow.isDestroyed()) return recordAutoApplyDecision('window_unavailable')
  const blocker = autoApplyIdleBlocker({
    connected: lastShellState?.connection === 'connected',
    activeTaskIds: lastShellState?.activeTaskIds,
    rendererWorkBusy,
    windowFocused: mainWindow.isFocused(),
    repairPhase: lastRepairStatus?.phase ?? null,
    repairStatusKnown: lastRepairStatusKnown,
    hiveSnapshotHasNoActiveWork: hiveIdleObservation?.hasNoActiveWork ?? null,
    hiveSnapshotObservedAtMs: hiveIdleObservation?.observedAtMs ?? null,
    hiveSnapshotMaxAgeMs: HIVE_IDLE_MAX_AGE_MS,
    nowMs: now,
    lastEvaActivityAtMs,
    lastCoreEventAtMs,
    lastVoiceCommandAtMs,
    quietMs: IDLE_APPLY_QUIET_MS
  })
  return recordAutoApplyDecision(blocker === 'hive_state_not_idle'
    ? hiveIdleObservation?.blocker ?? blocker
    : blocker)
}

function createUpdateService(hiveDaemon: ReturnType<typeof createHiveDaemonClient>): UpdateController {
  const config = loadUpdateConfig({
    dataDirectory: dataDirectory(),
    executablePath: app.getPath('exe'),
    packaged: app.isPackaged
  })
  const enabled = config.enabled && app.isPackaged
  if (enabled) {
    startHiveIdlePolling(hiveDaemon)
    const service = new ModuleUpdateService({
      dataDirectory: dataDirectory(),
      branch: config.branch,
      enabled: true,
      updaterPath: resolveInstalledUpdaterPath(dirname(app.getPath('exe'))),
      installDirectory: dirname(app.getPath('exe')),
      intervalMs: config.checkIntervalMs,
      periodicCheck: true,
      autoStage: true,
      autoApplyOnIdle: true,
      canAutoApplyOnIdle: isIdleForAutoApply,
      onAutoApplyWorkerBlocked: (reason) => { recordAutoApplyDecision(reason) },
      onBeforeAutoApply: markRelaunchHiddenIfNeeded,
      skipLaunchGate: postUpdateLaunch || updaterCheckedLaunch,
      launchUpdaterOnApply: (automatic) => launchStandaloneUpdaterForApply(
        dirname(app.getPath('exe')),
        automatic,
        automatic ? markRelaunchHiddenIfNeeded : undefined
      ),
      emit: (status) => {
        if (lastUpdateStatus?.phase !== status.phase) {
          log('info', 'updater.background_phase', { phase: status.phase, availableCount: status.availableModules?.length ?? 0 })
          if (status.phase !== 'ready') lastAutoApplyBlocker = undefined
        }
        lastUpdateStatus = status
        broadcast({ kind: 'update', status })
      },
      quitForApply: quitForUpdate
    })
    lastUpdateStatus = service.status
    return service
  }
  const service = new UpdateService({
    config: {
      ...config,
      enabled,
      launchPolicy: postUpdateLaunch ? 'off' : enabled ? config.launchPolicy : 'off'
    },
    emit: (status) => {
      lastUpdateStatus = status
      broadcast({ kind: 'update', status })
    },
    log,
    // The UI shows one build line; the whole output stays on disk, because a
    // failed rebuild cannot be explained from its last line alone.
    buildLog: new BuildLog(join(logDirectory(), 'update-build.log')),
    quit: quitForUpdate
  })
  lastUpdateStatus = service.status
  return service
}

/** Grace period before the shell stops asking to exit and simply exits. */
const UPDATE_QUIT_GRACE_MS = 5_000

/**
 * Ends the process so the staged package can replace the installed files.
 *
 * `app.quit()` on its own is not enough: with keep-alive on, the tray cancels
 * the window close and hides the window instead, and the shell keeps running.
 * The transaction then waits for a process that never exits, finds the
 * installation still locked by it, and gives up — the update stays unapplied
 * while the UI sits in «Применяю обновление…» forever. Quitting goes through the
 * tray's own quit path, which clears that veto, and the timer is the backstop
 * for anything else that could refuse to close.
 */
function launchStandaloneUpdaterForApply(installDirectory: string, automatic = false, onSafeAutoApply?: () => void): boolean {
  if (automatic && !isIdleForAutoApply()) return true
  if (automatic) onSafeAutoApply?.()
  if (isShellBusy()) {
    const ids = client?.state.activeTaskIds
    log('info', 'shell.update_deferred_while_busy', {
      activeTasks: ids?.length ?? activeCoreTaskIds.size,
      activityUnknown: ids === null,
      taskIds: ids ?? [],
      repairPhase: lastRepairStatus?.phase ?? null
    })
    return true
  }
  const updaterExecutable = join(installDirectory, 'updater', 'EvoHimeUpdater.exe')
  if (!existsSync(updaterExecutable)) return false
  try {
    log('info', 'shell.launch_standalone_updater', { updaterExecutable, installDirectory })
    const child = spawn(updaterExecutable, ['--evohime-updater', '--install-dir', installDirectory], {
      cwd: installDirectory,
      detached: true,
      stdio: 'ignore',
      windowsHide: true
    })
    child.unref()
    quitForUpdate()
    return true
  } catch (error) {
    log('error', 'shell.launch_standalone_updater_failed', { error })
    return false
  }
}

function quitForUpdate(): void {
  if (tray) {
    tray.forceQuit()
  } else {
    app.quit()
  }
  const timer = setTimeout(() => {
    log('warn', 'shell.update_quit_forced', {})
    exitAfterLoggerFlush(0)
  }, UPDATE_QUIT_GRACE_MS)
  timer.unref?.()
}

/**
 * Applies newly stored credentials. Core builds its model gateway from the
 * environment at startup, so the supervisor that owns it is restarted and the
 * pipe client reconnects to the fresh session.
 */
async function restartCore(explicit = true): Promise<boolean> {
  return (await supervisorRecovery.attempt(performCoreRestart, explicit)) ?? false
}

async function performCoreRestart(): Promise<boolean> {
  if (supervisorRecovery.isStopped) return false
  log('info', 'shell.core_restart_requested', {})
  const activeClient = client
  activeClient?.beginPlannedRestart()
  stopSupervisor()
  const launch = await ensureSupervisorSession(true)
  const ready = activeClient ? activeClient.waitForConnected() : Promise.resolve(false)
  activeClient?.start()
  if (launch.developerLaunch) {
    activeClient?.endPlannedRestart()
    log('warn', 'shell.core_restart_no_supervisor', {})
    return false
  }
  return confirmCoreRestart(ready, () => {
    activeClient?.endPlannedRestart()
    log('warn', 'shell.core_restart_not_connected', {})
  })
}

/** Kills the supervisor we own; its Job Object takes Core down with it. */
function stopSupervisor(): void {
  const child = supervisorProcess
  supervisorProcess = null
  if (child && !child.killed) {
    child.kill()
  }
  const pid = readLaunchContext().supervisorPid
  if (pid && pid !== child?.pid && processIsSupervisor(pid)) {
    try {
      process.kill(pid)
    } catch (error) {
      log('warn', 'shell.supervisor_kill_failed', { error })
    }
  }
}

async function ensureSupervisorSession(
  force = false
): Promise<ReturnType<typeof readLaunchContext>> {
  const current = readLaunchContext()
  if (supervisorRecovery.isStopped) return current
  if (!force && await hasLiveSupervisorAsync(current, processIsSupervisorAsync)) {
    return current
  }
  if (!current.developerLaunch) {
    log('warn', 'shell.stale_supervisor_context', { pid: current.supervisorPid ?? 0 })
  }

  const supervisorPath = supervisorExecutablePath()
  if (supervisorRecovery.isStopped) return current
  if (!supervisorPath || !existsSync(supervisorPath)) {
    log('warn', 'shell.supervisor_missing', {})
    return current
  }
  const child = spawn(supervisorPath, [], {
    cwd: dirname(supervisorPath),
    detached: false,
    windowsHide: true,
    stdio: 'ignore',
    env: supervisorEnvironment(
      {
        ...process.env,
        // The transaction worker starts this shell while its transaction is
        // still open. Supervisor must not recover that live transaction before
        // the shell reports health and the worker commits it.
        EVOHIME_POST_UPDATE: postUpdateLaunch ? '1' : undefined,
        // Credentials stored through the settings surface win over anything
        // the ambient environment carries, so the UI is the single source of
        // truth.
        ...(providers?.environment() ?? {})
      },
      coreExecutablePath(),
      dataDirectory()
    )
  })
  supervisorProcess = child
  child.once('error', (error) => {
    log('error', 'shell.supervisor_process_error', { error })
  })
  child.once('exit', (code, signal) => {
    if (supervisorProcess === child) supervisorProcess = null
    log('warn', 'shell.supervisor_exited', { code: code ?? -1, signal: signal ?? '' })
  })
  child.unref()
  log('info', 'shell.supervisor_started', {})

  // Update rollback may retry a locked Electron file for up to 30 seconds
  // before the supervisor can publish its fresh launch context.
  const deadline = Date.now() + 45_000
  while (Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 100))
    if (supervisorRecovery.isStopped) {
      if (!child.killed) child.kill()
      return readLaunchContext()
    }
    const next = readLaunchContext()
    // The context file may still contain the previous supervisor session for
    // a short time after spawn. Returning it immediately makes the liveness
    // monitor kill the freshly started client because it observes the stale
    // PID. Accept only the context whose recorded owner is alive.
    if (await hasLiveSupervisorAsync(next, processIsSupervisorAsync)) return next
  }
  log('warn', 'shell.supervisor_context_timeout', {})
  return readLaunchContext()
}

function processIsSupervisor(pid: number): boolean {
  if (process.platform !== 'win32') return processIsAlive(pid)
  try {
    const output = execFileSync('tasklist.exe', ['/FI', `PID eq ${pid}`, '/FO', 'CSV', '/NH'], {
      encoding: 'utf8',
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'ignore']
    }).trim()
    const imageName = output.match(/^"([^"]+)"/)?.[1]
    return isSupervisorImageName(imageName)
  } catch {
    return false
  }
}

function processIsAlive(pid: number): boolean {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

function processIsSupervisorAsync(pid: number): Promise<boolean> {
  if (process.platform !== 'win32') return Promise.resolve(processIsAlive(pid))
  return new Promise((resolve) => {
    execFile(
      'tasklist.exe',
      ['/FI', `PID eq ${pid}`, '/FO', 'CSV', '/NH'],
      { encoding: 'utf8', windowsHide: true },
      (error, stdout) => {
        if (error) {
          resolve(false)
          return
        }
        const imageName = stdout.trim().match(/^"([^"]+)"/)?.[1]
        resolve(isSupervisorImageName(imageName))
      }
    )
  })
}

/**
 * The transaction worker keeps the previous installation until this marker
 * appears. It is written only after the new shell has authenticated with Core.
 */
function writeUpdateHealth(path: string): void {
  if (!app.isPackaged) return
  try {
    mkdirSync(dirname(path), { recursive: true })
    writeFileSync(path, JSON.stringify({ healthy: true, pid: process.pid, writtenAtMs: Date.now() }), {
      encoding: 'utf8', mode: 0o600
    })
  } catch (error) {
    log('warn', 'shell.update_health_write_failed', { error })
  }
}

function supervisorExecutablePath(): string | null {
  return process.env['EVOHIME_SUPERVISOR_EXE'] || packagedSibling('evohime-supervisor.exe')
}

function coreExecutablePath(): string | null {
  return process.env['EVOHIME_CORE_EXE'] || packagedSibling('evohime-core.exe')
}

function packagedSibling(name: string): string | null {
  const candidates = [
    join(process.resourcesPath, '..', name),
    join(process.cwd(), name),
    join(app.getAppPath(), '..', name)
  ]
  return candidates.find((candidate) => existsSync(candidate)) ?? candidates[0] ?? null
}

function notifyTask(kind: TaskNoticeKind): void {
  if (!mainWindow || mainWindow.isDestroyed()) return
  const messages: Record<TaskNoticeKind, readonly [string, string]> = {
    completed: ['Задача завершена', 'Task completed'],
    failed: ['Задача завершилась с ошибкой', 'Task failed'],
    attention: ['Задача требует внимания', 'Task needs attention'],
    approval: ['Задаче требуется разрешение', 'Task requires approval']
  }
  try {
    const delivery = notificationDelivery(!mainWindow.isVisible() || mainWindow.isMinimized(), Notification.isSupported(), notificationSounds)
    if (delivery === 'toast' || delivery === 'silent-toast') {
      // The OS notification owns its sound. Do not play a second beep as well.
      new Notification({ title: 'EvoHime', body: messages[kind][shellLocale === 'en' ? 1 : 0], silent: delivery === 'silent-toast' }).show()
    } else if (delivery === 'beep') {
      // Use the system sound/volume without changing Windows audio settings.
      shell.beep()
    }
  } catch {
    // Sound/notification errors must never affect task processing.
    log('warn', 'shell.task_notice_failed', {})
  }
}

function handleRendererFailure(reason: string): void {
  log('error', 'shell.renderer_failure', { reason })
  if (!mainWindow || mainWindow.isDestroyed() || recoveryMode) {
    return
  }
  if (reloadLimiter.record() === 'reload') {
    void loadRenderer(mainWindow)
    return
  }
  // Past the reload budget the shell stops looping and keeps a minimal
  // recovery surface so diagnostics can still be exported.
  recoveryMode = true
  log('error', 'shell.recovery_mode', { failures: reloadLimiter.recentFailures })
}

function monitorSupervisorLiveness(supervisorExpected: boolean): NodeJS.Timeout {
  let verifiedPid: number | null = null
  let ticksSinceVerify = 0
  let verifying = false

  const handleLost = (pid: number): void => {
    if (!supervisorRecovery.canAttempt) return
    log('error', 'shell.supervisor_owner_lost', { pid })
    verifiedPid = null
    void restartCore(false).catch((error: unknown) => {
      log('error', 'shell.supervisor_recovery_failed', { error })
    })
  }

  const timer = setInterval(() => {
    if (supervisorRecovery.isStopped) return
    const launch = readLaunchContext()
    const pid = launch.supervisorPid
    if (missingSupervisorContext(supervisorExpected, launch)) {
      handleLost(pid ?? 0)
      return
    }
    if (launch.developerLaunch || !pid) return
    if (!processIsAlive(pid)) {
      handleLost(pid)
      return
    }
    ticksSinceVerify += 1
    if (verifiedPid === pid && ticksSinceVerify < 30) return
    if (verifying) return
    verifying = true
    void processIsSupervisorAsync(pid)
      .then((ok) => {
        if (ok) {
          verifiedPid = pid
          ticksSinceVerify = 0
        } else if (!processIsAlive(pid)) {
          handleLost(pid)
        } else {
          log('warn', 'shell.supervisor_identity_unverified', { pid })
        }
      })
      .finally(() => {
        verifying = false
      })
  }, 1_000)
  timer.unref()
  return timer
}
