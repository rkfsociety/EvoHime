import { useCallback, useEffect, useState } from 'react'
import type { CoreEvent } from '@shared/api'
import { useShellApi } from './shell-api'
import { ObservationField, ObservationHeading } from './ObservationCard'
import { useT } from './i18n'

interface ObservationStatus {
  active: boolean
  paused: boolean
  status: string
  last_success: number | null
}

const reasons: Record<string, string> = {
  watching: 'Наблюдение включено', stopped: 'Остановлено', paused: 'На паузе',
  updated: 'Данные обновлены', invalid_settings: 'Проверь параметры источника и назначения',
  unreadable_or_other_character: 'Кадр не распознан или данные неоднозначны',
  window_unavailable: 'Окно процесса не найдено', window_minimized: 'Окно свёрнуто',
  capture_unavailable: 'Захват окна недоступен', stale_frame: 'Кадр не меняется. Наблюдение остановлено',
  recognition_unavailable: 'Локальное распознавание недоступно',
  recognition_timeout: 'Распознавание превысило время ожидания',
  ocr_language_unavailable: 'В Windows отсутствует подходящий язык распознавания',
  panel_unavailable: 'Файлы проекта недоступны', panel_changed: 'Файлы проекта изменились во время записи',
  panel_write_failed: 'Не удалось сохранить данные', identity_not_unique: 'Объект не найден однозначно',
  state_persistence_failed: 'Не удалось сохранить состояние наблюдения',
  directory_unavailable: 'Папка источника недоступна'
}

/** Controls local observation. Core owns the sources, results and lifecycle. */
export function LocalObservationPanel({ connected, events }: {
  connected: boolean
  events: readonly CoreEvent[]
}): React.JSX.Element {
  const t = useT()
  const api = useShellApi()
  const [directory, setDirectory] = useState('')
  const [root, setRoot] = useState('')
  const [process, setProcess] = useState('')
  const [mode, setMode] = useState<'folder' | 'window'>('folder')
  const [profile, setProfile] = useState<'journal' | 'markdown'>('journal')
  const [target, setTarget] = useState('{"file":"observations.md"}')
  const [error, setError] = useState('')
  const event = events.find((item) => item.eventType === 'local.observation')
  let status: ObservationStatus | null = null
  try { status = event ? JSON.parse(event.payload) as ObservationStatus : null } catch { /* malformed event */ }
  const request = useCallback(async (operation: 'start' | 'pause' | 'resume' | 'stop' | 'status') => {
    if (!api || !connected) return
    let settingsJson = ''
    if (operation === 'start') {
      try {
        const destination = JSON.parse(target) as Record<string, unknown>
        settingsJson = JSON.stringify({ profile, mode, directory, process, target: { ...destination, root } })
      } catch { setError('Проверь JSON назначения'); return }
    }
    const result = await api.invoke('observation.command', { operation, settingsJson })
    setError(result.ok ? '' : result.message)
  }, [api, connected, target, profile, mode, directory, process, root])
  useEffect(() => {
    if (!api || !connected) return
    const refresh = () => { void api.invoke('observation.command', { operation: 'status', settingsJson: '' }) }
    refresh()
    const timer = window.setInterval(refresh, 10000)
    return () => window.clearInterval(timer)
  }, [api, connected])
  const choose = async (destination: boolean) => {
    if (!api) return
    const result = await api.invoke('shell.pickFolder', {})
    if (!result.ok) { setError(result.message); return }
    if (!result.value.cancelled) {
      if (destination) setRoot(result.value.path)
      else setDirectory(result.value.path)
    }
  }
  return (
    <section className="observation-card" aria-label={t("Локальное наблюдение")}>
      <ObservationHeading title="Локальное наблюдение" description="Распознавание и запись выполняются на компьютере."
        status={(status && (reasons[status.status] ?? status.status)) || 'Остановлено'} active={!!status?.active && !status.paused} icon="local" />
      {error && <p className="observation-card__error" role="alert">{error}</p>}
      <div className="observation-form">
        <ObservationField label="Источник">
          <select value={mode} onChange={(e) => setMode(e.target.value as 'folder' | 'window')} disabled={status?.active}>
            <option value="folder">{t("Папка снимков")}</option><option value="window">{t("Окно процесса")}</option>
          </select>
        </ObservationField>
        {mode === 'folder'
          ? <div className="observation-form__row observation-path"><button type="button" className="button" disabled={!connected || status?.active} onClick={() => void choose(false)}>{t("Выбрать папку")}</button>
            <span title={directory}>{directory || t('Папка не выбрана')}</span></div>
          : <ObservationField label="Имя процесса"><input value={process} onChange={(e) => setProcess(e.target.value)} disabled={status?.active} /></ObservationField>}
        <div className="observation-form__row observation-path"><button type="button" className="button" disabled={!connected || status?.active} onClick={() => void choose(true)}>{t("Выбрать проект")}</button>
          <span title={root}>{root || t('Проект не выбран')}</span></div>
        <ObservationField label="Формат">
          <select value={profile} disabled={status?.active} onChange={(e) => {
            const next = e.target.value as 'journal' | 'markdown'
            setProfile(next)
            setTarget(next === 'journal' ? '{"file":"observations.md"}' : JSON.stringify({
              identity: '', current: 'account/characters.md', history: 'progress.md',
              identity_column: 'Имя', primary_column: 'Уровень', primary_labels: 'Уровень|Ур.|Level|Lv.',
              value_labels: 'Опыт|Exp', unit: '%',
              secondary: { file: 'account/equipment.md', identity_column: 'Персонаж', primary_column: 'Ур.' }
            }, null, 2))
          }}><option value="journal">{t("Журнал текста")}</option><option value="markdown">{t("Таблицы Markdown")}</option></select>
        </ObservationField>
        <details className="observation-advanced">
          <summary>{t("Параметры назначения")}</summary>
          <ObservationField label="JSON назначения"><textarea value={target} onChange={(e) => setTarget(e.target.value)} disabled={status?.active} /></ObservationField>
        </details>
      </div>
      <div className="observation-card__actions">
        <button type="button" className="button observation-primary" disabled={!connected || !!status?.active || !root || (mode === 'folder' ? !directory : !process)} onClick={() => void request('start')}>{t("Начать")}</button>
        {status?.active && <button type="button" className="button" onClick={() => void request(status.paused ? 'resume' : 'pause')}>{t(status.paused ? 'Продолжить' : 'Пауза')}</button>}
        <button type="button" className="button" disabled={!connected || !status?.active} onClick={() => void request('stop')}>{t("Остановить")}</button>
      </div>
      <small className="observation-card__updated">{t('Последнее обновление')} {status?.last_success ? new Date(status.last_success).toLocaleString() : '—'}</small>
    </section>
  )
}
