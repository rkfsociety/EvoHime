import { useEffect, useId, useRef, useState } from 'react'
import type { HiveProjectInstructionResult } from '@shared/api'
import { useShellApi } from './shell-api'
import { useT } from './i18n'

const MAX_BYTES = 8192

/** Private editor mounted inside one registered Hive project card. */
export function HiveProjectInstructionEditor({projectId, projectName, enabled}: {
  readonly projectId: string
  readonly projectName: string
  readonly enabled: boolean
}): React.JSX.Element {
  const api = useShellApi()
  const t = useT()
  const id = useId()
  const generation = useRef(0)
  const [open,setOpen] = useState(false)
  const [current,setCurrent] = useState<HiveProjectInstructionResult|null>(null)
  const [draft,setDraft] = useState('')
  const [busy,setBusy] = useState(false)
  const [error,setError] = useState('')
  const [saved,setSaved] = useState(false)
  useEffect(()=>()=>{generation.current++},[])
  const bytes = new TextEncoder().encode(draft).length
  const valid = bytes <= MAX_BYTES && !/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(draft)
  const dirty = current !== null && draft !== current.text
  const load = async () => {
    if (!api || !enabled || busy) return
    const request = ++generation.current
    setBusy(true);setError('');setSaved(false)
    try {
      const result = await api.invoke('core.hiveProjectInstruction',{operation:'get',projectId})
      if (request !== generation.current) return
      if (!result.ok || result.value.projectId !== projectId) {
        setError(result.ok?'Core не подтвердил операцию с инструкцией.':result.message)
        return
      }
      setCurrent(result.value);setDraft(result.value.text)
    } catch { if(request===generation.current)setError('Core не подтвердил операцию с инструкцией.') }
    finally { if(request===generation.current)setBusy(false) }
  }
  const save = async () => {
    if (!api || !enabled || busy || !current || !dirty || !valid) return
    const request = ++generation.current
    const submitted = draft
    setBusy(true);setError('');setSaved(false)
    try {
      const result = await api.invoke('core.hiveProjectInstruction',{operation:'save',projectId,text:submitted,expectedRevision:current.revision,expectedBindingDigest:current.bindingDigest})
      if(request!==generation.current)return
      if(!result.ok || result.value.projectId!==projectId || result.value.text!==submitted || result.value.bindingDigest!==current.bindingDigest){
        setError(result.ok?'Core не подтвердил операцию с инструкцией.':result.message)
        return
      }
      setCurrent(result.value);setDraft(result.value.text);setSaved(true)
    } catch { if(request===generation.current)setError('Core не подтвердил операцию с инструкцией.') }
    finally { if(request===generation.current)setBusy(false) }
  }
  return <section className="hive-project-instruction">
    <button type="button" className="hive-project-instruction__toggle" aria-expanded={open} aria-controls={id}
      aria-label={t('Инструкция Королевы')+' — '+projectName} disabled={!enabled||busy}
      onClick={()=>{setOpen(!open);if(!open&&!current)void load()}}>
      <span>{t('Инструкция Королевы')}</span>
      <span aria-hidden="true">{open?'−':'+'}</span>
    </button>
    {open?<div id={id} className="hive-project-instruction__body">
      <p className="hive-settings-hint">{t('Действует для новых задач этого проекта. Королева сама передаст агентам только нужные требования. Правила AGENTS.md и разрешения не меняются.')}</p>
      <p className="hive-settings-hint">{t('Текст получает модель Королевы. Не добавляйте пароли и API-ключи.')}</p>
      {current?<label className="hive-project-instruction__field">
        <span>{t('Правила и инструкции')}</span>
        <textarea value={draft} rows={5} maxLength={MAX_BYTES} disabled={!enabled||busy} aria-describedby={id+'-count'}
          onChange={event=>{setDraft(event.target.value);setSaved(false);setError('')}} />
        <small id={id+'-count'} className="hive-settings-hint" aria-invalid={!valid}>{bytes}/{MAX_BYTES} {t('байт')}</small>
      </label>:<p role="status" className="hive-settings-hint">{t(busy?'Загрузка инструкции…':'Сохранённая инструкция пока недоступна.')}</p>}
      {!valid?<p role="alert" className="hive-settings-hint">{t('Инструкция превышает допустимый размер или содержит недопустимые символы.')}</p>:null}
      <div className="hive-project-instruction__actions">
        {current?<button type="button" className="hive-settings-btn--primary" disabled={!enabled||busy||!dirty||!valid} onClick={()=>void save()}>{t(busy?'Сохранение…':'Сохранить инструкцию')}</button>:null}
        <button type="button" disabled={!enabled||busy} onClick={()=>void load()}>{t(dirty?'Отменить правки и загрузить':'Обновить инструкцию')}</button>
      </div>
      {saved?<small role="status" className="hive-settings-hint hive-settings-hint--success">{t('Инструкция сохранена')}</small>:null}
      {error?<p role="alert" className="hive-settings-hint">{t(error)}</p>:null}
    </div>:null}
  </section>
}
