import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'

import type {
  ConnectionState,
  CoreEvent,
  ListeningReason,
  ListeningState,
  RepairStatus,
  ShellDiagnostic,
  ShellState,
  UiViewTarget,
  UserIdentity
} from '@shared/api'
import type { UpdateStatus } from '@shared/update'
import { PERSONAL_CHAT_ID, PERSONAL_CHAT_TITLE } from '@shared/personal-chat'

import { useShellApi } from './shell-api'
import { UpdateIndicator } from './UpdateIndicator'
import { ProjectSidebar } from './ProjectSidebar'
import { SidebarAccount } from './SidebarAccount'
import { SidebarResizeHandle, useSidebarWidth } from './SidebarResizeHandle'
import { FileReferencePreview } from './FileReferencePreview'
import { TaskTimeline } from './TaskTimeline'
import { rendererHasUnsafeWork } from '@shared/auto-apply-idle'
import { ActivityIndicator } from './ActivityObservationPanel'
import { ContextIndicator } from './ContextIndicator'
import { ChatUtilityDock, type ChatDockPanel } from './ChatUtilityDock'
import { LocalAssistantAccessProvider } from './LocalAssistantAccessPanel'
import { useContextTelemetry } from './context-telemetry'
import type { SettingsTab } from './SettingsModal'
import { RecoveryBanner } from './RecoveryBanner'
import { ProviderStateProvider, useProviderState } from './provider-state'
import { BrandLotus } from './BrandLotus'
import { EvaIcon } from './EvaIcon'
import { UiIcon, type UiIconName } from './UiIcon'
import { applyAppearance, loadAppearance, saveAppearance, type AppearanceSettings } from './appearance'
import { setAppLocale, translate, useT } from './i18n'
import { REASON_TEXTS, STATE_TITLES } from './listening-labels'
import { prependCoreEvents } from './core-event-buffer'
import { createOrdinaryChatNavigator } from './ordinary-chat-navigation'
import { useUiSnapshotAttestation } from './ui-snapshot-attestation'
import { appShortcutAction, isOrdinaryComposerTarget } from './app-shortcuts'
import { isUiChatTarget, matchesUiView, UiViewPresented, useUiViewNavigation, type UiViewSnapshot } from './ui-view-navigation'
import { useChatLifecycleReadiness } from './chat-lifecycle-readiness'
import { collectRecoveryBlockedTaskIds, collectResolvedApprovalIds, collectSessionStartSequence } from './approval-state'

const SettingsModal = lazy(() => import('./SettingsModal').then((module) => ({ default: module.SettingsModal })))
const ScheduledPanel = lazy(() => import('./ScheduledPanel').then((module) => ({ default: module.ScheduledPanel })))
const OperationsPanel = lazy(() => import('./OperationsPanel').then((module) => ({ default: module.OperationsPanel })))
const HivePanel = lazy(() => import('./OperationsPanel').then((module) => ({ default: module.HiveDashboard })))
const ListeningPanel = lazy(() => import('./ListeningPanel').then((module) => ({ default: module.ListeningPanel })))
const TracePanel = lazy(() => import('./TracePanel').then((module) => ({ default: module.TracePanel })))
const ChatSummaryPanel = lazy(() => import('./ChatSummaryPanel').then((module) => ({ default: module.ChatSummaryPanel })))
const WorkbenchPanel = lazy(() => import('./WorkbenchPanel').then((module) => ({ default: module.WorkbenchPanel })))
const AgenticBrowserSessionPanel = lazy(() => import('./AgenticBrowserSessionPanel').then((module) => ({ default: module.AgenticBrowserSessionPanel })))

/**
 * Stage 0 shell surface: it only renders the connection state owned by the main
 * process. No business logic lives here, and the renderer never touches the
 * workspace, the pipe or a shell (plan 0, rule 2 of AGENTS.md).
 */

// Keep enough of the replayed Core journal for a useful diagnostic export.
// Core still bounds replay and redacts sensitive payloads before IPC.
const MAX_VISIBLE_EVENTS = 2_000

const STATE_LABELS: Record<ConnectionState, string> = {
  starting: 'Запуск',
  connecting: 'Подключение к Core',
  connected: 'Подключено',
  reconnecting: 'Переподключение',
  replaying: 'Восстановление событий',
  resyncing: 'Синхронизация состояния',
  'state-gap': 'Пробел в состоянии — нужна пересинхронизация',
  'version-mismatch': 'Несовместимая версия IPC',
  degraded: 'Ограниченный режим',
  fatal: 'Критическая ошибка'
}

/** Transient startup phases that collapse into the calm «Запуск» pill on a cold start. */
const COLD_START_PHASES: readonly ConnectionState[] = ['connecting', 'reconnecting', 'replaying', 'resyncing']

type ViewId = 'chat' | 'scheduled' | 'operations' | 'hive' | 'listening'

interface ViewDescriptor {
  readonly id: ViewId
  readonly label: string
  readonly icon: UiIconName
}

/**
 * Secondary destinations are specialist tools and work surfaces. Chat and
 * scheduled work appear first in the persistent primary navigation.
 */
const USER_VIEWS: readonly ViewDescriptor[] = [
  { id: 'hive', label: 'Улей', icon: 'workflow' },
  { id: 'operations', label: 'Состояние Евы', icon: 'pulse' },
  { id: 'listening', label: 'Слух', icon: 'mic' },
]

const VIEWS: readonly ViewDescriptor[] = [{ id: 'scheduled', label: 'Запланировано', icon: 'history' }, ...USER_VIEWS]
const PRIMARY_VIEWS: readonly ViewDescriptor[] = [{ id: 'chat', label: 'Чат', icon: 'chat' }, ...VIEWS]

export function App(): React.JSX.Element {
  return (
    <ProviderStateProvider>
      <AppContent />
    </ProviderStateProvider>
  )
}

const NARROW_WINDOW_BREAKPOINT = 760
const NARROW_WINDOW_QUERY = `(max-width: ${NARROW_WINDOW_BREAKPOINT}px)`

function readIsNarrowViewport(): boolean {
  if (typeof window === 'undefined') return false
  if (typeof window.matchMedia === 'function') {
    return window.matchMedia(NARROW_WINDOW_QUERY).matches
  }
  return window.innerWidth <= NARROW_WINDOW_BREAKPOINT
}

