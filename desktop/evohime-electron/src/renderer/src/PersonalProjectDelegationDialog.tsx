import { useCallback, useEffect, useRef, useState } from 'react'
import type { PersonalDelegationHistoryItem, PersonalDelegationProposal, PersonalDelegationRequest, PersonalDelegationResult, WorkspaceOption } from '@shared/api'
import { useShellApi } from './shell-api'
import { useT } from './i18n'

type Outcome = Extract<PersonalDelegationResult, {kind:'outcome'}>

/** Contextual user action for one accepted personal-chat turn. The project
 * picker uses existing saved workspaces; opening or choosing never starts work. */
export function PersonalProjectDelegationDialog({sourceTaskId,onClose,onChatCreated}: {
  readonly sourceTaskId: string
  readonly onClose: () => void
  readonly onChatCreated: () => void
}): React.JSX.Element {
  const api = useShellApi()
  const t = useT()
  const dialog = useRef<HTMLDialogElement>(null)
  const alive = useRef(true)
  const [projects,setProjects] = useState<readonly WorkspaceOption[]>([])
  const [loading,setLoading] = useState(true)
  const [projectId,setProjectId] = useState('')
  const [objective,setObjective] = useState('')
  const [proposal,setProposal] = useState<PersonalDelegationProposal|null>(null)
  const [outcome,setOutcome] = useState<Outcome|null>(null)
  const [launchAttempted,setLaunchAttempted] = useState(false)
  const [busy,setBusy] = useState(false)
  const [error,setError] = useState('')
  const [history,setHistory] = useState<readonly PersonalDelegationHistoryItem[]>([])
  const [historyLoading,setHistoryLoading] = useState(true)
  const [historyError,setHistoryError] = useState(false)
  const [historyMore,setHistoryMore] = useState(false)
  const historyGeneration = useRef(0)
  const refreshHistory = useCallback(async () => {
    const generation = ++historyGeneration.current
    if (!api) { setHistoryLoading(false); return }
    setHistoryLoading(true);setHistoryError(false)
    try {
      const result = await api.invoke('workspace.personalDelegation',{operation:'history',sourceTaskId})
      if (!alive.current || generation !== historyGeneration.current) return
      if (result.ok && result.value.kind === 'history' && result.value.sourceTaskId === sourceTaskId) {
        setHistory(result.value.rows);setHistoryMore(result.value.hasMore)
      } else setHistoryError(true)
    } catch { if (alive.current && generation === historyGeneration.current) setHistoryError(true) }
    finally { if (alive.current && generation === historyGeneration.current) setHistoryLoading(false) }
  }, [api,sourceTaskId])
  useEffect(() => {
    alive.current = true
    const element = dialog.current
    element?.showModal()
    if (api) void api.invoke('workspace.list',{}).then(result => {
      if (!alive.current) return
      if (result.ok) setProjects(result.value.options.filter(option => option.available && option.delegationProjectId))
      else setError(result.message)
    }).catch(() => { if (alive.current) setError('Не удалось получить проекты.') })
      .finally(() => { if (alive.current) setLoading(false) })
    else setLoading(false)
    void refreshHistory()
    return () => { alive.current = false; ++historyGeneration.current; element?.close() }
  // The dialog is mounted for one source turn only.
  }, [api,refreshHistory])

  const send = async (request: PersonalDelegationRequest) => {
    if (!api || busy) return
    setBusy(true);setError('')
    if (request.operation === 'launch') setLaunchAttempted(true)
    try {
      const result = await api.invoke('workspace.personalDelegation',request)
      if (!alive.current) return
      if (!result.ok) {
        setError(result.message)
        if (request.operation === 'launch') setOutcome({kind:'outcome',handoffId:request.receipt.handoffId,state:'unknown'})
        return
      }
      if (result.value.kind === 'proposal') setProposal(result.value.proposal)
      else if (result.value.kind === 'outcome') {
        setOutcome(result.value)
        if (result.value.localChatId) onChatCreated()
      }
      void refreshHistory()
    } catch {
      if (alive.current) {
        setError('Ответ ядра не получен.')
        if (request.operation === 'launch') setOutcome({kind:'outcome',handoffId:request.receipt.handoffId,state:'unknown'})
      }
    } finally { if (alive.current) setBusy(false) }
  }
  const bytes = new TextEncoder().encode(objective.trim()).length
  const canPrepare = !busy && projectId !== '' && bytes > 0 && bytes <= 512 && !/[\x00-\x1f\x7f-\x9f]/.test(objective.trim())
  return <dialog ref={dialog} aria-labelledby="personal-delegation-title"
    onCancel={event => {event.preventDefault(); if (!busy) onClose()}}
    style={{background:'var(--surface, #211c30)',color:'var(--text, #f3efff)',border:'1px solid #625477',borderRadius:16,padding:24,width:'min(560px,90vw)',maxHeight:'85vh',overflow:'auto'}}>
    <h2 id="personal-delegation-title">{t('Передать задачу в проект')}</h2>
    <p>{t('Ева создаст отдельный рабочий чат только после подтверждения. История личной беседы не передаётся.')}</p>
    {!proposal && !launchAttempted ? <div style={{display:'grid',gap:12}}>
      {loading ? <p role="status">{t('Загрузка проектов…')}</p> : projects.length === 0 ? <p>{t('Нет готовых проектов. Откройте настройки нужного проекта и нажмите «Сохранить».')}</p> : <>
        <label>{t('Проект')}<select style={{width:'100%'}} value={projectId} disabled={busy} onChange={event=>setProjectId(event.target.value)}>
          <option value="">{t('Выберите проект')}</option>
          {projects.map(project=><option key={project.delegationProjectId} value={project.delegationProjectId}>{project.name ?? project.path}</option>)}
        </select></label>
        <label>{t('Краткая задача')}<input value={objective} maxLength={512} style={{width:'100%'}} disabled={busy} onChange={event=>setObjective(event.target.value)} /></label>
        <small>{bytes}/512 {t('байт')}</small>
        <button type="button" disabled={!canPrepare} onClick={()=>void send({operation:'prepare',projectId,sourceTaskId,objective:objective.trim()})}>{t('Подготовить предложение')}</button>
      </>}
    </div> : null}
    {proposal && !launchAttempted ? <section style={{display:'grid',gap:8}}>
      <strong>{proposal.projectTitle}</strong>
      <small style={{overflowWrap:'anywhere'}}>{proposal.canonicalWorkspace}</small>
      <p>{proposal.objective}</p>
      <p>{t('Только чтение: без изменения файлов, выполнения команд и публикации.')}</p>
      {proposal.phase === 'proposed' ?
        <button type="button" disabled={busy} onClick={()=>void send({operation:'confirm',receipt:proposal})}>{t('Подтвердить эту цель')}</button> :
        <button type="button" disabled={busy} onClick={()=>void send({operation:'launch',receipt:proposal,confirmReadOnlyExecution:true})}>{t('Разрешить запуск только на чтение')}</button>}
    </section> : null}
    {outcome ? <section role="status">
      <p>{t(outcome.state === 'dispatched' ? (outcome.localChatId ? 'Рабочий чат создан. Откройте его в списке проекта.' : 'Запуск принят ядром, но чат пока не появился.')
        : outcome.state === 'failed' ? 'Ядро не смогло запустить работу.'
        : outcome.state === 'not_launched' ? 'Запуск не найден. Автоматического повтора не будет.'
        : 'Исход запуска неизвестен. Повторный запуск заблокирован.')}</p>
      {(!outcome.localChatId && outcome.state !== 'failed') ? <button type="button" disabled={busy} onClick={()=>void send({operation:'status',handoffId:outcome.handoffId})}>{t('Проверить состояние')}</button> : null}
    </section> : null}
    <section aria-label={t('История переданных задач')} style={{marginTop:16,borderTop:'1px solid var(--border, #625477)',paddingTop:12}}>
      <div style={{display:'flex',justifyContent:'space-between',alignItems:'center',gap:8}}>
        <strong>{t('История переданных задач')}</strong>
        <button type="button" disabled={historyLoading||busy} onClick={()=>void refreshHistory()}>{t('Обновить историю')}</button>
      </div>
      {historyLoading ? <p role="status">{t('Загрузка истории…')}</p> : null}
      {historyError ? <p role="alert">{t('Не удалось получить историю. Можно повторить проверку.')}</p> : null}
      {!historyLoading && !historyError && history.length===0 ? <p>{t('Переданных задач пока нет.')}</p> : null}
      {history.map(row=><article key={row.handoffId} style={{padding:'10px 0',borderBottom:'1px solid var(--border, #625477)'}}>
        <strong>{row.projectTitle}</strong>
        <p style={{margin:'4px 0',overflowWrap:'anywhere'}}>{row.objective}</p>
        <small>{new Date(row.observedAtMs ?? row.updatedAtMs).toLocaleString()}</small>
        <p role="status">{t(row.executionState === 'completed' ? 'Задача завершена'
          : row.executionState === 'failed' ? 'Рабочая задача завершилась ошибкой'
          : row.executionState === 'stopped' ? 'Рабочая задача остановлена'
          : row.executionState === 'started' ? 'Старт зафиксирован; итог ещё не известен'
          : row.dispatchState === 'dispatched' ? 'Передача подтверждена; итог ещё не известен'
          : row.dispatchState === 'claimed' ? 'Исход запуска неизвестен. Повторный запуск заблокирован.'
          : row.dispatchState === 'failed' ? 'Ядро не смогло запустить работу.'
          : row.recordState === 'revoked' ? 'Предложение отозвано'
          : row.recordState === 'expired' ? 'Предложение просрочено'
          : 'Запуск не найден. Автоматического повтора не будет.')}</p>
        {row.excerpt !== undefined ? <p style={{whiteSpace:'pre-wrap',overflowWrap:'anywhere'}}>{row.excerpt}{row.excerptTruncated?'…':''}</p> : null}
        {row.dispatchState==='dispatched'||row.dispatchState==='claimed' ? <button type="button" disabled={busy} onClick={()=>void send({operation:'status',handoffId:row.handoffId})}>{t('Найти рабочий чат')}</button> : null}
      </article>)}
      {historyMore ? <small>{t('Показаны 16 последних передач этой задачи.')}</small> : null}
    </section>
    {error ? <p role="alert">{t(error)}</p> : null}
    <div style={{display:'flex',justifyContent:'flex-end',marginTop:16}}><button type="button" disabled={busy} onClick={onClose}>{t('Закрыть')}</button></div>
  </dialog>
}
