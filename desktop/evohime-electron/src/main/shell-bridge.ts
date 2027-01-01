import { parseFileReference } from '@shared/file-reference'
import { windowPalette, type WindowPalette } from '@shared/window-theme'
import { BrowserWindow, clipboard, dialog, ipcMain, shell, type IpcMainInvokeEvent } from 'electron'
import { mkdir, readFile, realpath, stat, writeFile } from 'node:fs/promises'
import { randomUUID } from 'node:crypto'
import { basename, dirname, extname, isAbsolute, join, sep, win32 } from 'node:path'

import {
  HIVE_SYSTEM_CHAT_ID,
  PROVIDER_KINDS,
  RENDERER_COMMANDS,
  defaultRequestPacing,
  type AmbientHotkeyStatus,
  type AppLocale,
  type AppTheme,
  type CommandFailure,
  type CoreEvent,
  type PermissionMode,
  type ProviderKind,
  type ProviderProfileId,
  type ProviderSummary,
  type FreeAccessProbePolicy,
  type FreeAccessRoutingMode,
  type RejectedComposerAttachment,
  type RendererCommand,
  type ShellEvent,
  type StagedComposerAttachment,
  type StagedComposerAttachments
} from '@shared/api'
import type { HiveCityMapClient } from './hive-daemon-client'
import {
  CLIPBOARD_CHANNEL,
  EVENT_CHANNEL,
  INVOKE_CHANNEL,
  OPEN_EXTERNAL_CHANNEL,
  SET_LOCALE_CHANNEL,
  SET_NOTIFICATION_SOUNDS_CHANNEL,
  SET_THEME_CHANNEL
} from '@shared/channels'

import type { ShellLog } from './diagnostics/logger'
import { safeDiagnosticDeviceId } from './diagnostics/device-id'
import type { CodexService } from './codex-service'
import type { RepairService } from './repair-service'
import type { CorePipeClient } from './ipc/pipe-client'
import type { LocalAssistantOwnerEffects } from './local-assistant-owner-effects'
import type { OrdinaryProjectCreateQueue } from './ordinary-project-create-queue'
import { requestHiveProjectInstruction, validateHiveProjectInstructionRequest } from './hive-project-instruction'
import { requestHiveProjectSpecialists } from './hive-project-specialists'
import { requestAntigravityProbe } from './antigravity-probe'
import { requestNativeOwnerAdmission } from './native-owner-admission'
import { ensurePrivateNativeChatContext, privateNativeChatContextMatches } from './native-chat-context'
import { validateSpecialistRequest } from '@shared/hive-project-specialists'
import { ChatStoreError, MAX_PROMPT_CHARS, nativeChatRevision, ownerOrdinaryChatIds, type ChatStore } from './chat-store'
import { normalizeWorkspacePath, type CoreProjectBinding, type ProjectReferenceSet } from './workspace-store'
import { parseProjectRegistration } from './project-registration'
import { executePersonalDelegation } from './personal-project-delegation'
import { rememberHiveAutonomyChoice, rememberHiveAutonomyModeChoice } from './hive-autonomy-session'
import { resolveIdentity, resolveRepository } from './identity'
import {
  defaultCompatibleProfileSummary,
  normalizeApiKey,
  normalizeBaseUrl,
  isProviderProfileId,
  normalizeCloudflareAccountId,
  normalizeModel,
  normalizeLiteRouterKeyName,
  normalizeRequestPacing,
  normalizeModelRateLimits,
  normalizeRemovedModelLimitCards,
  type ProviderStore
} from './provider-store'
import { isAllowedExternalUrl } from './security-policy'
import type { ListenerRuntimeService } from './update/listener-runtime'
import type { OllamaRuntimeService } from './ollama-runtime'
import type { UpdateController } from './update/update-service'
import type { ConfigureProjectRequest, RegisterProjectRequest, WorkspaceService } from './workspace-service'

/**
 * Translates the narrow renderer API into `desktop-ipc-v1` commands.
 *
 * Every payload is shape-checked here before it is forwarded, but that check is
 * a robustness measure only: Core remains the single security authority and
 * re-validates capability, policy, paths and approvals for each command.
 */

