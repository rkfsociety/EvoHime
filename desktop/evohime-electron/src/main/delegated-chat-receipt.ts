import type { ChatStore, DelegatedChatSeed } from './chat-store'

/** Only call from the trusted Core response stream, never from renderer input. */
export function parseDelegatedChatReceipt(value: unknown): DelegatedChatSeed | null {
  if (!value || typeof value !== 'object') return null
  const receipt = value as Record<string, unknown>
  if (receipt['dispatch_state'] !== 'dispatched' || !receipt['chat_seed'] || typeof receipt['chat_seed'] !== 'object') return null
  const seed = receipt['chat_seed'] as Record<string, unknown>
  const chatId = seed['chat_id']
  if (typeof chatId !== 'string') return null
  const suffix = chatId.match(/^delegated-chat-([a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12})$/)?.[1]
  if (!suffix || seed['task_id'] !== `delegated-task-${suffix}`
      || seed['client_message_id'] !== `delegated-message-${suffix}`
      || typeof seed['prompt'] !== 'string' || typeof seed['workspace_path'] !== 'string') return null
  return {
    chatId,
    taskId: `delegated-task-${suffix}`,
    clientMessageId: `delegated-message-${suffix}`,
    prompt: seed['prompt'],
    workspacePath: seed['workspace_path']
  }
}

/** Materializes a dispatched child only from Core's authenticated receipt.
 * Redact the seed from subsequent renderer projection/diagnostic events.
 * A failed materialization does not cause a second dispatch.
 */
export async function materializeDelegatedChatReceipt(payload: string, chats: Pick<ChatStore, 'materializeDelegatedChat'> | null): Promise<string> {
  let parsed: unknown
  try { parsed = JSON.parse(payload) } catch { return JSON.stringify({ status: 'invalid_handoff_response' }) }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return JSON.stringify({ status: 'invalid_handoff_response' })
  const value = parsed as Record<string, unknown>
  const seed = parseDelegatedChatReceipt(value)
  const projection = { ...value }
  delete projection['chat_seed']
  // The metadata record may also contain a claimed seed; keep it private in
  // Core, not in the routine renderer projection.
  if (projection['record'] && typeof projection['record'] === 'object' && !Array.isArray(projection['record'])) {
    const record = projection['record'] as Record<string, unknown>
    const launch = record['project_launch']
    if (launch && typeof launch === 'object' && !Array.isArray(launch)) {
      const launchMetadata = { ...launch as Record<string, unknown> }
      delete launchMetadata['seed']
      projection['record'] = { ...record, project_launch: launchMetadata }
    }
  }
  if (!seed) return JSON.stringify(projection)
  try {
    const chat = chats ? await chats.materializeDelegatedChat(seed) : null
    projection['local_chat_materialized'] = Boolean(chat)
    if (chat) projection['local_chat_id'] = chat.id
  } catch {
    projection['local_chat_materialized'] = false
  }
  return JSON.stringify(projection)
}
