import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import { useAppLocale } from './i18n'
import { useShellApi } from './shell-api'
import type { ConnectionState, CoreEvent, ProjectCreateRootStatus } from '@shared/api'
import './local-assistant-pairing.css'

type ScopeKind = 'project' | 'hive_inventory' | 'project_and_hive_inventory' | 'full_control'
type LocalGrant = { connection_id: string; fingerprint: string; state: 'pairing' | 'active' | 'revoked' | 'expired'; version: number; expires_at_ms: number; project_id: string | null; ordinary_chat_readback_supported?: boolean; allow_proposals?: boolean; allow_app_updates?: boolean; allow_global_autonomy?: boolean; allow_ordinary_tasks?: boolean; allow_ordinary_task_selected?: boolean; allow_ui_snapshot?: boolean; allow_ui_window_snapshot?: boolean; allow_chat_management?: boolean; allow_ordinary_chat_readback?: boolean; allow_chat_deletion?: boolean; allow_project_create?: boolean; allow_project_specialists?: boolean; scope_kind?: ScopeKind | null }
type Consent = { fingerprint: string; scope: ScopeKind; project: string; proposals: boolean; appUpdates: boolean; ordinaryTasks: boolean; globalAutonomy: boolean; selectedTask: boolean; uiSnapshot: boolean; windowSnapshot: boolean; chatManagement: boolean; chatDeletion: boolean; chatReadback: boolean; projectCreate: boolean; projectSpecialists: boolean }
// Core's full_control scope covers every project, not necessarily every
// independently granted capability. An existing partial scope must not appear
// as the complete preset after an update adds a new capability.
function fullPresetComplete(grant: LocalGrant): boolean {
  const optional: (keyof LocalGrant)[] = [
    'allow_global_autonomy','allow_ordinary_task_selected','allow_ui_snapshot',
    'allow_ui_window_snapshot','allow_chat_management','allow_chat_deletion',
    'allow_project_create','allow_project_specialists'
  ]
  return grant.scope_kind === 'full_control' && grant.allow_proposals === true
    && grant.allow_app_updates === true && grant.allow_ordinary_tasks === true
    && optional.every(key => typeof grant[key] !== 'boolean' || grant[key] === true)
    && (!(grant.ordinary_chat_readback_supported === true || typeof grant.allow_ordinary_chat_readback === 'boolean')
      || grant.allow_ordinary_chat_readback === true)
}
type LocalProject = { project_id: string; label: string }
type LocalProposal = { connection_id: string; grant_version: number; proposal_id: string; project_id: string; state: 'pending' | 'reviewed' | 'dismissed' | 'cancelled'; goal: string; created_at_ms: number; updated_at_ms: number }
type OwnerOperation = 'local_bridge.owner_list' | 'local_bridge.approve' | 'local_bridge.owner_update_scope' | 'local_bridge.revoke' | 'local_bridge.owner_proposals' | 'local_bridge.owner_review_proposal' | 'local_bridge.owner_dismiss_proposal'
type PendingOperation = { requestId: string; operation: OwnerOperation; connectionId: string; proposalId: string | undefined; projectId: string | undefined; grantVersion: number; consent: Consent | undefined }
const ids = /^local-assistant-[0-9a-f-]{36}$/
const proposalIds = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
function isRecord(value: unknown): value is Record<string, unknown> { return !!value && typeof value === 'object' && !Array.isArray(value) }
function isPositiveInteger(value: unknown): value is number { return typeof value === 'number' && Number.isSafeInteger(value) && value > 0 }
function localGrant(value: unknown): value is LocalGrant {
  if (!isRecord(value)) return false
  return typeof value['connection_id'] === 'string' && ids.test(value['connection_id'])
    && typeof value['fingerprint'] === 'string' && /^[0-9a-f]{64}$/.test(value['fingerprint'])
    && ['pairing','active','revoked','expired'].includes(String(value['state']))
    && isPositiveInteger(value['version']) && isPositiveInteger(value['expires_at_ms'])
    && (value['project_id'] === null || typeof value['project_id'] === 'string')
    && (value['allow_proposals'] === undefined || typeof value['allow_proposals'] === 'boolean')
    && (value['allow_app_updates'] === undefined || typeof value['allow_app_updates'] === 'boolean')
    && (value['allow_app_updates'] !== true || value['scope_kind'] === 'full_control')
    && (value['allow_global_autonomy'] === undefined || typeof value['allow_global_autonomy'] === 'boolean')
    && (value['allow_global_autonomy'] !== true || value['scope_kind'] === 'full_control')
    && (value['allow_ordinary_tasks'] === undefined || typeof value['allow_ordinary_tasks'] === 'boolean')
    && (value['allow_ordinary_tasks'] !== true || value['scope_kind'] === 'full_control')
    && (value['allow_ordinary_task_selected'] === undefined || typeof value['allow_ordinary_task_selected'] === 'boolean')
    && (value['allow_ordinary_task_selected'] !== true || (value['scope_kind'] === 'full_control' && value['allow_ordinary_tasks'] === true))
    && (value['allow_ui_snapshot'] === undefined || typeof value['allow_ui_snapshot'] === 'boolean')
    && (value['allow_ui_snapshot'] !== true || value['scope_kind'] === 'full_control')
    && (value['allow_ui_window_snapshot'] === undefined || typeof value['allow_ui_window_snapshot'] === 'boolean')
    && (value['allow_ui_window_snapshot'] !== true || value['scope_kind'] === 'full_control')
    && (value['allow_chat_management'] === undefined || typeof value['allow_chat_management'] === 'boolean')
    && (value['allow_chat_management'] !== true || (value['scope_kind'] === 'full_control' && value['allow_ordinary_tasks'] === true))
    && (value['ordinary_chat_readback_supported'] === undefined || typeof value['ordinary_chat_readback_supported'] === 'boolean')
    && (value['allow_ordinary_chat_readback'] === undefined || typeof value['allow_ordinary_chat_readback'] === 'boolean')
    && (value['allow_ordinary_chat_readback'] !== true || value['scope_kind'] === 'full_control' || value['scope_kind'] === 'project' || value['scope_kind'] === 'project_and_hive_inventory')
    && (value['allow_chat_deletion'] === undefined || typeof value['allow_chat_deletion'] === 'boolean')
    && (value['allow_chat_deletion'] !== true || (value['scope_kind'] === 'full_control' && value['allow_ordinary_tasks'] === true && value['allow_chat_management'] === true))
    && (value['allow_project_create'] === undefined || typeof value['allow_project_create'] === 'boolean')
    && (value['allow_project_create'] !== true || value['scope_kind'] === 'full_control')
    && (value['allow_project_specialists'] === undefined || typeof value['allow_project_specialists'] === 'boolean')
    && (value['allow_project_specialists'] !== true || value['scope_kind'] === 'full_control')
    && (value['scope_kind'] === undefined || value['scope_kind'] === null || value['scope_kind'] === 'project' || (value['scope_kind'] === 'project_and_hive_inventory' && typeof value['project_id'] === 'string') || (value['scope_kind'] === 'hive_inventory' && value['project_id'] === null && value['allow_proposals'] !== true) || (value['scope_kind'] === 'full_control' && value['project_id'] === null && value['allow_proposals'] === true))
}
function localProject(value: unknown): value is LocalProject {
  return isRecord(value) && typeof value['project_id'] === 'string' && value['project_id'].length <= 128
    && typeof value['label'] === 'string' && value['label'].length <= 160
}
function proposalState(value: unknown): value is LocalProposal['state'] {
  return typeof value === 'string' && ['pending','reviewed','dismissed','cancelled'].includes(value)
}
function localProposal(value: unknown): value is LocalProposal {
  return isRecord(value) && typeof value['connection_id'] === 'string' && ids.test(value['connection_id'])
    && isPositiveInteger(value['grant_version']) && typeof value['proposal_id'] === 'string' && proposalIds.test(value['proposal_id'])
    && typeof value['project_id'] === 'string' && value['project_id'].length <= 128
    && proposalState(value['state']) && typeof value['goal'] === 'string' && value['goal'].length <= 2000
    && isPositiveInteger(value['created_at_ms']) && isPositiveInteger(value['updated_at_ms'])
}
function hasProject(grant: LocalGrant): boolean {
  return grant.scope_kind === 'full_control' || (grant.project_id !== null && grant.scope_kind !== 'hive_inventory')
}
function hasInventory(grant: LocalGrant): boolean {
  return grant.scope_kind === 'hive_inventory' || grant.scope_kind === 'project_and_hive_inventory' || grant.scope_kind === 'full_control'
}
function activeProject(grant: LocalGrant): boolean {
  return grant.state === 'active' && grant.expires_at_ms > Date.now() && hasProject(grant)
}
function consentMatches(grant: LocalGrant, consent: Consent): boolean {
  return grant.fingerprint === consent.fingerprint
    && (grant.scope_kind ?? 'project') === consent.scope
    && (grant.project_id ?? '') === consent.project && (grant.allow_proposals === true) === consent.proposals
    && (grant.allow_app_updates === true) === consent.appUpdates
    && (grant.allow_global_autonomy === true) === consent.globalAutonomy
    && (grant.allow_ordinary_tasks === true) === consent.ordinaryTasks
    && (grant.allow_ordinary_task_selected === true) === consent.selectedTask
    && (grant.allow_ui_snapshot === true) === consent.uiSnapshot
    && (grant.allow_ui_window_snapshot === true) === consent.windowSnapshot
    && (grant.allow_chat_management === true) === consent.chatManagement
    && (grant.allow_ordinary_chat_readback === true) === consent.chatReadback
    && (grant.allow_chat_deletion === true) === consent.chatDeletion
    && (grant.allow_project_create === true) === consent.projectCreate
    && (grant.allow_project_specialists === true) === consent.projectSpecialists
}
function scopeError(code: unknown, en: boolean): string {
  if (code === 'proposal_binding_locked') return en
    ? 'The project cannot be removed or changed because this connection already has proposals. You may still change the project list or permission to send new proposals.'
    : 'Нельзя убрать или заменить проект: в этом подключении уже есть предложения. Можно изменить доступ к списку проектов и право отправлять новые предложения.'
  if (code === 'revision_conflict') return en
    ? 'Access has changed. Review the refreshed permissions before retrying.'
    : 'Доступ изменился. Проверьте обновлённые разрешения перед повтором.'
  if (code === 'fingerprint_mismatch') return en ? 'The fingerprint no longer matches. Review the current connection.' : 'Отпечаток больше не совпадает. Проверьте текущее подключение.'
  return en ? 'Core rejected the local assistant operation.' : 'Core отклонил операцию локального ассистента.'
}
function visibleProposal(proposal: LocalProposal, grants: LocalGrant[]): boolean {
  return grants.some(grant => grant.connection_id === proposal.connection_id && grant.version === proposal.grant_version
    && activeProject(grant) && (grant.scope_kind === 'full_control' || grant.project_id === proposal.project_id))
}