function AppContent(): React.JSX.Element {
  const t = useT()
  const { loading: providerLoading } = useProviderState()
  const [saveFailed, setSaveFailed] = useState(false)
  const [appearance, setAppearance] = useState<AppearanceSettings>(() => loadAppearance())
  const [state, setState] = useState<ShellState | null>(null)
  const [events, setEvents] = useState<readonly CoreEvent[]>([])
  const [resolvedApprovalIds, setResolvedApprovalIds] = useState<readonly string[]>([])
  const [shellDiagnostics, setShellDiagnostics] = useState<readonly ShellDiagnostic[]>([])
  const [apiMissing, setApiMissing] = useState(false)
  const [view, setView] = useState<ViewId>('chat')
  const [workspace, setWorkspace] = useState<string | null>(null)
  const [hiveHeaderProject, setHiveHeaderProject] = useState<{ readonly name: string; readonly path: string } | null>(null)
  const [hiveChatRequested, setHiveChatRequested] = useState(false)
  const [chatId, setChatId] = useState<string | null>(null)
  const openPersonalChatRef = useRef<(() => void) | null>(null)
  const registerOpenPersonalChat = useCallback((open: (() => void) | null) => {
    openPersonalChatRef.current = open
  }, [])
  const chatLifecycleGuardRef = useRef<(id: string) => boolean>(() => true)
  const [contextSelection, setContextSelection] = useState<{chatId:string|null;workspace:string|null;model:string|null} | null>(null)
  const contextModel = contextSelection !== null && contextSelection.chatId === chatId && contextSelection.workspace === workspace ? contextSelection.model : null
  const workspaceRef = useRef(workspace)
  // Bumped when a chat is renamed or reordered so the sidebar reloads its list.
  const [chatRevision, setChatRevision] = useState(0)
  const [identity, setIdentity] = useState<UserIdentity | null>(null)
  const [identityLoaded, setIdentityLoaded] = useState(false)
  const [update, setUpdate] = useState<UpdateStatus | null>(null)
  const [repair, setRepair] = useState<RepairStatus | null>(null)
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [settingsTab, setSettingsTab] = useState<SettingsTab>('provider')
  const [presentedSettingsTab, setPresentedSettingsTab] = useState<SettingsTab | null>(null)
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false)
  const [nonChatSidebarCollapsed, setNonChatSidebarCollapsed] = useState(true)
  const desktopSidebarCollapsed = view === 'chat' ? sidebarCollapsed : nonChatSidebarCollapsed
  const [shortcutsOpen, setShortcutsOpen] = useState(false)
  const shortcutHelpCloseRef = useRef<HTMLButtonElement>(null)
  const shortcutHelpOriginRef = useRef<HTMLElement | null>(null)
  const wasShortcutHelpOpen = useRef(false)
  const desktopBrandToggleRef = useRef<HTMLButtonElement>(null)
  const focusCollapsedBrandRef = useRef(false)
  const [isNarrowViewport, setIsNarrowViewport] = useState<boolean>(readIsNarrowViewport)
  const [mobileNavOpen, setMobileNavOpen] = useState(false)
  const mobileMenuToggleRef = useRef<HTMLButtonElement>(null)
  const mobileMenuCloseRef = useRef<HTMLButtonElement>(null)
  const mobileComposerOriginRef = useRef<{ element: HTMLTextAreaElement; chatId: string | null; workspace: string | null } | null>(null)
  const wasMobileNavVisible = useRef(false)
  const mobileNavVisible = isNarrowViewport && mobileNavOpen && !settingsOpen && !shortcutsOpen
  const toggleSidebar = useCallback(() => {
    if (isNarrowViewport) { setMobileNavOpen(open => !open); return }
    if (!desktopSidebarCollapsed && document.activeElement?.closest('.sidebar__projects')) {
      focusCollapsedBrandRef.current = true
    }
    if (view === 'chat') setSidebarCollapsed(collapsed => !collapsed)
    else setNonChatSidebarCollapsed(collapsed => !collapsed)
  }, [isNarrowViewport, desktopSidebarCollapsed, view])
  const sidebar = useSidebarWidth()

  useEffect(() => {
    const syncViewport = (): void => {
      const narrow = readIsNarrowViewport()
      setIsNarrowViewport(narrow)
      if (!narrow) setMobileNavOpen(false)
    }
    const media = typeof window.matchMedia === 'function' ? window.matchMedia(NARROW_WINDOW_QUERY) : null
    if (media && typeof media.addEventListener === 'function') {
      media.addEventListener('change', syncViewport)
    }
    window.addEventListener('resize', syncViewport)
    syncViewport()
    return () => {
      if (media && typeof media.removeEventListener === 'function') {
        media.removeEventListener('change', syncViewport)
      }
      window.removeEventListener('resize', syncViewport)
    }
  }, [])

  // Move focus only after React commits the inert state, never into an inert main panel.
  useLayoutEffect(() => {
    const wasVisible = wasMobileNavVisible.current
    wasMobileNavVisible.current = mobileNavVisible
    if ((settingsOpen || shortcutsOpen) && mobileNavOpen) setMobileNavOpen(false)
    if (mobileNavVisible && !wasVisible) mobileMenuCloseRef.current?.focus({ preventScroll: true })
    else if (!mobileNavVisible && wasVisible) {
      const origin = mobileComposerOriginRef.current
      mobileComposerOriginRef.current = null
      if (!settingsOpen && !shortcutsOpen) {
        if (origin && origin.chatId === chatId && origin.workspace === workspace && origin.element.isConnected
          && isOrdinaryComposerTarget(origin.element)) origin.element.focus({ preventScroll: true })
        else if (isNarrowViewport) mobileMenuToggleRef.current?.focus({ preventScroll: true })
      }
    }
  }, [isNarrowViewport, mobileNavOpen, mobileNavVisible, settingsOpen, shortcutsOpen, chatId, workspace])

  useLayoutEffect(() => {
    if (isNarrowViewport) { focusCollapsedBrandRef.current = false; return }
    if (focusCollapsedBrandRef.current && desktopSidebarCollapsed) {
      focusCollapsedBrandRef.current = false
      desktopBrandToggleRef.current?.focus({ preventScroll: true })
    }
  }, [isNarrowViewport, desktopSidebarCollapsed])

  useLayoutEffect(() => {
    const wasOpen = wasShortcutHelpOpen.current
    wasShortcutHelpOpen.current = shortcutsOpen
    if (shortcutsOpen && !wasOpen) shortcutHelpCloseRef.current?.focus({ preventScroll: true })
    else if (!shortcutsOpen && wasOpen && !settingsOpen) {
      const origin = shortcutHelpOriginRef.current
      if (origin?.isConnected && !origin.closest('[inert]')) origin.focus({ preventScroll: true })
      else mobileMenuToggleRef.current?.focus({ preventScroll: true })
      shortcutHelpOriginRef.current = null
    }
  }, [shortcutsOpen, settingsOpen])

  useEffect(() => {
    if (!mobileNavVisible) return
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      event.stopPropagation()
      setMobileNavOpen(false)
    }
    window.addEventListener('keydown', onKeyDown, true)
    return () => window.removeEventListener('keydown', onKeyDown, true)
  }, [mobileNavVisible])
  // Сводка перекрывает чат, но не закрывает и не изменяет ширину правой панели.
  const [summaryOpen, setSummaryOpen] = useState(false)
  const [dockPanel, setDockPanel] = useState<ChatDockPanel | null>(null)
  const auxPanel: UiViewSnapshot['auxPanel'] = summaryOpen ? 'summary' : dockPanel
  const toggleDockPanel = (panel: ChatDockPanel): void => {
    setSummaryOpen(false)
    setDockPanel(current => current === panel ? null : panel)
  }
  const [reportRequest, setReportRequest] = useState<{ chatId: string; taskId: string; nonce: number } | null>(null)
  const reportNonce = useRef(0)
  useEffect(() => {
    if (dockPanel !== 'context' || reportRequest?.chatId !== chatId) setReportRequest(null)
  }, [dockPanel, chatId, reportRequest])
  const summaryVisible = view === 'chat' && summaryOpen
  const workbenchVisible = view === 'chat' && dockPanel === 'workbench'
  const browserVisible = view === 'chat' && dockPanel === 'browser'
  const traceOpen = view === 'chat' && chatId !== null && dockPanel === 'context'
  useEffect(() => {
    if (view !== 'chat') { setDockPanel(null); setSummaryOpen(false) }
    else if (chatId === null && dockPanel === 'context') setDockPanel(null)
  }, [view, chatId, dockPanel])
  const summaryToggleRef = useRef<HTMLButtonElement>(null)
  const focusSummaryOverlay = useCallback((node: HTMLDivElement | null) => {
    node?.focus({ preventScroll: true })
  }, [])
  const closeSummary = useCallback(() => {
    setSummaryOpen(false)
    summaryToggleRef.current?.focus({ preventScroll: true })
  }, [])
  // Пока Core ни разу не подключился и не завершил синхронизацию + загрузку
  // стартовых данных, холодный запуск показывается одной спокойной фазой «Запуск».
  const [everConnected, setEverConnected] = useState(false)
  const [bootBypassed, setBootBypassed] = useState(false)
  const activeTaskIds = state?.activeTaskIds
  const appBusy = useMemo(() => isAppBusy(events, repair, activeTaskIds), [events, repair, activeTaskIds])
  const repairBusy = repair !== null && ['diagnosing', 'repairing', 'committing', 'pushing'].includes(repair.phase)
  const activityReason = repairBusy ? t('Самоисправление выполняется') :
    activeTaskIds === null ? t('Ожидание состояния Core') :
    activeTaskIds === undefined ? t('Состояние по истории событий') : undefined
  const bootReady = state !== null && state.connection === 'connected' && !providerLoading && identityLoaded
  useEffect(() => {
    if (bootReady) setEverConnected(true)
  }, [bootReady])
  const api = useShellApi()
  const changeWorkspace = useCallback((nextWorkspace: string | null) => {
    if (!sameWorkspacePath(workspaceRef.current, nextWorkspace)) setChatId(null)
    workspaceRef.current = nextWorkspace
    setWorkspace(nextWorkspace)
  }, [])

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      if (shortcutsOpen || !(event.ctrlKey || event.metaKey) || event.altKey) return
      if (event.key.toLowerCase() === 'k') {
        event.preventDefault()
        void (async () => {
          if (!api) return
          const outcome = await api.invoke('workspace.select', { path: null })
          if (!outcome.ok) return
          changeWorkspace(outcome.value.selected)
          setSettingsOpen(false)
          setView('chat')
          setChatId(null)
          setMobileNavOpen(false)
          window.requestAnimationFrame(() => document.getElementById('task-prompt')?.focus())
        })()
      } else if (event.code === 'Comma') {
        event.preventDefault()
        setSettingsTab('provider')
        setSettingsOpen(true)
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [api, changeWorkspace, shortcutsOpen])

  useEffect(() => {
    applyAppearance(appearance)
    setSaveFailed(!saveAppearance(appearance))
    setAppLocale(appearance.locale)
    window.evohime?.v1.setNotificationSounds?.(appearance.notificationSounds !== false)
  }, [appearance])

  useEffect(() => {
    workspaceRef.current = workspace
  }, [workspace])


  useEffect(() => {
    if (!api) {
      setApiMissing(true)
      return
    }

    const pendingCoreEvents: CoreEvent[] = []
    let flushTimer: number | null = null
    const flushCoreEvents = (): void => {
      flushTimer = null
      if (pendingCoreEvents.length === 0) return
      const newestFirst = pendingCoreEvents.splice(0).reverse()
      setEvents((current) => prependCoreEvents(current, newestFirst, MAX_VISIBLE_EVENTS))
    }

    const ordinaryChatNavigator = createOrdinaryChatNavigator(api, (target) => {
      if (!chatLifecycleGuardRef.current(target.chatId)) return
      changeWorkspace(target.workspacePath)
      setChatId(target.chatId)
      setView('chat')
      setSidebarCollapsed(false)
      setDockPanel(null)
      setSummaryOpen(false)
      setSettingsOpen(false)
      setMobileNavOpen(false)
      setShortcutsOpen(false)
    })

    const unsubscribe = api.subscribe((event) => {
      if (event.kind === 'ordinary-chat-admitted') {
        // This is a private owner-Shell notification, not a Core journal event.
        setChatRevision(value => value + 1)
        if (chatLifecycleGuardRef.current(event.chatId)) void ordinaryChatNavigator.open(event.chatId)
        return
      }
      if (event.kind === 'ordinary-project-created') {
        // Refresh after receipt acknowledgement or owner transport reconnect.
        setChatRevision(value => value + 1)
        return
      }
      if (event.kind === 'state') {
        setState(event.state)
        return
      }
      if (event.kind === 'update') {
        setUpdate(event.status)
        return
      }
      if (event.kind === 'repair') {
        setRepair(event.status)
        return
      }
      if (event.kind === 'diagnostic') {
        setShellDiagnostics((current) => [event.diagnostic, ...current.filter((item) => item.event !== event.diagnostic.event)].slice(0, 16))
        return
      }
      // Состояние речевого рантайма слушает только его собственный экран:
      // в общую ленту событий оно не попадает.
      if (event.kind !== 'core-event') {
        return
      }
      if (event.event.eventType === 'agentic_browser_session.result') return
      pendingCoreEvents.push(event.event)
      if (flushTimer === null) flushTimer = window.setTimeout(flushCoreEvents, 8)
    })

    void api.invoke('shell.getState', {}).then((outcome) => {
      if (outcome.ok) {
        setState(outcome.value)
      }
    })

    void api.invoke('update.getStatus', {}).then((outcome) => {
      if (outcome.ok) setUpdate(outcome.value)
    })
    void api.invoke('repair.getStatus', {}).then((outcome) => {
      if (outcome.ok) setRepair(outcome.value)
    })

    return () => {
      if (flushTimer !== null) window.clearTimeout(flushTimer)
      flushCoreEvents()
      ordinaryChatNavigator.dispose()
      unsubscribe()
    }
  }, [api, changeWorkspace])

  useEffect(() => {
    if (!api) {
      setIdentityLoaded(true)
      return
    }
    void api
      .invoke('identity.get', {})
      .then((outcome) => {
        if (outcome.ok) setIdentity(outcome.value)
      })
      .finally(() => setIdentityLoaded(true))
  }, [api])

  const pendingApprovals = useMemo(() => countPendingApprovals(events, resolvedApprovalIds), [events, resolvedApprovalIds])
  const [sidebarNavigationBlocked, setSidebarNavigationBlocked] = useState<boolean | null>(null)
  const [accessNavigationBlocked, setAccessNavigationBlocked] = useState<boolean | null>(null)
  const [updateNavigationBlocked, setUpdateNavigationBlocked] = useState<boolean | null>(null)
  const [composerNavigation, setComposerNavigation] = useState<{ chatId: string | null; workspace: string | null; safe: boolean } | null>(null)
  const [composerDraftBusy, setComposerDraftBusy] = useState(false)
  const [hiveChatComposerBusy, setHiveChatComposerBusy] = useState<boolean | null>(null)
  const onComposerSafetyChange = useCallback((safety: { readonly chatId: string | null; readonly workspace: string | null; readonly safe: boolean; readonly draftBusy: boolean }) => {
    setComposerNavigation(safety)
    setComposerDraftBusy(safety.draftBusy)
  }, [])
  const composerNavigationMatches = composerNavigation !== null && composerNavigation.chatId === chatId
    && composerNavigation.workspace === workspace
  const composerSafe = composerNavigationMatches && composerNavigation.safe
  const rendererWorkBusy = rendererHasUnsafeWork({
    view,
    passivePanelOpen: dockPanel !== null,
    composerSafe: composerNavigationMatches ? composerNavigation?.safe ?? null : null,
    hiddenDraftBusy: composerDraftBusy,
    hiveComposerBusy: hiveChatComposerBusy,
    pendingApprovals: state?.connection === 'connected' && Array.isArray(state.activeTaskIds) ? pendingApprovals : null,
    settingsOpen,
    reportRequestOpen: reportRequest !== null
  })
  useEffect(() => { api?.setAutoApplyWorkState?.(rendererWorkBusy) }, [api, rendererWorkBusy])
  const uiViewSnapshot: UiViewSnapshot = {
    view, chatId, workspace, auxPanel, settingsOpen, settingsTab: presentedSettingsTab ?? 'unpresented', composerSafe,
    protectedState: state?.connection !== 'connected' || !everConnected || pendingApprovals > 0
      || sidebarNavigationBlocked !== false || accessNavigationBlocked !== false || updateNavigationBlocked !== false
      || mobileNavVisible || shortcutsOpen || hiveChatRequested || reportRequest !== null || update?.phase === 'applying'
      || (summaryOpen && (dockPanel === 'workbench' || dockPanel === 'browser'))
  }
  const lifecycle = useChatLifecycleReadiness(api, uiViewSnapshot, () => setChatRevision(value => value + 1))
  useLayoutEffect(() => { chatLifecycleGuardRef.current = lifecycle.allowChatAction }, [lifecycle.allowChatAction])
  const sidebarShortcutBlocked = settingsOpen || pendingApprovals > 0 || sidebarNavigationBlocked === true
    || accessNavigationBlocked === true || updateNavigationBlocked === true || lifecycle.reservedChatId !== null
    || hiveChatRequested || reportRequest !== null || update?.phase === 'applying'
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      const action = appShortcutAction(event, shortcutsOpen)
      if (!action) return
      if (sidebarShortcutBlocked && !(action === 'help' && shortcutsOpen)) return
      if (action === 'help') {
        event.preventDefault()
        if (shortcutsOpen) setShortcutsOpen(false)
        else {
          shortcutHelpOriginRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null
          setMobileNavOpen(false)
          setShortcutsOpen(true)
        }
        return
      }
      if (shortcutsOpen) return
      if (action === 'sidebar') {
        event.preventDefault()
        if (isNarrowViewport && !mobileNavVisible && isOrdinaryComposerTarget(event.target)) {
          mobileComposerOriginRef.current = { element: event.target, chatId, workspace }
        }
        toggleSidebar()
        return
      }
      if (action === 'new_chat') {
        event.preventDefault()
        // A previous chat may be hidden on another view; require its last exact
        // composer safety receipt rather than assuming an unmounted draft is empty.
        if (!composerSafe) return
        setChatId(null); setView('chat'); setDockPanel(null); setSummaryOpen(false); setMobileNavOpen(false)
        return
      }
      if (action === 'browser' && view === 'chat') {
        event.preventDefault(); setSummaryOpen(false); setDockPanel('browser'); setMobileNavOpen(false)
        return
      }
      if (action === 'browser_address' && view === 'chat' && browserVisible && !mobileNavVisible) {
        const address = document.querySelector<HTMLInputElement>('.browser-session-panel input[type="url"]:not(:disabled)')
        if (!address) return
        event.preventDefault(); address.focus({ preventScroll: true }); address.select()
        return
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [sidebarShortcutBlocked, shortcutsOpen, toggleSidebar, view, composerSafe, browserVisible, mobileNavVisible, isNarrowViewport, chatId, workspace])
  const uiNavigation = useUiViewNavigation(api, { ...uiViewSnapshot,
    protectedState: uiViewSnapshot.protectedState || lifecycle.reservedChatId !== null }, target => {
    if (target.view === 'settings') {
      // Only a safe presentation tab, never provider credentials or account configuration.
      setSettingsTab('appearance')
      setSettingsOpen(true)
    } else if (isUiChatTarget(target)) {
      // Existing ordinary chat in the selected workspace was bound by the owner
      // Shell and checked again by the navigator. Never select another workspace.
      if (!lifecycle.allowChatAction(target.chatId)) return
      setChatId(target.chatId)
      setView('chat')
      setSidebarCollapsed(false)
      if (target.view === 'chat_summary') setSummaryOpen(true)
      else {
        setSummaryOpen(false)
        setDockPanel(target.view === 'chat_context' ? 'context' : null)
      }
    } else {
      setSummaryOpen(false)
      setDockPanel(null)
      setView(target.view)
    }
  })
  useUiSnapshotAttestation(api, () => {
    const presentation = uiNavigation.getSettingsPresentation()
    return { navigationOperationId: presentation?.navigationOperationId ?? null,
      viewGeneration: presentation?.viewGeneration ?? null,
      settingsOpen, settingsTab: presentedSettingsTab ?? 'unpresented',
      protectedState: uiViewSnapshot.protectedState || lifecycle.reservedChatId !== null, composerSafe }
  })
  const uiViewMarker = (target: UiViewTarget['view']): React.JSX.Element | null => {
    const req = uiNavigation.request
    return req && req.target.view === target
      ? <UiViewPresented request={req} ready={matchesUiView(uiViewSnapshot, req.target)
        && (!isUiChatTarget(req.target) || composerSafe)} onPresented={uiNavigation.presented} />
      : null
  }

  const contextTelemetry = useContextTelemetry({ chatId: view === 'chat' ? chatId : null, chatRevision, selectedModel: view === 'chat' ? contextModel : null, events, enabled: view === 'chat' && chatId !== null, loadOlder: traceOpen || summaryVisible || workbenchVisible })

  if (apiMissing) {
    return (
      <main className="shell shell--recovery">
        <h1>{t('Оболочка недоступна')}</h1>
        <p>{t('Мост preload не загрузился. Перезапусти приложение.')}</p>
      </main>
    )
  }

  const connection = state?.connection ?? 'starting'
  // Фазы до первого подключения в сессии сворачиваются в «Запуск»: пилюля
  // перестаёт мигать label'ами на каждом шаге стартовой машины состояний.
  const displayConnection =
    !everConnected && (COLD_START_PHASES.includes(connection) || connection === 'connected')
      ? 'starting'
      : connection
  const personalChatOpen = view === 'chat' && chatId === PERSONAL_CHAT_ID
  const title = personalChatOpen ? t(PERSONAL_CHAT_TITLE) : view === 'chat' ? t('Диалог') : t(VIEWS.find((item) => item.id === view)?.label ?? 'Диалог')
  const showSidePanels = workbenchVisible || browserVisible || traceOpen

  const showBootSplash = !everConnected && !bootBypassed

  return (
    <LocalAssistantAccessProvider connection={connection} events={events} enabled={!showBootSplash}
      projectCreateRootSupported={state?.capabilities.includes('ordinary_project_create_owner_root_v1')===true&&state?.capabilities.includes('ordinary_project_create_queue')===true}
      onUiNavigationBlockedChange={setAccessNavigationBlocked}>
    {showBootSplash ? (
      <div className="boot-splash" role="status" aria-live="polite" aria-label={t('Запуск EvoHime')}>
        <div className="boot-splash__card">
          <div className="boot-splash__emblem" aria-hidden="true">
            <span className="boot-splash__ring" />
            <span className="boot-splash__ring boot-splash__ring--inner" />
            <EvaIcon className="boot-splash__logo" />
          </div>
          <h1 className="boot-splash__title">EvoHime</h1>
          <p className="boot-splash__status">{t(STATE_LABELS[displayConnection])}</p>
          {(displayConnection === 'fatal' || displayConnection === 'version-mismatch') ? (
            <button
              type="button"
              className="boot-splash__bypass"
              onClick={() => setBootBypassed(true)}
            >
              {t('Открыть интерфейс')}
            </button>
          ) : null}
        </div>
      </div>
    ) : null}
    <div className={`shell${traceOpen ? ' shell--trace-open' : ''}${desktopSidebarCollapsed ? ' shell--sidebar-collapsed' : ''}${isNarrowViewport ? ' shell--narrow' : ''}${mobileNavVisible ? ' shell--mobile-nav-open' : ''}${view === 'hive' && desktopSidebarCollapsed ? ' shell--hive' : ''}${showBootSplash ? ' shell--booting' : ''}`} style={sidebar.style}>
      {mobileNavVisible ? (
        <div
          className="sidebar-backdrop"
          aria-hidden="true"
          onClick={() => setMobileNavOpen(false)}
        />
      ) : null}
      <nav id="shell-sidebar" inert={settingsOpen || shortcutsOpen || (isNarrowViewport && !mobileNavVisible)} className="sidebar" aria-label={t('Чаты и навигация')}>
        <div className="sidebar__brand">
          <button
            type="button"
            ref={desktopBrandToggleRef}
            className="sidebar__brand-toggle"
            aria-keyshortcuts="Control+B Control+Shift+S"
            aria-label={isNarrowViewport ? t('Закрыть навигацию') : desktopSidebarCollapsed ? t('Развернуть боковую панель') : t('Свернуть боковую панель')}
            title={isNarrowViewport ? t('Закрыть навигацию') : desktopSidebarCollapsed ? t('Развернуть боковую панель') : t('Свернуть боковую панель')}
            onClick={toggleSidebar}
          >
            <span className="sidebar__logo"><BrandLotus size={20} /></span>
          </button>
          <h1 className="sidebar__title">EvoHime</h1>
          {isNarrowViewport ? (
            <button
              type="button"
              ref={mobileMenuCloseRef}
              className="sidebar__mobile-close"
              aria-label={t('Закрыть навигацию')}
              title={t('Закрыть навигацию')}
              onClick={() => setMobileNavOpen(false)}
            >
              <UiIcon name="x" size={18} />
            </button>
          ) : null}
        </div>

        <nav className="sidebar__nav" aria-label={t('Основная навигация')}>
          <button type="button" className="nav-item" title={t('Главная')} aria-label={t('Главная')} aria-keyshortcuts="Control+N Control+Shift+O"
            aria-current={view === 'chat' && !chatId && !settingsOpen ? 'page' : undefined}
            onClick={() => { setChatId(null); setView('chat'); if (isNarrowViewport) setMobileNavOpen(false) }}>
            <UiIcon name="sparkles" size={19} />
          </button>
          {translate(PRIMARY_VIEWS.map((item) => (
            <NavItem
              key={item.id}
              view={item}
              active={!settingsOpen && item.id === view && (view !== 'chat' || !!chatId)}
              badge={item.id === 'hive' ? pendingApprovals : 0}
              onSelect={(id) => {
                if (id === 'chat') {
                  setSidebarCollapsed(false)
                  openPersonalChatRef.current?.()
                } else setView(id)
                if (isNarrowViewport) setMobileNavOpen(false)
              }}
            />
          )))}
        </nav>

        <div className="sidebar__projects" id="sidebar-projects">
          {lifecycle.blockedAttempt ? <p className="chat-rail__warning" role="status">{t('Чат временно занят. После завершения операции попытку можно повторить.')}</p> : null}
          <ProjectSidebar
            connection={connection}
            events={events}
            viewingChatId={view === 'chat' ? chatId : null}
            everConnected={everConnected}
            workspace={workspace}
            chatId={chatId}
            onWorkspaceChange={changeWorkspace}
            onBeforeChatAction={lifecycle.allowChatAction}
            onRegisterOpenPersonalChat={registerOpenPersonalChat}
            onChatChange={(id, selectedWorkspace) => {
              if (id !== null && !lifecycle.allowChatAction(id)) return
              if (selectedWorkspace !== undefined) {
                workspaceRef.current = selectedWorkspace
                setWorkspace(selectedWorkspace)
              }
              setChatId(id)
              // Starting or picking a chat means going back to the conversation.
              setView('chat')
              if (isNarrowViewport) setMobileNavOpen(false)
            }}
            onOpenHiveChat={() => {
              setHiveChatRequested(true)
              setView('hive')
              if (isNarrowViewport) setMobileNavOpen(false)
            }}
            onUiNavigationBlockedChange={setSidebarNavigationBlocked}
            onChatsChanged={() => setChatRevision((value) => value + 1)}
            revision={chatRevision}
          />
        </div>

        <SidebarAccount
          name={identity?.name ?? null}
          identityTooltip={identityTitle(identity, t)}
          settingsOpen={settingsOpen}
          onOpenSettings={() => {
            setSettingsTab('provider')
            setSettingsOpen(true)
            if (isNarrowViewport) setMobileNavOpen(false)
          }}
        />
        {!isNarrowViewport && !sidebarCollapsed && view === 'chat' ? (
          <SidebarResizeHandle width={sidebar.width} maxWidth={sidebar.maxWidth} onWidthChange={sidebar.changeWidth} />
        ) : null}
      </nav>

      <main className="main" inert={settingsOpen || shortcutsOpen || mobileNavVisible}>
        <header className="topbar">
          <div className="topbar__identity">
            {isNarrowViewport ? (
              <button
                type="button"
                ref={mobileMenuToggleRef}
                className="topbar__menu-btn"
                aria-keyshortcuts="Control+B Control+Shift+S"
                aria-label={t('Открыть навигацию')}
                title={t('Открыть навигацию')}
                aria-expanded={mobileNavVisible}
                aria-controls="shell-sidebar"
                onClick={toggleSidebar}
              >
                <UiIcon name="menu" size={18} />
              </button>
            ) : null}
            <h2 className="topbar__title" title={translate(title)}>{translate(title)}</h2>
            {view === 'hive' ? (
              <span className="topbar__path" title={hiveHeaderProject?.path}>{hiveHeaderProject?.name ?? t('Проект не выбран')}</span>
            ) : personalChatOpen ? null : (
              <span className="topbar__path" title={workspace ?? undefined}>{workspace ?? t('папка не выбрана')}</span>
            )}
          </div>
          <div className="topbar__status-group">
            {view !== 'hive' ? <>
            <div className="topbar__observation"><ActivityIndicator events={events} connected={connection === 'connected'} open={() => setView('scheduled')} /></div>
            <details className="topbar-activity">
              <summary className="topbar__panel-toggle" title={activeTaskIds === null ? t('Проверка активности') : appBusy ? t('Ева работает') : t('Ева ожидает')}>
                {activeTaskIds === null ? t('Проверка активности') : appBusy ? t('Ева работает') : t('Ева ожидает')}
              </summary>
              <div className="topbar-activity__details">
                <strong>{t('Активность Евы')}</strong>
                {activityReason ? <p>{activityReason}</p> : null}
                {activeTaskIds?.length ? <ul>{activeTaskIds.map((id) => <li key={id}><code>{id}</code></li>)}</ul> :
                  activeTaskIds !== null && !appBusy ? <p>{t('Активных задач нет.')}</p> : null}
              </div>
            </details>
            </> : null}
            <UpdateIndicator status={update} busy={appBusy} busyTaskIds={activeTaskIds} busyReason={activityReason}
              onUiNavigationBlockedChange={setUpdateNavigationBlocked} />
            <span className="topbar__divider" aria-hidden="true" />
            <ListeningIndicator events={events} />
            <span className={`status-pill status-pill--${displayConnection}`}>{t(STATE_LABELS[displayConnection])}</span>
          </div>
        </header>

        <RecoveryBanner
          connection={connection}
          events={events}
          onOpenTask={() => setView('chat')}
          taskScoped={false}
        />

        <div className="main__workspace">
          <div className={`main__body${view === 'chat' ? ' main__body--chat' : ''}`}>
            <Suspense fallback={<p role="status">{t('Загрузка')}</p>}>
            {view === 'chat' ? (
              <FileReferencePreview chatId={chatId} workspace={workspace} workbenchVisible={workbenchVisible} onOpenWorkbench={() => { setSummaryOpen(false); setDockPanel('workbench') }}>
              <div
                className={`conversation-layout${!showSidePanels ? ' conversation-layout--chat-only' : ''}${summaryVisible ? ' conversation-layout--summary-open' : ''}`}
              >
                <div className="conversation-chat-column">
                  <TaskTimeline
                    companionAppearance={appearance}
                    pendingApprovals={pendingApprovals}
                    onOpenApprovals={() => setView('hive')}
                    connection={connection}
                    everConnected={everConnected}
                    events={events}
                    workspace={workspace}
                    chatId={chatId}
                    onContextSelection={setContextSelection}
                    onUiNavigationSafetyChange={onComposerSafetyChange}
                    onReportError={(taskId) => {
                      if (!chatId) return
                      setReportRequest({ chatId, taskId, nonce: ++reportNonce.current })
                      setSummaryOpen(false)
                      setDockPanel('context')
                    }}
                    onChatTouched={() => setChatRevision((value) => value + 1)}
                    onChatOpened={(id) => {
                      if (!lifecycle.allowChatAction(id)) return
                      setChatId(id)
                      setChatRevision((value) => value + 1)
                    }}
                    onDelegatedChatOpened={(id,path) => {
                      if (!lifecycle.allowChatAction(id)) return
                      changeWorkspace(path)
                      setView('chat')
                      setChatId(id)
                      setChatRevision((value) => value + 1)
                    }}
                    identityName={identity?.name ?? null}
                    chatRevision={chatRevision}
                    resolvedApprovalIds={resolvedApprovalIds}
                    onApprovalResolved={(id) => setResolvedApprovalIds((current) => current.includes(id) ? current : [...current, id])}
                  />
                  <button
                    type="button"
                    ref={summaryToggleRef}
                    className="conversation-summary-toggle"
                    onClick={() => summaryVisible ? closeSummary() : setSummaryOpen(true)}
                    title={t('Сводка')}
                    aria-label={t('Сводка')}
                    aria-expanded={summaryVisible}
                    aria-haspopup="dialog"
                    aria-controls={summaryVisible ? 'chat-summary' : undefined}
                    onKeyDown={(event) => {
                      if (summaryVisible && event.key === 'Escape') {
                        event.stopPropagation()
                        closeSummary()
                      }
                    }}
                  ><UiIcon name="list-checks" size={15} /></button>
                  {summaryVisible ? (
                    <div
                      ref={focusSummaryOverlay}
                      className="conversation-summary-overlay"
                      id="chat-summary"
                      role="dialog"
                      aria-modal={false}
                      aria-label={t('Сводка текущего чата')}
                      tabIndex={-1}
                      onKeyDown={(event) => {
                        if (event.key === 'Escape') {
                          event.stopPropagation()
                          closeSummary()
                        }
                      }}
                    >
                      <Suspense fallback={null}>
                        <ChatSummaryPanel
                          connection={connection}
                          chatId={chatId}
                          chatRevision={chatRevision}
                          telemetry={contextTelemetry}
                          events={events}
                          workspace={workspace}
                          onClose={closeSummary}
                        />
                        {uiViewMarker('chat_summary')}
                      </Suspense>
                    </div>
                  ) : null}
                </div>
                <ChatUtilityDock
                  active={showSidePanels ? dockPanel : null}
                  onToggle={toggleDockPanel}
                  contextControl={chatId !== null ? <ContextIndicator
                    chatId={chatId}
                    selectedModel={contextModel}
                    chatRevision={chatRevision}
                    events={events}
                    telemetry={contextTelemetry}
                    open={traceOpen}
                    onToggle={() => toggleDockPanel('context')}
                  /> : null}
                >
                  <Suspense fallback={<p role="status">{t('Загрузка')}</p>}>
                    {translate(workbenchVisible ? (
                      <WorkbenchPanel
                        connection={connection}
                        chatId={chatId}
                        telemetry={contextTelemetry}
                        workspace={workspace}
                        events={events}
                        onClose={() => setDockPanel(null)}
                      />
                    ) : null)}
                    {translate(browserVisible ? <AgenticBrowserSessionPanel key={chatId ?? "none"} chatId={chatId} workspace={workspace}
                      onChatOpened={id => { if (!lifecycle.allowChatAction(id)) return; setChatId(id); setChatRevision(value => value + 1); window.requestAnimationFrame(() => document.getElementById('task-prompt')?.focus()) }}
                      onClose={() => setDockPanel(null)} /> : null)}
                    {translate(traceOpen ? <TracePanel
                      key={chatId}
                      chatId={chatId}
                      selectedModel={contextModel}
                      chatRevision={chatRevision}
                      telemetry={contextTelemetry}
                      events={events}
                      shellDiagnostics={shellDiagnostics}
                      state={state}
                      update={update}
                      workspace={workspace}
                      reportRequest={reportRequest?.chatId === chatId ? reportRequest : null}
                      onClose={() => { setReportRequest(null); setDockPanel(null) }}
                    /> : null)}
                    {traceOpen ? uiViewMarker('chat_context') : null}
                  </Suspense>
                </ChatUtilityDock>
              </div>
              </FileReferencePreview>
            ) : (
              <div className="main__scroll">
                {translate(view === 'operations' && !settingsOpen ? (
                  <OperationsPanel
                    connection={connection}
                    events={events}
                    repair={repair}
                    onOpenDiagnostics={() => {
                      setSettingsTab('diagnostics')
                      setSettingsOpen(true)
                    }}
                  />
                ) : null)}
                {translate(view === 'hive' ? (
                  <HivePanel
                    connection={connection}
                    events={events}
                    onProjectSelected={setHiveHeaderProject}
                    openChatRequested={hiveChatRequested}
                    onChatRequestHandled={() => setHiveChatRequested(false)}
                    onChatOpened={() => setChatRevision((value) => value + 1)}
                    onChatTouched={() => setChatRevision((value) => value + 1)}
                    onComposerBusyChange={setHiveChatComposerBusy}
                    resolvedApprovalIds={resolvedApprovalIds}
                    onApprovalResolved={(id) => setResolvedApprovalIds((current) => current.includes(id) ? current : [...current, id])}
                  />
                ) : null)}
                {translate(view === 'scheduled' ? <ScheduledPanel connection={connection} events={events} workspace={workspace} /> : null)}
                {translate(view === 'listening' ? <ListeningPanel connection={connection} events={events} /> : null)}
              </div>
            )}
            {uiViewMarker(view)}
            </Suspense>
          </div>

        </div>
      </main>

      {shortcutsOpen ? (
        <div className="settings-modal" role="presentation" onMouseDown={event => {
          if (event.target === event.currentTarget) setShortcutsOpen(false)
        }}>
          <section className="settings-modal__window" role="dialog" aria-modal="true" aria-labelledby="shortcuts-title"
            style={{ width:'min(520px, 100%)', height:'auto', maxHeight:'90vh', aspectRatio:'auto' }}
            onKeyDown={event => {
              if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); setShortcutsOpen(false) }
              else if (event.key === 'Tab') { event.preventDefault(); shortcutHelpCloseRef.current?.focus({ preventScroll: true }) }
            }}>
            <header className="settings-modal__header">
              <h2 id="shortcuts-title">{t('Сочетания клавиш')}</h2>
              <button type="button" ref={shortcutHelpCloseRef} className="settings-modal__close"
                aria-label={t('Закрыть')} onClick={() => setShortcutsOpen(false)}><UiIcon name="x" size={18} /></button>
            </header>
            <div style={{ overflowY:'auto', padding:'0 18px 18px' }}>
              <dl style={{ display:'grid', gap:10, margin:0 }}>
                {([
                  ['Ctrl+B / Ctrl+Shift+S', 'Открыть или закрыть левую панель'],
                  ['Ctrl+N / Ctrl+Shift+O', 'Новый чат'],
                  ['Ctrl+K', 'Выбрать рабочую папку'],
                  ['Ctrl+,', 'Настройки'],
                  ['Ctrl+/', 'Сочетания клавиш'],
                  ['Ctrl+T', 'Открыть браузер'],
                  ['Ctrl+L', 'Адрес страницы (в браузере)']
                ] as const).map(([keys, label]) => (
                  <div key={keys} style={{ display:'flex', alignItems:'baseline', justifyContent:'space-between', flexWrap:'wrap', gap:8 }}>
                    <dt>{t(label)}</dt><dd style={{ margin:0 }}><kbd>{keys}</kbd></dd>
                  </div>
                ))}
              </dl>
            </div>
          </section>
        </div>
      ) : null}
      <Suspense fallback={null}>
      {translate(settingsOpen ? (
        <SettingsModal
          update={update}
          onUpdate={setUpdate}
          workspace={workspace}
          connection={connection}
          events={events}
          repair={repair}
          appearance={appearance}
          saveFailed={saveFailed}
          onAppearanceChange={setAppearance}
          initialTab={settingsTab}
          onTabPresented={setPresentedSettingsTab}
          onClose={() => setSettingsOpen(false)}
        />
      ) : null)}
      {settingsOpen ? uiViewMarker('settings') : null}
      </Suspense>

      <footer className="statusbar">
          <span>{t('Протокол')} {translate(state?.protocol ? `v${state.protocol.major}.${state.protocol.minor}` : '—')}</span>
        <span title={state?.coreVersion ? `Версия runtime-пакета Core: ${state.coreVersion}` : undefined}>
          {t('Core модуль')} {translate(update?.installedModules?.core ?? '—')}
        </span>
        {(state?.reconnectAttempts ?? 0) > 0 ? <span>{t('переподключений:')} {translate(state?.reconnectAttempts)}</span> : null}
        <span className="statusbar__spacer" />
        {state?.reason ? <span className="statusbar__reason">{translate(state.reason)}</span> : null}
      </footer>

    </div>
    </LocalAssistantAccessProvider>
  )
}

