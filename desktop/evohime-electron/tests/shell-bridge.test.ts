import { beforeEach, describe, expect, it, vi } from 'vitest'

import type {
  CommandFailure,
  ProviderSummary,
  RendererCommand,
  ShellState
} from '../src/shared/api'
import type { ShellBridgeOptions } from '../src/main/shell-bridge'
import type { ProviderUpdate } from '../src/main/provider-store'
import type { ListenerRuntimeStatus } from '../src/shared/listener-runtime'
import type { OllamaRuntimeStatus } from '../src/shared/ollama-runtime'
import {
  CLIPBOARD_CHANNEL,
  INVOKE_CHANNEL,
  OPEN_EXTERNAL_CHANNEL,
  SET_LOCALE_CHANNEL,
  SET_NOTIFICATION_SOUNDS_CHANNEL,
  SET_THEME_CHANNEL
} from '../src/shared/channels'

/**
 * Regression tests for the only path a renderer has into Core.
 *
 * The bridge must forward exactly the allow-listed commands with validated
 * payloads and refuse everything else. Core still re-validates capability,
 * policy and approval — these tests cover the shell's own narrow surface.
 */

type Handler = (event: unknown, ...args: unknown[]) => unknown

const handlers = new Map<string, Handler>()
const clipboardWrites: string[] = []
const openedUrls: string[] = []
let openDialogResult = { canceled: true, filePaths: [] as string[] }

vi.mock('electron', () => ({
  ipcMain: {
    handle: (channel: string, handler: Handler) => handlers.set(channel, handler),
    on: (channel: string, handler: Handler) => handlers.set(channel, handler)
  },
  clipboard: {
    writeText: (text: string) => clipboardWrites.push(text)
  },
  shell: {
    openExternal: async (url: string) => {
      openedUrls.push(url)
    }
  },
  BrowserWindow: {
    getAllWindows: () => [],
    getFocusedWindow: () => null
  },
  dialog: {
    showOpenDialog: async (options: { defaultPath?: string; title?: string; properties?: string[] }) => {
      dialogOptions.push(options)
      return openDialogResult
    },
    showSaveDialog: async () => ({ canceled: false, filePath: 'G:/evohime-trace.md' })
  }
}))

/** Папки, существующие в тесте: остальные `stat` считает отсутствующими. */
const existingDirectories = new Set<string>()
const dialogOptions: { defaultPath?: string; title?: string; properties?: string[] }[] = []

/** Файлы, которые мост записал на диск через mock fs/promises. */
const writtenFiles: { path: string; data: unknown }[] = []

vi.mock('node:fs/promises', () => ({
  readFile: async () => '',
  writeFile: async (path: string, data: unknown) => {
    writtenFiles.push({ path, data })
  },
  mkdir: async () => undefined,
  stat: async (path: string) => {
    if (!existingDirectories.has(path)) throw new Error('ENOENT')
    return { isDirectory: () => true }
  }
}))

const { registerShellBridge } = await import('../src/main/shell-bridge')

interface SentCommand {
  readonly [key: string]: unknown
}

const sent: SentCommand[] = []
let enqueueResult: 'queued' | 'queue-full' = 'queued'

const fakeState: ShellState = {
  connection: 'connected',
  protocol: { major: 1, minor: 0 },
  capabilities: ['replay'],
  coreVersion: '0.1.0',
  lastSequence: 4,
      reason: null,
      availability: null,
      reconnectAttempts: 0
}

const client = {
  get state(): ShellState {
    return fakeState
  },
  send(command: SentCommand): 'queued' | 'queue-full' {
    sent.push(command)
    return enqueueResult
  },
  requestResync(): 'queued' | 'queue-full' {
    sent.push({ resyncRequest: {} })
    return enqueueResult
  }
}

let providerSummary: ProviderSummary = {
  provider: 'literouter',
  model: '',
  baseUrl: '',
  tier: 'free',
  configured: false,
  hiveApiKeyConfigured: false,
  hiveFallbackApiKeyConfigured: false,
  profiles: emptyProviderProfiles()
}