const POLL_INTERVAL_MS = 5_000
type LocalSend = (operation: OwnerOperation, grant?: LocalGrant, proposal?: LocalProposal, consent?: Consent) => Promise<void>
type AccessState = {
  grants: LocalGrant[]; projects: LocalProject[]; proposals: LocalProposal[]
  pending: boolean; message: string; connected: boolean; projectCreateRootSupported:boolean
  send: LocalSend; reopen: (grant: LocalGrant) => void; edit: (grant: LocalGrant) => void; en: boolean
}
const LocalAccessContext = createContext<AccessState | null>(null)
const pairingKey = (grant: LocalGrant) => `pairing:${grant.connection_id}:${grant.version}:${grant.fingerprint}`
// Отсрочка привязана к неизменяемому предложению, а не ревизии разрешения.
const proposalKey = (proposal: LocalProposal) => `proposal:${proposal.connection_id}:${proposal.project_id}:${proposal.proposal_id}`
const editKey = (grant: LocalGrant) => `edit:${grant.connection_id}:${grant.version}:${grant.fingerprint}`
type IncomingRequest = { kind: 'pairing' | 'edit'; key: string; grant: LocalGrant } | { kind: 'proposal'; key: string; proposal: LocalProposal }

export function LocalAssistantAccessProvider({ connection, events, enabled, children, onUiNavigationBlockedChange, projectCreateRootSupported=false }: {
  readonly connection: ConnectionState; readonly events: readonly CoreEvent[]
  readonly enabled: boolean; readonly children: ReactNode; readonly projectCreateRootSupported?:boolean
  readonly onUiNavigationBlockedChange?: (blocked: boolean) => void
}): React.JSX.Element {
  const api = useShellApi()
  const en = useAppLocale() === 'en'
  const connected = enabled && connection === 'connected'
  const [localGrants, setLocalGrants] = useState<LocalGrant[]>([])
  const [localProjects, setLocalProjects] = useState<LocalProject[]>([])
  const [localProposals, setLocalProposals] = useState<LocalProposal[]>([])
  const [dismissed, setDismissed] = useState<ReadonlySet<string>>(() => new Set())
  const [deferredProposals, setDeferredProposals] = useState<ReadonlySet<string>>(() => new Set())
  const [activeRequestKey, setActiveRequestKey] = useState<string | null>(null)
  const [editingKey, setEditingKey] = useState<string | null>(null)
  const [localMessage, setLocalMessage] = useState('')
  const [pending, setPending] = useState(false)
  const [refreshProposals, setRefreshProposals] = useState(false)
  const [uiInventoryReady, setUiInventoryReady] = useState(false)
  const pendingRef = useRef<PendingOperation | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const clearPending = () => {
    pendingRef.current = null
    if (timer.current !== null) clearTimeout(timer.current)
    timer.current = null
    setPending(false)
  }
  useEffect(() => () => {
    pendingRef.current = null
    if (timer.current !== null) clearTimeout(timer.current)
  }, [])
  useEffect(() => {
    if (!connected) {
      clearPending(); setLocalGrants([]); setLocalProjects([]); setLocalProposals([])
      setRefreshProposals(false); setEditingKey(null); setLocalMessage(''); setUiInventoryReady(false)
    }
  }, [connected])
  useEffect(() => {
    const expected = pendingRef.current
    if (!expected) return
    const event = events.find(item => {
      if (item.eventType !== 'local_assistant_bridge.result') return false
      try { return (JSON.parse(item.payload) as {request_id?:unknown}).request_id === expected.requestId } catch { return false }
    })
    if (!event) return
    clearPending()
    if (!connected) return
    const invalid = () => {
      if (expected.operation === 'local_bridge.owner_list' || expected.operation === 'local_bridge.owner_proposals') setUiInventoryReady(false)
      if (expected.operation === 'local_bridge.owner_list') {
        setLocalGrants([]); setLocalProjects([]); setLocalProposals([])
      } else if (expected.operation === 'local_bridge.owner_proposals') setLocalProposals([])
      setLocalMessage(en ? 'Invalid local assistant response.' : 'Некорректный ответ локального ассистента.')
    }
    try {
      const body = JSON.parse(event.payload) as { accepted?: unknown; result?: unknown; error_code?: unknown }
      if (body.accepted !== true) {
        if (expected.operation === 'local_bridge.owner_list' || expected.operation === 'local_bridge.owner_proposals') setUiInventoryReady(false)
        if (expected.operation === 'local_bridge.owner_list') {
          setLocalGrants([]); setLocalProjects([]); setLocalProposals([])
        } else if (expected.operation === 'local_bridge.owner_proposals') setLocalProposals([])
        if (expected.operation === 'local_bridge.owner_update_scope' && (body.error_code === 'revision_conflict' || body.error_code === 'fingerprint_mismatch')) {
          setEditingKey(null)
          setLocalGrants(previous => previous.filter(grant => grant.connection_id !== expected.connectionId))
          setLocalProposals(previous => previous.filter(proposal => proposal.connection_id !== expected.connectionId))
        }
        setLocalMessage(scopeError(body.error_code, en))
        return
      }
      const result = body.result
      if (expected.operation === 'local_bridge.owner_list' && isRecord(result)) {
        const grants = result['grants']; const projects = result['projects']
        if (!Array.isArray(grants) || grants.length > 64 || !grants.every(localGrant)
          || !Array.isArray(projects) || projects.length > 64 || !projects.every(localProject)) { invalid(); return }
        setLocalGrants(grants); setLocalProjects(projects)
        setLocalProposals(previous => previous.filter(proposal => visibleProposal(proposal, grants)))
        const keys = new Set(grants.filter(grant => grant.state === 'pairing').map(pairingKey))
        setDismissed(previous => new Set([...previous].filter(key => keys.has(key))))
        // Список предложений ограничен, поэтому не забываем отсрочку лишь
        // потому, что запрос временно не вошёл в выдачу. Отзываем её только
        // вместе с соответствующим проектом/подключением, а не при смене ревизии.
        const activePrefixes = grants.filter(activeProject)
          .map(grant => grant.scope_kind === 'full_control' ? `proposal:${grant.connection_id}:` : `proposal:${grant.connection_id}:${grant.project_id}:`)
        setDeferredProposals(previous => new Set([...previous].filter(key => activePrefixes.some(prefix => key.startsWith(prefix)))))
        setRefreshProposals(grants.some(activeProject))
        setUiInventoryReady(!grants.some(activeProject))
      } else if (expected.operation === 'local_bridge.owner_proposals' && isRecord(result)) {
        const proposals = result['proposals']
        if (!Array.isArray(proposals) || proposals.length > 64 || !proposals.every(localProposal)) { invalid(); return }
        setLocalProposals(proposals)
        setUiInventoryReady(true)
      } else if ((expected.operation === 'local_bridge.approve' || expected.operation === 'local_bridge.owner_update_scope' || expected.operation === 'local_bridge.revoke') && localGrant(result) && result.connection_id === expected.connectionId) {
        if (result.version !== expected.grantVersion + 1
          || (expected.operation !== 'local_bridge.revoke' && (!expected.consent || result.state !== 'active' || !consentMatches(result, expected.consent)))
          || (expected.operation === 'local_bridge.revoke' && result.state !== 'revoked')) { invalid(); return }
        setLocalGrants(previous => previous.map(grant => grant.connection_id === result.connection_id ? result : grant))
        setLocalProposals(previous => previous.filter(proposal => proposal.connection_id !== result.connection_id))
        setRefreshProposals(activeProject(result))
        if (expected.operation === 'local_bridge.owner_update_scope') setEditingKey(null)
        setLocalMessage(en ? 'Core confirmed the grant change.' : 'Core подтвердил изменение доступа.')
      } else if ((expected.operation === 'local_bridge.owner_review_proposal' || expected.operation === 'local_bridge.owner_dismiss_proposal') && isRecord(result)) {
        const id = result['proposal_id']; const state = result['state']; const updatedAt = result['updated_at_ms']
        if (id !== expected.proposalId || result['project_id'] !== expected.projectId || !proposalState(state) || state !== (expected.operation === 'local_bridge.owner_review_proposal' ? 'reviewed' : 'dismissed') || !isPositiveInteger(updatedAt)) { invalid(); return }
        setLocalProposals(previous => previous.map(proposal => proposal.connection_id === expected.connectionId && proposal.proposal_id === id
          && proposal.project_id === result['project_id'] ? { ...proposal, state, updated_at_ms: updatedAt } : proposal))
        setLocalMessage(en ? 'Proposal status updated; no task was started.' : 'Статус предложения изменён, задача не запущена.')
      } else invalid()
    } catch { invalid() }
  }, [events, en, connected])
  const localSend: LocalSend = async (operation, grant, proposal, consent) => {
    if (!api || !connected || pendingRef.current !== null) return
    const scopeChange = operation === 'local_bridge.approve' || operation === 'local_bridge.owner_update_scope'
    if (scopeChange) {
      const expectedState = operation === 'local_bridge.approve' ? 'pairing' : 'active'
      if (!grant || !consent || grant.state !== expectedState || grant.expires_at_ms <= Date.now()
        || !localGrants.some(current => pairingKey(current) === pairingKey(grant) && current.state === expectedState)
        || consent.fingerprint !== grant.fingerprint
        || !['project', 'hive_inventory', 'project_and_hive_inventory', 'full_control'].includes(consent.scope)
        || ((consent.scope === 'project' || consent.scope === 'project_and_hive_inventory') && !localProjects.some(project => project.project_id === consent.project))
        || (consent.scope === 'hive_inventory' && (consent.project !== '' || consent.proposals))
        || (consent.scope === 'full_control' && (consent.project !== '' || !consent.proposals))
        || ((consent.appUpdates || consent.ordinaryTasks) && consent.scope !== 'full_control')
        || (consent.globalAutonomy && (consent.scope !== 'full_control' || typeof grant.allow_global_autonomy !== 'boolean'))
        || (consent.selectedTask && (!consent.ordinaryTasks || consent.scope !== 'full_control' || typeof grant.allow_ordinary_task_selected !== 'boolean'))
        || (consent.uiSnapshot && (consent.scope !== 'full_control' || typeof grant.allow_ui_snapshot !== 'boolean'))
        || (consent.windowSnapshot && (consent.scope !== 'full_control' || typeof grant.allow_ui_window_snapshot !== 'boolean'))
        || (consent.chatManagement && (!consent.ordinaryTasks || consent.scope !== 'full_control' || typeof grant.allow_chat_management !== 'boolean'))
        || (consent.chatDeletion && (!consent.chatManagement || consent.scope !== 'full_control' || typeof grant.allow_chat_deletion !== 'boolean'))
        || (consent.chatReadback && (consent.scope !== 'full_control' || !(grant.ordinary_chat_readback_supported === true || typeof grant.allow_ordinary_chat_readback === 'boolean')))
        || (consent.projectCreate && (consent.scope !== 'full_control' || typeof grant.allow_project_create !== 'boolean'))
        || (consent.projectSpecialists && (consent.scope !== 'full_control' || typeof grant.allow_project_specialists !== 'boolean'))) return
    }
    if (operation === 'local_bridge.revoke' && (!grant || grant.state === 'revoked')) return
    if ((operation === 'local_bridge.owner_review_proposal' || operation === 'local_bridge.owner_dismiss_proposal')
      && (!proposal || !visibleProposal(proposal, localGrants) || proposal.state !== 'pending'
        || !localProposals.some(current => proposalKey(current) === proposalKey(proposal) && current.state === 'pending' && current.grant_version === proposal.grant_version && current.goal === proposal.goal))) return
    const requestId = crypto.randomUUID()
    const connectionId = proposal?.connection_id ?? grant?.connection_id ?? 'local-assistant-list'
    pendingRef.current = { requestId, operation, connectionId, proposalId: proposal?.proposal_id, projectId: proposal?.project_id, grantVersion: grant?.version ?? proposal?.grant_version ?? 0, consent }
    setPending(true)
    const readOnly = operation === 'local_bridge.owner_list' || operation === 'local_bridge.owner_proposals'
    if (!readOnly) setLocalMessage(en ? 'Waiting for Core…' : 'Ожидаем Core…')
    timer.current = setTimeout(() => {
      if (pendingRef.current?.requestId !== requestId) return
      if (readOnly) setUiInventoryReady(false)
      clearPending()
      setLocalMessage(en ? 'Core did not confirm the operation. The list will be refreshed automatically.' : 'Core не подтвердил операцию. Список обновится автоматически.')
    },10_000)
    try {
      const response = await api.invoke('core.remoteConversationChannels', {
        operation, connectionId,
        payload: scopeChange && grant && consent ? JSON.stringify(consent.scope === 'hive_inventory'
          ? { fingerprint:grant.fingerprint, scope_kind:'hive_inventory' }
          : consent.scope === 'full_control' ? { fingerprint:grant.fingerprint, scope_kind:'full_control', allow_proposals:true, allow_app_updates:consent.appUpdates, ...(typeof grant.allow_global_autonomy === 'boolean' ? {allow_global_autonomy:consent.globalAutonomy} : {}), allow_ordinary_tasks:consent.ordinaryTasks, ...(typeof grant.allow_ordinary_task_selected === 'boolean' ? {allow_ordinary_task_selected:consent.selectedTask} : {}), ...(typeof grant.allow_ui_snapshot === 'boolean' ? {allow_ui_snapshot:consent.uiSnapshot} : {}), ...(typeof grant.allow_ui_window_snapshot === 'boolean' ? {allow_ui_window_snapshot:consent.windowSnapshot} : {}), ...(typeof grant.allow_chat_management === 'boolean' ? {allow_chat_management:consent.chatManagement} : {}), ...(grant.ordinary_chat_readback_supported === true || typeof grant.allow_ordinary_chat_readback === 'boolean' ? {allow_ordinary_chat_readback:consent.chatReadback} : {}), ...(typeof grant.allow_chat_deletion === 'boolean' ? {allow_chat_deletion:consent.chatDeletion} : {}), ...(typeof grant.allow_project_create === 'boolean' ? {allow_project_create:consent.projectCreate} : {}), ...(typeof grant.allow_project_specialists === 'boolean' ? {allow_project_specialists:consent.projectSpecialists} : {}) }
          : { fingerprint:grant.fingerprint, ...(operation === 'local_bridge.owner_update_scope' || consent.scope !== 'project' ? {scope_kind:consent.scope} : {}),
              project_id:consent.project, allow_proposals:consent.proposals })
          : proposal ? JSON.stringify({ proposal_id:proposal.proposal_id,
            ...(localGrants.some(current => current.connection_id === proposal.connection_id && current.version === proposal.grant_version && current.scope_kind === 'full_control') ? {project_id:proposal.project_id} : {}) }) : '',
        expectedVersion: proposal?.grant_version ?? grant?.version ?? 0, idempotencyKey:requestId,
      })
      if (!response.ok && pendingRef.current?.requestId === requestId) { if (readOnly) setUiInventoryReady(false); clearPending(); setLocalMessage(response.message) }
    } catch { if (pendingRef.current?.requestId === requestId) { if (readOnly) setUiInventoryReady(false); clearPending(); setLocalMessage(en ? 'Core unavailable' : 'Core недоступен') } }
  }
  // Core отвечает событиями; пока окно открыто, читаем состояние одним запросом за раз.
  const sendRef = useRef(localSend)
  sendRef.current = localSend
  useEffect(() => {
    if (!connected) return
    const poll = () => {
      if (document.visibilityState === 'visible') void sendRef.current('local_bridge.owner_list')
    }
    poll()
    const interval = window.setInterval(poll, POLL_INTERVAL_MS)
    document.addEventListener('visibilitychange', poll)
    return () => {
      window.clearInterval(interval)
      document.removeEventListener('visibilitychange', poll)
    }
  }, [connected])
  useEffect(() => {
    if (!connected || !refreshProposals || pending || document.visibilityState !== 'visible') return
    setRefreshProposals(false)
    void sendRef.current('local_bridge.owner_proposals')
  }, [connected, refreshProposals, pending])
  const visibleProposals = connected ? localProposals.filter(proposal => visibleProposal(proposal, localGrants)) : []
  // Новые запросы не перехватывают уже открытое окно согласия. Следующий
  // запрос показываем только после решения, отсрочки или отзыва предыдущего.
  const editingGrant = editingKey === null ? undefined : localGrants.find(grant => editKey(grant) === editingKey && grant.state === 'active' && grant.expires_at_ms > Date.now())
  useEffect(() => {
    if (connected && editingKey !== null && !editingGrant) {
      setEditingKey(null)
      setLocalMessage(scopeError('revision_conflict', en))
    }
  }, [connected, editingKey, editingGrant, en])
  const queue: IncomingRequest[] = connected ? [
    ...(editingGrant ? [{kind:'edit', key:editKey(editingGrant), grant:editingGrant} as IncomingRequest] : []),
    ...localGrants.filter(grant => grant.state === 'pairing' && grant.expires_at_ms > Date.now() && !dismissed.has(pairingKey(grant)))
      .map((grant): IncomingRequest => ({kind:'pairing', key:pairingKey(grant), grant})),
    ...visibleProposals.filter(proposal => proposal.state === 'pending' && !deferredProposals.has(proposalKey(proposal)))
      .map((proposal): IncomingRequest => ({kind:'proposal', key:proposalKey(proposal), proposal}))
  ] : []
  const activeRequest = queue.find(request => request.key === activeRequestKey) ?? queue[0]
  const pendingOwnerMutation = pending && pendingRef.current !== null && !['local_bridge.owner_list', 'local_bridge.owner_proposals'].includes(pendingRef.current.operation)
  const uiNavigationBlocked = !uiInventoryReady || activeRequest !== undefined || editingKey !== null || pendingOwnerMutation
  useLayoutEffect(() => {
    onUiNavigationBlockedChange?.(uiNavigationBlocked)
  }, [uiNavigationBlocked, onUiNavigationBlockedChange])
  useEffect(() => { setActiveRequestKey(activeRequest?.key ?? null) }, [activeRequest?.key])
  const access: AccessState = {
    grants: localGrants, projects: localProjects, proposals: visibleProposals,
    pending, message: localMessage, connected, projectCreateRootSupported, send: localSend, en,
    reopen: grant => setDismissed(previous => new Set([...previous].filter(key => key !== pairingKey(grant)))),
    edit: grant => { setLocalMessage(''); setEditingKey(editKey(grant)) }
  }
  return <LocalAccessContext.Provider value={access}>
    {children}
    {activeRequest?.kind === 'proposal' ? <ProposalConsentDialog key={activeRequest.key} proposal={activeRequest.proposal} access={access}
      onLater={() => setDeferredProposals(previous => new Set([...previous, activeRequest.key]))}/> :
      activeRequest ? <PairingConsentDialog key={activeRequest.key} grant={activeRequest.grant} access={access} editing={activeRequest.kind === 'edit'}
        onLater={() => activeRequest.kind === 'edit' ? setEditingKey(null) : setDismissed(previous => new Set([...previous, activeRequest.key]))}/> : null}
  </LocalAccessContext.Provider>
}

