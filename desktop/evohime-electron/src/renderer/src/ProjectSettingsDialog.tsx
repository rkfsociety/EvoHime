import { useCallback, useEffect, useRef, useState } from 'react'
import type { ProjectSettingsDraft, WorkspaceSelection } from '@shared/api'
import { useShellApi } from './shell-api'
import { useT } from './i18n'

export function ProjectSettingsDialog({ path, onClose, onSaved }: { path?: string; onClose: () => void; onSaved: (selection: WorkspaceSelection) => void }): React.JSX.Element {
  const api = useShellApi()
  const t = useT()
  const dialog = useRef<HTMLDialogElement>(null)
  const [draft, setDraft] = useState<ProjectSettingsDraft | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const alive = useRef(true)
  useEffect(() => {
    alive.current = true
    const element = dialog.current
    element?.showModal()
    return () => { alive.current = false; element?.close() }
  }, [])
  const choose = useCallback(async (existing?: string) => {
    if (!api) return
    setBusy(true); setError('')
    try {
      const result = await api.invoke('workspace.projectDraft', existing === undefined ? {} : { path: existing })
      if (!alive.current) return
      if (result.ok && result.value) setDraft(result.value)
      else if (!result.ok) setError(result.message)
    } catch { if (alive.current) setError('Не удалось прочитать настройки проекта.') }
    finally { if (alive.current) setBusy(false) }
  }, [api])
  useEffect(() => { if (path !== undefined) void choose(path) }, [path, choose])
  const editReference = async (rootId?: string) => {
    if (!api || !draft) return
    setBusy(true); setError('')
    try {
      const result = rootId === undefined
        ? await api.invoke('workspace.addProjectReference', { token: draft.token })
        : await api.invoke('workspace.removeProjectReference', { token: draft.token, rootId })
      if (!alive.current) return
      if (result.ok) setDraft(value => value && ({ ...value, references: result.value }))
      else setError(result.message)
    } catch { if (alive.current) setError('Не удалось изменить список папок проекта.') }
    finally { if (alive.current) setBusy(false) }
  }
  const save = async () => {
    if (!api || !draft) return
    setBusy(true); setError('')
    try {
      const result = await api.invoke('workspace.saveProject', { token: draft.token, name: draft.name, instructions: draft.instructions, revision: draft.revision })
      if (!alive.current) return
      if (result.ok) onSaved(result.value)
      else setError(result.message)
    } catch { if (alive.current) setError('Не удалось сохранить настройки. Проверьте папку и актуальность инструкции.') }
    finally { if (alive.current) setBusy(false) }
  }
  return <dialog ref={dialog} aria-labelledby="project-settings-title" onCancel={event => { event.preventDefault(); if (!busy) onClose() }} style={{ background: 'var(--surface, #211c30)', color: 'var(--text, #f3efff)', border: '1px solid #625477', borderRadius: 16, padding: 24, width: 'min(560px, 90vw)', maxHeight: '85vh', overflow: 'auto' }}>
    <h2 id="project-settings-title">{t(path ? 'Настройки проекта' : 'Создать проект')}</h2>
    <div style={{ display: 'grid', gap: 12 }}>
      <label>{t('Основная папка проекта')}<input readOnly value={draft?.path ?? path ?? ''} style={{ width: '100%' }} /></label>
      {!path && !draft && <button type="button" disabled={busy} onClick={() => void choose()}>{t('Выбрать папку')}</button>}
      <label>{t('Название проекта')}<input disabled={!draft || busy} value={draft?.name ?? ''} maxLength={120} style={{ width: '100%' }} onChange={event => setDraft(value => value && ({ ...value, name: event.target.value }))} /></label>
      <label>{t('Инструкции Еве для этого проекта')}<textarea rows={7} disabled={!draft || busy} value={draft?.instructions ?? ''} maxLength={15000} style={{ width: '100%', resize: 'vertical' }} onChange={event => setDraft(value => value && ({ ...value, instructions: event.target.value }))} /></label>
      <small>{t('Инструкции сохраняются в отдельном файле .evohime/rules и не заменяют AGENTS.md. Права доступа не изменяются.')}</small>
      <section aria-label={t('Дополнительные папки')}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8 }}><strong>{t('Дополнительные папки')}</strong><button type="button" disabled={!draft || busy || (draft.references?.length ?? 0) >= 7} onClick={() => void editReference()}>{t('Добавить папку')}</button></div>
        <small>{t('Только чтение файлов. Изменения, команды и Git остаются в основной папке.')}</small>
        {(draft?.references ?? []).map(reference => <div key={reference.rootId} style={{ display: 'flex', gap: 8, alignItems: 'center', marginTop: 6 }}>
          <input value={reference.path} readOnly aria-label={t('Дополнительная папка')} title={reference.path} style={{ flex: 1, minWidth: 0 }} />
          <button type="button" disabled={busy} onClick={() => void editReference(reference.rootId)} aria-label={t('Убрать папку')}>{t('Убрать папку')}</button>
        </div>)}
        <small>{t('Доступ к новым папкам появится после сохранения и следующего запуска задачи чата.')}</small>
      </section>
      {error && <p role="alert">{t(error)}</p>}
      <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}><button type="button" disabled={busy} onClick={onClose}>{t('Отмена')}</button><button type="button" disabled={!draft?.name.trim() || busy} onClick={() => void save()}>{t('Сохранить')}</button></div>
    </div>
  </dialog>
}