function emptyProviderProfiles(): ProviderSummary['profiles'] {
  return {
    literouter: { model: '', baseUrl: '', tier: 'free', configured: false },
    openai_compatible: { model: '', baseUrl: '', tier: 'free', configured: false },
    openai_responses: { model: '', baseUrl: '', tier: 'free', configured: false },
    ollama: { model: '', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
  }
}
const providerWrites: ProviderUpdate[] = []
const restarts: boolean[] = []

/** Stands in for the credential store; encryption is covered by its own tests. */
const providers = {
  summary: () => providerSummary,
  save: (update: ProviderUpdate) => {
    providerWrites.push(update)
    providerSummary = {
      provider: update.provider,
      model: update.model,
      baseUrl: update.baseUrl,
      tier: update.tier,
      configured: update.apiKey.length > 0 || providerSummary.configured,
      hiveApiKeyConfigured: providerSummary.hiveApiKeyConfigured,
      hiveFallbackApiKeyConfigured: providerSummary.hiveFallbackApiKeyConfigured,
      profiles: { ...providerSummary.profiles, [update.provider]: { model: update.model, baseUrl: update.baseUrl, tier: update.tier, configured: update.apiKey.length > 0 || providerSummary.profiles[update.provider]?.configured === true } }
    }
    return providerSummary
  },
  saveLiteRouterKey: (name: string, apiKey: string, keyId?: string) => {
    if (apiKey.length === 0 && keyId === undefined) return null
    const existing = providerSummary.liteRouterKeys ?? []
    const id = keyId ?? `key-${existing.length + 1}`
    const keys = existing.some((key) => key.id === id)
      ? existing.map((key) => key.id === id ? { ...key, name: name.trim() || key.name } : key)
      : [...existing, { id, name: name.trim(), selected: true }]
    providerSummary = {
      ...providerSummary,
      configured: true,
      liteRouterKeys: keys.map((key) => ({ ...key, selected: key.id === id }))
    }
    return providerSummary
  },
  selectLiteRouterKey: (keyId: string) => {
    const existing = providerSummary.liteRouterKeys ?? []
    if (!existing.some((key) => key.id === keyId)) return null
    providerSummary = {
      ...providerSummary,
      liteRouterKeys: existing.map((key) => ({ ...key, selected: key.id === keyId }))
    }
    return providerSummary
  },
  removeLiteRouterKey: (keyId: string) => {
    const existing = providerSummary.liteRouterKeys ?? []
    if (!existing.some((key) => key.id === keyId)) return null
    const keys = existing.filter((key) => key.id !== keyId).map((key, index) => ({ ...key, selected: index === 0 }))
    providerSummary = {
      ...providerSummary,
      configured: keys.length > 0 || providerSummary.configured,
      liteRouterKeys: keys
    }
    return providerSummary
  },
  clearKey: () => {
    providerSummary = { ...providerSummary, configured: false }
    return providerSummary
  },
  environment: () => ({ MODEL_PROVIDER: providerSummary.provider }),
  saveHiveApiKey: () => true,
  saveHiveFallbackApiKey: () => true
}

/** Stands in for the chat store; persistence is covered by its own tests. */
const chats = {
  list: () => [],
  create: (workspacePath: string) => ({
    id: 'chat-1',
    workspacePath,
    title: 'Новый чат',
    createdMs: 0,
    updatedMs: 0,
    taskIds: [],
    messages: []
  }),
  open: () => null,
  appendPrompt: () => null,
  remove: () => {}
}

let selectedWorkspace: string | null = null
let workspacePermissionMode: 'ask' | 'read_only' | 'full' = 'ask'
let savedReferenceSelection: {setId:string; version:number; contentHash:string; referenceRootIds:string[]} | undefined

/** Stands in for the workspace service; its own behaviour is tested separately. */
const workspaces = {
  list: () => ({ selected: selectedWorkspace, options: [] }),
  pick: async () => ({ cancelled: true, selection: { selected: null, options: [] } }),
  select: (path: string | null) => {
    if (path !== null) return 'unknown-workspace' as const
    selectedWorkspace = null
    return { selected: null, options: [], permissionMode: 'ask' as const }
  },
  forget: () => ({ selected: null, options: [] }),
  setPermissionMode: () => ({ selected: selectedWorkspace, options: [] }),
  taskReferenceSelection: (path: string) => path === 'C:\\work\\repo' ? savedReferenceSelection : undefined,
  permissionMode: (path: string | null) => path === null ? 'ask' as const : workspacePermissionMode
}

/** The updater is owned by the main process; the bridge only relays to it. */
const updateStatus = { phase: 'idle', blocking: false, message: '', steps: [] }
const updateCalls: string[] = []
const updates = {
  get status() {
    updateCalls.push('status')
    return updateStatus
  },
  check: async () => {
    updateCalls.push('check')
    return updateStatus
  },
  prepare: async () => {
    updateCalls.push('prepare')
    return updateStatus
  },
  restart: () => {
    updateCalls.push('restart')
    return true
  },
  skip: () => {
    updateCalls.push('skip')
    return updateStatus
  }
}

/** Речевой рантайм тоже принадлежит main-процессу; мост только передаёт. */
const listenerRuntimeStatus: ListenerRuntimeStatus = {
  state: 'missing' as const,
  installedVersion: null,
  availableVersion: '2026.08',
  progressPct: 0,
  message: 'Распознавание речи не установлено.',
  missingOptional: [] as readonly string[],
  toolsDirectory: 'C:\\tools\\listener'
}
const listenerCalls: string[] = []
let listenerDownloadStatus = listenerRuntimeStatus
const listenerRuntime = {
  get status() {
    listenerCalls.push('status')
    return listenerRuntimeStatus
  },
  check: async () => {
    listenerCalls.push('check')
    return listenerRuntimeStatus
  },
  download: async () => {
    listenerCalls.push('download')
    return listenerDownloadStatus
  }
}

const ollamaRuntimeStatus: OllamaRuntimeStatus = {
  state: 'missing',
  version: null,
  executablePath: null,
  downloadedBytes: 0,
  totalBytes: null,
  message: 'Ollama не установлена.'
}
const ollamaCalls: string[] = []
const ollamaRuntime = {
  get status() {
    ollamaCalls.push('status')
    return ollamaRuntimeStatus
  },
  check: async () => {
    ollamaCalls.push('check')
    return ollamaRuntimeStatus
  },
  install: async () => {
    ollamaCalls.push('install')
    return ollamaRuntimeStatus
  }
}

function invoke(command: string, payload?: unknown): unknown {
  const handler = handlers.get(INVOKE_CHANNEL)
  if (!handler) {
    throw new Error('invoke channel is not registered')
  }
  return handler({}, command, payload)
}

/** Common bridge fixture; extra options override the defaults (e.g. hiveDaemon). */
function shellBridgeOptions(
  extra: Record<string, unknown> = {}
): Record<string, unknown> {
  return {
    client: client as never,
    workspaces: workspaces as never,
    providers: providers as never,
    codex: {
      getStatus: async () => ({ installed: false, installing: false, loggingIn: false, available: false, loggedIn: false, selectedModel: '', models: [], rateLimits: [], lastUpdatedMs: null, error: null }),
      refresh: async () => ({ installed: false, installing: false, loggingIn: false, available: false, loggedIn: false, selectedModel: '', models: [], rateLimits: [], lastUpdatedMs: null, error: null }),
      install: async () => ({ installed: true, installing: false, loggingIn: false, available: false, loggedIn: false, selectedModel: '', models: [], rateLimits: [], lastUpdatedMs: null, error: null }),
      login: async () => ({ installed: true, installing: false, loggingIn: true, available: false, loggedIn: false, selectedModel: '', models: [], rateLimits: [], lastUpdatedMs: null, error: 'Открыто окно Codex CLI.' }),
      selectModel: async () => ({ installed: false, installing: false, loggingIn: false, available: false, loggedIn: false, selectedModel: '', models: [], rateLimits: [], lastUpdatedMs: null, error: null })
    } as never,
    repair: {
      status: { phase: 'idle', repairId: null, workspacePath: null, baseCommit: null, branch: null, taskId: null, errorCount: 0, repeatedPatterns: 0, summary: '', diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 0 },
      start: async () => ({ phase: 'idle', repairId: null, workspacePath: null, baseCommit: null, branch: null, taskId: null, errorCount: 0, repeatedPatterns: 0, summary: '', diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 0 }),
      cancel: () => ({ phase: 'cancelled', repairId: null, workspacePath: null, baseCommit: null, branch: null, taskId: null, errorCount: 0, repeatedPatterns: 0, summary: '', diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 0 }),
      commit: () => ({ phase: 'idle', repairId: null, workspacePath: null, baseCommit: null, branch: null, taskId: null, errorCount: 0, repeatedPatterns: 0, summary: '', diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 0 }),
      push: () => ({ phase: 'idle', repairId: null, workspacePath: null, baseCommit: null, branch: null, taskId: null, errorCount: 0, repeatedPatterns: 0, summary: '', diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 0 }),
      refreshCi: async () => ({ phase: 'idle', repairId: null, workspacePath: null, baseCommit: null, branch: null, taskId: null, errorCount: 0, repeatedPatterns: 0, summary: '', diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 0 })
    } as never,
    chats: chats as never,
    restartCore: async () => {
      restarts.push(true)
      return true
    },
    updates: updates as never,
    listenerRuntime: listenerRuntime as never,
    ollamaRuntime: ollamaRuntime as never,
    ambientHotkey: () => ({ combination: 'Control+Alt+M', registered: true }),
    setLocale: () => undefined,
    exportDiagnostics: async () => ({ cancelled: false, path: 'C:\\diagnostics.json' }),
    submitDiagnostics: async () => ({ url: 'https://github.com/rkfsociety/EvoHime/issues/2' }),
    log: () => {},
    ...extra
  }
}

beforeEach(() => {
  handlers.clear()
  sent.length = 0
  clipboardWrites.length = 0
  openedUrls.length = 0
  writtenFiles.length = 0
  openDialogResult = { canceled: true, filePaths: [] }
  dialogOptions.length = 0
  enqueueResult = 'queued'
  workspacePermissionMode = 'ask'
  savedReferenceSelection = undefined
  selectedWorkspace = null
  providerSummary = {
    provider: 'literouter',
    model: '',
    baseUrl: '',
    tier: 'free',
    configured: false,
    hiveApiKeyConfigured: false,
    hiveFallbackApiKeyConfigured: false,
    profiles: emptyProviderProfiles()
  }
  providerWrites.length = 0
  restarts.length = 0
  registerShellBridge(shellBridgeOptions() as unknown as ShellBridgeOptions)

  listenerCalls.length = 0
  ollamaCalls.length = 0
  listenerDownloadStatus = listenerRuntimeStatus
})

describe('renderer command surface', () => {
  it('rejects renderer session writes to owner ordinary chats before calling ChatStore', () => {
    const saveSessionSettings = vi.fn(async () => null)
    registerShellBridge(shellBridgeOptions({ chats: { saveSessionSettings } }) as unknown as ShellBridgeOptions)
    const chatId = 'local-assistant-chat-12345678-1234-4234-8234-123456789abc'
    expect(invoke('chat.saveSessionSettings', { chatId, session: { permissionMode: 'full' } }))
      .toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(saveSessionSettings).not.toHaveBeenCalled()
  })

  it('keeps UI-view owner transport private and accepts only a correlated local renderer acknowledgment', () => {
    const operationId = '12345678-1234-4234-8234-123456789abc'
    const viewGeneration = '12345678-1234-4234-8234-123456789abd'
    const payload = { operationId, viewGeneration, target: { view: 'operations' }, outcome: 'applied' }
    expect(invoke('uiView.ack', payload)).toEqual({ ok: true, value: { accepted: false } })
    const event = { sender: {}, senderFrame: {} }
    const ownerAck = vi.fn((sender: unknown, raw: unknown) => sender === event && raw === payload)
    registerShellBridge(shellBridgeOptions({ acknowledgeUiView: ownerAck }) as unknown as ShellBridgeOptions)
    expect(handlers.get(INVOKE_CHANNEL)?.(event, 'uiView.ack', payload)).toEqual({ ok: true, value: { accepted: true } })
    expect(ownerAck).toHaveBeenCalledWith(event, payload)
    for (const operation of ['local_bridge.owner_ui_view_poll', 'local_bridge.owner_ui_view_authorize',
      'local_bridge.owner_ui_view_ack', 'local_bridge.ui_view_request', 'local_bridge.ui_view_receipt']) {
      expect(invoke('core.remoteConversationChannels', {
        operation, connectionId: 'local-assistant-list', payload: JSON.stringify(payload),
        expectedVersion: 1, idempotencyKey: operationId
      })).toMatchObject({ ok: false, code: 'invalid-payload' })
    }
    expect(sent).toHaveLength(0)
  })

  it('keeps snapshot pixel transport private and accepts only local correlated attestation', () => {
    const operationId = '12345678-1234-4234-8234-123456789abc'
    const payload = { operationId, navigationOperationId: '12345678-1234-4234-8234-123456789abd',
      viewGeneration: '12345678-1234-4234-8234-123456789abe', attestationId: '12345678-1234-4234-8234-123456789abf', region: null }
    expect(invoke('uiSnapshot.attest', payload)).toEqual({ ok: true, value: { accepted: false } })
    const event = { sender: {}, senderFrame: {} }
    const ownerAck = vi.fn((sender: unknown, raw: unknown) => sender === event && raw === payload)
    registerShellBridge(shellBridgeOptions({ acknowledgeUiSnapshot: ownerAck }) as unknown as ShellBridgeOptions)
    expect(handlers.get(INVOKE_CHANNEL)?.(event, 'uiSnapshot.attest', payload)).toEqual({ ok: true, value: { accepted: true } })
    expect(ownerAck).toHaveBeenCalledWith(event, payload)
    for (const operation of ['local_bridge.owner_snapshot_poll', 'local_bridge.owner_snapshot_authorize',
      'local_bridge.owner_snapshot_begin', 'local_bridge.owner_snapshot_chunk', 'local_bridge.owner_snapshot_finish',
      'local_bridge.ui_snapshot_request', 'local_bridge.ui_snapshot_receipt']) {
      expect(invoke('core.remoteConversationChannels', {
        operation, connectionId: 'local-assistant-list', payload: JSON.stringify(payload),
        expectedVersion: 1, idempotencyKey: operationId
      })).toMatchObject({ ok: false, code: 'invalid-payload' })
    }
    expect(sent).toHaveLength(0)
  })

  it('retires exact API chat markers before any renderer task start or permission dispatch',async()=>{
    const suffix='12345678-1234-4234-8234-123456789abc'
    const chatId='local-assistant-chat-'+suffix
    const taskId='local-assistant-task-'+suffix
    const clientMessageId='local-assistant-message-'+suffix
    let release!:()=>void
    const blocked=new Promise<void>(resolve=>{release=resolve})
    const fence=vi.fn(async(_ids:readonly string[],forward:()=>unknown)=>{await blocked;return forward()})
    registerShellBridge(shellBridgeOptions({chats:{withOrdinaryManualMutation:fence}}) as unknown as ShellBridgeOptions)
    const result=invoke('core.startTask',{taskId,prompt:'manual retry',workspacePath:'C:\\work\\repo',conversationId:chatId,clientMessageId})
    expect(fence).toHaveBeenCalledWith([chatId],expect.any(Function))
    expect(sent).toHaveLength(0)
    release()
    expect(await result).toMatchObject({ok:true})
    expect(sent.at(-1)).toMatchObject({startTask:{taskId,conversationId:chatId,clientMessageId}})
    // A failed durable retirement must never forward the task.
    const count=sent.length
    registerShellBridge(shellBridgeOptions({chats:{withOrdinaryManualMutation:vi.fn(async()=>{throw new Error('disk failed')})}}) as unknown as ShellBridgeOptions)
    expect(await invoke('core.startTask',{taskId,prompt:'manual retry',workspacePath:'C:\\work\\repo',conversationId:chatId,clientMessageId})).toMatchObject({ok:false,code:'protocol-error'})
    expect(sent).toHaveLength(count)
  })

  it('accepts only local correlated lifecycle readiness and denies all owner/external lifecycle routes on generic bridge',()=>{
    const payload={operationId:'12345678-1234-4234-8234-123456789abc',generation:'12345678-1234-4234-8234-123456789abd',
      chatId:'local-assistant-chat-12345678-1234-4234-8234-123456789abc',phase:'reserve',action:'archive',outcome:'ready'}
    expect(invoke('chatLifecycle.ready',payload)).toEqual({ok:true,value:{accepted:false}})
    const event={sender:{},senderFrame:{}}
    const ack=vi.fn((sender:unknown,raw:unknown)=>sender===event&&raw===payload)
    registerShellBridge(shellBridgeOptions({acknowledgeChatLifecycle:ack}) as unknown as ShellBridgeOptions)
    expect(handlers.get(INVOKE_CHANNEL)?.(event,'chatLifecycle.ready',payload)).toEqual({ok:true,value:{accepted:true}})
    expect(ack).toHaveBeenCalledWith(event,payload)
    for(const operation of ['local_bridge.owner_chat_lifecycle_poll','local_bridge.owner_chat_lifecycle_authorize',
      'local_bridge.owner_chat_lifecycle_ack','local_bridge.owner_chat_lifecycle_reconcile','local_bridge.chat_lifecycle_request','local_bridge.chat_lifecycle_receipt']){
      expect(invoke('core.remoteConversationChannels',{operation,connectionId:'local-assistant-list',payload:JSON.stringify(payload),
        expectedVersion:1,idempotencyKey:payload.operationId})).toMatchObject({ok:false,code:'invalid-payload'})
    }
    expect(sent).toHaveLength(0)
  })

  it('forwards only bounded owner bridge operations with exact request correlation', () => {
    const idempotencyKey='00000000-0000-4000-8000-000000000001'
    const connectionId='local-assistant-00000000-0000-4000-8000-000000000002'
    for(const operation of ['local_bridge.owner_list','local_bridge.owner_proposals','local_bridge.revoke']) {
      const target=(operation.endsWith('owner_list') || operation.endsWith('owner_proposals'))?'local-assistant-list':connectionId
      expect(invoke('core.remoteConversationChannels',{operation,connectionId:target,payload:'',expectedVersion:2,idempotencyKey})).toMatchObject({ok:true})
      expect(sent.at(-1)).toMatchObject({requestId:idempotencyKey,remoteConversationChannels:{operation,connectionId:target,payload:Buffer.alloc(0),expectedVersion:2,idempotencyKey}})
    }
    const payload=JSON.stringify({fingerprint:'a'.repeat(64),project_id:'project-a'})
    expect(invoke('core.remoteConversationChannels',{operation:'local_bridge.approve',connectionId,payload,expectedVersion:1,idempotencyKey})).toMatchObject({ok:true})
    expect(sent.at(-1)).toMatchObject({requestId:idempotencyKey,remoteConversationChannels:{operation:'local_bridge.approve',payload:Buffer.from(payload)}})
    const updatePayload=JSON.stringify({fingerprint:'a'.repeat(64),scope_kind:'project_and_hive_inventory',project_id:'project-a',allow_proposals:false})
    expect(invoke('core.remoteConversationChannels',{operation:'local_bridge.owner_update_scope',connectionId,payload:updatePayload,expectedVersion:2,idempotencyKey})).toMatchObject({ok:true})
    expect(sent.at(-1)).toMatchObject({requestId:idempotencyKey,remoteConversationChannels:{operation:'local_bridge.owner_update_scope',connectionId,payload:Buffer.from(updatePayload),expectedVersion:2,idempotencyKey}})
    const proposalPayload=JSON.stringify({proposal_id:'00000000-0000-4000-8000-000000000003'})
    for(const operation of ['local_bridge.owner_review_proposal','local_bridge.owner_dismiss_proposal']) {
      expect(invoke('core.remoteConversationChannels',{operation,connectionId,payload:proposalPayload,expectedVersion:2,idempotencyKey})).toMatchObject({ok:true})
      expect(sent.at(-1)).toMatchObject({requestId:idempotencyKey,remoteConversationChannels:{operation,connectionId,payload:Buffer.from(proposalPayload),expectedVersion:2,idempotencyKey}})
    }
    const count=sent.length
    for(const operation of ['local_bridge.request','local_bridge.challenge','local_bridge.status','local_bridge.submit_proposal','local_bridge.get_proposal_status','local_bridge.cancel_proposal','local_bridge.approve','local_bridge.owner_update_scope']) {
      expect(invoke('core.remoteConversationChannels',{operation,connectionId,payload:'',idempotencyKey})).toMatchObject({ok:false,code:'invalid-payload'})
    }
    expect(sent).toHaveLength(count)
  })

  it('принимает пустой workspace для независимого repair-run', async () => {
    const start = vi.fn(async () => ({
      phase: 'preparing', repairId: 'repair-1', workspacePath: 'C:\\repair\\repair-1',
      baseCommit: null, branch: 'main', taskId: 'task-1', errorCount: 72,
      repeatedPatterns: 1, summary: 'Готовлю изолированную копию репозитория…',
      diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 1
    }))
    registerShellBridge({
      client: client as never,
      workspaces: workspaces as never,
      providers: providers as never,
      codex: {} as never,
      repair: { start, status: {}, cancel: () => ({}), commit: () => ({}), push: () => ({}), refreshCi: async () => ({}) } as never,
      chats: chats as never,
      restartCore: async () => true,
      updates: updates as never,
      listenerRuntime: listenerRuntime as never,
      ollamaRuntime: ollamaRuntime as never,
      ambientHotkey: () => ({ combination: 'Control+Alt+M', registered: true }),
      setLocale: () => undefined,
      exportDiagnostics: async () => ({ cancelled: false, path: '' }),
      log: () => {}
    })

    await expect(invoke('repair.start', { workspacePath: '', provider: 'codex_cli', model: 'gpt-5.6-sol' })).resolves.toMatchObject({ ok: true })
    expect(start).toHaveBeenCalledWith('', { provider: 'codex_cli', model: 'gpt-5.6-sol' })
  })

  it('не запускает repair-run без явного провайдера и модели', () => {
    expect(invoke('repair.start', { workspacePath: '', provider: 'codex_cli', model: '' })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
    expect(sent).toHaveLength(0)
  })

  it('не запускает repair-run через API-провайдера', () => {
    expect(invoke('repair.start', { workspacePath: '', provider: 'ollama', model: 'qwen3:0.6b' })).toMatchObject({
      ok: false,
      code: 'invalid-payload',
      message: 'Самоисправление доступно только через Codex CLI.'
    })
    expect(sent).toHaveLength(0)
  })

  it('exposes only the documented channels', () => {
    expect([...handlers.keys()].sort()).toEqual(
      [CLIPBOARD_CHANNEL, INVOKE_CHANNEL, OPEN_EXTERNAL_CHANNEL, SET_LOCALE_CHANNEL, SET_NOTIFICATION_SOUNDS_CHANNEL, SET_THEME_CHANNEL].sort()
    )
  })

  it('accepts only a boolean notification preference without invoking Core', () => {
    const setNotificationSounds = vi.fn()
    registerShellBridge(shellBridgeOptions({ setNotificationSounds }) as unknown as ShellBridgeOptions)
    const handler = handlers.get(SET_NOTIFICATION_SOUNDS_CHANNEL)!
    handler(null, false)
    handler(null, true)
    handler(null, 'true')
    handler(null, { enabled: true })
    expect(setNotificationSounds.mock.calls).toEqual([[false], [true]])
    expect(sent).toHaveLength(0)
  })

  it('returns the shell state without touching Core', () => {
    expect(invoke('shell.getState', {})).toEqual({ ok: true, value: fakeState })
    expect(sent).toHaveLength(0)
  })

  it('opens a native project-folder picker without changing the selected workspace', async () => {
    openDialogResult = { canceled: false, filePaths: ['D:\\Projects\\Hive'] }

    await expect(invoke('shell.pickHiveProjectFolder', {})).resolves.toEqual({
      ok: true,
      value: { cancelled: false, path: 'D:\\Projects\\Hive' }
    })
    expect(dialogOptions.at(-1)).toMatchObject({
      title: 'Выбери папку проекта',
      properties: ['openDirectory', 'createDirectory']
    })

    openDialogResult = { canceled: true, filePaths: [] }
    await expect(invoke('shell.pickHiveProjectFolder', {})).resolves.toEqual({
      ok: true,
      value: { cancelled: true, path: '' }
    })
    expect(sent).toHaveLength(0)
  })

  it('stages composer attachments under the uploads directory of a known workspace', async () => {
    registerShellBridge(shellBridgeOptions({
      workspaces: {
        ...workspaces,
        list: () => ({
          selected: 'C:\\work\\repo',
          options: [{ path: 'C:\\work\\repo', available: true, lastUsedMs: 1 }]
        })
      }
    }) as unknown as ShellBridgeOptions)

    const outcome = await invoke('workspace.stageAttachments', {
      workspacePath: 'C:\\work\\repo',
      files: [{ name: 'brief.md', data: new Uint8Array([1, 2, 3]) }]
    })

    expect(outcome).toMatchObject({ ok: true })
    const value = (outcome as { value: { attachments: { name: string; relativePath: string; sizeBytes: number }[]; rejected: unknown[] } }).value
    expect(value.rejected).toEqual([])
    expect(value.attachments[0]).toMatchObject({ name: 'brief.md', sizeBytes: 3 })
    expect(value.attachments[0]?.relativePath).toMatch(/^uploads\/composer\/[^/]+\/brief\.md$/)
    expect(writtenFiles.at(-1)?.path).toContain('C:\\work\\repo\\.evohime\\uploads\\composer')
    expect(sent).toHaveLength(0)
  })

  it('refuses to stage composer attachments for an unknown workspace', async () => {
    await expect(invoke('workspace.stageAttachments', {
      workspacePath: 'C:\\elsewhere',
      files: [{ name: 'brief.md', data: new Uint8Array([1]) }]
    })).resolves.toMatchObject({ ok: false, code: 'workspace-unavailable' })
    expect(writtenFiles).toHaveLength(0)
  })

  it('exports bounded diagnostics through main without forwarding a Core mutation', async () => {
    await expect(invoke('shell.exportDiagnostics', {})).resolves.toEqual({
      ok: true,
      value: { cancelled: false, path: 'C:\\diagnostics.json' }
    })
    expect(sent).toHaveLength(0)
  })

  it('submits diagnostics through the explicit main-process action', async () => {
    await expect(invoke('shell.submitDiagnostics', {})).resolves.toEqual({
      ok: true,
      value: { url: 'https://github.com/rkfsociety/EvoHime/issues/2' }
    })
    expect(sent).toHaveLength(0)
  })

  it('explicitly clears the remembered workspace while rejecting a missing path', () => {
    selectedWorkspace = 'C:\\work'
    expect(invoke('workspace.select', { path: null })).toMatchObject({ok:true,value:{selected:null,permissionMode:'ask'}})
    expect(sent).toContainEqual({ permissionMode: { mode: 'ask' } })
    expect(invoke('workspace.select', {})).toMatchObject({ok:false})
  })

  it('forwards an allow-listed command', () => {
    workspacePermissionMode = 'full'
    const outcome = invoke('core.startTask', {
      taskId: 'task-1',
      prompt: 'сделай',
      workspacePath: 'C:\\work'
    })
    expect(outcome).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([
      { permissionMode: { mode: 'full' } },
      { startTask: { taskId: 'task-1', prompt: 'сделай', workspacePath: 'C:\\work', preferredRouteHint: '', executionKind: 'dialogue', permissionMode: 'full' } }
    ])
  })

  it('forwards the exact Hive project only for the reserved manual Hive conversation', () => {
    const intent = {
      taskId: 'hive-manual-test', prompt: 'Обзор проекта', workspacePath: '',
      conversationId: 'hive-system-chat', clientMessageId: 'manual-msg', preferredRouteHint: 'hive',
      executionKind: 'dialogue', hiveProjectId: 'project-second'
    }
    expect(invoke('core.startTask', intent)).toMatchObject({ ok: true })
    expect(sent.at(-1)?.['startTask']).toMatchObject({
      conversationId: 'hive-system-chat', preferredRouteHint: 'hive', hiveProjectId: 'project-second', workspacePath: ''
    })
    const count = sent.length
    expect(invoke('core.startTask', { ...intent, conversationId: 'ordinary-chat' })).toMatchObject({ ok: false })
    expect(invoke('core.startTask', { ...intent, workspacePath: 'C:/wrong' })).toMatchObject({ ok: false })
    expect(invoke('core.startTask', { ...intent, hiveProjectId: '' })).toMatchObject({ ok: false })
    expect(sent.length).toBe(count)
  })

  it('allows a dialogue task without a project workspace', () => {
    workspacePermissionMode = 'full'
    const outcome = invoke('core.startTask', {
      taskId: 'task-standalone',
      prompt: 'поговори со мной',
      workspacePath: ''
    })

    expect(outcome).toEqual({ ok: true, value: { accepted: true } })
    expect(sent.at(-1)).toEqual({
      startTask: {
        taskId: 'task-standalone',
        prompt: 'поговори со мной',
        workspacePath: '',
        preferredRouteHint: '',
        executionKind: 'dialogue',
        permissionMode: 'ask'
      }
    })
    expect(sent).not.toContainEqual({ permissionMode: { mode: 'full' } })
  })

  it('forwards stable conversation ids and bounded cursor subscriptions', () => {
    expect(invoke('core.startTask', {
      taskId: 'task-conversation',
      prompt: 'продолжай',
      workspacePath: 'C:\\work',
      conversationId: 'conversation-1',
      clientMessageId: 'client-1'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent.at(-1)).toEqual({
      startTask: {
        taskId: 'task-conversation',
        prompt: 'продолжай',
        workspacePath: 'C:\\work',
        preferredRouteHint: '',
        executionKind: 'dialogue',
        permissionMode: 'ask',
        conversationId: 'conversation-1',
        clientMessageId: 'client-1'
      }
    })

    expect(invoke('core.subscribeConversationEvents', {
      conversationId: 'conversation-1',
      afterSequence: 7,
      limit: 50,
      kindsFilter: ['user_message_accepted']
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent.at(-1)).toEqual({
      subscribeConversationEvents: {
        schemaVersion: 1,
        conversationId: 'conversation-1',
        beforeSequence: 0,
        afterSequence: 7,
        useBeforeSequence: false,
        useAfterSequence: true,
        limit: 50,
        kindsFilter: ['user_message_accepted']
      }
    })
  })

  it('forwards bounded TaskCheckpoint reads and explicit actions', () => {
    expect(invoke('core.getTaskCheckpoint', {
      taskId: 'task-1',
      workspacePath: 'C:\\work'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.resolveTaskCheckpoint', {
      taskId: 'task-1',
      workspacePath: 'C:\\work',
      checkpointId: 'checkpoint-1',
      expectedSourceEventSeq: 7,
      action: 'request_resume',
      idempotencyKey: 'checkpoint-action-1'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([
      { getTaskCheckpoint: { taskId: 'task-1', workspacePath: 'C:\\work', maxReplayEvents: 0 } },
      {
        resolveTaskCheckpoint: {
          taskId: 'task-1',
          workspacePath: 'C:\\work',
          checkpointId: 'checkpoint-1',
          expectedSourceEventSeq: 7,
          action: 'request_resume',
          idempotencyKey: 'checkpoint-action-1'
        }
      }
    ])
  })

  it('refuses malformed TaskCheckpoint actions before Core', () => {
    expect(invoke('core.getTaskCheckpoint', { taskId: 'task-1' })).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(invoke('core.resolveTaskCheckpoint', {
      taskId: 'task-1',
      workspacePath: 'C:\\work',
      checkpointId: 'checkpoint-1',
      expectedSourceEventSeq: 7,
      action: 'resume_anyway',
      idempotencyKey: 'checkpoint-action-1'
    })).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(sent).toHaveLength(0)
  })

  it('forwards Codex only for an explicit coding intent', () => {
    const outcome = invoke('core.startTask', {
      taskId: 'task-codex',
      prompt: 'исправь тесты',
      workspacePath: 'C:\\work',
      preferredRouteHint: 'codex_cli',
      executionKind: 'coding'
    })
    expect(outcome).toEqual({ ok: true, value: { accepted: true } })
    expect(sent.at(-1)).toEqual({
      startTask: {
        taskId: 'task-codex',
        prompt: 'исправь тесты',
        workspacePath: 'C:\\work',
        preferredRouteHint: 'codex_cli',
        executionKind: 'coding',
        permissionMode: 'ask'
      }
    })
  })

  it('forwards bounded Files and Git reads without exposing filesystem access', () => {
    expect(invoke('core.listWorkspace', {
      workspacePath: 'C:\\work', relativePath: '.', maxEntries: 20
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.readWorkspaceFile', {
      workspacePath: 'C:\\work', relativePath: 'src\\main.rs'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.gitStatus', { workspacePath: 'C:\\work' })).toEqual({
      ok: true, value: { accepted: true }
    })
    expect(invoke('core.gitDiff', {
      workspacePath: 'C:\\work', relativePath: 'src\\main.rs'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([
      { listWorkspace: { workspacePath: 'C:\\work', relativePath: '.', maxEntries: 20 } },
      { readWorkspaceFile: { workspacePath: 'C:\\work', relativePath: 'src\\main.rs', maxBytes: 512 * 1024 } },
      { gitStatus: { workspacePath: 'C:\\work', maxBytes: 512 * 1024 } },
      { gitDiff: { workspacePath: 'C:\\work', relativePath: 'src\\main.rs', maxBytes: 512 * 1024 } }
    ])
  })

  it('forwards Agent Git Change Sets with an explicit workspace root and bounded payload', () => {
    expect(invoke('core.agentGitChangeSets', {
      operation: 'observe',
      changeSetId: 'set-1',
      workspaceRoot: 'C:\\work',
      payload: '{"run_id":"run-1"}',
      idempotencyKey: 'git-set-1'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent.at(-1)).toEqual({
      agentGitChangeSets: {
        schemaVersion: 1,
        changeSetId: 'set-1',
        operation: 'observe',
        workspaceRoot: 'C:\\work',
        payload: Buffer.from('{"run_id":"run-1"}', 'utf8'),
        expectedVersion: 0,
        idempotencyKey: 'git-set-1'
      }
    })
  })

  it('forwards stage 01.4 receipt listing, verify and export commands with defaulted filters', () => {
    expect(invoke('core.listReceipts', { taskId: 'task-1' })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.verifyReceipts', { taskId: 'task-1', limit: 200 })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.exportReceipts', { destinationPath: 'C:\\export\\bundle' })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([
      { listReceipts: { taskId: 'task-1', runId: '', actionId: '', fromRfc3339: '', toRfc3339: '', limit: 0 } },
      { verifyReceipts: { taskId: 'task-1', runId: '', actionId: '', fromRfc3339: '', toRfc3339: '', limit: 200, trustKeyId: '' } },
      { exportReceipts: { destinationPath: 'C:\\export\\bundle', taskId: '', runId: '', actionId: '', fromRfc3339: '', toRfc3339: '', limit: 0, replace: false } }
    ])
  })

  it('rejects an out-of-range limit or missing export destination', () => {
    expect((invoke('core.verifyReceipts', { limit: 5_000 }) as CommandFailure).code).toBe('invalid-payload')
    expect((invoke('core.exportReceipts', { destinationPath: '' }) as CommandFailure).code).toBe('invalid-payload')
    expect(sent).toHaveLength(0)
  })

  it('does not forward a mode change when the project membership is reserved', () => {
    registerShellBridge(shellBridgeOptions({
      workspaces: {
        ...workspaces,
        setPermissionMode: () => { throw new Error('project-settings-busy') }
      }
    }) as unknown as ShellBridgeOptions)
    expect(invoke('core.setPermissionMode', {mode:'read_only'})).toMatchObject({
      ok:false,code:'protocol-error',message:expect.stringContaining('Не удалось сохранить режим доступа')
    })
    expect(sent).toHaveLength(0)
  })

  it('keeps staged owner write and native update admission out of renderer RPC', () => {
    const connectionId='local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
    const idempotencyKey='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'
    for (const operation of ['local_bridge.owner_write_prepare','local_bridge.owner_write_commit',
      'local_bridge.owner_write_revoke','local_bridge.owner_write_inspect','local_bridge.control_task_submit_write',
      'local_bridge.owner_update_reserve','local_bridge.update_apply']) {
      expect(invoke('core.remoteConversationChannels',{operation,connectionId,idempotencyKey,
        expectedVersion:1,payload:'{}'})).toMatchObject({ok:false,code:'invalid-payload'})
    }
    expect(sent).toHaveLength(0)
  })

  it('forwards policy, diagnostics and backup commands using the canonical proto fields', () => {
    expect(invoke('core.setPermissionMode', { mode: 'read_only' })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.runDoctor', { detailLevel: 1 })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.exportDoctorLogs', { destinationPath: 'C:\\diagnostics.jsonl' })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.createDatabaseBackup', { destinationPath: 'C:\\backup.evohime' })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.prepareDatabaseRestore', { backupPath: 'C:\\backup.evohime' })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.restoreDatabase', { backupPath: 'C:\\backup.evohime', approvalId: 'approval-1' })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.cancelDatabaseOperation', { operationId: 'operation-1' })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toContainEqual({ permissionMode: { mode: 'read_only' } })
    expect(sent).toContainEqual({ runDoctor: { projectId: '', detailLevel: 1 } })
    expect(sent).toContainEqual({ exportDoctorLogs: { destinationPath: 'C:\\diagnostics.jsonl' } })
    expect(sent).toContainEqual({ createDatabaseBackup: { destinationPath: 'C:\\backup.evohime' } })
    expect(sent).toContainEqual({ prepareDatabaseRestore: { backupPath: 'C:\\backup.evohime' } })
    expect(sent).toContainEqual({ restoreDatabase: { backupPath: 'C:\\backup.evohime', approvalId: 'approval-1' } })
    expect(sent).toContainEqual({ cancelDatabaseOperation: { operationId: 'operation-1' } })
  })

  it('forwards provider reference requests without accepting secret fields', () => {
    expect(invoke('core.getModelConfig', {})).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.listModelCatalog', { mode: 'free' })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.listModelCatalog', { mode: 'literouter_account_cached', profile: 'literouter' })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toContainEqual({ modelCatalog: { mode: 'literouter_account_cached', modelId: 'literouter' } })
    expect(invoke('core.listModelCatalog', { mode: 'paid', apiKey: 'secret' })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toContainEqual({ modelConfig: {} })
    expect(sent).toContainEqual({ modelCatalog: { mode: 'free' } })
    expect(sent).toContainEqual({ modelCatalog: { mode: 'paid' } })
  })

  it('requires one-shot cost consent before forwarding a free-access probe', () => {
    providerSummary = {...providerSummary,provider:'openai_compatible',profileId:'openrouter',configured:true}
    expect(invoke('provider.verifyFreeAccess', {
      modelId: 'author/model:free',
      confirmPossibleCost: true
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toContainEqual({
      modelCatalog: {
        mode: 'verify_free_access',
        modelId: 'author/model:free',
        confirmPossibleCost: true
      }
    })

    const rejected = invoke('provider.verifyFreeAccess', {
      modelId: 'author/model:free',
      confirmPossibleCost: false
    }) as CommandFailure
    expect(rejected.ok).toBe(false)
    expect(sent).toHaveLength(1)
  })

  it('never forwards catalog-only RouteMy consent as synthetic inference', () => {
    providerSummary = {...providerSummary,provider:'openai_compatible',profileId:'openrouter',configured:true}
    expect(invoke('provider.verifyCatalogFreeAccess',{modelId:'qwen/qwen4-35b',confirmCatalogCheck:true})).toMatchObject({ok:false,code:'invalid-payload'})
    providerSummary = {...providerSummary,profileId:'rout'}
    expect(invoke('provider.verifyFreeAccess',{modelId:'qwen/qwen4-35b',confirmPossibleCost:true})).toMatchObject({ok:false,code:'invalid-payload'})
    expect(invoke('provider.verifyCatalogFreeAccess',{modelId:'qwen/qwen4-35b',confirmCatalogCheck:false})).toMatchObject({ok:false,code:'invalid-payload'})
    expect(sent).toHaveLength(0)
    expect(invoke('provider.verifyCatalogFreeAccess',{modelId:'qwen/qwen4-35b',confirmCatalogCheck:true})).toEqual({ok:true,value:{accepted:true}})
    expect(sent).toEqual([{modelCatalog:{mode:'verify_free_access_catalog_only',modelId:'qwen/qwen4-35b',provider:'openai_compatible',profileId:'rout',confirmPossibleCost:true}}])
  })

  it('requires the existing persistent consent for automatic RouteMy catalog checks', async () => {
    const payload={provider:'openai_compatible',profileId:'rout',apiKey:'sk-rout-test',model:'qwen/qwen4-35b',
      baseUrl:'https://api.rout.my/v1',tier:'free',freeAccessProbePolicy:'on_first_use'}
    expect(await invoke('provider.save',payload)).toMatchObject({ok:false,code:'invalid-payload'})
    expect(providerWrites).toHaveLength(0)
    expect(await invoke('provider.save',{...payload,acknowledgeProbePossibleCost:true})).toMatchObject({ok:true})
    expect(providerWrites[0]).toMatchObject({profileId:'rout',freeAccessProbePolicy:'on_first_use',acknowledgeProbePossibleCost:true})
    expect(await invoke('provider.save',{...payload,profileId:'deepseek',baseUrl:'https://api.deepseek.com/v1',acknowledgeProbePossibleCost:true})).toMatchObject({ok:false,code:'invalid-payload'})
    expect(providerWrites).toHaveLength(1)
  })

  it('stores a provider key locally and updates Core for new sessions without restarting', async () => {
    const outcome = (await invoke('provider.save', {
      provider: 'literouter',
      apiKey: 'sk-secret-value',
      model: 'deepseek:free',
      baseUrl: 'https://api.literouter.com/v1',
      tier: 'paid'
    })) as { ok: true; value: { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean } }

    expect(outcome.value.summary.configured).toBe(true)
    expect(outcome.value.restarted).toBe(false)
    expect(outcome.value.appliedLive).toBe(true)
    expect(restarts).toHaveLength(0)
    expect(sent).toContainEqual(expect.objectContaining({ updateProviderConfig: expect.any(Object) }))
    // The key belongs to the main process; no Core command may carry it.
    expect(JSON.stringify(sent)).not.toContain('sk-secret-value')
    expect(invoke('provider.get', {})).toMatchObject({
      ok: true,
      value: expect.objectContaining({
        provider: 'literouter',
        model: 'deepseek:free',
        baseUrl: 'https://api.literouter.com/v1',
        tier: 'paid',
        configured: true
      })
    })
  })

  it('saves, selects and removes named LiteRouter keys with live provider updates', async () => {
    const added = (await invoke('provider.saveLiteRouterKey', {
      name: 'Работа',
      apiKey: 'sk-named-work'
    })) as { ok: true; value: { summary: ProviderSummary; appliedLive?: boolean } }
    expect(added.ok).toBe(true)
    expect(added.value.appliedLive).toBe(true)
    expect(added.value.summary.liteRouterKeys?.some((key) => key.name === 'Работа')).toBe(true)
    expect(JSON.stringify(sent)).not.toContain('sk-named-work')
    const keyId = added.value.summary.liteRouterKeys?.find((key) => key.name === 'Работа')?.id
    expect(keyId).toBeDefined()
    const selected = await invoke('provider.selectLiteRouterKey', { keyId })
    expect(selected).toMatchObject({ ok: true })
    const removed = await invoke('provider.removeLiteRouterKey', { keyId })
    expect(removed).toMatchObject({ ok: true })
    expect(invoke('provider.saveLiteRouterKey', { name: '', apiKey: 'sk-bad' })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
  })

  it('stores hive_api_key and hive_fallback_api_key locally and updates Core live without restarting', async () => {
    const mainOutcome = (await invoke('core.setHiveSetting', {
      key: 'hive_api_key',
      value: 'sk-hive-main-secret',
      provider: 'rout'
    })) as { ok: true; value: { accepted: boolean } }

    expect(mainOutcome.ok).toBe(true)
    expect(mainOutcome.value.accepted).toBe(true)

    const fallbackOutcome = (await invoke('core.setHiveSetting', {
      key: 'hive_fallback_api_key',
      value: 'sk-hive-fallback-secret',
      provider: 'openrouter'
    })) as { ok: true; value: { accepted: boolean } }

    expect(fallbackOutcome.ok).toBe(true)
    expect(fallbackOutcome.value.accepted).toBe(true)
    expect(restarts).toHaveLength(0)
    expect(sent.filter((item) => 'updateProviderConfig' in (item as Record<string, unknown>))).toHaveLength(2)
  })

  it('uses the selected compatible vendor settings when saving its key', async () => {
    providerSummary = {
      ...providerSummary,
      compatibleProfiles: {
        groq: {
          model: 'llama-3.3-70b-versatile',
          baseUrl: 'https://api.groq.com/openai/v1',
          tier: 'paid',
          configured: false,
          profileId: 'groq',
          freeAccessProbePolicy: 'manual_only',
          requestPacing: { enabled: true, intervalMs: 1234, freeIntervalMs: 4321 }
        }
      }
    }

    await invoke('provider.save', {
      provider: 'openai_compatible',
      profileId: 'groq',
      apiKey: 'gsk-secret-value',
      model: 'llama-3.3-70b-versatile',
      baseUrl: 'https://api.groq.com/openai/v1',
      tier: 'paid'
    })

    expect(providerWrites).toHaveLength(1)
    expect(providerWrites[0]).toMatchObject({
      provider: 'openai_compatible',
      profileId: 'groq',
      freeAccessProbePolicy: 'manual_only',
      requestPacing: { enabled: true, intervalMs: 1234, freeIntervalMs: 4321 }
    })
  })

  it('saves the first key of a vendor profile that has no stored settings yet', async () => {
    // A vendor profile only reaches the store through its first save, so the
    // summary cannot list it beforehand.
    const outcome = (await invoke('provider.save', {
      provider: 'openai_compatible',
      profileId: 'deepseek',
      apiKey: 'sk-deepseek-secret',
      model: '',
      baseUrl: 'https://api.deepseek.com/v1',
      tier: 'paid'
    })) as { ok: true; value: { summary: ProviderSummary; restarted: boolean } }

    expect(outcome.ok).toBe(true)
    expect(providerWrites).toEqual([
      expect.objectContaining({
        provider: 'openai_compatible',
        profileId: 'deepseek',
        baseUrl: 'https://api.deepseek.com/v1',
        tier: 'paid',
        freeAccessProbePolicy: 'disabled'
      })
    ])
    expect(JSON.stringify(sent)).not.toContain('sk-deepseek-secret')
  })

  it('rejects a provider endpoint that would leak the key over plain http', async () => {
    const outcome = (await invoke('provider.save', {
      provider: 'literouter',
      apiKey: 'sk-secret-value',
      model: '',
      baseUrl: 'http://example.com/v1',
      tier: 'free'
    })) as CommandFailure

    expect(outcome.ok).toBe(false)
    expect(outcome.code).toBe('invalid-payload')
    expect(providerWrites).toHaveLength(0)
    expect(restarts).toHaveLength(0)
  })

  it('rejects an out-of-range request pacing interval before it reaches Core', async () => {
    const outcome = (await invoke('provider.save', {
      provider: 'literouter',
      apiKey: 'sk-secret-value',
      model: '',
      baseUrl: '',
      tier: 'free',
      requestPacing: { enabled: true, intervalMs: -1, freeIntervalMs: 18_948 }
    })) as CommandFailure

    expect(outcome.ok).toBe(false)
    expect(outcome.code).toBe('invalid-payload')
    expect(providerWrites).toHaveLength(0)
  })

  it('forwards a bounded model selection to Core', () => {
    expect(invoke('core.selectModel', { model: 'deepseek:free' })).toEqual({
      ok: true,
      value: { accepted: true }
    })
    expect(sent).toContainEqual({ selectModel: { model: 'deepseek:free' } })

    const rejected = invoke('core.selectModel', { model: 'two words' }) as CommandFailure
    expect(rejected.ok).toBe(false)
    expect(sent).toHaveLength(1)
  })

  it('forwards the Core-owned editor build flow as bounded protobuf payloads', () => {
    const proposal = JSON.stringify({ scope: {}, changes: [] })
    const approved = JSON.stringify({ intent_hash: 'intent-1', changes: [] })
    expect(invoke('core.createProject', {
      projectId: 'project-1', title: 'Editor', workspacePath: 'C:\\work'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.prepareBuild', { projectId: 'project-1', proposalJson: proposal })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.applyApprovedBuild', {
      projectId: 'project-1', runId: 'run-1', taskId: 'task-1', approvedBuildJson: approved
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent[0]).toEqual({ createProject: { projectId: 'project-1', title: 'Editor', workspacePath: 'C:\\work', sourceRef: '' } })
    expect(Buffer.from((sent[1]!.prepareBuild as { proposalJson: Uint8Array }).proposalJson).toString('utf8')).toBe(proposal)
    expect(Buffer.from((sent[2]!.applyApprovedBuild as { approvedBuildJson: Uint8Array }).approvedBuildJson).toString('utf8')).toBe(approved)
  })

  it('bounds Terminal program, arguments and timeout before Core', () => {
    expect(invoke('core.terminalExecute', {
      taskId: 'task-1', workspacePath: 'C:\\work', program: 'git', args: ['status', '--short'], cwd: '', timeoutMs: 30_000
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toContainEqual({ terminalExecute: {
      taskId: 'task-1', workspacePath: 'C:\\work', program: 'git', args: ['status', '--short'], cwd: '', timeoutMs: 30_000, approvalId: ''
    } })
    expect((invoke('core.terminalExecute', {
      taskId: 'task-1', workspacePath: 'C:\\work', program: 'git', args: ['status'], timeoutMs: 30_001
    }) as CommandFailure).code).toBe('invalid-payload')
  })

  it('rejects a command outside the allow-list', () => {
    for (const command of ['core.deleteEverything', 'shell.exec', '__proto__', '']) {
      const outcome = invoke(command, {}) as CommandFailure
      expect(outcome.ok).toBe(false)
      expect(outcome.code).toBe('unknown-command')
    }
    expect(sent).toHaveLength(0)
  })

  it('rejects malformed payloads instead of forwarding them', () => {
    const cases: Array<[RendererCommand, unknown]> = [
      ['core.startTask', { taskId: 'task-1' }],
      ['core.startTask', { taskId: '', prompt: 'p', workspacePath: 'C:\\w' }],
      ['core.startTask', null],
      ['core.stopTask', { taskId: 42 }],
      ['core.resolveApproval', { approvalId: 'a-1' }],
      ['core.resolveApproval', { approvalId: 'a-1', granted: 'yes' }],
      ['core.listWorkspace', { workspacePath: 'C:\\work', relativePath: '..\\secret' }],
      ['core.gitStatus', { workspacePath: 'C:\\work', maxBytes: 0 }]
    ]
    for (const [command, payload] of cases) {
      const outcome = invoke(command, payload) as CommandFailure
      expect(outcome.ok, `${command} ${JSON.stringify(payload)}`).toBe(false)
      expect(outcome.code).toBe('invalid-payload')
    }
    expect(sent).toHaveLength(0)
  })

  it('bounds oversized text fields', () => {
    const outcome = invoke('core.stopTask', { taskId: 'x'.repeat(5_000) }) as CommandFailure
    expect(outcome.code).toBe('invalid-payload')
    expect(sent).toHaveLength(0)
  })

  it('validates large payloads by UTF-8 bytes instead of the short-text limit', () => {
    const body = 'я'.repeat(3_000) // 6000 UTF-8 bytes, but only 3000 JS characters.
    const outcome = invoke('core.remoteConversationChannels', {
      operation: 'save',
      connectionId: 'connection-1',
      payload: body,
      expectedVersion: 0,
      idempotencyKey: 'payload-boundary-1'
    })
    expect(outcome).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toHaveLength(1)
    const command = sent[0]?.['remoteConversationChannels'] as { payload: Buffer }
    expect(command.payload.toString('utf8')).toBe(body)
  })

  it('rejects a payload above its byte contract before forwarding to Core', () => {
    const outcome = invoke('core.remoteConversationChannels', {
      operation: 'save',
      connectionId: 'connection-1',
      payload: 'я'.repeat(262_145),
      expectedVersion: 0,
      idempotencyKey: 'payload-boundary-2'
    }) as CommandFailure
    expect(outcome).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(sent).toHaveLength(0)
  })

  it('surfaces a full queue as a typed failure', () => {
    enqueueResult = 'queue-full'
    const outcome = invoke('core.stopTask', { taskId: 'task-1' }) as CommandFailure
    expect(outcome.ok).toBe(false)
    expect(outcome.code).toBe('queue-full')
  })
})

describe('clipboard and external links', () => {
  it('writes bounded plain text and never reads the clipboard back', async () => {
    const handler = handlers.get(CLIPBOARD_CHANNEL)!
    expect(await handler({}, 'скопируй меня')).toBe(true)
    expect(clipboardWrites).toEqual(['скопируй меня'])

    expect(await handler({}, '')).toBe(false)
    expect(await handler({}, 'x'.repeat(70_000))).toBe(false)
    expect(await handler({}, 42)).toBe(false)
    expect(clipboardWrites).toHaveLength(1)
  })

  it('opens only allow-listed https URLs', async () => {
    const handler = handlers.get(OPEN_EXTERNAL_CHANNEL)!
    expect(await handler({}, 'https://github.com/evohime')).toBe(true)
    expect(await handler({}, 'https://evil.tld/')).toBe(false)
    expect(await handler({}, 'file:///C:/Windows/System32/cmd.exe')).toBe(false)
    expect(await handler({}, 'javascript:alert(1)')).toBe(false)
    expect(openedUrls).toEqual(['https://github.com/evohime'])
  })
})

describe('trace export', () => {
  it('saves large trace content through the native save dialog', async () => {
    const result = await invoke('trace.export', { content: '# trace\n\n' + 'x'.repeat(100_000) })
    expect(result).toEqual({ ok: true, value: { cancelled: false, path: 'G:/evohime-trace.md' } })
    expect(writtenFiles.at(-1)?.data).toEqual(expect.stringContaining('Device ID: unknown\nCore version (at export): unknown'))
  })

  it('rejects unsafe legacy failure payloads before writing a file', () => {
    const result = invoke('trace.export', {
      content: '[1] task.failed task=task-1\n{"error":"https://example.test","prompt":"private context","token":"sk-test"}'
    })
    expect(result).toEqual({
      ok: false,
      code: 'invalid-payload',
      message: 'Трейс пуст, слишком большой или содержит небезопасные данные.'
    })
  })

  it('accepts renderer-redacted sensitive fields without allowing their raw values', async () => {
    const result = await invoke('trace.export', {
      content: '[1] tool.output\n{"prompt":"[REDACTED]","secret":"[REDACTED]","result":"ok"}'
    })
    expect(result).toEqual({ ok: true, value: { cancelled: false, path: 'G:/evohime-trace.md' } })
  })

  it('rejects URLs and sensitive fields anywhere in the trace before writing a file', () => {
    const result = invoke('trace.export', {
      content: '[1] tool.output\n{"url":"https://example.test","prompt":"private context"}'
    })
    expect(result).toEqual({
      ok: false,
      code: 'invalid-payload',
      message: 'Трейс пуст, слишком большой или содержит небезопасные данные.'
    })
  })

  it('rejects non-http URL schemes in trace content too', () => {
    const result = invoke('trace.export', {
      content: '[1] tool.output\n{"url":"file:///C:/private/prompt.txt"}'
    })
    expect(result).toEqual({
      ok: false,
      code: 'invalid-payload',
      message: 'Трейс пуст, слишком большой или содержит небезопасные данные.'
    })
  })
})

describe('source update commands', () => {
  it('relays every update command to the service that owns the run', async () => {
    updateCalls.length = 0

    expect((invoke('update.getStatus', {}) as { ok: boolean }).ok).toBe(true)
    await invoke('update.check', {})
    await invoke('update.prepare', {})
    expect(invoke('update.restart', {})).toEqual({ ok: true, value: { accepted: true } })
    expect((invoke('update.skip', {}) as { ok: boolean }).ok).toBe(true)

    expect(updateCalls).toEqual(['status', 'check', 'prepare', 'restart', 'skip'])
    // Nothing about an update goes to Core: it is a shell-owned operation.
    expect(sent).toHaveLength(0)
  })
})

/**
 * План 01.5. Команды контекста доходят до Core через ту же узкую поверхность:
 * оболочка только валидирует полезную нагрузку, а policy, approval и rate limit
 * Core проверяет заново.
 */
describe('context budget commands', () => {
  it('forwards the read-only context ledger request', () => {
    expect(invoke('core.getContextLedger', { taskId: 'task-1', limit: 20 })).toEqual({
      ok: true,
      value: { accepted: true }
    })
    expect(sent).toEqual([{ getContextLedger: { taskId: 'task-1', limit: 20 } }])
  })

  it('forwards a scratchpad read with its category and status filter', () => {
    invoke('core.listTaskScratchpad', {
      taskId: 'task-1',
      category: 'open_questions',
      status: 'confirmed',
      limit: 50
    })
    expect(sent).toEqual([
      {
        listTaskScratchpad: {
          taskId: 'task-1',
          category: 'open_questions',
          status: 'confirmed',
          limit: 50
        }
      }
    ])
  })

  it('treats an omitted filter as "no filter" rather than a rejected payload', () => {
    expect((invoke('core.listTaskScratchpad', { taskId: 'task-1' }) as { ok: boolean }).ok).toBe(
      true
    )
    expect(sent).toEqual([
      { listTaskScratchpad: { taskId: 'task-1', category: '', status: '', limit: 100 } }
    ])
  })

  it('forwards every mutation command that the plan exposes', () => {
    invoke('core.clearTaskScratchpad', { taskId: 'task-1' })
    invoke('core.summarizeContextNow', { taskId: 'task-1' })
    invoke('core.pinContextItem', { taskId: 'task-1', itemId: 'msg-0002-tool', pinned: true })
    invoke('core.readContextArtifact', { taskId: 'task-1', locator: 'artifact://task-1/abc' })
    expect(sent).toEqual([
      { clearTaskScratchpad: { taskId: 'task-1' } },
      { summarizeContextNow: { taskId: 'task-1' } },
      { pinContextItem: { taskId: 'task-1', itemId: 'msg-0002-tool', pinned: true } },
      { readContextArtifact: { taskId: 'task-1', locator: 'artifact://task-1/abc' } }
    ])
  })

  it('refuses malformed context payloads before they reach Core', () => {
    const rejected = [
      invoke('core.getContextLedger', {}),
      invoke('core.pinContextItem', { taskId: 'task-1', itemId: 'i', pinned: 'yes' }),
      invoke('core.readContextArtifact', { taskId: 'task-1' }),
      invoke('core.summarizeContextNow', {})
    ]
    for (const outcome of rejected) {
      expect((outcome as CommandFailure).ok).toBe(false)
      expect((outcome as CommandFailure).code).toBe('invalid-payload')
    }
    expect(sent).toHaveLength(0)
  })
})

describe('Agent Skills commands', () => {
  it('forwards bounded metadata and explicit content requests', () => {
    expect(invoke('core.listSkills', { workspacePath: 'C:\\work', limit: 20 })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.loadSkill', { workspacePath: 'C:\\work', skillId: 'reviewer', maxBytes: 4096 })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('core.loadSkillReference', { workspacePath: 'C:\\work', skillId: 'reviewer', reference: 'references/guide.md', maxBytes: 2048 })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([
      { listSkills: { workspacePath: 'C:\\work', limit: 20 } },
      { loadSkill: { workspacePath: 'C:\\work', skillId: 'reviewer', maxBytes: 4096 } },
      { loadSkillReference: { workspacePath: 'C:\\work', skillId: 'reviewer', reference: 'references/guide.md', maxBytes: 2048 } }
    ])
  })

  it('rejects unsafe skill paths before they reach Core', () => {
    expect((invoke('core.loadSkillReference', { workspacePath: 'C:\\work', skillId: '../secret', reference: 'references/guide.md' }) as CommandFailure).ok).toBe(false)
    expect(sent).toHaveLength(0)
  })
})

describe('workspace knowledge commands', () => {
  it('forwards indexing, status and bounded retrieval without filesystem access in renderer', () => {
    invoke('core.indexWorkspace', { workspacePath: 'C:\\work', enableEmbeddings: false })
    invoke('core.rebuildIndex', { workspacePath: 'C:\\work', enableEmbeddings: true })
    invoke('core.getIndexStatus', { workspacePath: 'C:\\work' })
    invoke('core.cancelWorkspaceIndex', { workspacePath: 'C:\\work' })
    invoke('core.searchWorkspaceKnowledge', {
      workspacePath: 'C:\\work',
      query: 'validate_token',
      pathFilter: 'src',
      languageFilter: 'rust',
      hybrid: true
    })
    expect(sent).toEqual([
      { indexWorkspace: { workspacePath: 'C:\\work', enableEmbeddings: false } },
      { rebuildIndex: { workspacePath: 'C:\\work', enableEmbeddings: true } },
      { getIndexStatus: { workspacePath: 'C:\\work' } },
      { cancelWorkspaceIndex: { workspacePath: 'C:\\work' } },
      {
        searchWorkspaceKnowledge: {
          workspacePath: 'C:\\work',
          query: 'validate_token',
          pathFilter: 'src',
          languageFilter: 'rust',
          hybrid: true
        }
      }
    ])
  })

  /**
   * Без подсказки Electron открывает диалог в папке загрузок — планов там не
   * бывает. Порядок предпочтений: прошлый выбор, затем `docs/plans` рабочей
   * папки, затем сама рабочая папка.
   */
  it('opens the plan dialog where plans actually live', async () => {
    dialogOptions.length = 0
    existingDirectories.clear()
    selectedWorkspace = null

    // Ничего не известно — подсказывать нечем.
    await invoke('review.pickPlan', { directory: '' })
    expect(dialogOptions.at(-1)?.defaultPath).toBeUndefined()

    // Рабочая папка есть, отдельной папки планов в ней нет.
    selectedWorkspace = 'C:\\work'
    existingDirectories.add('C:\\work')
    await invoke('review.pickPlan', { directory: '' })
    expect(dialogOptions.at(-1)?.defaultPath).toBe('C:\\work')

    // Появилась docs/plans — она точнее рабочей папки.
    existingDirectories.add('C:\\work\\docs\\plans')
    await invoke('review.pickPlan', { directory: '' })
    expect(dialogOptions.at(-1)?.defaultPath).toBe('C:\\work\\docs\\plans')

    // Прошлый выбор пользователя важнее любых догадок.
    existingDirectories.add('D:\\другие-планы')
    await invoke('review.pickPlan', { directory: 'D:\\другие-планы' })
    expect(dialogOptions.at(-1)?.defaultPath).toBe('D:\\другие-планы')

    // Папку могли удалить или переименовать — тогда работает запасной путь.
    await invoke('review.pickPlan', { directory: 'D:\\удалённая' })
    expect(dialogOptions.at(-1)?.defaultPath).toBe('C:\\work\\docs\\plans')
    selectedWorkspace = null
  })

  it('forwards a plan revision and rejects an empty one', async () => {
    const outcome = await invoke('review.revise', {
      revisionId: 'revision-1',
      reviewId: 'review-1',
      fileName: 'plan.md',
      sourceMarkdown: '# Plan',
      model: 'main'
    })

    expect(outcome).toEqual({ ok: true, value: { accepted: true } })
    // Путь может отсутствовать: план мог прийти перетаскиванием из источника
    // без файловой системы, и правка обязана работать без соседних планов.
    expect(sent).toEqual([{
      revisePlan: { revisionId: 'revision-1', reviewId: 'review-1', fileName: 'plan.md', sourceMarkdown: '# Plan', model: 'main', sourcePath: '' }
    }])

    const empty = await invoke('review.revise', {
      revisionId: 'revision-2',
      reviewId: 'review-1',
      fileName: 'plan.md',
      sourceMarkdown: '   ',
      model: 'main'
    })
    expect((empty as CommandFailure).ok).toBe(false)
    expect(sent).toHaveLength(1)
  })

  // Путь исходного файла — единственное, по чему ядро находит соседние планы:
  // потеряв его в оболочке, правка молча снова станет слепой.
  it('forwards the plan path so the core can read the neighbouring plans', async () => {
    await invoke('review.revise', {
      revisionId: 'revision-3',
      reviewId: 'review-1',
      fileName: '04-7.md',
      sourceMarkdown: '# План',
      model: 'main',
      sourcePath: 'C:/docs/plans/04-7.md'
    })
    expect(sent.at(-1)).toEqual({
      revisePlan: { revisionId: 'revision-3', reviewId: 'review-1', fileName: '04-7.md', sourceMarkdown: '# План', model: 'main', sourcePath: 'C:/docs/plans/04-7.md' }
    })

    await invoke('review.start', {
      reviewId: 'review-2',
      fileName: '04-7.md',
      fileNames: ['04-7.md'],
      sourceMarkdown: '# План',
      reviewerModels: ['one', 'two'],
      synthesisModel: 'main',
      sourcePaths: ['C:/docs/plans/04-7.md']
    })
    expect(sent.at(-1)).toEqual({
      startPlanReview: { reviewId: 'review-2', fileName: '04-7.md', fileNames: ['04-7.md'], sourceMarkdown: '# План', reviewerModels: ['one', 'two'], synthesisModel: 'main', sourcePaths: ['C:/docs/plans/04-7.md'] }
    })
  })

  it('asks where to save a revised plan only when no path was chosen', async () => {
    await invoke('review.saveRevision', { revisionId: 'revision-1', destinationPath: 'C:\plans\plan.md' })
    expect(sent).toEqual([{ saveRevisedPlan: { revisionId: 'revision-1', destinationPath: 'C:\plans\plan.md' } }])

    // Пустой путь — просьба показать диалог сохранения.
    await invoke('review.saveRevision', { revisionId: 'revision-1', destinationPath: '', fileName: 'plan.md' })
    expect(sent.at(-1)).toEqual({ saveRevisedPlan: { revisionId: 'revision-1', destinationPath: 'G:/evohime-trace.md' } })
  })

  it('rejects malformed workspace knowledge payloads', () => {
    const outcomes = [
      invoke('core.indexWorkspace', {}),
      invoke('core.searchWorkspaceKnowledge', { workspacePath: 'C:\\work' }),
      invoke('core.getIndexStatus', {})
    ]
    for (const outcome of outcomes) {
      expect((outcome as CommandFailure).ok).toBe(false)
    }
    expect(sent).toHaveLength(0)
  })
})

describe('listener runtime bridge', () => {
  /** Renderer не считает состояние сам: он показывает ответ main-процесса. */
  it('relays status, check and download to the owning service', async () => {
    expect(await invoke('listener.getRuntimeStatus', {})).toEqual({
      ok: true,
      value: listenerRuntimeStatus
    })
    expect(await invoke('listener.checkRuntime', {})).toEqual({
      ok: true,
      value: listenerRuntimeStatus
    })
    expect(await invoke('listener.downloadRuntime', {})).toEqual({
      ok: true,
      value: listenerRuntimeStatus
    })
    expect(listenerCalls).toEqual(['status', 'check', 'download'])
  })

  it('restarts the listener after a runtime installation succeeds', async () => {
    listenerDownloadStatus = {
      ...listenerRuntimeStatus,
      state: 'ready',
      installedVersion: 'whisper-v1.9.3-r1',
      message: 'Установлена версия whisper-v1.9.3-r1.'
    }

    const outcome = await invoke('listener.downloadRuntime', {})

    expect(outcome).toEqual({ ok: true, value: listenerDownloadStatus })
    expect(restarts).toEqual([true])
  })
})

describe('ollama runtime bridge', () => {
  it('keeps discovery and official installation owned by main', async () => {
    expect(await invoke('ollama.getRuntimeStatus', {})).toEqual({ ok: true, value: ollamaRuntimeStatus })
    expect(await invoke('ollama.checkRuntime', {})).toEqual({ ok: true, value: ollamaRuntimeStatus })
    expect(await invoke('ollama.installRuntime', {})).toEqual({ ok: true, value: ollamaRuntimeStatus })
    expect(ollamaCalls).toEqual(['status', 'check', 'install'])
  })
})

describe('ambient listening bridge', () => {
  /** Оболочка только пересылает: ядро заново проверяет всё, что важно. */
  it('forwards the three-field listening command as one Core command', () => {
    expect(invoke('ambient.setListening', { enabled: true, paused: false, deviceId: 'mic-2' })).toEqual({
      ok: true,
      value: { accepted: true }
    })
    expect(sent).toEqual([
      { setAmbientListening: { enabled: true, paused: false, deviceId: 'mic-2' } }
    ])
  })

  it('refuses a listening command whose fields are not booleans', () => {
    expect(invoke('ambient.setListening', { enabled: 'да', paused: false })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
    expect(sent).toHaveLength(0)
  })

  /**
   * Подтверждение проверяется и здесь, и в ядре. Отправить удаление без него
   * нельзя даже в обход панели.
   */
  it('never forwards an unconfirmed deletion', () => {
    expect(invoke('ambient.deleteTranscripts', { all: true, confirmed: false })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
    expect(invoke('ambient.forgetWindow', { windowMs: 300_000, confirmed: false })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
    expect(sent).toHaveLength(0)
  })

  it('forwards a confirmed deletion and a confirmed forget window', () => {
    invoke('ambient.deleteTranscripts', { episodeIds: ['ep-1'], confirmed: true })
    invoke('ambient.forgetWindow', { windowMs: 300_000, confirmed: true })
    expect(sent).toEqual([
      { deleteAmbientTranscripts: { episodeIds: ['ep-1'], all: false, confirmed: true } },
      { forgetAmbientWindow: { windowMs: 300_000, confirmed: true } }
    ])
  })

  it('forwards the policy whole and refuses a malformed quiet window', () => {
    invoke('ambient.savePolicy', {
      quietHours: [{ startMinute: 1380, endMinute: 420 }],
      blocklistPatterns: ['zoom*.exe'],
      windowTitleBlocklist: [],
      retentionDays: 14
    })
    expect(sent).toEqual([
      {
        saveAmbientPolicy: {
          policy: {
            quietHours: [{ startMinute: 1380, endMinute: 420 }],
            blocklistPatterns: ['zoom*.exe'],
            windowTitleBlocklist: [],
            retentionDays: 14
          }
        }
      }
    ])
    sent.length = 0
    expect(
      invoke('ambient.savePolicy', {
        quietHours: [{ startMinute: 5000, endMinute: 10 }],
        blocklistPatterns: [],
        windowTitleBlocklist: [],
        retentionDays: 14
      })
    ).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(sent).toHaveLength(0)
  })

  it('forwards voice-command listing and a decision, and refuses a nameless one', () => {
    invoke('ambient.listVoiceCommands', {})
    invoke('ambient.resolveVoiceCommand', { commandId: 'voice-1', accepted: true })
    expect(sent).toEqual([
      { listVoiceCommands: { limit: 8 } },
      { resolveVoiceCommand: { commandId: 'voice-1', accepted: true } }
    ])
    sent.length = 0
    expect(invoke('ambient.resolveVoiceCommand', { accepted: true })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
    expect(sent).toHaveLength(0)
  })

  /**
   * Старый вызов без голосовых полей не должен молча их выключать: поля не
   * попадают в сообщение вовсе, и Core подставляет сохранённое значение.
   */
  it('omits the voice fields when the caller did not set them', () => {
    invoke('ambient.savePolicy', {
      quietHours: [],
      blocklistPatterns: [],
      windowTitleBlocklist: [],
      retentionDays: 7
    })
    invoke('ambient.savePolicy', {
      quietHours: [],
      blocklistPatterns: [],
      windowTitleBlocklist: [],
      retentionDays: 7,
      voiceCommands: false,
      voiceCommandsAutorun: true
    })
    expect(sent).toEqual([
      {
        saveAmbientPolicy: {
          policy: {
            quietHours: [],
            blocklistPatterns: [],
            windowTitleBlocklist: [],
            retentionDays: 7
          }
        }
      },
      {
        saveAmbientPolicy: {
          policy: {
            quietHours: [],
            blocklistPatterns: [],
            windowTitleBlocklist: [],
            retentionDays: 7,
            voiceCommands: false,
            voiceCommandsAutorun: true
          }
        }
      }
    ])
  })

  it('reads the status, the episodes, one episode and the policy', () => {
    invoke('ambient.getStatus', {})
    invoke('ambient.listEpisodes', { limit: 10 })
    invoke('ambient.getEpisode', { episodeId: 'ep-1' })
    invoke('ambient.getPolicy', {})
    invoke('ambient.listProposals', { limit: 25 })
    invoke('ambient.resolveProposal', {
      proposalId: 'prop-1',
      accepted: true,
      idempotencyKey: 'idem-1'
    })
    expect(sent).toEqual([
      { getAmbientStatus: {} },
      { listAmbientEpisodes: { sinceMs: 0, limit: 10, cursor: '' } },
      { getAmbientEpisode: { episodeId: 'ep-1' } },
      { getAmbientPolicy: {} },
      { listAmbientProposals: { limit: 25 } },
      {
        resolveAmbientProposal: {
          proposalId: 'prop-1',
          accepted: true,
          idempotencyKey: 'idem-1',
          mute: false
        }
      }
    ])
  })

  /**
   * Принятие создаёт задачу, поэтому запрос без ключа идемпотентности не
   * должен доходить до ядра вовсе: двойной клик породил бы две задачи.
   */
  it('refuses a proposal decision without an idempotency key', () => {
    expect(invoke('ambient.resolveProposal', { proposalId: 'prop-1', accepted: true })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
    expect(sent).toHaveLength(0)
  })

  /** Доступность хоткея знает только main; ядру этот вопрос не задаётся. */
  it('answers the hotkey question without touching Core', () => {
    expect(invoke('ambient.hotkeyStatus', {})).toEqual({
      ok: true,
      value: { combination: 'Control+Alt+M', registered: true }
    })
    expect(sent).toHaveLength(0)
  })
})

describe('agent role profile and human work item IPC contracts', () => {
  // These are bridge contracts, not evidence that an unmounted profile panel
  // is available or that Core has accepted a role or changed permissions.
  const scope = {
    requestId: 'request-1',
    ownerScope: 'agent-role-profiles',
    idempotencyKey: 'key-1'
  }

  it('sends a role profile list as a read request without renderer-supplied data', () => {
    expect(invoke('agentRoleProfiles.list', {
      ...scope,
      raw_prompt: 'private prompt',
      credentials: 'private credential',
      executable_code: 'untrusted code'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([{
      agentRoleProfilesList: {
        schemaVersion: 1, ...scope, operation: 'list',
        payload: Buffer.from('{}'), expectedRevision: 0
      }
    }])
  })

  it('forwards a role start with only the declared identifiers, revision and requested grants', () => {
    const grants = Array.from({ length: 33 }, (_, index) => `grant-${index}`)
    expect(invoke('agentRoleProfiles.start', {
      ...scope, runId: 'run-1', profileId: 'profile-1', revision: 2,
      requestedGrants: [...grants, 17], credentials: 'private credential',
      raw_prompt: 'private prompt', executable_code: 'untrusted code'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([{
      agentRoleProfilesAction: {
        schemaVersion: 1, ...scope, operation: 'start',
        payload: Buffer.from(JSON.stringify({
          run_id: 'run-1', profile_id: 'profile-1', revision: 2,
          requested_grants: grants.slice(0, 32)
        })),
        expectedRevision: 0
      }
    }])
  })

  it('rejects invalid role identifiers and revisions before sending anything', () => {
    for (const payload of [
      { ...scope, profileId: 'profile-1', runId: '', revision: 2 },
      { ...scope, profileId: 'profile-1', runId: 'run-1', revision: 0 },
      { ...scope, profileId: 'profile-1', runId: 'run-1', revision: 2, ownerScope: '' }
    ]) {
      expect(invoke('agentRoleProfiles.start', payload)).toMatchObject({ ok: false, code: 'invalid-payload' })
    }
    expect(sent).toEqual([])
  })

  it('sends human item list and typed answer without attaching approval or credentials', () => {
    const humanScope = { ...scope, ownerScope: 'human-work-items' }
    expect(invoke('humanWorkItems.list', {
      ...humanScope, approval: true, credentials: 'private credential', raw_prompt: 'private prompt'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(invoke('humanWorkItems.submit', {
      ...humanScope, itemId: 'question-1', expectedRevision: 3, response: 'allow',
      approval: true, credentials: 'private credential', raw_prompt: 'private prompt'
    })).toEqual({ ok: true, value: { accepted: true } })
    expect(sent).toEqual([
      { humanWorkItems: {
        schemaVersion: 1, ...humanScope, operation: 'list',
        payload: Buffer.from('{}'), expectedRevision: 0
      } },
      { humanWorkItems: {
        schemaVersion: 1, ...humanScope, operation: 'submit',
        payload: Buffer.from(JSON.stringify({ item_id: 'question-1', response: 'allow' })),
        expectedRevision: 3
      } }
    ])
  })

  it('rejects malformed human answers and invalid revisions without sending commands', () => {
    const valid = { ...scope, ownerScope: 'human-work-items', itemId: 'question-1', expectedRevision: 3, response: 'yes' }
    for (const payload of [
      { ...valid, response: { approval: true } },
      { ...valid, response: '' },
      { ...valid, itemId: '' },
      { ...valid, expectedRevision: -1 }
    ]) {
      expect(invoke('humanWorkItems.submit', payload)).toMatchObject({ ok: false, code: 'invalid-payload' })
    }
    expect(sent).toEqual([])
  })
})

describe('workflow orchestration bridge', () => {
  /**
   * Оболочка только пересылает намерение. Ни граф, ни порядок узлов, ни
   * зависимости здесь не вычисляются: всё это принадлежит ядру.
   */
  it('forwards the six workflow commands unchanged', () => {
    expect(invoke('workflow.listTemplates', {})).toEqual({ ok: true, value: { accepted: true } })
    invoke('workflow.getDefinition', { templateId: 'repository-research' })
    invoke('workflow.start', {
      templateId: 'repository-research',
      workspacePath: 'C:\\work',
      inputs: { question: 'как устроен supervisor' },
      idempotencyKey: 'key-1'
    })
    invoke('workflow.getRun', { runId: 'run-1' })
    invoke('workflow.listEvents', { runId: 'run-1', afterSequence: 3, limit: 50 })
    invoke('workflow.cancel', { runId: 'run-1' })

    expect(sent).toEqual([
      { listWorkflowTemplates: {} },
      { getWorkflowDefinition: { templateId: 'repository-research' } },
      {
        startWorkflow: {
          templateId: 'repository-research',
          taskId: '',
          workspacePath: 'C:\\work',
          inputs: [{ name: 'question', value: 'как устроен supervisor' }],
          idempotencyKey: 'key-1'
        }
      },
      { getWorkflowRun: { runId: 'run-1' } },
      { listWorkflowEvents: { runId: 'run-1', afterSequence: 3, limit: 50 } },
      { cancelWorkflow: { runId: 'run-1' } }
    ])
  })

  /** Запуск без ключа идемпотентности не доходит до ядра. */
  it('refuses a start without an idempotency key or a workspace', () => {
    expect(
      invoke('workflow.start', {
        templateId: 'repository-research',
        workspacePath: 'C:\\work',
        inputs: {}
      })
    ).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(
      invoke('workflow.start', {
        templateId: 'repository-research',
        inputs: {},
        idempotencyKey: 'key-1'
      })
    ).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(sent).toHaveLength(0)
  })

  /**
   * Входы шаблона — плоская карта строк. Вложенный объект или список длиннее
   * лимита не должен уходить в очередь команд.
   */
  it('refuses inputs that are not a bounded flat string map', () => {
    expect(
      invoke('workflow.start', {
        templateId: 'repository-research',
        workspacePath: 'C:\\work',
        inputs: { nested: { evil: true } } as unknown as Record<string, string>,
        idempotencyKey: 'key-1'
      })
    ).toMatchObject({ ok: false, code: 'invalid-payload' })

    const tooMany: Record<string, string> = {}
    for (let index = 0; index < 17; index += 1) tooMany[`field-${index}`] = 'x'
    expect(
      invoke('workflow.start', {
        templateId: 'repository-research',
        workspacePath: 'C:\\work',
        inputs: tooMany,
        idempotencyKey: 'key-1'
      })
    ).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(sent).toHaveLength(0)
  })

  /** Позиция replay не может быть отрицательной сверх `-1` или дробной. */
  it('refuses a malformed replay position or run id', () => {
    expect(
      invoke('workflow.listEvents', { runId: 'run-1', afterSequence: -5 })
    ).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(invoke('workflow.getRun', { runId: '' })).toMatchObject({
      ok: false,
      code: 'invalid-payload'
    })
    expect(invoke('workflow.cancel', {})).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(sent).toHaveLength(0)
  })
})

describe('Core image-generation bridge', () => {
  it('forwards only bounded metadata references and stable job identity', () => {
    const jobId = 'image-job-1'
    expect(invoke('imageGeneration.capability', {})).toMatchObject({ ok: true, value: { accepted: true } })
    const result = invoke('imageGeneration.start', {
      operation: 'edit',
      prompt: 'make this warmer',
      width: 512,
      height: 512,
      count: 1,
      mimeType: 'image/png',
      inputImages: [{ locator: 'artifact://sha256/abc', mimeType: 'image/png', artifactKind: 'image_input' }],
      idempotencyKey: jobId,
      jobId
    })
    expect(result).toMatchObject({ ok: true, value: { accepted: true } })
    const sentImage = sent.at(-1)?.['imageGeneration'] as { jobId: string; payload: Buffer }
    expect(sentImage.jobId).toBe(jobId)
    const payload = JSON.parse(sentImage.payload.toString('utf8')) as Record<string, unknown>
    expect(payload).toMatchObject({ operation: 'edit', mime_type: 'image/png' })
    expect(JSON.stringify(payload)).not.toContain('base64')
    expect(invoke('imageGeneration.get', { jobId })).toMatchObject({ ok: true, value: { accepted: true } })
    expect(invoke('imageGeneration.cancel', { jobId })).toMatchObject({ ok: true, value: { accepted: true } })
  })

  it('rejects paths, mismatched job identity, and oversized prompts before IPC', () => {
    const common = { operation: 'generate', prompt: 'image', width: 128, height: 128, count: 1, mimeType: 'image/png', idempotencyKey: 'job-1', jobId: 'job-2' }
    expect(invoke('imageGeneration.start', common)).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(invoke('imageGeneration.start', { ...common, jobId: 'job-1', prompt: 'x'.repeat(8193) })).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(invoke('imageGeneration.start', { ...common, jobId: 'job-1', inputImages: [{ locator: 'C:\\private\\image.png', mimeType: 'image/png', artifactKind: 'image_input' }] })).toMatchObject({ ok: false, code: 'invalid-payload' })
    expect(sent).toHaveLength(0)
  })
})

describe('Per-chat session isolation bridge (Plan 197.3)', () => {
  it('uses only the trusted stored workspace selection at task start', () => {
    const payload = {
      taskId:'task-refs',prompt:'read',workspacePath:'C:\\work\\repo',
      conversationId:'chat-refs',clientMessageId:'message-refs',preferredRouteHint:'cloud',
      workspaceSelection:{setId:'forged',version:9,contentHash:'b'.repeat(64),referenceRootIds:['wrong']}
    }
    expect(invoke('core.startTask', payload)).toMatchObject({ok:true})
    expect(sent.at(-1)?.['startTask']).not.toHaveProperty('workspaceSelection')
    savedReferenceSelection = {setId:'project-real',version:1,contentHash:'a'.repeat(64),referenceRootIds:['ref-real']}
    expect(invoke('core.startTask', payload)).toMatchObject({ok:true})
    expect(sent.at(-1)?.['startTask']).toMatchObject({workspaceSelection:savedReferenceSelection})
    const count = sent.length
    expect(invoke('core.startTask', {...payload, preferredRouteHint:'codex_cli', executionKind:'coding'})).toMatchObject({ok:false})
    expect(sent.slice(count).some(command => command['startTask'])).toBe(false)
  })

  it('forwards per-chat provider, profileId, model, permissionMode, and isolationMode in core.startTask and core.listModelCatalog', () => {
    const startOutcome = invoke('core.startTask', {
      taskId: 'task-session-1',
      prompt: 'check files',
      workspacePath: '',
      provider: 'openai_compatible',
      profileId: 'openrouter',
      model: 'qwen/qwen3-coder:free',
      permissionMode: 'read_only',
      isolationMode: 'isolated_worktree'
    })
    expect(startOutcome).toMatchObject({ ok: true, value: { accepted: true } })
    expect(sent.at(-1)?.['startTask']).toMatchObject({
      taskId: 'task-session-1',
      provider: 'openai_compatible',
      profileId: 'openrouter',
      model: 'qwen/qwen3-coder:free',
      permissionMode: 'read_only',
      isolationMode: 'isolated_worktree'
    })

    const catalogOutcome = invoke('core.listModelCatalog', {
      mode: 'free',
      provider: 'openai_compatible',
      profileId: 'openrouter'
    })
    expect(catalogOutcome).toMatchObject({ ok: true, value: { accepted: true } })
    expect(sent.at(-1)?.['modelCatalog']).toMatchObject({
      mode: 'free',
      provider: 'openai_compatible',
      profileId: 'openrouter'
    })
  })
})

describe('hive.getCityMap (direct daemon client, plan 199.3)', () => {
  it('без hiveDaemon отвечает protocol-error', async () => {
    const result = await invoke('hive.getCityMap', {}) as { ok: boolean; code?: string }
    expect(result.ok).toBe(false)
    expect(result.code).toBe('protocol-error')
  })

  it('с hiveDaemon отдаёт снапшот как ok-значение', async () => {
    const snapshot = {
      schema_version: 1,
      generated_at_ms: 1_700_000_000_000,
      revision_hash: 'd'.repeat(32),
      capital: { id: 'capital-evohime' },
      satellites: []
    }
    registerShellBridge(shellBridgeOptions({
      hiveDaemon: {
        getCityMap: async () => ({ available: true as const, snapshot })
      }
    }) as unknown as ShellBridgeOptions)
    const result = await invoke('hive.getCityMap', {}) as { ok: boolean; value?: unknown }
    expect(result).toEqual({ ok: true, value: { available: true, snapshot } })
  })

  it('отказ клиента демона деградирует до unavailable, а не до ошибки', async () => {
    registerShellBridge(shellBridgeOptions({
      hiveDaemon: {
        getCityMap: async () => {
          throw new Error('ECONNREFUSED')
        }
      }
    }) as unknown as ShellBridgeOptions)
    const result = await invoke('hive.getCityMap', {}) as { ok: boolean; value?: unknown }
    expect(result).toEqual({ ok: true, value: { available: false, snapshot: null } })
  })
})

describe('typed browser bridge', () => {
  it('preserves trusted owner and zero revision', async () => {
    const common = { requestId: 'browser-1', ownerScope: 'chat-1', idempotencyKey: 'key-1' }
    expect(await invoke('agenticBrowserSession.status', common)).toMatchObject({ ok: true })
    expect(sent.at(-1)).toMatchObject({ agenticBrowserSession: { ownerScope: 'chat-1', operation: 'status', expectedRevision: 0 } })
    expect(await invoke('agenticBrowserSession.takeControl', { ...common, sessionId: 'session-1', expectedRevision: 0 })).toMatchObject({ ok: true })
    expect(sent.at(-1)).toMatchObject({ agenticBrowserSession: { ownerScope: 'chat-1', operation: 'take_control', expectedRevision: 0 } })
  })
})
