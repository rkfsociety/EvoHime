import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { EvoHimeApiV1, UiViewAck, UiViewRequest, UiViewTarget } from '@shared/api'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const CHAT_ID = /^local-assistant-chat-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const GLOBAL_VIEWS = ['scheduled', 'operations', 'listening', 'hive', 'settings'] as const
const CHAT_VIEWS = ['chat', 'chat_context', 'chat_summary'] as const

type ShellApi = Pick<EvoHimeApiV1, 'invoke' | 'subscribe'>
type MainView = 'chat' | 'scheduled' | 'operations' | 'listening' | 'hive'
type AuxView = 'summary' | 'context' | 'workbench' | 'browser' | null

export interface UiViewSnapshot {
  readonly view: MainView
  readonly chatId: string | null
  readonly workspace: string | null
  readonly auxPanel: AuxView
  readonly settingsOpen: boolean
  readonly settingsTab: string
  readonly protectedState: boolean
  readonly composerSafe: boolean
}

export function parseUiViewRequest(raw: unknown): UiViewRequest | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const value = raw as Record<string, unknown>
  if (Object.keys(value).length !== 4 || !Object.keys(value).every(key => ['operationId', 'viewGeneration', 'expiresAtMs', 'target'].includes(key))
    || typeof value.operationId !== 'string' || !UUID.test(value.operationId)
    || typeof value.viewGeneration !== 'string' || !UUID.test(value.viewGeneration)
    || typeof value.expiresAtMs !== 'number' || !Number.isSafeInteger(value.expiresAtMs) || value.expiresAtMs <= 0
    || !value.target || typeof value.target !== 'object' || Array.isArray(value.target)) return null
  const target = value.target as Record<string, unknown>
  if (typeof target.view !== 'string') return null
  const isChat = (CHAT_VIEWS as readonly string[]).includes(target.view)
  if (isChat ? Object.keys(target).length !== 2 || !Object.keys(target).every(key => key === 'view' || key === 'chatId') || typeof target.chatId !== 'string' || !CHAT_ID.test(target.chatId)
    : Object.keys(target).length !== 1 || !(GLOBAL_VIEWS as readonly string[]).includes(target.view)) return null
  return { operationId: value.operationId, viewGeneration: value.viewGeneration, expiresAtMs: value.expiresAtMs,
    target: target as UiViewTarget }
}

export function isUiChatTarget(target: UiViewTarget): target is Extract<UiViewTarget, { readonly chatId: string }> {
  return target.view === 'chat' || target.view === 'chat_context' || target.view === 'chat_summary'
}

export function matchesUiView(snapshot: UiViewSnapshot, target: UiViewTarget): boolean {
  if (target.view === 'settings') return snapshot.settingsOpen && snapshot.settingsTab === 'appearance'
  if (snapshot.settingsOpen) return false
  if (isUiChatTarget(target)) return snapshot.view === 'chat' && snapshot.chatId === target.chatId
    && snapshot.auxPanel === (target.view === 'chat_context' ? 'context' : target.view === 'chat_summary' ? 'summary' : null)
  return snapshot.view === target.view && snapshot.auxPanel === null
}
function sameWorkspace(a: string | null, b: string | null): boolean {
  return a !== null && b !== null && a.toLowerCase() === b.toLowerCase()
}
function sameOrigin(a: UiViewSnapshot, b: UiViewSnapshot): boolean {
  return a.view === b.view && a.chatId === b.chatId && a.workspace === b.workspace &&
    a.auxPanel === b.auxPanel && a.settingsOpen === b.settingsOpen
}
function samePresentation(a: UiViewSnapshot, b: UiViewSnapshot): boolean {
  return sameOrigin(a, b) && a.settingsTab === b.settingsTab
    && a.protectedState === b.protectedState && a.composerSafe === b.composerSafe
}
export interface SettingsPresentation {
  readonly navigationOperationId: string
  readonly viewGeneration: string
}
function settingsPresentationSafe(snapshot: UiViewSnapshot): boolean {
  return matchesUiView(snapshot, { view: 'settings' }) && !snapshot.protectedState && snapshot.composerSafe
    && document.visibilityState === 'visible' && document.hasFocus()
}

