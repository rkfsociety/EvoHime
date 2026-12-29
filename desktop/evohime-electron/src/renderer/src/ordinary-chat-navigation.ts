import type { ChatSummary, EvoHimeApiV1 } from '@shared/api'

const ORDINARY_CHAT_ID = /^local-assistant-chat-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

interface OrdinaryChatTarget {
  readonly chatId: string
  readonly workspacePath: string
}

/**
 * Resolve an already admitted chat using the ordinary, local Shell navigation
 * commands. No task, chat, approval, or permission policy is created here.
 * This must only be invoked on a typed live owner-Shell admission event.
 */
export function createOrdinaryChatNavigator(
  api: Pick<EvoHimeApiV1, 'invoke'>,
  show: (target: OrdinaryChatTarget) => void
): { open: (chatId: string) => Promise<void>; dispose: () => void } {
  const handled = new Set<string>()
  let generation = 0
  let disposed = false

  const samePath = (a: string | null, b: string): boolean =>
    a !== null && a.toLowerCase() === b.toLowerCase()

  const open = async (chatId: string): Promise<void> => {
    if (disposed || !ORDINARY_CHAT_ID.test(chatId) || handled.has(chatId)) return
    handled.add(chatId)
    // Only the most recent request owns navigation; a delayed reply cannot
    // displace a later admitted chat. Keep a bounded, session-local replay set.
    if (handled.size > 256) {
      const first = handled.values().next()
      if (!first.done) handled.delete(first.value)
    }
    const active = ++generation
    const current = (): boolean => !disposed && active === generation
    try {
      const chats = await api.invoke('chat.listAll', {})
      if (!current() || !chats.ok) return
      const matches = chats.value.filter((chat: ChatSummary) => chat.id === chatId
        && !chat.archived && !chat.automationScheduleId && !chat.automationRunId
        && typeof chat.workspacePath === 'string' && chat.workspacePath.length > 0)
      const chat = matches.length === 1 ? matches[0] : undefined
      if (!chat?.workspacePath) return
      const path = chat.workspacePath
      const workspaces = await api.invoke('workspace.list', {})
      if (!current() || !workspaces.ok
        || !workspaces.value.options.some(option => option.available && samePath(option.path, path))) return
      // Do not re-select the current project (which would restore its default
      // permission mode). Cross-project navigation uses the same existing
      // selection as a manual click; it never changes the saved mode.
      if (!samePath(workspaces.value.selected, path)) {
        const selected = await api.invoke('workspace.select', { path })
        if (!current() || !selected.ok || !samePath(selected.value.selected, path)) return
      }
      if (current()) show({ chatId, workspacePath: path })
    } catch { /* A missing or unconfirmed target must not open another chat. */ }
  }

  return { open, dispose: () => { disposed = true; ++generation } }
}
