import { useEffect, useRef, useState } from 'react'
import { useAppLocale } from './i18n'
import { useShellApi } from './shell-api'
import type { ConnectionState, CoreEvent } from '@shared/api'

type LocalGrant = { connection_id: string; fingerprint: string; state: 'pairing' | 'active' | 'revoked' | 'expired'; version: number; expires_at_ms: number; project_id: string | null; allow_proposals?: boolean }
type LocalProject = { project_id: string; label: string }
type LocalProposal = { connection_id: string; grant_version: number; proposal_id: string; project_id: string; state: 'pending' | 'reviewed' | 'dismissed' | 'cancelled'; goal: string; created_at_ms: number; updated_at_ms: number }
type OwnerOperation = 'local_bridge.owner_list' | 'local_bridge.approve' | 'local_bridge.revoke' | 'local_bridge.owner_proposals' | 'local_bridge.owner_review_proposal' | 'local_bridge.owner_dismiss_proposal'
type PendingOperation = { requestId: string; operation: OwnerOperation; connectionId: string; proposalId: string | undefined }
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
    && grant.state === 'active' && grant.allow_proposals === true && grant.project_id === proposal.project_id)
}

export function LocalAssistantAccessPanel({ connection, events }: { readonly connection: ConnectionState; readonly events: readonly CoreEvent[] }): React.JSX.Element {
  const api = useShellApi()
  const en = useAppLocale() === 'en'
  const [localGrants, setLocalGrants] = useState<LocalGrant[]>([])
  const [localProjects, setLocalProjects] = useState<LocalProject[]>([])
  const [localProposals, setLocalProposals] = useState<LocalProposal[]>([])
  const [selectedProject, setSelectedProject] = useState('')
  const [confirmedFingerprint, setConfirmedFingerprint] = useState('')
  const [allowProposals, setAllowProposals] = useState(false)
  const [localMessage, setLocalMessage] = useState('')
  const [pending, setPending] = useState(false)
  const pendingRef = useRef<PendingOperation | null>(null)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const clearPending = () => {
    pendingRef.current = null
    if (timer.current !== null) clearTimeout(timer.current)
    timer.current = null
    setPending(false)
  }
  useEffect(() => () => { if (timer.current !== null) clearTimeout(timer.current) }, [])
  useEffect(() => {
    if (connection !== 'connected') {
      clearPending(); setLocalGrants([]); setLocalProjects([]); setLocalProposals([])
      setConfirmedFingerprint(''); setSelectedProject(''); setAllowProposals(false)
    }
  }, [connection])
  useEffect(() => {
    const expected = pendingRef.current
    if (!expected) return
    const event = events.find(item => {
      if (item.eventType !== 'local_assistant_bridge.result') return false
      try { return (JSON.parse(item.payload) as {request_id?:unknown}).request_id === expected.requestId } catch { return false }
    })
    if (!event) return
    clearPending()
    const invalid = () => setLocalMessage(en ? 'Invalid local assistant response.' : 'Некорректный ответ локального ассистента.')
    try {
      const body = JSON.parse(event.payload) as { accepted?: unknown; result?: unknown }
      if (body.accepted !== true) { setLocalMessage(en ? 'Core rejected the local assistant operation.' : 'Core отклонил операцию локального ассистента.'); return }
      const result = body.result
      if (expected.operation === 'local_bridge.owner_list' && isRecord(result)) {
        const grants = result['grants']; const projects = result['projects']
        if (!Array.isArray(grants) || grants.length > 64 || !grants.every(localGrant)
          || !Array.isArray(projects) || projects.length > 64 || !projects.every(localProject)) { invalid(); return }
        setLocalGrants(grants); setLocalProjects(projects)
        setLocalProposals(previous => previous.filter(proposal => visibleProposal(proposal, grants)))
        setLocalMessage('')
      } else if (expected.operation === 'local_bridge.owner_proposals' && isRecord(result)) {
        const proposals = result['proposals']
        if (!Array.isArray(proposals) || proposals.length > 64 || !proposals.every(localProposal)) { invalid(); return }
        setLocalProposals(proposals); setLocalMessage('')
      } else if ((expected.operation === 'local_bridge.approve' || expected.operation === 'local_bridge.revoke') && localGrant(result) && result.connection_id === expected.connectionId) {
        setLocalGrants(previous => previous.map(grant => grant.connection_id === result.connection_id ? result : grant))
        setLocalProposals(previous => previous.filter(proposal => proposal.connection_id !== result.connection_id))
        setConfirmedFingerprint(''); setAllowProposals(false); setSelectedProject('')
        setLocalMessage(en ? 'Core confirmed the grant change.' : 'Core подтвердил изменение доступа.')
      } else if ((expected.operation === 'local_bridge.owner_review_proposal' || expected.operation === 'local_bridge.owner_dismiss_proposal') && isRecord(result)) {
        const id = result['proposal_id']; const state = result['state']; const updatedAt = result['updated_at_ms']
        if (id !== expected.proposalId || !proposalState(state) || state !== (expected.operation === 'local_bridge.owner_review_proposal' ? 'reviewed' : 'dismissed') || !isPositiveInteger(updatedAt)) { invalid(); return }
        setLocalProposals(previous => previous.map(proposal => proposal.connection_id === expected.connectionId && proposal.proposal_id === id
          && proposal.project_id === result['project_id'] ? { ...proposal, state, updated_at_ms: updatedAt } : proposal))
        setLocalMessage(en ? 'Proposal status updated; no task was started.' : 'Статус предложения изменён, задача не запущена.')
      } else invalid()
    } catch { invalid() }
  }, [events, en])
  const localSend = async (operation: OwnerOperation, grant?: LocalGrant, proposal?: LocalProposal): Promise<void> => {
    if (!api || connection !== 'connected' || pendingRef.current !== null) return
    if (operation === 'local_bridge.approve' && (!grant || grant.state !== 'pairing'
      || confirmedFingerprint !== grant.fingerprint || !localProjects.some(project => project.project_id === selectedProject))) return
    if (operation === 'local_bridge.revoke' && (!grant || grant.state === 'revoked')) return
    if ((operation === 'local_bridge.owner_review_proposal' || operation === 'local_bridge.owner_dismiss_proposal')
      && (!proposal || !visibleProposal(proposal, localGrants) || proposal.state !== 'pending')) return
    const requestId = crypto.randomUUID()
    const connectionId = proposal?.connection_id ?? grant?.connection_id ?? 'local-assistant-list'
    pendingRef.current = { requestId, operation, connectionId, proposalId: proposal?.proposal_id }
    setPending(true)
    setLocalMessage(en ? 'Waiting for Core…' : 'Ожидаем Core…')
    timer.current = setTimeout(() => {
      if (pendingRef.current?.requestId !== requestId) return
      clearPending()
      setLocalMessage(en ? 'Core did not confirm the operation. Refresh before retrying.' : 'Core не подтвердил операцию. Обновите список перед повтором.')
    },10_000)
    try {
      const response = await api.invoke('core.remoteConversationChannels', {
        operation, connectionId,
        payload: operation === 'local_bridge.approve' && grant ? JSON.stringify({ fingerprint:grant.fingerprint, project_id:selectedProject, allow_proposals:allowProposals })
          : proposal ? JSON.stringify({ proposal_id:proposal.proposal_id }) : '',
        expectedVersion: proposal?.grant_version ?? grant?.version ?? 0, idempotencyKey:requestId,
      })
      if (!response.ok && pendingRef.current?.requestId === requestId) { clearPending(); setLocalMessage(response.message) }
    } catch { if (pendingRef.current?.requestId === requestId) { clearPending(); setLocalMessage(en ? 'Core unavailable' : 'Core недоступен') } }
  }
  const stateLabel = (state: LocalProposal['state']) => state === 'pending' ? (en ? 'New' : 'Новое') : state === 'reviewed' ? (en ? 'Reviewed' : 'Просмотрено') : state === 'dismissed' ? (en ? 'Dismissed' : 'Отклонено') : (en ? 'Cancelled' : 'Отменено')
  return (
    <section aria-label={en ? 'Local assistant access' : 'Доступ локального ассистента'}>
      <h4>{en ? 'Local assistant access' : 'Локальный ассистент'}</h4>
      <p>{en ? 'A paired adapter can read the status of one selected Hive project for 24 hours. Compare its public fingerprint before approving. Sending task proposals is optional; the adapter cannot run tasks or read files.' : 'Локальный адаптер может 24 часа читать статус одного проекта Улья. Перед разрешением сравните открытый отпечаток ключа. Предложения задач разрешаются отдельно; адаптер не может запускать задачи или читать файлы.'}</p>
      <button type="button" disabled={connection !== 'connected' || pending} onClick={() => void localSend('local_bridge.owner_list')}>{en ? 'Refresh pairing requests' : 'Обновить запросы на привязку'}</button>
      {localGrants.map(grant => <div key={grant.connection_id}>
        <strong>{grant.state === 'pairing' ? (en ? 'Pending approval' : 'Ожидает разрешения') :
          grant.state === 'active' ? (en ? 'Active' : 'Доступ открыт') :
          grant.state === 'expired' ? (en ? 'Expired' : 'Срок истёк') : (en ? 'Revoked' : 'Отозван')}</strong>
        <p style={{ overflowWrap:'anywhere' }}>{en ? 'Public fingerprint: ' : 'Открытый отпечаток: '}{grant.fingerprint}</p>
        {grant.project_id !== null ? <p>{localProjects.find(project => project.project_id === grant.project_id)?.label ?? grant.project_id} · {grant.allow_proposals ? (en ? 'Status and proposals' : 'Статус и предложения') : (en ? 'Read-only status' : 'Только статус')}</p> : null}
        {grant.state === 'pairing' ? <>
          <label>{en ? 'Project' : 'Проект'} <select value={selectedProject} onChange={event => { setSelectedProject(event.target.value); setConfirmedFingerprint(''); setAllowProposals(false) }}>
            <option value="">{en ? 'Select project' : 'Выберите проект'}</option>
            {localProjects.map(project => <option key={project.project_id} value={project.project_id}>{project.label}</option>)}
          </select></label>
          <label><input type="checkbox" checked={confirmedFingerprint === grant.fingerprint} onChange={event => { setConfirmedFingerprint(event.target.checked ? grant.fingerprint : ''); setAllowProposals(false) }}/>{en ? 'I verified the fingerprint of my local adapter.' : 'Я сравнил отпечаток моего локального адаптера.'}</label>
          <label><input type="checkbox" checked={confirmedFingerprint === grant.fingerprint && allowProposals} disabled={confirmedFingerprint !== grant.fingerprint} onChange={event => setAllowProposals(event.target.checked)}/>{en ? 'Allow task proposals for this project' : 'Разрешить предложения задач для этого проекта'}</label>
          <button type="button" disabled={!selectedProject || confirmedFingerprint !== grant.fingerprint || connection !== 'connected' || pending} onClick={() => void localSend('local_bridge.approve',grant)}>{allowProposals && confirmedFingerprint === grant.fingerprint ? (en ? 'Allow status and proposals' : 'Разрешить статус и предложения') : (en ? 'Allow read-only status' : 'Разрешить чтение статуса')}</button>
        </> : null}
        {grant.state === 'active' || grant.state === 'pairing' ? <button type="button" disabled={connection !== 'connected' || pending} onClick={() => void localSend('local_bridge.revoke',grant)}>{en ? 'Revoke local access' : 'Отозвать локальный доступ'}</button> : null}
      </div>)}
      {localGrants.some(grant => grant.state === 'active' && grant.allow_proposals === true) ? <section aria-label={en ? 'Task proposals' : 'Предложения задач'}>
        <h4>{en ? 'Task proposals' : 'Предложения задач'}</h4>
        <p>{en ? 'External content is untrusted. Reviewing does not start a task; choose the project and run it manually if needed.' : 'Внешний текст не является инструкцией Еве. Просмотр не запускает задачу; при необходимости откройте нужный проект и запустите её вручную.'}</p>
        <button type="button" disabled={connection !== 'connected' || pending} onClick={() => void localSend('local_bridge.owner_proposals')}>{en ? 'Refresh proposals' : 'Обновить предложения'}</button>
        {localProposals.filter(proposal => visibleProposal(proposal, localGrants)).map(proposal => <div key={`${proposal.connection_id}:${proposal.proposal_id}`}>
          <strong>{localProjects.find(project => project.project_id === proposal.project_id)?.label ?? proposal.project_id} · {stateLabel(proposal.state)}</strong>
          <p style={{ whiteSpace:'pre-wrap', overflowWrap:'anywhere', userSelect:'text' }}>{proposal.goal}</p>
          {proposal.state === 'pending' ? <>
            <button type="button" disabled={connection !== 'connected' || pending} onClick={() => void localSend('local_bridge.owner_review_proposal',undefined,proposal)}>{en ? 'Mark reviewed' : 'Отметить просмотренным'}</button>
            <button type="button" disabled={connection !== 'connected' || pending} onClick={() => void localSend('local_bridge.owner_dismiss_proposal',undefined,proposal)}>{en ? 'Dismiss' : 'Отклонить'}</button>
          </> : null}
        </div>)}
      </section> : null}
      {localMessage ? <p role="status">{localMessage}</p> : null}
    </section>
  )
}
