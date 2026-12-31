import { useEffect, useId, useRef, useState } from 'react'
import { draftFromSpecialist, expectedSpecialist, specialistEditable, specialistReceiptMatches, validSpecialistDraft, type SpecialistDraft, type SpecialistEdit,
  type SpecialistError, type SpecialistMetadata, type SpecialistModelPolicy, type SpecialistPage, type SpecialistReply,
  type SpecialistRequest, type SpecialistRouteChoice, type SpecialistSaveRequest, type SpecialistState } from '@shared/hive-project-specialists'
import { useShellApi } from './shell-api'
import { useT } from './i18n'

const PAGE_SIZE=16
const EMPTY:SpecialistDraft={display_name:'',role_slug:'researcher',priority:50,state:'paused',instruction:'',model_policy:{kind:'inherit'}}
const LABELS:Record<SpecialistState,string>={active:'Активен',paused:'На паузе',archived:'В архиве'}
const ROLE_LABELS:Readonly<Record<string,string>>={
  researcher:'Исследователь',planner:'Планировщик',architect:'Архитектор',reviewer:'Ревьюер',
  implementer:'Разработчик',tester:'Тестировщик',releaser:'Релиз-инженер',worker:'Агент'
}
const ERRORS:Partial<Record<SpecialistError,string>>={
  unauthorized:'Нет подтверждённого доступа владельца.',
  project_binding_changed:'Привязка проекта изменилась. Перечитайте список.',
  specialist_revision_conflict:'Специалист изменён. Отмените правки и перечитайте список.',
  specialist_operation_conflict:'Операция конфликтует с сохранённой записью.',
  specialist_integrity_mismatch:'Связанные записи расходятся. Изменения заблокированы.',
  specialist_project_read_denied:'Для активного специалиста нужно разрешение чтения проекта.',
  specialist_assignment_busy_or_unknown:'Завершение назначения не подтверждено. Изменения заблокированы до подтверждённого восстановления.',
  specialist_assignment_conflict:'Состояние назначения изменилось. Перечитайте список; принудительное восстановление недоступно.',
  specialist_backend_or_route_unavailable:'Этот маршрут пока недоступен для специалистов.',
  specialist_reasoning_unavailable:'Этот режим размышлений пока недоступен для специалистов.',
  specialist_route_not_configured:'Маршрут больше не настроен.',
  specialist_model_or_effort_not_configured:'Модель или размышления больше не совпадают с настройкой.',
  specialist_transport_unknown:'Результат не подтверждён. Повторите точно ту же операцию или перечитайте список.',
  specialist_protocol_error:'Ответ Core не подтверждён. Повторите ту же операцию или перечитайте список.',
  project_not_registered:'Проект не зарегистрирован.',
  project_unavailable:'Проект недоступен.',
  project_identity_unavailable:'Не удалось подтвердить папку проекта.',
  specialist_not_found:'Специалист не найден.',
  specialist_storage_unavailable:'Хранилище специалистов недоступно.'
}
function errorLabel(code:SpecialistError):string{return ERRORS[code]??'Core отклонил операцию со специалистом.'}
function assignmentLabel(row:SpecialistMetadata):string|null {
  switch(row.assignment_state){
    case 'reserved':return 'Назначение зарезервировано. Изменения пока недоступны.'
    case 'running':return 'Завершение назначения не подтверждено. Это не подтверждает, что агент сейчас работает.'
    case 'unknown':return 'Состояние назначения неизвестно. Требуется подтверждённое восстановление; изменения недоступны.'
    case null:return null
  }
}
function sameRoute(a:SpecialistRouteChoice['settings']['route'],b:SpecialistRouteChoice['settings']['route']):boolean {
  return a.backend===b.backend&&a.route_ref===b.route_ref&&a.provider===b.provider&&a.provider_profile===b.provider_profile
}
export function specialistPolicySelectable(policy:SpecialistModelPolicy,choices:readonly SpecialistRouteChoice[]):boolean{
  if(policy.kind==='inherit')return true
  const c=choices.find(x=>sameRoute(x.settings.route,policy.route))
  return !!c&&c.selectable&&(policy.model.kind==='inherit'||policy.model.model===c.settings.model)
    &&(policy.reasoning_effort.kind==='inherit'||policy.reasoning_effort.effort===c.settings.reasoning_effort)
}
export function specialistDraftPolicyAllowed(draft:SpecialistDraft,edit:SpecialistEdit|null,choices:readonly SpecialistRouteChoice[]):boolean{
  if(specialistPolicySelectable(draft.model_policy,choices))return true
  // An unavailable route must never prevent stopping an existing assignment-free specialist.
  if(!edit||draft.state==='active'||draft.state===edit.metadata.membership.state)return false
  return JSON.stringify({...draft,state:edit.metadata.membership.state})===JSON.stringify(draftFromSpecialist(edit))
}
export function sameSpecialistRetry(request:SpecialistSaveRequest,projectId:string,binding:string,draft:SpecialistDraft,edit:SpecialistEdit|null):boolean{
  return request.project_id===projectId&&request.expected_binding_digest===binding
    &&request.specialist_id===(edit?.metadata.membership.specialist_id??null)
    &&JSON.stringify(request.expected)===(JSON.stringify(edit?expectedSpecialist(edit.metadata.membership):null))
    &&JSON.stringify(request.draft)===JSON.stringify(draft)
}

