import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { useAppLocale } from './i18n'
import { useShellApi } from './shell-api'
import type { ConnectionState, CoreEvent } from '@shared/api'

type LocalGrant = { connection_id: string; fingerprint: string; state: 'pairing' | 'active' | 'revoked' | 'expired'; version: number; expires_at_ms: number; project_id: string | null; allow_proposals?: boolean; scope_kind?: 'project' | 'hive_inventory' | null }
type Consent = { fingerprint: string; scope: 'project' | 'hive_inventory'; project: string; proposals: boolean }
type LocalProject = { project_id: string; label: string }
type LocalProposal = { connection_id: string; grant_version: number; proposal_id: string; project_id: string; state: 'pending' | 'reviewed' | 'dismissed' | 'cancelled'; goal: string; created_at_ms: number; updated_at_ms: number }
type OwnerOperation = 'local_bridge.owner_list' | 'local_bridge.approve' | 'local_bridge.revoke' | 'local_bridge.owner_proposals' | 'local_bridge.owner_review_proposal' | 'local_bridge.owner_dismiss_proposal'
type PendingOperation = { requestId: string; operation: OwnerOperation; connectionId: string; proposalId: string | undefined; projectId: string | undefined }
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
    && (value['scope_kind'] === undefined || value['scope_kind'] === null || value['scope_kind'] === 'project' || (value['scope_kind'] === 'hive_inventory' && value['project_id'] === null && value['allow_proposals'] !== true))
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
function visibleProposal(proposal: LocalProposal, grants: LocalGrant[]): boolean {
  return grants.some(grant => grant.connection_id === proposal.connection_id && grant.version === proposal.grant_version
    && grant.state === 'active' && grant.expires_at_ms > Date.now() && grant.allow_proposals === true && grant.project_id === proposal.project_id)
}

const POLL_INTERVAL_MS = 5_000
type LocalSend = (operation: OwnerOperation, grant?: LocalGrant, proposal?: LocalProposal, consent?: Consent) => Promise<void>
type AccessState = {
  grants: LocalGrant[]; projects: LocalProject[]; proposals: LocalProposal[]
  pending: boolean; message: string; connected: boolean
  send: LocalSend; reopen: (grant: LocalGrant) => void; en: boolean
}
const LocalAccessContext = createContext<AccessState | null>(null)
const pairingKey = (grant: LocalGrant) => `pairing:${grant.connection_id}:${grant.version}:${grant.fingerprint}`
const proposalKey = (proposal: LocalProposal) => `proposal:${proposal.connection_id}:${proposal.grant_version}:${proposal.project_id}:${proposal.proposal_id}`
type IncomingRequest = { kind: 'pairing'; key: string; grant: LocalGrant } | { kind: 'proposal'; key: string; proposal: LocalProposal }

