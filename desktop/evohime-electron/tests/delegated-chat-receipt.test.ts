import { describe, expect, it, vi } from 'vitest'
import { materializeDelegatedChatReceipt, parseDelegatedChatReceipt } from '../src/main/delegated-chat-receipt'

const suffix = '12345678-1234-4123-8123-123456789abc'
const seed = {
  chat_id: `delegated-chat-${suffix}`,
  task_id: `delegated-task-${suffix}`,
  client_message_id: `delegated-message-${suffix}`,
  workspace_path: 'C:/registered/project',
  prompt: 'Review project'
}
const receipt = { handoff_id: 'handoff', status: 'project_chat_dispatched', dispatch_state: 'dispatched', chat_seed: seed }

describe('trusted delegated chat receipt', () => {
  it('does not materialize a claim or mismatched reserved identifiers', () => {
    expect(parseDelegatedChatReceipt({ ...receipt, dispatch_state: 'claimed' })).toBeNull()
    expect(parseDelegatedChatReceipt({ ...receipt, chat_seed: { ...seed, task_id: 'other' } })).toBeNull()
    expect(parseDelegatedChatReceipt({ ...receipt, chat_seed: { ...seed, chat_id: 'ordinary-chat' } })).toBeNull()
  })

  it('materializes the exact Core child and strips seed text from general renderer projection', async () => {
    const materialize = vi.fn(async () => ({ id: seed.chat_id }) as Awaited<ReturnType<import('../src/main/chat-store').ChatStore['materializeDelegatedChat']>>)
    const result = JSON.parse(await materializeDelegatedChatReceipt(JSON.stringify({
      ...receipt, record: { project_launch: { seed, dispatch_state: 'dispatched' } }
    }), { materializeDelegatedChat: materialize }))
    expect(materialize).toHaveBeenCalledWith({
      chatId: seed.chat_id, taskId: seed.task_id, clientMessageId: seed.client_message_id,
      workspacePath: seed.workspace_path, prompt: seed.prompt
    })
    expect(result.local_chat_id).toBe(seed.chat_id)
    expect(result.local_chat_materialized).toBe(true)
    expect(result.chat_seed).toBeUndefined()
    expect(result.record.project_launch.seed).toBeUndefined()
  })

  it('reports projection failure without claiming a local chat or creating a new task', async () => {
    const result = JSON.parse(await materializeDelegatedChatReceipt(JSON.stringify(receipt), null))
    expect(result.local_chat_materialized).toBe(false)
    expect(result.local_chat_id).toBeUndefined()
    expect(result.chat_seed).toBeUndefined()
  })
})
