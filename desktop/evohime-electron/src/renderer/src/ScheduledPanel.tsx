import { translate } from './i18n'
import { useCallback, useEffect, useMemo, useState } from 'react'

import type { ConnectionState, CoreEvent } from '@shared/api'

import { useShellApi } from './shell-api'
import { LocalObservationPanel } from './LocalObservationPanel'
import { ActivityObservationPanel } from './ActivityObservationPanel'

interface ScheduledPanelProps {
  readonly connection: ConnectionState
  readonly events: readonly CoreEvent[]
  readonly workspace: string | null
}

interface ScheduleProjection {
  readonly schedule_id: string
  readonly definition_id: string
  readonly revision: number
  readonly hour: number
  readonly minute: number
  readonly timezone_minutes: number
  readonly enabled: boolean
  readonly last_slot?: string | null
  readonly workspace_path?: string | null
  readonly chat_mode?: 'new_per_run' | 'shared'
}

interface ScheduleListProjection {
  readonly schedules?: readonly ScheduleProjection[]
  readonly error_code?: string
}

interface RunProjection { readonly run_id: string; readonly definition_id: string; readonly revision: number; readonly state: string }
interface RunListProjection { readonly runs?: readonly RunProjection[] }
interface RunEventProjection { readonly run_sequence: number; readonly event_type: string }
interface EventListProjection { readonly events?: readonly RunEventProjection[] }

const CONNECTED_STATES: readonly ConnectionState[] = ['connected', 'replaying', 'resyncing']