/** A closed project card does not read instructions; list metadata only on explicit opening. */
export function HiveProjectSpecialists({projectId,projectName,enabled}:{readonly projectId:string;readonly projectName:string;readonly enabled:boolean}):React.JSX.Element{
  const api=useShellApi(),t=useT(),id=useId()
  const generation=useRef(0),currentProject=useRef(projectId)
  currentProject.current=projectId
  const [open,setOpen]=useState(false),[busy,setBusy]=useState(false)
  const [page,setPage]=useState<SpecialistPage|null>(null),[cursor,setCursor]=useState<string|null>(null)
  const [history,setHistory]=useState<readonly (string|null)[]>([])
  const [edit,setEdit]=useState<SpecialistEdit|null>(null),[draft,setDraft]=useState<SpecialistDraft|null>(null)
  const [error,setError]=useState(''),[notice,setNotice]=useState('')
  const [uncertain,setUncertain]=useState(false),[conflict,setConflict]=useState(false)
  const retry=useRef<SpecialistSaveRequest|null>(null)
  const inFlight=useRef(false)
  useEffect(()=>()=>{generation.current++;inFlight.current=false;retry.current=null},[projectId])
  const request=async(body:SpecialistRequest):Promise<SpecialistReply>=>{
    if(!api)return {accepted:false,error_code:'specialist_transport_unknown'}
    try{const result=await api.invoke('core.hiveProjectSpecialists',body);return result.ok?result.value:{accepted:false,error_code:'specialist_transport_unknown'}}
    catch{return {accepted:false,error_code:'specialist_transport_unknown'}}
  }
  const live=(g:number)=>generation.current===g&&currentProject.current===projectId
  const begin=()=>{inFlight.current=true;setBusy(true);setError('');return ++generation.current}
  const finish=(g:number)=>{if(live(g)){inFlight.current=false;setBusy(false)}}
  const load=async(after:string|null,back:readonly (string|null)[],allowBusy=false)=>{
    if(!enabled||!api||(!allowBusy&&inFlight.current))return
    const g=begin()
    try{
      const answer=await request({operation:'list',project_id:projectId,after,limit:PAGE_SIZE})
      if(!live(g))return
      if(!answer.accepted){setError(errorLabel(answer.error_code));setPage(null);return}
      if(answer.result.kind!=='list'||answer.result.page.rows.some(row=>row.membership.project_id!==projectId)){
        setError(errorLabel('specialist_protocol_error'));setPage(null);return
      }
      setPage(answer.result.page);setCursor(after);setHistory(back)
    }finally{finish(g)}
  }
  const clearDraft=()=>{setDraft(null);setEdit(null);retry.current=null;setUncertain(false);setConflict(false)}
  const startCreate=()=>{if(!page||!enabled||inFlight.current||draft)return;setEdit(null);setDraft({...EMPTY});setError('');setNotice('')}
  const startEdit=async(row:SpecialistMetadata,desired?:SpecialistState)=>{
    if(!page||!enabled||inFlight.current||draft||row.membership.project_id!==projectId||!specialistEditable(row))return
    const binding=page.project_binding_digest,specialistId=row.membership.specialist_id,g=begin()
    setNotice('')
    try{
      const answer=await request({operation:'get',project_id:projectId,expected_binding_digest:binding,specialist_id:specialistId})
      if(!live(g))return
      if(!answer.accepted){setError(errorLabel(answer.error_code));return}
      if(answer.result.kind!=='get'||answer.result.specialist.metadata.membership.project_id!==projectId
        ||answer.result.specialist.metadata.membership.project_binding_digest!==binding||answer.result.specialist.metadata.membership.specialist_id!==specialistId){
        setError(errorLabel('specialist_protocol_error'));return
      }
      const received=answer.result.specialist
      if(!specialistEditable(received.metadata)){
        // Refresh metadata only; do not retain the private instruction for a blocked assignment.
        setPage(current=>current&&current.project_binding_digest===binding?{...current,rows:current.rows.map(item=>item.membership.specialist_id===specialistId?received.metadata:item)}:current)
        setError(assignmentLabel(received.metadata)??errorLabel('specialist_assignment_busy_or_unknown'));return
      }
      // A stale row action must not become a different lifecycle transition.
      if(JSON.stringify(expectedSpecialist(received.metadata.membership))!==JSON.stringify(expectedSpecialist(row.membership))
        ||received.metadata.membership.state!==row.membership.state){setError(errorLabel('specialist_revision_conflict'));return}
      const next=draftFromSpecialist(received)
      setEdit(received);setDraft(desired?{...next,state:desired}:next)
    }finally{finish(g)}
  }
  const save=async()=>{
    if(!page||!draft||!enabled||inFlight.current||conflict||(edit!==null&&!specialistEditable(edit.metadata))||!validSpecialistDraft(draft)||!specialistDraftPolicyAllowed(draft,edit,page.configured_routes))return
    const binding=page.project_binding_digest
    let body=retry.current
    if(body&&!sameSpecialistRetry(body,projectId,binding,draft,edit)){setConflict(true);setError(errorLabel('specialist_operation_conflict'));return}
    if(!body)body={operation:'save',project_id:projectId,expected_binding_digest:binding,operation_id:globalThis.crypto.randomUUID(),requested_at_ms:Date.now(),
      specialist_id:edit?.metadata.membership.specialist_id??null,expected:edit?expectedSpecialist(edit.metadata.membership):null,draft}
    retry.current=body
    const g=begin();setNotice('')
    try{
      const answer=await request(body)
      if(!live(g))return
      if(!answer.accepted){
        const unknown=answer.error_code==='specialist_transport_unknown'||answer.error_code==='specialist_protocol_error'
        setUncertain(unknown)
        if(!unknown){
          retry.current=null
          if(['project_binding_changed','specialist_revision_conflict','specialist_operation_conflict','specialist_integrity_mismatch','specialist_not_found','specialist_assignment_busy_or_unknown','specialist_assignment_conflict'].includes(answer.error_code))setConflict(true)
        }
        setError(errorLabel(answer.error_code));return
      }
      if(answer.result.kind!=='save'||answer.result.receipt.project_id!==projectId||answer.result.receipt.operation_id!==body.operation_id
        ||answer.result.receipt.project_binding_digest!==binding||!specialistReceiptMatches(body,answer.result.receipt,edit?.metadata.membership.profile_id??null)){
        setUncertain(true);setError(errorLabel('specialist_protocol_error'));return
      }
      clearDraft();setNotice('Специалист сохранён.')
      // Refresh this page only after the exact committed receipt, not a local optimistic edit.
      await load(cursor,history,true)
    }finally{finish(g)}
  }
  const choices=page?.configured_routes??[]
  const selectedChoice=draft?.model_policy.kind==='pinned'?choices.findIndex(c=>sameRoute(c.settings.route,(draft.model_policy as Extract<SpecialistModelPolicy,{kind:'pinned'}>).route)):-1
  const choice=selectedChoice>=0?choices[selectedChoice]:undefined
  const writable=enabled&&!busy&&!uncertain&&!conflict
  const update=(patch:Partial<SpecialistDraft>)=>{if(writable&&draft){setDraft({...draft,...patch});setNotice('');setError('')}}
  const valid=draft!==null&&validSpecialistDraft(draft)&&specialistDraftPolicyAllowed(draft,edit,choices)
  return <section className="hive-project-instruction" data-specialist-navigation-blocked={busy||draft!==null?"true":undefined}>
    <button type="button" className="hive-project-instruction__toggle" aria-expanded={open} aria-controls={id}
      aria-label={t('Специалисты проекта')+' — '+projectName} disabled={!enabled||busy||draft!==null}
      onClick={()=>{setOpen(!open);if(!open&&!page)void load(null,[])}}>
      <span>{t('Специалисты проекта')}</span><span aria-hidden="true">{open?'−':'+'}</span>
    </button>
    {open?<div id={id} className="hive-project-instruction__body">
      <p className="hive-settings-hint">{t('Королева выбирает активных специалистов проекта. Разрешения проекта не меняются. Маршруты ниже — настройки, не проверка доступности или цены.')}</p>
      {page?<>{!draft&&page.inherited_runtime_unavailable_reason?<p className="hive-settings-hint">{t('Запуск с наследуемыми настройками недоступен. Политику можно сохранить.')} {t(errorLabel(page.inherited_runtime_unavailable_reason))}</p>:null}<div className="hive-project-instruction__actions">
        <button type="button" className="hive-settings-btn--primary" disabled={!enabled||busy||draft!==null} onClick={startCreate}>{t('Добавить специалиста')}</button>
        <button type="button" disabled={!enabled||busy||draft!==null} onClick={()=>void load(cursor,history)}>{t('Обновить')}</button>
      </div>
      {page.rows.length===0?<p role="status">{t('В проекте пока нет специалистов.')}</p>:<ul className="hive-watched-repos">
        {page.rows.map(row=><li key={row.membership.specialist_id} className="hive-watched-repos__item">
          <div className="hive-project-card__header"><div className="hive-project-card__identity hive-specialist-card__identity"><strong>{row.display_name}</strong>
            <small>{t(Object.prototype.hasOwnProperty.call(ROLE_LABELS,row.membership.role_slug)?(ROLE_LABELS[row.membership.role_slug]??row.membership.role_slug):row.membership.role_slug)} · {t('Приоритет')} {row.membership.priority} · {t(LABELS[row.membership.state])}</small>
            {assignmentLabel(row)?<small role="status" className="hive-settings-hint">{t(assignmentLabel(row)!)}</small>:null}</div></div>
          <div className="hive-project-instruction__actions">
            <button type="button" disabled={!enabled||busy||draft!==null||!specialistEditable(row)} onClick={()=>void startEdit(row)}>{t('Редактировать')}</button>
            {row.membership.state!=='archived'?<>
              <button type="button" disabled={!enabled||busy||draft!==null||!specialistEditable(row)} onClick={()=>void startEdit(row,row.membership.state==='active'?'paused':'active')}>{t(row.membership.state==='active'?'Пауза':'Возобновить')}</button>
              <button type="button" disabled={!enabled||busy||draft!==null||!specialistEditable(row)} onClick={()=>void startEdit(row,'archived')}>{t('Архивировать')}</button>
            </>:<button type="button" disabled={!enabled||busy||draft!==null||!specialistEditable(row)} onClick={()=>void startEdit(row,'paused')}>{t('Восстановить на паузе')}</button>}
          </div>
        </li>)}
      </ul>}
      <div className="hive-project-instruction__actions">
        {history.length>0?<button type="button" disabled={!enabled||busy||draft!==null} onClick={()=>void load(history.at(-1)??null,history.slice(0,-1))}>{t('Назад')}</button>:null}
        {page.next_after!==null?<button type="button" disabled={!enabled||busy||draft!==null} onClick={()=>void load(page.next_after,[...history,cursor])}>{t('Далее')}</button>:null}
      </div></>:<><p role="status">{t(busy?'Загрузка специалистов…':'Список специалистов недоступен.')}</p>
        <button type="button" disabled={!enabled||busy} onClick={()=>void load(null,[])}>{t('Обновить')}</button></>}
      {draft?<div className="hive-project-instruction__body">
        <strong>{t(edit?'Редактирование специалиста':'Новый специалист')}</strong>
        <label className="hive-project-instruction__field">{t('Название')}<input value={draft.display_name} maxLength={128} disabled={!writable} onChange={e=>update({display_name:e.target.value})}/></label>
        <label className="hive-project-instruction__field">{t('Роль (идентификатор)')}<input value={draft.role_slug} maxLength={64} disabled={!writable} onChange={e=>update({role_slug:e.target.value})}/></label>
        <small className="hive-settings-hint">{t('Роль: строчные латинские буквы, цифры и дефис. Для неизвестной роли используется набор инструментов исследователя.')}</small>
        <label className="hive-project-instruction__field">{t('Приоритет (1 — высший)')}<input type="number" min={1} max={100} value={Number.isFinite(draft.priority)?draft.priority:''} disabled={!writable} onChange={e=>update({priority:e.target.valueAsNumber})}/></label>
        <label className="hive-project-instruction__field">{t('Состояние')}<select value={draft.state} disabled={!writable} onChange={e=>update({state:e.target.value as SpecialistState})}>
          {(['active','paused','archived'] as const).map(s=><option key={s} value={s}>{t(LABELS[s])}</option>)}</select></label>
        <label className="hive-project-instruction__field">{t('Инструкция специалиста')}<textarea value={draft.instruction} rows={5} maxLength={8192} disabled={!writable} onChange={e=>update({instruction:e.target.value})}/>
          <small>{new TextEncoder().encode(draft.instruction).length}/8192 {t('байт')}</small></label>
        <small className="hive-settings-hint">{t('Инструкцию получает назначенный специалист. Не добавляйте пароли и API-ключи.')}</small>
        <label className="hive-project-instruction__field">{t('Маршрут модели')}<select disabled={!writable} value={draft.model_policy.kind==='inherit'?'inherit':selectedChoice<0?'missing':String(selectedChoice)}
          onChange={e=>{if(e.target.value==='inherit')update({model_policy:{kind:'inherit'}});else{const c=choices[Number(e.target.value)];if(c?.selectable)update({model_policy:{kind:'pinned',route:c.settings.route,model:{kind:'inherit'},reasoning_effort:{kind:'inherit'}}})}}}>
          <option value="inherit">{t('Наследовать настройки Улья')}</option>
          {draft.model_policy.kind==='pinned'&&selectedChoice<0?<option value="missing" disabled>{t('Ранее выбранный маршрут недоступен')}</option>:null}
          {choices.map((c,i)=><option key={i} value={i} disabled={!c.selectable}>{c.settings.route.provider_profile??c.settings.route.provider??c.settings.route.backend} · {c.settings.model}{c.selectable?'':' · '+t(errorLabel((c.unsupported_reason??'specialist_backend_or_route_unavailable') as SpecialistError))}</option>)}
        </select></label>
        {draft.model_policy.kind==='inherit'&&page?.inherited_runtime_unavailable_reason?<p role="status" className="hive-settings-hint">{t('Запуск с наследуемыми настройками недоступен. Политику можно сохранить.')} {t(errorLabel(page.inherited_runtime_unavailable_reason))}</p>:null}
        {draft.model_policy.kind==='pinned'&&choice?<><label className="hive-project-instruction__field">{t('Модель')}<select disabled={!writable||!choice.selectable}
          value={draft.model_policy.model.kind==='inherit'?'inherit':draft.model_policy.model.model===choice.settings.model?'exact':'missing'}
          onChange={e=>{if(draft.model_policy.kind==='pinned')update({model_policy:{...draft.model_policy,model:e.target.value==='exact'?{kind:'pinned',model:choice.settings.model}:{kind:'inherit'}}})}}>
          <option value="inherit">{t('Наследовать')} · {choice.settings.model}</option><option value="exact">{t('Закрепить')} · {choice.settings.model}</option>
          {draft.model_policy.model.kind==='pinned'&&draft.model_policy.model.model!==choice.settings.model?<option value="missing" disabled>{t('Модель больше не настроена')}</option>:null}</select></label>
          <label className="hive-project-instruction__field">{t('Размышления')}<select disabled={!writable||!choice.selectable}
          value={draft.model_policy.reasoning_effort.kind==='inherit'?'inherit':draft.model_policy.reasoning_effort.effort===choice.settings.reasoning_effort?'exact':'missing'}
          onChange={e=>{if(draft.model_policy.kind==='pinned')update({model_policy:{...draft.model_policy,reasoning_effort:e.target.value==='exact'&&choice.settings.reasoning_effort!==null?{kind:'pinned',effort:choice.settings.reasoning_effort}:{kind:'inherit'}}})}}>
          <option value="inherit">{t('Наследовать')} · {choice.settings.reasoning_effort??t('По умолчанию')}</option>
          {choice.settings.reasoning_effort!==null?<option value="exact">{t('Закрепить')} · {choice.settings.reasoning_effort}</option>:null}
          {draft.model_policy.reasoning_effort.kind==='pinned'&&draft.model_policy.reasoning_effort.effort!==choice.settings.reasoning_effort?<option value="missing" disabled>{t('Режим больше не настроен')}</option>:null}</select></label></>:null}
        {!valid?<p className="hive-settings-hint">{t('Заполните допустимые поля и выберите настроенный маршрут.')}</p>:null}
        <div className="hive-project-instruction__actions">
          <button type="button" className="hive-settings-btn--primary" disabled={!enabled||busy||!valid||conflict} onClick={()=>void save()}>{t(uncertain?'Повторить ту же операцию':'Сохранить специалиста')}</button>
          <button type="button" disabled={busy} onClick={()=>{const reload=uncertain||conflict;clearDraft();setError('');if(reload){setPage(null);void load(null,[])}}}>{t(uncertain||conflict?'Отменить правки и перечитать список':'Отмена')}</button>
        </div>
      </div>:null}
      {busy?<p role="status">{t('Выполняется запрос…')}</p>:null}
      {notice?<p role="status" className="hive-settings-hint hive-settings-hint--success">{t(notice)}</p>:null}
      {error?<p role="alert" className="hive-settings-hint">{t(error)}</p>:null}
    </div>:null}
  </section>
}