const MAX_TEXT_FIELD_CHARS = 4_096
const MAX_CLIPBOARD_CHARS = 64 * 1024
const MAX_TRACE_EXPORT_BYTES = 16 * 1024 * 1024
const MAX_REVIEW_PLAN_BYTES = 512 * 1024
/** One composer attachment may not exceed the Core preview reader limit. */
const MAX_COMPOSER_ATTACHMENT_BYTES = 64 * 1024 * 1024
/** Keeps one staging request bounded regardless of how many files were dropped. */
const MAX_COMPOSER_ATTACHMENTS = 32
const RESERVED_WINDOWS_NAMES = /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\..*)?$/i
const TRACE_URL_PATTERN = /\b(?:https?|wss?|file|ftp):\/\/[^\s"'<>]+/i
const TRACE_SENSITIVE_ASSIGNMENT_PATTERN = /((?:["'](?:prompt|secret|token|password|api[_-]?key|authorization)["']|\b(?:prompt|secret|token|password|api[_-]?key|authorization))\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,}]+)/gi

type QueueAccepted={readonly ok:true;readonly value:{readonly accepted:true;readonly queued:true;readonly queueState:'queued'|'dispatch_unknown'|'dispatched'|'settled'}}
function requestQueueAdmission(client:CorePipeClient,command:Parameters<CorePipeClient['sendConnectedOnly']>[0],chatId:string,taskId:string,messageId:string,expectedGeneration?:string):Promise<QueueAccepted|CommandFailure>{
  const live=()=>expectedGeneration===undefined||(!!expectedGeneration&&client.ownerSessionGeneration===expectedGeneration&&client.state.connection==='connected'&&client.state.capabilities.includes('ordinary_chat_native_owner_v2'))
  const requestId=randomUUID()
  return new Promise(resolve=>{
    let done=false
    const finish=(result:QueueAccepted|CommandFailure)=>{
      if(done)return
      done=true;clearTimeout(timer);client.off('core-event',receive);resolve(result)
    }
    const receive=(event:CoreEvent)=>{
      if(!live()){finish(failure('timeout','Поступление сообщения в очередь не подтверждено.'));return}
      if(event.eventType!=='conversation.turn_queue.result'||event.sequenceId!==0)return
      try{
        const body=asRecord(JSON.parse(event.payload))
        if(body['request_id']!==requestId)return
        if(body['conversation_id']!==chatId||body['task_id']!==taskId||body['client_message_id']!==messageId)return
        if(body['accepted']===false){finish(failure('protocol-error','Core отклонил сообщение очереди.'));return}
        const state=body['state']
        if(body['accepted']===true&&(state==='queued'||state==='dispatch_unknown'||state==='dispatched'||state==='settled')){
          finish({ok:true,value:{accepted:true,queued:true,queueState:state}})
        } else if(body['accepted']===true&&state==='rejected')finish(failure('protocol-error','Сообщение отклонено.'))
      }catch{ /* malformed response is not a receipt */ }
    }
    const timer=setTimeout(()=>finish(failure('timeout','Поступление сообщения в очередь не подтверждено.')),8000)
    client.on('core-event',receive)
    if(!live()||!client.sendConnectedOnly({ ...command,requestId }))finish(failure('timeout','Поступление сообщения в очередь не подтверждено.'))
  })
}
function resumeQueuedTurn(client:CorePipeClient,chatId:string,taskId:string):Promise<{ok:true;value:{accepted:true}}|CommandFailure>{
  const requestId=randomUUID()
  return new Promise(resolve=>{
    let done=false
    const finish=(result:{ok:true;value:{accepted:true}}|CommandFailure)=>{
      if(done)return
      done=true;clearTimeout(timer);client.off('core-event',receive);resolve(result)
    }
    const receive=(event:CoreEvent)=>{
      if(event.eventType!=='local_assistant_owner_task.result'||event.sequenceId!==0)return
      try{
        const body=asRecord(JSON.parse(event.payload))
        if(body['request_id']!==requestId)return
        if(body['accepted']===false){finish(failure('protocol-error','Сообщение нельзя возобновить.'));return}
        const value=asRecord(body['result'])
        if(body['accepted']===true&&value['state']==='queued'&&value['conversation_id']===chatId&&value['task_id']===taskId)finish({ok:true,value:{accepted:true}})
      }catch{ /* malformed response is not a receipt */ }
    }
    const timer=setTimeout(()=>finish(failure('timeout','Возобновление очереди не подтверждено.')),8000)
    client.on('core-event',receive)
    if(!client.sendConnectedOnly({requestId,remoteConversationChannels:{schemaVersion:1,operation:'local_bridge.owner_queue_resume',
      connectionId:'local-assistant-ordinary-queue',expectedVersion:0,idempotencyKey:requestId,
      payload:Buffer.from(JSON.stringify({conversation_id:chatId,task_id:taskId}),'utf8')}}))finish(failure('timeout','Возобновление очереди не подтверждено.'))
  })
}

function applyWorkspacePermissionMode(client: CorePipeClient, mode: PermissionMode | undefined): void {
  if (mode === undefined) return
  client.send({ permissionMode: { mode } })
}

/** Core's direct response is correlated by the one-time frame request ID.
 * No broadcast/storage event is accepted as confirmation of a folder grant. */
function configureProjectReferences(client: CorePipeClient, request: ConfigureProjectRequest): Promise<ProjectReferenceSet> {
  const requestId = randomUUID()
  if (client.state.connection !== 'connected') return Promise.reject(new Error('project-config-unknown-result'))
  return new Promise((resolve, reject) => {
    const finish = (error?: Error, value?: ProjectReferenceSet) => {
      clearTimeout(timer)
      client.off('core-event', receive)
      if (error || !value) reject(error ?? new Error('project-config-rejected'))
      else resolve(value)
    }
    const receive = (event: CoreEvent) => {
      if (event.eventType !== 'workspace_sets.project_configured') return
      let raw: unknown
      try { raw = JSON.parse(event.payload) } catch { return }
      const result = asRecord(raw)
      if (result['request_id'] !== requestId) return
      const projection = asRecord(result['projection'])
      const ids = projection['reference_root_ids']
      if (result['ok'] !== true || projection['set_id'] !== request.setId
        || projection['version'] !== request.expectedVersion + 1
        || typeof projection['content_hash'] !== 'string' || !/^[0-9a-f]{64}$/.test(projection['content_hash'])
        || !Array.isArray(ids) || ids.length !== request.references.length
        || ids.some((id, index) => id !== request.references[index]?.rootId)) {
        finish(new Error('project-config-rejected'))
        return
      }
      finish(undefined, {setId: request.setId, version: request.expectedVersion + 1, contentHash: projection['content_hash'], references: request.references})
    }
    const timer = setTimeout(() => finish(new Error('project-config-unknown-result')), 15_000)
    client.on('core-event', receive)
    const result = client.send({
      requestId,
      workspaceSets: {schemaVersion: 1, setId: request.setId, operation: 'configure_project',
        expectedVersion: request.expectedVersion, idempotencyKey: request.idempotencyKey,
        payload: Buffer.from(JSON.stringify({
          name: request.name, primary_path: request.primaryPath, expected_hash: request.expectedHash,
          references: request.references.map(reference => ({root_id: reference.rootId, path: reference.path}))
        }), 'utf8')}
    })
    if (result !== 'queued') finish(new Error('project-config-unknown-result'))
  })
}

/** Native-picker registration has a request-specific acknowledgement.
 * It cannot be invoked through generic core.workspaceSets. */
export function registerCoreProject(client: CorePipeClient, request: RegisterProjectRequest): Promise<CoreProjectBinding> {
  const requestId = randomUUID()
  if (client.state.connection !== 'connected') return Promise.reject(new Error('project-registration-unavailable'))
  return new Promise((resolve, reject) => {
    const finish = (binding?: CoreProjectBinding) => {
      clearTimeout(timer)
      client.off('core-event', receive)
      if (binding) resolve(binding)
      else reject(new Error('project-registration-rejected'))
    }
    const receive = (event: CoreEvent) => {
      if (event.eventType !== 'workspace_sets.project_registered') return
      let raw: unknown
      try { raw = JSON.parse(event.payload) } catch { return }
      if (asRecord(raw)['request_id'] !== requestId) return
      finish(parseProjectRegistration(raw, requestId, request))
    }
    const timer = setTimeout(() => finish(), 5_000)
    client.on('core-event', receive)
    const result = client.send({
      requestId,
      workspaceSets: { schemaVersion: 1, setId: request.projectId,
        operation: 'register_shell_project', expectedVersion: request.expectedVersion, idempotencyKey: requestId,
        payload: Buffer.from(JSON.stringify({ title: request.title, workspace_path: request.workspacePath }), 'utf8') }
    })
    if (result !== 'queued') finish()
  })
}

/** Native Shell bootstrap only; no renderer command can add a path here. */
export function startSavedProjectRegistration(client: CorePipeClient, workspaces: WorkspaceService): void {
  let connected = false
  let generation = 0
  let running = false
  const live = (): boolean => client.state.connection === 'connected'
    && client.state.capabilities.includes('local_assistant_ordinary_tasks')
  const reconcile = (): void => {
    const current = live()
    if (connected === current) return
    connected = current
    generation += 1
    if (!current || running) return
    const epoch = generation
    running = true
    void workspaces.registerRememberedProjects(request => registerCoreProject(client, request),
      () => connected && generation === epoch && live())
      .catch(() => undefined).finally(() => {
        running = false
        // A reconnect that arrived during the bounded previous pass gets its
        // own pass; do not loop on rejected registrations in one connection.
        if (connected && generation !== epoch) {
          connected = false
          reconcile()
        }
      })
  }
  client.on('state', reconcile)
  reconcile()
}

function projectConfigFailure(error: unknown): CommandFailure {
  const message = error instanceof Error ? error.message : ''
  if (message === 'overlapping-project-folders') return failure('invalid-payload', 'Дополнительная папка не может совпадать с другой папкой проекта или находиться внутри неё.')
  if (message === 'project-config-unknown-result') return failure('protocol-error', 'Ответ ядра не получен. Повтори сохранение с теми же настройками.')
  if (message === 'project-config-rejected') return failure('protocol-error', 'Настройки папок отклонены ядром. Проверьте папки и актуальность проекта.')
  if (message === 'folders-saved-instructions-not-saved') return failure('protocol-error', 'Папки сохранены. Инструкция изменилась; открой настройки заново.')
  return failure('protocol-error', 'Не удалось сохранить настройки. Проверьте папку и актуальность инструкции.')
}

export interface ShellBridgeOptions {
  readonly client: CorePipeClient
  readonly deviceId?: string
  readonly diagnosticCoreVersion?: () => string | null
  readonly workspaces: WorkspaceService
  readonly providers: ProviderStore
  readonly codex: CodexService
  readonly repair: RepairService
  readonly chats: ChatStore
  readonly ownerEffects?:()=>LocalAssistantOwnerEffects|null
  readonly ownerProjectCreateQueue?:()=>OrdinaryProjectCreateQueue|null
  readonly ownerProjectCreateLocale?:()=>AppLocale
  /** Correlation-only local renderer acknowledgment; not a forwarded Core command. */
  readonly ownerProjectSpecialistsWindow?: () => BrowserWindow | null
  readonly acknowledgeUiView?: (event: IpcMainInvokeEvent, payload: unknown) => boolean
  readonly acknowledgeUiSnapshot?: (event: IpcMainInvokeEvent, payload: unknown) => boolean
  /** Correlation-only local renderer readiness, never a forwarded Core command. */
  readonly acknowledgeChatLifecycle?: (event: IpcMainInvokeEvent, payload: unknown) => boolean
  /**
   * Relaunches Core so it picks up the stored credentials: the model gateway
   * is built from the environment at Core startup and has no live setter.
   */
  readonly restartCore: () => Promise<boolean>
  /** Owns the source update; the renderer may only observe and trigger it. */
  readonly updates: UpdateController
  /** Owns the speech runtime download; the renderer only observes and asks. */
  readonly listenerRuntime: ListenerRuntimeService
  /** Owns the official Ollama installer; renderer only observes and asks. */
  readonly ollamaRuntime: OllamaRuntimeService
  /**
   * Прямой read-only клиент к `evohime-hive-daemon` для карты-архипелага
   * (plan 199.3). Никогда не бросает: недоступный демон — это типизированный
   * `available: false`, а не ошибка моста.
   */
  readonly hiveDaemon?: HiveCityMapClient
  /**
   * Доступен ли глобальный хоткей паузы. Знает только main: комбинацию мог
   * занять другой процесс, и тогда третья точка входа честно объявляется
   * недоступной, а не изображается работающей.
   */
  readonly ambientHotkey: () => AmbientHotkeyStatus
  /** Applies the renderer's validated appearance language to native shell UI. */
  readonly setLocale: (locale: AppLocale) => void
  /** Applies the renderer's validated theme mode to the native window chrome. */
  readonly setTheme?: (theme: AppTheme, palette?: WindowPalette) => void
  /** Enables native task sounds without exposing an audio or shell primitive. */
  readonly setNotificationSounds?: (enabled: boolean) => void
  readonly exportDiagnostics: (hours?: 1 | 24 | 168 | 336) => Promise<{ cancelled: boolean; path: string }>
  readonly submitDiagnostics?: () => Promise<{ url: string }>
  readonly submitTraceIssue?: (input: import('@shared/task-issue-report').TaskIssueInput) => Promise<{ url: string }>
  readonly log: ShellLog
}

export function registerShellBridge(options: ShellBridgeOptions): void {
  const { log } = options

  ipcMain.handle(INVOKE_CHANNEL, (_event, command: unknown, payload: unknown) => {
    if (typeof command !== 'string' || !isRendererCommand(command)) {
      log('warn', 'shell.unknown_command', {})
      return failure('unknown-command', 'Команда не поддерживается оболочкой.')
    }
    // Only the owning main process can match a fresh pending view request, its
    // exact BrowserWindow/frame and target. The renderer cannot forward this
    // acknowledgment or choose an arbitrary Core operation.
    if (command === 'core.hiveProjectSpecialists') {
      const owner = options.ownerProjectSpecialistsWindow?.()
      try {
        if (!owner || owner.isDestroyed() || _event.sender !== owner.webContents || _event.senderFrame !== owner.webContents.mainFrame) {
          return failure('protocol-error', 'Операция доступна только в основном окне Евы.')
        }
      } catch { return failure('protocol-error', 'Операция доступна только в основном окне Евы.') }
    }
    if (command === 'core.startTask' && asRecord(payload)['preferredRouteHint'] === 'antigravity_native') {
      const owner = options.ownerProjectSpecialistsWindow?.()
      try {
        if (!owner || owner.isDestroyed() || !owner.isVisible() || !owner.isFocused()
          || owner.webContents.isDestroyed() || _event.sender !== owner.webContents
          || _event.senderFrame !== owner.webContents.mainFrame) {
          return failure('protocol-error', 'Нативный запуск доступен только в активном основном окне Евы.')
        }
      } catch { return failure('protocol-error', 'Нативный запуск доступен только в активном основном окне Евы.') }
    }
    if (command === 'core.antigravityProbe') {
      return (async () => {
        const owner = options.ownerProjectSpecialistsWindow?.()
        const currentProject = options.workspaces.list().selected
        const registered = currentProject ? options.workspaces.registeredProject(currentProject) : undefined
        if (!currentProject || !registered) {
          return failure('workspace-unavailable', 'Откройте зарегистрированный проект для проверки Antigravity.')
        }
        if (!owner) return failure('protocol-error', 'Операция доступна только в основном окне Евы.')
        try {
          if (owner.isDestroyed() || !owner.isVisible() || _event.sender !== owner.webContents
            || _event.senderFrame !== owner.webContents.mainFrame || owner.webContents.isDestroyed()) {
            return failure('protocol-error', 'Операция доступна только в основном окне Евы.')
          }
        } catch { return failure('protocol-error', 'Операция доступна только в основном окне Евы.') }
        if (typeof payload !== 'object' || payload === null || Array.isArray(payload) || Object.keys(payload).length !== 0) {
          return failure('invalid-payload', 'Некорректный запрос Antigravity.')
        }
        const status = await requestAntigravityProbe(options.client)
        const refreshed = options.workspaces.registeredProject(currentProject)
        try {
          if (options.workspaces.list().selected !== currentProject || !refreshed
            || refreshed.projectId !== registered.projectId || refreshed.version !== registered.version
            || refreshed.identityDigest !== registered.identityDigest
            || owner.isDestroyed() || !owner.isVisible() || owner.webContents.isDestroyed()
            || _event.sender !== owner.webContents || _event.senderFrame !== owner.webContents.mainFrame) {
            return failure('workspace-unavailable', 'Проект изменился во время проверки Antigravity.')
          }
        } catch { return failure('protocol-error', 'Операция доступна только в основном окне Евы.') }
        return status
          ? { ok: true as const, value: status }
          : failure('protocol-error', 'Core не подтвердил проверку Antigravity.')
      })()
    }
    if (command === 'uiView.ack') {
      return { ok: true, value: { accepted: options.acknowledgeUiView?.(_event, payload) ?? false } }
    }
    if (command === 'uiSnapshot.attest') {
      return { ok: true, value: { accepted: options.acknowledgeUiSnapshot?.(_event, payload) ?? false } }
    }
    if (command === 'chatLifecycle.ready') {
      return {ok:true,value:{accepted:options.acknowledgeChatLifecycle?.(_event,payload)??false}}
    }
    return dispatch(options, command, payload)
  })

  ipcMain.handle(CLIPBOARD_CHANNEL, (_event, text: unknown) => {
    if (typeof text !== 'string' || text.length === 0 || text.length > MAX_CLIPBOARD_CHARS) {
      return false
    }
    clipboard.writeText(text)
    return true
  })

  ipcMain.handle(OPEN_EXTERNAL_CHANNEL, async (_event, url: unknown) => {
    if (typeof url !== 'string' || !isAllowedExternalUrl(url)) {
      log('warn', 'shell.open_external_denied', {})
      return false
    }
    await shell.openExternal(url)
    return true
  })

  ipcMain.on(SET_LOCALE_CHANNEL, (_event, locale: unknown) => {
    if (locale !== 'ru' && locale !== 'en') {
      log('warn', 'shell.invalid_locale', {})
      return
    }
    options.setLocale(locale)
  })

  ipcMain.on(SET_NOTIFICATION_SOUNDS_CHANNEL, (_event, enabled: unknown) => {
    if (typeof enabled !== 'boolean') {
      log('warn', 'shell.invalid_notification_sounds', {})
      return
    }
    options.setNotificationSounds?.(enabled)
  })

  ipcMain.on(SET_THEME_CHANNEL, (_event, theme: unknown, palette: unknown) => {
    if (theme !== 'system' && theme !== 'dark' && theme !== 'light') {
      log('warn', 'shell.invalid_theme', {})
      return
    }
    options.setTheme?.(theme, windowPalette(palette))
  })
}

export function broadcast(event: ShellEvent): void {
  for (const window of BrowserWindow.getAllWindows()) {
    if (!window.isDestroyed()) {
      window.webContents.send(EVENT_CHANNEL, event)
    }
  }
}

/** Keep every explicit renderer start/recovery on exact API-chat IDs behind
 * the same queue that will eventually own a lifecycle mutation. Ordinary
 * chats retain their existing synchronous dispatch behavior. */
function retireDisposableBeforeMutation<T>(chats: ChatStore, identifiers: readonly string[], send: () => T): T | Promise<T | CommandFailure> {
  const ids=ownerOrdinaryChatIds(...identifiers)
  if (ids.length===0) return send()
  return chats.withOrdinaryManualMutation(ids,send).catch(()=>failure('protocol-error','Не удалось подтвердить состояние чата.'))
}

function dispatch(
  options: ShellBridgeOptions,
  command: RendererCommand,
  payload: unknown
): unknown {
  const { client, workspaces, providers, codex, repair, chats, restartCore, updates, listenerRuntime, ollamaRuntime, ambientHotkey, exportDiagnostics, submitDiagnostics, log } =
    options
  switch (command) {
    case 'shell.getState':
      return { ok: true, value: client.state }

    case 'shell.requestResync':
      return accepted(client.requestResync(true))

    case 'shell.exportDiagnostics': {
      const hours = (payload as { hours?: unknown } | null)?.hours
      if (hours !== undefined && hours !== 1 && hours !== 24 && hours !== 168 && hours !== 336) {
        return failure('protocol-error', 'Недопустимый период диагностики.')
      }
      return exportDiagnostics(hours)
        .then((value) => ({ ok: true, value }))
        .catch(() => failure('protocol-error', 'Не удалось сохранить диагностический bundle.'))
    }

    case 'shell.submitDiagnostics':
      return submitDiagnostics
        ? submitDiagnostics().then((value) => ({ ok: true, value })).catch((error) => failure('protocol-error', error instanceof Error ? error.message : 'Не удалось отправить диагностический bundle.'))
        : failure('protocol-error', 'Отправка диагностического bundle недоступна в этой сборке.')

    case 'shell.pickFolder':
    case 'shell.pickHiveProjectFolder': {
      const window = BrowserWindow.getFocusedWindow()
      const dialogOptions: Electron.OpenDialogOptions = {
        title: 'Выбери папку проекта',
        properties: ['openDirectory', 'createDirectory']
      }
      const open = window
        ? dialog.showOpenDialog(window, dialogOptions)
        : dialog.showOpenDialog(dialogOptions)
      return open
        .then((selected) => ({
          ok: true,
          value: {
            cancelled: selected.canceled || selected.filePaths[0] === undefined,
            path: selected.filePaths[0] ?? ''
          }
        }))
        .catch(() => failure('protocol-error', 'Не удалось открыть окно выбора папки проекта.'))
    }

    case 'trace.submitIssue': {
      const value = asRecord(payload)
      const content = value['content']
      if (typeof content !== 'string' || content.length === 0 || content.length > 8 * 1024 * 1024) {
        return failure('invalid-payload', 'Некорректный трейс для отчёта.')
      }
      const coreVersion = value['coreVersion']
      const uiVersion = value['uiVersion']
      const taskId = value['taskId']
      if ((coreVersion !== undefined && typeof coreVersion !== 'string')
        || (uiVersion !== undefined && typeof uiVersion !== 'string')
        || (taskId !== undefined && (typeof taskId !== 'string' || taskId.length > 128))) {
        return failure('invalid-payload', 'Некорректные параметры отчёта.')
      }
      if (!options.submitTraceIssue) return failure('protocol-error', 'Отправка отчёта недоступна в этой сборке.')
      return options.submitTraceIssue({
        content,
        ...(typeof coreVersion === 'string' ? { coreVersion } : {}),
        ...(typeof uiVersion === 'string' ? { uiVersion } : {}),
        ...(typeof taskId === 'string' ? { taskId } : {})
      }).then((value) => ({ ok: true, value })).catch((error) =>
        failure('protocol-error', error instanceof Error ? error.message : 'Не удалось отправить отчёт.'))
    }

    case 'trace.export': {
      const content = asTraceContent(asRecord(payload)['content'])
      if (content === null) return failure('invalid-payload', 'Трейс пуст, слишком большой или содержит небезопасные данные.')
      const window = BrowserWindow.getFocusedWindow()
      const jsonl = asRecord(payload)['kind'] === 'jsonl'
      const saveOptions: Electron.SaveDialogOptions = {
        defaultPath: jsonl ? 'evohime-trace.jsonl' : asRecord(payload)['kind'] === 'repair' ? 'evohime-repair-errors.md' : 'evohime-trace.md',
        filters: jsonl ? [{ name: 'JSONL', extensions: ['jsonl'] }] : [{ name: 'Markdown', extensions: ['md'] }]
      }
      const save = window ? dialog.showSaveDialog(window, saveOptions) : dialog.showSaveDialog(saveOptions)
      return save.then(async (selected) => {
        if (selected.canceled || !selected.filePath) return { ok: true, value: { cancelled: true, path: '' } }
        try {
          const deviceId = safeDiagnosticDeviceId(options.deviceId)
          const version = options.diagnosticCoreVersion?.()
          const coreVersion = typeof version === 'string' && /^\d{1,8}\.\d{1,8}\.\d{1,8}$/.test(version) ? version : 'unknown'
          const metadata = `Device ID: ${deviceId}\nCore version (at export): ${coreVersion}\n\n`
          await writeFile(selected.filePath, jsonl ? content : metadata + content, 'utf8')
          return { ok: true, value: { cancelled: false, path: selected.filePath } }
        } catch {
          return failure('protocol-error', 'Не удалось сохранить Markdown-файл трейса.')
        }
      })
    }

    case 'workspace.list':
      return { ok: true, value: workspaces.list() }

    case 'workspace.pick':
      // The native folder dialog lives in the main process; the renderer only
      // ever receives the resulting path.
      return workspaces.pick().then((value) => {
        applyWorkspacePermissionMode(client, value.selection.permissionMode)
        return { ok: true, value }
      })

    case 'workspace.projectCreateRootStatus':
    case 'workspace.projectCreateRootPick':
    case 'workspace.projectCreateRootRevoke': {
      const value=asRecord(payload)
      const mutation=command!=='workspace.projectCreateRootStatus'
      const keys=['connectionId','grantRevision','fingerprint',...(mutation?['expectedRootRevision']:[])]
      const connectionId=value['connectionId'],grantRevision=value['grantRevision'],fingerprint=value['fingerprint'],expectedRootRevision=value['expectedRootRevision']
      if(Object.keys(value).length!==keys.length||keys.some(key=>!Object.hasOwn(value,key))
        ||typeof connectionId!=='string'||!/^local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(connectionId)
        ||typeof grantRevision!=='number'||!Number.isSafeInteger(grantRevision)||grantRevision<1
        ||typeof fingerprint!=='string'||!/^[0-9a-f]{64}$/.test(fingerprint)
        ||(mutation&&(typeof expectedRootRevision!=='number'||!Number.isSafeInteger(expectedRootRevision)||expectedRootRevision<0)))
        return failure('invalid-payload','Некорректное разрешение папки проекта.')
      const queue=options.ownerProjectCreateQueue?.()
      if(!queue)return command==='workspace.projectCreateRootStatus'?{ok:true,value:{supported:false,rootRevision:0,root:null}}:
        failure('protocol-error','Разрешение папки создания проектов недоступно.')
      const target={connectionId,grantRevision,fingerprint}
      const request=command==='workspace.projectCreateRootStatus'?queue.rootStatus(target):
        command==='workspace.projectCreateRootPick'?queue.rootPick({...target,expectedRootRevision:expectedRootRevision as number},options.ownerProjectCreateLocale?.()??'ru'):
          queue.rootRevoke({...target,expectedRootRevision:expectedRootRevision as number})
      return request.then(value=>({ok:true,value})).catch(()=>failure('protocol-error','Core не подтвердил разрешение папки. Обновите состояние.'))
    }

    case 'workspace.projectDraft': {
      const raw = asRecord(payload)['path']
      const path = raw === undefined ? undefined : asBoundedString(raw)
      if (path === null) return failure('invalid-payload', 'Некорректная папка проекта.')
      return workspaces.projectDraft(path).then(value => ({ ok: true, value })).catch(() => failure('protocol-error', 'Не удалось прочитать настройки проекта.'))
    }

    case 'workspace.addProjectReference': {
      const token = asBoundedString(asRecord(payload)['token'])
      if (token === null) return failure('invalid-payload', 'Некорректные настройки проекта.')
      return workspaces.addReference(token).then(value => ({ok:true, value})).catch(projectConfigFailure)
    }

    case 'workspace.removeProjectReference': {
      const token = asBoundedString(asRecord(payload)['token'])
      const rootId = asBoundedString(asRecord(payload)['rootId'])
      if (token === null || rootId === null) return failure('invalid-payload', 'Некорректные настройки проекта.')
      try { return {ok:true, value: workspaces.removeReference(token, rootId)} }
      catch (error) { return projectConfigFailure(error) }
    }

    case 'workspace.saveProject': {
      const { token, name, instructions, revision } = asRecord(payload)
      if (typeof token !== 'string' || typeof name !== 'string' || typeof instructions !== 'string' || typeof revision !== 'string') return failure('invalid-payload', 'Некорректные настройки проекта.')
      return workspaces.withRegisteredProjectDraft(token,async (binding,path)=>{
        if(binding) {
          const owner=options.ownerEffects?.()
          const policy=workspaces.currentSourceWritePolicy(path)
          if(owner&&!await owner.invalidateProject(binding.projectId,binding.version,binding.identityDigest,policy))
            return failure('protocol-error','Не удалось безопасно обновить настройки проекта. Повторите после подключения ядра.')
          if(!owner&&client.state.capabilities.includes('ordinary_chat_owner_write_policy_v1'))
            return failure('protocol-error','Не удалось безопасно обновить настройки проекта. Повторите после подключения ядра.')
        }
        const value=await workspaces.saveProject(token,name,instructions,revision,
          request=>configureProjectReferences(client,request),request=>registerCoreProject(client,request))
        applyWorkspacePermissionMode(client,value.permissionMode)
        return {ok:true,value}
      }).catch(projectConfigFailure)
    }

    case 'workspace.personalDelegation':
      return executePersonalDelegation(client, workspaces, chats, payload)
        .then(value => ({ok:true as const, value}))
        .catch(() => failure('protocol-error', 'Не удалось подтвердить передачу задачи. Проверьте проект и подключение.'))

    case 'workspace.select': {
      const requestedPath = asRecord(payload)['path']
      const path = requestedPath === null ? null : asBoundedString(requestedPath)
      if (requestedPath !== null && path === null) {
        return failure('invalid-payload', 'Некорректный путь рабочей папки.')
      }
      const selection = workspaces.select(path)
      if (selection === 'unknown-workspace') {
        log('warn', 'shell.workspace_select_rejected', {})
        return failure('workspace-unavailable', 'Эта папка не выбрана ранее — выбери её заново.')
      }
      log('info', 'shell.workspace_selected', {})
      applyWorkspacePermissionMode(client, selection.permissionMode)
      return { ok: true, value: selection }
    }

    case 'workspace.forget': {
      const path = asBoundedString(asRecord(payload)['path'])
      if (path === null) {
        return failure('invalid-payload', 'Некорректный путь рабочей папки.')
      }
      const binding=workspaces.registeredProject(path)
      if(binding) return (async()=>{
        try {
          const value=await workspaces.withRegisteredMembership(binding.projectId,binding.version,binding.identityDigest,async registeredPath=>{
            const policy=workspaces.currentSourceWritePolicy(registeredPath)
            const owner=options.ownerEffects?.()
            if(owner&&!await owner.invalidateProject(binding.projectId,binding.version,binding.identityDigest,policy))return null
            if(!owner&&client.state.capabilities.includes('ordinary_chat_owner_write_policy_v1'))return null
            return workspaces.forgetRegisteredWhileReserved(registeredPath)
          })
          if(!value)return failure('protocol-error','Не удалось безопасно завершить операцию с проектом. Повторите после подключения ядра.')
          log('info', 'shell.workspace_forgotten', {})
          return {ok:true,value}
        } catch { return failure('protocol-error','Сначала уберите дополнительные папки в настройках проекта.') }
      })()
      try {
        const value=workspaces.forget(path)
        log('info','shell.workspace_forgotten',{})
        return {ok:true,value}
      } catch { return failure('protocol-error','Сначала уберите дополнительные папки в настройках проекта.') }
    }

    case 'workspace.openFolder': {
      const path = asBoundedString(asRecord(payload)['path'])
      if (path === null) {
        return failure('invalid-payload', 'Некорректный путь рабочей папки.')
      }
      const known = workspaces.list().options.find((item) => item.path.toLowerCase() === path.toLowerCase())
      if (!known) {
        return failure('workspace-unavailable', 'Эта папка не найдена в списке проектов.')
      }
      return shell.openPath(known.path).then((errorMessage) => {
        if (errorMessage) {
          return failure('protocol-error', errorMessage)
        }
        return { ok: true, value: { opened: true } }
      })
    }

    case 'workspace.stageAttachments':
      return stageComposerAttachments(workspaces, payload)

    case 'chat.previewSourceReference':
      return previewSourceReference(client, workspaces, chats, payload)

    case 'workspace.readAttachmentPreview':
      return readComposerAttachmentPreview(workspaces, payload)

    case 'core.startTask': {
      const value = asRecord(payload)
      const taskId = asGoalToken(value['taskId'])
      const prompt = asBoundedString(value['prompt'])
      let workspacePath = asOptionalBoundedString(value['workspacePath'])
      const conversationId = value['conversationId'] === undefined ? '' : asGoalToken(value['conversationId'])
      const clientMessageId = value['clientMessageId'] === undefined ? '' : asGoalToken(value['clientMessageId'])
      const goalId = value['goalId'] === undefined ? '' : asGoalToken(value['goalId'])
      const hiveProjectId = value['hiveProjectId'] === undefined ? undefined : asGoalToken(value['hiveProjectId'])
      const preferredRouteHint = value['preferredRouteHint'] === undefined || value['preferredRouteHint'] === null
        ? null
        : value['preferredRouteHint'] === 'local' || value['preferredRouteHint'] === 'cloud' || value['preferredRouteHint'] === 'codex_cli' || value['preferredRouteHint'] === 'hive' || value['preferredRouteHint'] === 'antigravity_native' ? value['preferredRouteHint'] : undefined
      const executionKind = value['executionKind'] === undefined ? 'dialogue'
        : value['executionKind'] === 'dialogue' || value['executionKind'] === 'coding' ? value['executionKind'] : undefined
      const provider = value['provider'] === undefined ? undefined : asProviderKind(value['provider'])
      const profileId = value['profileId'] === undefined ? undefined : asProviderProfileId(value['profileId'])
      const model = value['model'] === undefined ? undefined : normalizeModel(value['model'])
      const permissionMode =
        value['permissionMode'] === undefined
          ? undefined
          : value['permissionMode'] === 'read_only' ||
              value['permissionMode'] === 'ask' ||
              value['permissionMode'] === 'full'
            ? value['permissionMode']
            : null
      const isolationMode =
        value['isolationMode'] === undefined
          ? undefined
          : value['isolationMode'] === 'shared_workspace' || value['isolationMode'] === 'isolated_worktree'
            ? value['isolationMode']
            : null
      const reasoningEffort =
        value['reasoningEffort'] === undefined
          ? undefined
          : value['reasoningEffort'] === 'auto' ||
              value['reasoningEffort'] === 'off' ||
              value['reasoningEffort'] === 'low' ||
              value['reasoningEffort'] === 'medium' ||
              value['reasoningEffort'] === 'high' || value['reasoningEffort'] === 'xhigh' || value['reasoningEffort'] === 'max'
            ? value['reasoningEffort']
            : null
      if (
        taskId === null ||
        prompt === null ||
        workspacePath === null ||
        conversationId === null ||
        clientMessageId === null ||
        goalId === null ||
        hiveProjectId === null ||
        (hiveProjectId !== undefined && (conversationId !== HIVE_SYSTEM_CHAT_ID || workspacePath !== '')) ||
        (conversationId.length === 0) !== (clientMessageId.length === 0) ||
        preferredRouteHint === undefined ||
        executionKind === undefined ||
        provider === null ||
        profileId === null ||
        model === null ||
        permissionMode === null ||
        isolationMode === null ||
        reasoningEffort === null
      ) {
        return failure('invalid-payload', 'Некорректные параметры задачи.')
      }
      const native=preferredRouteHint==='antigravity_native'
      if(native&&conversationId===HIVE_SYSTEM_CHAT_ID)return failure('invalid-payload','Antigravity CLI не поддерживает запуск из Улья.')
      const privateChatContextId = native && workspacePath === '' && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(conversationId)
        ? conversationId : undefined
      if (privateChatContextId) {
        workspacePath = ensurePrivateNativeChatContext(privateChatContextId)
        if (!workspacePath) return failure('workspace-unavailable','Не удалось проверить приватный контекст чата.')
        if (workspaces.permissionMode(null) !== 'full') return failure('invalid-payload','Antigravity CLI требует режим доступа «Полный» для безпроектного чата.')
      }
      const effectiveRouteHint = conversationId === HIVE_SYSTEM_CHAT_ID ? 'hive' : (preferredRouteHint ?? '')
      // Only a previously confirmed native project configuration is eligible.
      // Renderer task payloads cannot choose root IDs, versions, or grants.
      const workspaceSelection = workspacePath.length > 0 ? workspaces.taskReferenceSelection(workspacePath) : undefined
      if (workspaceSelection && (conversationId.length === 0 || conversationId === HIVE_SYSTEM_CHAT_ID
        || (effectiveRouteHint !== 'cloud' && effectiveRouteHint !== 'local') || isolationMode === 'isolated_worktree')) {
        return failure('invalid-payload', 'Для проекта с дополнительными папками выбери обычный чат без отдельного worktree и Codex CLI.')
      }
      const nativeGeneration=native?client.ownerSessionGeneration:undefined
      const ordinaryQueue = client.state.capabilities.includes('ordinary_chat_turn_queue') && workspacePath.length > 0 && /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(conversationId)
      if(native&&(client.state.connection!=='connected'||!ordinaryQueue||!client.state.capabilities.includes('ordinary_chat_native_owner_v2')||
        privateChatContextId&&!client.state.capabilities.includes('ordinary_chat_native_private_context_v1')||
        !client.ownerSessionGeneration||provider!==undefined||profileId!==undefined||workspaceSelection||goalId.length!==0||
        permissionMode!=='full'||isolationMode!=='shared_workspace'||model!=='gemini-4-carbon-medium'||reasoningEffort!=='medium'||
        Buffer.byteLength(prompt.trim(),'utf8')>8192||prompt.trim().length>MAX_PROMPT_CHARS||!prompt.trim()))return failure('invalid-payload','Antigravity CLI: нативный запуск недоступен или выбран непроверенный режим.')
      if (ordinaryQueue && ownerOrdinaryChatIds(conversationId,taskId,clientMessageId).length>0) return failure('invalid-payload','Некорректный идентификатор очереди.')
      return retireDisposableBeforeMutation(chats,[conversationId,taskId,clientMessageId],()=>{
        log('info', 'shell.command_forwarded', { command })
        const effectivePermissionMode = permissionMode ??
          (workspacePath.length > 0 ? workspaces.permissionMode(workspacePath) : conversationId === HIVE_SYSTEM_CHAT_ID || preferredRouteHint === 'hive' ? undefined : workspaces.permissionMode(null))
        if (workspacePath.length > 0 && permissionMode === undefined && !ordinaryQueue) {
          // Apply the same persisted mode before dispatch and bind it to this
          // task so recovery cannot inherit a later global permission setting.
          applyWorkspacePermissionMode(client, effectivePermissionMode)
        }
        const startTask = {
          taskId,
          prompt,
          workspacePath,
          preferredRouteHint: effectiveRouteHint,
          executionKind,
          ...(hiveProjectId ? { hiveProjectId } : {}),
          ...(workspaceSelection ? { workspaceSelection } : {}),
          ...(goalId.length > 0 ? { goalId } : {}),
          ...(provider ? { provider } : {}),
          ...(profileId ? { profileId } : {}),
          ...(model && model.length > 0 ? { model } : {}),
          ...(effectivePermissionMode ? { permissionMode: effectivePermissionMode } : {}),
          ...(isolationMode ? { isolationMode } : {}),
          ...(reasoningEffort && reasoningEffort !== 'auto' ? { reasoningEffort } : {})
        }
        if (ordinaryQueue) {
          const queuePrompt=prompt.trim()
          if(!queuePrompt)return failure('invalid-payload','Сообщение очереди пустое.')
          const binding=privateChatContextId ? undefined : workspaces.registeredProject(workspacePath)
          if (privateChatContextId
            ? effectivePermissionMode !== workspaces.permissionMode(null) || !privateNativeChatContextMatches(privateChatContextId,workspacePath)
            : !binding || effectivePermissionMode!==workspaces.permissionMode(workspacePath) || workspaces.list().selected!==workspacePath) {
            return failure('workspace-unavailable','Проект или режим доступа изменился; очередь не пополнена.')
          }
          return (async()=>{
            // Freeze a selected model even when the composer omitted the default.
            // No silent default substitution after a queued turn was accepted.
            const summary=providers.summary()
            const chosenProvider=effectiveRouteHint==='codex_cli'||native?undefined:(provider??summary.provider)
            const chosenProfile=chosenProvider==='openai_compatible'?(profileId??summary.profileId):undefined
            const currentProfile=chosenProvider==='openai_compatible'&&chosenProfile?summary.compatibleProfiles?.[chosenProfile]:chosenProvider?summary.profiles[chosenProvider]:undefined
            const chosenModel=native?model:model||(effectiveRouteHint==='codex_cli'?(await codex.getStatus()).selectedModel:currentProfile?.model)
            if(!chosenModel)return failure('invalid-payload','Выберите модель перед отправкой сообщения.')
            const reserveContext = async (path: string, _permissionMode: PermissionMode) => {
              if(path!==workspacePath || (!privateChatContextId && workspaces.list().selected!==path))return null
              if(native&&(!nativeGeneration||client.ownerSessionGeneration!==nativeGeneration||client.state.connection!=='connected'
                ||!client.state.capabilities.includes('ordinary_chat_native_owner_v2')))return null
              return chats.withQueuedOrdinaryMessage<QueueAccepted|CommandFailure>({chatId:conversationId,workspacePath:path,taskId,clientMessageId,prompt:queuePrompt,...(native?{nativeExecution:'antigravity_native_v1' as const}:{}) ,...(privateChatContextId?{privateContextChatId:privateChatContextId}:{})}, async(chat,isCurrent)=>{
                if(native){
                  const state=await requestNativeOwnerAdmission(client,nativeGeneration!,{
                    chat_id:conversationId,chat_revision:nativeChatRevision(chat),task_id:taskId,client_message_id:clientMessageId,workspace_path:path,
                    project_id:privateChatContextId?'':binding!.projectId,project_version:privateChatContextId?0:binding!.version,
                    identity_digest:privateChatContextId?'':binding!.identityDigest,prompt:queuePrompt,
                    ...(privateChatContextId?{private_chat_context_id:privateChatContextId}:{})
                  },()=>options.ownerProjectSpecialistsWindow?.()??null,isCurrent,cwd=>
                    (privateChatContextId
                      ? privateNativeChatContextMatches(privateChatContextId,path)&&privateNativeChatContextMatches(privateChatContextId,cwd)
                      : workspaces.list().selected===path&&workspaces.registeredRootMatches(binding!.projectId,binding!.version,binding!.identityDigest,path,path,cwd))&&
                    (privateChatContextId?workspaces.permissionMode(null):workspaces.permissionMode(path))===effectivePermissionMode&&
                    !workspaces.taskReferenceSelection(path))
                  if(state==='queued')return {value:{ok:true as const,value:{accepted:true as const,queued:true as const,queueState:'queued' as const}},rejected:false}
                  return {value:failure(state==='unknown'?'timeout':'protocol-error',
                    state==='unknown'?'Подтверждение очереди не получено. Не повторяй запрос.':'Нативный запрос не разрешён или изменился.'),rejected:state==='rejected'}
                }
                const result=await requestQueueAdmission(client,{startTask:{...startTask,prompt:queuePrompt,...(chosenProvider?{provider:chosenProvider}:{}),...(chosenProfile?{profileId:chosenProfile}:{}),model:chosenModel,conversationId,clientMessageId}},conversationId,taskId,clientMessageId)
                return {value:result,rejected:!result.ok&&result.code!=='timeout'}
              })
            }
            return privateChatContextId
              ? workspaces.withPrivateNativeChatContext(privateChatContextId,workspacePath,reserveContext)
              : workspaces.withRegisteredMembership(binding!.projectId,binding!.version,binding!.identityDigest,reserveContext)
          })().then(result=>result??failure('workspace-unavailable','Чат или проект недоступен.'))
            .catch(()=>failure('timeout','Не удалось подтвердить очередь; сохраните идентификатор сообщения.'))
        }
        if(native)return failure('invalid-payload','Antigravity CLI требует подтверждённую очередь обычного чата.')
        const sendLegacy=()=>accepted(client.send({ startTask: conversationId.length > 0
          ? { ...startTask, conversationId, clientMessageId }
          : startTask }))
        // A downgraded/older Core must not resend a durable native turn through its normal gateway.
        if(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(conversationId))return chats.open(conversationId).then(chat=>{
          if(chat?.messages.some(message=>(message.taskId===taskId||message.clientMessageId===clientMessageId)&&message.nativeExecution==='antigravity_native_v1'))
            return failure('invalid-payload','Нативный запрос нельзя отправить через обычный маршрут.')
          return sendLegacy()
        }).catch(()=>failure('workspace-unavailable','Не удалось подтвердить маршрут сообщения.'))
        return sendLegacy()
      })
    }

    case 'chat.resumeQueuedTurn': {
      const value=asRecord(payload)
      const chatId=asBoundedString(value['chatId']),taskId=asBoundedString(value['taskId'])
      if(!chatId||!taskId||!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(chatId)||ownerOrdinaryChatIds(chatId,taskId).length>0||!client.state.capabilities.includes('ordinary_chat_turn_queue'))return failure('invalid-payload','Очередь недоступна.')
      return chats.open(chatId).then(async chat=>{
        if(!chat?.workspacePath||chat.archived||!chat.taskIds.includes(taskId)||workspaces.list().selected!==chat.workspacePath)return failure('workspace-unavailable','Чат недоступен.')
        const binding=workspaces.registeredProject(chat.workspacePath)
        if(!binding)return failure('workspace-unavailable','Проект недоступен.')
        const result=await workspaces.withRegisteredMembership(binding.projectId,binding.version,binding.identityDigest,async path=>{
          const message=chat.messages.find(item=>item.taskId===taskId)
          if(!message?.clientMessageId||path!==chat.workspacePath)return null
          return chats.withOrdinaryQueueAdmission(chatId,taskId,message.clientMessageId,path,async()=>resumeQueuedTurn(client,chatId,taskId))
        })
        return result??failure('workspace-unavailable','Сообщение очереди недоступно.')
      }).catch(()=>failure('timeout','Не удалось подтвердить возобновление очереди.'))
    }

    case 'core.getConversationEvents':
    case 'core.subscribeConversationEvents': {
      const value = asRecord(payload)
      const conversationId = asGoalToken(value['conversationId'])
      const beforeSequence = value['beforeSequence'] === undefined ? null : asNonNegativeInteger(value['beforeSequence'])
      const afterSequence = value['afterSequence'] === undefined ? null : asNonNegativeInteger(value['afterSequence'])
      const limit = value['limit'] === undefined ? 100 : asBoundedNumber(value['limit'], 200)
      const kindsFilter = asBoundedStringArray(value['kindsFilter'] ?? [])
      if (conversationId === null || beforeSequence === null && value['beforeSequence'] !== undefined || afterSequence === null && value['afterSequence'] !== undefined || limit === null || limit < 1 || kindsFilter === null || kindsFilter.length > 16 || (beforeSequence !== null && afterSequence !== null)) {
        return failure('invalid-payload', 'Некорректный cursor conversation history.')
      }
      if (command === 'core.subscribeConversationEvents' && afterSequence === null) {
        return failure('invalid-payload', 'Для подписки нужен afterSequence.')
      }
      const request = {
        schemaVersion: 1,
        conversationId,
        beforeSequence: beforeSequence ?? 0,
        afterSequence: afterSequence ?? 0,
        useBeforeSequence: beforeSequence !== null,
        useAfterSequence: afterSequence !== null,
        limit,
        kindsFilter
      }
      return accepted(client.send(command === 'core.getConversationEvents'
        ? { getConversationEvents: request }
        : { subscribeConversationEvents: request }))
    }

    case 'core.getConversationWorkbench': {
      const value = asRecord(payload)
      const conversationId = asGoalToken(value['conversationId'])
      const workspaceId = asBoundedString(value['workspaceId'])
      const runId = value['runId'] === undefined ? '' : asGoalToken(value['runId'])
      const backendSnapshotHash = value['backendSnapshotHash'] === undefined ? '' : asGoalToken(value['backendSnapshotHash'])
      const capabilitySnapshotHash = value['capabilitySnapshotHash'] === undefined ? '' : asGoalToken(value['capabilitySnapshotHash'])
      const afterSequence = value['afterSequence'] === undefined ? 0 : asNonNegativeInteger(value['afterSequence'])
      const limit = value['limit'] === undefined ? 100 : asBoundedNumber(value['limit'], 200)
      if (conversationId === null || workspaceId === null || runId === null || backendSnapshotHash === null || capabilitySnapshotHash === null || afterSequence === null || limit === null || limit < 1) {
        return failure('invalid-payload', 'Некорректная проекция Workbench.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ getConversationWorkbench: { schemaVersion: 1, requestId: `${conversationId}:${afterSequence}`, conversationId, workspaceId, runId, backendSnapshotHash, capabilitySnapshotHash, afterSequence, limit } }))
    }

    case 'core.getTaskCheckpoint': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const workspacePath = asBoundedString(value['workspacePath'])
      const maxReplayEvents = value['maxReplayEvents'] === undefined
        ? 0
        : asBoundedNumber(value['maxReplayEvents'], 256)
      if (taskId === null || workspacePath === null || maxReplayEvents === null) {
        return failure('invalid-payload', 'Некорректные параметры checkpoint.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ getTaskCheckpoint: { taskId, workspacePath, maxReplayEvents } }))
    }

    case 'core.resolveTaskCheckpoint': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const workspacePath = asBoundedString(value['workspacePath'])
      const checkpointId = asBoundedString(value['checkpointId'])
      const expectedSourceEventSeq = asNonNegativeInteger(value['expectedSourceEventSeq'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const action = value['action'] === 'acknowledge_recovery' || value['action'] === 'request_resume'
        ? value['action']
        : null
      if (taskId === null || workspacePath === null || checkpointId === null || expectedSourceEventSeq === null || idempotencyKey === null || action === null) {
        return failure('invalid-payload', 'Некорректное действие checkpoint.')
      }
      log('info', 'shell.command_forwarded', { command })
      const send=()=>accepted(client.send({ resolveTaskCheckpoint: { taskId, workspacePath, checkpointId, expectedSourceEventSeq, action, idempotencyKey } }))
      return retireDisposableBeforeMutation(chats,[taskId],send)
    }

    case 'core.workspaceStateCheckpoint': {
      const value = asRecord(payload)
      const operation = value['operation'] === 'list' || value['operation'] === 'create' || value['operation'] === 'compare' || value['operation'] === 'restore' || value['operation'] === 'restore_task' || value['operation'] === 'restore_both'
        ? value['operation'] : null
      const projectId = asBoundedString(value['projectId'])
      const taskId = value['taskId'] === undefined ? '' : asBoundedString(value['taskId'])
      const checkpointId = value['checkpointId'] === undefined ? '' : asBoundedString(value['checkpointId'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (operation === null || projectId === null || taskId === null || checkpointId === null || expectedVersion === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректная операция checkpoint состояния workspace.')
      const send=()=>accepted(client.send({ workspaceStateCheckpoint: { schemaVersion: 1, requestId: randomUUID(), operation, projectId, taskId, checkpointId, payload: Buffer.alloc(0), expectedVersion, idempotencyKey } }))
      return operation==='restore_task'||operation==='restore_both'||operation==='restore'||operation==='create'
        ? retireDisposableBeforeMutation(chats,[taskId],send) : send()
    }

    case 'core.incrementalChangeProtocol': {
      const value = asRecord(payload)
      const operation = value['operation'] === 'create' || value['operation'] === 'apply' || value['operation'] === 'cancel' || value['operation'] === 'unknown' ? value['operation'] : null
      const runId = asBoundedString(value['runId'])
      const body = value['payload'] === undefined ? '' : asBoundedPayload(value['payload'], 64 * 1024)
      const observedFingerprint = value['observedFingerprint'] === undefined ? '' : asBoundedString(value['observedFingerprint'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (operation === null || runId === null || body === null || observedFingerprint === null || expectedVersion === null || idempotencyKey === null || body.length > 64 * 1024) return failure('invalid-payload', 'Некорректная операция Incremental Change Protocol.')
      return accepted(client.send({ incrementalChangeProtocol: { schemaVersion: 1, operation, runId, payload: Buffer.from(body, 'utf8'), expectedVersion, observedFingerprint, idempotencyKey } }))
    }

    case 'core.revisionSafeWorkspaceFiles': {
      const value = asRecord(payload)
      const operation = value['operation'] === 'read' ? value['operation'] : null
      const projectId = asBoundedString(value['projectId'])
      const logicalPath = asBoundedString(value['logicalPath'])
      const content = value['content'] === undefined ? '' : asBoundedPayload(value['content'], 4 * 1024 * 1024)
      const expectedHash = value['expectedHash'] === undefined ? '' : asBoundedString(value['expectedHash'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (operation === null || projectId === null || logicalPath === null || content === null || expectedHash === null || idempotencyKey === null || logicalPath.length > 4096 || content.length > 4 * 1024 * 1024) return failure('invalid-payload', 'Некорректная операция revision-safe файлов.')
      return accepted(client.send({ revisionSafeWorkspaceFiles: { schemaVersion: 1, requestId: randomUUID(), ownerScope: projectId, operation, logicalPath, content: Buffer.from(content, 'utf8'), expectedHash, idempotencyKey } }))
    }

    case 'core.modelEditProtocolRegistry': {
      const value = asRecord(payload)
      const operation = ['register', 'inspect', 'preflight', 'apply', 'repair_feedback'].includes(String(value['operation'])) ? String(value['operation']) : null
      const protocolId = asBoundedString(value['protocolId'])
      const body = value['payload'] === undefined ? '' : asBoundedPayload(value['payload'], 4 * 1024 * 1024)
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (operation === null || protocolId === null || body === null || expectedVersion === null || idempotencyKey === null || body.length > 4 * 1024 * 1024) return failure('invalid-payload', 'Некорректная операция Model Edit Protocol Registry.')
      return accepted(client.send({ modelEditProtocolRegistry: { schemaVersion: 1, operation, protocolId, payload: Buffer.from(body, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'core.remoteConversationChannels': {
      const value = asRecord(payload); const operation = ['save','inspect','pair','admit','revoke','local_bridge.owner_list','local_bridge.approve','local_bridge.owner_update_scope','local_bridge.revoke','local_bridge.owner_proposals','local_bridge.owner_review_proposal','local_bridge.owner_dismiss_proposal'].includes(String(value['operation'])) ? String(value['operation']) : null
      const connectionId = asBoundedString(value['connectionId']); const emptyOwnerBody = (operation === 'local_bridge.owner_list' || operation === 'local_bridge.revoke' || operation === 'local_bridge.owner_proposals') && value['payload'] === ''; const body = value['payload'] === undefined || emptyOwnerBody ? '' : asBoundedPayload(value['payload'], 512 * 1024); const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if(operation === null || connectionId === null || body === null || expectedVersion === null || idempotencyKey === null || body.length > 512 * 1024) return failure('invalid-payload','Некорректная операция Remote Conversation Channels.')
      return accepted(client.send({ ...(operation.startsWith('local_bridge.') ? { requestId:idempotencyKey } : {}), remoteConversationChannels: { schemaVersion: 1, operation, connectionId, payload: Buffer.from(body,'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'core.promptCachePlanner': { const value=asRecord(payload); const operation=['plan','inspect','metric'].includes(String(value['operation']))?String(value['operation']):null; const planId=asBoundedString(value['planId']); const body=value['payload']===undefined?'':asBoundedPayload(value['payload'], 512 * 1024); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=asBoundedString(value['idempotencyKey']); if(operation===null||planId===null||body===null||expectedVersion===null||idempotencyKey===null||body.length>512*1024)return failure('invalid-payload','Некорректная операция Prompt Cache Planner.'); return accepted(client.send({promptCachePlanner:{schemaVersion:1,operation,planId,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.declarativeRuntimeComponents': { const value=asRecord(payload); const operation=['save','inspect','rehydrate','transition'].includes(String(value['operation']))?String(value['operation']):null; const componentId=asBoundedString(value['componentId']); const body=value['payload']===undefined?'':asBoundedPayload(value['payload'], 512 * 1024); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=asBoundedString(value['idempotencyKey']); if(operation===null||componentId===null||body===null||expectedVersion===null||idempotencyKey===null||componentId.length>128||body.length>512*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректная операция Declarative Runtime Components.'); return accepted(client.send({declarativeRuntimeComponents:{schemaVersion:1,operation,componentId,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.guidedCalibrationSessions': { const value=asRecord(payload); const operation=['create','inspect','replay','iteration','consolidate','close'].includes(String(value['operation']))?String(value['operation']):null; const sessionId=asBoundedString(value['sessionId']); const body=value['payload']===undefined?'':asBoundedPayload(value['payload'], 512 * 1024); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=asBoundedString(value['idempotencyKey']); if(operation===null||sessionId===null||body===null||expectedVersion===null||idempotencyKey===null||sessionId.length>128||body.length>512*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректная операция Guided Calibration Sessions.'); return accepted(client.send({guidedCalibrationSessions:{schemaVersion:1,operation,sessionId,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.extensionConformanceKit': { const value=asRecord(payload); const operation=['run','register','inspect'].includes(String(value['operation']))?String(value['operation']):null; const subjectId=asBoundedString(value['subjectId']); const body=value['payload']===undefined?'':asBoundedPayload(value['payload'], 512 * 1024); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=asBoundedString(value['idempotencyKey']); if(operation===null||subjectId===null||body===null||expectedVersion===null||idempotencyKey===null||subjectId.length>128||body.length>512*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректная операция Extension Conformance Kit.'); return accepted(client.send({extensionConformanceKit:{schemaVersion:1,operation,subjectId,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }

    case 'core.taskWorktreeIsolation': {
      const value = asRecord(payload)
      const operation = ['create', 'ready', 'integrating', 'cleanup_pending'].includes(String(value['operation'])) ? String(value['operation']) : null
      const projectId = asBoundedString(value['projectId']); const taskId = asBoundedString(value['taskId']); const worktreeId = asBoundedString(value['worktreeId']); const branch = asBoundedString(value['branch']); const baseCommit = asBoundedString(value['baseCommit']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      if (operation === null || projectId === null || taskId === null || worktreeId === null || branch === null || baseCommit === null || idempotencyKey === null || expectedVersion === null || branch.length > 128 || baseCommit.length > 128) return failure('invalid-payload', 'Некорректная операция worktree.')
      return accepted(client.send({ taskWorktreeIsolation: { schemaVersion: 1, requestId: randomUUID(), ownerScope: projectId, operation, taskId, worktreeId, branch, baseCommit, expectedVersion, idempotencyKey } }))
    }

    case 'core.teamResourceBudget': {
      const value = asRecord(payload)
      const operation = ['validate_policy', 'save_policy', 'preflight', 'save_state', 'record_usage'].includes(String(value['operation'])) ? String(value['operation']) : null
      const ownerScope = asBoundedString(value['ownerScope']); const budgetPayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      if (operation === null || ownerScope === null || budgetPayload === null || idempotencyKey === null || expectedVersion === null || budgetPayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция Team Resource Budget.')
      return accepted(client.send({ teamResourceBudget: { schemaVersion: 1, requestId: randomUUID(), ownerScope, operation, payload: Buffer.from(budgetPayload, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'core.composableTerminationConditions': {
      const value = asRecord(payload)
      const operation = ['validate_policy', 'save_policy', 'evaluate', 'save_state'].includes(String(value['operation'])) ? String(value['operation']) : null
      const ownerScope = asBoundedString(value['ownerScope']); const budgetPayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      if (operation === null || ownerScope === null || budgetPayload === null || idempotencyKey === null || expectedVersion === null || budgetPayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция termination conditions.')
      return accepted(client.send({ composableTerminationConditions: { schemaVersion: 1, requestId: randomUUID(), ownerScope, operation, payload: Buffer.from(budgetPayload, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'core.workspaceBootstrapManifest': {
      const value = asRecord(payload)
      const operation = ['validate', 'discover', 'save', 'approve', 'run'].includes(String(value['operation'])) ? String(value['operation']) : null
      const projectId = asBoundedString(value['projectId'])
      const workspaceId = asBoundedString(value['workspaceId'])
      const manifestPayload = value['payload'] === '' && operation === 'discover' ? '' : asBoundedString(value['payload'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      if (operation === null || projectId === null || workspaceId === null || manifestPayload === null || idempotencyKey === null || expectedVersion === null || manifestPayload.length > 64 * 1024) {
        return failure('invalid-payload', 'Некорректный Workspace Bootstrap Manifest.')
      }
      return accepted(client.send({ workspaceBootstrapManifest: { schemaVersion: 1, requestId: randomUUID(), projectId, workspaceId, operation, payload: Buffer.from(manifestPayload, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'core.teamCoordinationPolicies': {
      const value = asRecord(payload)
      const operation = ['validate_policy', 'save_policy', 'select', 'save_state'].includes(String(value['operation'])) ? String(value['operation']) : null
      const teamId = asBoundedString(value['teamId'])
      const policyPayload = asBoundedString(value['payload'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      if (operation === null || teamId === null || policyPayload === null || idempotencyKey === null || expectedVersion === null || policyPayload.length > 256 * 1024) return failure('invalid-payload', 'Некорректная операция Team Coordination Policies.')
      return accepted(client.send({ teamCoordinationPolicies: { schemaVersion: 1, requestId: randomUUID(), teamId, operation, payload: Buffer.from(policyPayload, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'core.memoryViewsAndAdaptiveRecall': {
      const value = asRecord(payload)
      const operation = ['save_view', 'inspect', 'recall'].includes(String(value['operation'])) ? String(value['operation']) : null
      const viewId = asBoundedString(value['viewId'])
      const viewPayload = value['payload'] === '' && operation === 'inspect' ? '' : asBoundedString(value['payload'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      if (operation === null || viewId === null || viewPayload === null || idempotencyKey === null || expectedVersion === null || viewPayload.length > 256 * 1024) return failure('invalid-payload', 'Некорректная операция Memory View и Adaptive Recall.')
      return accepted(client.send({ memoryViewsAndAdaptiveRecall: { schemaVersion: 1, operation, viewId, payload: Buffer.from(viewPayload, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'core.typedAgentHandoffContract': {
      const value = asRecord(payload)
      const operation = ['propose', 'transition', 'get', 'prepare_project', 'confirm_project', 'launch_project'].includes(String(value['operation'])) ? String(value['operation']) : null
      const handoffId = asBoundedString(value['handoffId']); const packetJson = value['packetJson'] === '' && operation === 'get' ? '' : asBoundedString(value['packetJson'])
      const actor = value['actor'] === '' && operation === 'get' ? '' : asBoundedString(value['actor']); const reason = value['reason'] === '' && operation === 'get' ? '' : asBoundedString(value['reason']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      if (operation === null || handoffId === null || packetJson === null || actor === null || reason === null || idempotencyKey === null || expectedVersion === null || packetJson.length > 256 * 1024) return failure('invalid-payload', 'Некорректная операция Typed Agent Handoff.')
      return accepted(client.send({ typedAgentHandoffContract: { schemaVersion: 1, requestId: randomUUID(), operation, packetJson: Buffer.from(packetJson, 'utf8'), handoffId, actor, reason, expectedVersion, idempotencyKey } }))
    }
    case 'core.schemaDrivenAgentConfiguration': {
      const value = asRecord(payload)
      const operation = ['get_schema', 'get_snapshot', 'apply'].includes(String(value['operation'])) ? String(value['operation']) : null
      const scope = asBoundedString(value['scope']); const configPayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (operation === null || scope === null || configPayload === null || idempotencyKey === null || expectedRevision === null || scope.length > 64 || configPayload.length > 256 * 1024) return failure('invalid-payload', 'Некорректная операция schema-driven configuration.')
      return accepted(client.send({ schemaDrivenAgentConfiguration: { schemaVersion: 1, requestId: randomUUID(), operation, scope, payload: Buffer.from(configPayload, 'utf8'), expectedRevision, idempotencyKey } }))
    }
    case 'core.experienceReplayLibrary': {
      const value = asRecord(payload); const operation = ['write', 'list', 'context'].includes(String(value['operation'])) ? String(value['operation']) : null
      const scope = asBoundedString(value['scope']); const scopeId = asBoundedString(value['scopeId']); const experiencePayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey']); const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (operation === null || scope === null || scopeId === null || experiencePayload === null || idempotencyKey === null || expectedRevision === null || scope.length > 32 || scopeId.length > 256 || experiencePayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция Experience Replay.')
      return accepted(client.send({ experienceReplayLibrary: { schemaVersion: 1, requestId: randomUUID(), operation, scope, scopeId, payload: Buffer.from(experiencePayload, 'utf8'), expectedRevision, idempotencyKey } }))
    }
    case 'core.runtimeInterventionPipeline': {
      const value = asRecord(payload); const runId = asBoundedString(value['runId']); const interventionPayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (String(value['operation'] ?? 'evaluate') !== 'evaluate' || runId === null || interventionPayload === null || idempotencyKey === null || runId.length > 256 || interventionPayload.length > 256 * 1024) return failure('invalid-payload', 'Некорректная операция Runtime Intervention Pipeline.')
      return accepted(client.send({ runtimeInterventionPipeline: { schemaVersion: 1, requestId: randomUUID(), operation: 'evaluate', runId, payload: Buffer.from(interventionPayload, 'utf8'), idempotencyKey } }))
    }
    case 'core.codeDiagnosticsFeedbackLoop': {
      const value = asRecord(payload); const operation = ['register_provider', 'snapshot', 'delta', 'gate'].includes(String(value['operation'])) ? String(value['operation']) : null
      const workspaceRootId = asBoundedString(value['workspaceRootId']); const diagnosticsPayload = asBoundedString(value['payload']); const baselineSnapshotId = value['baselineSnapshotId'] === undefined ? '' : asBoundedString(value['baselineSnapshotId']); const idempotencyKey = asBoundedString(value['idempotencyKey']); const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (operation === null || workspaceRootId === null || diagnosticsPayload === null || baselineSnapshotId === null || idempotencyKey === null || expectedRevision === null || workspaceRootId.length > 128 || diagnosticsPayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция Code Diagnostics.')
      return accepted(client.send({ codeDiagnosticsFeedbackLoop: { schemaVersion: 1, requestId: randomUUID(), operation, workspaceRootId, payload: Buffer.from(diagnosticsPayload, 'utf8'), baselineSnapshotId, expectedRevision, idempotencyKey } }))
    }
    case 'core.codeReviewLane': {
      const value = asRecord(payload); const operation = ['save', 'get', 'reconcile', 'interrupt'].includes(String(value['operation'])) ? String(value['operation']) : null
      const reviewId = asBoundedString(value['reviewId']); const targetId = value['targetId'] === undefined ? '' : asBoundedString(value['targetId']); const reviewPayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey']); const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (operation === null || reviewId === null || targetId === null || reviewPayload === null || idempotencyKey === null || expectedRevision === null || reviewId.length > 256 || reviewPayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция Code Review Lane.')
      return accepted(client.send({ codeReviewLane: { schemaVersion: 1, requestId: randomUUID(), operation, reviewId, targetId, payload: Buffer.from(reviewPayload, 'utf8'), expectedRevision, idempotencyKey } }))
    }
    case 'core.multiReviewerEnsemble': {
      const value = asRecord(payload); const operation = ['save_profile', 'start', 'status', 'reconcile', 'adjudicate', 'complete', 'cancel'].includes(String(value['operation'])) ? String(value['operation']) : null
      const ensembleId = asBoundedString(value['ensembleId']); const ensemblePayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey']); const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (operation === null || ensembleId === null || ensemblePayload === null || idempotencyKey === null || expectedRevision === null || ensembleId.length > 256 || ensemblePayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция Multi-Reviewer Ensemble.')
      return accepted(client.send({ multiReviewerEnsemble: { schemaVersion: 1, requestId: randomUUID(), operation, ensembleId, payload: Buffer.from(ensemblePayload, 'utf8'), expectedRevision, idempotencyKey } }))
    }
    case 'core.languageIntelligence': {
      const value = asRecord(payload); const operation = ['register_descriptor', 'get', 'start', 'stop', 'restart', 'session', 'query', 'proposal'].includes(String(value['operation'])) ? String(value['operation']) : null
      const requestId = asBoundedString(value['requestId']); const languagePayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey']); const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (operation === null || requestId === null || languagePayload === null || idempotencyKey === null || expectedRevision === null || requestId.length > 256 || languagePayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция Language Intelligence.')
      return accepted(client.send({ languageIntelligence: { schemaVersion: 1, requestId: randomUUID(), operation, languageRequestId: requestId, payload: Buffer.from(languagePayload, 'utf8'), expectedRevision, idempotencyKey } }))
    }
    case 'core.staticAnalysisPacks': {
      const value = asRecord(payload); const operation = ['register', 'inspect', 'evaluate'].includes(String(value['operation'])) ? String(value['operation']) : null
      const packId = asBoundedString(value['packId']); const packPayload = asBoundedString(value['payload']); const idempotencyKey = asBoundedString(value['idempotencyKey']); const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (operation === null || packId === null || packPayload === null || idempotencyKey === null || expectedRevision === null || packId.length > 256 || packPayload.length > 512 * 1024) return failure('invalid-payload', 'Некорректная операция Static Analysis Packs.')
      return accepted(client.send({ staticAnalysisPacks: { schemaVersion: 1, requestId: randomUUID(), operation, packId, payload: Buffer.from(packPayload, 'utf8'), expectedRevision, idempotencyKey } }))
    }
    case 'core.contextLoadouts': { const value=asRecord(payload); const operation=['save','get','resolve'].includes(String(value['operation']))?String(value['operation']):null; const profileId=asBoundedString(value['profileId']); const loadoutPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||profileId===null||loadoutPayload===null||idempotencyKey===null||expectedRevision===null||profileId.length>256||loadoutPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Context Loadouts.'); return accepted(client.send({contextLoadouts:{schemaVersion:1,requestId:randomUUID(),operation,profileId,payload:Buffer.from(loadoutPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.skillSourceLifecycle': { const value=asRecord(payload); const operation=['save','get','check_update'].includes(String(value['operation']))?String(value['operation']):null; const installationId=asBoundedString(value['installationId']); const skillPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||installationId===null||skillPayload===null||idempotencyKey===null||expectedRevision===null||installationId.length>256||skillPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Skill Source Lifecycle.'); return accepted(client.send({skillSourceLifecycle:{schemaVersion:1,requestId:randomUUID(),operation,installationId,payload:Buffer.from(skillPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.kernelCapabilityFacade': { const value=asRecord(payload); const operation=['save_snapshot','get','call'].includes(String(value['operation']))?String(value['operation']):null; const recordId=asBoundedString(value['recordId']); const kernelPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||recordId===null||kernelPayload===null||idempotencyKey===null||expectedRevision===null||recordId.length>256||kernelPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Kernel Capability Facade.'); return accepted(client.send({kernelCapabilityFacade:{schemaVersion:1,requestId:randomUUID(),operation,recordId,payload:Buffer.from(kernelPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.authorizedSecurityAssessment': { const value=asRecord(payload); const operation=['authorize','start','get','record_finding','cancel'].includes(String(value['operation']))?String(value['operation']):null; const assessmentId=asBoundedString(value['assessmentId']); const assessmentPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||assessmentId===null||assessmentPayload===null||idempotencyKey===null||expectedRevision===null||assessmentId.length>256||assessmentPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Authorized Security Assessment.'); return accepted(client.send({authorizedSecurityAssessment:{schemaVersion:1,requestId:randomUUID(),operation,assessmentId,payload:Buffer.from(assessmentPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.runtimeServiceGraph': { const value=asRecord(payload); const operation=['save','get','pin','activate','supersede'].includes(String(value['operation']))?String(value['operation']):null; const graphId=asBoundedString(value['graphId']); const graphPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||graphId===null||graphPayload===null||idempotencyKey===null||expectedRevision===null||graphId.length>128||graphPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Runtime Service Graph.'); return accepted(client.send({runtimeServiceGraph:{schemaVersion:1,requestId:randomUUID(),operation,graphId,payload:Buffer.from(graphPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.agentProgramOptimizer': { const value=asRecord(payload); const operation=['save','get','optimize','pin','activate','supersede'].includes(String(value['operation']))?String(value['operation']):null; const programId=asBoundedString(value['programId']); const programPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||programId===null||programPayload===null||idempotencyKey===null||expectedRevision===null||programId.length>128||programPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Agent Program Optimizer.'); return accepted(client.send({agentProgramOptimizer:{schemaVersion:1,requestId:randomUUID(),operation,programId,payload:Buffer.from(programPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.projectKnowledgeNotebook': { const value=asRecord(payload); const operation=['save','get','pin','activate','supersede'].includes(String(value['operation']))?String(value['operation']):null; const notebookId=asBoundedString(value['notebookId']); const notebookPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||notebookId===null||notebookPayload===null||idempotencyKey===null||expectedRevision===null||notebookId.length>128||notebookPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Project Knowledge Notebook.'); return accepted(client.send({projectKnowledgeNotebook:{schemaVersion:1,requestId:randomUUID(),operation,notebookId,payload:Buffer.from(notebookPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.gitRemotePublicationProtocol': { const value=asRecord(payload); const operation=['save','get','publish'].includes(String(value['operation']))?String(value['operation']):null; const protocolId=asBoundedString(value['protocolId']); const protocolPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||protocolId===null||protocolPayload===null||idempotencyKey===null||expectedRevision===null||protocolId.length>128||protocolPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Git Remote Publication Protocol.'); return accepted(client.send({gitRemotePublicationProtocol:{schemaVersion:1,requestId:randomUUID(),operation,protocolId,payload:Buffer.from(protocolPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.voiceInputDictation': { const value=asRecord(payload); const operation=['save','get'].includes(String(value['operation']))?String(value['operation']):null; const profileId=asBoundedString(value['profileId']); const dictationPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||profileId===null||dictationPayload===null||idempotencyKey===null||expectedRevision===null||profileId.length>128||dictationPayload.length>512*1024)return failure('invalid-payload','Некорректная операция Voice Input & Dictation.'); return accepted(client.send({voiceInputDictation:{schemaVersion:1,requestId:randomUUID(),operation,profileId,payload:Buffer.from(dictationPayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.offlineExperienceConsolidation': { const value=asRecord(payload); const operation=['save','get','consolidate'].includes(String(value['operation']))?String(value['operation']):null; const cycleId=asBoundedString(value['cycleId']); const cyclePayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); if(operation===null||cycleId===null||cyclePayload===null||idempotencyKey===null||expectedRevision===null||cycleId.length>128||cyclePayload.length>512*1024)return failure('invalid-payload','Некорректная операция Offline Experience Consolidation.'); return accepted(client.send({offlineExperienceConsolidation:{schemaVersion:1,requestId:randomUUID(),operation,cycleId,payload:Buffer.from(cyclePayload,'utf8'),expectedRevision,idempotencyKey}})) }
    case 'core.workflowOptimizationLab': {
      const value=asRecord(payload); const operation=['evaluate','save_run','get_run','validate_candidate','promote'].includes(String(value['operation']))?String(value['operation']):null; const runId=asBoundedString(value['runId']); const optimizationPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']);
      if(operation===null||runId===null||optimizationPayload===null||idempotencyKey===null||expectedRevision===null||runId.length>128||optimizationPayload.length>128*1024)return failure('invalid-payload','Некорректная операция Workflow Optimization Lab.')
      return accepted(client.send({workflowOptimizationLab:{schemaVersion:1,requestId:randomUUID(),operation,runId,payload:Buffer.from(optimizationPayload,'utf8'),expectedRevision,idempotencyKey}}))
    }
    case 'core.coreTopicSubscriptionEventBus': {
      const value=asRecord(payload); const operation=['publish','subscribe','ack','nack'].includes(String(value['operation']))?String(value['operation']):null; const capability=asBoundedString(value['capability']); const busPayload=asBoundedString(value['payload']); const idempotencyKey=asBoundedString(value['idempotencyKey']);
      if(operation===null||capability===null||busPayload===null||idempotencyKey===null||capability.length>128||busPayload.length>64*1024)return failure('invalid-payload','Некорректная операция Core Topic Bus.')
      return accepted(client.send({coreTopicSubscriptionEventBus:{schemaVersion:1,requestId:randomUUID(),operation,capability,payload:Buffer.from(busPayload,'utf8'),idempotencyKey}}))
    }
    case 'core.dependencyAwareTaskGraph': {
      const value=asRecord(payload); const operation=['create','get','validate','apply_patch'].includes(String(value['operation']))?String(value['operation']):null; const graphId=asBoundedString(value['graphId']); const graphPayload=asBoundedString(value['payload']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']); const grants=Array.isArray(value['grants'])&&value['grants'].every(item=>typeof item==='string')?value['grants'] as string[]:[];
      if(operation===null||graphId===null||graphPayload===null||expectedRevision===null||graphId.length>128||graphPayload.length>512*1024||grants.length>256)return failure('invalid-payload','Некорректная операция графа задач.')
      return accepted(client.send({dependencyAwareTaskGraph:{schemaVersion:1,requestId:randomUUID(),operation,graphId,payload:Buffer.from(graphPayload,'utf8'),expectedRevision,grants}}))
    }
    case 'core.declarativeAgentComponentRegistry': {
      const value=asRecord(payload); const operation=['create','get','validate','replace','diff'].includes(String(value['operation']))?String(value['operation']):null; const registryId=asBoundedString(value['registryId']); const registryPayload=asBoundedString(value['payload']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']);
      if(operation===null||registryId===null||registryPayload===null||expectedRevision===null||registryId.length>128||registryPayload.length>64*1024)return failure('invalid-payload','Некорректная операция Component Registry.')
      return accepted(client.send({declarativeAgentComponentRegistry:{schemaVersion:1,requestId:randomUUID(),operation,registryId,payload:Buffer.from(registryPayload,'utf8'),expectedRevision}}))
    }
    case 'core.typedContextReferences': {
      const value=asRecord(payload); const operation=['resolve','budget','kinds'].includes(String(value['operation']))?String(value['operation']):null; const refId=asBoundedString(value['refId']); const refPayload=asBoundedString(value['payload']);
      if(operation===null||refId===null||refPayload===null||refId.length>128||refPayload.length>128*1024)return failure('invalid-payload','Некорректная операция Context References.')
      return accepted(client.send({typedContextReferences:{schemaVersion:1,requestId:randomUUID(),operation,refId,payload:Buffer.from(refPayload,'utf8')}}))
    }
    case 'core.safeUiExtensionFramework': {
      const value=asRecord(payload); const operation=['install','get','validate','enable','disable','update'].includes(String(value['operation']))?String(value['operation']):null; const extensionId=asBoundedString(value['extensionId']); const extensionPayload=asBoundedString(value['payload']); const expectedRevision=value['expectedRevision']===undefined?0:asNonNegativeInteger(value['expectedRevision']);
      if(operation===null||extensionId===null||extensionPayload===null||expectedRevision===null||extensionId.length>128||extensionPayload.length>64*1024)return failure('invalid-payload','Некорректная операция UI Extension.')
      return accepted(client.send({safeUiExtensionFramework:{schemaVersion:1,requestId:randomUUID(),operation,extensionId,payload:Buffer.from(extensionPayload,'utf8'),expectedRevision}}))
    }
    case 'core.capabilityWorkbench': {
      const value = asRecord(payload)
      const operations = ['create','get','start','ready','stop','stopped','reset','degraded','recover','heartbeat','list_tools','call_tool','cancel','resource','snapshot','restore']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const instanceId = asBoundedString(value['instanceId'])
      const ownerId = asBoundedString(value['ownerId'])
      const workbenchPayload = asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      const grants = Array.isArray(value['grants']) && value['grants'].every(item => typeof item === 'string') ? value['grants'] as string[] : []
      if (operation === null || instanceId === null || ownerId === null || workbenchPayload === null || expectedRevision === null || instanceId.length > 128 || ownerId.length > 128 || workbenchPayload.length > 256 * 1024 || grants.length > 128) return failure('invalid-payload', 'Некорректная операция Capability Workbench.')
      return accepted(client.send({capabilityWorkbench:{schemaVersion:1,instanceId,ownerId,operation,payload:Buffer.from(workbenchPayload,'utf8'),expectedRevision,grants}}))
    }
    case 'core.teamCoordinator': {
      const value = asRecord(payload)
      const operations = ['create','get','list','propose','assign','consult','review','decompose','reassign','cancel']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const workItemId = asBoundedString(value['workItemId'])
      const coordinatorPayload = asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || workItemId === null || coordinatorPayload === null || expectedRevision === null || idempotencyKey === null || workItemId.length > 128 || coordinatorPayload.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Team Coordinator.')
      return accepted(client.send({teamCoordinator:{schemaVersion:1,workItemId,operation,payload:Buffer.from(coordinatorPayload,'utf8'),expectedRevision,idempotencyKey}}))
    }
    case 'core.projectInstructionStack': {
      const value = asRecord(payload)
      const operations = ['discover', 'compile', 'get', 'toggle']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const workspaceRoot = asBoundedString(value['workspaceRoot'])
      const stackPayload = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      const relevantPaths = Array.isArray(value['relevantPaths']) && value['relevantPaths'].every(item => typeof item === 'string') ? value['relevantPaths'] as string[] : []
      if (operation === null || workspaceRoot === null || stackPayload === null || expectedRevision === null || idempotencyKey === null || workspaceRoot.length > 260 || stackPayload.length > 64 * 1024 || relevantPaths.length > 64 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Project Instruction Stack.')
      return accepted(client.send({projectInstructionStack:{schemaVersion:1,workspaceRoot,operation,payload:Buffer.from(stackPayload,'utf8'),relevantPaths,expectedRevision,idempotencyKey}}))
    }
    case 'core.workspaceSets': {
      const value = asRecord(payload)
      const operations = ['create', 'get', 'update', 'bind', 'search']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const setId = asBoundedString(value['setId'])
      const setPayload = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || setId === null || setPayload === null || expectedVersion === null || idempotencyKey === null || setId.length > 128 || setPayload.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Workspace Sets.')
      return accepted(client.send({workspaceSets:{schemaVersion:1,setId,operation,payload:Buffer.from(setPayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.knowledgeSourceRegistry': {
      const value = asRecord(payload)
      const operations = ['register', 'get', 'bind', 'index', 'retrieve', 'collection_register', 'collection_get', 'collection_view']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const sourceId = asBoundedString(value['sourceId'])
      const sourcePayload = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || sourceId === null || sourcePayload === null || expectedVersion === null || idempotencyKey === null || sourceId.length > 128 || sourcePayload.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Knowledge Source Registry.')
      return accepted(client.send({knowledgeSourceRegistry:{schemaVersion:1,sourceId,operation,payload:Buffer.from(sourcePayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.durableRemoteTaskBridge': {
      const value = asRecord(payload)
      const operations = ['submit', 'status', 'cancel', 'poll', 'result']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const remoteTaskId = asBoundedString(value['remoteTaskId'])
      const taskPayload = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || remoteTaskId === null || taskPayload === null || expectedVersion === null || idempotencyKey === null || remoteTaskId.length > 128 || taskPayload.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Durable Remote Task Bridge.')
      return accepted(client.send({durableRemoteTaskBridge:{schemaVersion:1,remoteTaskId,operation,payload:Buffer.from(taskPayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.messageInterventionPolicies': {
      const value = asRecord(payload)
      const operation = String(value['operation']) === 'evaluate' ? 'evaluate' : null
      const interventionPayload = asBoundedString(value['payload'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || interventionPayload === null || expectedVersion === null || idempotencyKey === null || interventionPayload.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Message Intervention Policies.')
      return accepted(client.send({messageInterventionPolicies:{schemaVersion:1,operation,payload:Buffer.from(interventionPayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.batchInvocationRuntime': {
      const value = asRecord(payload); const operations = ['create', 'get', 'start', 'resume', 'result']; const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null; const batchId = asBoundedString(value['batchId']); const batchPayload = value['payload'] === undefined ? '' : asBoundedString(value['payload']); const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion']); const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey']); if (operation === null || batchId === null || batchPayload === null || expectedVersion === null || idempotencyKey === null || batchId.length > 128 || batchPayload.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Batch Invocation Runtime.'); return accepted(client.send({batchInvocationRuntime:{schemaVersion:1,batchId,operation,payload:Buffer.from(batchPayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.policyAwareToolResultCache': {
      const value = asRecord(payload); const operations = ['inspect', 'put', 'get', 'invalidate']; const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null; const cacheKey = asBoundedString(value['cacheKey']); const body = value['payload'] === undefined ? '' : asBoundedString(value['payload']); const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion']); const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey']); if (operation === null || cacheKey === null || body === null || expectedVersion === null || idempotencyKey === null || cacheKey.length > 128 || body.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Policy-Aware Tool Result Cache.'); return accepted(client.send({policyAwareToolResultCache:{schemaVersion:1,operation,cacheKey,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.codeAnchoredIntentMarkers': { const value=asRecord(payload); const operation=value['operation']==='propose'?'propose':'scan'; const filePath=asBoundedString(value['filePath']); const revision=asBoundedString(value['revision']); const body=value['payload']===undefined?'':asBoundedString(value['payload']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(filePath===null||revision===null||body===null||idempotencyKey===null||filePath.length>4096||body.length>64*1024)return failure('invalid-payload','Некорректная операция Code-Anchored Intent Markers.'); return accepted(client.send({codeAnchoredIntentMarkers:{schemaVersion:1,operation,filePath,revision,payload:Buffer.from(body,'utf8'),idempotencyKey}})) }
    case 'core.modelPurposeRouting': { const value=asRecord(payload); const operation=value['operation']==='put'?'put':'get'; const body=value['payload']===undefined?'':asBoundedString(value['payload']); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(body===null||expectedVersion===null||idempotencyKey===null||body.length>256*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректная операция Model Purpose Routing.'); return accepted(client.send({modelPurposeRouting:{schemaVersion:1,operation,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.localModelRuntimeManager': { const value=asRecord(payload); const allowed=['inspect','hardware','fit','download_artifact','save_policy','get_policy','start','stop','probe','verify_artifact','promote_artifact','transition','profile','register_model','register_runtime','register_artifact','register_session','recover','ollama_pull','adapter_status','install_adapter','adaptation_create','adaptation_start','adaptation_poll','adaptation_calibrate','adaptation_benchmark','adaptation_promote','adaptation_get','adaptation_list','adaptation_cancel','adaptation_reject']; const operation=allowed.includes(String(value['operation']))?String(value['operation']):'inspect'; const body=value['payload']===undefined?'':asBoundedString(value['payload']); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(body===null||expectedVersion===null||idempotencyKey===null||body.length>256*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректная операция Local Model Runtime Manager.'); return accepted(client.send({localModelRuntimeManager:{schemaVersion:1,operation,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.architectureSnapshot': { const value=asRecord(payload); const root=asBoundedString(value['workspaceRoot']); const body=value['payload']===undefined?'':asBoundedString(value['payload']); const id= value['snapshotId']===undefined?'architecture-current':asBoundedString(value['snapshotId']); const allowed=['current','refresh','rebuild','inspect','get','evidence','open_evidence','upstream','downstream','route','compare','review']; const requested=asBoundedString(value['operation']); const operation=requested===null?'current':(allowed.includes(requested)?requested:null); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(root===null||body===null||id===null||operation===null||expectedVersion===null||idempotencyKey===null||body.length>256*1024)return failure('invalid-payload','Некорректный запрос architecture snapshot.'); return accepted(client.send({architectureSnapshot:{schemaVersion:1,operation,snapshotId:id,workspaceRoot:root,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.persistentAgentOrganizationRegistry': {
      const value = asRecord(payload)
      const allowed = ['list','get','history','create','revise','activate','pause','suspend','resume','retire','reporting_set','goal_bind','goal_unbind','assignment_create','assignment_cancel','resolve','availability','activity','recover']
      const requested = asBoundedString(value['operation'])
      const operation = requested !== null && allowed.includes(requested) ? requested : null
      const agentId = value['agentId'] === undefined ? '' : asBoundedString(value['agentId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const body = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || agentId === null || ownerScope === null || body === null || expectedRevision === null || idempotencyKey === null || agentId.length > 128 || ownerScope.length > 128 || body.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректный запрос реестра постоянных агентов.')
      return accepted(client.send({persistentAgentOrganizationRegistry:{schemaVersion:1,requestId:randomUUID(),ownerScope,operation,agentId,actor:'user',payload:Buffer.from(body,'utf8'),expectedRevision,idempotencyKey}}))
    }
    case 'core.executionEnvironmentProfile': {
      const value = asRecord(payload)
      const allowed = ['list','get','create','revise','preflight','activate','rollback','current','history']
      const requested = asBoundedString(value['operation'])
      const operation = requested !== null && allowed.includes(requested) ? requested : null
      const profileId = value['profileId'] === undefined ? '' : asBoundedString(value['profileId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const body = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || profileId === null || ownerScope === null || body === null || expectedRevision === null || idempotencyKey === null || profileId.length > 128 || ownerScope.length > 128 || body.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректный запрос execution environment profile.')
      return accepted(client.send({executionEnvironmentProfile:{schemaVersion:1,requestId:randomUUID(),ownerScope,operation,profileId,payload:Buffer.from(body,'utf8'),expectedRevision,idempotencyKey}}))
    }
    case 'core.contextNamespace': {
      const value = asRecord(payload)
      const operations = ['register_node','register_projection','save_view','record_trace','list_children','get_abstract','get_overview','resolve_detail','search_within','find_descendants','explain_selection','retrieve']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const namespaceId = asBoundedString(value['namespaceId'])
      const body = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || namespaceId === null || body === null || expectedRevision === null || idempotencyKey === null || namespaceId.length > 128 || body.length > 128 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Context Namespace.')
      return accepted(client.send({contextNamespace:{schemaVersion:1,requestId:randomUUID(),operation,namespaceId,payload:Buffer.from(body,'utf8'),expectedRevision,idempotencyKey}}))
    }
    case 'core.backgroundExecution': {
      const value = asRecord(payload)
      const operations = ['create_run','get_run','list_runs','cancel_run','resume_run','wait','create_schedule','revise_schedule','set_schedule_enabled','list_schedules','list_queues','upsert_queue','list_attempts','wake_due','dispatch_once']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const runId = value['runId'] === undefined ? '' : asBoundedString(value['runId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const body = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asNonNegativeInteger(value['expectedRevision'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || runId === null || ownerScope === null || body === null || expectedRevision === null || idempotencyKey === null || runId.length > 128 || ownerScope.length > 256 || body.length > 64 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Durable Background Execution.')
      return accepted(client.send({backgroundExecution:{schemaVersion:1,requestId:randomUUID(),ownerScope,operation,runId,payload:Buffer.from(body,'utf8'),expectedRevision,idempotencyKey}}))
    }
    case 'core.agentGitChangeSets': {
      const value = asRecord(payload)
      const operations = ['observe', 'candidate', 'get_candidate', 'reconcile', 'commit', 'undo', 'keep']
      const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null
      const changeSetId = asBoundedString(value['changeSetId'])
      const workspaceRoot = value['workspaceRoot'] === undefined ? '' : asBoundedString(value['workspaceRoot'])
      const changePayload = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey'])
      if (operation === null || changeSetId === null || workspaceRoot === null || changePayload === null || expectedVersion === null || idempotencyKey === null || Buffer.byteLength(changeSetId, 'utf8') > 128 || Buffer.byteLength(workspaceRoot, 'utf8') > 32768 || Buffer.byteLength(changePayload, 'utf8') > 64 * 1024 || Buffer.byteLength(idempotencyKey, 'utf8') > 128) return failure('invalid-payload', 'Некорректная операция Agent Git Change Sets.')
      return accepted(client.send({agentGitChangeSets:{schemaVersion:1,changeSetId,operation,workspaceRoot,payload:Buffer.from(changePayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.architectEditorPipeline': {
      const value = asRecord(payload); const operations = ['create', 'get', 'accept_intent']; const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null; const pipelineId = asBoundedString(value['pipelineId']); const pipelinePayload = value['payload'] === undefined ? '' : asBoundedString(value['payload']); const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion']); const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey']); if (operation === null || pipelineId === null || pipelinePayload === null || expectedVersion === null || idempotencyKey === null || pipelineId.length > 128 || pipelinePayload.length > 256 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Architect/Editor Pipeline.'); return accepted(client.send({architectEditorPipeline:{schemaVersion:1,pipelineId,operation,payload:Buffer.from(pipelinePayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.eventVisualizerRegistry': {
      const value = asRecord(payload); const operations = ['list', 'register', 'resolve']; const operation = operations.includes(String(value['operation'])) ? String(value['operation']) : null; const visualizerId = value['visualizerId'] === undefined ? '' : asBoundedString(value['visualizerId']); const registryPayload = value['payload'] === undefined ? '' : asBoundedString(value['payload']); const expectedVersion = value['expectedVersion'] === undefined ? 0 : asNonNegativeInteger(value['expectedVersion']); const idempotencyKey = value['idempotencyKey'] === undefined ? randomUUID() : asBoundedString(value['idempotencyKey']); if (operation === null || visualizerId === null || registryPayload === null || expectedVersion === null || idempotencyKey === null || visualizerId.length > 128 || registryPayload.length > 256 * 1024 || idempotencyKey.length > 128) return failure('invalid-payload', 'Некорректная операция Event Visualizer Registry.'); return accepted(client.send({eventVisualizerRegistry:{schemaVersion:1,visualizerId,operation,payload:Buffer.from(registryPayload,'utf8'),expectedVersion,idempotencyKey}}))
    }
    case 'core.outputGuardrailPipeline': { const value=asRecord(payload); const pipelineId=asBoundedString(value['pipelineId']); const pipelinePayload=asBoundedString(value['payload']); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(pipelineId===null||pipelinePayload===null||expectedVersion===null||idempotencyKey===null||pipelineId.length>128||pipelinePayload.length>512*1024)return failure('invalid-payload','Некорректные параметры Output Guardrail Pipeline.'); return accepted(client.send({outputGuardrailPipeline:{schemaVersion:1,pipelineId,operation:'evaluate',payload:Buffer.from(pipelinePayload,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.customizationInventory': { const value=asRecord(payload); const operation=asBoundedString(value['operation']); const itemId=value['itemId']===undefined?'':asBoundedString(value['itemId']); const inventoryPayload=value['payload']===undefined?'':asBoundedString(value['payload']); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(operation===null||!['list','register','remove'].includes(operation)||itemId===null||inventoryPayload===null||expectedVersion===null||idempotencyKey===null||itemId.length>128||inventoryPayload.length>256*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректные параметры Customization Inventory.'); return accepted(client.send({customizationInventory:{schemaVersion:1,itemId,operation,payload:Buffer.from(inventoryPayload,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.standingApprovalProfiles': { const value=asRecord(payload); const operation=asBoundedString(value['operation']); const profileId=value['profileId']===undefined?'':asBoundedString(value['profileId']); const profilePayload=value['payload']===undefined?'':asBoundedString(value['payload']); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(operation===null||!['list','create','update','revoke','match'].includes(operation)||profileId===null||profilePayload===null||expectedVersion===null||idempotencyKey===null||profileId.length>128||profilePayload.length>256*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректные параметры Standing Approval Profiles.'); return accepted(client.send({standingApprovalProfiles:{schemaVersion:1,profileId,operation,payload:Buffer.from(profilePayload,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.approvalPolicyProfiles': { const value=asRecord(payload); const operation=asBoundedString(value['operation']); const profileId=value['profileId']===undefined?'':asBoundedString(value['profileId']); const body=value['payload']===undefined?'':asBoundedString(value['payload']); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(operation===null||!['list','create','update','revoke','decide'].includes(operation)||profileId===null||body===null||expectedVersion===null||idempotencyKey===null||profileId.length>128||body.length>256*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректные параметры Approval Policy Profiles.'); return accepted(client.send({approvalPolicyProfiles:{schemaVersion:1,profileId,operation,payload:Buffer.from(body,'utf8'),expectedVersion,idempotencyKey}})) }
    case 'core.checkpointForking': { const value=asRecord(payload); const forkRunId=asBoundedString(value['forkRunId']); const body=asBoundedString(value['payload']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(forkRunId===null||body===null||idempotencyKey===null||forkRunId.length>128||body.length>256*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректные параметры checkpoint fork.'); return accepted(client.send({checkpointForking:{schemaVersion:1,forkRunId,operation:'fork',payload:Buffer.from(body,'utf8'),expectedVersion:0,idempotencyKey}})) }
    case 'core.privacyTelemetryGovernance': { const value=asRecord(payload); const operation=asBoundedString(value['operation']); const category=value['category']===undefined?'':asBoundedString(value['category']); const body=value['payload']===undefined?'':asBoundedString(value['payload']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(operation===null||!['consent','enqueue','list','clear'].includes(operation)||category===null||body===null||idempotencyKey===null||category.length>64||body.length>64*1024||idempotencyKey.length>128)return failure('invalid-payload','Некорректные параметры privacy telemetry.'); return accepted(client.send({privacyTelemetryGovernance:{schemaVersion:1,operation,category,payload:Buffer.from(body,'utf8'),expectedVersion:0,idempotencyKey}})) }
    case 'core.conversationBridgeAdapters': { const value=asRecord(payload); const operation=asBoundedString(value['operation']); const bridgeId=asBoundedString(value['bridgeId']); const body=value['payload']===undefined?'':asBoundedString(value['payload']); const expectedRevision=value['expectedRevision']===undefined?0:asBoundedNumber(value['expectedRevision'],Number.MAX_SAFE_INTEGER); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); const correlationId=value['correlationId']===undefined?'':asBoundedString(value['correlationId']); if(operation===null||!['create','revoke','bind','inbound','remote_command','project','list','clear'].includes(operation)||bridgeId===null||body===null||expectedRevision===null||idempotencyKey===null||correlationId===null||bridgeId.length>128||body.length>256*1024||idempotencyKey.length>128||correlationId.length>128)return failure('invalid-payload','Некорректные параметры conversation bridge.'); return accepted(client.send({conversationBridgeAdapters:{schemaVersion:1,operation,bridgeId,payload:Buffer.from(body,'utf8'),expectedRevision,idempotencyKey,correlationId}})) }
    case 'core.reasoningOperatorLibrary': { const value=asRecord(payload); const operations=['list','register','execute']; const operation=operations.includes(String(value['operation']))?String(value['operation']):null; const operatorId=value['operatorId']===undefined?'':asBoundedString(value['operatorId']); const operatorPayload=value['payload']===undefined?'':asBoundedString(value['payload']); const expectedVersion=value['expectedVersion']===undefined?0:asNonNegativeInteger(value['expectedVersion']); const idempotencyKey=value['idempotencyKey']===undefined?randomUUID():asBoundedString(value['idempotencyKey']); if(operation===null||operatorId===null||operatorPayload===null||expectedVersion===null||idempotencyKey===null||operatorId.length>128||operatorPayload.length>256*1024)return failure('invalid-payload','Некорректная операция Reasoning Operator Library.'); return accepted(client.send({reasoningOperatorLibrary:{schemaVersion:1,operatorId,operation,payload:Buffer.from(operatorPayload,'utf8'),expectedVersion,idempotencyKey}})) }

    case 'core.createAnalysisKernel': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const workspaceId = asBoundedString(value['workspaceId'])
      const runtimeVersion = asBoundedString(value['runtimeVersion'])
      const packageManifestHash = asBoundedString(value['packageManifestHash'])
      const policyHash = asBoundedString(value['policyHash'])
      const limitsJson = value['limitsJson'] === undefined ? '' : asBoundedString(value['limitsJson'])
      if (taskId === null || workspaceId === null || runtimeVersion === null || packageManifestHash === null || policyHash === null || limitsJson === null) {
        return failure('invalid-payload', 'Некорректные параметры analysis kernel.')
      }
      return accepted(client.send({ createAnalysisKernel: { taskId, workspaceId, runtimeVersion, packageManifestHash, policyHash, limitsJson: Buffer.from(limitsJson, 'utf8') } }))
    }

    case 'core.getAnalysisKernel': {
      const value = asRecord(payload)
      const kernelId = asBoundedString(value['kernelId'])
      const maxObjects = value['maxObjects'] === undefined ? 0 : asBoundedNumber(value['maxObjects'], 1024)
      if (kernelId === null || maxObjects === null) return failure('invalid-payload', 'Некорректный идентификатор kernel.')
      return accepted(client.send({ getAnalysisKernel: { kernelId, maxObjects } }))
    }

    case 'core.listAnalysisKernels': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const maxItems = value['maxItems'] === undefined ? 32 : asBoundedNumber(value['maxItems'], 32)
      if (taskId === null || taskId.trim().length === 0 || maxItems === null) {
        return failure('invalid-payload', 'Некорректный идентификатор задачи для списка kernel.')
      }
      return accepted(client.send({ listAnalysisKernels: { taskId: taskId.trim(), maxItems } }))
    }

    case 'core.executeAnalysisKernel': {
      const value = asRecord(payload)
      const kernelId = asBoundedString(value['kernelId'])
      const requestId = asBoundedString(value['requestId'])
      const operation = asBoundedString(value['operation'])
      const args = asBoundedString(value['args'])
      const requestedCapability = value['requestedCapability'] === undefined ? '' : asBoundedString(value['requestedCapability'])
      const correlationId = asBoundedString(value['correlationId'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const contextRefs = Array.isArray(value['contextRefs']) && value['contextRefs'].every((ref): ref is string => typeof ref === 'string' && ref.length <= 256) ? value['contextRefs'] : []
      if (kernelId === null || requestId === null || operation === null || args === null || requestedCapability === null || correlationId === null || idempotencyKey === null || contextRefs.length > 32) {
        return failure('invalid-payload', 'Некорректный запрос analysis kernel.')
      }
      return accepted(client.send({ executeAnalysisKernel: { kernelId, requestId, operation, args: Buffer.from(args, 'utf8'), requestedCapability, contextRefs, correlationId, idempotencyKey } }))
    }

    case 'core.resetAnalysisKernel': {
      const value = asRecord(payload)
      const kernelId = asBoundedString(value['kernelId'])
      const expectedRevision = asNonNegativeInteger(value['expectedRevision'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (kernelId === null || expectedRevision === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректный reset analysis kernel.')
      return accepted(client.send({ resetAnalysisKernel: { kernelId, expectedRevision, idempotencyKey } }))
    }

    case 'core.listRefinementCandidates': {
      const value = asRecord(payload)
      const ownerScope = asBoundedString(value['ownerScope'])
      const limit = value['limit'] === undefined ? 0 : asBoundedNumber(value['limit'], 128)
      if (ownerScope === null || limit === null) return failure('invalid-payload', 'Некорректный scope refinement.')
      return accepted(client.send({ listRefinementCandidates: { ownerScope, limit } }))
    }

    case 'core.getRefinementCandidate': {
      const value = asRecord(payload)
      const candidateId = asBoundedString(value['candidateId'])
      const revision = asNonNegativeInteger(value['revision'])
      if (candidateId === null || revision === null) return failure('invalid-payload', 'Некорректный candidate refinement.')
      return accepted(client.send({ getRefinementCandidate: { candidateId, revision } }))
    }

    case 'core.refinementAction': {
      const value = asRecord(payload)
      const candidateId = asBoundedString(value['candidateId'])
      const revision = asNonNegativeInteger(value['revision'])
      const expectedVersion = asNonNegativeInteger(value['expectedVersion'])
      const action = ['approve', 'reject', 'activate', 'rollback'].includes(String(value['action'])) ? String(value['action']) : null
      const approvalToken = value['approvalToken'] === undefined ? '' : asBoundedString(value['approvalToken'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (candidateId === null || revision === null || expectedVersion === null || action === null || approvalToken === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректное действие refinement.')
      return accepted(client.send({ refinementAction: { candidateId, revision, expectedVersion, action, approvalToken, idempotencyKey } }))
    }

    case 'core.createGoal': {
      const value = asRecord(payload)
      const goalId = asGoalToken(value['goalId'])
      const workspacePath = asBoundedString(value['workspacePath'])
      const chatId = asGoalToken(value['chatId'])
      const objective = asBoundedString(value['objective'])
      const successCriteria = asGoalCriteria(value['successCriteria'])
      const tokenBudget = asOptionalGoalBudget(value['tokenBudget'])
      const costBudgetMicros = asOptionalGoalBudget(value['costBudgetMicros'])
      const continuationBudget = asOptionalGoalBudget(value['continuationBudget'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (goalId === null || workspacePath === null || chatId === null || objective === null || successCriteria === null || tokenBudget === null || costBudgetMicros === null || continuationBudget === null || idempotencyKey === null) {
        return failure('invalid-payload', 'Некорректные параметры цели.')
      }
      log('info', 'shell.command_forwarded', { command })
      return retireDisposableBeforeMutation(chats,[chatId],()=>accepted(client.send({ createGoal: { goalId, workspacePath, chatId, objective, successCriteria: [...successCriteria], tokenBudget, costBudgetMicros, continuationBudget, idempotencyKey } })))
    }

    case 'core.getGoal': {
      const goalId = asGoalToken(asRecord(payload)['goalId'])
      if (goalId === null) return failure('invalid-payload', 'Некорректный идентификатор цели.')
      return accepted(client.send({ getGoal: { goalId } }))
    }

    case 'core.listGoals': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const chatId = asGoalToken(value['chatId'])
      const limit = value['limit'] === undefined ? 0 : asOptionalLimit(value['limit'], 128)
      if (workspacePath === null || chatId === null || limit === null) return failure('invalid-payload', 'Некорректный список целей.')
      return accepted(client.send({ listGoals: { workspacePath, chatId, limit } }))
    }

    case 'core.pauseGoal':
    case 'core.resumeGoal':
    case 'core.cancelGoal': {
      const value = asRecord(payload)
      const goalId = asGoalToken(value['goalId'])
      const expectedVersion = asNonNegativeInteger(value['expectedVersion'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (goalId === null || expectedVersion === null || expectedVersion === 0 || idempotencyKey === null) return failure('invalid-payload', 'Некорректное действие цели.')
      const wireCommand = command === 'core.pauseGoal' ? 'pauseGoal' : command === 'core.resumeGoal' ? 'resumeGoal' : 'cancelGoal'
      if (wireCommand === 'pauseGoal') return accepted(client.send({ pauseGoal: { goalId, expectedVersion, idempotencyKey } }))
      if (wireCommand === 'resumeGoal') return accepted(client.send({ resumeGoal: { goalId, expectedVersion, idempotencyKey } }))
      return accepted(client.send({ cancelGoal: { goalId, expectedVersion, idempotencyKey } }))
    }

    case 'core.updateGoal': {
      const value = asRecord(payload)
      const goalId = asGoalToken(value['goalId'])
      const expectedVersion = asNonNegativeInteger(value['expectedVersion'])
      const objective = value['objective'] === undefined ? '' : asBoundedString(value['objective'])
      const successCriteria = value['successCriteria'] === undefined ? [] : asGoalCriteria(value['successCriteria'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (goalId === null || expectedVersion === null || expectedVersion === 0 || objective === null || successCriteria === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректное обновление цели.')
      return accepted(client.send({ updateGoal: { goalId, expectedVersion, objective, successCriteria: [...successCriteria], idempotencyKey } }))
    }

    case 'core.verifyGoalCriterion': {
      const value = asRecord(payload)
      const goalId = asGoalToken(value['goalId'])
      const expectedVersion = asNonNegativeInteger(value['expectedVersion'])
      const criterionId = asGoalToken(value['criterionId'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (goalId === null || expectedVersion === null || expectedVersion === 0 || criterionId === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректное подтверждение критерия.')
      return accepted(client.send({ verifyGoalCriterion: { goalId, expectedVersion, criterionId, idempotencyKey } }))
    }

    case 'core.linkGoalReference': {
      const value = asRecord(payload)
      const goalId = asGoalToken(value['goalId'])
      const expectedVersion = asNonNegativeInteger(value['expectedVersion'])
      const kind = asGoalReferenceKind(value['kind'])
      const referenceId = asGoalToken(value['referenceId'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (goalId === null || expectedVersion === null || expectedVersion === 0 || kind === null || referenceId === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректная связь цели.')
      return accepted(client.send({ linkGoalReference: { goalId, expectedVersion, kind, referenceId, idempotencyKey } }))
    }

    case 'core.saveContinuationPolicy': {
      const value = asRecord(payload)
      const policyJson = asBoundedString(value['policyJson'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const actor = asBoundedString(value['actor'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (policyJson === null || ownerScope === null || actor === null || idempotencyKey === null || policyJson.length > 65536) {
        return failure('invalid-payload', 'Некорректная Continuation Policy.')
      }
      return accepted(client.send({ saveContinuationPolicy: { policyJson: Buffer.from(policyJson, 'utf8'), ownerScope, actor, idempotencyKey } }))
    }

    case 'core.startContinuationRun': {
      const value = asRecord(payload)
      const runId = asGoalToken(value['runId'])
      const policyId = asGoalToken(value['policyId'])
      const policyRevision = asNonNegativeInteger(value['policyRevision'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const taskId = asBoundedString(value['taskId'])
      const goalId = value['goalId'] === undefined ? '' : asGoalToken(value['goalId'])
      const goalVersion = value['goalVersion'] === undefined ? 0 : asNonNegativeInteger(value['goalVersion'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (runId === null || policyId === null || policyRevision === null || policyRevision === 0 || ownerScope === null || taskId === null || goalId === null || goalVersion === null || idempotencyKey === null) {
        return failure('invalid-payload', 'Некорректный запуск continuation.')
      }
      return accepted(client.send({ startContinuationRun: { runId, policyId, policyRevision, ownerScope, taskId, goalId, goalVersion, idempotencyKey } }))
    }

    case 'core.getContinuationRun': {
      const runId = asGoalToken(asRecord(payload)['runId'])
      if (runId === null) return failure('invalid-payload', 'Некорректный continuation run.')
      return accepted(client.send({ getContinuationRun: { runId } }))
    }

    case 'core.stopContinuation': {
      const value = asRecord(payload)
      const runId = asGoalToken(value['runId'])
      const expectedState = value['expectedState'] === undefined ? 'running' : asBoundedString(value['expectedState'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (runId === null || expectedState !== 'running' || idempotencyKey === null) return failure('invalid-payload', 'Некорректная остановка continuation.')
      return accepted(client.send({ stopContinuation: { runId, expectedState, idempotencyKey } }))
    }

    case 'core.pauseContinuation': {
      const value = asRecord(payload)
      const runId = asGoalToken(value['runId'])
      const expectedState = value['expectedState'] === undefined ? 'running' : value['expectedState']
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (runId === null || expectedState !== 'running' || idempotencyKey === null) return failure('invalid-payload', 'Некорректная пауза continuation.')
      return accepted(client.send({ pauseContinuation: { runId, expectedState, idempotencyKey } }))
    }

    case 'core.resumeContinuation': {
      const value = asRecord(payload)
      const runId = asGoalToken(value['runId'])
      const expectedState = value['expectedState'] === undefined ? 'paused' : value['expectedState']
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      if (runId === null || expectedState !== 'paused' || idempotencyKey === null) return failure('invalid-payload', 'Некорректное возобновление continuation.')
      return accepted(client.send({ resumeContinuation: { runId, expectedState, idempotencyKey } }))
    }


    case 'core.listRetainedChildren': {
      const value = asRecord(payload)
      const limit = value['limit'] === undefined ? 0 : asBoundedNumber(value['limit'], 100)
      if (limit === null) return failure('invalid-payload', 'Некорректный лимит retained children.')
      return accepted(client.send({ listRetainedChildren: { parentId: '', limit } }))
    }

    case 'core.getRetainedChild': {
      const childId = asGoalToken(asRecord(payload)['childId'])
      if (childId === null) return failure('invalid-payload', 'Некорректный child id.')
      return accepted(client.send({ getRetainedChild: { parentId: '', childId } }))
    }

    case 'core.retainChild': {
      const value = asRecord(payload)
      const childId = asGoalToken(value['childId'])
      const familyRootId = value['familyRootId'] === undefined ? '' : asGoalToken(value['familyRootId'])
      const role = asBoundedString(value['role'])
      const stableName = value['stableName'] === undefined ? '' : asBoundedString(value['stableName'])
      const revision = value['revision'] === undefined ? 0 : asBoundedNumber(value['revision'], Number.MAX_SAFE_INTEGER)
      const grantSnapshotHash = asBoundedString(value['grantSnapshotHash'])
      const contextScopeHash = asBoundedString(value['contextScopeHash'])
      const workspaceStateRef = value['workspaceStateRef'] === undefined ? '' : asBoundedString(value['workspaceStateRef'])
      const lastReportRef = value['lastReportRef'] === undefined ? '' : asBoundedString(value['lastReportRef'])
      const retainedUntilMs = value['retainedUntilMs'] === undefined ? 0 : asBoundedNumber(value['retainedUntilMs'], Number.MAX_SAFE_INTEGER)
      const createdAtMs = value['createdAtMs'] === undefined ? 0 : asBoundedNumber(value['createdAtMs'], Number.MAX_SAFE_INTEGER)
      const lastActiveAtMs = value['lastActiveAtMs'] === undefined ? 0 : asBoundedNumber(value['lastActiveAtMs'], Number.MAX_SAFE_INTEGER)
      const expectedRegistryVersion = value['expectedRegistryVersion'] === undefined ? 0 : asBoundedNumber(value['expectedRegistryVersion'], Number.MAX_SAFE_INTEGER)
      if (childId === null || familyRootId === null || role === null || stableName === null || revision === null || grantSnapshotHash === null || contextScopeHash === null || workspaceStateRef === null || lastReportRef === null || retainedUntilMs === null || createdAtMs === null || lastActiveAtMs === null || expectedRegistryVersion === null) return failure('invalid-payload', 'Некорректный retained child.')
      return accepted(client.send({ retainChild: { parentId: '', childId, familyRootId, role, stableName, revision, grantSnapshotHash, contextScopeHash, workspaceStateRef, lastReportRef, retainedUntilMs, createdAtMs, lastActiveAtMs, expectedRegistryVersion } }))
    }

    case 'core.sendChildFollowUp': {
      const value = asRecord(payload)
      const childId = asGoalToken(value['childId'])
      const idempotencyKey = asGoalToken(value['idempotencyKey'])
      const expectedChildRevision = asBoundedNumber(value['expectedChildRevision'], Number.MAX_SAFE_INTEGER)
      const instruction = asBoundedString(value['instruction'])
      const contextRefs = value['contextRefs'] === undefined ? [] : asRetainedStringArray(value['contextRefs'], 32, 512)
      const requestedGrants = value['requestedGrants'] === undefined ? [] : asRetainedStringArray(value['requestedGrants'], 16, 256)
      const budgetJson = value['budgetJson'] === undefined ? '' : asBoundedString(value['budgetJson'])
      const mode = value['mode'] === undefined ? 'follow_up' : value['mode']
      const correlationId = asGoalToken(value['correlationId'])
      if (childId === null || idempotencyKey === null || expectedChildRevision === null || instruction === null || contextRefs === null || requestedGrants === null || budgetJson === null || !['follow_up', 'steer', 'auto'].includes(String(mode)) || correlationId === null) return failure('invalid-payload', 'Некорректный follow-up.')
      return accepted(client.send({ sendChildFollowUp: { parentId: '', childId, idempotencyKey, expectedChildRevision, instruction, contextRefs, requestedGrants, budgetJson, mode: String(mode), correlationId } }))
    }

    case 'core.deleteRetainedChild': {
      const value = asRecord(payload)
      const childId = asGoalToken(value['childId'])
      const expectedRegistryVersion = value['expectedRegistryVersion'] === undefined ? 0 : asBoundedNumber(value['expectedRegistryVersion'], Number.MAX_SAFE_INTEGER)
      if (childId === null || expectedRegistryVersion === null) return failure('invalid-payload', 'Некорректное удаление retained child.')
      return accepted(client.send({ deleteRetainedChild: { parentId: '', childId, expectedRegistryVersion } }))
    }

    case 'core.getHiveState': {
      return accepted(client.send({ hiveState: { schemaVersion: 1, requestId: '' } }))
    }

    case 'hive.getCityMap': {
      // Read-only observation data served directly by evohime-hive-daemon;
      // the client itself degrades every failure to `available: false`.
      const hiveDaemon = options.hiveDaemon
      if (!hiveDaemon) {
        return failure('protocol-error', 'Клиент демона Улья недоступен в этой сборке.')
      }
      return hiveDaemon
        .getCityMap()
        .then((outcome) => ({ ok: true, value: outcome }))
        .catch(() => ({ ok: true, value: { available: false, snapshot: null } as const }))
    }

    case 'hive.getHoneycombWorld': {
      const hiveDaemon = options.hiveDaemon
      if (!hiveDaemon || !hiveDaemon.getHoneycombWorld) {
        return failure('protocol-error', 'Клиент демона Улья недоступен в этой сборке.')
      }
      return hiveDaemon
        .getHoneycombWorld()
        .then((outcome) => ({ ok: true, value: outcome }))
        .catch(() => ({ ok: true, value: { available: false, world: null } as const }))
    }

    case 'hive.getHoneycombDelta': {
      const hiveDaemon = options.hiveDaemon
      if (!hiveDaemon || !hiveDaemon.getHoneycombDelta) {
        return failure('protocol-error', 'Клиент демона Улья недоступен в этой сборке.')
      }
      const fromRevisionRaw = asRecord(payload)['fromRevision']
      const fromRevision =
        typeof fromRevisionRaw === 'number' && Number.isInteger(fromRevisionRaw) && fromRevisionRaw >= 0
          ? fromRevisionRaw
          : 0
      return hiveDaemon
        .getHoneycombDelta(fromRevision)
        .then((outcome) => ({ ok: true, value: outcome }))
        .catch(() => ({ ok: true, value: { available: false, delta: null } as const }))
    }

    case 'hive.getState': {
      const hiveDaemon = options.hiveDaemon
      if (!hiveDaemon || !hiveDaemon.getHiveState) {
        return failure('protocol-error', 'Клиент демона Улья недоступен в этой сборке.')
      }
      return hiveDaemon
        .getHiveState()
        .then((outcome) => ({ ok: true, value: outcome }))
        .catch(() => ({ ok: true, value: { available: false, snapshot: null } as const }))
    }

    case 'hive.getObservationStatus': {
      const hiveDaemon = options.hiveDaemon
      if (!hiveDaemon || !hiveDaemon.getObservationStatus) {
        return failure('protocol-error', 'Клиент демона Улья недоступен в этой сборке.')
      }
      return hiveDaemon
        .getObservationStatus()
        .then((outcome) => ({ ok: true, value: outcome }))
        .catch(() => ({ ok: true, value: { available: false, snapshot: null } as const }))
    }

    case 'core.getHiveObservationStatus': {
      return accepted(client.send({ hiveObservationStatus: { schemaVersion: 1, requestId: '' } }))
    }

    case 'core.hiveProjectInstruction': {
      const request = validateHiveProjectInstructionRequest(payload)
      if (!request) return failure('invalid-payload', 'Некорректная инструкция проекта.')
      return requestHiveProjectInstruction(client,request).then(value=>({ok:true as const,value}))
        .catch(error=>failure('protocol-error', error instanceof Error && error.message === 'instruction_revision_conflict'
          ? 'Инструкция изменилась. Обновите её перед сохранением.' : 'Core не подтвердил операцию с инструкцией.'))
    }

    case 'core.antigravityProbe':
      return failure('protocol-error', 'Проверка Antigravity требует основного окна Евы.')

    case 'core.hiveProjectSpecialists': {
      const request = validateSpecialistRequest(payload)
      if (!request) return failure('invalid-payload', 'Некорректная операция со специалистами проекта.')
      return requestHiveProjectSpecialists(client, request).then(value => ({ok:true as const,value}))
    }

    case 'core.setHiveSetting': {
      const record = asRecord(payload)
      const key = asBoundedString(record['key'])
      const value = record['value']
      if (key === null || (key === 'project_instruction' || key === 'project_specialists') || key.length > 128 || typeof value !== 'string' || value.length > 4_096) {
        return failure('invalid-payload', 'Некорректный параметр настройки улья.')
      }
      if (key === 'hive_api_key' || key === 'hive_fallback_api_key') {
        const providerRaw = record['provider']
        if (providerRaw !== undefined && (typeof providerRaw !== 'string' || providerRaw.trim().length > 64 || (providerRaw.trim().length > 0 && !/^[a-zA-Z0-9_-]+$/.test(providerRaw.trim())))) {
          return failure('invalid-payload', 'Некорректный провайдер Улья.')
        }
        const normalized = normalizeApiKey(value)
        if (normalized === null) {
          return failure('invalid-payload', 'Некорректный API-ключ Улья.')
        }
        const saved = key === 'hive_fallback_api_key'
          ? providers.saveHiveFallbackApiKey(normalized, providerRaw)
          : providers.saveHiveApiKey(normalized, providerRaw)
        if (!saved) {
          log('error', 'shell.hive_provider_encryption_unavailable', {})
          return failure('protocol-error', 'Настройки не сохранены. Проверь ключ, профиль и адрес. Для смены адреса сначала удали связанные ключи.')
        }
        // Never log the key value, only whether a credential is configured.
        log('info', key === 'hive_fallback_api_key' ? 'shell.hive_fallback_api_key_saved' : 'shell.hive_api_key_saved', {
          configured: normalized.length > 0,
          provider: typeof providerRaw === 'string' && providerRaw.trim().length > 0 ? providerRaw.trim().toLowerCase() : 'rout'
        })
        const envPayload = typeof providers.environment === 'function' ? providers.environment() : {}
        const liveUpdate = client.send({
          updateProviderConfig: {
            schemaVersion: 1,
            requestId: randomUUID(),
            envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
          }
        })
        const appliedLive = liveUpdate === 'queued'
        log('info', 'shell.hive_provider_live_update', { key, appliedLive, status: liveUpdate })
        return { ok: true, value: { accepted: appliedLive } }
      }
      log('info', 'shell.command_forwarded', { command })
      // Запоминаем выбор автономности этой сессии: после перезапуска Core шелл
      // вернёт его (демон при старте сбрасывает флаг сам).
      if (key === 'proactive_evolution_enabled') rememberHiveAutonomyChoice(value)
      if (key === 'hive_autonomy_mode') rememberHiveAutonomyModeChoice(value)
      return accepted(client.send({ setHiveSetting: { schemaVersion: 1, requestId: '', key, value } }))
    }

    case 'core.hiveProjectLifecycle': {
      const record = asRecord(payload)
      const operation = asBoundedString(record['operation'])
      const projectId = record['projectId'] === undefined ? '' : (asBoundedString(record['projectId']) ?? '')
      const path = record['path'] === undefined ? '' : (asBoundedString(record['path']) ?? '')
      const name = record['name'] === undefined ? '' : (asBoundedString(record['name']) ?? '')
      const permissionsJson = record['permissionsJson'] === undefined ? '' : (asBoundedString(record['permissionsJson']) ?? '')
      if (
        operation === null
        || operation.length > 32
        || !['register', 'update', 'remove', 'start', 'pause', 'resume'].includes(operation)
        || projectId.length > 128
        || path.length > 4_096
        || name.length > 256
        || permissionsJson.length > 4_096
      ) {
        return failure('invalid-payload', 'Некорректная операция управления проектом Улья.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({
        hiveProjectLifecycle: {
          schemaVersion: 1,
          requestId: '',
          operation,
          projectId,
          path,
          name,
          permissionsJson
        }
      }))
    }

    case 'core.hiveProjectDetail': {
      const record = asRecord(payload)
      const projectId = asBoundedString(record['projectId'])
      if (projectId === null || projectId.trim().length === 0 || projectId.length > 128) {
        return failure('invalid-payload', 'Некорректный идентификатор проекта Улья.')
      }
      const includeAgents = record['includeAgents'] !== false
      const includeChat = record['includeChat'] !== false
      const chatLimit = record['chatLimit'] === undefined ? 50 : (asBoundedNumber(record['chatLimit'], 200) ?? 50)
      return accepted(client.send({
        hiveProjectDetail: {
          schemaVersion: 1,
          requestId: '',
          projectId,
          includeAgents,
          includeChat,
          chatLimit
        }
      }))
    }

    case 'core.listSkills': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const limit = value['limit'] === undefined ? 0 : asBoundedNumber(value['limit'], 128)
      if (workspacePath === null || limit === null) {
        return failure('invalid-payload', 'Некорректные параметры каталога skills.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ listSkills: { workspacePath, limit } }))
    }

    case 'core.loadSkill': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const skillId = asBoundedString(value['skillId'])
      const maxBytes = value['maxBytes'] === undefined ? 0 : asBoundedNumber(value['maxBytes'], 256 * 1024)
      if (workspacePath === null || skillId === null || !isSafeSkillId(skillId) || maxBytes === null) {
        return failure('invalid-payload', 'Некорректные параметры загрузки skill.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ loadSkill: { workspacePath, skillId, maxBytes } }))
    }

    case 'core.loadSkillReference': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const skillId = asBoundedString(value['skillId'])
      const reference = asBoundedString(value['reference'])
      const maxBytes = value['maxBytes'] === undefined ? 0 : asBoundedNumber(value['maxBytes'], 64 * 1024)
      if (workspacePath === null || skillId === null || !isSafeSkillId(skillId) || reference === null || !isSafeSkillReference(reference) || maxBytes === null) {
        return failure('invalid-payload', 'Некорректные параметры reference skill.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ loadSkillReference: { workspacePath, skillId, reference, maxBytes } }))
    }

    case 'core.stopTask': {
      const taskId = asBoundedString(asRecord(payload)['taskId'])
      if (taskId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор задачи.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ stopTask: { taskId } }))
    }

    case 'core.resolveApproval': {
      const value = asRecord(payload)
      const approvalId = asBoundedString(value['approvalId'])
      const granted = value['granted']
      const idempotencyKey = asOptionalBoundedString(value['idempotencyKey'])
      const rejectionReason = asOptionalBoundedString(value['rejectionReason'])
      const cancel = value['cancel']
      if (approvalId === null || typeof granted !== 'boolean' || (cancel !== undefined && typeof cancel !== 'boolean')) {
        return failure('invalid-payload', 'Некорректное решение по approval.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ resolveApproval: { approvalId, granted, idempotencyKey, rejectionReason, cancel: cancel ?? null } }))
    }

    case 'core.resolveRoutingDecision': {
      const value = asRecord(payload)
      const traceId = asBoundedString(value['traceId'])
      const approve = value['approve']
      if (traceId === null || typeof approve !== 'boolean') {
        return failure('invalid-payload', 'Некорректное решение по маршруту.')
      }
      log('info', 'shell.routing_decision_forwarded', { command })
      return accepted(client.send({ resolveRoutingDecision: { traceId, approve } }))
    }

    // План 01.5: read-only проекция состава контекста и Core-команды над
    // scratchpad. Renderer получает только bounded projection: ids, счётчики,
    // причины и hash, без сырого prompt, тела памяти и raw tool output.
    case 'core.getContextLedger': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const limit = asBoundedNumber(value['limit'], 100)
      if (taskId === null || limit === null) {
        return failure('invalid-payload', 'Некорректные параметры журнала контекста.')
      }
      return accepted(client.send({ getContextLedger: { taskId, limit } }))
    }

    case 'core.listTaskScratchpad': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const category = value['category'] === undefined ? '' : asBoundedString(value['category'])
      const status = value['status'] === undefined ? '' : asBoundedString(value['status'])
      const limit = asBoundedNumber(value['limit'], 100)
      if (taskId === null || category === null || status === null || limit === null) {
        return failure('invalid-payload', 'Некорректные параметры чтения заметок задачи.')
      }
      return accepted(client.send({ listTaskScratchpad: { taskId, category, status, limit } }))
    }

    case 'core.clearTaskScratchpad': {
      const taskId = asBoundedString(asRecord(payload)['taskId'])
      if (taskId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор задачи.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ clearTaskScratchpad: { taskId } }))
    }

    case 'core.summarizeContextNow': {
      const taskId = asBoundedString(asRecord(payload)['taskId'])
      if (taskId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор задачи.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ summarizeContextNow: { taskId } }))
    }

    case 'core.pinContextItem': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const itemId = asBoundedString(value['itemId'])
      const pinned = value['pinned']
      if (taskId === null || itemId === null || typeof pinned !== 'boolean') {
        return failure('invalid-payload', 'Некорректные параметры закрепления элемента.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ pinContextItem: { taskId, itemId, pinned } }))
    }

    case 'core.readContextArtifact': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const locator = asBoundedString(value['locator'])
      if (taskId === null || locator === null) {
        return failure('invalid-payload', 'Некорректные параметры чтения артефакта.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ readContextArtifact: { taskId, locator } }))
    }

    case 'core.indexWorkspace':
    case 'core.rebuildIndex': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const enableEmbeddings = value['enableEmbeddings'] ?? false
      if (workspacePath === null || typeof enableEmbeddings !== 'boolean') {
        return failure('invalid-payload', 'Некорректные параметры индекса workspace.')
      }
      log('info', 'shell.command_forwarded', { command })
      return command === 'core.rebuildIndex'
        ? accepted(client.send({ rebuildIndex: { workspacePath, enableEmbeddings } }))
        : accepted(client.send({ indexWorkspace: { workspacePath, enableEmbeddings } }))
    }

    case 'core.searchWorkspaceKnowledge': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const query = asBoundedString(value['query'])
      const pathFilter = value['pathFilter'] === undefined ? '' : asBoundedString(value['pathFilter'])
      const languageFilter = value['languageFilter'] === undefined ? '' : asBoundedString(value['languageFilter'])
      const hybrid = value['hybrid'] ?? false
      if (workspacePath === null || query === null || pathFilter === null || languageFilter === null || typeof hybrid !== 'boolean') {
        return failure('invalid-payload', 'Некорректные параметры поиска по workspace.')
      }
      return accepted(client.send({
        searchWorkspaceKnowledge: { workspacePath, query, pathFilter, languageFilter, hybrid },
      }))
    }

    case 'core.getIndexStatus': {
      const workspacePath = asBoundedString(asRecord(payload)['workspacePath'])
      if (workspacePath === null) {
        return failure('invalid-payload', 'Некорректный путь workspace.')
      }
      return accepted(client.send({ getIndexStatus: { workspacePath } }))
    }

    case 'core.cancelWorkspaceIndex': {
      const workspacePath = asBoundedString(asRecord(payload)['workspacePath'])
      if (workspacePath === null) {
        return failure('invalid-payload', 'Некорректный путь workspace.')
      }
      return accepted(client.send({ cancelWorkspaceIndex: { workspacePath } }))
    }

    case 'core.listWorkspace': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const relativePath = asRelativePath(value['relativePath'])
      const maxEntries = asBoundedNumber(value['maxEntries'], 200)
      if (workspacePath === null || relativePath === null || maxEntries === null) {
        return failure('invalid-payload', 'Некорректные параметры списка файлов.')
      }
      return accepted(client.send({ listWorkspace: { workspacePath, relativePath, maxEntries } }))
    }

    case 'core.readWorkspaceFile': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const relativePath = asRelativePath(value['relativePath'])
      const maxBytes = asBoundedNumber(value['maxBytes'], 512 * 1024)
      if (workspacePath === null || relativePath === null || maxBytes === null) {
        return failure('invalid-payload', 'Некорректные параметры чтения файла.')
      }
      return accepted(client.send({ readWorkspaceFile: { workspacePath, relativePath, maxBytes } }))
    }

    case 'core.gitStatus': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const maxBytes = asBoundedNumber(value['maxBytes'], 512 * 1024)
      if (workspacePath === null || maxBytes === null) {
        return failure('invalid-payload', 'Некорректные параметры Git status.')
      }
      return accepted(client.send({ gitStatus: { workspacePath, maxBytes } }))
    }

    case 'core.gitDiff': {
      const value = asRecord(payload)
      const workspacePath = asBoundedString(value['workspacePath'])
      const relativePath = value['relativePath'] === undefined ? '' : asRelativePath(value['relativePath'])
      const maxBytes = asBoundedNumber(value['maxBytes'], 512 * 1024)
      if (workspacePath === null || relativePath === null || maxBytes === null) {
        return failure('invalid-payload', 'Некорректные параметры Git diff.')
      }
      return accepted(client.send({ gitDiff: { workspacePath, relativePath, maxBytes } }))
    }

    case 'core.setPermissionMode': {
      const mode = asPermissionMode(asRecord(payload)['mode'])
      if (mode === null) return failure('invalid-payload', 'Некорректный режим разрешений.')
      const selected=workspaces.list().selected
      const binding=selected?workspaces.registeredProject(selected):undefined
      if(binding) return (async()=>{
        try {
          const value=await workspaces.withRegisteredMembership(binding.projectId,binding.version,binding.identityDigest,async path=>{
            const policy=workspaces.currentSourceWritePolicy(path)
            const owner=options.ownerEffects?.()
            if(owner&&!await owner.invalidateProject(binding.projectId,binding.version,binding.identityDigest,policy))return false
            if(!owner&&client.state.capabilities.includes('ordinary_chat_owner_write_policy_v1'))return false
            workspaces.setPermissionModeRegisteredWhileReserved(path,mode)
            return true
          })
          if(value!==true)return failure('protocol-error','Не удалось безопасно изменить режим доступа. Повторите после подключения ядра.')
          return accepted(client.send({permissionMode:{mode}}))
        } catch { return failure('protocol-error','Не удалось сохранить режим доступа. Повторите после завершения операции с проектом.') }
      })()
      try { workspaces.setPermissionMode(mode) }
      catch { return failure('protocol-error','Не удалось сохранить режим доступа. Повторите после завершения операции с проектом.') }
      return accepted(client.send({ permissionMode: { mode } }))
    }

    case 'core.runDoctor': {
      const value = asRecord(payload)
      const projectId = value['projectId'] === undefined ? '' : asBoundedString(value['projectId'])
      const detailLevel = value['detailLevel'] === undefined ? 0 : value['detailLevel']
      if (projectId === null || (detailLevel !== 0 && detailLevel !== 1)) {
        return failure('invalid-payload', 'Некорректные параметры диагностики.')
      }
      return accepted(client.send({ runDoctor: { projectId, detailLevel } }))
    }

    case 'core.createDiagnosticsSnapshot': {
      const value = asRecord(payload)
      const projectId = value['projectId'] === undefined || value['projectId'] === '' ? '' : asBoundedString(value['projectId'])
      const conversationId = value['conversationId'] === undefined || value['conversationId'] === '' ? '' : asBoundedString(value['conversationId'])
      const runId = value['runId'] === undefined || value['runId'] === '' ? '' : asBoundedString(value['runId'])
      const maxEventCount = value['maxEventCount'] === undefined ? 200 : value['maxEventCount']
      const maxLogBytes = value['maxLogBytes'] === undefined ? 64 * 1024 : value['maxLogBytes']
      if (projectId === null || conversationId === null || runId === null || typeof maxEventCount !== 'number' || typeof maxLogBytes !== 'number' || !Number.isInteger(maxEventCount) || !Number.isInteger(maxLogBytes) || maxEventCount < 0 || maxEventCount > 200 || maxLogBytes < 0 || maxLogBytes > 64 * 1024) {
        return failure('invalid-payload', 'Некорректные ограничения диагностического snapshot.')
      }
      return accepted(client.send({ createDiagnosticsSnapshot: { projectId, conversationId, runId, maxEventCount, maxLogBytes } }))
    }

    case 'core.exportDoctorLogs': {
      const destinationPath = asBoundedString(asRecord(payload)['destinationPath'])
      if (destinationPath === null) return failure('invalid-payload', 'Некорректный путь экспорта диагностики.')
      return accepted(client.send({ exportDoctorLogs: { destinationPath } }))
    }

    case 'core.createDatabaseBackup': {
      const value = asRecord(payload)
      const destinationPath = asBoundedString(value['destinationPath'])
      if (destinationPath === null) {
        return failure('invalid-payload', 'Некорректные параметры backup.')
      }
      if (destinationPath.length === 0) {
        const window = BrowserWindow.getFocusedWindow()
        const options: Electron.SaveDialogOptions = {
          defaultPath: 'evohime-backup.evohime',
          filters: [{ name: 'EvoHime backup', extensions: ['evohime'] }]
        }
        const save = window ? dialog.showSaveDialog(window, options) : dialog.showSaveDialog(options)
        return save.then((selected) => selected.canceled || !selected.filePath
          ? { ok: true, value: { accepted: false } }
          : accepted(client.send({ createDatabaseBackup: { destinationPath: selected.filePath } })))
      }
      return accepted(client.send({ createDatabaseBackup: { destinationPath } }))
    }

    case 'core.prepareDatabaseRestore': {
      const value = asRecord(payload)
      const backupPath = asBoundedString(value['backupPath'])
      if (backupPath === null) {
        return failure('invalid-payload', 'Некорректные параметры проверки backup.')
      }
      if (backupPath.length === 0) {
        const window = BrowserWindow.getFocusedWindow()
        const options: Electron.OpenDialogOptions = {
          properties: ['openFile'],
          filters: [{ name: 'EvoHime backup', extensions: ['evohime'] }]
        }
        const open = window ? dialog.showOpenDialog(window, options) : dialog.showOpenDialog(options)
        return open.then((selected) => selected.canceled || selected.filePaths.length === 0
          ? { ok: true, value: { accepted: false } }
          : accepted(client.send({ prepareDatabaseRestore: { backupPath: selected.filePaths[0] as string } })))
      }
      return accepted(client.send({ prepareDatabaseRestore: { backupPath } }))
    }

    case 'core.restoreDatabase': {
      const value = asRecord(payload)
      const backupPath = asBoundedString(value['backupPath'])
      const approvalId = asBoundedString(value['approvalId'])
      if (backupPath === null || approvalId === null) {
        return failure('invalid-payload', 'Некорректные параметры восстановления.')
      }
      return accepted(client.send({ restoreDatabase: { backupPath, approvalId } }))
    }

    case 'core.cancelDatabaseOperation': {
      const value = asRecord(payload)
      const operationId = asBoundedString(value['operationId'])
      if (operationId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор операции.')
      }
      return accepted(client.send({ cancelDatabaseOperation: { operationId } }))
    }

    case 'core.getModelConfig':
      return accepted(client.send({ modelConfig: {} }))

    case 'core.listModelCatalog': {
      const record = asRecord(payload)
      const mode = asModelCatalogMode(record['mode'])
      const profile = asOptionalBoundedString(record['profile'])
      const provider = record['provider'] === undefined ? undefined : asProviderKind(record['provider'])
      const profileId = record['profileId'] === undefined ? undefined : asProviderProfileId(record['profileId'])
      if (mode === null || profile === null || profile.length > 128 || provider === null || profileId === null) {
        return failure('invalid-payload', 'Некорректный режим каталога моделей.')
      }
      return accepted(client.send({
        modelCatalog: {
          mode,
          ...(profile.length > 0 ? { modelId: profile } : {}),
          ...(provider ? { provider } : {}),
          ...(profileId ? { profileId } : {})
        }
      }))
    }

    case 'core.selectModel': {
      const model = normalizeModel(asRecord(payload)['model'])
      if (model === null) {
        return failure('invalid-payload', 'Некорректный идентификатор модели.')
      }
      try {
        providers.saveSelectedModel(model)
      } catch (error) {
        // A read-only provider store must not block the in-memory selection.
        log('warn', 'shell.model_selection_persist_failed', { error })
      }
      return accepted(client.send({ selectModel: { model } }))
    }

    case 'core.getReceiptKeyStatus':
      return accepted(client.send({ getReceiptKeyStatus: {} }))

    case 'core.trustReceiptGenesis': {
      const value = asRecord(payload)
      const genesisKeyId = asBoundedString(value['genesisKeyId'])
      const approvalId = asBoundedString(value['approvalId']) ?? randomUUID()
      const source = value['source'] === undefined ? '' : asBoundedString(value['source'])
      if (genesisKeyId === null || approvalId === null || source === null) {
        return failure('invalid-payload', 'Некорректные параметры доверенного genesis.')
      }
      return accepted(client.send({ trustReceiptGenesis: { genesisKeyId, approvalId, source } }))
    }

    case 'core.rotateReceiptKey': {
      const value = asRecord(payload)
      const reason = value['reason'] === 'compromise' ? 'compromise' : value['reason'] === 'manual' ? 'manual' : null
      const approvalId = asBoundedString(value['approvalId']) ?? randomUUID()
      if (reason === null || approvalId === null) {
        return failure('invalid-payload', 'Некорректные параметры ротации ключа.')
      }
      return accepted(client.send({ rotateReceiptKey: { reason, approvalId } }))
    }

    case 'core.createNewReceiptGenesis': {
      const value = asRecord(payload)
      const approvalId = asBoundedString(value['approvalId']) ?? randomUUID()
      const source = value['source'] === undefined ? '' : asBoundedString(value['source'])
      if (approvalId === null || source === null) {
        return failure('invalid-payload', 'Некорректные параметры восстановления ключа.')
      }
      return accepted(client.send({ createNewReceiptGenesis: { approvalId, source } }))
    }

    case 'core.listReceipts': {
      const value = asRecord(payload)
      const taskId = asOptionalBoundedString(value['taskId'])
      const runId = asOptionalBoundedString(value['runId'])
      const actionId = asOptionalBoundedString(value['actionId'])
      const fromRfc3339 = asOptionalBoundedString(value['fromRfc3339'])
      const toRfc3339 = asOptionalBoundedString(value['toRfc3339'])
      const limit = asOptionalLimit(value['limit'], 500)
      if (taskId === null || runId === null || actionId === null || fromRfc3339 === null || toRfc3339 === null || limit === null) {
        return failure('invalid-payload', 'Некорректный фильтр списка receipts.')
      }
      return accepted(client.send({ listReceipts: { taskId, runId, actionId, fromRfc3339, toRfc3339, limit } }))
    }

    case 'core.verifyReceipts': {
      const value = asRecord(payload)
      const taskId = asOptionalBoundedString(value['taskId'])
      const runId = asOptionalBoundedString(value['runId'])
      const actionId = asOptionalBoundedString(value['actionId'])
      const fromRfc3339 = asOptionalBoundedString(value['fromRfc3339'])
      const toRfc3339 = asOptionalBoundedString(value['toRfc3339'])
      const trustKeyId = asOptionalBoundedString(value['trustKeyId'])
      const limit = asOptionalLimit(value['limit'], 2000)
      if (taskId === null || runId === null || actionId === null || fromRfc3339 === null || toRfc3339 === null || trustKeyId === null || limit === null) {
        return failure('invalid-payload', 'Некорректный фильтр проверки receipts.')
      }
      return accepted(client.send({ verifyReceipts: { taskId, runId, actionId, fromRfc3339, toRfc3339, limit, trustKeyId } }))
    }

    case 'core.exportReceipts': {
      const value = asRecord(payload)
      const destinationPath = asBoundedString(value['destinationPath'])
      const taskId = asOptionalBoundedString(value['taskId'])
      const runId = asOptionalBoundedString(value['runId'])
      const actionId = asOptionalBoundedString(value['actionId'])
      const fromRfc3339 = asOptionalBoundedString(value['fromRfc3339'])
      const toRfc3339 = asOptionalBoundedString(value['toRfc3339'])
      const limit = asOptionalLimit(value['limit'], 100_000)
      if (destinationPath === null || taskId === null || runId === null || actionId === null || fromRfc3339 === null || toRfc3339 === null || limit === null) {
        return failure('invalid-payload', 'Некорректные параметры экспорта receipts.')
      }
      return accepted(client.send({ exportReceipts: { destinationPath, taskId, runId, actionId, fromRfc3339, toRfc3339, limit, replace: false } }))
    }

    case 'core.listMemoryPending':
    case 'core.getMemoryConflicts': {
      const value = asRecord(payload)
      const scopeKind = asMemoryScopeKind(value['scopeKind'])
      const projectId = asBoundedString(value['projectId'])
      const secondaryId = asOptionalBoundedString(value['secondaryId'])
      const limit = asBoundedNumber(value['limit'], 100)
      const workspacePath = asOptionalBoundedString(value['workspacePath'])
      if (
        scopeKind === null ||
        projectId === null ||
        secondaryId === null ||
        limit === null ||
        workspacePath === null
      ) {
        return failure('invalid-payload', 'Некорректные параметры очереди памяти.')
      }
      const request = { scopeKind, projectId, secondaryId, limit, workspacePath }
      return accepted(
        client.send(
          command === 'core.listMemoryPending'
            ? { listMemoryPending: request }
            : { getMemoryConflicts: request }
        )
      )
    }

    case 'core.getMemory': {
      const id = asBoundedString(asRecord(payload)['id'])
      if (id === null) return failure('invalid-payload', 'Некорректный идентификатор памяти.')
      return accepted(client.send({ getMemory: { id } }))
    }

    case 'core.confirmMemory':
    case 'core.rejectMemory': {
      const value = asRecord(payload)
      const ids = asMemoryIds(value['ids'])
      const approvalId = asBoundedString(value['approvalId'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (ids === null || approvalId === null || idempotencyKey === null) {
        return failure('invalid-payload', 'Некорректное решение по памяти.')
      }
      log('info', 'shell.command_forwarded', { command })
      const request = { ids: [...ids], approvalId, idempotencyKey }
      return accepted(
        client.send(
          command === 'core.confirmMemory' ? { confirmMemory: request } : { rejectMemory: request }
        )
      )
    }

    case 'core.supersedeMemory': {
      const value = asRecord(payload)
      const oldId = asBoundedString(value['oldId'])
      const newId = asBoundedString(value['newId'])
      const reason = asSupersessionReason(value['reason'])
      const approvalId = asBoundedString(value['approvalId'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (oldId === null || newId === null || reason === null || approvalId === null || idempotencyKey === null) {
        return failure('invalid-payload', 'Некорректное разрешение конфликта памяти.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(client.send({ supersedeMemory: { oldId, newId, reason, approvalId, idempotencyKey } }))
    }

    case 'core.reviseMemoryCandidate': {
      const value = asRecord(payload)
      const id = asBoundedString(value['id'])
      // An empty statement is allowed: a session-only note keeps the text Core
      // already holds instead of asking the user to retype it.
      const statement = asOptionalBoundedString(value['statement'])
      const sessionOnly = value['sessionOnly']
      const sessionId = asOptionalBoundedString(value['sessionId'])
      const approvalId = asBoundedString(value['approvalId'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (
        id === null ||
        statement === null ||
        typeof sessionOnly !== 'boolean' ||
        sessionId === null ||
        approvalId === null ||
        idempotencyKey === null
      ) {
        return failure('invalid-payload', 'Некорректная правка кандидата в память.')
      }
      log('info', 'shell.command_forwarded', { command })
      return accepted(
        client.send({
          reviseMemoryCandidate: { id, statement, sessionOnly, sessionId, approvalId, idempotencyKey }
        })
      )
    }

    case 'identity.get':
      return resolveIdentity().then((value) => ({ ok: true, value }))

    case 'repository.get': {
      const workspacePath = asBoundedString(asRecord(payload)['workspacePath'])
      if (workspacePath === null) return failure('invalid-payload', 'Некорректный путь проекта.')
      return resolveRepository(workspacePath).then((value) => ({ ok: true, value }))
    }

    case 'chat.list': {
      const value = asRecord(payload)
      const workspacePath = asOptionalWorkspacePath(value['workspacePath'])
      if (workspacePath === undefined) return failure('invalid-payload', 'Некорректный путь проекта.')
      const includeArchived = value['includeArchived'] === true
      return chatOperation(chats.list(workspacePath, includeArchived), log, (result) => ({ ok: true, value: result }))
    }

    case 'chat.listAll': {
      const includeArchived = asRecord(payload)['includeArchived'] === true
      return chatOperation(chats.listAll(includeArchived), log, (result) => ({ ok: true, value: result }))
    }

    case 'chat.create': {
      const workspacePath = asOptionalWorkspacePath(asRecord(payload)['workspacePath'])
      if (workspacePath === undefined) return failure('invalid-payload', 'Некорректный путь проекта.')
      return chatOperation(chats.create(workspacePath), log, (chat) =>
        chat === null ? failure('invalid-payload', 'Некорректный путь проекта.') : { ok: true, value: chat }
      )
    }

    case 'chat.open': {
      const chatId = asBoundedString(asRecord(payload)['chatId'])
      if (chatId === null) return failure('invalid-payload', 'Некорректный идентификатор чата.')
      return chatOperation(chats.open(chatId), log, (value) => ({ ok: true, value }))
    }

    case 'chat.appendPrompt': {
      const value = asRecord(payload)
      const chatId = asBoundedString(value['chatId'])
      const taskId = asBoundedString(value['taskId'])
      const clientMessageId = value['clientMessageId'] === undefined ? taskId : asGoalToken(value['clientMessageId'])
      const prompt = asBoundedString(value['prompt'])
      if (chatId === null || taskId === null || clientMessageId === null || prompt === null) {
        return failure('invalid-payload', 'Некорректное сообщение чата.')
      }
      return chatOperation(chats.appendPrompt(chatId, taskId, prompt, clientMessageId), log, (value) => ({ ok: true, value }))
    }

    case 'chat.rename': {
      const value = asRecord(payload)
      const chatId = asBoundedString(value['chatId'])
      const title = asBoundedString(value['title'])
      if (chatId === null || title === null || title.trim().length === 0) {
        return failure('invalid-payload', 'Укажи непустое название чата.')
      }
      return chatOperation(chats.renameChat(chatId, title), log, (chat) =>
        ({ ok: true, value: chat })
      )
    }

    case 'chat.archive': {
      const value = asRecord(payload)
      const chatId = asBoundedString(value['chatId'])
      if (chatId === null) return failure('invalid-payload', 'Некорректный идентификатор чата.')
      const archived = value['archived'] !== false
      return chatOperation(
        chats.setArchived(chatId, archived).then((chat) => (chat ? chats.list(chat.workspacePath) : [])),
        log,
        (result) => ({ ok: true, value: result })
      )
    }

    case 'chat.remove': {
      const value = asRecord(payload)
      const chatId = asBoundedString(value['chatId'])
      if (chatId === null) return failure('invalid-payload', 'Некорректный идентификатор чата.')
      return chatOperation(
        chats.open(chatId).then((chat) => chats.remove(chatId).then(() => chat ? chats.list(chat.workspacePath) : [])),
        log,
        (result) => ({ ok: true, value: result })
      )
    }

    case 'chat.getWorkbenchPresentation': {
      const chatId = asBoundedString(asRecord(payload)['chatId'])
      if (chatId === null) return failure('invalid-payload', 'Некорректный идентификатор чата.')
      return chatOperation(chats.getWorkbenchPresentation(chatId), log, (value) => ({ ok: true, value }))
    }

    case 'chat.saveWorkbenchPresentation': {
      const value = asRecord(payload)
      const chatId = asBoundedString(value['chatId'])
      const presentation = asRecord(value['presentation'])
      const activeTab = asBoundedString(presentation['activeTab'])
      const splitRatio = typeof presentation['splitRatio'] === 'number' ? presentation['splitRatio'] : Number.NaN
      if (chatId === null || activeTab === null || !Number.isFinite(splitRatio)) return failure('invalid-payload', 'Некорректное состояние Workbench.')
      return chatOperation(
        chats.saveWorkbenchPresentation(chatId, { activeTab, splitRatio, collapsed: presentation['collapsed'] === true }),
        log,
        (value) => ({ ok: true, value })
      )
    }

    case 'chat.saveSessionSettings': {
      const value = asRecord(payload)
      const chatId = asBoundedString(value['chatId'])
      const sessionRecord = asRecord(value['session'])
      const provider = sessionRecord['provider'] === 'codex_cli' ? 'codex_cli' : sessionRecord['provider'] === undefined ? undefined : asProviderKind(sessionRecord['provider'])
      const profileId = sessionRecord['profileId'] === undefined ? undefined : asProviderProfileId(sessionRecord['profileId'])
      const model = sessionRecord['model'] === undefined ? undefined : normalizeModel(sessionRecord['model'])
      const permissionMode =
        sessionRecord['permissionMode'] === undefined
          ? undefined
          : sessionRecord['permissionMode'] === 'read_only' ||
              sessionRecord['permissionMode'] === 'ask' ||
              sessionRecord['permissionMode'] === 'full'
            ? sessionRecord['permissionMode']
            : null
      const isolationMode =
        sessionRecord['isolationMode'] === undefined
          ? undefined
          : sessionRecord['isolationMode'] === 'shared_workspace' ||
              sessionRecord['isolationMode'] === 'isolated_worktree'
            ? sessionRecord['isolationMode']
            : null
      const reasoningEffort =
        sessionRecord['reasoningEffort'] === undefined
          ? undefined
          : sessionRecord['reasoningEffort'] === 'auto' ||
              sessionRecord['reasoningEffort'] === 'off' ||
              sessionRecord['reasoningEffort'] === 'low' ||
              sessionRecord['reasoningEffort'] === 'medium' ||
              sessionRecord['reasoningEffort'] === 'high' || sessionRecord['reasoningEffort'] === 'xhigh' || sessionRecord['reasoningEffort'] === 'max'
            ? sessionRecord['reasoningEffort']
            : null
      if (
        chatId === null ||
        provider === null ||
        profileId === null ||
        model === null ||
        permissionMode === null ||
        isolationMode === null ||
        reasoningEffort === null
      ) {
        return failure('invalid-payload', 'Некорректные настройки сессии чата.')
      }
      if (ownerOrdinaryChatIds(chatId).length > 0) {
        return failure('invalid-payload', 'Настройки owner-чата нельзя изменить через renderer.')
      }
      return chatOperation(
        chats.saveSessionSettings(chatId, {
          ...(provider ? { provider } : {}),
          ...(profileId ? { profileId } : {}),
          ...(model && model.length > 0 ? { model } : {}),
          ...(permissionMode ? { permissionMode } : {}),
          ...(isolationMode ? { isolationMode } : {}),
          ...(reasoningEffort ? { reasoningEffort } : {})
        }),
        log,
        (saved) => ({ ok: true, value: saved })
      )
    }

    case 'review.pickPlan':
      return pickReviewPlan(asRecord(payload)['directory'], workspaces.list().selected)

    case 'review.start': {
      const value = asRecord(payload)
      const reviewId = asBoundedString(value['reviewId'])
      const fileName = asBoundedString(value['fileName'])
      const fileNames = asReviewFileNames(value['fileNames'])
      const sourceMarkdown = asReviewMarkdown(value['sourceMarkdown'])
      const reviewerModels = asReviewModels(value['reviewerModels'])
      const synthesisModel = asBoundedString(value['synthesisModel'])
      // Путей может не быть вовсе: план могли перетащить из источника без
      // файловой системы. Тогда ядро читает только сам план.
      const sourcePaths = asReviewSourcePaths(value['sourcePaths'])
      if (reviewId === null || fileName === null || fileNames === null || sourceMarkdown === null || reviewerModels === null || synthesisModel === null || sourcePaths === null) {
        return failure('invalid-payload', 'Некорректные параметры ревью плана.')
      }
      return accepted(client.send({
        startPlanReview: { reviewId, fileName, fileNames: [...fileNames], sourceMarkdown, reviewerModels: [...reviewerModels], synthesisModel, sourcePaths: [...sourcePaths] }
      }))
    }

    case 'review.stop': {
      const reviewId = asBoundedString(asRecord(payload)['reviewId'])
      if (reviewId === null) return failure('invalid-payload', 'Некорректный идентификатор ревью.')
      return accepted(client.send({ stopPlanReview: { reviewId } }))
    }

    case 'review.list': {
      const limit = asBoundedNumber(asRecord(payload)['limit'], 50)
      if (limit === null) return failure('invalid-payload', 'Некорректный лимит истории ревью.')
      return accepted(client.send({ listPlanReviews: { limit } }))
    }

    case 'review.get': {
      const reviewId = asBoundedString(asRecord(payload)['reviewId'])
      if (reviewId === null) return failure('invalid-payload', 'Некорректный идентификатор ревью.')
      return accepted(client.send({ getPlanReview: { reviewId } }))
    }

    case 'review.clearHistory':
      return accepted(client.send({ clearPlanReviewHistory: {} }))

    case 'review.export': {
      const value = asRecord(payload)
      const reviewId = asBoundedString(value['reviewId'])
      const destinationPath = asReviewDestinationPath(value['destinationPath'])
      const includeReviewers = value['includeReviewers'] === undefined ? false : value['includeReviewers']
      if (reviewId === null || destinationPath === null || typeof includeReviewers !== 'boolean') {
        return failure('invalid-payload', 'Некорректные параметры экспорта ревью.')
      }
      if (destinationPath.length === 0) {
        const window = BrowserWindow.getFocusedWindow()
        const saveOptions: Electron.SaveDialogOptions = {
          defaultPath: 'review-final.md',
          filters: [{ name: 'Markdown', extensions: ['md'] }]
        }
        const save = window ? dialog.showSaveDialog(window, saveOptions) : dialog.showSaveDialog(saveOptions)
        return save.then((selected) => selected.canceled || !selected.filePath
          ? { ok: true, value: { cancelled: true } }
          : accepted(client.send({ exportPlanReview: { reviewId, destinationPath: selected.filePath, includeReviewers } })))
      }
      return accepted(client.send({ exportPlanReview: { reviewId, destinationPath, includeReviewers } }))
    }

    case 'review.revise': {
      const value = asRecord(payload)
      const revisionId = asBoundedString(value['revisionId'])
      const reviewId = asBoundedString(value['reviewId'])
      const fileName = asBoundedString(value['fileName'])
      const sourceMarkdown = asReviewMarkdown(value['sourceMarkdown'])
      const model = asBoundedString(value['model'])
      // Путь может быть пустым — план мог прийти перетаскиванием из источника
      // без файловой системы. Тогда ядро правит без соседних планов.
      const sourcePath = asOptionalBoundedString(value['sourcePath'])
      if (revisionId === null || reviewId === null || fileName === null || sourceMarkdown === null || model === null || sourcePath === null) {
        return failure('invalid-payload', 'Некорректные параметры правки плана.')
      }
      return accepted(client.send({ revisePlan: { revisionId, reviewId, fileName, sourceMarkdown, model, sourcePath } }))
    }

    case 'review.stopRevision': {
      const revisionId = asBoundedString(asRecord(payload)['revisionId'])
      if (revisionId === null) return failure('invalid-payload', 'Некорректный идентификатор правки.')
      return accepted(client.send({ stopRevision: { revisionId } }))
    }

    case 'review.saveRevision': {
      const value = asRecord(payload)
      const revisionId = asBoundedString(value['revisionId'])
      const destinationPath = asReviewDestinationPath(value['destinationPath'])
      const fileName = value['fileName'] === undefined ? '' : asBoundedString(value['fileName'])
      if (revisionId === null || destinationPath === null || fileName === null) {
        return failure('invalid-payload', 'Некорректные параметры сохранения плана.')
      }
      if (destinationPath.length === 0) {
        const window = BrowserWindow.getFocusedWindow()
        const saveOptions: Electron.SaveDialogOptions = {
          defaultPath: fileName.length > 0 ? fileName : 'plan-revised.md',
          filters: [{ name: 'Markdown', extensions: ['md'] }]
        }
        const save = window ? dialog.showSaveDialog(window, saveOptions) : dialog.showSaveDialog(saveOptions)
        return save.then((selected) => selected.canceled || !selected.filePath
          ? { ok: true, value: { cancelled: true } }
          : accepted(client.send({ saveRevisedPlan: { revisionId, destinationPath: selected.filePath } })))
      }
      return accepted(client.send({ saveRevisedPlan: { revisionId, destinationPath } }))
    }

    case 'provider.get':
      return { ok: true, value: providers.summary() }

    case 'provider.save': {
      const value = asRecord(payload)
      const provider = asProviderKind(value['provider'])
      const apiKey = normalizeApiKey(value['apiKey'])
      const model = normalizeModel(value['model'])
      const baseUrl = normalizeBaseUrl(value['baseUrl'])
      const tier = asModelTier(value['tier'])
      const profileIdValue = value['profileId']
      const profileId = profileIdValue === undefined ? undefined : asProviderProfileId(profileIdValue)
      const currentSummary = providers.summary()
      // An unsaved vendor profile has no stored settings yet, and it only gets
      // stored by this very save. Resolve it to its defaults so the first key
      // of a vendor is not rejected as an unknown profile.
      const currentProfile = provider === null
        ? undefined
        : provider === 'openai_compatible' && profileId
          ? currentSummary.compatibleProfiles?.[profileId]
            ?? (currentSummary.profiles.openai_compatible.profileId === profileId
              ? currentSummary.profiles.openai_compatible
              : defaultCompatibleProfileSummary(profileId))
          : currentSummary.profiles[provider]
      const freeAccessProbePolicy = value['freeAccessProbePolicy'] === undefined
        ? currentProfile?.freeAccessProbePolicy ?? 'disabled'
        : asFreeAccessProbePolicy(value['freeAccessProbePolicy'])
      const freeAccessRoutingMode = value['freeAccessRoutingMode'] === undefined
        ? currentSummary.freeAccessRoutingMode ?? 'any'
        : asFreeAccessRoutingMode(value['freeAccessRoutingMode'])
      const acknowledgeProbePossibleCost = value['acknowledgeProbePossibleCost'] === true
      const allowPaidFallback = value['allowPaidFallback'] === undefined
        ? currentSummary.allowPaidFallback === true
        : value['allowPaidFallback'] === true
      const requestPacing = value['requestPacing'] === undefined
        ? currentProfile?.requestPacing ?? (provider ? defaultRequestPacing(provider) : null)
        : normalizeRequestPacing(value['requestPacing'])
      const modelRateLimits = value['modelRateLimits'] === undefined
        ? currentProfile?.modelRateLimits ?? {}
        : normalizeModelRateLimits(value['modelRateLimits'])
      const removedModelLimitCards = value['removedModelLimitCards'] === undefined
        ? undefined
        : normalizeRemovedModelLimitCards(value['removedModelLimitCards'])
      const accountIdValue = value['accountId']
      const accountId = accountIdValue === undefined
        ? undefined
        : normalizeCloudflareAccountId(accountIdValue)
      if (
        provider === null ||
        apiKey === null ||
        model === null ||
        baseUrl === null ||
        tier === null ||
        freeAccessProbePolicy === null ||
        freeAccessRoutingMode === null ||
        requestPacing === null ||
        modelRateLimits === null ||
        removedModelLimitCards === null ||
        (value['acknowledgeProbePossibleCost'] !== undefined && typeof value['acknowledgeProbePossibleCost'] !== 'boolean') ||
        (value['allowPaidFallback'] !== undefined && typeof value['allowPaidFallback'] !== 'boolean') ||
        (profileIdValue !== undefined && profileId === null) ||
        (accountIdValue !== undefined && accountId === null)
      ) {
        return failure('invalid-payload', 'Проверь ключ, модель и профиль провайдера.')
      }
      if (!currentProfile) return failure('invalid-payload', 'Профиль провайдера недоступен.')
      const automaticProbe = freeAccessProbePolicy === 'on_first_use' || freeAccessProbePolicy === 'periodic_bounded'
      if (automaticProbe && (provider !== 'openai_compatible' || (profileId !== 'openrouter' && profileId !== 'rout'))) {
        return failure('invalid-payload', 'Автоматическая проверка доступна только для профилей OpenRouter и RouteMy.')
      }
      if (automaticProbe && (freeAccessProbePolicy !== currentProfile.freeAccessProbePolicy || apiKey.length > 0 ||
        profileId !== currentProfile.profileId || baseUrl !== currentProfile.baseUrl || accountId !== currentProfile.accountId) &&
        !acknowledgeProbePossibleCost) {
        return failure('invalid-payload', profileId === 'rout'
          ? 'Подтверди автоматическую проверку каталога RouteMy для этого профиля и ключа.'
          : 'Для автоматической проверки подтверди возможный расход кредитов или денег.')
      }
      const summary = providers.save({
        provider,
        apiKey,
        model,
        baseUrl,
        tier,
        freeAccessProbePolicy,
        acknowledgeProbePossibleCost,
        freeAccessRoutingMode,
        allowPaidFallback,
        requestPacing,
        modelRateLimits,
        ...(removedModelLimitCards !== undefined ? { removedModelLimitCards } : {}),
        ...(profileId ? { profileId } : {}),
        ...(accountId ? { accountId } : {})
      })
      if (summary === null) {
        log('error', 'shell.provider_encryption_unavailable', {})
        return failure('protocol-error', 'Windows не даёт зашифровать ключ — он не сохранён.')
      }
      // Never log the value, only that a write happened.
      log('info', 'shell.provider_saved', { provider, configured: summary.configured })
      const envPayload = typeof providers.environment === 'function' ? providers.environment() : {}
      const liveUpdate = client.send({
        updateProviderConfig: {
          schemaVersion: 1,
          requestId: randomUUID(),
          envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
        }
      })
      const appliedLive = liveUpdate === 'queued'
      log('info', 'shell.provider_live_update', { appliedLive, status: liveUpdate })
      return { ok: true, value: { summary, restarted: false, appliedLive } }
    }

    case 'provider.select': {
      const value = asRecord(payload)
      const provider = asProviderKind(value['provider'])
      const profileId = value['profileId'] === undefined ? undefined : asProviderProfileId(value['profileId'])
      if (value['profileId'] !== undefined && profileId === null) return failure('invalid-payload', 'Некорректный профиль провайдера.')
      if (provider === null) return failure('invalid-payload', 'Некорректный провайдер.')
      if (profileId !== undefined && provider !== 'openai_compatible') return failure('invalid-payload', 'Профиль допустим только для OpenAI-compatible провайдера.')
      const currentSummary = providers.summary()
      const profile = provider === 'openai_compatible' && profileId
        ? currentSummary.compatibleProfiles?.[profileId]
          ?? (currentSummary.profiles.openai_compatible.profileId === profileId ? currentSummary.profiles.openai_compatible : undefined)
        : currentSummary.profiles[provider]
      if (!profile?.configured) return failure('invalid-payload', 'Сначала настрой ключ выбранного провайдера.')
      const selectedSummary = providers.select(provider, profileId ?? undefined)
      log('info', 'shell.provider_selected', { provider, ...(profileId ? { profileId } : {}) })
      const envPayload = typeof providers.environment === 'function' ? providers.environment() : {}
      const liveUpdate = client.send({
        updateProviderConfig: {
          schemaVersion: 1,
          requestId: randomUUID(),
          envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
        }
      })
      return { ok: true, value: { summary: selectedSummary, restarted: false, appliedLive: liveUpdate === 'queued' } }
    }

    case 'provider.clearKey': {
      const value = asRecord(payload)
      const requestedProvider = asProviderKind(value['provider'])
      const profileId = value['profileId'] === undefined ? undefined : asProviderProfileId(value['profileId'])
      if (value['profileId'] !== undefined && profileId === null) return failure('invalid-payload', 'Некорректный профиль провайдера.')
      if (value['provider'] !== undefined && requestedProvider === null) return failure('invalid-payload', 'Некорректный провайдер.')
      if (profileId !== undefined && requestedProvider !== 'openai_compatible') return failure('invalid-payload', 'Профиль допустим только для OpenAI-compatible провайдера.')
      const summary = providers.clearKey(requestedProvider ?? undefined, profileId ?? undefined)
      log('info', 'shell.provider_key_cleared', {})
      const envPayload = typeof providers.environment === 'function' ? providers.environment() : {}
      const liveUpdate = client.send({
        updateProviderConfig: {
          schemaVersion: 1,
          requestId: randomUUID(),
          envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
        }
      })
      return { ok: true, value: { summary, restarted: false, appliedLive: liveUpdate === 'queued' } }
    }

    case 'provider.credentials.save':
    case 'provider.credentials.select':
    case 'provider.credentials.remove': {
      const value = asRecord(payload)
      const provider = asProviderKind(value['provider'])
      const profileId = value['profileId'] === undefined ? undefined : asProviderProfileId(value['profileId'])
      const expectedRevision = asNonNegativeInteger(value['expectedRevision'])
      const keyId = value['keyId'] === undefined ? undefined : asBoundedString(value['keyId'])
      if (!provider || provider === 'ollama' || profileId === null
        || (provider === 'openai_compatible' ? profileId === undefined : profileId !== undefined)
        || expectedRevision === null
        || (value['keyId'] !== undefined && (!keyId || keyId.length > 64))
        || (command !== 'provider.credentials.save' && !keyId)) {
        return failure('invalid-payload', 'Проверь профиль, ключ и актуальность списка.')
      }
      const before = providers.environment()
      let summary: ProviderSummary | null
      if (command === 'provider.credentials.save') {
        const name = normalizeLiteRouterKeyName(value['name'])
        const apiKey = normalizeApiKey(value['apiKey'])
        if (name === null || apiKey === null || (keyId === undefined && (!name || !apiKey))) {
          return failure('invalid-payload', 'Укажи название и ключ.')
        }
        summary = providers.saveCredential(provider, profileId, expectedRevision, name, apiKey, keyId ?? undefined)
      } else if (command === 'provider.credentials.select') {
        summary = providers.selectCredential(provider, profileId, expectedRevision, keyId!)
      } else {
        summary = providers.removeCredential(provider, profileId, expectedRevision, keyId!)
      }
      if (!summary) return failure('invalid-payload', 'Ключ или профиль изменился. Обнови список и повтори действие.')
      const after = providers.environment()
      // A rename or an unselected key addition must not rebuild the running
      // gateway or interrupt a bound task. Never log either environment.
      if (JSON.stringify(before) === JSON.stringify(after)) return { ok: true, value: { summary, restarted: false } }
      const saved = summary
      const requestId = randomUUID()
      // Only a correlated Core response proves application. A disconnected
      // or older Core is explicitly unconfirmed, never silently retried.
      return new Promise(resolve => {
        const finish = (appliedLive: boolean): void => {
          clearTimeout(timer)
          client.removeListener('core-event', receive)
          resolve({ ok: true, value: { summary: saved, restarted: false, appliedLive } })
        }
        const receive = (event: CoreEvent): void => {
          if (event.eventType !== 'provider.config.updated' || event.sequenceId !== 0 || event.payload.length > 16_384) return
          try {
            const reply = asRecord(JSON.parse(event.payload))
            if (reply['request_id'] === requestId && typeof reply['applied'] === 'boolean') finish(reply['applied'])
          } catch { /* malformed or unmatched response does not prove application */ }
        }
        const timer = setTimeout(() => finish(false), 10_000)
        client.on('core-event', receive)
        if (!client.sendConnectedOnly({
          requestId,
          updateProviderConfig: {
            schemaVersion: 1,
            requestId,
            envJson: Buffer.from(JSON.stringify(after), 'utf8')
          }
        })) finish(false)
      })
    }

    case 'provider.saveLiteRouterKey': {
      const value = asRecord(payload)
      const keyIdValue = value['keyId']
      const keyId = keyIdValue === undefined ? undefined : asBoundedString(keyIdValue)
      const name = normalizeLiteRouterKeyName(value['name'])
      const apiKey = normalizeApiKey(value['apiKey'])
      if (name === null || apiKey === null || (keyIdValue !== undefined && (keyId === null || keyId === undefined || keyId.length > 64))) {
        return failure('invalid-payload', 'Проверь название и ключ LiteRouter.')
      }
      const targetKeyId = keyId ?? undefined
      if (targetKeyId === undefined && (name.length === 0 || apiKey.length === 0)) {
        return failure('invalid-payload', 'Укажи название и API-ключ LiteRouter.')
      }
      const summary = providers.saveLiteRouterKey(name, apiKey, targetKeyId)
      if (summary === null) {
        log('error', 'shell.provider_literouter_key_save_failed', {})
        return failure('protocol-error', 'Не удалось сохранить ключ LiteRouter.')
      }
      log('info', 'shell.provider_literouter_key_saved', { configured: summary.configured })
      const envPayload = typeof providers.environment === 'function' ? providers.environment() : {}
      const liveUpdate = client.send({
        updateProviderConfig: {
          schemaVersion: 1,
          requestId: randomUUID(),
          envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
        }
      })
      return { ok: true, value: { summary, restarted: false, appliedLive: liveUpdate === 'queued' } }
    }

    case 'provider.selectLiteRouterKey': {
      const keyId = asBoundedString(asRecord(payload)['keyId'])
      if (keyId === null || keyId.length > 64) return failure('invalid-payload', 'Некорректный ключ LiteRouter.')
      const summary = providers.selectLiteRouterKey(keyId)
      if (summary === null) return failure('invalid-payload', 'Ключ LiteRouter не найден.')
      const envPayload = typeof providers.environment === 'function' ? providers.environment() : {}
      const liveUpdate = client.send({
        updateProviderConfig: {
          schemaVersion: 1,
          requestId: randomUUID(),
          envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
        }
      })
      return { ok: true, value: { summary, restarted: false, appliedLive: liveUpdate === 'queued' } }
    }

    case 'provider.removeLiteRouterKey': {
      const keyId = asBoundedString(asRecord(payload)['keyId'])
      if (keyId === null || keyId.length > 64) return failure('invalid-payload', 'Некорректный ключ LiteRouter.')
      const summary = providers.removeLiteRouterKey(keyId)
      if (summary === null) return failure('invalid-payload', 'Ключ LiteRouter не найден.')
      const envPayload = typeof providers.environment === 'function' ? providers.environment() : {}
      const liveUpdate = client.send({
        updateProviderConfig: {
          schemaVersion: 1,
          requestId: randomUUID(),
          envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
        }
      })
      return { ok: true, value: { summary, restarted: false, appliedLive: liveUpdate === 'queued' } }
    }

    case 'provider.verifyFreeAccess': {
      const value = asRecord(payload)
      const modelId = normalizeModel(value['modelId'])
      if (modelId === null || modelId.length === 0 || value['confirmPossibleCost'] !== true) {
        return failure('invalid-payload', 'Подтверди возможный расход и выбери модель для проверки.')
      }
      const active = providers.summary()
      if (active.provider !== 'openai_compatible' || active.profileId !== 'openrouter' || !active.configured) {
        return failure('invalid-payload', 'Сначала сохрани и выбери профиль OpenRouter.')
      }
      return accepted(client.send({
        modelCatalog: {
          mode: 'verify_free_access',
          modelId,
          confirmPossibleCost: true
        }
      }))
    }

    // Different command and Core mode: catalog-only consent must never be
    // interpreted as authorization for OpenRouter synthetic inference, even
    // if the active provider changes between renderer confirmation and Core.
    case 'provider.verifyCatalogFreeAccess': {
      const value = asRecord(payload)
      const modelId = normalizeModel(value['modelId'])
      const active = providers.summary()
      if (modelId === null || modelId.length === 0 || value['confirmCatalogCheck'] !== true ||
        active.provider !== 'openai_compatible' || active.profileId !== 'rout' || !active.configured) {
        return failure('invalid-payload', 'Сначала сохрани и выбери профиль RouteMy, затем подтверди проверку каталога.')
      }
      return accepted(client.send({
        modelCatalog: {
          mode: 'verify_free_access_catalog_only',
          modelId,
          provider: 'openai_compatible',
          profileId: 'rout',
          confirmPossibleCost: true
        }
      }))
    }

    case 'codex.getStatus':
      return codex.getStatus().then((value) => ({ ok: true, value }))

    case 'codex.refresh':
      return codex.refresh().then((value) => ({ ok: true, value }))

    case 'codex.install':
      return codex.install().then((value) => ({ ok: true, value }))

    case 'codex.login':
      return codex.login().then((value) => ({ ok: true, value }))

    case 'codex.selectModel': {
      const model = asBoundedString(asRecord(payload)['model'])
      if (model === null) return failure('invalid-payload', 'Некорректная модель Codex.')
      return codex.selectModel(model)
        .then((value) => ({ ok: true, value }))
        .catch(() => failure('invalid-payload', 'Эта модель Codex недоступна.'))
    }

    case 'repair.getStatus':
      return { ok: true, value: repair.status }

    case 'repair.archive':
      return { ok: true, value: repair.archive() }

    case 'repair.start': {
      // Repair always creates its own isolated checkout. An empty value is
      // intentional: the selected workspace must neither affect nor receive
      // repair changes.
      const value = asRecord(payload)
      const workspacePath = asOptionalBoundedString(value['workspacePath'])
      const providerValue = value['provider']
      const provider = providerValue === 'codex_cli' ? providerValue : null
      const model = normalizeModel(value['model'])
      if (workspacePath === null || provider === null || model === null || model.length === 0) {
        return failure('invalid-payload', providerValue === 'codex_cli'
          ? 'Для repair-run выбери модель Codex CLI.'
          : 'Самоисправление доступно только через Codex CLI.')
      }
      return repair.start(workspacePath, { provider, model }).then((result) => ({ ok: true, value: result }))
    }

    case 'repair.cancel':
      return { ok: true, value: repair.cancel() }

    case 'repair.commit':
      return { ok: true, value: repair.commit() }

    case 'repair.push':
      return { ok: true, value: repair.push() }

    case 'repair.refreshCI':
      return repair.refreshCi().then((value) => ({ ok: true, value }))

    case 'core.createProject': {
      const value = asRecord(payload)
      const projectId = asBoundedString(value['projectId'])
      const title = asBoundedString(value['title'])
      const workspacePath = asBoundedString(value['workspacePath'])
      const sourceRef = value['sourceRef'] === undefined ? '' : asBoundedString(value['sourceRef'])
      if (projectId === null || projectId.startsWith('shell-project-') || title === null || workspacePath === null || sourceRef === null) {
        return failure('invalid-payload', 'Некорректные параметры проекта.')
      }
      return accepted(client.send({ createProject: { projectId, title, workspacePath, sourceRef } }))
    }

    case 'core.prepareBuild': {
      const value = asRecord(payload)
      const projectId = asBoundedString(value['projectId'])
      const proposalJson = asBoundedPayload(value['proposalJson'], 256 * 1024)
      if (projectId === null || proposalJson === null) {
        return failure('invalid-payload', 'Некорректное Build-предложение.')
      }
      return accepted(client.send({ prepareBuild: { projectId, proposalJson: Buffer.from(proposalJson, 'utf8') } }))
    }

    case 'core.applyApprovedBuild': {
      const value = asRecord(payload)
      const projectId = asBoundedString(value['projectId'])
      const runId = asBoundedString(value['runId'])
      const taskId = asBoundedString(value['taskId'])
      const approvedBuildJson = asBoundedPayload(value['approvedBuildJson'], 256 * 1024)
      if (projectId === null || runId === null || taskId === null || approvedBuildJson === null) {
        return failure('invalid-payload', 'Некорректные параметры применения Build.')
      }
      return accepted(client.send({ applyApprovedBuild: { projectId, runId, taskId, approvedBuildJson: Buffer.from(approvedBuildJson, 'utf8') } }))
    }

    case 'core.terminalExecute': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const workspacePath = asBoundedString(value['workspacePath'])
      const program = asBoundedString(value['program'])
      const args = asArguments(value['args'])
      const cwd = asOptionalBoundedString(value['cwd'])
      const approvalId = asOptionalBoundedString(value['approvalId'])
      const timeoutMs = value['timeoutMs'] === undefined ? 30_000 : asBoundedNumber(value['timeoutMs'], 30_000)
      if (taskId === null || workspacePath === null || program === null || args === null || cwd === null || approvalId === null || timeoutMs === null) {
        return failure('invalid-payload', 'Некорректные параметры Terminal.')
      }
      return accepted(client.send({ terminalExecute: { taskId, workspacePath, program, args, cwd, timeoutMs, approvalId } }))
    }

    case 'update.getStatus':
      return { ok: true, value: updates.status }

    case 'update.check':
      return updates.check().then((value) => ({ ok: true, value }))

    case 'update.prepare':
      return updates.prepare().then((value) => ({ ok: true, value }))

    case 'update.prepareComponents': {
      const value = asRecord(payload)
      const selected = Array.isArray(value['selected']) && value['selected'].every((item) => typeof item === 'string')
        ? value['selected'] as string[] : null
      if (!selected) return failure('invalid-payload', 'Некорректный набор компонентов.')
      return updates.prepareComponents(selected).then((result) => ({ ok: true, value: result }))
    }

    case 'update.restart':
      return { ok: true, value: { accepted: updates.restart() } }

    case 'update.skip':
      return { ok: true, value: updates.skip() }

    case 'listener.getRuntimeStatus':
      return { ok: true, value: listenerRuntime.status }

    case 'listener.checkRuntime':
      return listenerRuntime.check().then((value) => ({ ok: true, value }))

    // Загрузка идёт сотнями мегабайт: renderer получает финальный статус, а
    // ход загрузки — событиями, чтобы окно не ждало ответа минутами.
    case 'listener.downloadRuntime':
      return listenerRuntime.download().then(async (value) => {
        if (value.state !== 'ready') return { ok: true, value }

        // Listener выбирает DLL и модель один раз при старте процесса. После
        // установки его нужно поднять заново, иначе он навсегда останется на
        // NullEngine, с которым был запущен до появления каталога tools.
        try {
          const restarted = await restartCore()
          if (!restarted) {
            return {
              ok: true,
              value: { ...value, message: `${value.message} Перезапусти EvoHime, чтобы открыть движок.` }
            }
          }
        } catch (error) {
          log('warn', 'shell.listener_restart_failed', { error })
          return {
            ok: true,
            value: { ...value, message: `${value.message} Перезапусти EvoHime, чтобы открыть движок.` }
          }
        }
        return { ok: true, value }
      })

    case 'ollama.getRuntimeStatus':
      return { ok: true, value: ollamaRuntime.status }

    case 'ollama.checkRuntime':
      return ollamaRuntime.check().then((value) => ({ ok: true, value }))

    case 'ollama.installRuntime':
      return ollamaRuntime.install().then((value) => ({ ok: true, value }))

    // Постоянное слушание (план 04.5). Оболочка только пересылает: ядро
    // заново проверяет capability, политику и подтверждение удаления.
    case 'observation.command': {
      const value = asRecord(payload)
      const operation = value['operation']
      const settingsJson = value['settingsJson']
        if ((typeof operation !== 'string' || !['start', 'pause', 'resume', 'stop', 'status',
          'activity.list', 'activity.start', 'activity.pause', 'activity.resume', 'activity.stop',
          'activity.status', 'activity.delete'].includes(operation)) ||
          typeof settingsJson !== 'string' || settingsJson.length > 16384) {
        return failure('invalid-payload', 'Некорректные параметры наблюдения.')
      }
      return accepted(client.send({ localObservation: { operation, settingsJson } }))
    }

    case 'ambient.setListening': {
      const value = asRecord(payload)
      const deviceId = asOptionalBoundedString(value['deviceId'])
      if (typeof value['enabled'] !== 'boolean' || typeof value['paused'] !== 'boolean' || deviceId === null) {
        return failure('invalid-payload', 'Некорректные параметры слушания.')
      }
      return accepted(
        client.send({
          setAmbientListening: { enabled: value['enabled'], paused: value['paused'], deviceId }
        })
      )
    }

    case 'ambient.getStatus':
      return accepted(client.send({ getAmbientStatus: {} }))

    case 'ambient.listEpisodes': {
      const value = asRecord(payload)
      const cursor = asOptionalBoundedString(value['cursor'])
      const limit = value['limit'] === undefined ? 50 : asBoundedNumber(value['limit'], 200)
      const sinceMs = value['sinceMs'] === undefined ? 0 : value['sinceMs']
      if (cursor === null || limit === null || typeof sinceMs !== 'number' || !Number.isFinite(sinceMs) || sinceMs < 0) {
        return failure('invalid-payload', 'Некорректные параметры списка эпизодов.')
      }
      return accepted(client.send({ listAmbientEpisodes: { sinceMs, limit, cursor } }))
    }

    case 'ambient.getEpisode': {
      const episodeId = asBoundedString(asRecord(payload)['episodeId'])
      if (episodeId === null) return failure('invalid-payload', 'Не указан эпизод.')
      return accepted(client.send({ getAmbientEpisode: { episodeId } }))
    }

    // Подтверждение проверяется и здесь, и в ядре. Оболочка не является
    // границей безопасности: без `confirmed` ядро откажет и при обходе UI.
    case 'ambient.deleteTranscripts': {
      const value = asRecord(payload)
      const all = value['all'] === true
      const episodeIds = all ? [] : asAmbientEpisodeIds(value['episodeIds'])
      if (value['confirmed'] !== true) {
        return failure('invalid-payload', 'Удаление требует подтверждения.')
      }
      if (episodeIds === null) return failure('invalid-payload', 'Некорректный список эпизодов.')
      return accepted(client.send({ deleteAmbientTranscripts: { episodeIds, all, confirmed: true } }))
    }

    case 'ambient.forgetWindow': {
      const value = asRecord(payload)
      const windowMs = asBoundedNumber(value['windowMs'], 24 * 60 * 60 * 1000)
      if (value['confirmed'] !== true) {
        return failure('invalid-payload', 'Удаление требует подтверждения.')
      }
      if (windowMs === null) return failure('invalid-payload', 'Некорректное окно удаления.')
      return accepted(client.send({ forgetAmbientWindow: { windowMs, confirmed: true } }))
    }

    case 'ambient.getPolicy':
      return accepted(client.send({ getAmbientPolicy: {} }))

    case 'ambient.savePolicy': {
      const value = asRecord(payload)
      const quietHours = asQuietHours(value['quietHours'])
      const blocklistPatterns = asAmbientPatterns(value['blocklistPatterns'])
      const windowTitleBlocklist = asAmbientPatterns(value['windowTitleBlocklist'])
      const retentionDays = asBoundedNumber(value['retentionDays'], 90)
      if (quietHours === null || blocklistPatterns === null || windowTitleBlocklist === null || retentionDays === null) {
        return failure('invalid-payload', 'Некорректная политика слушания.')
      }
      // Голосовые поля необязательны: старый вызов без них сохраняет то, что
      // уже стоит в политике, а не выключает команды молчанием.
      const voiceCommands = typeof value['voiceCommands'] === 'boolean' ? value['voiceCommands'] : undefined
      const voiceCommandsAutorun =
        typeof value['voiceCommandsAutorun'] === 'boolean' ? value['voiceCommandsAutorun'] : undefined
      return accepted(
        client.send({
          saveAmbientPolicy: {
            policy: {
              quietHours,
              blocklistPatterns,
              windowTitleBlocklist,
              retentionDays,
              ...(voiceCommands === undefined ? {} : { voiceCommands }),
              ...(voiceCommandsAutorun === undefined ? {} : { voiceCommandsAutorun })
            }
          }
        })
      )
    }

    case 'ambient.resolveProposal': {
      const value = asRecord(payload)
      const proposalId = asBoundedString(value['proposalId'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      // Ключ идемпотентности обязателен и здесь, и в ядре: принятие создаёт
      // задачу, и запрос без ключа не должен доходить до Core вовсе.
      if (proposalId === null || idempotencyKey === null || typeof value['accepted'] !== 'boolean') {
        return failure('invalid-payload', 'Некорректное решение по предложению.')
      }
      return accepted(
        client.send({
          resolveAmbientProposal: {
            proposalId,
            accepted: value['accepted'],
            idempotencyKey,
            mute: value['mute'] === true
          }
        })
      )
    }

    case 'ambient.listProposals': {
      const value = asRecord(payload)
      const limit = value['limit'] === undefined ? 50 : asBoundedNumber(value['limit'], 200)
      if (limit === null) {
        return failure('invalid-payload', 'Некорректный лимит списка предложений.')
      }
      return accepted(client.send({ listAmbientProposals: { limit } }))
    }

    case 'ambient.listVoiceCommands': {
      const value = asRecord(payload)
      const limit = value['limit'] === undefined ? 8 : asBoundedNumber(value['limit'], 8)
      if (limit === null) {
        return failure('invalid-payload', 'Некорректный лимит списка команд.')
      }
      return accepted(client.send({ listVoiceCommands: { limit } }))
    }

    case 'ambient.resolveVoiceCommand': {
      const value = asRecord(payload)
      const commandId = asBoundedString(value['commandId'])
      if (commandId === null || typeof value['accepted'] !== 'boolean') {
        return failure('invalid-payload', 'Некорректное решение по команде.')
      }
      return accepted(
        client.send({ resolveVoiceCommand: { commandId, accepted: value['accepted'] } })
      )
    }

    case 'ambient.hotkeyStatus':
      return { ok: true, value: ambientHotkey() }

    // ------------------------------------------------------------------
    // Workflow orchestration (план 06.3).
    //
    // Main-процесс здесь только курьер: он не строит граф, не считает
    // зависимости и не решает порядок узлов. Всё это принадлежит Core, а
    // сюда возвращается bounded projection.
    // ------------------------------------------------------------------

    case 'workflow.listTemplates':
      return accepted(client.send({ listWorkflowTemplates: {} }))

    case 'capabilityRecipe.list':
      return accepted(client.send({ listCapabilityRecipes: {} }))

    case 'capabilityRecipe.preflight': {
      const value = asRecord(payload)
      const recipeId = asBoundedString(value['recipeId'])
      const recipeVersion = asBoundedNumber(value['recipeVersion'], Number.MAX_SAFE_INTEGER)
      const recipeHash = asBoundedString(value['recipeHash'])
      const workspacePath = asBoundedString(value['workspacePath'])
      const inputs = asWorkflowInputs(value['inputs'])
      if (recipeId === null || recipeVersion === null || recipeVersion < 1 || recipeHash === null || workspacePath === null) {
        return failure('invalid-payload', 'Некорректный запрос preflight recipe.')
      }
      if (inputs === null) return failure('invalid-payload', 'Некорректные входы recipe.')
      return accepted(client.send({ preflightCapabilityRecipe: { recipeId, recipeVersion, recipeHash, inputs, workspacePath } }))
    }

    case 'capabilityRecipe.start': {
      const value = asRecord(payload)
      const recipeId = asBoundedString(value['recipeId'])
      const recipeVersion = asBoundedNumber(value['recipeVersion'], Number.MAX_SAFE_INTEGER)
      const recipeHash = asBoundedString(value['recipeHash'])
      const workspacePath = asBoundedString(value['workspacePath'])
      const inputs = asWorkflowInputs(value['inputs'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const preflightHash = asBoundedString(value['preflightHash'])
      if (recipeId === null || recipeVersion === null || recipeVersion < 1 || recipeHash === null || workspacePath === null || idempotencyKey === null || idempotencyKey.length > 256 || preflightHash === null) {
        return failure('invalid-payload', 'Некорректный запрос запуска recipe.')
      }
      if (inputs === null) return failure('invalid-payload', 'Некорректные входы recipe.')
      return accepted(client.send({ startCapabilityRecipe: { recipeId, recipeVersion, recipeHash, workspacePath, inputs, idempotencyKey, preflightHash } }))
    }

    case 'capabilityRecipe.getRun': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      if (runId === null) return failure('invalid-payload', 'Некорректный идентификатор запуска recipe.')
      return accepted(client.send({ getCapabilityRecipeRun: { runId } }))
    }

    case 'capabilityRecipe.forkRun': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (runId === null || idempotencyKey === null || idempotencyKey.length > 256) {
        return failure('invalid-payload', 'Некорректный запрос fork recipe run.')
      }
      return accepted(client.send({ forkCapabilityRecipeRun: { runId, idempotencyKey } }))
    }

    case 'imageGeneration.capability':
      return accepted(client.send({ imageGeneration: { schemaVersion: 1, requestId: randomUUID(), operation: 'capability', jobId: '', payload: Buffer.alloc(0), idempotencyKey: '' } }))

    case 'imageGeneration.catalog':
      return accepted(client.send({ imageGeneration: { schemaVersion: 1, requestId: randomUUID(), operation: 'catalog', jobId: '', payload: Buffer.alloc(0), idempotencyKey: '' } }))

    case 'imageGeneration.settings.get':
      return accepted(client.send({ imageGeneration: { schemaVersion: 1, requestId: randomUUID(), operation: 'settings.get', jobId: '', payload: Buffer.alloc(0), idempotencyKey: '' } }))

    case 'imageGeneration.settings.save': {
      const value = asRecord(payload)
      const routeId = asBoundedString(value['routeId'])
      const modelId = asBoundedString(value['modelId'])
      if (routeId === null || routeId.length > 256 || modelId === null || modelId.length > 256) {
        return failure('invalid-payload', 'Некорректный выбор провайдера или модели изображений.')
      }
      const body = Buffer.from(JSON.stringify({ route_id: routeId, model_id: modelId }), 'utf8')
      return accepted(client.send({ imageGeneration: { schemaVersion: 1, requestId: randomUUID(), operation: 'settings.save', jobId: '', payload: body, idempotencyKey: '' } }))
    }

    case 'imageGeneration.read': {
      const value = asRecord(payload)
      const taskId = asBoundedString(value['taskId'])
      const jobId = asBoundedString(value['jobId'])
      const artifactIndex = asNonNegativeInteger(value['artifactIndex'])
      const offset = asNonNegativeInteger(value['offset'])
      if (taskId === null || taskId.length > 128 || jobId === null || jobId.length > 128 || !/^[A-Za-z0-9-]+$/.test(jobId) || artifactIndex === null || artifactIndex > 3 || offset === null || offset > 8 * 1024 * 1024) {
        return failure('invalid-payload', 'Некорректный запрос чтения изображения.')
      }
      const body = Buffer.from(JSON.stringify({ task_id: taskId, job_id: jobId, artifact_index: artifactIndex, offset }), 'utf8')
      return accepted(client.send({ imageGeneration: { schemaVersion: 1, requestId: randomUUID(), operation: 'artifact.read', jobId, payload: body, idempotencyKey: '' } }))
    }

    case 'imageGeneration.start': {
      const value = asRecord(payload)
      const operation = value['operation']
      const prompt = asBoundedString(value['prompt'])
      const width = asBoundedNumber(value['width'], 4096)
      const height = asBoundedNumber(value['height'], 4096)
      const count = asBoundedNumber(value['count'], 4)
      const mimeType = value['mimeType']
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const jobId = asBoundedString(value['jobId'])
      const inputs = value['inputImages'] === undefined ? [] : value['inputImages']
      const mask = value['maskImage']
      if (!['generate', 'edit', 'mask_edit'].includes(String(operation)) || prompt === null || Buffer.byteLength(prompt, 'utf8') > 8192 || width === null || width < 1 || height === null || height < 1 || count === null || count < 1 || (mimeType !== 'image/png' && mimeType !== 'image/jpeg') || idempotencyKey === null || idempotencyKey.length > 128 || jobId === null || jobId.length > 128 || jobId !== idempotencyKey || !/^[A-Za-z0-9-]+$/.test(jobId) || !Array.isArray(inputs) || inputs.length > 4) {
        return failure('invalid-payload', 'Некорректный запрос генерации изображения.')
      }
      const parseArtifact = (candidate: unknown): { locator: string; mime_type: string; artifact_kind: string } | null => {
        const item = asRecord(candidate)
        const locator = asBoundedString(item['locator'])
        const itemMime = asBoundedString(item['mimeType'])
        const artifactKind = asBoundedString(item['artifactKind'])
        if (locator === null || locator.length > 512 || !locator.startsWith('artifact://') || itemMime === null || itemMime.length > 64 || artifactKind === null || artifactKind.length > 64) return null
        return { locator, mime_type: itemMime, artifact_kind: artifactKind }
      }
      const parsedInputs = inputs.map(parseArtifact)
      const parsedMask = mask === undefined || mask === null ? null : parseArtifact(mask)
      if (parsedInputs.some((item) => item === null) || (mask !== undefined && mask !== null && parsedMask === null)) return failure('invalid-payload', 'Некорректная ссылка на image artifact.')
      const body = Buffer.from(JSON.stringify({ operation, prompt, width, height, count, mime_type: mimeType, input_images: parsedInputs, mask_image: parsedMask }), 'utf8')
      if (body.byteLength > 16 * 1024) return failure('invalid-payload', 'Запрос изображения превышает допустимый размер.')
      return accepted(client.send({ imageGeneration: { schemaVersion: 1, requestId: randomUUID(), operation: 'start', jobId, payload: body, idempotencyKey } }))
    }

    case 'imageGeneration.get':
    case 'imageGeneration.cancel': {
      const value = asRecord(payload)
      const jobId = asBoundedString(value['jobId'])
      if (jobId === null || jobId.length > 128) return failure('invalid-payload', 'Некорректный идентификатор image job.')
      const operation = command.endsWith('.get') ? 'get' : 'cancel'
      return accepted(client.send({ imageGeneration: { schemaVersion: 1, requestId: randomUUID(), operation, jobId, payload: Buffer.alloc(0), idempotencyKey: '' } }))
    }

    case 'workflow.getDefinition': {
      const value = asRecord(payload)
      const templateId = asBoundedString(value['templateId'])
      if (templateId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор шаблона.')
      }
      return accepted(client.send({ getWorkflowDefinition: { templateId } }))
    }

    case 'workflow.start': {
      const value = asRecord(payload)
      const templateId = asBoundedString(value['templateId'])
      const workspacePath = asBoundedString(value['workspacePath'])
      // Ключ идемпотентности обязателен: без него двойной клик по кнопке
      // создал бы два запуска одного и того же шаблона.
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const inputs = asWorkflowInputs(value['inputs'])
      if (templateId === null || workspacePath === null || idempotencyKey === null) {
        return failure('invalid-payload', 'Некорректный запрос запуска workflow.')
      }
      if (inputs === null) {
        return failure('invalid-payload', 'Некорректные входы шаблона.')
      }
      const taskId = value['taskId'] === undefined ? '' : asBoundedString(value['taskId'])
      if (taskId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор задачи.')
      }
      return accepted(
        client.send({
          startWorkflow: { templateId, taskId, workspacePath, inputs, idempotencyKey }
        })
      )
    }

    case 'workflow.getRun': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      if (runId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор запуска.')
      }
      return accepted(client.send({ getWorkflowRun: { runId } }))
    }

    case 'workflow.cancel': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      if (runId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор запуска.')
      }
      return accepted(client.send({ cancelWorkflow: { runId } }))
    }

    case 'workflow.listEvents': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      if (runId === null) {
        return failure('invalid-payload', 'Некорректный идентификатор запуска.')
      }
      const limit = value['limit'] === undefined ? 100 : asBoundedNumber(value['limit'], 500)
      if (limit === null) {
        return failure('invalid-payload', 'Некорректный лимит списка событий.')
      }
      const rawAfter = value['afterSequence']
      const afterSequence =
        rawAfter === undefined
          ? -1
          : typeof rawAfter === 'number' && Number.isSafeInteger(rawAfter) && rawAfter >= -1
            ? rawAfter
            : null
      if (afterSequence === null) {
        return failure('invalid-payload', 'Некорректная позиция replay.')
      }
      return accepted(client.send({ listWorkflowEvents: { runId, afterSequence, limit } }))
    }

    case 'workflowPackage.preview': {
      const value = asRecord(payload)
      const graphJson = asBoundedString(value['graphJson'])
      const name = asBoundedString(value['name'])
      const description = value['description'] === undefined ? '' : asBoundedString(value['description'])
      const createdAt = asBoundedString(value['createdAt'])
      const portableArgumentKeys = asBoundedStringArray(value['portableArgumentKeys'] ?? [])
      const credentialSlotsJson = value['credentialSlotsJson'] === undefined ? '' : asBoundedString(value['credentialSlotsJson'])
      if (graphJson === null || name === null || description === null || createdAt === null || portableArgumentKeys === null || credentialSlotsJson === null) {
        return failure('invalid-payload', 'Некорректный preview Workflow Package.')
      }
      return accepted(client.send({ previewWorkflowPackage: {
        graphJson: Buffer.from(graphJson, 'utf8'), name, description,
        portableArgumentKeys, credentialSlotsJson: Buffer.from(credentialSlotsJson, 'utf8'), createdAt
      } }))
    }

    case 'workflowPackage.export': {
      const value = asRecord(payload)
      const graphJson = asBoundedString(value['graphJson'])
      const name = asBoundedString(value['name'])
      const description = value['description'] === undefined ? '' : asBoundedString(value['description'])
      const createdAt = asBoundedString(value['createdAt'])
      const destinationPath = asBoundedString(value['destinationPath'])
      const portableArgumentKeys = asBoundedStringArray(value['portableArgumentKeys'] ?? [])
      const credentialSlotsJson = value['credentialSlotsJson'] === undefined ? '' : asBoundedString(value['credentialSlotsJson'])
      if (graphJson === null || name === null || description === null || createdAt === null || destinationPath === null || portableArgumentKeys === null || credentialSlotsJson === null) {
        return failure('invalid-payload', 'Некорректный export Workflow Package.')
      }
      return accepted(client.send({ exportWorkflowPackage: {
        graphJson: Buffer.from(graphJson, 'utf8'), name, description,
        portableArgumentKeys, credentialSlotsJson: Buffer.from(credentialSlotsJson, 'utf8'), createdAt, destinationPath
      } }))
    }

    case 'workflowPackage.commit': {
      const value = asRecord(payload)
      const packageJson = asBoundedString(value['packageJson'])
      const sourcePath = asBoundedString(value['sourcePath'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (packageJson === null || sourcePath === null || idempotencyKey === null) {
        return failure('invalid-payload', 'Некорректный commit Workflow Package.')
      }
      return accepted(client.send({ commitWorkflowPackage: {
        packageJson: Buffer.from(packageJson, 'utf8'), sourcePath, idempotencyKey
      } }))
    }

    case 'workflowPackage.rebind': {
      const value = asRecord(payload)
      const packageJson = asBoundedString(value['packageJson'])
      const slotId = asBoundedString(value['slotId'])
      const localCredentialReference = asBoundedString(value['localCredentialReference'])
      if (packageJson === null || slotId === null || localCredentialReference === null) {
        return failure('invalid-payload', 'Некорректный rebind Workflow Package.')
      }
      return accepted(client.send({ rebindWorkflowPackage: {
        packageJson: Buffer.from(packageJson, 'utf8'), slotId, localCredentialReference
      } }))
    }

    case 'workflowBuilder.command': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const draftId = asBoundedString(value['draftId'])
      const operation = asBoundedString(value['operation'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const payloadJson = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asBoundedNumber(value['expectedRevision'], Number.MAX_SAFE_INTEGER)
      if (requestId === null || ownerScope === null || draftId === null || operation === null || idempotencyKey === null || payloadJson === null || expectedRevision === null) {
        return failure('invalid-payload', 'Некорректный запрос Builder.')
      }
      if (payloadJson.length > 512 * 1024) return failure('invalid-payload', 'Payload Builder слишком большой.')
      return accepted(client.send({ visualWorkflowBuilder: { schemaVersion: 1, requestId, ownerScope, draftId, operation, payload: Buffer.from(payloadJson, 'utf8'), expectedRevision, idempotencyKey } }))
    }

    case 'workflowComposer.command': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const draftId = asBoundedString(value['draftId'])
      const operation = asBoundedString(value['operation'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const payloadJson = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asBoundedNumber(value['expectedRevision'], Number.MAX_SAFE_INTEGER)
      if (requestId === null || ownerScope === null || draftId === null || operation === null || idempotencyKey === null || payloadJson === null || expectedRevision === null) {
        return failure('invalid-payload', 'Некорректный запрос Composer.')
      }
      if (payloadJson.length > 512 * 1024) return failure('invalid-payload', 'Payload Composer слишком большой.')
      return accepted(client.send({ conversationalWorkflowComposer: { schemaVersion: 1, requestId, ownerScope, draftId, operation, payload: Buffer.from(payloadJson, 'utf8'), expectedRevision, idempotencyKey } }))
    }

    case 'integrationProvider.listCatalog': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      if (requestId === null || ownerScope === null) return failure('invalid-payload', 'Некорректный запрос каталога интеграций.')
      return accepted(client.send({ integrationProviderSdkCatalog: { schemaVersion: 1, requestId, ownerScope, operation: 'list_catalog', payload: Buffer.alloc(0), expectedVersion: 0, idempotencyKey: requestId } }))
    }

    case 'integrationProvider.command': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const operation = asBoundedString(value['operation'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const payloadJson = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asBoundedNumber(value['expectedVersion'], Number.MAX_SAFE_INTEGER)
      if (requestId === null || ownerScope === null || operation === null || idempotencyKey === null || payloadJson === null || expectedVersion === null) return failure('invalid-payload', 'Некорректный запрос интеграции.')
      if (payloadJson.length > 64 * 1024) return failure('invalid-payload', 'Payload интеграции слишком большой.')
      return accepted(client.send({ integrationProviderSdkAction: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(payloadJson, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'eventTriggerRuntime.list': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      if (requestId === null || ownerScope === null) return failure('invalid-payload', 'Некорректный запрос списка триггеров.')
      return accepted(client.send({ eventTriggerRuntimeList: { schemaVersion: 1, requestId, ownerScope, operation: 'list', payload: Buffer.alloc(0), expectedVersion: 0, idempotencyKey: requestId } }))
    }

    case 'eventTriggerRuntime.command': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const operation = asBoundedString(value['operation'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const payloadJson = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asBoundedNumber(value['expectedVersion'], Number.MAX_SAFE_INTEGER)
      if (requestId === null || ownerScope === null || operation === null || idempotencyKey === null || payloadJson === null || expectedVersion === null) return failure('invalid-payload', 'Некорректная команда триггера.')
      if (payloadJson.length > 256 * 1024) return failure('invalid-payload', 'Payload триггера слишком большой.')
      return accepted(client.send({ eventTriggerRuntimeAction: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(payloadJson, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'invocationPreset.list': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const limit = value['limit'] === undefined ? 50 : asBoundedNumber(value['limit'], 100)
      if (requestId === null || ownerScope === null || limit === null) return failure('invalid-payload', 'Некорректный запрос списка пресетов.')
      return accepted(client.send({ invocationPresetList: { schemaVersion: 1, requestId, ownerScope, operation: 'list', payload: Buffer.alloc(0), expectedRevision: limit, idempotencyKey: requestId } }))
    }

    case 'invocationPreset.command': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const operation = asBoundedString(value['operation'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const payloadJson = value['payload'] === undefined ? '' : asBoundedString(value['payload'])
      const expectedRevision = value['expectedRevision'] === undefined ? 0 : asBoundedNumber(value['expectedRevision'], Number.MAX_SAFE_INTEGER)
      if (requestId === null || ownerScope === null || operation === null || idempotencyKey === null || payloadJson === null || expectedRevision === null) return failure('invalid-payload', 'Некорректная команда пресета.')
      if (payloadJson.length > 128 * 1024) return failure('invalid-payload', 'Payload пресета слишком большой.')
      return accepted(client.send({ invocationPresetAction: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(payloadJson, 'utf8'), expectedRevision, idempotencyKey } }))
    }

    case 'benchmarkMatrix.list':
    case 'benchmarkMatrix.start':
    case 'benchmarkMatrix.cancel':
    case 'benchmarkMatrix.approveBaseline': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const operation = command.slice('benchmarkMatrix.'.length)
      const suiteId = value['suiteId'] === undefined ? '' : asBoundedString(value['suiteId'])
      const runId = value['runId'] === undefined ? '' : asBoundedString(value['runId'])
      const attempts = value['attempts'] === undefined ? 3 : asBoundedNumber(value['attempts'], 32)
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asBoundedNumber(value['expectedVersion'], Number.MAX_SAFE_INTEGER)
      const challengeId = value['challengeId'] === undefined ? '' : asBoundedString(value['challengeId'])
      const modelProfileId = value['modelProfileId'] === undefined ? '' : asBoundedString(value['modelProfileId'])
      const agentProfileId = value['agentProfileId'] === undefined ? '' : asBoundedString(value['agentProfileId'])
      const reportSha256 = value['reportSha256'] === undefined ? '' : asBoundedString(value['reportSha256'])
      if (requestId === null || ownerScope === null || idempotencyKey === null || suiteId === null || runId === null || attempts === null || expectedVersion === null || challengeId === null || modelProfileId === null || agentProfileId === null || reportSha256 === null) return failure('invalid-payload', 'Некорректная команда benchmark matrix.')
      const payloadJson = JSON.stringify({ suiteId, runId, run_id: runId, attempts, mode: value['mode'] === 'real' ? 'real' : 'deterministic', challenge_id: challengeId, model_profile_id: modelProfileId, agent_profile_id: agentProfileId, report_sha256: reportSha256 })
      return accepted(client.send({ benchmarkMatrixAction: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(payloadJson, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'benchmarkMatrix.strategyList':
    case 'benchmarkMatrix.strategyGet':
    case 'benchmarkMatrix.strategyEvidence':
    case 'benchmarkMatrix.strategyCompatibility':
    case 'benchmarkMatrix.strategyCompare':
    case 'benchmarkMatrix.strategyRegister':
    case 'benchmarkMatrix.strategyBind':
    case 'benchmarkMatrix.strategyExampleSet':
    case 'benchmarkMatrix.strategyOutputContract':
    case 'benchmarkMatrix.strategyTransition':
    case 'benchmarkMatrix.strategyPromote':
    case 'benchmarkMatrix.strategySelections': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const operation = command.slice('benchmarkMatrix.'.length)
      const rawPayload = value['payload'] === undefined ? '{}' : asBoundedPayload(value['payload'], 64 * 1024)
      const expectedVersion = value['expectedVersion'] === undefined ? 0 : asBoundedNumber(value['expectedVersion'], Number.MAX_SAFE_INTEGER)
      if (requestId === null || ownerScope !== 'prompt_strategy' || idempotencyKey === null || rawPayload === null || expectedVersion === null) return failure('invalid-payload', 'Некорректная команда prompt strategy.')
      return accepted(client.send({ benchmarkMatrixAction: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(rawPayload, 'utf8'), expectedVersion, idempotencyKey } }))
    }

    case 'agentMiddleware.list':
    case 'agentMiddleware.start':
    case 'agentMiddleware.cancel': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = value['idempotencyKey'] === undefined ? '' : asBoundedString(value['idempotencyKey'])
      const runId = value['runId'] === undefined ? '' : asBoundedString(value['runId'])
      const operation = command.slice('agentMiddleware.'.length)
      if (requestId === null || ownerScope === null || idempotencyKey === null || runId === null) return failure('invalid-payload', 'Некорректная команда middleware pipeline.')
      const payloadJson = JSON.stringify({ runId })
      return accepted(client.send({ agentMiddlewarePipelineAction: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(payloadJson, 'utf8'), expectedVersion: 0, idempotencyKey } }))
    }

    case 'structuredResponse.list':
    case 'structuredResponse.cancel': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректная команда structured response.')
      const operation = command.slice('structuredResponse.'.length)
      return accepted(client.send({ structuredResponse: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.alloc(0), expectedVersion: 0, idempotencyKey } }))
    }

    case 'sensitiveDataGuardrails.status':
    case 'sensitiveDataGuardrails.evaluate': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const destination = value['destination'] === undefined ? 'provider' : asBoundedString(value['destination'])
      const input = value['input'] === undefined ? '' : asBoundedString(value['input'])
      if (requestId === null || ownerScope === null || idempotencyKey === null || destination === null || input === null || destination.length > 128 || input.length > 64 * 1024) return failure('invalid-payload', 'Некорректные параметры sensitive-data guardrails.')
      const operation = command.slice('sensitiveDataGuardrails.'.length)
      if (operation === 'evaluate' && input.length === 0) return failure('invalid-payload', 'Для evaluate нужен bounded input.')
      const payloadJson = JSON.stringify({ destination, input })
      return accepted(client.send({ sensitiveDataGuardrails: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(payloadJson, 'utf8'), idempotencyKey } }))
    }

    case 'executionPolicyProfiles.status': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const profileId = value['profileId'] === undefined ? '' : asBoundedString(value['profileId'])
      if (requestId === null || ownerScope === null || idempotencyKey === null || profileId === null) return failure('invalid-payload', 'Некорректные параметры execution policy profile.')
      return accepted(client.send({ executionPolicyProfiles: { schemaVersion: 1, requestId, operation: 'status', profileId, expectedVersion: 0, idempotencyKey } }))
    }

    case 'modelResiliencePolicy.status': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры model resilience policy.')
      return accepted(client.send({ modelResiliencePolicy: { schemaVersion: 1, requestId, ownerScope, operation: 'status', expectedVersion: 0, idempotencyKey } }))
    }

    case 'executionBackendRegistry.list':
    case 'executionBackendRegistry.register':
    case 'executionBackendRegistry.handshake': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры реестра backend.')
      const operationName = command.slice('executionBackendRegistry.'.length)
      const operation = operationName === 'setDefault' ? 'set_default' : operationName
      const json: Record<string, unknown> = {}
      if (operation === 'register') {
        const id = asBoundedString(value['id']); const kind = asBoundedString(value['kind']); const endpoint = value['endpoint'] === undefined ? '' : asBoundedString(value['endpoint']); const authRef = value['authRef'] === undefined ? '' : asBoundedString(value['authRef']); const capabilities = Array.isArray(value['capabilities']) ? value['capabilities'].filter((v): v is string => typeof v === 'string').slice(0, 64) : []
        const expectedVersion = asBoundedNumber(value['expectedVersion'], Number.MAX_SAFE_INTEGER)
        if (id === null || kind === null || endpoint === null || authRef === null || expectedVersion === null || (kind !== 'local' && kind !== 'remote')) return failure('invalid-payload', 'Некорректное описание backend.')
        Object.assign(json, { id, kind, endpoint, auth_ref: authRef, capabilities, expected_version: expectedVersion })
      } else if (operation === 'handshake') {
        const backendId = asBoundedString(value['backendId']); const protocolMajor = asBoundedNumber(value['protocolMajor'], 100); const protocolMinor = asBoundedNumber(value['protocolMinor'], 100); const capabilityHash = value['capabilityHash'] === undefined ? '' : asBoundedString(value['capabilityHash']); const capabilities = Array.isArray(value['capabilities']) ? value['capabilities'].filter((v): v is string => typeof v === 'string').slice(0, 64) : []
        if (backendId === null || protocolMajor === null || protocolMinor === null || capabilityHash === null) return failure('invalid-payload', 'Некорректный handshake backend.')
        Object.assign(json, { backend_id: backendId, protocol_major: protocolMajor, protocol_minor: protocolMinor, capability_hash: capabilityHash, capabilities })
      } else if (operation === 'remove' || operation === 'set_default' || operation === 'disable') {
        const id = asBoundedString(value['id']); const expectedVersion = value['expectedVersion'] === undefined ? 0 : asBoundedNumber(value['expectedVersion'], Number.MAX_SAFE_INTEGER)
        if (id === null || expectedVersion === null) return failure('invalid-payload', 'Некорректная mutation реестра backend.')
        Object.assign(json, { id, expected_version: expectedVersion })
      } else if (operation === 'snapshot') {
        const backendId = value['backendId'] === undefined ? '' : asBoundedString(value['backendId'])
        if (backendId === null) return failure('invalid-payload', 'Некорректный snapshot backend.')
        Object.assign(json, { backend_id: backendId })
      }
      return accepted(client.send({ executionBackendRegistry: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(JSON.stringify(json), 'utf8'), expectedVersion: Number(json['expected_version'] || 0), idempotencyKey } }))
    }

    case 'toolSimulationRuntime.status': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры simulation runtime.')
      return accepted(client.send({ toolSimulationRuntime: { schemaVersion: 1, requestId, ownerScope, operation: 'status', payload: Buffer.alloc(0), expectedVersion: 0, idempotencyKey } }))
    }

    case 'externalCodingAgentAdapter.list':
    case 'externalCodingAgentAdapter.status':
    case 'externalCodingAgentAdapter.start':
    case 'externalCodingAgentAdapter.cancel':
    case 'externalCodingAgentAdapter.a2aStatus':
    case 'externalCodingAgentAdapter.a2aProfileUpsert':
    case 'externalCodingAgentAdapter.a2aRefreshCard':
    case 'externalCodingAgentAdapter.a2aRegisterTask':
    case 'externalCodingAgentAdapter.a2aTransition':
    case 'externalCodingAgentAdapter.a2aReconcile': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId']); const ownerScope = asBoundedString(value['ownerScope']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры внешнего агента.')
      const rawOperation = command.slice('externalCodingAgentAdapter.'.length)
      const a2aOpMap: Record<string, string> = {
        a2aStatus: 'a2a_status',
        a2aProfileUpsert: 'a2a_profile_upsert',
        a2aRefreshCard: 'a2a_refresh_card',
        a2aRegisterTask: 'a2a_register_task',
        a2aTransition: 'a2a_transition',
        a2aReconcile: 'a2a_reconcile',
      }
      const operation = a2aOpMap[rawOperation] ?? rawOperation
      const json: Record<string, unknown> = {}
      if (operation === 'start' || operation === 'cancel') {
        const runId = asBoundedString(value['runId']); const conversationId = operation === 'start' ? asBoundedString(value['conversationId']) : ''; const executableRef = operation === 'start' ? asBoundedString(value['executableRef']) : ''
        if (runId === null || (operation === 'start' && (conversationId === null || executableRef === null))) return failure('invalid-payload', 'Некорректный run внешнего агента.')
        Object.assign(json, { run_id: runId, conversation_id: conversationId, executable_ref: executableRef })
      } else if (operation === 'a2a_profile_upsert') {
        const profile = asRecord(value['profile'])
        if (Object.keys(profile).length === 0) return failure('invalid-payload', 'Некорректный A2A профиль.')
        Object.assign(json, profile)
      } else if (operation === 'a2a_refresh_card') {
        const profileId = asBoundedString(value['profileId']); const cardJson = typeof value['cardJson'] === 'string' && value['cardJson'].length <= 65536 ? value['cardJson'] : null; const ttlMs = Number(value['ttlMs'])
        if (profileId === null || cardJson === null || !Number.isSafeInteger(ttlMs)) return failure('invalid-payload', 'Некорректная A2A карта.')
        Object.assign(json, { profile_id: profileId, card_json: cardJson, ttl_ms: ttlMs })
      } else if (operation === 'a2a_register_task') {
        const profileId = asBoundedString(value['profileId']); const delegationId = asBoundedString(value['delegationId']); const parentGrantRef = asBoundedString(value['parentGrantRef']); const capability = asBoundedString(value['capability']); const objective = typeof value['objective'] === 'string' && value['objective'].length <= 16384 ? value['objective'] : null; const requiredPrivacy = asBoundedString(value['requiredPrivacy']); const taskIdempotencyKey = asBoundedString(value['taskIdempotencyKey']); const artifactBudget = Number(value['artifactBudget']); const capsuleId = asBoundedString(value['capsuleId']); const contextRefs = Array.isArray(value['contextRefs']) ? value['contextRefs'].filter((v): v is string => typeof v === 'string' && v.length <= 128) : []; const parentGrantHash = asBoundedString(value['parentGrantHash']); const policyHash = asBoundedString(value['policyHash'])
        if (profileId === null || delegationId === null || parentGrantRef === null || capability === null || objective === null || requiredPrivacy === null || taskIdempotencyKey === null || !Number.isSafeInteger(artifactBudget) || capsuleId === null || parentGrantHash === null || policyHash === null) return failure('invalid-payload', 'Некорректная A2A делегация.')
        Object.assign(json, { profile_id: profileId, delegation_id: delegationId, parent_grant_ref: parentGrantRef, capability, objective, required_privacy: requiredPrivacy, idempotency_key: taskIdempotencyKey, artifact_budget: artifactBudget, capsule_id: capsuleId, context_refs: contextRefs, parent_grant_hash: parentGrantHash, policy_hash: policyHash })
      } else if (operation === 'a2a_transition') {
        const bindingId = asBoundedString(value['bindingId']); const state = asBoundedString(value['state']); const expectedRevision = Number(value['expectedRevision'])
        if (bindingId === null || state === null || !Number.isSafeInteger(expectedRevision)) return failure('invalid-payload', 'Некорректный A2A переход.')
        Object.assign(json, { binding_id: bindingId, state, expected_revision: expectedRevision })
      } else if (operation === 'a2a_reconcile') {
        const bindingId = asBoundedString(value['bindingId']); const remoteTaskId = asBoundedString(value['remoteTaskId']); const expectedRevision = Number(value['expectedRevision'])
        if (bindingId === null || remoteTaskId === null || !Number.isSafeInteger(expectedRevision)) return failure('invalid-payload', 'Некорректный A2A reconcile.')
        Object.assign(json, { binding_id: bindingId, remote_task_id: remoteTaskId, expected_revision: expectedRevision })
      }
      const commandBody = { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(JSON.stringify(json), 'utf8'), expectedVersion: 0, idempotencyKey }
      return accepted(client.send(operation === 'list' || operation === 'status' || operation === 'a2a_status' ? { externalCodingAgentAdapterList: commandBody } : { externalCodingAgentAdapterAction: commandBody }))
    }

    case 'agentClientProtocolBridge.list':
    case 'agentClientProtocolBridge.status':
    case 'agentClientProtocolBridge.handshake':
    case 'agentClientProtocolBridge.start':
    case 'agentClientProtocolBridge.cancel':
    case 'agentClientProtocolBridge.frameValidate': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId']); const ownerScope = asBoundedString(value['ownerScope']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры ACP bridge.')
      const operation = command.slice('agentClientProtocolBridge.'.length)
      const json: Record<string, unknown> = {}
      if (operation === 'handshake') { const protocolVersion = Number(value['protocolVersion']); const agentIdentity = asBoundedString(value['agentIdentity']); const capabilities = Array.isArray(value['capabilities']) ? value['capabilities'].filter((v): v is string => typeof v === 'string' && v.length <= 96) : []; if (!Number.isSafeInteger(protocolVersion) || agentIdentity === null || capabilities.length > 32) return failure('invalid-payload', 'Некорректный ACP handshake.'); Object.assign(json, { protocol_version: protocolVersion, agent_identity: agentIdentity, agent_version: null, capabilities, negotiated_at_ms: Date.now() }) }
      if (operation === 'start') { const sessionId = asBoundedString(value['sessionId']); const presetId = asBoundedString(value['presetId']); const presetRevision = Number(value['presetRevision']); if (sessionId === null || presetId === null || !Number.isSafeInteger(presetRevision)) return failure('invalid-payload', 'Некорректная ACP session.'); Object.assign(json, { session_id: sessionId, preset_id: presetId, preset_revision: presetRevision }) }
      if (operation === 'cancel') { const sessionId = asBoundedString(value['sessionId']); if (sessionId === null) return failure('invalid-payload', 'Некорректная ACP session.'); Object.assign(json, { session_id: sessionId }) }
      if (operation === 'frameValidate') { const frame = asBoundedString(value['frame']); if (frame === null || frame.length > 65536) return failure('invalid-payload', 'Некорректный ACP frame.'); Object.assign(json, { frame }) }
      const payloadBytes = operation === 'frameValidate'
        ? Buffer.from(String(json['frame'] ?? ''), 'utf8')
        : Buffer.from(JSON.stringify(json), 'utf8')
      const commandBody = { schemaVersion: 1, requestId, ownerScope, operation, payload: payloadBytes, expectedRevision: 0, idempotencyKey, correlationId: requestId }
      return accepted(client.send({ agentClientProtocolBridge: commandBody }))
    }

    case 'agentRoleProfiles.list':
    case 'agentRoleProfiles.get':
    case 'agentRoleProfiles.create':
    case 'agentRoleProfiles.revise':
    case 'agentRoleProfiles.start':
    case 'agentRoleProfiles.cancel': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId']); const ownerScope = asBoundedString(value['ownerScope']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры профиля роли.')
      const operation = command.slice('agentRoleProfiles.'.length)
      const json: Record<string, unknown> = {}
      if (operation === 'get') { const profileId = asBoundedString(value['profileId']); if (profileId === null) return failure('invalid-payload', 'Не указан профиль роли.'); json.profile_id = profileId }
      if (operation === 'create' || operation === 'revise') { const profile = value['profile']; if (!profile || typeof profile !== 'object' || Array.isArray(profile)) return failure('invalid-payload', 'Некорректное описание профиля роли.'); Object.assign(json, profile); }
      if (operation === 'revise') { const expectedRevision = asBoundedNumber(value['expectedRevision'], Number.MAX_SAFE_INTEGER); if (expectedRevision === null) return failure('invalid-payload', 'Некорректная ревизия профиля.'); }
      if (operation === 'start') { const runId = asBoundedString(value['runId']); const profileId = asBoundedString(value['profileId']); const revision = asBoundedNumber(value['revision'], Number.MAX_SAFE_INTEGER); const requestedGrants = Array.isArray(value['requestedGrants']) ? value['requestedGrants'].filter((v): v is string => typeof v === 'string').slice(0, 32) : []; if (runId === null || profileId === null || revision === null) return failure('invalid-payload', 'Некорректный запуск профиля роли.'); Object.assign(json, { run_id: runId, profile_id: profileId, revision, requested_grants: requestedGrants }) }
      if (operation === 'cancel') { const runId = asBoundedString(value['runId']); if (runId === null) return failure('invalid-payload', 'Не указан run профиля роли.'); json.run_id = runId }
      const body = { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(JSON.stringify(json), 'utf8'), expectedRevision: operation === 'revise' ? Number(value['expectedRevision']) : 0, idempotencyKey }
      return accepted(client.send(operation === 'list' || operation === 'get' ? { agentRoleProfilesList: body } : { agentRoleProfilesAction: body }))
    }

    case 'teamSopProtocols.list':
    case 'teamSopProtocols.create':
    case 'teamSopProtocols.revise':
    case 'teamSopProtocols.start':
    case 'teamSopProtocols.advance':
    case 'teamSopProtocols.reviewSession':
    case 'teamSopProtocols.reviseSession':
    case 'teamSopProtocols.cancel': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId']); const ownerScope = asBoundedString(value['ownerScope']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры Team SOP.')
      const rawOperation = command.slice('teamSopProtocols.'.length); const operation = rawOperation === 'reviewSession' ? 'review' : rawOperation === 'reviseSession' ? 'revise_session' : rawOperation; const json: Record<string, unknown> = {}
      if (rawOperation === 'create' || rawOperation === 'revise') { const protocol=value['protocol']; if (!protocol || typeof protocol !== 'object' || Array.isArray(protocol)) return failure('invalid-payload','Некорректный Team Protocol.'); Object.assign(json,protocol) }
      if (operation === 'start') { const sessionId=asBoundedString(value['sessionId']); const protocolId=asBoundedString(value['protocolId']); const protocolVersion=asBoundedNumber(value['protocolVersion'],Number.MAX_SAFE_INTEGER); if(sessionId===null||protocolId===null||protocolVersion===null)return failure('invalid-payload','Некорректный запуск Team Session.'); Object.assign(json,{session_id:sessionId,protocol_id:protocolId,protocol_version:protocolVersion,workflow_run_id:asBoundedString(value['workflowRunId'])}) }
      if (operation === 'advance' || operation === 'cancel') { const sessionId=asBoundedString(value['sessionId']); if(sessionId===null)return failure('invalid-payload','Не указана Team Session.'); json.session_id=sessionId }
      const expectedVersion=operation==='revise'||operation==='revise_session'||operation==='advance'||operation==='review'?asBoundedNumber(value['expectedVersion'],Number.MAX_SAFE_INTEGER):0; if(expectedVersion===null)return failure('invalid-payload','Некорректная версия Team SOP.')
      const body={schemaVersion:1,requestId,ownerScope,operation,payload:Buffer.from(JSON.stringify(json),'utf8'),expectedVersion,idempotencyKey}
      return accepted(client.send(operation==='list'?{teamSopProtocolsList:body}:{teamSopProtocolsAction:body}))
    }

    case 'hardwareFitEvidence.list':
    case 'hardwareFitEvidence.get':
    case 'hardwareFitEvidence.import': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId']); const ownerScope = asBoundedString(value['ownerScope']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректные параметры hardware evidence.')
      const operation = command.slice('hardwareFitEvidence.'.length); const body: Record<string, unknown> = { schemaVersion: 1, requestId, ownerScope, operation, idempotencyKey, expectedRevision: 0 }
      if (operation === 'get') { const id = asBoundedString(value['observationId']); if (id === null) return failure('invalid-payload', 'Не указано observationId.'); body.observationId = id }
      if (operation === 'import') { const observation = value['observation']; if (!observation || typeof observation !== 'object' || Array.isArray(observation)) return failure('invalid-payload', 'Некорректное observation.'); body.observationId = asBoundedString(value['observationId']) ?? ''; body.payload = Buffer.from(JSON.stringify(observation), 'utf8') }
      return accepted(client.send({ hardwareFitEvidence: body }))
    }

    case 'artifactHandoffRegistry.list':
    case 'artifactHandoffRegistry.get':
    case 'artifactHandoffRegistry.publish':
    case 'artifactHandoffRegistry.handoff':
    case 'artifactHandoffRegistry.accept':
    case 'artifactHandoffRegistry.revise':
    case 'artifactHandoffRegistry.markStale': {
      const value = asRecord(payload)
      const projectId = asBoundedString(value['projectId']); const requestId = asBoundedString(value['requestId'])
      const correlationId = asBoundedString(value['correlationId']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (!projectId || !requestId || !correlationId || !idempotencyKey) return failure('invalid-payload', 'Некорректный запрос реестра артефактов.')
      const operation = command.slice('artifactHandoffRegistry.'.length)
      const body: Record<string, unknown> = { requestId, projectId, operation: operation === 'markStale' ? 'mark_stale' : operation, correlationId, idempotencyKey, payload: new TextEncoder().encode(JSON.stringify(value['artifact'] ?? value)) }
      return accepted(client.send({ artifactHandoffRegistry: body }))
    }

    case 'causalCollaborationBus.list':
    case 'causalCollaborationBus.publish': {
      const value = asRecord(payload); const requestId=asBoundedString(value['requestId']); const ownerScope=asBoundedString(value['ownerScope']); const idempotencyKey=asBoundedString(value['idempotencyKey']); const correlationId=asBoundedString(value['correlationId']);
      if(requestId===null||ownerScope===null||idempotencyKey===null||correlationId===null)return failure('invalid-payload','Некорректная команда Collaboration Bus.')
      const operation=command.slice('causalCollaborationBus.'.length); const json=operation==='publish'?value['message']:{}; if(operation==='publish'&&(!json||typeof json!=='object'||Array.isArray(json)))return failure('invalid-payload','Некорректное сообщение Collaboration Bus.')
      return accepted(client.send({causalCollaborationBus:{schemaVersion:1,requestId,ownerScope,operation,payload:Buffer.from(JSON.stringify(json),'utf8'),expectedVersion:0,idempotencyKey,correlationId}}))
    }
    case 'causalCollaborationBus.subscribe': {
      const value=asRecord(payload); const requestId=asBoundedString(value['requestId']); const ownerScope=asBoundedString(value['ownerScope']); const sessionId=asBoundedString(value['sessionId']); const afterSequence=value['afterSequence']===undefined?0:asBoundedNumber(value['afterSequence'],Number.MAX_SAFE_INTEGER); const limit=value['limit']===undefined?128:asBoundedNumber(value['limit'],128); if(requestId===null||ownerScope===null||sessionId===null||afterSequence===null||limit===null)return failure('invalid-payload','Некорректная подписка Collaboration Bus.'); return accepted(client.send({causalCollaborationBusSubscribe:{schemaVersion:1,requestId,ownerScope,operation:'subscribe',sessionId,afterSequence,limit}}))
    }

    case 'humanWorkItems.list':
    case 'humanWorkItems.get':
    case 'humanWorkItems.create':
    case 'humanWorkItems.start':
    case 'humanWorkItems.submit':
    case 'humanWorkItems.accept':
    case 'humanWorkItems.revise':
    case 'humanWorkItems.cancel': {
      const value = asRecord(payload); const requestId = asBoundedString(value['requestId']); const ownerScope = asBoundedString(value['ownerScope']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректная команда Human Work Item.')
      const operation = command.slice('humanWorkItems.'.length); const json: Record<string, unknown> = {}
      if (operation === 'create') { const item = value['item']; if (!item || typeof item !== 'object' || Array.isArray(item)) return failure('invalid-payload', 'Некорректная задача для человека.'); Object.assign(json, item) }
      if (operation === 'get' || operation === 'start' || operation === 'submit' || operation === 'accept' || operation === 'revise' || operation === 'cancel') { const itemId = asBoundedString(value['itemId']); if (itemId === null) return failure('invalid-payload', 'Некорректный идентификатор задачи.'); json['item_id'] = itemId }
      if (operation === 'submit') { const response = asBoundedString(value['response']); if (response === null) return failure('invalid-payload', 'Некорректный ответ.'); json['response'] = response }
      const expectedRevision = operation === 'start' || operation === 'submit' || operation === 'accept' || operation === 'revise' || operation === 'cancel' ? asBoundedNumber(value['expectedRevision'], Number.MAX_SAFE_INTEGER) : 0
      if (expectedRevision === null) return failure('invalid-payload', 'Некорректная версия задачи.')
      return accepted(client.send({ humanWorkItems: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(JSON.stringify(json), 'utf8'), expectedRevision, idempotencyKey } }))
    }

    case 'agenticBrowserSession.status':
    case 'agenticBrowserSession.create':
    case 'agenticBrowserSession.navigate':
    case 'agenticBrowserSession.snapshot':
    case 'agenticBrowserSession.click':
    case 'agenticBrowserSession.fill':
    case 'agenticBrowserSession.select':
    case 'agenticBrowserSession.press':
    case 'agenticBrowserSession.scroll':
    case 'agenticBrowserSession.wait':
    case 'agenticBrowserSession.back':
    case 'agenticBrowserSession.forward':
    case 'agenticBrowserSession.reload':
    case 'agenticBrowserSession.download':
    case 'agenticBrowserSession.upload':
    case 'agenticBrowserSession.takeControl':
    case 'agenticBrowserSession.returnControl':
    case 'agenticBrowserSession.adopt':
    case 'agenticBrowserSession.close': {
      const value = asRecord(payload)
      const requestId = asBoundedString(value['requestId']); const ownerScope = asBoundedString(value['ownerScope']); const idempotencyKey = asBoundedString(value['idempotencyKey'])
      if (requestId === null || ownerScope === null || idempotencyKey === null) return failure('invalid-payload', 'Некорректная команда браузерной сессии.')
      const rawOperation = command.slice('agenticBrowserSession.'.length)
      const operation = rawOperation === 'fill' ? 'fill' : rawOperation === 'takeControl' ? 'take_control' : rawOperation === 'returnControl' ? 'return_control' : rawOperation
      const json: Record<string, unknown> = {}
      for (const [key, target] of [['conversationId','conversation_id'],['runId','run_id'],['policyHash','policy_hash'],['sessionId','session_id'],['pageRef','page_ref'],['elementRef','element_ref'],['url','url'],['text','text'],['value','value'],['key','key'],['delta','delta'],['timeoutMs','timeout_ms'],['artifactRef','artifact_ref']] as const) {
        if (value[key] !== undefined) json[target] = value[key]
      }
      if (operation !== 'create' && operation !== 'status' && !asBoundedString(value['sessionId'])) return failure('invalid-payload', 'Не указана browser session id.')
      if (operation === 'navigate' && !asBoundedString(value['url'])) return failure('invalid-payload', 'Не указан URL навигации.')
      if ((operation === 'click' || operation === 'fill' || operation === 'select' || operation === 'press' || operation === 'download' || operation === 'upload') && (!asBoundedString(value['pageRef']) || !asBoundedString(value['elementRef']))) return failure('invalid-payload', 'Нужны pageRef и elementRef; CSS selector запрещён.')
      if (operation === 'upload' && !asBoundedString(value['artifactRef'])) return failure('invalid-payload', 'Upload требует разрешённый artifactRef.')
      const expectedRevision = operation === 'create' || operation === 'status' ? 0 : asNonNegativeInteger(value['expectedRevision'])
      if (expectedRevision === null) return failure('invalid-payload', 'Некорректная page revision.')
      const correlationId = value['correlationId'] === undefined ? requestId : asBoundedString(value['correlationId'])
      if (correlationId === null) return failure('invalid-payload', 'Некорректный correlation id.')
      const dispatchBrowser = () => accepted(client.send({ agenticBrowserSession: { schemaVersion: 1, requestId, ownerScope, operation, payload: Buffer.from(JSON.stringify(json), 'utf8'), expectedRevision, idempotencyKey, correlationId } }))
      if (operation === 'adopt') {
        if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(ownerScope)) return failure('invalid-payload', 'Некорректный чат для передачи вкладки.')
        return chatOperation(chats.open(ownerScope), log, chat =>
          !chat || chat.archived ? failure('invalid-payload', 'Чат для передачи вкладки не найден.') : dispatchBrowser())
      }
      return dispatchBrowser()
    }

    case 'automation.listSchedules': {
      const value = asRecord(payload)
      const ownerScope = asBoundedString(value['ownerScope'])
      const limit = value['limit'] === undefined ? 0 : asBoundedNumber(value['limit'], 256)
      if (ownerScope === null || limit === null) {
        return failure('invalid-payload', 'Некорректный запрос списка расписаний.')
      }
      return accepted(client.send({ listAutomationSchedules: { ownerScope, limit } }))
    }

    case 'automation.saveSchedule': {
      const value = asRecord(payload)
      const scheduleId = asBoundedString(value['scheduleId'])
      const definitionId = asBoundedString(value['definitionId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const revision = value['revision']
      const hour = value['hour']
      const minute = value['minute']
      const timezoneMinutes = value['timezoneMinutes']
      const missedGraceMs = value['missedGraceMs']
      const enabled = value['enabled']
      const presetId = value['presetId'] === undefined ? '' : asBoundedString(value['presetId'])
      const presetRevision = value['presetRevision'] === undefined ? 0 : asBoundedNumber(value['presetRevision'], Number.MAX_SAFE_INTEGER)
      const presetContentHash = value['presetContentHash'] === undefined ? '' : asBoundedString(value['presetContentHash'])
      const workspacePath = value['workspacePath'] === undefined ? '' : asBoundedString(value['workspacePath'])
      const chatMode = value['chatMode'] === undefined ? '' : value['chatMode']
      const validInteger = (input: unknown): input is number =>
        typeof input === 'number' && Number.isSafeInteger(input)
      if (
        scheduleId === null ||
        definitionId === null ||
        ownerScope === null ||
        !validInteger(revision) ||
        revision <= 0 ||
        !validInteger(hour) ||
        hour < 0 ||
        hour > 23 ||
        !validInteger(minute) ||
        minute < 0 ||
        minute > 59 ||
        !validInteger(timezoneMinutes) ||
        timezoneMinutes < -1439 ||
        timezoneMinutes > 1439 ||
        !validInteger(missedGraceMs) ||
        missedGraceMs < 0 ||
        missedGraceMs > 86_400_000 ||
        typeof enabled !== 'boolean'
        || presetId === null || presetRevision === null || presetContentHash === null || workspacePath === null
        || (chatMode !== '' && chatMode !== 'new_per_run' && chatMode !== 'shared')
        || (presetId !== '' && (presetRevision <= 0 || presetContentHash === ''))
      ) {
        return failure('invalid-payload', 'Некорректная политика расписания.')
      }
      return accepted(
        client.send({
          saveAutomationSchedule: {
            scheduleId,
            definitionId,
            revision,
            ownerScope,
            hour,
            minute,
            timezoneMinutes,
            missedGraceMs,
            enabled,
            presetId,
            presetRevision,
            presetContentHash,
            workspacePath,
            chatMode
          }
        })
      )
    }

    case 'automation.trigger': {
      const value = asRecord(payload)
      const definitionId = asBoundedString(value['definitionId'])
      const ownerScope = asBoundedString(value['ownerScope'])
      const triggerKey = asBoundedString(value['triggerKey'])
      const correlationId = asBoundedString(value['correlationId'])
      const idempotencyKey = asBoundedString(value['idempotencyKey'])
      const inputJson = value['inputJson']
      const revision = value['revision']
      if (
        definitionId === null || ownerScope === null || triggerKey === null ||
        correlationId === null || idempotencyKey === null ||
        typeof inputJson !== 'string' || inputJson.length > 64 * 1024 ||
        typeof revision !== 'number' || !Number.isSafeInteger(revision) || revision <= 0
      ) {
        return failure('invalid-payload', 'Некорректный запуск automation.')
      }
      return accepted(client.send({ triggerAutomation: {
        definitionId, revision, ownerScope, triggerKey, inputJson, correlationId, idempotencyKey
      } }))
    }

    case 'automation.listRuns': {
      const value = asRecord(payload)
      const ownerScope = asBoundedString(value['ownerScope'])
      const definitionId = value['definitionId'] === undefined ? '' : asBoundedString(value['definitionId'])
      const limit = value['limit'] === undefined ? 0 : asBoundedNumber(value['limit'], 256)
      if (ownerScope === null || definitionId === null || limit === null) {
        return failure('invalid-payload', 'Некорректный запрос списка запусков.')
      }
      return accepted(client.send({ listAutomationRuns: { ownerScope, definitionId, limit } }))
    }

    case 'automation.getRun': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      if (runId === null) return failure('invalid-payload', 'Некорректный идентификатор запуска.')
      return accepted(client.send({ getAutomationRun: { runId } }))
    }

    case 'automation.listEvents': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      const limit = value['limit'] === undefined ? 0 : asBoundedNumber(value['limit'], 256)
      const rawAfter = value['afterSequence']
      const afterSequence = rawAfter === undefined
        ? -1
        : typeof rawAfter === 'number' && Number.isSafeInteger(rawAfter) && rawAfter >= -1
          ? rawAfter
          : null
      if (runId === null || limit === null || afterSequence === null) {
        return failure('invalid-payload', 'Некорректный запрос событий automation.')
      }
      return accepted(client.send({ listAutomationEvents: { runId, afterSequence, limit } }))
    }

    case 'automation.cancel': {
      const value = asRecord(payload)
      const runId = asBoundedString(value['runId'])
      if (runId === null) return failure('invalid-payload', 'Некорректный идентификатор запуска.')
      return accepted(client.send({ cancelAutomationRun: { runId } }))
    }

    case 'automation.setScheduleEnabled': {
      const value = asRecord(payload)
      const scheduleId = asBoundedString(value['scheduleId'])
      if (scheduleId === null || typeof value['enabled'] !== 'boolean') {
        return failure('invalid-payload', 'Некорректное состояние расписания.')
      }
      return accepted(client.send({ setAutomationScheduleEnabled: { scheduleId, enabled: value['enabled'] } }))
    }

    case 'automation.deleteSchedule': {
      const scheduleId = asBoundedString(asRecord(payload)['scheduleId'])
      if (scheduleId === null) return failure('invalid-payload', 'Некорректный идентификатор расписания.')
      return accepted(client.send({ deleteAutomationSchedule: { scheduleId } }))
    }
  }
}

/**
 * Входы шаблона: ограниченная карта строк.
 *
 * Ядро всё равно проверит имена и длины по контракту шаблона; здесь
 * отсекается только заведомо неподходящая форма, чтобы в очередь не уходил
 * объект произвольной глубины.
 */
function asWorkflowInputs(value: unknown): { name: string; value: string }[] | null {
  if (value === undefined) return []
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null
  const entries = Object.entries(value as Record<string, unknown>)
  if (entries.length > 16) return null
  const inputs: { name: string; value: string }[] = []
  for (const [name, raw] of entries) {
    const boundedName = asBoundedString(name)
    // Пустое значение допустимо: обязательность входа объявляет шаблон, и
    // отказ по нему должен приходить от ядра с typed-кодом, а не отсюда.
    if (boundedName === null || typeof raw !== 'string' || raw.length > MAX_TEXT_FIELD_CHARS) {
      return null
    }
    inputs.push({ name: boundedName, value: raw })
  }
  return inputs
}

/**
 * Ограниченный список эпизодов для удаления. Ядро всё равно проверит каждый
 * идентификатор; здесь отсекается только заведомый мусор.
 */
function asAmbientEpisodeIds(value: unknown): string[] | null {
  if (value === undefined) return []
  if (!Array.isArray(value) || value.length > 200) return null
  const ids = value.map((entry) => asBoundedString(entry))
  return ids.every((id): id is string => id !== null) ? ids : null
}

/**
 * Шаблоны чёрного списка. Полная проверка (глоб без метасимволов регулярных
 * выражений, лимиты) живёт в контракте 04.1 и выполняется ядром.
 */
function asAmbientPatterns(value: unknown): string[] | null {
  if (value === undefined) return []
  if (!Array.isArray(value) || value.length > 64) return null
  const patterns = value.map((entry) => asBoundedString(entry))
  return patterns.every((pattern): pattern is string => pattern !== null) ? patterns : null
}

/** Окна тишины в минутах суток; полуоткрытые и, возможно, через полночь. */
function asQuietHours(value: unknown): { startMinute: number; endMinute: number }[] | null {
  if (value === undefined) return []
  if (!Array.isArray(value) || value.length > 16) return null
  const windows = value.map((entry) => {
    const record = asRecord(entry)
    const startMinute = record['startMinute']
    const endMinute = record['endMinute']
    if (
      typeof startMinute !== 'number' ||
      typeof endMinute !== 'number' ||
      !Number.isInteger(startMinute) ||
      !Number.isInteger(endMinute) ||
      startMinute < 0 ||
      endMinute < 0 ||
      startMinute >= 1440 ||
      endMinute >= 1440
    ) {
      return null
    }
    return { startMinute, endMinute }
  })
  return windows.every((window): window is { startMinute: number; endMinute: number } => window !== null)
    ? windows
    : null
}

function chatOperation<T>(operation: Promise<T>, log: ShellLog, map: (value: T) => unknown): Promise<unknown> {
  return operation.then(map).catch((error: unknown) => {
    const kind = error instanceof ChatStoreError ? error.kind : 'unknown'
    log('error', 'shell.chat_store_failed', { kind })
    if (error instanceof ChatStoreError && error.kind === 'corrupt') {
      return failure(
        'protocol-error',
        error.recoveryPath
          ? 'Файл чатов повреждён; исходная копия сохранена рядом для восстановления.'
          : 'Файл чатов повреждён; не удалось сохранить копию для восстановления.'
      )
    }
    return failure('protocol-error', 'Не удалось прочитать или сохранить чаты.')
  })
}

function accepted(result: 'queued' | 'queue-full'): unknown {
  return result === 'queued'
    ? { ok: true, value: { accepted: true } }
    : failure('queue-full', 'Очередь команд переполнена, повтори позже.')
}

function failure(code: CommandFailure['code'], message: string): CommandFailure {
  return { ok: false, code, message }
}

function isRendererCommand(value: string): value is RendererCommand {
  return (RENDERER_COMMANDS as readonly string[]).includes(value)
}

function asRecord(value: unknown): Record<string, unknown> {
  return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {}
}

function asBoundedString(value: unknown): string | null {
  if (typeof value !== 'string' || value.length === 0 || value.length > MAX_TEXT_FIELD_CHARS) {
    return null
  }
  return value
}

/**
 * Payload fields have a contract-specific byte limit. They must not go
 * through asBoundedString: that helper is intentionally for identifiers and
 * short text and caps values at 4096 characters before the command-specific
 * limit can be checked.
 */
function asBoundedPayload(value: unknown, maxBytes: number): string | null {
  if (typeof value !== 'string' || value.length === 0 || Buffer.byteLength(value, 'utf8') > maxBytes) {
    return null
  }
  return value
}

function asBoundedStringArray(value: unknown): string[] | null {
  if (!Array.isArray(value) || value.length > 128) return null
  const result: string[] = []
  for (const item of value) {
    const stringValue = asBoundedString(item)
    if (stringValue === null || stringValue.length > 128) return null
    result.push(stringValue)
  }
  return result
}

/**
 * Copies renderer-provided bytes into `.evohime/uploads` of a known workspace.
 *
 * Core file tools only read inside the authorized workspace, so a file picked
 * outside the project has to be staged first. The renderer already holds the
 * bytes through the File API; the main process never reads an arbitrary path it
 * was merely told about. Staged uploads are immutable and ignored by Git.
 */
async function stageComposerAttachments(
  workspaces: WorkspaceService,
  payload: unknown
): Promise<{ ok: true; value: StagedComposerAttachments } | CommandFailure> {
  const record = asRecord(payload)
  const workspacePath = asBoundedString(record['workspacePath'])
  const entries = Array.isArray(record['files']) ? record['files'] : null
  if (
    workspacePath === null
    || entries === null
    || entries.length === 0
    || entries.length > MAX_COMPOSER_ATTACHMENTS
  ) {
    return failure('invalid-payload', 'Нужны файлы для вложения и выбранный проект.')
  }
  const workspace = workspaces
    .list()
    .options.find((option) => option.path.toLowerCase() === workspacePath.toLowerCase())
  if (!workspace) {
    return failure('workspace-unavailable', 'Проект не найден — выбери его заново.')
  }

  const attachments: StagedComposerAttachment[] = []
  const rejected: RejectedComposerAttachment[] = []
  for (const entry of entries) {
    const file = asRecord(entry)
    const requestedName = typeof file['name'] === 'string' ? file['name'] : 'file'
    const data = file['data']
    if (!(data instanceof Uint8Array) || data.byteLength === 0) {
      rejected.push({ name: requestedName, reason: 'Файл пуст или повреждён.' })
      continue
    }
    if (data.byteLength > MAX_COMPOSER_ATTACHMENT_BYTES) {
      rejected.push({ name: requestedName, reason: 'Файл больше 64 МБ.' })
      continue
    }
    const name = safeAttachmentName(requestedName)
    const uploadId = randomUUID()
    const directory = join(workspace.path, '.evohime', 'uploads', 'composer', uploadId)
    try {
      await mkdir(directory, { recursive: true })
      await writeFile(join(directory, name), data)
      attachments.push({
        name,
        relativePath: `uploads/composer/${uploadId}/${name}`,
        sizeBytes: data.byteLength
      })
    } catch {
      rejected.push({ name: requestedName, reason: 'Не удалось скопировать файл в проект.' })
    }
  }
  return { ok: true, value: { attachments, rejected } }
}

/** Reads a bounded image preview only from an attachment staged by the shell. */
/** Read-only owner preview, scoped to the currently selected stored project chat. */
async function previewSourceReference(client: CorePipeClient, workspaces: WorkspaceService, chats: ChatStore, payload: unknown) {
  const value = asRecord(payload)
  const chatId = asBoundedString(value['chatId'])
  const reference = typeof value['reference'] === 'string' ? parseFileReference(value['reference']) : null
  const unavailable = () => failure('workspace-unavailable', 'Файл не найден, недоступен или не относится к открытому проекту.')
  if (!chatId || !reference || client.state.connection !== 'connected') return unavailable()
  try {
    const chat = await chats.open(chatId)
    if (!chat || chat.archived || !chat.workspacePath || workspaces.list().selected !== chat.workspacePath) return unavailable()
    const binding = workspaces.registeredProject(chat.workspacePath)
    if (!binding) return unavailable()
    const result = await workspaces.withRegisteredMembership(binding.projectId, binding.version, binding.identityDigest, async path => {
      if (path !== chat.workspacePath || workspaces.list().selected !== path) return null
      const requestId = randomUUID()
      const logicalPath = 'workspace/' + reference.path
      const preview = await new Promise<{content:string;truncated:boolean} | null>(resolve => {
        let settled = false
        const finish = (output: {content:string;truncated:boolean} | null) => {
          if (settled) return
          settled = true; clearTimeout(timer); client.off('core-event', receive); resolve(output)
        }
        const receive = (event: CoreEvent) => {
          if (event.eventType !== 'workspace.source_preview' || event.sequenceId !== 0) return
          try {
            const response = asRecord(JSON.parse(event.payload))
            if (response['request_id'] !== requestId) return
            const result = asRecord(response['result'])
            if (response['project_id'] !== binding.projectId || response['logical_path'] !== logicalPath ||
              result['status'] !== 'ok' || result['path'] !== reference.path || typeof result['preview'] !== 'string' ||
              result['preview'].length > 200000 || typeof result['truncated'] !== 'boolean') { finish(null); return }
            finish({content:result['preview'],truncated:result['truncated']})
          } catch { /* unrelated invalid response is never used */ }
        }
        const timer = setTimeout(() => finish(null), 8_000)
        client.on('core-event', receive)
        if (!client.sendConnectedOnly({ requestId, revisionSafeWorkspaceFiles:{
          schemaVersion:1, requestId, ownerScope:binding.projectId, operation:'source_preview',
          logicalPath, content:Buffer.alloc(0), expectedHash:binding.identityDigest, idempotencyKey:requestId
        }})) finish(null)
      })
      const current = await chats.open(chatId)
      return current?.workspacePath === path && !current.archived && workspaces.list().selected === path ? preview : null
    })
    return result ? {ok:true as const,value:{...result,path:reference.path}} : unavailable()
  } catch { return unavailable() }
}

async function readComposerAttachmentPreview(
  workspaces: WorkspaceService,
  payload: unknown
): Promise<{ ok: true; value: { dataUrl: string } } | CommandFailure> {
  const record = asRecord(payload)
  const workspacePath = asBoundedString(record['workspacePath'])
  const relativePath = asRelativePath(record['relativePath'])
  if (!workspacePath || !relativePath || !/^uploads\/composer\/[A-Za-z0-9-]{36}\/[^/\\]+$/u.test(relativePath)) {
    return failure('invalid-payload', 'Некорректный путь вложения.')
  }
  const workspace = workspaces.list().options.find((option) => option.path.toLowerCase() === workspacePath.toLowerCase())
  if (!workspace) return failure('workspace-unavailable', 'Проект не найден — выбери его заново.')
  const extension = extname(relativePath).toLowerCase()
  const mimeType = extension === '.png' ? 'image/png'
    : extension === '.jpg' || extension === '.jpeg' ? 'image/jpeg'
      : extension === '.webp' ? 'image/webp' : null
  if (!mimeType) return failure('invalid-payload', 'Для миниатюр поддерживаются PNG, JPEG и WebP.')
  try {
    const uploadsRoot = await realpath(join(workspace.path, '.evohime', 'uploads', 'composer'))
    const target = await realpath(join(workspace.path, '.evohime', ...relativePath.split('/')))
    if (!target.toLowerCase().startsWith(`${uploadsRoot}${sep}`.toLowerCase())) return failure('invalid-payload', 'Путь вложения выходит за пределы каталога загрузок.')
    const metadata = await stat(target)
    if (!metadata.isFile() || metadata.size === 0 || metadata.size > 8 * 1024 * 1024) return failure('invalid-payload', 'Размер изображения превышает лимит миниатюры.')
    const bytes = await readFile(target)
    const validSignature = mimeType === 'image/png' ? bytes.subarray(0, 8).equals(Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]))
      : mimeType === 'image/jpeg' ? bytes.length >= 3 && bytes[0] === 255 && bytes[1] === 216 && bytes[2] === 255
        : bytes.length >= 12 && bytes.toString('ascii', 0, 4) === 'RIFF' && bytes.toString('ascii', 8, 12) === 'WEBP'
    if (!validSignature) return failure('invalid-payload', 'Содержимое файла не соответствует формату изображения.')
    return { ok: true, value: { dataUrl: `data:${mimeType};base64,${bytes.toString('base64')}` } }
  } catch {
    return failure('protocol-error', 'Файл вложения не найден или недоступен.')
  }
}

/** Keeps a user-provided file name as a single safe path segment. */
function safeAttachmentName(value: string): string {
  const base = value.replace(/^.*[\\/]/u, '')
  const cleaned = base
    .replace(/[<>:"/\\|?*\u0000-\u001F]/gu, '_')
    .replace(/[. ]+$/u, '')
    .slice(0, 120)
  if (cleaned.length === 0 || cleaned === '.' || cleaned === '..') return 'file'
  return RESERVED_WINDOWS_NAMES.test(cleaned) ? `_${cleaned}` : cleaned
}

function isSafeSkillId(value: string): boolean {
  return /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(value) && !value.includes('..')
}

function isSafeSkillReference(value: string): boolean {
  return value.length <= 256 && !value.startsWith('/') && !value.startsWith('\\\\') && !value.split(/[\\/]+/u).includes('..')
}

function asGoalToken(value: unknown): string | null {
  const token = asBoundedString(value)
  return token !== null && /^[A-Za-z0-9][A-Za-z0-9._:/-]{0,127}$/u.test(token) ? token : null
}

type GoalCriterionPayload = {
  readonly id: string
  readonly kind: 'manual' | 'gate' | 'workflow_evidence' | 'artifact'
  readonly statement: string
}

function asGoalCriteria(value: unknown): readonly GoalCriterionPayload[] | null {
  if (!Array.isArray(value) || value.length === 0 || value.length > 64) return null
  const criteria = value.map((entry): GoalCriterionPayload | null => {
    const record = asRecord(entry)
    const id = asGoalToken(record['id'])
    const statement = asBoundedString(record['statement'])
    const kind = record['kind'] === 'manual' || record['kind'] === 'gate' || record['kind'] === 'workflow_evidence' || record['kind'] === 'artifact'
      ? record['kind']
      : null
    return id !== null && statement !== null && statement.trim().length > 0 && kind !== null
      ? { id, kind, statement }
      : null
  })
  return criteria.every((criterion): criterion is GoalCriterionPayload => criterion !== null) ? criteria : null
}

function asOptionalGoalBudget(value: unknown): number | null {
  if (value === undefined || value === null || value === 0) return 0
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0 && value <= 0xffffffff ? value : null
}

function asGoalReferenceKind(value: unknown): 'workflow' | 'child' | 'checkpoint' | null {
  return value === 'workflow' || value === 'child' || value === 'checkpoint' ? value : null
}

function asTraceContent(value: unknown): string | null {
  if (typeof value !== 'string' || value.trim().length === 0 || Buffer.byteLength(value, 'utf8') > MAX_TRACE_EXPORT_BYTES) {
    return null
  }
  TRACE_URL_PATTERN.lastIndex = 0
  return TRACE_URL_PATTERN.test(value) || hasUnsafeTraceSensitiveAssignment(value)
    ? null
    : value
}

function hasUnsafeTraceSensitiveAssignment(value: string): boolean {
  TRACE_SENSITIVE_ASSIGNMENT_PATTERN.lastIndex = 0
  for (const match of value.matchAll(TRACE_SENSITIVE_ASSIGNMENT_PATTERN)) {
    const prefix = match[1]
    if (prefix === undefined) return true
    const assignment = match[0].slice(prefix.length).trim().replace(/^["']|["']$/g, '')
    if (assignment !== '[REDACTED]') return true
  }
  return false
}

function asOptionalBoundedString(value: unknown): string | null {
  if (value === undefined || value === '') return ''
  return asBoundedString(value)
}

function asOptionalWorkspacePath(value: unknown): string | null | undefined {
  if (value === null || value === '') return null
  if (typeof value !== 'string' || value.length > MAX_TEXT_FIELD_CHARS) return undefined
  return normalizeWorkspacePath(value) ?? undefined
}

/** Scope kinds Core accepts for memory commands; anything else is refused here. */
function asMemoryScopeKind(value: unknown): string | null {
  return value === 'project' || value === 'task' || value === 'workspace' || value === 'session'
    ? value
    : null
}

/**
 * Bounded batch of memory ids. The main process only forwards; Core still
 * re-checks the approval token, the idempotency key and every id.
 */
function asMemoryIds(value: unknown): readonly string[] | null {
  if (!Array.isArray(value) || value.length === 0 || value.length > 64) return null
  const ids = value.map((entry) => asBoundedString(entry))
  return ids.every((id): id is string => id !== null) ? ids : null
}

function asRetainedStringArray(value: unknown, maxItems: number, maxChars: number): string[] | null {
  if (!Array.isArray(value) || value.length > maxItems) return null
  const items = value.map((entry) => typeof entry === 'string' && entry.length > 0 && entry.length <= maxChars ? entry : null)
  return items.every((item): item is string => item !== null) ? items : null
}

/** The supersession reason is a closed enum, never free text. */
function asSupersessionReason(value: unknown): string | null {
  return value === 'user_choice' || value === 'revalidated' || value === 'expired' || value === 'corrected'
    ? value
    : null
}

function asBoundedNumber(value: unknown, maximum: number): number | null {
  if (value === undefined) return maximum
  return typeof value === 'number' && Number.isInteger(value) && value > 0 && value <= maximum ? value : null
}

function asNonNegativeInteger(value: unknown): number | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : null
}

/** Unlike `asBoundedNumber`, an omitted limit means "let Core apply its own
 * per-command default" (encoded as 0), not "request the maximum". */
function asOptionalLimit(value: unknown, maximum: number): number | null {
  if (value === undefined) return 0
  return typeof value === 'number' && Number.isInteger(value) && value > 0 && value <= maximum ? value : null
}

function asRelativePath(value: unknown): string | null {
  if (typeof value !== 'string' || value.length === 0 || value.length > MAX_TEXT_FIELD_CHARS) return null
  if (value.includes('\\') && value.split('\\').includes('..')) return null
  if (value.includes('/') && value.split('/').includes('..')) return null
  return value
}

function asPermissionMode(value: unknown): 'ask' | 'read_only' | 'full' | null {
  return value === 'ask' || value === 'read_only' || value === 'full' ? value : null
}

function asModelTier(value: unknown): 'free' | 'paid' | null {
  return value === 'free' || value === 'paid' ? value : null
}

function asModelCatalogMode(value: unknown): 'free' | 'paid' | 'hive_catalog' | 'hive_fallback_catalog' | 'literouter_account' | 'literouter_account_cached' | 'literouter_account_refresh' | null {
  return value === 'free' || value === 'paid' || value === 'hive_catalog' || value === 'hive_fallback_catalog' || value === 'literouter_account' || value === 'literouter_account_cached' || value === 'literouter_account_refresh' ? value : null
}

function asFreeAccessProbePolicy(value: unknown): FreeAccessProbePolicy | null {
  return value === 'disabled' || value === 'passive_only' || value === 'on_first_use'
    || value === 'periodic_bounded' || value === 'manual_only' ? value : null
}

function asFreeAccessRoutingMode(value: unknown): FreeAccessRoutingMode | null {
  return value === 'any' || value === 'prefer_free' || value === 'free_only' ? value : null
}

function asProviderKind(value: unknown): ProviderKind | null {
  return typeof value === 'string' && (PROVIDER_KINDS as readonly string[]).includes(value)
    ? (value as ProviderKind)
    : null
}

function asProviderProfileId(value: unknown): ProviderProfileId | null {
  return isProviderProfileId(value) ? value : null
}

function asArguments(value: unknown): string[] | null {
  if (!Array.isArray(value) || value.length > 64) return null
  const args = value.map((item) => asBoundedString(item))
  return args.every((item): item is string => item !== null) ? args : null
}

function asReviewMarkdown(value: unknown): string | null {
  return typeof value === 'string' && value.trim().length > 0 && Buffer.byteLength(value, 'utf8') <= MAX_REVIEW_PLAN_BYTES
    ? value
    : null
}

function asReviewFileNames(value: unknown): readonly string[] | null {
  if (!Array.isArray(value) || value.length === 0 || value.length > 64) return null
  const names = value.map((item) => asBoundedString(item))
  return names.every((name): name is string => name !== null) ? names : null
}

/**
 * Пути проверяемых планов. В отличие от списка имён, пустой список допустим:
 * ревью запускают и по документу, у которого нет файла на диске.
 */
function asReviewSourcePaths(value: unknown): readonly string[] | null {
  if (value === undefined) return []
  if (!Array.isArray(value) || value.length > 64) return null
  const paths = value.map((item) => asBoundedString(item))
  return paths.every((path): path is string => path !== null) ? paths : null
}

function asReviewDestinationPath(value: unknown): string | null {
  return typeof value === 'string' && value.length <= MAX_TEXT_FIELD_CHARS ? value : null
}

function asReviewModels(value: unknown): readonly string[] | null {
  if (!Array.isArray(value) || value.length < 2 || value.length > 8) return null
  const models = value.map((item) => asBoundedString(item))
  if (!models.every((model): model is string => model !== null)) return null
  return new Set(models).size === models.length ? models : null
}

/**
 * `directory` — папка прошлого выбора: планы почти всегда лежат рядом, поэтому
 * диалог открывается там же. Каталог мог быть удалён или переименован, так что
 * недоступный путь просто игнорируется.
 *
 * Пока прошлого выбора нет, Electron открыл бы папку загрузок — планов там не
 * бывает. Поэтому первым делом предлагается рабочая папка, а если в ней есть
 * `docs/plans`, то сразу она.
 *
 * Файлов можно выбрать несколько: ядро принимает один документ, поэтому склейку
 * делает панель — здесь важно лишь, чтобы суммарный размер уже прошёл проверку
 * и пользователь узнал о превышении до запуска ревью.
 */
async function pickReviewPlan(directory: unknown, workspace: string | null): Promise<unknown> {
  const window = BrowserWindow.getFocusedWindow()
  const options: Electron.OpenDialogOptions = {
    properties: ['openFile', 'multiSelections'],
    filters: [{ name: 'Markdown', extensions: ['md'] }]
  }
  const startIn = await firstUsableDirectory([
    directory,
    workspace === null ? null : joinWorkspacePath(workspace, 'docs', 'plans'),
    workspace
  ])
  if (startIn !== null) options.defaultPath = startIn
  const selected = window
    ? await dialog.showOpenDialog(window, options)
    : await dialog.showOpenDialog(options)
  if (selected.canceled || selected.filePaths.length === 0) {
    return { ok: true, value: { cancelled: true, files: [], directory: '' } }
  }
  const files: { fileName: string; sourceMarkdown: string; path: string }[] = []
  let total = 0
  for (const path of selected.filePaths) {
    if (extname(path).toLowerCase() !== '.md') return failure('invalid-payload', 'Нужны Markdown-файлы с расширением .md.')
    const content = await readFile(path, 'utf8')
    total += Buffer.byteLength(content, 'utf8')
    if (total > MAX_REVIEW_PLAN_BYTES) {
      return failure('invalid-payload', 'Выбранные планы в сумме превышают 512 КБ.')
    }
    files.push({ fileName: basename(path), sourceMarkdown: content, path })
  }
  const last = selected.filePaths[selected.filePaths.length - 1] as string
  return { ok: true, value: { cancelled: false, files, directory: dirname(last) } }
}

function joinWorkspacePath(workspace: string, ...parts: string[]): string {
  return /^[A-Za-z]:[\\/]/.test(workspace) || /^\\\\/.test(workspace)
    ? win32.join(workspace, ...parts)
    : join(workspace, ...parts)
}

async function firstUsableDirectory(candidates: readonly unknown[]): Promise<string | null> {
  for (const candidate of candidates) {
    const directory = await usableDirectory(candidate)
    if (directory !== null) return directory
  }
  return null
}

async function usableDirectory(value: unknown): Promise<string | null> {
  const path = asBoundedString(value)
  if (path === null || path.length === 0 || !isAbsolute(path) && !/^[A-Za-z]:[\\/]/.test(path) && !/^\\\\/.test(path)) return null
  try {
    return (await stat(path)).isDirectory() ? path : null
  } catch {
    return null
  }
}