function PairingConsentDialog({ grant, access, onLater, editing }: { grant: LocalGrant; access: AccessState; onLater: () => void; editing: boolean }): React.JSX.Element {
  const { en, projects, pending, send, message } = access
  const dialog = useRef<HTMLDialogElement>(null)
  type Choice = 'full' | 'custom' | 'project' | 'inventory'
  const [choice, setChoice] = useState<Choice>(editing && grant.scope_kind === 'full_control' ? (fullPresetComplete(grant) ? 'full' : 'custom') :
    editing && grant.scope_kind === 'hive_inventory' ? 'inventory' : 'project')
  const [includeInventory, setIncludeInventory] = useState(editing && grant.scope_kind === 'project_and_hive_inventory')
  const [project, setProject] = useState(editing ? grant.project_id ?? '' : '')
  const [verified, setVerified] = useState(false)
  const [proposals, setProposals] = useState(editing && grant.allow_proposals === true)
  const globalAutonomySupported = typeof grant.allow_global_autonomy === 'boolean'
  const selectedTaskSupported = typeof grant.allow_ordinary_task_selected === 'boolean'
  const snapshotSupported = typeof grant.allow_ui_snapshot === 'boolean'
  const windowSnapshotSupported = typeof grant.allow_ui_window_snapshot === 'boolean'
  const archiveSupported = typeof grant.allow_chat_management === 'boolean'
  const chatReadbackSupported = grant.ordinary_chat_readback_supported === true || typeof grant.allow_ordinary_chat_readback === 'boolean'
  const deletionSupported = archiveSupported && typeof grant.allow_chat_deletion === 'boolean'
  const projectCreateSupported = typeof grant.allow_project_create === 'boolean'
  const projectSpecialistsSupported = typeof grant.allow_project_specialists === 'boolean'
  // A new explicit Full access choice includes all capabilities this Core
  // advertises. Editing an existing full grant starts from its exact consent.
  const [fullOptionalCapabilities, setFullOptionalCapabilities] = useState({
    appUpdates: editing && grant.allow_app_updates === true,
    ordinaryTasks: editing && grant.allow_ordinary_tasks === true,
    globalAutonomy: editing && grant.allow_global_autonomy === true,
    selectedTask: editing && grant.allow_ordinary_task_selected === true,
    uiSnapshot: editing && grant.allow_ui_snapshot === true,
    windowSnapshot: editing && grant.allow_ui_window_snapshot === true,
    chatManagement: editing && grant.allow_chat_management === true,
    chatDeletion: editing && grant.allow_chat_deletion === true,
    chatReadback: editing && grant.allow_ordinary_chat_readback === true,
    projectCreate: editing && grant.allow_project_create === true,
    projectSpecialists: editing && grant.allow_project_specialists === true
  })
  useEffect(() => {
    const element = dialog.current
    if (element && !element.open) element.showModal()
    return () => { if (element?.open) element.close() }
  }, [])
  const choose = (next: Choice) => {
    if (next === choice) return
    setChoice(next)
    setVerified(false)
    setIncludeInventory(false)
    setProposals(false)
    setFullOptionalCapabilities(next === 'full'
      ? {appUpdates:true,ordinaryTasks:true,globalAutonomy:globalAutonomySupported,selectedTask:selectedTaskSupported,
        uiSnapshot:snapshotSupported,windowSnapshot:windowSnapshotSupported,
        chatManagement:archiveSupported,chatDeletion:deletionSupported,chatReadback:chatReadbackSupported,projectCreate:projectCreateSupported,projectSpecialists:projectSpecialistsSupported}
      : next === 'custom' && (choice === 'full' || choice === 'custom')
        ? fullOptionalCapabilities
        : {appUpdates:false,ordinaryTasks:false,globalAutonomy:false,selectedTask:false,uiSnapshot:false,
          windowSnapshot:false,chatManagement:false,chatDeletion:false,chatReadback:false,projectCreate:false,projectSpecialists:false})
  }
  const fullAccess = choice === 'full' || choice === 'custom'
  const customAccess = choice === 'custom'
  const projectAccess = choice === 'project'
  const scope: ScopeKind = fullAccess ? 'full_control' : projectAccess ? (includeInventory ? 'project_and_hive_inventory' : 'project') : 'hive_inventory'
  const selectedProject = projectAccess ? project : ''
  const selectedProposals = fullAccess || (projectAccess && proposals)
  // Existing full grants keep every exact flag until the owner chooses the
  // full preset or changes an individual permission in Custom.
  const selectedAppUpdates = fullAccess && fullOptionalCapabilities.appUpdates
  const selectedOrdinaryTasks = fullAccess && fullOptionalCapabilities.ordinaryTasks
  const selectedGlobalAutonomy = fullAccess && globalAutonomySupported && fullOptionalCapabilities.globalAutonomy
  const selectedTask = fullAccess && selectedTaskSupported && fullOptionalCapabilities.selectedTask && selectedOrdinaryTasks
  const selectedUiSnapshot = fullAccess && snapshotSupported && fullOptionalCapabilities.uiSnapshot
  const selectedWindowSnapshot = fullAccess && windowSnapshotSupported && fullOptionalCapabilities.windowSnapshot
  const selectedChatManagement = fullAccess && archiveSupported && fullOptionalCapabilities.chatManagement && selectedOrdinaryTasks
  const selectedChatDeletion = selectedChatManagement && deletionSupported && fullOptionalCapabilities.chatDeletion
  const selectedChatReadback = fullAccess && chatReadbackSupported && fullOptionalCapabilities.chatReadback
  const selectedProjectCreate = fullAccess && projectCreateSupported && fullOptionalCapabilities.projectCreate
  const selectedProjectSpecialists = fullAccess && projectSpecialistsSupported && fullOptionalCapabilities.projectSpecialists
  const changeCapability = (key: keyof typeof fullOptionalCapabilities, value: boolean) => {
    setFullOptionalCapabilities(previous => ({...previous,[key]:value}))
    setVerified(false)
  }
  const includedCapabilities = [
    ...(selectedAppUpdates ? [en ? 'update checks' : 'проверка обновлений'] : []),
    ...(selectedOrdinaryTasks ? [en ? 'read-only project tasks' : 'задачи проекта только на чтение'] : []),
    ...(selectedGlobalAutonomy ? [en ? 'global autonomy run and drain' : 'run и drain глобальной автономности'] : []),
    ...(selectedTask ? [en ? 'verified-free route selection' : 'выбор проверенного бесплатного маршрута'] : []),
    ...(selectedUiSnapshot ? [en ? 'appearance snapshots' : 'снимки оформления'] : []),
    ...(selectedWindowSnapshot ? [en ? 'Eva window snapshots' : 'снимки окна Евы'] : []),
    ...(selectedChatManagement ? [en ? 'archive and restore eligible new API test chats' : 'архивирование и восстановление подходящих новых API-тест-чатов'] : []),
    ...(selectedChatDeletion ? [en ? 'hide eligible new API test chats' : 'скрытие подходящих новых API-тест-чатов'] : []),
    ...(selectedChatReadback ? [en ? 'read-only metadata for ordinary chats and goals' : 'метаданные обычных чатов и целей только для чтения'] : []),
    ...(selectedProjectCreate ? [en ? 'ordinary project creation in owner-selected folders' : 'создание обычных проектов в выбранных владельцем папках'] : []),
    ...(selectedProjectSpecialists ? [en ? 'manual specialist management for exact registered projects' : 'управление ручными специалистами в точных зарегистрированных проектах'] : [])
  ]
  const notGrantedCapabilities = [
    ...(!selectedAppUpdates ? [en ? 'update checks' : 'проверка обновлений'] : []),
    ...(!selectedOrdinaryTasks ? [en ? 'read-only project tasks' : 'задачи проекта только на чтение'] : []),
    ...(globalAutonomySupported && !selectedGlobalAutonomy ? [en ? 'global autonomy run and drain' : 'run и drain глобальной автономности'] : []),
    ...(selectedTaskSupported && !selectedTask ? [en ? 'verified-free route selection' : 'выбор проверенного бесплатного маршрута'] : []),
    ...(snapshotSupported && !selectedUiSnapshot ? [en ? 'appearance snapshots' : 'снимки оформления'] : []),
    ...(windowSnapshotSupported && !selectedWindowSnapshot ? [en ? 'Eva window snapshots' : 'снимки окна Евы'] : []),
    ...(archiveSupported && !selectedChatManagement ? [en ? 'API test chat archive and restore' : 'архивирование и восстановление API-тест-чатов'] : []),
    ...(deletionSupported && !selectedChatDeletion ? [en ? 'API test chat removal' : 'удаление API-тест-чатов'] : []),
    ...(chatReadbackSupported && !selectedChatReadback ? [en ? 'ordinary chat and goal metadata' : 'метаданные обычных чатов и целей'] : []),
    ...(projectCreateSupported && !selectedProjectCreate ? [en ? 'ordinary project creation' : 'создание обычных проектов'] : []),
    ...(projectSpecialistsSupported && !selectedProjectSpecialists ? [en ? 'manual specialist management' : 'управление ручными специалистами'] : [])
  ]
  const changed = !editing || (grant.scope_kind ?? 'project') !== scope || (grant.project_id ?? '') !== selectedProject || (grant.allow_proposals === true) !== selectedProposals || (grant.allow_app_updates === true) !== selectedAppUpdates || (grant.allow_global_autonomy === true) !== selectedGlobalAutonomy || (grant.allow_ordinary_tasks === true) !== selectedOrdinaryTasks || (grant.allow_ordinary_task_selected === true) !== selectedTask || (grant.allow_ui_snapshot === true) !== selectedUiSnapshot || (grant.allow_ui_window_snapshot === true) !== selectedWindowSnapshot || (grant.allow_chat_management === true) !== selectedChatManagement || (grant.allow_chat_deletion === true) !== selectedChatDeletion || (grant.allow_ordinary_chat_readback === true) !== selectedChatReadback || (grant.allow_project_create === true) !== selectedProjectCreate || (grant.allow_project_specialists === true) !== selectedProjectSpecialists
  const valid = verified && changed && (!projectAccess || projects.some(item => item.project_id === project))
  const expiry = new Date(grant.expires_at_ms).toLocaleString(en ? 'en-US' : 'ru-RU')
  return <dialog ref={dialog} className="local-assistant-dialog local-assistant-pairing-dialog" aria-labelledby="local-assistant-dialog-title" onKeyDown={event => {
    if (event.key === 'Escape') event.stopPropagation()
  }} onCancel={event => {
    event.preventDefault()
    if (!pending) onLater()
  }}>
    <header className="local-assistant-pairing-header">
      <div>
        <h2 id="local-assistant-dialog-title">{editing ? (en ? 'Change local assistant permissions' : 'Изменить доступ локального ассистента') : (en ? 'Connect a local assistant?' : 'Подключить локального ассистента?')}</h2>
        <p>{editing ? (en ? `Access expires on ${expiry}. Changing permissions does not extend it.` : `Доступ действует до ${expiry}. Изменение разрешений не продлевает его.`) : (en ? 'Access lasts 24 hours.' : 'Доступ действует 24 часа.')}</p>
      </div>
      {!editing ? <span className="local-assistant-pairing-badge" aria-hidden="true">{en ? '24 h' : '24 ч'}</span> : null}
    </header>
    <div className="local-assistant-pairing-content">
      <fieldset disabled={pending} className="local-assistant-pairing-scope">
        <legend>{en ? 'Choose access' : 'Выберите доступ'}</legend>
        <div className="local-assistant-pairing-choices">
          <label className="local-assistant-pairing-choice" data-selected={choice === 'full'}>
            <input type="radio" name="local-assistant-scope" checked={choice === 'full'} onChange={() => choose('full')} aria-label={en ? 'Full access' : 'Полный доступ'}/>
            <span><strong>{en ? 'Full access' : 'Полный доступ'}</strong><small>{en ? 'All currently supported functions' : 'Все поддерживаемые возможности'}</small></span>
          </label>
          <label className="local-assistant-pairing-choice" data-selected={choice === 'project'}>
            <input type="radio" name="local-assistant-scope" checked={choice === 'project'} onChange={() => choose('project')} aria-label={en ? 'Status of one Hive project' : 'Статус одного проекта Улья'}/>
            <span><strong>{en ? 'One project' : 'Один проект'}</strong><small>{en ? 'Status and optional proposals' : 'Статус и предложения по выбору'}</small></span>
          </label>
          <label className="local-assistant-pairing-choice" data-selected={choice === 'custom'}>
            <input type="radio" name="local-assistant-scope" checked={customAccess} onChange={() => choose('custom')} aria-label={en ? 'Custom full access' : 'Настраиваемый полный доступ'}/>
            <span><strong>{en ? 'Custom' : 'Настроить'}</strong><small>{en ? 'Full project scope; choose fewer capabilities' : 'Все проекты; выберите меньше возможностей'}</small></span>
          </label>
          <label className="local-assistant-pairing-choice" data-selected={choice === 'inventory'}>
            <input type="radio" name="local-assistant-scope" checked={choice === 'inventory'} onChange={() => choose('inventory')} aria-label={en ? 'Read-only project list' : 'Список проектов'}/>
            <span><strong>{en ? 'Project list' : 'Список проектов'}</strong><small>{en ? 'Names and status only' : 'Только названия и статус'}</small></span>
          </label>
        </div>
        {fullAccess ? <section className="local-assistant-pairing-summary" aria-label={en ? 'Full access capabilities' : 'Возможности полного доступа'}>
          <p><strong>{en ? 'Included in this approval:' : 'В это разрешение входят:'}</strong> {en ? 'All-project Hive controls and schedules; approved Eva navigation and project chat context or summary; owner-reviewed proposals' : 'Управление проектами Улья и расписаниями; разрешённые переходы по Еве и контекст или сводка чата проекта; предложения на просмотр владельцем'}{includedCapabilities.length ? `; ${includedCapabilities.join(en ? '; ' : '; ')}` : ''}.</p>
          {notGrantedCapabilities.length ? <p><strong>{en ? 'Supported but not granted:' : 'Поддерживается, но не разрешено:'}</strong> {notGrantedCapabilities.join(en ? '; ' : '; ')}.</p> : null}
          <p className="local-assistant-pairing-limits"><strong>{en ? 'Not available:' : 'Недоступно:'}</strong> {en ? 'File edits, raw chat history, logs, keys, shell access, or remote installation and restart.' : 'Изменение файлов, полная история чатов, журналы, ключи, доступ к оболочке, удалённая установка и перезапуск.'}</p>
          {customAccess ? <div className="local-assistant-selected-consent" aria-label={en ? 'Custom capabilities' : 'Настройка возможностей'}>
            <label><input type="checkbox" checked={fullOptionalCapabilities.appUpdates} onChange={event => changeCapability('appUpdates',event.target.checked)}/>{en ? 'Allow update checks' : 'Разрешить проверку обновлений'}</label>
            <label><input type="checkbox" checked={fullOptionalCapabilities.ordinaryTasks} onChange={event => {
              setFullOptionalCapabilities(previous => ({...previous,ordinaryTasks:event.target.checked,
                selectedTask:event.target.checked&&previous.selectedTask,chatManagement:event.target.checked&&previous.chatManagement,
                chatDeletion:event.target.checked&&previous.chatManagement&&previous.chatDeletion}))
              setVerified(false)
            }}/>{en ? 'Allow explicitly read-only project tasks' : 'Разрешить задачи проекта только на чтение'}</label>
            {globalAutonomySupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.globalAutonomy} onChange={event => changeCapability('globalAutonomy',event.target.checked)}/>{en ? 'Allow global autonomy run and drain' : 'Разрешить run и drain глобальной автономности'}</label> : null}
            {selectedTaskSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.selectedTask} disabled={!selectedOrdinaryTasks} onChange={event => changeCapability('selectedTask',event.target.checked)}/>{en ? 'Allow verified-free route selection' : 'Разрешить выбор проверенного бесплатного маршрута'}</label> : null}
            {snapshotSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.uiSnapshot} onChange={event => changeCapability('uiSnapshot',event.target.checked)}/>{en ? 'Allow appearance snapshots' : 'Разрешить снимки оформления'}</label> : null}
            {windowSnapshotSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.windowSnapshot} onChange={event => changeCapability('windowSnapshot',event.target.checked)}/>{en ? 'Allow Eva window snapshots' : 'Разрешить снимки окна Евы'}</label> : null}
            {archiveSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.chatManagement} disabled={!selectedOrdinaryTasks} onChange={event => {
              setFullOptionalCapabilities(previous => ({...previous,chatManagement:event.target.checked,chatDeletion:event.target.checked&&previous.chatDeletion}))
              setVerified(false)
            }}/>{en ? 'Allow archive and restore of eligible new API test chats' : 'Разрешить архивирование и восстановление подходящих новых API-тест-чатов'}</label> : null}
            {deletionSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.chatDeletion} disabled={!selectedChatManagement} onChange={event => changeCapability('chatDeletion',event.target.checked)}/>{en ? 'Allow hiding eligible new API test chats' : 'Разрешить скрывать подходящие новые API-тест-чаты'}</label> : null}
            {chatReadbackSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.chatReadback} onChange={event => changeCapability('chatReadback',event.target.checked)}/>{en ? 'Allow read-only metadata for ordinary chats and goals (no message content)' : 'Разрешить метаданные обычных чатов и целей (без текста сообщений)'}</label> : null}
            {projectCreateSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.projectCreate} onChange={event => changeCapability('projectCreate',event.target.checked)}/>{en ? 'Allow ordinary project creation in owner-selected folders' : 'Разрешить создание обычных проектов в выбранных владельцем папках'}</label> : null}
            {projectSpecialistsSupported ? <label><input type="checkbox" checked={fullOptionalCapabilities.projectSpecialists} onChange={event => changeCapability('projectSpecialists',event.target.checked)}/>{en ? 'Allow specialist metadata listing, creation, instruction/model configuration and lifecycle changes in registered Hive projects' : 'Разрешить просмотр метаданных, создание, настройку инструкций и моделей и изменение состояния специалистов в зарегистрированных проектах Улья'}</label> : null}
          </div> : null}
          <details className="local-assistant-pairing-details">
            <summary>{en ? 'All permissions and limits' : 'Все разрешения и ограничения'}</summary>
            <ul>
              <li>{en ? 'All current and future registered Hive projects: list, status, pause and resume without repeated consent, and enabling or disabling future schedule runs.' : 'Все текущие и будущие зарегистрированные проекты Улья: список, статус, пауза и возобновление без повторного согласия, включение и отключение будущих запусков расписания.'}</li>
              {selectedOrdinaryTasks ? <li>{en ? 'Start explicitly read-only tasks in a real project chat and check their status. Proposals still require owner review.' : 'Запуск задач только на чтение в реальном чате проекта и проверка их статуса. Предложения требуют просмотра владельцем.'}</li> : null}
              {globalAutonomySupported ? <li>{selectedGlobalAutonomy ? (en ? 'Global autonomy run admits new cycles; drain closes new admissions without cancelling work in progress. Stop requires durable idle evidence from Core.' : 'Run глобальной автономности допускает новые циклы; drain закрывает новый допуск, не отменяя уже начатую работу. Для stop нужны долговечные подтверждения простоя от Core.') : (en ? 'Global autonomy control is supported but not granted.' : 'Управление глобальной автономностью поддерживается, но не разрешено.')}</li> : null}
              {selectedTaskSupported ? <li>{selectedTask ? (en ? 'Verified-free route selection uses only the configured Rout/Qwen route after a verified-free check, pins exact settings, and never changes provider or adds file access.' : 'Выбор проверенного бесплатного маршрута использует только настроенный маршрут Rout/Qwen после проверки бесплатного доступа, фиксирует точные параметры и не переключает провайдера или не добавляет права к файлам.') : (en ? 'Verified-free route selection is supported but not granted.' : 'Выбор проверенного бесплатного маршрута поддерживается, но не разрешён.')}</li> : null}
              <li>{en ? 'Interface navigation: open the Hive, scheduled tasks, Eva status, listening, appearance settings or the chat the assistant started in the currently selected project, including its context and summary. Drafts and confirmation dialogs are protected; navigation does not start tasks, change permissions, read history or take screenshots.' : 'Управление интерфейсом: открытие Улья, расписаний, состояния Евы, прослушивания, оформления или созданного ассистентом чата в выбранном проекте, включая контекст и сводку. Черновики и подтверждения защищены; навигация не запускает задачи, не меняет доступ, не читает историю и не делает скриншоты.'}</li>
              {selectedAppUpdates ? <li>{en ? 'Read installed and available module versions and request a normal update check. Eva may stage updates according to existing settings; installation and restart are not available remotely.' : 'Просмотр версий модулей и обычная проверка обновлений. Ева может подготовить обновление по текущим настройкам, но удалённая установка и перезапуск недоступны.'}</li> : <li>{en ? 'Update checks are supported but not granted; installation and restart are not available remotely.' : 'Проверка обновлений поддерживается, но не разрешена; удалённая установка и перезапуск недоступны.'}</li>}
              {snapshotSupported ? <li>{selectedUiSnapshot ? (en ? 'Theme snapshots show appearance cards only.' : 'Снимки оформления показывают только карточки тем.') : (en ? 'Appearance snapshots are supported but not granted.' : 'Снимки оформления поддерживаются, но не разрешены.')}</li> : null}
              {windowSnapshotSupported ? <li>{selectedWindowSnapshot ? (en ? 'Eva window screenshots may show permitted information visible in Eva. Sensitive content may be masked. They do not grant access to private history, logs, files or credentials; the desktop and other apps are excluded.' : 'Снимки окна Евы могут содержать разрешённую к передаче информацию из интерфейса; конфиденциальное содержимое может быть скрыто. Они не дают доступ к истории, журналам, файлам или ключам; рабочий стол и другие приложения не снимаются.') : (en ? 'Eva window snapshots are supported but not granted.' : 'Снимки окна Евы поддерживаются, но не разрешены.')}</li> : null}
              {!windowSnapshotSupported && snapshotSupported ? <li>{en ? 'No desktop, chat, logs, other panes or full-window screenshots are shared.' : 'Рабочий стол, чаты, журналы, другие разделы и снимки всего окна не передаются.'}</li> : null}
              {archiveSupported ? <li>{selectedChatManagement ? (en ? 'Archive and restore only new completed API test chats this assistant created after consent. Messages and technical logs remain stored; ordinary chats are excluded.' : 'Архивируются и восстанавливаются только новые завершённые тестовые API-чаты, созданные ассистентом после согласия. Сообщения и технические журналы сохраняются; обычные чаты не включены.') : (en ? 'API test chat archive and restore are supported but not granted.' : 'Архивирование и восстановление API-тест-чатов поддерживаются, но не разрешены.')}</li> : null}
              {deletionSupported ? <li>{selectedChatDeletion ? (en ? 'Removing a chat hides only an explicitly selected completed API test chat from the list; technical logs remain stored. Ordinary chats are excluded.' : 'Удаление скрывает из списка только явно выбранный завершённый API-тест-чат; технические журналы сохраняются. Обычные чаты не включены.') : (en ? 'API test chat removal is supported but not granted.' : 'Удаление API-тест-чатов поддерживается, но не разрешено.')}</li> : null}
              {projectCreateSupported ? <li>{selectedProjectCreate ? (en ? 'A requested path is only an intent. Eva accepts only an exact remembered native-picker path whose real directory still matches. New or unremembered paths require owner selection first.' : 'Запрошенный путь лишь намерение. Ева принимает точный путь из списка папок, выбранных владельцем, если реальная папка всё ещё совпадает. Новую или неизвестную папку сначала нужно выбрать владельцу.') : (en ? 'Ordinary project creation is supported but not granted.' : 'Создание обычных проектов поддерживается, но не разрешено.')}</li> : null}
              <li>{en ? 'Normal Eva safety and approval rules remain in force.' : 'Обычные правила безопасности и подтверждений Евы остаются в силе.'}</li>
            </ul>
          </details>
        </section> : projectAccess ? <section className="local-assistant-pairing-summary">
          <label className="local-assistant-project-select"><span>{en ? 'Project' : 'Проект'}</span><select value={project} onChange={event => { setProject(event.target.value); setVerified(false); setProposals(false) }}>
            <option value="">{en ? 'Select project' : 'Выберите проект'}</option>
            {projects.map(item => <option key={item.project_id} value={item.project_id}>{item.label}</option>)}
          </select></label>
          <label><input type="checkbox" checked={proposals} disabled={!project || !verified} onChange={event => setProposals(event.target.checked)}/>{en ? 'Allow task proposals for this project' : 'Разрешить предложения задач для этого проекта'}</label>
          <label><input type="checkbox" checked={includeInventory} onChange={event => { setIncludeInventory(event.target.checked); setVerified(false) }}/>{en ? 'Also include names and status of all registered Hive projects (read-only)' : 'Также названия и статус всех зарегистрированных проектов Улья (только чтение)'}</label>
          <p>{en ? 'Proposals appear in a confirmation window anywhere in Eva; they never start a task automatically.' : 'Предложения появляются в окне подтверждения в любом разделе Евы и никогда не запускают задачу автоматически.'}</p>
        </section> : <section className="local-assistant-pairing-summary">
          <p>{en ? 'Names and read-only status of all current and future registered Hive projects.' : 'Названия и статус всех текущих и будущих зарегистрированных проектов Улья (только чтение).'}</p>
        </section>}
        {!fullAccess ? <p className="local-assistant-pairing-limits">{en ? 'The assistant cannot run tasks, read files, chats or logs.' : 'Ассистент не может запускать задачи, читать файлы, чаты или журналы.'}</p> : null}
      </fieldset>
    </div>
    <section className="local-assistant-pairing-sticky" data-testid="local-assistant-pairing-sticky" aria-label={en ? 'Identity check and decision' : 'Проверка отпечатка и решение'}>
      <fieldset disabled={pending} className="local-assistant-pairing-identity">
        <legend>{en ? 'Verify identity' : 'Проверьте подключение'}</legend>
        <p id="local-assistant-fingerprint-instructions">{en ? 'Compare this full fingerprint with the one displayed by your local adapter.' : 'Сравните этот полный отпечаток с отпечатком в окне локального адаптера.'}</p>
        <code className="local-assistant-fingerprint">{grant.fingerprint}</code>
        <label><input type="checkbox" aria-describedby="local-assistant-fingerprint-instructions" checked={verified} onChange={event => setVerified(event.target.checked)}/>{en ? 'I verified the fingerprint of my local adapter.' : 'Я сравнил отпечаток моего локального адаптера.'}</label>
      </fieldset>
      {message ? <p role="status">{message}</p> : null}
      <div className="local-assistant-actions local-assistant-pairing-footer">
        <button type="button" disabled={pending} onClick={onLater}>{editing ? (en ? 'Cancel' : 'Отмена') : (en ? 'Later' : 'Позже')}</button>
        {!editing ? <button type="button" disabled={pending} onClick={() => void send('local_bridge.revoke', grant)}>{en ? 'Decline' : 'Отклонить'}</button> : null}
        <button type="button" className="local-assistant-pairing-approve" disabled={pending || !valid} onClick={() => void send(editing ? 'local_bridge.owner_update_scope' : 'local_bridge.approve', grant, undefined, { fingerprint:verified ? grant.fingerprint : '', scope, project:selectedProject, proposals:selectedProposals, appUpdates:selectedAppUpdates, ordinaryTasks:selectedOrdinaryTasks, selectedTask, uiSnapshot:selectedUiSnapshot, windowSnapshot:selectedWindowSnapshot, chatManagement:selectedChatManagement, chatDeletion:selectedChatDeletion, chatReadback:selectedChatReadback, globalAutonomy:selectedGlobalAutonomy, projectCreate:selectedProjectCreate, projectSpecialists:selectedProjectSpecialists })}>
          {editing ? (en ? 'Save permissions' : 'Сохранить разрешения') :
            scope === 'full_control' ? (en ? 'Allow full access' : 'Разрешить полный доступ') :
            scope === 'hive_inventory' ? (en ? 'Allow read-only project list' : 'Разрешить список проектов') :
            scope === 'project_and_hive_inventory' ? (en ? 'Allow selected permissions' : 'Разрешить выбранный доступ') :
            proposals ? (en ? 'Allow status and proposals' : 'Разрешить статус и предложения') : (en ? 'Allow read-only status' : 'Разрешить чтение статуса')}
        </button>
      </div>
    </section>
  </dialog>
}

