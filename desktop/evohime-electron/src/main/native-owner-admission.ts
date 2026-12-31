import { createHash, randomUUID } from 'node:crypto'
import { dialog, type BrowserWindow } from 'electron'
import type { CoreEvent } from '@shared/api'
import type { CorePipeClient } from './ipc/pipe-client'
import { privateNativeChatContextMatches } from './native-chat-context'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const HASH = /^[0-9a-f]{64}$/
const record = (x: unknown): Record<string, unknown> | null =>
  typeof x === 'object' && x !== null && !Array.isArray(x) ? x as Record<string, unknown> : null
const sha = (s: string) => createHash('sha256').update(s, 'utf8').digest('hex')
// Core hashes the serialized NativeScope struct in this field order.
const SCOPE_KEYS = ['schema_version','task_id','chat_id','chat_revision','chat_sequence','cli_version','client_message_id','project_id','project_version',
  'identity_digest','prompt_digest','intent_digest','executable_path','executable_sha256','executable_volume',
  'executable_index','canonical_cwd','cwd_volume','cwd_index','flat_model','base_model','thought_level',
  'selected_effort','mapping_digest','native_mode','authority'] as const
const PRIVATE_CONTEXT_SCOPE_KEYS = ['authority_context_kind','authority_context_id','authority_context_revision','authority_context_digest'] as const

export interface NativeOwnerRequest {
  chat_id: string
  chat_revision: string
  task_id: string
  client_message_id: string
  workspace_path: string
  project_id: string
  project_version: number
  identity_digest: string
  prompt: string
  private_chat_context_id?: string
}

// A committed receipt stays bound to the exact Main window and frame that
// showed the dialog. Reconnects or replacement windows cannot inherit it.
const nativeOwners = new Map<string, { generation: string; window: BrowserWindow; frame: Electron.WebFrameMain }>()
export function nativeOwnerStillPresent(id: string, generation: string, window: BrowserWindow | null): boolean {
  const owner = nativeOwners.get(id)
  return !!owner && owner.generation === generation && owner.window === window && !!window &&
    !window.isDestroyed() && !window.webContents.isDestroyed() && window.webContents.mainFrame === owner.frame
}
export function forgetNativeOwner(id: string): void { nativeOwners.delete(id) }

type Reply = { accepted: boolean; result: Record<string, unknown> | null }
function call(client: CorePipeClient, generation: string, operation: string, payload: unknown): Promise<Reply | null> {
  const live = () => !!generation && client.ownerSessionGeneration === generation &&
    client.state.connection === 'connected' && client.state.capabilities.includes('ordinary_chat_turn_queue') &&
    client.state.capabilities.includes('ordinary_chat_native_owner_v2')
  if (!live()) return Promise.resolve(null)
  const requestId = randomUUID()
  return new Promise(resolve => {
    let done = false
    const finish = (reply: Reply | null) => {
      if (done) return
      done = true
      clearTimeout(timer)
      client.off('core-event', receive)
      client.off('state', onState)
      resolve(reply)
    }
    const onState = () => { if (!live()) finish(null) }
    const receive = (event: CoreEvent) => {
      if (!live()) { finish(null); return }
      if (event.eventType !== 'local_assistant_owner_task.result' || event.sequenceId !== 0 || event.payload.length > 16384) return
      try {
        const body = record(JSON.parse(event.payload))
        if (body?.request_id === requestId) finish({ accepted: body.accepted === true, result: record(body.result) })
      } catch { /* Uncorrelated or malformed replies cannot authorize. */ }
    }
    const timer = setTimeout(() => finish(null), 30_000)
    client.on('core-event', receive)
    client.on('state', onState)
    if (!live() || !client.sendConnectedOnly({ requestId, remoteConversationChannels: {
      schemaVersion: 1, operation, connectionId: 'local-assistant-ordinary-queue',
      expectedVersion: 0, idempotencyKey: requestId, payload: payload === null ? Buffer.alloc(0) : Buffer.from(JSON.stringify(payload), 'utf8')
    } })) finish(null)
  })
}