/**
 * Индикатор записи в шапке. Виден на любой вкладке: узнать, слушают ли тебя,
 * нельзя ставить в зависимость от того, какой раздел открыт.
 *
 * Fail-visible: пока состояние не пришло, показывается «проверка состояния» с
 * предупреждением, а не «выключено». Утверждать, что микрофон выключен, можно
 * только зная это.
 */
export function ListeningIndicator({
  events
}: {
  readonly events: readonly CoreEvent[]
}): React.JSX.Element {
  const t = useT()
  // `events` holds the newest event first (prepended on receipt below), so
  // the latest match is the FIRST one found — not the last.
  const payload = events.find(
    (event) => event.eventType === 'ambient.state' || event.eventType === 'ambient.status'
  )
  let state: ListeningState | null = null
  let reason: ListeningReason | null = null
  if (payload) {
    try {
      const value = JSON.parse(payload.payload) as { state?: ListeningState; reason?: ListeningReason }
      state = value.state ?? null
      reason = value.reason ?? null
    } catch {
      state = null
    }
  }
  const unknown = state === null || state === 'engine_unavailable'
  const live = state === 'listening' || state === 'starting'
  const title = state === null ? t('Слушание: проверка состояния…') : t(STATE_TITLES[state])
  const tooltip = reason === null ? title : `${title} — ${t(REASON_TEXTS[reason])}`
  return (
    <span
      className={`listening-pill${live ? ' listening-pill--live' : ''}${unknown ? ' listening-pill--unknown' : ''}`}
      role="status"
      title={tooltip}
    >
      <span className="listening-pill__icon" aria-hidden="true">
        <UiIcon name={live ? 'mic' : unknown ? 'alert-triangle' : 'mic-off'} size={13} />
      </span>
      {translate(title)}
    </span>
  )
}