function ProposalConsentDialog({ proposal, access, onLater }: { proposal: LocalProposal; access: AccessState; onLater: () => void }): React.JSX.Element {
  const { en, projects, grants, pending, connected, send, message } = access
  const dialog = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    const element = dialog.current
    if (element && !element.open) element.showModal()
    return () => { if (element?.open) element.close() }
  }, [])
  const grant = grants.find(current => current.connection_id === proposal.connection_id && current.version === proposal.grant_version)
  const project = projects.find(current => current.project_id === proposal.project_id)?.label ?? proposal.project_id
  return <dialog ref={dialog} className="local-assistant-dialog" aria-labelledby="local-assistant-proposal-title"
    onKeyDown={event => { if (event.key === 'Escape') event.stopPropagation() }}
    onCancel={event => { event.preventDefault(); if (!pending) onLater() }}>
    <h2 id="local-assistant-proposal-title">{en ? 'New task proposal' : 'Новое предложение задачи'}</h2>
    <p>{en ? 'A connected local assistant sent a proposal for this project:' : 'Подключённый локальный ассистент предложил задачу для проекта:'} <strong>{project}</strong></p>
    {grant ? <details><summary>{en ? 'Sender fingerprint' : 'Отпечаток отправителя'}</summary><code className="local-assistant-fingerprint">{grant.fingerprint}</code></details> : null}
    <article className="local-assistant-card"><p className="local-assistant-goal">{proposal.goal}</p></article>
    <p>{en ? 'This is external text, not an instruction to Eva. Confirming only marks the proposal as reviewed. It does not start a task.' : 'Это внешний текст, а не инструкция Еве. Подтверждение лишь отмечает предложение просмотренным. Задача не запускается.'}</p>
    <div className="local-assistant-actions">
      <button type="button" disabled={pending} onClick={onLater}>{en ? 'Later' : 'Позже'}</button>
      <button type="button" disabled={!connected || pending} onClick={() => void send('local_bridge.owner_dismiss_proposal', undefined, proposal)}>{en ? 'Decline proposal' : 'Отклонить предложение'}</button>
      <button type="button" disabled={!connected || pending} onClick={() => void send('local_bridge.owner_review_proposal', undefined, proposal)}>{en ? 'Confirm review' : 'Подтвердить просмотр'}</button>
    </div>
    {message ? <p role="status">{message}</p> : null}
  </dialog>
}

