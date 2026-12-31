import { EventEmitter } from 'node:events'
import { mkdirSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createHash, randomUUID } from 'node:crypto'
import { describe, expect, it, vi } from 'vitest'
import type { BrowserWindow } from 'electron'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import { requestNativeOwnerAdmission, type NativeOwnerRequest } from '../src/main/native-owner-admission'
import { ensurePrivateNativeChatContext } from '../src/main/native-chat-context'

const { show } = vi.hoisted(() => ({ show: vi.fn() }))
vi.mock('electron', () => ({ dialog: { showMessageBox: show } }))
const hash = (s: string) => createHash('sha256').update(s, 'utf8').digest('hex')

function fixture(privateRoot?: string) {
  const chatId = randomUUID()
  const contextPath = privateRoot ? ensurePrivateNativeChatContext(chatId, privateRoot)! : undefined
  const contextDigest = 'b'.repeat(64)
  const input: NativeOwnerRequest = {
    chat_id: chatId, chat_revision: 'f'.repeat(64), task_id: randomUUID(), client_message_id: randomUUID(),
    workspace_path: contextPath ?? 'C:\\project', project_id: privateRoot ? '' : 'shell-project-' + 'a'.repeat(64),
    project_version: privateRoot ? 0 : 1, identity_digest: privateRoot ? '' : contextDigest, prompt: 'Hello',
    ...(privateRoot ? { private_chat_context_id: chatId } : {})
  }
  const scope = {
    schema_version: privateRoot ? 3 : 2, task_id: input.task_id, chat_id: input.chat_id,
    chat_revision: input.chat_revision, chat_sequence: 0, cli_version: '1.6.7',
    client_message_id: input.client_message_id, project_id: privateRoot ? `private-ordinary-chat-${chatId}` : input.project_id,
    project_version: 1, identity_digest: privateRoot ? contextDigest : input.identity_digest, prompt_digest: hash(input.prompt),
    intent_digest: 'c'.repeat(64), executable_path: 'C:\\agy.exe', executable_sha256: 'd'.repeat(64),
    executable_volume: 1, executable_index: '2', canonical_cwd: contextPath ?? 'C:\\project', cwd_volume: 1,
    cwd_index: '3', flat_model: 'gemini-4-carbon-medium', base_model: 'gemini-4-carbon',
    thought_level: 'medium', selected_effort: 'medium', mapping_digest: 'e'.repeat(64),
    native_mode: 'default', authority: 'ambient_windows_user',
    ...(privateRoot ? { authority_context_kind: 'private_ordinary_chat', authority_context_id: chatId,
      authority_context_revision: 1, authority_context_digest: contextDigest } : {})
  }
  const operations: string[] = []
  const client = Object.assign(new EventEmitter(), {
    ownerSessionGeneration: 'owner-generation',
    state: { connection: 'connected', capabilities: ['ordinary_chat_turn_queue', 'ordinary_chat_native_owner_v2',
      ...(privateRoot ? ['ordinary_chat_native_private_context_v1'] : [])] },
    sendConnectedOnly: (message: { requestId: string; remoteConversationChannels: { operation: string } }) => {
      const operation = message.remoteConversationChannels.operation
      operations.push(operation)
      const result = operation.endsWith('hello_v2')
        ? { schema_version: 2, peer_token: randomUUID(), expires_at_ms: Date.now() + 200000 }
        : operation.endsWith('prepare_v2')
          ? { prepare_id: randomUUID(), scope, scope_digest: hash(JSON.stringify(scope)), expires_at_ms: Date.now() + 100000 }
          : operation.endsWith('cancel_v2') ? { state: 'cancelled' } : { state: 'queued', task_id: input.task_id }
      queueMicrotask(() => client.emit('core-event', {
        eventType: 'local_assistant_owner_task.result', sequenceId: 0,
        payload: JSON.stringify({ request_id: message.requestId, accepted: true, result })
      }))
      return true
    }
  })
  const window = { isDestroyed: () => false, isVisible: () => true, isFocused: () => true,
    webContents: { isDestroyed: () => false, mainFrame: {} } } as unknown as BrowserWindow
  const run = (current: () => Promise<boolean> = async () => true,
    stillAllowed: () => boolean = () => true) => requestNativeOwnerAdmission(client as unknown as CorePipeClient,
    'owner-generation', input, () => window, current,
    cwd => cwd === input.workspace_path && stillAllowed())
  return { client, input, operations, run }
}

