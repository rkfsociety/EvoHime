import { useEffect, useState } from 'react'
import type { CoreEvent, EvoHimeApiV1 } from '@shared/api'
import { useShellApi } from './shell-api'
import { ObservationField, ObservationHeading } from './ObservationCard'
import { useT } from './i18n'

interface WindowChoice { target: { hwnd: string }; app: string; title: string; excluded?: boolean }
interface Entry { start: number; end: number; app: string; kind: string; evidence: string; count: number }
interface Status { active: boolean; paused: boolean; status: string; scope?: string; entries?: Entry[] }
type Profile = 'general' | 'browser' | 'cad' | 'game'
type Operation = 'activity.list' | 'activity.start' | 'activity.pause' | 'activity.resume' | 'activity.stop' | 'activity.delete' | 'activity.status'

function payload<T>(events: readonly CoreEvent[], type: string): T | null {
  try { return JSON.parse(events.find((e) => e.eventType === type)?.payload ?? 'null') as T | null }
  catch { return null }
}

const statuses: Record<string, string> = {
  watching: 'Наблюдение активно', paused: 'На паузе', stopped: 'Остановлено',
  invalid_scope: 'Проверь выбранные окна и проект', excluded_window: 'Окно исключено',
  window_unavailable: 'Выбранное окно недоступно', desktop_unavailable: 'Сервис наблюдения недоступен',
  history_unavailable: 'Локальная история недоступна', project_write_failed: 'Не удалось записать проект',
  file_watch_unavailable: 'Наблюдение файлов недоступно', pause_before_delete: 'Сначала поставь сеанс на паузу',
  stop_unconfirmed: 'Остановка источника не подтверждена. Повтори остановку.'
}
const evidence: Record<string, string> = {
  observed: 'Наблюдение', observed_visual: 'Наблюдение OCR', confirmed_file_metadata: 'Подтверждено на диске',
  unavailable: 'Данных недостаточно', outside_scope: 'Вне охвата', events_dropped: 'Пропущены события',
  sample_budget_exceeded: 'Часть событий пропущена', watch_overflow: 'Переполнение событий файлов',
  file_watch_unavailable: 'Наблюдение файлов недоступно', desktop_unavailable: 'Сервис недоступен',
  file_unverified: 'Запись файла не удалось подтвердить', ui_unavailable: 'Интерфейс недоступен',
  window_unavailable: 'Окно больше недоступно'
}