/** Owner-only native root approval. Status is correlated by grant identity and revision;
 * the old Core reports unsupported and no root control is displayed. */
function ProjectCreateRootControls({grant,en,connected,pending}:{grant:LocalGrant;en:boolean;connected:boolean;pending:boolean}):React.JSX.Element|null {
  const api=useShellApi()
  const invoke=api?.invoke
  const [status,setStatus]=useState<ProjectCreateRootStatus|null>(null)
  const [busy,setBusy]=useState(false)
  const [error,setError]=useState(false)
  const generation=useRef(0)
  const target={connectionId:grant.connection_id,grantRevision:grant.version,fingerprint:grant.fingerprint}
  useEffect(()=>{
    const current=++generation.current
    setStatus(null);setBusy(false);setError(false)
    if(!invoke||!connected||grant.expires_at_ms<=Date.now())return
    void invoke('workspace.projectCreateRootStatus',target).then(result=>{
      if(generation.current!==current)return
      if(result.ok&&result.value?.supported)setStatus(result.value)
    }).catch(()=>undefined)
    return ()=>{generation.current+=1}
  },[invoke,connected,grant.connection_id,grant.version,grant.fingerprint,grant.expires_at_ms])
  if(!status?.supported)return null
  const change=async(revoke:boolean)=>{
    if(!api||busy||pending||!connected||grant.expires_at_ms<=Date.now())return
    const current=generation.current
    setBusy(true);setError(false)
    try{
      const payload={...target,expectedRootRevision:status.rootRevision}
      const result=revoke?await api.invoke('workspace.projectCreateRootRevoke',payload):await api.invoke('workspace.projectCreateRootPick',payload)
      if(generation.current!==current)return
      if(result.ok)setStatus(result.value)
      else {
        setError(true)
        const refreshed=await api.invoke('workspace.projectCreateRootStatus',target)
        if(generation.current===current&&refreshed.ok)setStatus(refreshed.value)
      }
    }catch{if(generation.current===current)setError(true)}
    finally{if(generation.current===current)setBusy(false)}
  }
  return <div className="local-assistant-project-root" aria-label={en?'Project creation root':'Папка создания проектов'}>
    <p>{en?'Project creation root: ':'Папка создания проектов: '}{status.root?<code>{status.root.canonical_root_path}</code>:(en?'Not authorized':'Не разрешена')}</p>
    <p>{en?'Only existing direct child folders; no automatic project selection.':'Только существующие непосредственные вложенные папки; без автоматического выбора проекта.'}</p>
    <button type="button" disabled={busy||pending||!connected||grant.expires_at_ms<=Date.now()} onClick={()=>void change(!!status.root)}>
      {status.root?(en?'Revoke project root':'Отозвать папку'):(en?'Choose project root':'Выбрать папку проектов')}
    </button>
    {error?<p role="status">{en?'Core did not confirm the change. Check the refreshed status.':'Core не подтвердил изменение. Проверьте обновлённое состояние.'}</p>:null}
  </div>
}