export function ScheduledPanel({ connection, events, workspace }: ScheduledPanelProps): React.JSX.Element {
  const api = useShellApi()
  const [message, setMessage] = useState<string | null>(null)
  const [requested, setRequested] = useState(false)
  const [selectedRun, setSelectedRun] = useState<RunProjection | null>(null)
  const connected = CONNECTED_STATES.includes(connection)
  const ownerScope = workspace ?? 'user'

  const scheduleEvent = useMemo(
    () => events.find((event) => event.eventType === 'automation.schedules'),
    [events]
  )
  const projection = useMemo(() => parseProjection(scheduleEvent), [scheduleEvent])
  const schedules = projection?.schedules ?? []
  const runs = useMemo(() => parsePayload<RunListProjection>(events, 'automation.runs')?.runs ?? [], [events])
  const runEvents = useMemo(() => parsePayload<EventListProjection>(events, 'automation.events')?.events ?? [], [events])

  const refresh = useCallback(() => {
    if (!api || !connected) return
    setRequested(true)
    void api.invoke('automation.listSchedules', { ownerScope, limit: 64 }).then((outcome) => {
      if (!outcome.ok) setMessage(outcome.message)
    })
  }, [api, connected, ownerScope])

  useEffect(() => {
    refresh()
  }, [refresh])

  const setEnabled = useCallback(async (schedule: ScheduleProjection) => {
    if (!api || !connected) return
    const outcome = await api.invoke('automation.setScheduleEnabled', {
      scheduleId: schedule.schedule_id,
      enabled: !schedule.enabled
    })
    setMessage(outcome.ok ? (schedule.enabled ? 'Расписание приостановлено.' : 'Расписание включено.') : outcome.message)
    if (outcome.ok) refresh()
  }, [api, connected, refresh])

  const deleteSchedule = useCallback(async (schedule: ScheduleProjection) => {
    if (!api || !connected) return
    const outcome = await api.invoke('automation.deleteSchedule', { scheduleId: schedule.schedule_id })
    setMessage(outcome.ok ? 'Расписание удалено.' : outcome.message)
    if (outcome.ok) refresh()
  }, [api, connected, refresh])

  const triggerNow = useCallback(async (schedule: ScheduleProjection) => {
    if (!api || !connected) return
    const outcome = await api.invoke('automation.trigger', {
      definitionId: schedule.definition_id,
      revision: schedule.revision,
      ownerScope,
      triggerKey: `schedule:${schedule.schedule_id}`,
      inputJson: '{}',
      correlationId: schedule.schedule_id,
      idempotencyKey: `manual:${schedule.schedule_id}:${Date.now()}`
    })
    setMessage(outcome.ok ? 'Запуск поставлен в очередь.' : outcome.message)
    if (outcome.ok) void api.invoke('automation.listRuns', { ownerScope, definitionId: schedule.definition_id, limit: 32 })
  }, [api, connected, ownerScope])

  const showRuns = useCallback(async (schedule: ScheduleProjection) => {
    if (!api || !connected) return
    setSelectedRun(null)
    await api.invoke('automation.listRuns', { ownerScope, definitionId: schedule.definition_id, limit: 32 })
  }, [api, connected, ownerScope])

  const showEvents = useCallback(async (run: RunProjection) => {
    setSelectedRun(run)
    if (api && connected) await api.invoke('automation.listEvents', { runId: run.run_id, afterSequence: -1, limit: 128 })
  }, [api, connected])

  return (
    <section className="panel scheduled-panel" aria-label={translate("Запланированные задачи")}>
      <header className="scheduled-panel__header">
        <div>
          <p className="panel__eyebrow">Pulse / Automation</p>
          <h2>{translate("Запланировано")}</h2>
          <p>{translate("Сохранённые расписания запускаются Core с контролем состояния и повторов.")}</p>
        </div>
        <div className="scheduled-panel__header-actions">
          <span className={`status-pill status-pill--${connection}`}>{translate(connection)}</span>
          <button type="button" className="button" onClick={refresh} disabled={!connected}>
            {translate("Обновить")}</button>
        </div>
      </header>

      <div className="scheduled-panel__scope">
        <span className="scheduled-panel__scope-dot" aria-hidden="true" />
        <span>{translate("Область расписаний")}</span>
        <code title={ownerScope}>{translate(workspace ? basename(workspace) : translate("пользовательская"))}</code>
      </div>

      {!connected ? <p className="empty-state">{translate("Нет подключения к Core — расписания будут доступны после подключения.")}</p> : null}
      {connected && projection?.error_code ? <p role="alert" className="shell__reason">Core: {translate(projection.error_code)}</p> : null}
      {connected && requested && schedules.length === 0 && !projection?.error_code ? (
        <div className="scheduled-panel__empty">
          <span className="scheduled-panel__empty-icon" aria-hidden="true">◷</span>
          <h3>{translate("Расписаний пока нет")}</h3>
          <p>{translate("Создай расписание из составной задачи — здесь появится его состояние.")}</p>
        </div>
      ) : null}

      {schedules.length > 0 ? (
        <div className="scheduled-list">
          {schedules.map((schedule) => {
            const terminal = latestTerminal(events, schedule)
            return <article className={`scheduled-card${schedule.enabled ? '' : ' scheduled-card--muted'}`} key={schedule.schedule_id}>
              <div className="scheduled-card__icon" aria-hidden="true">◷</div>
              <div className="scheduled-card__body">
                <div className="scheduled-card__title-row">
                  <h3>{translate(schedule.definition_id)}</h3>
                  <span className={`scheduled-card__state${schedule.enabled ? ' scheduled-card__state--active' : ''}`}>
                    {translate(schedule.enabled ? translate("активно") : translate("приостановлено"))}
                  </span>
                </div>
                <p>{translate(formatTime(schedule.hour, schedule.minute))} · {translate(formatTimezone(schedule.timezone_minutes))} {translate("· ревизия")} {translate(schedule.revision)}</p>
                <small>{translate(schedule.chat_mode === 'shared' ? 'Один чат на расписание' : 'Отдельный чат на каждый запуск')}</small>
                <small>{translate(schedule.last_slot ? `Последний слот: ${schedule.last_slot}` : translate("Ещё не запускалось"))}</small>
                {terminal ? (
                  <small role="status">{translate("Последний исход:")} {translate(terminal.outcome === "succeeded" ? "Выполнено" : terminal.outcome === "cancelled" ? "Отменено" : terminal.outcome === "blocked" ? "Заблокировано" : "Не выполнено")}{terminal.error_code ? ` · ${terminal.error_code}` : ''}</small>
                ) : null}
              </div>
              <div className="scheduled-card__actions">
                <button type="button" className="button" onClick={() => void setEnabled(schedule)}>
                  {translate(schedule.enabled ? translate("Пауза") : translate("Включить"))}
                </button>
                <button type="button" className="button" onClick={() => void triggerNow(schedule)} disabled={!connected}>{translate("Запустить сейчас")}</button>
                <button type="button" className="button" onClick={() => void showRuns(schedule)} disabled={!connected}>{translate("История")}</button>
                <button type="button" className="button button--danger" onClick={() => void deleteSchedule(schedule)} disabled={!connected}>{translate("Удалить")}</button>
              </div>
            </article>
          })}
        </div>
      ) : null}

      {runs.length > 0 ? (
        <section className="scheduled-history" aria-label={translate("История запусков")}>
          <h3>{translate("История запусков")}</h3>
          <ul>
            {runs.map((run) => <li key={run.run_id}><button type="button" className="button button--quiet" onClick={() => void showEvents(run)}>{run.run_id} · {translate(run.state)}</button></li>)}
          </ul>
          {selectedRun ? <div className="scheduled-history__events"><strong>{selectedRun.run_id}</strong>{runEvents.map((event) => <div key={event.run_sequence}>#{event.run_sequence} · {translate(event.event_type)}</div>)}</div> : null}
        </section>
      ) : null}

      {message ? <p className="scheduled-panel__message" role="status">{translate(message)}</p> : null}

      <div className="observation-section">
        <div className="observation-section__heading"><h2>{translate("Наблюдение")}</h2><p>{translate("Настрой источники и управляй сеансами наблюдения.")}</p></div>
        <div className="observation-grid">
          <ActivityObservationPanel connected={connected} events={events} />
          <LocalObservationPanel connected={connected} events={events} />
        </div>
      </div>
    </section>
  )
}

function parseProjection(event: CoreEvent | undefined): ScheduleListProjection | null {
  if (!event) return null
  try {
    return JSON.parse(event.payload) as ScheduleListProjection
  } catch {
    return null
  }
}

function parsePayload<T>(events: readonly CoreEvent[], eventType: string): T | null {
  const event = events.find((item) => item.eventType === eventType)
  if (!event) return null
  try { return JSON.parse(event.payload) as T } catch { return null }
}

function formatTime(hour: number, minute: number): string {
  return `${String(hour).padStart(2, '0')}:${String(minute).padStart(2, '0')}`
}

function formatTimezone(minutes: number): string {
  const sign = minutes >= 0 ? '+' : '-'
  const absolute = Math.abs(minutes)
  const hours = Math.floor(absolute / 60)
  const rest = absolute % 60
  return `UTC${sign}${String(hours).padStart(2, '0')}:${String(rest).padStart(2, '0')}`
}

function latestTerminal(events: readonly CoreEvent[], schedule: ScheduleProjection): { outcome: string; error_code?: string } | null {
  for (const event of [...events].reverse()) {
    if (event.eventType !== 'automation.run_finished') continue
    try {
      const payload = JSON.parse(event.payload) as Record<string, unknown>
      if (payload['schedule_id'] !== schedule.schedule_id) continue
      if (typeof schedule.workspace_path === 'string') {
        const eventWorkspace = payload['workspace_path']
        if (typeof eventWorkspace !== 'string' || eventWorkspace.toLowerCase() !== schedule.workspace_path.toLowerCase()) continue
      }
      const outcome = payload['outcome']
      if (outcome !== 'succeeded' && outcome !== 'failed' && outcome !== 'cancelled' && outcome !== 'blocked') continue
      return { outcome, ...(typeof payload['error_code'] === 'string' ? { error_code: payload['error_code'] } : {}) }
    } catch {
      continue
    }
  }
  return null
}

function basename(path: string): string {
  const parts = path.split(/[\\/]/).filter((part) => part.length > 0)
  return parts.at(-1) ?? path
}
