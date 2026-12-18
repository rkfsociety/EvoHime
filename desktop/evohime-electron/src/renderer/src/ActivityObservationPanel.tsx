import { useEffect, useState } from 'react'
import type { CoreEvent, EvoHimeApiV1 } from '@shared/api'
import { useShellApi } from './shell-api'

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
  return <section className="scheduled-history" aria-label="Наблюдение за работой">
    <h3>Наблюдение за работой</h3>
    <p>Ева читает события выбранных окон и файлов. Управление вводом отключено.</p>
    <p role="status">{error || (status && (statuses[status.status] ?? status.status)) || 'Остановлено'}</p>
    {!active && <fieldset disabled={!connected}>
      <label>Охват <select value={scope} onChange={(e) => {
        setScope(e.target.value as typeof scope); setSelected([])
      }}><option value="one">Одно окно</option><option value="multiple">Несколько окон</option>
        <option value="switches">Переключения между выбранными приложениями</option></select></label>
      <p><button className="button" onClick={() => void send('activity.list')}>Показать окна</button></p>
      {list?.windows?.map((w) => <div key={w.target.hwnd}>
        <label><input type="checkbox" disabled={w.excluded} checked={selected.includes(w.target.hwnd)} onChange={() => toggle(w.target.hwnd, false)} />
          {w.app} · {w.title || w.target.hwnd}</label>
        <label><input type="checkbox" checked={excluded.includes(w.target.hwnd)} onChange={() => toggle(w.target.hwnd, true)} /> Исключить</label>
        {selected.includes(w.target.hwnd) && <select aria-label={'Профиль ' + w.app} value={profiles[w.target.hwnd] ?? 'general'}
          onChange={(e) => setProfiles({ ...profiles, [w.target.hwnd]: e.target.value as Profile })}>
          <option value="general">Общий</option><option value="browser">Браузер</option>
          <option value="cad">САПР</option><option value="game">Игра</option>
        </select>}
      </div>)}
      <p><label>Исключённые приложения через запятую <input value={excludedApps} onChange={(e) => setExcludedApps(e.target.value)} /></label></p>
      <p><button className="button" onClick={() => void chooseProject()}>Привязать проект</button> {project || 'Без проекта'}
        {project && <button className="button" onClick={() => { setProject(''); setWatchFiles(false) }}>Отвязать</button>}</p>
      {project && <><label>Файл журнала проекта <input value={file} onChange={(e) => setFile(e.target.value)} /></label>
        <p><label><input type="checkbox" checked={watchFiles} onChange={(e) => setWatchFiles(e.target.checked)} /> Проверять изменения файлов проекта</label></p></>}
      <p><label><input type="checkbox" checked={visual} onChange={(e) => setVisual(e.target.checked)} />
        Локальное распознавание окна при недоступном UIA</label></p>
      <button className="button" disabled={!selected.length} onClick={() => void send('activity.start')}>Начать наблюдение</button>
    </fieldset>}
    {active && <><button className="button" onClick={() => void send(status?.paused ? 'activity.resume' : 'activity.pause')}>
      {status?.paused ? 'Продолжить' : 'Пауза'}</button>
      <button className="button" onClick={() => void send('activity.stop')}>Остановить</button></>}
    <button className="button" disabled={!connected || (active && !status?.paused)} onClick={() => {
      if (window.confirm('Удалить локальную историю? Записи в проекте останутся.')) void send('activity.delete')
    }}>Удалить локальную историю</button>
    <h4>Локальный журнал</h4>
    <ul>{status?.entries?.map((entry, i) => <li key={i}>
      {new Date(entry.start).toLocaleString()} · {entry.app} · {entry.kind} · {evidence[entry.evidence] ?? entry.evidence}
      {entry.count > 1 ? ' ×' + entry.count : ''}
    </li>)}</ul>
  </section>
}

/** Reads the Core projection while the desktop is open. */
export function ActivityIndicator({ events, connected, open }: { events: readonly CoreEvent[]; connected: boolean; open: () => void }): React.JSX.Element | null {
  const api = useShellApi()
  const status = payload<Status>(events, 'local.activity')
  useActivityRefresh(api, connected)
  if (!status?.active) return null
  return <button className="topbar__panel-toggle" onClick={open}>
    {status.paused ? 'Наблюдение на паузе' : '● Наблюдение'}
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