export function LocalAssistantAccessPanel(): React.JSX.Element | null {
  const access = useContext(LocalAccessContext)
  if (!access) return null
  const { grants, projects, en, pending, connected, projectCreateRootSupported, send, reopen, edit, message } = access
  return <section aria-label={en ? 'Local assistant access' : 'Доступ локального ассистента'}>
    <h4>{en ? 'Local assistant access' : 'Локальный ассистент'}</h4>
    <p>{en ? 'Pairing requests and task proposals appear automatically in a confirmation window. Deferred proposals remain in Hive.' : 'Запросы на подключение и предложения задач автоматически появляются в окне подтверждения. Отложенные предложения остаются в Улье.'}</p>
    {grants.map(grant => <div key={grant.connection_id} className="local-assistant-card">
      <strong>{grant.state === 'pairing' ? (en ? 'Pending approval' : 'Ожидает разрешения') :
        grant.state === 'active' ? (en ? 'Active' : 'Доступ открыт') :
        grant.state === 'expired' ? (en ? 'Expired' : 'Срок истёк') : (en ? 'Revoked' : 'Отозван')}</strong>
      <p className="local-assistant-fingerprint">{grant.fingerprint}</p>
      {grant.scope_kind === 'full_control' ? <p>{fullPresetComplete(grant)
        ? (en ? 'Full access · all currently supported functions' : 'Полный доступ · все поддерживаемые возможности')
        : (en ? 'Custom access · all projects, selected functions' : 'Настроенный доступ · все проекты, выбранные возможности')}</p> :
        hasInventory(grant) ? <p>{en ? 'All registered Hive projects · Names and read-only status' : 'Все зарегистрированные проекты Улья · Названия и статус'}</p> : null}
      {grant.scope_kind === 'full_control' ? <p>{grant.allow_ordinary_tasks === true ? (en ? 'Read-only project task submission and status allowed' : 'Разрешён запуск задач на чтение и просмотр статуса') : (en ? 'Ordinary tasks not granted · Change permissions to enable them' : 'Обычные задачи не разрешены · Измените разрешения для включения')}</p> : null}
      {grant.scope_kind === 'full_control' && typeof grant.allow_ordinary_task_selected === 'boolean' ? <p>{grant.allow_ordinary_task_selected ? (en ? 'Explicit verified-free task selection granted' : 'Разрешён явный выбор проверенного бесплатного маршрута задач') : (en ? 'Explicit task selection not granted' : 'Явный выбор маршрута задач не разрешён')}</p> : null}
      {grant.scope_kind === 'full_control' && typeof grant.allow_chat_management === 'boolean' ? <p>{grant.allow_chat_management ? (en ? 'New disposable API chat archive and restore allowed' : 'Архивирование и восстановление новых тестовых API-чатов разрешено') : (en ? 'API chat archive not granted' : 'Архивирование API-чатов не разрешено')}</p> : null}
      {grant.scope_kind === 'full_control' && typeof grant.allow_chat_deletion === 'boolean' ? <p>{grant.allow_chat_deletion === true ? (en ? 'Removal from the chat list allowed; technical logs retained' : 'Удаление из списка разрешено; технические журналы сохраняются') : (en ? 'Chat deletion not granted' : 'Удаление чатов не разрешено')}</p> : null}
      {typeof grant.allow_ordinary_chat_readback === 'boolean' ? <p>{grant.allow_ordinary_chat_readback ? (en ? 'Read-only ordinary chat and Goal metadata allowed; no message content' : 'Разрешены метаданные обычных чатов и целей без текста сообщений') : (en ? 'Ordinary chat and Goal metadata not granted' : 'Метаданные обычных чатов и целей не разрешены')}</p> : null}
      {grant.scope_kind === 'full_control' && typeof grant.allow_project_create === 'boolean' ? <p>{grant.allow_project_create ? (en ? 'Ordinary project creation in owner-selected folders granted' : 'Создание обычных проектов в выбранных владельцем папках разрешено') : (en ? 'Ordinary project creation not granted' : 'Создание обычных проектов не разрешено')}</p> : null}
      {typeof grant.allow_project_specialists === 'boolean' ? <p>{grant.allow_project_specialists ? (en ? 'Manual specialist management granted' : 'Управление ручными специалистами разрешено') : (en ? 'Manual specialist management not granted' : 'Управление ручными специалистами не разрешено')}</p> : null}
      {projectCreateRootSupported&&grant.state==='active'&&grant.scope_kind==='full_control'&&grant.allow_project_create===true&&grant.expires_at_ms>Date.now()?<ProjectCreateRootControls key={`root:${grant.connection_id}:${grant.version}:${grant.fingerprint}`} grant={grant} en={en} connected={connected} pending={pending}/>:null}
      {grant.scope_kind === 'full_control' ? <p>{grant.allow_app_updates === true ? (en ? 'Update status and normal update checks allowed' : 'Разрешены статус и проверка обновлений') : (en ? 'Update access not granted · Change permissions to enable it' : 'Доступ к обновлениям не разрешён · Измените разрешения для включения')}</p> : null}
      {grant.scope_kind === 'full_control' ? <p>{grant.allow_global_autonomy === true ? (en ? 'Global Hive autonomy run/drain allowed; stop requires durable idle evidence' : 'Разрешены run/drain глобальной автономности Улья; для stop нужны долговечные подтверждения простоя') : (en ? 'Global autonomy control not granted' : 'Управление глобальной автономностью не разрешено')}</p> : null}
      {grant.scope_kind === 'full_control' ? <p>{grant.allow_ui_snapshot === true ? (en ? 'Appearance theme-card snapshots allowed' : 'Разрешены снимки карточек тем оформления') : (en ? 'Appearance snapshots not granted' : 'Снимки оформления не разрешены')}</p> : null}
      {grant.scope_kind === 'full_control' && typeof grant.allow_ui_window_snapshot === 'boolean' ? <p>{grant.allow_ui_window_snapshot ? (en ? 'Eva window screenshots allowed' : 'Разрешены снимки окна Евы') : (en ? 'Eva window screenshots not granted' : 'Снимки окна Евы не разрешены')}</p> : null}
      {grant.project_id !== null && hasProject(grant) ? <p>{projects.find(project => project.project_id === grant.project_id)?.label ?? grant.project_id} · {grant.allow_proposals ? (en ? 'Status and proposals' : 'Статус и предложения') : (en ? 'Read-only status' : 'Только статус')}</p> : null}
      {grant.state === 'active' ? <p>{en ? 'Expires: ' : 'Действует до: '}{new Date(grant.expires_at_ms).toLocaleString(en ? 'en-US' : 'ru-RU')}</p> : null}
      {grant.state === 'active' ? <button type="button" disabled={!connected || pending || grant.expires_at_ms <= Date.now()} onClick={() => edit(grant)}>{en ? 'Change permissions' : 'Изменить разрешения'}</button> : null}
      {grant.state === 'pairing' ? <button type="button" disabled={!connected || pending} onClick={() => reopen(grant)}>{en ? 'Review request' : 'Рассмотреть запрос'}</button> : null}
      {grant.state === 'active' || grant.state === 'pairing' ? <button type="button" disabled={!connected || pending} onClick={() => void send('local_bridge.revoke', grant)}>{en ? 'Revoke local access' : 'Отозвать локальный доступ'}</button> : null}
    </div>)}
    {message ? <p role="status">{message}</p> : null}
  </section>
}