/** Says where the name came from, so an unexpected one is explainable. */
function identityTitle(identity: UserIdentity | null, t: (text: string) => string): string {
  if (!identity) return ''
  const source = {
    github: 'GitHub CLI',
    git: 'git config user.name',
    os: 'учётная запись Windows'
  }[identity.source]
  return `${identity.name} · ${t(source)}`
}

interface NavItemProps {
  readonly view: ViewDescriptor
  readonly active: boolean
  readonly onSelect: (id: ViewId) => void
  readonly badge?: number
}

function NavItem({ view, active, onSelect, badge = 0 }: NavItemProps): React.JSX.Element {
  const t = useT()
  return (
    <button
      type="button"
      className="nav-item"
      aria-current={active ? 'page' : undefined}
      aria-label={badge > 0 ? `${t(view.label)}, ${badge} ${t('Ожидают разрешения')}` : t(view.label)}
      title={t(view.label)}
      onClick={() => onSelect(view.id)}
    >
      <span className="nav-item__icon" aria-hidden="true"><UiIcon name={view.icon} size={18} /></span>
      <span className="nav-item__label">{t(view.label)}</span>
      {badge > 0 ? <span className="nav-item__badge" aria-label={t('Ожидают разрешения')}>{badge > 99 ? '99+' : badge}</span> : null}
    </button>
  )
}

