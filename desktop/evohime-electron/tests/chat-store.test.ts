import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'

import { afterEach, describe, expect, it } from 'vitest'

import { ChatStore, HIVE_SYSTEM_CHAT_ID, MAX_CHATS_PER_WORKSPACE, titleFromPrompt } from '../src/main/chat-store'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '../src/shared/personal-chat'

/**
 * Chats are a UI grouping owned by the shell: they remember which tasks were
 * run from a conversation so reopening it shows the same transcript. These
 * tests pin the scoping rules and the bounds that keep the file from growing
 * without end.
 */

const directories: string[] = []

function storePath(): string {
  const directory = mkdtempSync(join(tmpdir(), 'evohime-chats-'))
  directories.push(directory)
  return join(directory, 'chats.json')
}

function newStore(path = storePath()): ChatStore {
  let clock = 0
  let counter = 0
  return new ChatStore(
    path,
    () => (clock += 1),
    () => `chat-${(counter += 1)}`
  )
}

afterEach(() => {
  for (const directory of directories.splice(0)) {
    rmSync(directory, { recursive: true, force: true })
  }
})

describe('chat store', () => {
  it('reserves an ordinary assistant chat before ack, never evicts, and keeps ambiguous admissions', async () => {
    const path = storePath()
    const store = newStore(path)
    const suffix = '12345678-1234-4234-8234-123456789abc'
    const seed = {
      chatId: 'local-assistant-chat-' + suffix, workspacePath: 'C:\\work\\project',
      taskId: 'local-assistant-task-' + suffix, clientMessageId: 'local-assistant-message-' + suffix,
      prompt: 'Review the registered project'
    }
    let acknowledged = 0
    const ack = async () => {
      acknowledged += 1
      const durable = await newStore(path).open(seed.chatId)
      expect(durable?.taskIds).toEqual([seed.taskId])
      expect(durable?.session?.permissionMode).toBe('read_only')
      expect(durable?.messages[0]?.prompt).toBe(seed.prompt)
      return 'unknown' as const
    }
    expect(await store.withOrdinaryReservation(seed, ack)).toBe('unknown')
    expect(await store.withOrdinaryReservation(seed, ack)).toBe('reservation_failed')
    expect(acknowledged).toBe(1)
    expect(await newStore(path).open(seed.chatId)).not.toBeNull()
    for (let i=1;i<MAX_CHATS_PER_WORKSPACE;i+=1) await store.create(seed.workspacePath)
    const another={ ...seed, chatId:seed.chatId.replace('12345678','22345678'),
      taskId:seed.taskId.replace('12345678','22345678'), clientMessageId:seed.clientMessageId.replace('12345678','22345678') }
    const before = await store.listAll(true)
    expect(await store.withOrdinaryReservation(another, ack)).toBe('chat_capacity')
    expect(await store.listAll(true)).toEqual(before)
    expect(acknowledged).toBe(1)
  })

  it('removes only a definitely rejected provisional seed, then releases the mutation queue', async () => {
    const store=newStore()
    const suffix='12345678-1234-4234-8234-123456789abc'
    const seed={
      chatId:'local-assistant-chat-'+suffix, workspacePath:'C:\\work\\project',
      taskId:'local-assistant-task-'+suffix, clientMessageId:'local-assistant-message-'+suffix, prompt:'Read project'
    }
    const existing = await store.create(seed.workspacePath)
    const admitted = await store.withOrdinaryReservation(seed,async()=> 'rejected')
    expect(admitted).toBe('rejected')
    expect(await store.open(seed.chatId)).toBeNull()
    expect(await store.open(existing!.id)).not.toBeNull()
  })

  it('keeps the explicit personal conversation through concurrent opens, restart and normal chat rotation', async () => {
    const path = storePath()
    const store = newStore(path)
    expect(await store.listAll()).toHaveLength(0)
    const [first, second] = await Promise.all([store.open(PERSONAL_CHAT_ID), store.open(PERSONAL_CHAT_ID)])
    expect(first?.id).toBe(PERSONAL_CHAT_ID)
    expect(first?.workspacePath).toBeNull()
    expect(second).toEqual(first)
    await store.appendPrompt(PERSONAL_CHAT_ID, 'personal-task', 'Личный вопрос')
    for (let i = 0; i <= MAX_CHATS_PER_WORKSPACE; i += 1) await store.create(null)
    const reopened = await newStore(path).open(PERSONAL_CHAT_ID)
    expect(reopened?.title).toBe(PERSONAL_CHAT_TITLE)
    expect(reopened?.messages.map(message => message.prompt)).toEqual(['Личный вопрос'])
    expect(reopened?.taskIds).toEqual(['personal-task'])
    expect((await store.listAll()).filter(chat => chat.id === PERSONAL_CHAT_ID)).toHaveLength(1)
    expect(await store.renameChat(PERSONAL_CHAT_ID, 'Other title')).toBeNull()
    expect(await store.setArchived(PERSONAL_CHAT_ID, true)).toBeNull()
    await expect(store.remove(PERSONAL_CHAT_ID)).rejects.toThrow()
    expect(await store.open(PERSONAL_CHAT_ID)).toEqual(reopened)
  })

  it('materializes a delegated chat and exact first message atomically once across replay and restart', async () => {
    const path = storePath()
    const store = newStore(path)
    const seed = {
      chatId: 'delegated-chat-1',
      workspacePath: 'C:\\work\\project',
      taskId: 'delegated-task-1',
      clientMessageId: 'delegated-message-1',
      prompt: 'Review the registered project'
    }
    const [first, second] = await Promise.all([
      store.materializeDelegatedChat(seed), store.materializeDelegatedChat(seed)
    ])
    expect(first).not.toBeNull()
    expect(second).toEqual(first)
    expect(first?.id).toBe(seed.chatId)
    expect(first?.workspacePath).toBe(seed.workspacePath)
    expect(first?.taskIds).toEqual([seed.taskId])
    expect(first?.messages).toEqual([{
      taskId: seed.taskId, clientMessageId: seed.clientMessageId, prompt: seed.prompt, atMs: first?.createdMs
    }])
    expect(first?.session?.permissionMode).toBe('read_only')
    expect(await store.listAll()).toHaveLength(1)

    const reopened = newStore(path)
    expect(await reopened.open(seed.chatId)).toEqual(first)
    expect(await reopened.materializeDelegatedChat(seed)).toEqual(first)
    const continued = await reopened.appendPrompt(seed.chatId, 'later-task', 'Later user prompt', 'later-message')
    expect(await reopened.materializeDelegatedChat(seed)).toEqual(continued)
    expect((await reopened.open(seed.chatId))?.messages).toHaveLength(2)
  })

  it('rejects delegated ID, workspace, task, message and prompt collisions without changing stored data', async () => {
    const path = storePath()
    const store = newStore(path)
    const seed = {
      chatId: 'delegated-chat-1', workspacePath: 'C:\\work\\project',
      taskId: 'delegated-task-1', clientMessageId: 'delegated-message-1', prompt: 'Review project'
    }
    const original = await store.materializeDelegatedChat(seed)
    expect(original).not.toBeNull()
    const bytes = readFileSync(path, 'utf8')
    for (const conflict of [
      { ...seed, workspacePath: 'C:\\work\\other' },
      { ...seed, taskId: 'other-task' },
      { ...seed, clientMessageId: 'other-message' },
      { ...seed, prompt: 'Different objective' },
      { ...seed, chatId: 'different-chat' },
      { ...seed, chatId: 'different-chat', taskId: 'other-task' },
      { ...seed, chatId: PERSONAL_CHAT_ID },
      { ...seed, chatId: HIVE_SYSTEM_CHAT_ID },
      { ...seed, workspacePath: 'relative/path' },
      { ...seed, prompt: 'x'.repeat(4097) },
      { ...seed, prompt: '   ' },
      { ...seed, chatId: 'invalid id' }
    ]) {
      expect(await store.materializeDelegatedChat(conflict)).toBeNull()
    }
    expect(readFileSync(path, 'utf8')).toBe(bytes)
    expect(await newStore(path).open(seed.chatId)).toEqual(original)
    expect(await store.listAll()).toHaveLength(1)
  })

  it('does not evict ordinary conversations when materializing a delegated projection at capacity', async () => {
    const store = newStore()
    const workspacePath = 'C:\\work\\capacity'
    for (let i = 0; i < MAX_CHATS_PER_WORKSPACE; i += 1) await store.create(workspacePath)
    const before = await store.list(workspacePath)
    expect(await store.materializeDelegatedChat({
      chatId: 'delegated-overflow', workspacePath, taskId: 'task-overflow',
      clientMessageId: 'message-overflow', prompt: 'Existing task projection'
    })).toBeNull()
    expect(await store.list(workspacePath)).toEqual(before)
  })

  it('keeps chats of different projects apart', async () => {
    const store = newStore()
    await store.create('C:\\work\\alpha')
    await store.create('C:\\work\\beta')

    expect(await store.list('C:\\work\\alpha')).toHaveLength(1)
    expect(await store.list('C:\\work\\beta')).toHaveLength(1)
    // Windows paths are case-insensitive: one project, not two.
    expect(await store.list('c:\\work\\ALPHA')).toHaveLength(1)
  })

  it('keeps standalone chats separate from project chats', async () => {
    const store = newStore()
    const standalone = (await store.create(null))!
    await store.create('C:\\work\\repo')

    expect((await store.list(null)).map((chat) => chat.id)).toEqual([standalone.id])
    expect(await store.list('C:\\work\\repo')).toHaveLength(1)
    expect(standalone.workspacePath).toBeNull()
  })

  it('lists chats of all projects and standalone chats together', async () => {
    const store = newStore()
    const standalone = (await store.create(null))!
    const alpha = (await store.create('C:\\work\\alpha'))!
    const beta = (await store.create('C:\\work\\beta'))!

    expect((await store.listAll()).map((chat) => chat.id)).toEqual([beta.id, alpha.id, standalone.id])

    const archived = await store.setArchived(alpha.id, true)
    expect(archived).not.toBeNull()
    expect((await store.listAll()).map((chat) => chat.id)).toEqual([beta.id, standalone.id])
    expect((await store.listAll(true)).map((chat) => chat.id)).toEqual([beta.id, alpha.id, standalone.id])
  })

  it('names a chat after its first prompt and remembers the task', async () => {
    const store = newStore()
    const chat = await store.create('C:\\work\\repo')

    const updated = await store.appendPrompt(chat!.id, 'task-1', 'Изучи проект\nи расскажи о нём')

    expect(updated?.title).toBe('Изучи проект')
    expect(updated?.taskIds).toEqual(['task-1'])
    expect(updated?.messages).toHaveLength(1)

    // A later prompt joins the same chat without renaming it.
    const second = await store.appendPrompt(chat!.id, 'task-2', 'Почини тесты')
    expect(second?.title).toBe('Изучи проект')
    expect(second?.taskIds).toEqual(['task-1', 'task-2'])
  })

  it('orders the list by last use', async () => {
    const store = newStore()
    const first = await store.create('C:\\work\\repo')
    const second = await store.create('C:\\work\\repo')
    await store.appendPrompt(first!.id, 'task-1', 'Снова первый')

    expect((await store.list('C:\\work\\repo')).map((chat) => chat.id)).toEqual([first!.id, second!.id])
  })

  it('drops the oldest chat once the project is full', async () => {
    const store = newStore()
    const created = await Promise.all(Array.from({ length: MAX_CHATS_PER_WORKSPACE }, () =>
      store.create('C:\\work\\repo')
    ))
    await store.create('C:\\work\\repo')

    const ids = new Set((await store.list('C:\\work\\repo')).map((chat) => chat.id))
    expect(ids.size).toBe(MAX_CHATS_PER_WORKSPACE)
    expect(ids.has(created[0]!.id)).toBe(false)
  })

  it('removes a chat and every chat of a forgotten project', async () => {
    const store = newStore()
    const kept = await store.create('C:\\work\\alpha')
    const dropped = await store.create('C:\\work\\alpha')
    await store.create('C:\\work\\beta')

    await store.remove(dropped!.id)
    expect((await store.list('C:\\work\\alpha')).map((chat) => chat.id)).toEqual([kept!.id])

    await store.removeWorkspace('C:\\work\\alpha')
    expect(await store.list('C:\\work\\alpha')).toEqual([])
    expect(await store.list('C:\\work\\beta')).toHaveLength(1)
  })

  it('refuses a relative project path', async () => {
    const store = newStore()
    expect(await store.create('..\\elsewhere')).toBeNull()
    expect(await store.list('..\\elsewhere')).toEqual([])
  })

  it('treats a missing file as empty and creates it on the first mutation', async () => {
    const path = storePath()
    const store = newStore(path)

    expect(await store.list('C:\\work\\repo')).toEqual([])
    await store.create('C:\\work\\repo')

    expect(JSON.parse(readFileSync(path, 'utf8')).version).toBe(1)
  })

  it('preserves a corrupt file and rejects reads and mutations', async () => {
    const path = storePath()
    const original = '{ not json'
    writeFileSync(path, original, 'utf8')
    const store = newStore(path)

    await expect(store.list('C:\\work\\repo')).rejects.toMatchObject({ kind: 'corrupt' })

    const recoveryFiles = readdirSync(dirname(path)).filter((name) => name.startsWith('chats.json.corrupt-'))
    expect(recoveryFiles).toHaveLength(1)
    expect(readFileSync(join(dirname(path), recoveryFiles[0]!), 'utf8')).toBe(original)
    await expect(store.create('C:\\work\\repo')).rejects.toMatchObject({ kind: 'corrupt' })
    expect(readFileSync(path, 'utf8')).toBe(original)
  })

  it('does not publish a mutation to the cache when its file write fails', async () => {
    const path = storePath()
    const store = newStore(path)
    expect(await store.list('C:\\work\\repo')).toEqual([])
    mkdirSync(path)

    await expect(store.create('C:\\work\\repo')).rejects.toMatchObject({ kind: 'write-failed' })
    expect(await store.list('C:\\work\\repo')).toEqual([])
  })

  it('retries a transient read failure on the next access', async () => {
    const path = storePath()
    mkdirSync(path)
    const store = newStore(path)

    await expect(store.list('C:\\work\\repo')).rejects.toMatchObject({ kind: 'read-failed' })
    rmdirSync(path)
    writeFileSync(path, JSON.stringify({ version: 1, chats: [] }), 'utf8')

    expect(await store.list('C:\\work\\repo')).toEqual([])
  })

  it('bounds a title taken from a long prompt', () => {
    expect(titleFromPrompt('x'.repeat(200)).length).toBeLessThanOrEqual(81)
    expect(titleFromPrompt('   ')).toBe('Без названия')
  })

  it('keeps bounded Workbench presentation state per conversation', async () => {
    const store = newStore()
    const first = (await store.create('C:\\work\\repo'))!
    const second = (await store.create('C:\\work\\repo'))!

    expect(await store.getWorkbenchPresentation(first.id)).toEqual({ activeTab: 'tasks', splitRatio: 0.5, collapsed: false })
    expect(await store.saveWorkbenchPresentation(first.id, { activeTab: 'usage', splitRatio: 9, collapsed: true })).toEqual({ activeTab: 'usage', splitRatio: 0.8, collapsed: true })
    expect((await store.getWorkbenchPresentation(first.id)).activeTab).toBe('usage')
    expect((await store.getWorkbenchPresentation(second.id)).activeTab).toBe('tasks')
    expect(await store.saveWorkbenchPresentation(first.id, { activeTab: 'secret', splitRatio: -1, collapsed: false })).toEqual({ activeTab: 'tasks', splitRatio: 0.2, collapsed: false })
  })
})