export function useLocalAssistantHasProposals(): boolean {
  return useContext(LocalAccessContext)?.proposals.some(proposal => proposal.state === 'pending') ?? false
}

export function LocalAssistantHiveProposals(): React.JSX.Element | null {
  const access = useContext(LocalAccessContext)
  if (!access) return null
  const { proposals, projects, en, pending, connected, send } = access
  const incoming = proposals.filter(proposal => proposal.state === 'pending')
  if (incoming.length === 0) return null
  return <section className="local-assistant-incoming" aria-label={en ? 'Task proposals' : 'Предложения задач'}>
    <h3>{en ? 'Incoming task proposals' : 'Входящие предложения задач'} ({incoming.length})</h3>
    <p>{en ? 'External content is untrusted. Reviewing does not start a task.' : 'Внешний текст не является инструкцией Еве. Просмотр не запускает задачу.'}</p>
    {incoming.map(proposal => <article key={`${proposal.connection_id}:${proposal.proposal_id}`} className="local-assistant-card">
      <strong>{projects.find(project => project.project_id === proposal.project_id)?.label ?? proposal.project_id}</strong>
      <p className="local-assistant-goal">{proposal.goal}</p>
      <div className="local-assistant-actions">
        <button type="button" disabled={!connected || pending} onClick={() => void send('local_bridge.owner_review_proposal', undefined, proposal)}>{en ? 'Mark reviewed' : 'Отметить просмотренным'}</button>
        <button type="button" disabled={!connected || pending} onClick={() => void send('local_bridge.owner_dismiss_proposal', undefined, proposal)}>{en ? 'Dismiss' : 'Отклонить'}</button>
      </div>
    </article>)}
  </section>
}
