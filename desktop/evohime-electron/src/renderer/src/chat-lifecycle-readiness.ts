import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { ChatLifecycleReadinessAck, ChatLifecycleReadinessRequest, EvoHimeApiV1 } from '@shared/api'
import type { UiViewSnapshot } from './ui-view-navigation'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const CHAT_ID = /^(?:local-assistant-chat-)?[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
type ShellApi = Pick<EvoHimeApiV1, 'invoke' | 'subscribe'>
type Fence = { request: ChatLifecycleReadinessRequest; epoch: number; invalid: boolean; committed: boolean; timer?: ReturnType<typeof setTimeout> }

export function parseChatLifecycleReadiness(raw: unknown): ChatLifecycleReadinessRequest | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const value = raw as Record<string, unknown>
  if (Object.keys(value).length !== 6 || !Object.keys(value).every(key => ['operationId','generation','expiresAtMs','chatId','phase','action'].includes(key))
    || typeof value.operationId !== 'string' || !UUID.test(value.operationId)
    || typeof value.generation !== 'string' || !UUID.test(value.generation)
    || typeof value.chatId !== 'string' || !CHAT_ID.test(value.chatId)
    || typeof value.expiresAtMs !== 'number' || !Number.isSafeInteger(value.expiresAtMs) || value.expiresAtMs <= 0
    || (value.action !== 'inspect' && value.action !== 'archive' && value.action !== 'unarchive' && value.action !== 'delete')
    || (value.action === 'delete' && !value.chatId.startsWith('local-assistant-chat-'))
    || (value.phase !== 'reserve' && value.phase !== 'commit' && value.phase !== 'release')) return null
  return { operationId: value.operationId, generation: value.generation, expiresAtMs: value.expiresAtMs, chatId: value.chatId, phase: value.phase, action: value.action }
}

export function lifecycleUiReady(snapshot: UiViewSnapshot, chatId: string): boolean {
  return snapshot.view === 'chat' && snapshot.chatId !== chatId && snapshot.composerSafe
    && !snapshot.protectedState && !snapshot.settingsOpen && snapshot.auxPanel === null
}
function sameFence(a: ChatLifecycleReadinessRequest, b: ChatLifecycleReadinessRequest): boolean {
  return a.operationId === b.operationId && a.generation === b.generation && a.chatId === b.chatId && a.action === b.action
}

/** Presentation-only target fence. Main owns eligibility, atomic mutation and reconciliation.
 * Never unlock an authorized-or-unknown operation on timeout; only exact release can unlock it. */
export function useChatLifecycleReadiness(api: ShellApi | null, snapshot: UiViewSnapshot, refreshChats: () => void): {
  readonly reservedChatId: string | null
  readonly allowChatAction: (id: string) => boolean
  readonly blockedAttempt: boolean
} {
  const snapshotRef = useRef(snapshot)
  const refreshRef = useRef(refreshChats)
  const fenceRef = useRef<Fence | null>(null)
  const epoch = useRef(0)
  const lastInteraction = useRef(-Infinity)
  const composing = useRef(false)
  const [reservedChatId, setReservedChatId] = useState<string | null>(null)
  const [blockedAttempt, setBlockedAttempt] = useState(false)
  useLayoutEffect(() => { snapshotRef.current = snapshot; refreshRef.current = refreshChats }, [snapshot, refreshChats])

  const acknowledge = useCallback((request: ChatLifecycleReadinessRequest, outcome: ChatLifecycleReadinessAck['outcome']) => {
    if (!api || request.phase === 'release') return
    void api.invoke('chatLifecycle.ready', {
      operationId: request.operationId, generation: request.generation, chatId: request.chatId,
      phase: request.phase, action: request.action, outcome
    }).catch(() => undefined)
  }, [api])
  const invalidate = useCallback((fence: Fence) => {
    if (fenceRef.current !== fence || fence.invalid || fence.committed) return
    fence.invalid = true
    if (fence.timer !== undefined) clearTimeout(fence.timer)
    acknowledge(fence.request, 'stale')
  }, [acknowledge])
  const allowChatAction = useCallback((id: string): boolean => {
    const fence = fenceRef.current
    if (!fence || fence.request.chatId !== id) return true
    invalidate(fence)
    setBlockedAttempt(true)
    return false
  }, [invalidate])

  useEffect(() => {
    if (!api) return
    const seen = new Set<string>()
    const markInteraction = () => {
      epoch.current++; lastInteraction.current = Date.now()
      const fence = fenceRef.current
      if (fence) invalidate(fence)
    }
    const startComposition = () => { composing.current = true; markInteraction() }
    const endComposition = () => { composing.current = false; markInteraction() }
    const events = ['pointerdown','keydown','beforeinput','change','drop','submit'] as const
    for (const event of events) window.addEventListener(event, markInteraction, { capture: true, passive: true })
    window.addEventListener('compositionstart', startComposition, true)
    window.addEventListener('compositionend', endComposition, true)
    const visibility = () => { if (document.visibilityState === 'hidden' && fenceRef.current) invalidate(fenceRef.current) }
    document.addEventListener('visibilitychange', visibility)
    const unsub = api.subscribe(event => {
      if (event.kind !== 'chat-lifecycle-readiness') return
      const request = parseChatLifecycleReadiness(event.request)
      if (!request) return
      const fence = fenceRef.current
      if (request.phase === 'release') {
        if (!fence || !sameFence(fence.request, request)) return
        if (fence.timer !== undefined) clearTimeout(fence.timer)
        fenceRef.current = null
        setReservedChatId(null)
        setBlockedAttempt(false)
        refreshRef.current()
        return
      }
      const safe = Date.now() < request.expiresAtMs && document.visibilityState !== 'hidden'
        && !composing.current && Date.now() - lastInteraction.current >= 250
        && lifecycleUiReady(snapshotRef.current, request.chatId)
      if (request.phase === 'reserve') {
        if (fence || seen.has(request.generation) || !safe) { acknowledge(request, 'blocked'); return }
        seen.add(request.generation)
        if (seen.size > 256) { const first = seen.values().next(); if (!first.done) seen.delete(first.value) }
        const next: Fence = { request, epoch: epoch.current, invalid: false, committed: false }
        fenceRef.current = next
        setReservedChatId(request.chatId)
        next.timer = setTimeout(() => invalidate(next), Math.min(30_000, request.expiresAtMs - Date.now()))
        acknowledge(request, 'ready')
      } else {
        if (!fence || !sameFence(fence.request, request) || fence.committed || fence.invalid || fence.epoch !== epoch.current || !safe) {
          acknowledge(request, 'stale')
          return
        }
        if (fence.timer !== undefined) clearTimeout(fence.timer)
        fence.request = request
        fence.committed = true
        acknowledge(request, 'ready')
      }
    })
    return () => {
      unsub()
      for (const event of events) window.removeEventListener(event, markInteraction, true)
      window.removeEventListener('compositionstart', startComposition, true)
      window.removeEventListener('compositionend', endComposition, true)
      document.removeEventListener('visibilitychange', visibility)
      const fence = fenceRef.current
      if (fence?.timer !== undefined) clearTimeout(fence.timer)
      fenceRef.current = null
    }
  }, [api, acknowledge, invalidate])
  return { reservedChatId, allowChatAction, blockedAttempt }
}