/** Main owns the dialog and the only commit call. A lost commit reply is unknown.
 * No renderer approval, retry, or generic StartTask can substitute for this path. */
export async function requestNativeOwnerAdmission(
  client: CorePipeClient, generation: string, input: NativeOwnerRequest,
  ownerWindow: () => BrowserWindow | null, chatIsCurrent: () => Promise<boolean>,
  projectStillMatches: (canonicalCwd: string) => boolean
): Promise<'queued' | 'rejected' | 'unknown'> {
  const privateContext = input.private_chat_context_id !== undefined
  const live = () => !!generation && client.ownerSessionGeneration === generation &&
    client.state.connection === 'connected' && client.state.capabilities.includes('ordinary_chat_native_owner_v2') &&
    client.state.capabilities.includes('ordinary_chat_turn_queue') &&
    (!privateContext || client.state.capabilities.includes('ordinary_chat_native_private_context_v1'))
  const window = ownerWindow()
  if (!await chatIsCurrent() || !live() || !window || window.isDestroyed() || window.webContents.isDestroyed() ||
      !window.isVisible() || !window.isFocused()) return 'rejected'
  const frame = window.webContents.mainFrame
  const hello = await call(client, generation, 'local_bridge.owner_native_hello_v2', null)
  const peer = hello?.accepted ? hello.result : null
  if (peer?.schema_version !== 2 || typeof peer.peer_token !== 'string' || !UUID.test(peer.peer_token) ||
      typeof peer.expires_at_ms !== 'number' || !Number.isSafeInteger(peer.expires_at_ms) ||
      peer.expires_at_ms <= Date.now() || peer.expires_at_ms > Date.now() + 300_000 || !live()) return 'rejected'
  const reply = await call(client, generation, 'local_bridge.owner_native_prepare_v2', { ...input, peer_token: peer.peer_token })
  const result = reply?.accepted ? reply.result : null
  const scope = record(result?.scope)
  const expires = result?.expires_at_ms
  const digest = result?.scope_digest
  const prepareId = result?.prepare_id
  const scopeKeys = privateContext ? [...SCOPE_KEYS, ...PRIVATE_CONTEXT_SCOPE_KEYS] : SCOPE_KEYS
  if (!scope || typeof prepareId !== 'string' || !UUID.test(prepareId) ||
      typeof digest !== 'string' || !HASH.test(digest) || typeof expires !== 'number' ||
      !Number.isSafeInteger(expires) || expires <= Date.now() || expires > Date.now() + 120_000 ||
      Object.keys(scope).length !== scopeKeys.length || !scopeKeys.every(key => Object.hasOwn(scope, key)) ||
      scope.schema_version !== (privateContext ? 3 : 2) || scope.task_id !== input.task_id || scope.chat_id !== input.chat_id ||
      !HASH.test(input.chat_revision) || scope.chat_revision !== input.chat_revision ||
      typeof scope.chat_sequence !== 'number' || !Number.isSafeInteger(scope.chat_sequence) || scope.chat_sequence < 0 ||
      (scope.cli_version !== '1.6.5' && scope.cli_version !== '1.6.7') ||
      scope.client_message_id !== input.client_message_id ||
      (input.private_chat_context_id
        ? scope.project_id !== `private-ordinary-chat-${input.private_chat_context_id}` ||
          scope.project_version !== 1 || scope.identity_digest !== scope.authority_context_digest ||
          scope.authority_context_kind !== 'private_ordinary_chat' || scope.authority_context_id !== input.private_chat_context_id
        : scope.project_id !== input.project_id || scope.project_version !== input.project_version ||
          scope.identity_digest !== input.identity_digest) ||
      scope.prompt_digest !== sha(input.prompt) || scope.flat_model !== 'gemini-4-carbon-medium' ||
      scope.base_model !== 'gemini-4-carbon' || scope.thought_level !== 'medium' ||
      scope.selected_effort !== 'medium' || scope.native_mode !== 'default' || scope.authority !== 'ambient_windows_user' ||
      (privateContext && (scope.authority_context_revision !== scope.project_version || typeof scope.authority_context_digest !== 'string' || !HASH.test(scope.authority_context_digest))) ||
      typeof scope.canonical_cwd !== 'string' || typeof scope.executable_path !== 'string' ||
      typeof scope.executable_sha256 !== 'string' || !HASH.test(scope.executable_sha256) ||
      sha(JSON.stringify(Object.fromEntries([...SCOPE_KEYS, ...(privateContext ? PRIVATE_CONTEXT_SCOPE_KEYS : [])].map(key => [key, scope[key]])))) !== digest ||
      !projectStillMatches(scope.canonical_cwd) ||
      (input.private_chat_context_id !== undefined &&
        !privateNativeChatContextMatches(input.private_chat_context_id, scope.canonical_cwd))) return 'rejected'
  const stillOwner = () => live() && ownerWindow() === window && !window.isDestroyed() &&
    !window.webContents.isDestroyed() && window.webContents.mainFrame === frame &&
    window.isVisible() && Date.now() < expires &&
    projectStillMatches(scope.canonical_cwd as string) &&
    (input.private_chat_context_id === undefined ||
      privateNativeChatContextMatches(input.private_chat_context_id, scope.canonical_cwd as string))
  const cancel = async () => {
    if (live()) await call(client, generation, 'local_bridge.owner_native_cancel_v2', {
      prepare_id: prepareId, scope_digest: digest
    })
    return 'rejected' as const
  }
  if (!await chatIsCurrent() || !stillOwner()) return cancel()
  const abort = new AbortController()
  const timer = setTimeout(() => abort.abort(), Math.max(1, expires - Date.now()))
  let approved = false
  try {
    const choice = await dialog.showMessageBox(window, {
      type: 'warning', title: 'Antigravity CLI · один запрос',
      message: 'Разрешить этот запрос от имени вашей учётной записи Windows?',
      detail: 'Нативный агент имеет доступ к файлам, программам и сети вашей учётной записи Windows. ' +
        'Запрос может расходовать лимит Antigravity. Разрешение действует один раз. Автоматический повтор и запасной маршрут запрещены.\n\n' +
        (input.private_chat_context_id ? 'Приватный контекст чата: ' : 'Проект: ') + scope.canonical_cwd + '\nИсполняемый файл: ' + scope.executable_path +
        '\nВерсия CLI: ' + scope.cli_version + '\nSHA-256: ' + scope.executable_sha256 + '\nМодель: ' + scope.flat_model +
        ' / ' + scope.base_model + '\nУровень: medium\nЧат: ' + input.chat_id +
        '\nЗадача: ' + input.task_id + '\nSHA-256 запроса: ' + scope.prompt_digest + '\n\n' + input.prompt,
      buttons: ['Отмена', 'Разрешить один запрос'], defaultId: 0, cancelId: 0, noLink: true, signal: abort.signal
    })
    approved = choice.response === 1
  } catch { approved = false } finally { clearTimeout(timer) }
  if (!approved || !await chatIsCurrent() || !stillOwner()) {
    return cancel()
  }
  const confirmationId = randomUUID()
  nativeOwners.set(confirmationId, { generation, window, frame })
  try {
    const commit = await call(client, generation, 'local_bridge.owner_native_commit_v2', {
      prepare_id: prepareId, scope_digest: digest, confirmation_id: confirmationId, chat_revision: input.chat_revision
    })
    if (commit?.accepted && commit.result?.state === 'queued' && commit.result.task_id === input.task_id) return 'queued'
    nativeOwners.delete(confirmationId)
    return commit && !commit.accepted ? 'rejected' : 'unknown'
  } catch {
    nativeOwners.delete(confirmationId)
    return 'unknown'
  }
}
