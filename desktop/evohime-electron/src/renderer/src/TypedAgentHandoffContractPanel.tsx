import { translate } from './i18n'
import { useEffect, useRef, useState } from 'react'
import { useShellApi } from './shell-api'
import type { ConnectionState } from '@shared/api'

type Operation = 'propose' | 'transition' | 'get' | 'prepare_project' | 'confirm_project' | 'launch_project'
type ProjectTarget = {
  readonly project: { readonly project_id: string; readonly project_title: string; readonly canonical_workspace: string }
  readonly source: { readonly task_id: string }
  readonly permission_mode: string
  readonly objective: string
  readonly proposal_digest: string
}
type Projection = {
  readonly handoff_id?: string
  readonly version?: number
  readonly state?: string
  readonly status?: string
  readonly dispatch_state?: string
  readonly local_chat_materialized?: boolean
  readonly local_chat_id?: string
  readonly target?: ProjectTarget | null
  readonly record?: { readonly project_target?: ProjectTarget | null }
}

function preparedTarget(payload: Projection): ProjectTarget | null {
  const target = payload.target ?? payload.record?.project_target
  if (target?.permission_mode !== 'read_only' || typeof target.objective !== 'string' || typeof target.proposal_digest !== 'string'
      || !/^[a-f0-9]{64}$/.test(target.proposal_digest)
      || typeof target.project?.project_id !== 'string' || typeof target.project.project_title !== 'string'
      || typeof target.project.canonical_workspace !== 'string' || typeof target.source?.task_id !== 'string') return null
  return target
}