export function LocalAssistantAccessProvider({ connection, events, enabled, children }: {
  readonly connection: ConnectionState; readonly events: readonly CoreEvent[]
  readonly enabled: boolean; readonly children: ReactNode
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
  const [localMessage, setLocalMessage] = useState('')
  const [pending, setPending] = useState(false)
  const [refreshProposals, setRefreshProposals] = useState(false)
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
      setRefreshProposals(false); setLocalMessage('')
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
      if (expected.operation === 'local_bridge.owner_list') {
        setLocalGrants([]); setLocalProjects([]); setLocalProposals([])
      } else if (expected.operation === 'local_bridge.owner_proposals') setLocalProposals([])
      setLocalMessage(en ? 'Invalid local assistant response.' : 'Некорректный ответ локального ассистента.')
    }
    try {
      const body = JSON.parse(event.payload) as { accepted?: unknown; result?: unknown }
      if (body.accepted !== true) {
        if (expected.operation === 'local_bridge.owner_list') {
          setLocalGrants([]); setLocalProjects([]); setLocalProposals([])
        } else if (expected.operation === 'local_bridge.owner_proposals') setLocalProposals([])
        setLocalMessage(en ? 'Core rejected the local assistant operation.' : 'Core отклонил операцию локального ассистента.')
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
        // вместе с соответствующей версией разрешения.
        const activePrefixes = grants.filter(grant => grant.state === 'active' && grant.allow_proposals === true)
          .map(grant => `proposal:${grant.connection_id}:${grant.version}:`)
        setDeferredProposals(previous => new Set([...previous].filter(key => activePrefixes.some(prefix => key.startsWith(prefix)))))
        setRefreshProposals(grants.some(grant => grant.state === 'active' && grant.allow_proposals === true))
      } else if (expected.operation === 'local_bridge.owner_proposals' && isRecord(result)) {
        const proposals = result['proposals']
        if (!Array.isArray(proposals) || proposals.length > 64 || !proposals.every(localProposal)) { invalid(); return }
        setLocalProposals(proposals)
      } else if ((expected.operation === 'local_bridge.approve' || expected.operation === 'local_bridge.revoke') && localGrant(result) && result.connection_id === expected.connectionId) {
        setLocalGrants(previous => previous.map(grant => grant.connection_id === result.connection_id ? result : grant))
        setLocalProposals(previous => previous.filter(proposal => proposal.connection_id !== result.connection_id))
        setRefreshProposals(result.state === 'active' && result.allow_proposals === true)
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
    if (operation === 'local_bridge.approve' && (!grant || !consent || grant.state !== 'pairing'
      || !localGrants.some(current => pairingKey(current) === pairingKey(grant) && current.state === 'pairing')
      || consent.fingerprint !== grant.fingerprint
      || (consent.scope === 'project' && !localProjects.some(project => project.project_id === consent.project))
      || (consent.scope === 'hive_inventory' && (consent.project !== '' || consent.proposals)))) return
    if (operation === 'local_bridge.revoke' && (!grant || grant.state === 'revoked')) return
    if ((operation === 'local_bridge.owner_review_proposal' || operation === 'local_bridge.owner_dismiss_proposal')
      && (!proposal || !visibleProposal(proposal, localGrants) || proposal.state !== 'pending'
        || !localProposals.some(current => proposalKey(current) === proposalKey(proposal) && current.state === 'pending' && current.goal === proposal.goal))) return
    const requestId = crypto.randomUUID()
    const connectionId = proposal?.connection_id ?? grant?.connection_id ?? 'local-assistant-list'
    pendingRef.current = { requestId, operation, connectionId, proposalId: proposal?.proposal_id, projectId: proposal?.project_id }
    setPending(true)
    const readOnly = operation === 'local_bridge.owner_list' || operation === 'local_bridge.owner_proposals'
    if (!readOnly) setLocalMessage(en ? 'Waiting for Core…' : 'Ожидаем Core…')
    timer.current = setTimeout(() => {
      if (pendingRef.current?.requestId !== requestId) return
      clearPending()
      setLocalMessage(en ? 'Core did not confirm the operation. The list will be refreshed automatically.' : 'Core не подтвердил операцию. Список обновится автоматически.')
    },10_000)
    try {
      const response = await api.invoke('core.remoteConversationChannels', {
        operation, connectionId,
        payload: operation === 'local_bridge.approve' && grant && consent ? JSON.stringify(consent.scope === 'hive_inventory'
          ? { fingerprint:grant.fingerprint, scope_kind:'hive_inventory' }
          : { fingerprint:grant.fingerprint, project_id:consent.project, allow_proposals:consent.proposals })
          : proposal ? JSON.stringify({ proposal_id:proposal.proposal_id }) : '',
        expectedVersion: proposal?.grant_version ?? grant?.version ?? 0, idempotencyKey:requestId,
      })
      if (!response.ok && pendingRef.current?.requestId === requestId) { clearPending(); setLocalMessage(response.message) }
    } catch { if (pendingRef.current?.requestId === requestId) { clearPending(); setLocalMessage(en ? 'Core unavailable' : 'Core недоступен') } }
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
  const queue: IncomingRequest[] = connected ? [
    ...localGrants.filter(grant => grant.state === 'pairing' && grant.expires_at_ms > Date.now() && !dismissed.has(pairingKey(grant)))
      .map((grant): IncomingRequest => ({kind:'pairing', key:pairingKey(grant), grant})),
    ...visibleProposals.filter(proposal => proposal.state === 'pending' && !deferredProposals.has(proposalKey(proposal)))
      .map((proposal): IncomingRequest => ({kind:'proposal', key:proposalKey(proposal), proposal}))
  ] : []
  const activeRequest = queue.find(request => request.key === activeRequestKey) ?? queue[0]
  useEffect(() => { setActiveRequestKey(activeRequest?.key ?? null) }, [activeRequest?.key])
  const access: AccessState = {
    grants: localGrants, projects: localProjects, proposals: visibleProposals,
    pending, message: localMessage, connected, send: localSend, en,
    reopen: grant => setDismissed(previous => new Set([...previous].filter(key => key !== pairingKey(grant))))
  }
  return <LocalAccessContext.Provider value={access}>
    {children}
    {activeRequest?.kind === 'pairing' ? <PairingConsentDialog key={activeRequest.key} grant={activeRequest.grant} access={access}
      onLater={() => setDismissed(previous => new Set([...previous, activeRequest.key]))}/> :
      activeRequest?.kind === 'proposal' ? <ProposalConsentDialog key={activeRequest.key} proposal={activeRequest.proposal} access={access}
        onLater={() => setDeferredProposals(previous => new Set([...previous, activeRequest.key]))}/> : null}
  </LocalAccessContext.Provider>
}

function PairingConsentDialog({ grant, access, onLater }: { grant: LocalGrant; access: AccessState; onLater: () => void }): React.JSX.Element {
  const { en, projects, pending, send, message } = access
  const dialog = useRef<HTMLDialogElement>(null)
  const [scope, setScope] = useState<Consent['scope']>('project')
  const [project, setProject] = useState('')
  const [verified, setVerified] = useState(false)
  const [proposals, setProposals] = useState(false)
  const reset = () => { setVerified(false); setProposals(false); setProject('') }
  useEffect(() => {
    const element = dialog.current
    if (element && !element.open) element.showModal()
    return () => { if (element?.open) element.close() }
  }, [])
  const valid = verified && (scope === 'hive_inventory' || projects.some(item => item.project_id === project))
  return <dialog ref={dialog} className="local-assistant-dialog" aria-labelledby="local-assistant-dialog-title" onKeyDown={event => {
    if (event.key === 'Escape') event.stopPropagation()
  }} onCancel={event => {
    event.preventDefault()
    if (!pending) onLater()
  }}>
    <h2 id="local-assistant-dialog-title">{en ? 'Connect a local assistant?' : 'Подключить локального ассистента?'}</h2>
    <p>{en ? 'Access lasts 24 hours. The assistant cannot run tasks, read files, chats or logs.' : 'Доступ действует 24 часа. Ассистент не может запускать задачи, читать файлы, чаты или журналы.'}</p>
    <p>{en ? 'Compare this full fingerprint with the one displayed by your local adapter.' : 'Сравните этот полный отпечаток с отпечатком в окне локального адаптера.'}</p>
    <code className="local-assistant-fingerprint">{grant.fingerprint}</code>
    <fieldset disabled={pending}>
      <legend>{en ? 'What may the assistant see?' : 'Что разрешить ассистенту?'}</legend>
      <label><input type="radio" name="local-assistant-scope" checked={scope === 'project'} onChange={() => { setScope('project'); reset() }}/>{en ? 'One Hive project' : 'Один проект Улья'}</label>
      <label><input type="radio" name="local-assistant-scope" checked={scope === 'hive_inventory'} onChange={() => { setScope('hive_inventory'); reset() }}/>{en ? 'Names and status of all current and future registered Hive projects (read-only)' : 'Названия и статус всех текущих и будущих зарегистрированных проектов Улья (только чтение)'}</label>
      {scope === 'project' ? <label>{en ? 'Project' : 'Проект'} <select value={project} onChange={event => { setProject(event.target.value); setVerified(false); setProposals(false) }}>
        <option value="">{en ? 'Select project' : 'Выберите проект'}</option>
        {projects.map(item => <option key={item.project_id} value={item.project_id}>{item.label}</option>)}
      </select></label> : null}
      <label><input type="checkbox" checked={verified} onChange={event => { setVerified(event.target.checked); setProposals(false) }}/>{en ? 'I verified the fingerprint of my local adapter.' : 'Я сравнил отпечаток моего локального адаптера.'}</label>
      {scope === 'project' ? <label><input type="checkbox" checked={verified && proposals} disabled={!verified} onChange={event => setProposals(event.target.checked)}/>{en ? 'Allow task proposals for this project' : 'Разрешить предложения задач для этого проекта'}</label> : null}
    </fieldset>
    <p>{en ? 'Proposals appear in a confirmation window anywhere in Eva; they never start a task automatically.' : 'Предложения появляются в окне подтверждения в любом разделе Евы и никогда не запускают задачу автоматически.'}</p>
    <div className="local-assistant-actions">
      <button type="button" disabled={pending} onClick={onLater}>{en ? 'Later' : 'Позже'}</button>
      <button type="button" disabled={pending} onClick={() => void send('local_bridge.revoke', grant)}>{en ? 'Decline' : 'Отклонить'}</button>
      <button type="button" disabled={pending || !valid} onClick={() => void send('local_bridge.approve', grant, undefined, { fingerprint:verified ? grant.fingerprint : '', scope, project:scope === 'project' ? project : '', proposals:scope === 'project' && proposals })}>
        {scope === 'hive_inventory' ? (en ? 'Allow read-only project list' : 'Разрешить список проектов') : proposals ? (en ? 'Allow status and proposals' : 'Разрешить статус и предложения') : (en ? 'Allow read-only status' : 'Разрешить чтение статуса')}
      </button>
    </div>
    {message ? <p role="status">{message}</p> : null}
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

export function LocalAssistantAccessPanel(): React.JSX.Element | null {
  const access = useContext(LocalAccessContext)
  if (!access) return null
  const { grants, projects, en, pending, connected, send, reopen, message } = access
  return <section aria-label={en ? 'Local assistant access' : 'Доступ локального ассистента'}>
    <h4>{en ? 'Local assistant access' : 'Локальный ассистент'}</h4>
    <p>{en ? 'Pairing requests and task proposals appear automatically in a confirmation window. Deferred proposals remain in Hive.' : 'Запросы на подключение и предложения задач автоматически появляются в окне подтверждения. Отложенные предложения остаются в Улье.'}</p>
    {grants.map(grant => <div key={grant.connection_id} className="local-assistant-card">
      <strong>{grant.state === 'pairing' ? (en ? 'Pending approval' : 'Ожидает разрешения') :
        grant.state === 'active' ? (en ? 'Active' : 'Доступ открыт') :
        grant.state === 'expired' ? (en ? 'Expired' : 'Срок истёк') : (en ? 'Revoked' : 'Отозван')}</strong>
      <p className="local-assistant-fingerprint">{grant.fingerprint}</p>
      {grant.scope_kind === 'hive_inventory' ? <p>{en ? 'All registered Hive projects · Read-only status' : 'Все зарегистрированные проекты Улья · Только статус'}</p> :
        grant.project_id !== null ? <p>{projects.find(project => project.project_id === grant.project_id)?.label ?? grant.project_id} · {grant.allow_proposals ? (en ? 'Status and proposals' : 'Статус и предложения') : (en ? 'Read-only status' : 'Только статус')}</p> : null}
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