describe('native owner admission V2', () => {
  it('does not contact a legacy or metadata-only peer', async () => {
    const f = fixture()
    f.client.state.capabilities = ['ordinary_chat_turn_queue', 'antigravity_metadata_probe_v1']
    expect(await f.run()).toBe('rejected')
    expect(f.operations).toEqual([])
  })
  it('requires a native confirmation before committing the prepared scope', async () => {
    const f = fixture()
    show.mockResolvedValueOnce({ response: 0 })
    expect(await f.run()).toBe('rejected')
    expect(f.operations).toEqual(['local_bridge.owner_native_hello_v2', 'local_bridge.owner_native_prepare_v2',
      'local_bridge.owner_native_cancel_v2'])
  })
  it('confirms the exact private context, request and Carbon/Medium mapping before a one-shot commit', async () => {
    const root = join(tmpdir(), `evohime-native-owner-${randomUUID()}`)
    mkdirSync(root)
    const previous = process.env['EVOHIME_DATA_DIR']
    process.env['EVOHIME_DATA_DIR'] = root
    try {
      const f = fixture(root)
      show.mockResolvedValueOnce({ response: 1 })
      expect(await f.run()).toBe('queued')
      expect(f.operations).toEqual(['local_bridge.owner_native_hello_v2', 'local_bridge.owner_native_prepare_v2',
        'local_bridge.owner_native_commit_v2'])
      const dialogOptions = show.mock.calls.at(-1)?.[1] as { detail?: string } | undefined
      const detail = dialogOptions?.detail ?? ''
      expect(detail).toContain('Приватный контекст чата: ')
      expect(detail).toContain(f.input.workspace_path)
      expect(detail).toContain('gemini-4-carbon-medium')
      expect(detail).toContain(f.input.prompt)
    } finally {
      if (previous === undefined) delete process.env['EVOHIME_DATA_DIR']
      else process.env['EVOHIME_DATA_DIR'] = previous
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('cancels a private-context prepare when the full-access mode changes during confirmation', async () => {
    const root = join(tmpdir(), `evohime-native-owner-${randomUUID()}`)
    mkdirSync(root)
    const previous = process.env['EVOHIME_DATA_DIR']
    process.env['EVOHIME_DATA_DIR'] = root
    try {
      const f = fixture(root)
      let allowed = true
      show.mockImplementationOnce(async () => { allowed = false; return { response: 1 } })
      expect(await f.run(async () => true, () => allowed)).toBe('rejected')
      expect(f.operations).toEqual(['local_bridge.owner_native_hello_v2', 'local_bridge.owner_native_prepare_v2',
        'local_bridge.owner_native_cancel_v2'])
    } finally {
      if (previous === undefined) delete process.env['EVOHIME_DATA_DIR']
      else process.env['EVOHIME_DATA_DIR'] = previous
      rmSync(root, { recursive: true, force: true })
    }
  })

  it('commits once after owner approval', async () => {
    const f = fixture()
    show.mockResolvedValueOnce({ response: 1 })
    expect(await f.run()).toBe('queued')
    expect(f.operations).toEqual(['local_bridge.owner_native_hello_v2', 'local_bridge.owner_native_prepare_v2',
      'local_bridge.owner_native_commit_v2'])
  })
  it('cancels the preparation if the current chat changes during confirmation', async () => {
    const f = fixture()
    let current = true
    show.mockImplementationOnce(async () => { current = false; return { response: 1 } })
    expect(await f.run(async () => current)).toBe('rejected')
    expect(f.operations).toEqual(['local_bridge.owner_native_hello_v2', 'local_bridge.owner_native_prepare_v2',
      'local_bridge.owner_native_cancel_v2'])
  })
  it('does not commit across a reconnect during the dialog', async () => {
    const f = fixture()
    show.mockImplementationOnce(async () => { f.client.ownerSessionGeneration = 'new'; return { response: 1 } })
    expect(await f.run()).toBe('rejected')
    expect(f.operations).toHaveLength(2)
  })
})