export function TypedAgentHandoffContractPanel({ connection, events }: { readonly connection: ConnectionState; readonly events: readonly { readonly eventType: string; readonly payload: string }[] }): React.JSX.Element {
  const api = useShellApi()
  const [handoffId, setHandoffId] = useState('')
  const [packetJson, setPacketJson] = useState('')
  const [reason, setReason] = useState('')
  const [result, setResult] = useState<unknown>(null)
  const [observed, setObserved] = useState<{ id: string; version: number } | null>(null)
  const [message, setMessage] = useState('')
  const [projectId, setProjectId] = useState('')
  const [sourceTaskId, setSourceTaskId] = useState('')
  const [prepared, setPrepared] = useState<{ id: string; version: number; target: ProjectTarget; phase: 'proposed' | 'accepted' } | null>(null)
  const [consentKey, setConsentKey] = useState('')
  const [executionKey, setExecutionKey] = useState('')
  const lastOperation = useRef<{ signature: string; key: string } | null>(null)

  useEffect(() => {
    const id = handoffId.trim()
    let latest: Projection | null = null
    let preview: { id: string; version: number; target: ProjectTarget; phase: 'proposed' | 'accepted' } | null = null
    let launchRejected = false
    for (const event of events) {
      if (event.eventType !== 'typed_agent_handoff_contract.result') continue
      try {
        const payload = JSON.parse(event.payload) as Projection | null
        if (!payload || payload.handoff_id !== id) continue
        if (payload.status === 'launch_rejected' && latest === null) launchRejected = true
        if (typeof payload.version !== 'number' || !Number.isSafeInteger(payload.version) || payload.version <= 0) continue
        if (!latest || payload.version > (latest.version ?? 0)) latest = payload
        const target = preparedTarget(payload)
        const phase = payload.state ?? payload.status
        if (target && (phase === 'proposed' || phase === 'accepted') && !payload.dispatch_state
            && (!preview || payload.version > preview.version)) {
          preview = { id, version: payload.version, target, phase }
        }
      } catch {
        setMessage('Core вернул некорректную handoff projection.')
      }
    }
    if (latest?.version) {
      const version = latest.version
      setResult(latest)
      setObserved(current => current?.id === id && current.version > version ? current : { id, version })
      if (preview?.version === version) {
        setPrepared(preview)
      } else {
        setPrepared(current => current?.id === id && current.version === version ? current : null)
      }
      setMessage(launchRejected ? translate('Запуск не подтверждён. Получите актуальное состояние через get; автоматически задача не повторяется.') : '')
    } else if (launchRejected) {
      setMessage(translate('Запуск не подтверждён. Получите актуальное состояние через get; автоматически задача не повторяется.'))
    }
  }, [events, handoffId])

  const send = async (operation: Operation): Promise<void> => {
    const id = handoffId.trim()
    const genericChange = operation === 'propose' || operation === 'transition'
    if (!api || connection !== 'connected' || !id || (genericChange && (!reason.trim() || !packetJson.trim()))) {
      setMessage('Нужны подключение, handoff ID и для изменения reason и bounded JSON.')
      return
    }
    const version = observed?.id === id ? observed.version : null
    const revisionRequired = operation === 'transition' || operation === 'prepare_project' || operation === 'confirm_project' || operation === 'launch_project'
    if (revisionRequired && version === null) {
      setMessage('Сначала получите текущую версию через get.')
      return
    }
    const expectedVersion = revisionRequired ? (version ?? 0) : 0
    let packet = operation === 'get' ? '' : packetJson.trim()
    let detail = operation === 'get' ? '' : reason.trim()
    if (operation === 'prepare_project') {
      if (!projectId.trim() || !sourceTaskId.trim()) {
        setMessage('Укажите зарегистрированный project ID и task ID личного чата.')
        return
      }
      packet = JSON.stringify({ project_id: projectId.trim(), source_task_id: sourceTaskId.trim() })
      detail = 'prepare read-only project identity'
    }
    if (operation === 'confirm_project') {
      if (!prepared || prepared.phase !== 'proposed' || prepared.id !== id || prepared.version !== version
          || consentKey !== JSON.stringify([prepared.version, prepared.target.proposal_digest])) {
        setMessage('Сначала проверьте точную подготовленную цель и явно подтвердите её.')
        return
      }
      packet = JSON.stringify({ proposal_digest: prepared.target.proposal_digest })
      detail = 'confirm read-only metadata proposal'
    }
    if (operation === 'launch_project') {
      if (!prepared || prepared.phase !== 'accepted' || prepared.id !== id || prepared.version !== version
          || executionKey !== JSON.stringify([prepared.version, prepared.target.proposal_digest])) {
        setMessage(translate('Отдельно подтвердите запуск задачи на чтение.'))
        return
      }
      packet = JSON.stringify({ proposal_digest: prepared.target.proposal_digest, confirm_read_only_execution: true })
      detail = 'launch separately authorized read-only project chat'
    }
    const signature = JSON.stringify([operation, id, packet, detail, expectedVersion])
    const previous = lastOperation.current
    const receipt = previous?.signature === signature ? previous : { signature, key: crypto.randomUUID() }
    lastOperation.current = receipt
    const response = await api.invoke('core.typedAgentHandoffContract', {
      operation,
      handoffId: id,
      packetJson: packet,
      // Compatibility wire field only: Core derives controller identity from
      // the authenticated connection and ignores this declared actor.
      actor: operation === 'get' ? '' : 'local-controller',
      reason: detail,
      expectedVersion,
      idempotencyKey: receipt.key
    })
    if (!response.ok) setMessage(response.message)
  }

  return <section aria-label="Typed Agent Handoff Contract">
    <h3>Typed Agent Handoff</h3>
    <p>{translate("Lifecycle ownership transfer с ACK/NACK; refs и context budget проверяются Core, capabilities не наследуются.")}</p>
    <p>{translate("Core проверяет личный source task и зарегистрированную цель. Подтверждение предложения не запускает работу.")}</p>
    <label>Handoff ID <input value={handoffId} onChange={(event) => {
      setHandoffId(event.target.value)
      setObserved(null)
      setResult(null)
      setPrepared(null)
      setConsentKey('')
      setExecutionKey('')
      lastOperation.current = null
    }} maxLength={512} /></label>
    <label>Reason <input value={reason} onChange={(event) => setReason(event.target.value)} maxLength={512} /></label>
    <label>Packet JSON / next state JSON <textarea value={packetJson} onChange={(event) => setPacketJson(event.target.value)} maxLength={256 * 1024} /></label>
    <p>{translate("Observed revision")}: {observed?.id === handoffId.trim() ? observed.version : '—'}</p>
    <div>{(['propose', 'transition', 'get'] as const).map((operation) => <button key={operation} type="button" onClick={() => void send(operation)}>{translate(operation)}</button>)}</div>
    <fieldset>
      <legend>{translate("Registered project metadata consent")}</legend>
      <p>{translate("Только зарегистрированный проект. Для чтения в отдельном чате нужен отдельный запуск после подтверждения.")}</p>
      <label>Project ID <input value={projectId} onChange={(event) => setProjectId(event.target.value)} maxLength={128} /></label>
      <label>Personal task ID <input value={sourceTaskId} onChange={(event) => setSourceTaskId(event.target.value)} maxLength={128} /></label>
      <button type="button" onClick={() => void send('prepare_project')}>{translate("Prepare project target")}</button>
      {prepared && observed?.version === prepared.version && prepared.id === handoffId.trim() ? <div>
        <p>{prepared.target.project.project_title} ({prepared.target.project.project_id})</p>
        <p>{prepared.target.project.canonical_workspace}</p>
        <p>{translate("Objective")}: {prepared.target.objective}</p>
        <p>{translate("Source task")}: {prepared.target.source.task_id}; {translate("Read only")}</p>
        {prepared.phase === 'proposed' ? <>
          <label><input type="checkbox" checked={consentKey === JSON.stringify([prepared.version, prepared.target.proposal_digest])}
            onChange={event => setConsentKey(event.target.checked ? JSON.stringify([prepared.version, prepared.target.proposal_digest]) : '')} />
            {translate("I confirm this exact read-only project proposal.")}</label>
          <button type="button" disabled={consentKey !== JSON.stringify([prepared.version, prepared.target.proposal_digest])}
            onClick={() => void send('confirm_project')}>{translate("Confirm project proposal")}</button>
        </> : <>
          <p>{translate('Будет создан отдельный рабочий чат. Только чтение, без изменения файлов, выполнения команд и публикации.')}</p>
          <label><input type="checkbox" checked={executionKey === JSON.stringify([prepared.version, prepared.target.proposal_digest])}
            onChange={event => setExecutionKey(event.target.checked ? JSON.stringify([prepared.version, prepared.target.proposal_digest]) : '')} />
            {translate('Разрешаю запустить эту конкретную задачу только на чтение.')}</label>
          <button type="button" disabled={executionKey !== JSON.stringify([prepared.version, prepared.target.proposal_digest])}
            onClick={() => void send('launch_project')}>{translate('Запустить рабочий чат')}</button>
        </>}
      </div> : null}
    </fieldset>
    {result && typeof result === 'object' && (result as Projection).dispatch_state === 'dispatched' ? <p role="status">{(result as Projection).local_chat_materialized === true ? `${translate('Рабочий чат создан')}: ${(result as Projection).local_chat_id ?? ''}` : translate('Core принял запуск, но рабочий чат не материализован в оболочке. Получите состояние через get; повторный запуск не нужен.')}</p> : null}
    {result && typeof result === 'object' && (result as Projection).dispatch_state === 'claimed' ? <p role="status">{translate('Исход запуска неизвестен. Повторный запуск заблокирован.')}</p> : null}
    {result ? <pre>{translate(JSON.stringify(result, null, 2))}</pre> : null}
    {message ? <p role="status">{translate(message)}</p> : null}
  </section>
}