function countPendingApprovals(events: readonly CoreEvent[], resolvedApprovalIds: readonly string[]): number {
  const resolved = collectResolvedApprovalIds(events, resolvedApprovalIds)
  const recoveryBlocked = collectRecoveryBlockedTaskIds(events)
  const pending = new Map<string, { sequence: number; taskId: string; epoch: number }>()
  const newestFirst = [...events].sort((left, right) => right.sequenceId - left.sequenceId)
  for (const event of newestFirst) {
    if (event.eventType !== 'approval.required') continue
    if (event.taskId && recoveryBlocked.has(event.taskId)) continue
    try {
      const parsed = JSON.parse(event.payload) as Record<string, unknown>
      const tagged = parsed['ApprovalRequired']
      const payload = tagged !== null && typeof tagged === 'object' && !Array.isArray(tagged)
        ? tagged as { approval_id?: unknown }
        : parsed as { approval_id?: unknown }
      if (typeof payload.approval_id !== 'string' || payload.approval_id.length === 0 || resolved.has(payload.approval_id)) continue
      if (!pending.has(payload.approval_id)) pending.set(payload.approval_id, { sequence: event.sequenceId, taskId: event.taskId, epoch: event.sessionEpoch ?? 0 })
    } catch {
      // Malformed events are excluded from the badge; Core remains authoritative.
    }
  }
  return [...pending.values()].filter(({ taskId, sequence, epoch }) => !events.some((candidate) => (candidate.sessionEpoch ?? 0) === epoch && candidate.taskId === taskId && candidate.sequenceId > sequence && ['task.completed', 'task.failed', 'task.stopped'].includes(candidate.eventType))).length
}