/** Single private UI transaction; user interaction invalidates proof of a pristine remote-opened pane. */
export function canNavigateUiView(snapshot: UiViewSnapshot, pristine: boolean): boolean {
  return !snapshot.protectedState && !snapshot.settingsOpen
    && (snapshot.view !== 'chat' || snapshot.composerSafe)
    && (snapshot.view === 'chat' && snapshot.auxPanel === null
      || pristine && snapshot.auxPanel !== 'browser' && snapshot.auxPanel !== 'workbench')
}
interface Pending {
  readonly request: UiViewRequest
  readonly epoch: number
  readonly origin: UiViewSnapshot
  applied: boolean
  timeout?: ReturnType<typeof setTimeout>
}

export function useUiViewNavigation(api: ShellApi | null, snapshot: UiViewSnapshot,
  apply: (target: UiViewTarget) => void): {
    request: UiViewRequest | null
    presented: (request: UiViewRequest) => void
    getSettingsPresentation: () => SettingsPresentation | null
  } {
  const snapshotRef = useRef(snapshot)
  const applyRef = useRef(apply)
  const pendingRef = useRef<Pending | null>(null)
  const [request, setRequest] = useState<UiViewRequest | null>(null)
  const epoch = useRef(0)
  const lastInteractionAt = useRef(-Infinity)
  const composing = useRef(false)
  const pristineRef = useRef<{ snapshot: UiViewSnapshot; epoch: number } | null>(null)
  const presentationEpoch = useRef(0)
  const settingsPresentation = useRef<{ identity: SettingsPresentation; snapshot: UiViewSnapshot } | null>(null)
  const invalidatePresentation = useCallback(() => {
    presentationEpoch.current += 1
    settingsPresentation.current = null
  }, [])
  const getSettingsPresentation = useCallback((): SettingsPresentation | null => {
    const record = settingsPresentation.current
    const actual = snapshotRef.current
    if (!record) return null
    if (!samePresentation(record.snapshot, actual) || !settingsPresentationSafe(actual)) {
      invalidatePresentation()
      return null
    }
    return record.identity
  }, [invalidatePresentation])
  useLayoutEffect(() => {
    if (!samePresentation(snapshotRef.current, snapshot)) invalidatePresentation()
    snapshotRef.current = snapshot
    applyRef.current = apply
  }, [snapshot, apply, invalidatePresentation])

  const acknowledge = useCallback(async (req: UiViewRequest, outcome: UiViewAck['outcome']): Promise<boolean> => {
    if (!api) return false
    try {
      const result = await api.invoke('uiView.ack', { operationId: req.operationId, viewGeneration: req.viewGeneration,
        target: req.target, outcome })
      return result.ok && result.value.accepted === true
    } catch { return false }
  }, [api])

  const finish = useCallback((pending: Pending, outcome: UiViewAck['outcome']) => {
    if (pendingRef.current !== pending) return
    pendingRef.current = null
    if (pending.timeout !== undefined) clearTimeout(pending.timeout)
    setRequest(null)
    const actual = snapshotRef.current
    const capturedEpoch = presentationEpoch.current
    const req = pending.request
    // Only an accepted ack for the actual safe appearance presentation may
    // seed a later snapshot. A local change before the ack invalidates it.
    void acknowledge(req, outcome).then(accepted => {
      if (accepted && outcome === 'applied' && req.target.view === 'settings'
        && presentationEpoch.current === capturedEpoch && samePresentation(actual, snapshotRef.current)
        && settingsPresentationSafe(actual)) {
        settingsPresentation.current = { identity: { navigationOperationId: req.operationId,
          viewGeneration: req.viewGeneration }, snapshot: actual }
      }
    })
  }, [acknowledge])

  const presented = useCallback((req: UiViewRequest) => {
    const pending = pendingRef.current
    if (!pending || pending.request.viewGeneration !== req.viewGeneration || pending.request.operationId !== req.operationId
      || !pending.applied) return
    const actual = snapshotRef.current
    if (Date.now() >= req.expiresAtMs || document.visibilityState === 'hidden' || epoch.current !== pending.epoch || !matchesUiView(actual, req.target)
      || actual.workspace !== pending.origin.workspace) {
      finish(pending, 'stale')
      return
    }
    if (actual.protectedState) { finish(pending, 'blocked'); return }
    // A real TaskTimeline for the selected chat must have loaded its record and
    // confirmed its presentation guard before acknowledging a chat destination.
    if (isUiChatTarget(req.target) && !actual.composerSafe) return
    pristineRef.current = { snapshot: actual, epoch: epoch.current }
    finish(pending, 'applied')
  }, [finish])

  useEffect(() => {
    if (!api) return
    const seen = new Set<string>()
    const markInteraction = () => { epoch.current += 1; lastInteractionAt.current = Date.now(); pristineRef.current = null; invalidatePresentation() }
    const beginComposition = () => { composing.current = true; markInteraction() }
    const endComposition = () => { composing.current = false; markInteraction() }
    window.addEventListener('compositionstart', beginComposition, true)
    window.addEventListener('compositionend', endComposition, true)
    // No contents, coordinates or user input are recorded; a local interaction
    // only invalidates the proof that a remotely opened editable pane is pristine.
    const interactions = ['pointerdown', 'click', 'keydown', 'beforeinput', 'change', 'drop', 'submit'] as const
    for (const type of interactions) window.addEventListener(type, markInteraction, { capture: true, passive: true })
    const presentationEvents = ['scroll', 'resize', 'blur', 'focus'] as const
    for (const type of presentationEvents) window.addEventListener(type, invalidatePresentation, true)
    document.addEventListener('visibilitychange', invalidatePresentation)
    const unsubscribe = api.subscribe(event => {
      if (event.kind !== 'ui-view-request') return
      const req = parseUiViewRequest(event.request)
      if (!req || seen.has(req.viewGeneration)) return
      invalidatePresentation()
      seen.add(req.viewGeneration)
      if (seen.size > 256) {
        const first = seen.values().next()
        if (!first.done) seen.delete(first.value)
      }
      const origin = snapshotRef.current
      const pristine = pristineRef.current
      const safe = canNavigateUiView(origin, pristine !== null && pristine.epoch === epoch.current && sameOrigin(pristine.snapshot, origin))
      if (Date.now() >= req.expiresAtMs) { acknowledge(req, 'stale'); return }
      if (!safe || composing.current || Date.now() - lastInteractionAt.current < 250 || document.visibilityState === 'hidden' || pendingRef.current !== null || (!origin.workspace && isUiChatTarget(req.target))) {
        acknowledge(req, 'blocked'); return
      }
      const pending: Pending = { request: req, epoch: epoch.current, origin, applied: false }
      pendingRef.current = pending
      pending.timeout = setTimeout(() => finish(pending, 'stale'), Math.min(30_000, Math.max(0, req.expiresAtMs - Date.now())))
      void (async () => {
        if (isUiChatTarget(req.target)) {
          const chatId = req.target.chatId
          const outcome = await api.invoke('chat.listAll', {})
          if (pendingRef.current !== pending) return
          if (!outcome.ok || outcome.value.filter(chat => chat.id === chatId && !chat.archived
            && !chat.automationScheduleId && !chat.automationRunId
            && sameWorkspace(chat.workspacePath, origin.workspace)).length !== 1) {
            finish(pending, 'blocked'); return
          }
        }
        const current = snapshotRef.current
        if (pendingRef.current !== pending) return
        if (Date.now() >= req.expiresAtMs || document.visibilityState === 'hidden' || epoch.current !== pending.epoch || !sameOrigin(origin, current)) {
          finish(pending, 'stale'); return
        }
        if (!canNavigateUiView(current, pristine !== null && pristine.epoch === epoch.current && sameOrigin(pristine.snapshot, current))) {
          finish(pending, 'blocked'); return
        }
        pending.applied = true
        applyRef.current(req.target)
        setRequest(req)
      })().catch(() => finish(pending, 'blocked'))
    })
    return () => {
      unsubscribe()
      window.removeEventListener('compositionstart', beginComposition, true)
      window.removeEventListener('compositionend', endComposition, true)
      for (const type of interactions) window.removeEventListener(type, markInteraction, true)
      for (const type of presentationEvents) window.removeEventListener(type, invalidatePresentation, true)
      document.removeEventListener('visibilitychange', invalidatePresentation)
      invalidatePresentation()
      const pending = pendingRef.current
      pendingRef.current = null
      if (pending?.timeout !== undefined) clearTimeout(pending.timeout)
      pristineRef.current = null
    }
  }, [api, acknowledge, finish, invalidatePresentation])

  return { request, presented, getSettingsPresentation }
}

/** Mounted inside the actual view's Suspense boundary, not the navigation header. */
export function UiViewPresented({ request, ready, onPresented }: {
  readonly request: UiViewRequest
  readonly ready: boolean
  readonly onPresented: (request: UiViewRequest) => void
}): null {
  useEffect(() => {
    if (ready) onPresented(request)
  }, [request, ready, onPresented])
  return null
}