/** Controls a user-started, read-only desktop observation session. */
export function ActivityObservationPanel({ events, connected }: { events: readonly CoreEvent[]; connected: boolean }): React.JSX.Element {
  const t = useT()
  const api = useShellApi()
  const [scope, setScope] = useState<'one' | 'multiple' | 'switches'>('one')
  const [selected, setSelected] = useState<string[]>([])
  const [excluded, setExcluded] = useState<string[]>([])
  const [excludedApps, setExcludedApps] = useState('')
  const [profiles, setProfiles] = useState<Record<string, Profile>>({})
  const [project, setProject] = useState('')
  const [file, setFile] = useState('activity.md')
  const [watchFiles, setWatchFiles] = useState(false)
  const [visual, setVisual] = useState(false)
  const [error, setError] = useState('')
  const list = payload<{ windows?: WindowChoice[] }>(events, 'local.activity.windows')
  const status = payload<Status>(events, 'local.activity')
  const active = !!status?.active
  const send = async (operation: Operation) => {
    if (!api || !connected) return
    const settingsJson = operation === 'activity.delete' ? 'confirmed' : operation === 'activity.start'
      ? JSON.stringify({
        scope, windows: selected, excluded_windows: excluded,
        excluded_apps: excludedApps.split(',').map((v) => v.trim()).filter(Boolean),
        profiles, project: project || null, project_file: project ? file : null,
        watch_files: !!project && watchFiles, visual
      }) : ''
    const result = await api.invoke('observation.command', { operation, settingsJson })
    setError(result.ok ? '' : result.message)
  }
  const chooseProject = async () => {
    if (!api) return
    const result = await api.invoke('shell.pickFolder', {})
    if (result.ok && !result.value.cancelled) setProject(result.value.path)
    else if (!result.ok) setError(result.message)
  }
  const toggle = (id: string, isExcluded: boolean) => {
    if (isExcluded) {
      setExcluded((old) => old.includes(id) ? old.filter((v) => v !== id) : [...old, id])
      setSelected((old) => old.filter((v) => v !== id))
    } else {
      setSelected((old) => old.includes(id) ? old.filter((v) => v !== id) : scope === 'one' ? [id] : [...old, id])
      setExcluded((old) => old.filter((v) => v !== id))
    }
  }
  return <section className="observation-card" aria-label={t("Наблюдение за работой")}>
    <ObservationHeading title="Наблюдение за работой" description="Ева читает события выбранных окон и файлов. Управление вводом отключено."
      status={(status && (statuses[status.status] ?? status.status)) || 'Остановлено'} active={active && !status?.paused} icon="activity" />
    {error && <p className="observation-card__error" role="alert">{error}</p>}
    {!active && <fieldset className="observation-form" disabled={!connected} aria-label={t("Настройки наблюдения")}>
      <div className="observation-form__row">
        <ObservationField label="Охват"><select value={scope} onChange={(e) => {
          setScope(e.target.value as typeof scope); setSelected([])
        }}><option value="one">{t("Одно окно")}</option><option value="multiple">{t("Несколько окон")}</option>
          <option value="switches">{t("Переключения между выбранными приложениями")}</option></select></ObservationField>
        <button type="button" className="button" onClick={() => void send('activity.list')}>{t("Показать окна")}</button>
      </div>
      {!!list?.windows?.length && <div className="observation-windows">
        {list.windows.map((w) => <div className="observation-window" key={w.target.hwnd}>
          <label><input type="checkbox" disabled={w.excluded} checked={selected.includes(w.target.hwnd)} onChange={() => toggle(w.target.hwnd, false)} />
            <span>{w.app} · {w.title || w.target.hwnd}</span></label>
          <label><input type="checkbox" checked={excluded.includes(w.target.hwnd)} onChange={() => toggle(w.target.hwnd, true)} /> {t("Исключить")}</label>
          {selected.includes(w.target.hwnd) && <select aria-label={t('Профиль') + ' ' + w.app} value={profiles[w.target.hwnd] ?? 'general'}
            onChange={(e) => setProfiles({ ...profiles, [w.target.hwnd]: e.target.value as Profile })}>
            <option value="general">{t("Общий")}</option><option value="browser">{t("Браузер")}</option>
            <option value="cad">{t("САПР")}</option><option value="game">{t("Игра")}</option>
          </select>}
        </div>)}
      </div>}
      <ObservationField label="Исключённые приложения через запятую">
        <input value={excludedApps} onChange={(e) => setExcludedApps(e.target.value)} />
      </ObservationField>
      <div className="observation-form__row observation-path">
        <button type="button" className="button" onClick={() => void chooseProject()}>{t("Привязать проект")}</button>
        <span title={project}>{project || t('Без проекта')}</span>
        {project && <button type="button" className="button" onClick={() => { setProject(''); setWatchFiles(false) }}>{t("Отвязать")}</button>}
      </div>
      {project && <><ObservationField label="Файл журнала проекта"><input value={file} onChange={(e) => setFile(e.target.value)} /></ObservationField>
        <label className="observation-check"><input type="checkbox" checked={watchFiles} onChange={(e) => setWatchFiles(e.target.checked)} /> {t("Проверять изменения файлов проекта")}</label></>}
      <label className="observation-check"><input type="checkbox" checked={visual} onChange={(e) => setVisual(e.target.checked)} />
        {t('Локальное распознавание окна при недоступном UIA')}</label>
    </fieldset>}
    <div className="observation-card__actions">
      {!active ? <button type="button" className="button observation-primary" disabled={!connected || !selected.length} onClick={() => void send('activity.start')}>{t("Начать наблюдение")}</button>
        : <><button type="button" className="button observation-primary" onClick={() => void send(status?.paused ? 'activity.resume' : 'activity.pause')}>
          {t(status?.paused ? 'Продолжить' : 'Пауза')}</button>
          <button type="button" className="button" onClick={() => void send('activity.stop')}>{t("Остановить")}</button></>}
      <button type="button" className="button button--danger" disabled={!connected || (active && !status?.paused)} onClick={() => {
        if (window.confirm(t('Удалить локальную историю? Записи в проекте останутся.'))) void send('activity.delete')
      }}>{t("Удалить локальную историю")}</button>
    </div>
    <div className="observation-journal">
      <h4>{t("Локальный журнал")}</h4>
      {status?.entries?.length ? <ul>{status.entries.map((entry, i) => <li key={i}>
        {new Date(entry.start).toLocaleString()} · {entry.app} · {entry.kind} · {t(evidence[entry.evidence] ?? entry.evidence)}
        {entry.count > 1 ? ' ×' + entry.count : ''}
      </li>)}</ul> : <p>{t("Записей пока нет")}</p>}
    </div>
  </section>
}

/** Reads the Core projection while the desktop is open. */
export function ActivityIndicator({ events, connected, open }: { events: readonly CoreEvent[]; connected: boolean; open: () => void }): React.JSX.Element | null {
  const t = useT()
  const api = useShellApi()
  const status = payload<Status>(events, 'local.activity')
  useActivityRefresh(api, connected)
  if (!status?.active) return null
  return <button className="topbar__panel-toggle" onClick={open}>
    {status.paused ? t('Наблюдение на паузе') : '● ' + t('Наблюдение')}
  </button>
}

function useActivityRefresh(api: EvoHimeApiV1 | null, connected: boolean): void {
  useEffect(() => {
    if (!api || !connected) return
    const refresh = () => { void api.invoke('observation.command', { operation: 'activity.status', settingsJson: '' }) }
    refresh()
    const timer = window.setInterval(refresh, 10000)
    return () => window.clearInterval(timer)
  }, [api, connected])
}
