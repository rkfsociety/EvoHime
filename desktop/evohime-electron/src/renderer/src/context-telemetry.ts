import { useEffect, useMemo, useRef, useState } from 'react'
import type { ChatRecord, ConversationEventLogPage, ConversationEventProjection, CoreEvent } from '@shared/api'
import { buildContextAnalytics } from './context-analytics'
import { useShellApi } from './shell-api'

/** One bounded, chat-scoped projection for the indicator, inspector and summary. */
const CONVERSATION_PAGE_LIMIT = 200
const CONVERSATION_MAX_EVENTS = 5_000
const NO_TASKS: readonly string[] = []
const NO_EVENTS: readonly CoreEvent[] = []

export function useContextTelemetry({
  chatId, chatRevision = 0, selectedModel, events, enabled = true, loadOlder = true
}: {
  readonly chatId: string | null
  readonly chatRevision?: number
  readonly selectedModel?: string | null | undefined
  readonly events: readonly CoreEvent[]
  readonly enabled?: boolean
  readonly loadOlder?: boolean
}) {
  const api = useShellApi()
  const [chat, setChat] = useState<ChatRecord | null>(null)
  const [storedConversationEvents, setConversationEvents] = useState<readonly ConversationEventProjection[]>([])
  const conversationEvents = useMemo(() => storedConversationEvents.filter(event => chatId !== null && event.conversationId === chatId), [storedConversationEvents, chatId])
  const requestedHistory = useRef<Set<number>>(new Set())
  const scopedChat = chat?.id === chatId ? chat : null

  useEffect(() => {
    if (!enabled || !api || chatId === null) {
      setChat(null)
      return
    }
    let active = true
    void api.invoke('chat.open', { chatId }).then((outcome) => {
      if (active && outcome.ok && outcome.value?.id === chatId) setChat(outcome.value)
      else if (active) setChat(null)
    }).catch(() => { if (active) setChat(null) })
    return () => {
      active = false
    }
  }, [api, chatId, chatRevision, enabled])

  // The redacted Core telemetry stream cannot explain a run, so the export is
  // built from the Core-owned conversation log — the same renderer payloads the
  // chat already shows: prompt, assistant text, tool calls with arguments and
  // tool output. Pages arrive asynchronously over the event stream, so history
  // is requested once here and paged backwards as older pages land.
  useEffect(() => {
    requestedHistory.current = new Set()
    if (!enabled || !api || chatId === null) return
    requestedHistory.current.add(0)
    void api.invoke('core.getConversationEvents', { conversationId: chatId, limit: CONVERSATION_PAGE_LIMIT }).catch(() => undefined)
  }, [api, chatId, chatRevision, enabled])

  useEffect(() => {
    if (!enabled || chatId === null) return
    const pages: ConversationEventLogPage[] = []
    for (const event of events) {
      const page = event.conversationEventLog
      if (page && page.conversationId === chatId && page.errorCode === '') pages.push(page)
    }
    if (pages.length === 0) return
    setConversationEvents((previous) => {
      const current = previous.filter(item => item.conversationId === chatId)
      const bySequence = new Map(current.map((item) => [item.sequence, item]))
      for (const page of pages) {
        for (const item of page.events) {
          if (item.conversationId === chatId && !bySequence.has(item.sequence)) bySequence.set(item.sequence, item)
        }
      }
      if (previous.length === current.length && bySequence.size === current.length) return previous
      return [...bySequence.values()]
        .sort((left, right) => left.sequence - right.sequence)
        .slice(-CONVERSATION_MAX_EVENTS)
    })
    if (!api || !loadOlder) return
    for (const page of pages) {
      if (page.hasOlder && page.oldestSequence > 1 && !requestedHistory.current.has(page.oldestSequence)) {
        requestedHistory.current.add(page.oldestSequence)
        void api.invoke('core.getConversationEvents', { conversationId: chatId, beforeSequence: page.oldestSequence, limit: CONVERSATION_PAGE_LIMIT }).catch(() => undefined)
      }
    }
  }, [api, events, chatId, enabled, loadOlder])

  const taskIds = scopedChat?.taskIds ?? NO_TASKS
  const scopedEvents = enabled ? events : NO_EVENTS
  const analytics = useMemo(() => buildContextAnalytics({ events: scopedEvents, conversationEvents, taskIds, chatId, selectedModel }), [scopedEvents, conversationEvents, taskIds, chatId, selectedModel])
  return { scopedChat, conversationEvents, analytics }
}

export type ContextTelemetry = ReturnType<typeof useContextTelemetry>