function sameWorkspacePath(left: string | null, right: string | null): boolean {
  return left === right || (left !== null && right !== null && left.toLowerCase() === right.toLowerCase())
}

const ACTIVE_APP_EVENT_TYPES = new Set([
  'task.started',
  'task.queued',
  'task.running',
  'approval.required',
  'tool.started',
  'agent.message.delta'
])
const TERMINAL_APP_EVENT_TYPES = new Set([
  'task.completed',
  'task.failed',
  'task.stopped',
  'task.cancelled'
])

export function isAppBusy(events: readonly CoreEvent[], repair: RepairStatus | null, activeTaskIds?: readonly string[] | null): boolean {
  if (repair && ['diagnosing', 'repairing', 'committing', 'pushing'].includes(repair.phase)) {
    return true
  }
  if (activeTaskIds !== undefined) return activeTaskIds === null || activeTaskIds.length > 0
  const start = collectSessionStartSequence(events)
  const current = start === 0 ? events : events.filter((event) => event.sequenceId === 0 || event.sequenceId > start)
  const recoveryBlocked = collectRecoveryBlockedTaskIds(current)
  const latestTerminal = new Map<string, number>()
  for (const event of current) {
    if (!event.taskId || !TERMINAL_APP_EVENT_TYPES.has(event.eventType)) continue
    const key = `${event.sessionEpoch ?? 0}:${event.taskId}`
    latestTerminal.set(key, Math.max(latestTerminal.get(key) ?? -1, event.sequenceId))
  }
  return current.some(({ taskId, eventType, sessionEpoch = 0, sequenceId }) => {
    if (!taskId || !ACTIVE_APP_EVENT_TYPES.has(eventType)) return false
    const finished = (id: string): boolean =>
      recoveryBlocked.has(id) || sequenceId <= (latestTerminal.get(`${sessionEpoch}:${id}`) ?? -1)
    if (finished(taskId)) return false
    // Hive role tools are journaled under a child ID, but the parent owns task completion.
    const role = taskId.indexOf(':role-')
    return role < 0 || !finished(taskId.slice(0, role))
  })
}
