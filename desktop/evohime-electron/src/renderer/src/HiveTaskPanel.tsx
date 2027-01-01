import { useMemo } from 'react'
import { translate, formatNumber, useAppLocale } from './i18n'
import type { AppLocale } from './appearance'
import './hive-task-panel.css'

type RunStatus = 'running' | 'successful' | 'partial' | 'budget_exhausted' | 'waiting_for_ci' | 'failed' | 'stopped' | 'completed_unverified' | 'unknown'
type ChildStatus = 'running' | 'queued' | 'accepted' | 'reported' | 'partial' | 'failed' | 'stopped' | 'blocked' | 'unknown'

export interface HiveTaskChild {
  readonly id: string
  readonly role: string | null
  readonly status: ChildStatus
  readonly receiptVerified: boolean
  readonly updatedAtMs: number | null
}
export interface HiveTaskRun {
  readonly id: string
  readonly status: RunStatus
  readonly startedAtMs: number | null
  readonly endedAtMs: number | null
  readonly children: readonly HiveTaskChild[]
  readonly childrenTruncated: boolean
}
export interface HiveTaskRuns {
  readonly projectId: string
  readonly observedAtMs: number
  readonly liveAvailable: boolean
  readonly truncated: boolean
  readonly runs: readonly HiveTaskRun[]
}

const RUN_STATUS: readonly RunStatus[] = ['running', 'successful', 'partial', 'budget_exhausted', 'waiting_for_ci', 'failed', 'stopped', 'completed_unverified', 'unknown']
const CHILD_STATUS: readonly ChildStatus[] = ['running', 'queued', 'accepted', 'reported', 'partial', 'failed', 'stopped', 'blocked', 'unknown']
const ROLE_LABELS: Readonly<Record<string, string>> = {
  researcher: 'Исследователь', planner: 'Планировщик', architect: 'Архитектор', reviewer: 'Ревьюер',
  implementer: 'Разработчик', tester: 'Тестировщик', releaser: 'Релиз-инженер', worker: 'Агент'
}
const RUN_LABELS: Record<RunStatus, string> = {
  running: 'В работе', successful: 'Успешно', partial: 'Частично', budget_exhausted: 'Исчерпан бюджет', waiting_for_ci: 'Ожидание CI',
  failed: 'С ошибкой', stopped: 'Остановлено', completed_unverified: 'Завершено без подтверждения результата', unknown: 'Статус неизвестен'
}
const CHILD_LABELS: Record<ChildStatus, string> = {
  running: 'В работе', queued: 'В очереди', accepted: 'Отчёт принят', reported: 'Отчёт получен',
  partial: 'Требуется доработка', failed: 'С ошибкой', stopped: 'Остановлено', blocked: 'Заблокировано', unknown: 'Статус неизвестен'
}
const object = (value: unknown): Record<string, unknown> | null =>
  value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : null
const id = (value: unknown): string | null =>
  typeof value === 'string' && value.trim() === value && value.length > 0 && value.length <= 256 ? value : null
const timestamp = (value: unknown): number | null =>
  typeof value === 'number' && Number.isSafeInteger(value) && value > 0 && value <= 8_640_000_000_000_000 ? value : null
const member = <T extends string>(choices: readonly T[], value: unknown): value is T =>
  typeof value === 'string' && choices.includes(value as T)

/** Core-owned scope only; malformed or duplicate identities fail closed. No fallback to agent count. */
export function readHiveTaskRuns(detail: unknown, projectId: string): HiveTaskRuns | null {
  const root = object(detail)
  if (!root || root['project_id'] !== projectId) return null
  const history = object(root['history'])
  if (!history || history['project_id'] !== projectId) return null
  const data = object(history['task_runs'])
  if (!data || data['project_id'] !== projectId || data['schema_version'] !== 1) return null
  const observedAtMs = timestamp(data['generated_at_ms'])
  if (observedAtMs === null || typeof data['live_available'] !== 'boolean' || typeof data['truncated'] !== 'boolean'
    || !Array.isArray(data['runs']) || data['runs'].length > 8) return null
  const runs: HiveTaskRun[] = []
  const allIds = new Set<string>()
  for (const raw of data['runs']) {
    const row = object(raw)
    const runId = id(row?.['id'])
    if (!row || !runId || allIds.has(runId) || !member(RUN_STATUS, row['status'])
      || typeof row['children_truncated'] !== 'boolean' || row['plan_complete'] !== false
      || !Array.isArray(row['children']) || row['children'].length > 64) return null
    allIds.add(runId)
    const children: HiveTaskChild[] = []
    for (const rawChild of row['children']) {
      const child = object(rawChild)
      const childId = id(child?.['id'])
      if (!child || !childId || allIds.has(childId) || !member(CHILD_STATUS, child['status'])
        || (child['receipt_verified'] !== undefined && typeof child['receipt_verified'] !== 'boolean')
        || (child['receipt_verified'] !== true && child['status'] !== 'unknown')) return null
      allIds.add(childId)
      const role = typeof child['role'] === 'string' && Object.prototype.hasOwnProperty.call(ROLE_LABELS, child['role']) ? child['role'] : null
      children.push({ id: childId, role, status: child['status'],
        receiptVerified: child['receipt_verified'] === true, updatedAtMs: timestamp(child['updated_at_ms']) })
    }
    const startedAtMs = timestamp(row['started_at_ms'])
    const endedAtMs = timestamp(row['ended_at_ms'])
    if (startedAtMs !== null && endedAtMs !== null && endedAtMs < startedAtMs) return null
    runs.push({ id: runId, status: row['status'], startedAtMs, endedAtMs, children, childrenTruncated: row['children_truncated'] })
  }
  return { projectId, observedAtMs, liveAvailable: data['live_available'], truncated: data['truncated'], runs }
}

export function selectHiveTaskRun(data: HiveTaskRuns | null, selectedId: string | null): HiveTaskRun | null {
  if (!data) return null
  if (selectedId !== null) return data.runs.find((run) => run.id === selectedId) ?? null
  return data.runs.find((run) => run.status === 'running') ?? data.runs[0] ?? null
}

const isStale = (data: HiveTaskRuns | null, connected: boolean): boolean =>
  !connected || !data?.liveAvailable || Date.now() - data.observedAtMs > 90_000
const statusLabel = (run: HiveTaskRun, waiting: boolean, stale: boolean): string =>
  translate(stale && run.status === 'running' ? 'Статус неизвестен' : waiting && run.status === 'running' ? 'Требуется подтверждение' : RUN_LABELS[run.status])
function runTitleFallback(run: HiveTaskRun, waiting: boolean, stale: boolean): string {
  if (run.status === 'successful') return translate('Задача завершена')
  if (run.status !== 'running' || waiting || stale) return statusLabel(run, waiting, stale)
  return translate(run.children.length === 0 ? 'Цель формируется' : 'Задача выполняется')
}
function emptyLabel(data: HiveTaskRuns | null, connected: boolean, selectedId: string | null): string {
  if (selectedId !== null) return translate('Выбранный запуск недоступен')
  if (isStale(data, connected)) return translate('Данные задачи недоступны')
  return translate('Нет активной задачи')
}
/** Compact date/time in the selected application locale, not the OS locale. */
export function formatHiveTimestamp(value: number | null, locale: AppLocale): string {
  if (value === null) return '—'
  return new Intl.DateTimeFormat(locale === 'en' ? 'en-US' : 'ru-RU', {
    month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: locale === 'en'
  }).format(value)
}
function durationLabel(run: HiveTaskRun, data: HiveTaskRuns, stale: boolean): string | null {
  if (run.startedAtMs === null) return null
  const end = run.endedAtMs ?? (run.status === 'running' && !stale ? data.observedAtMs : null)
  if (end === null || end < run.startedAtMs) return null
  const totalSeconds = Math.floor((end - run.startedAtMs) / 1000)
  return `${formatNumber(Math.floor(totalSeconds / 60))} ${translate('мин')} ${totalSeconds % 60} ${translate('с')}`
}

interface TaskViewProps {
  readonly data: HiveTaskRuns | null
  readonly run: HiveTaskRun | null
  readonly selectedId: string | null
  readonly title: string | null
  readonly connected: boolean
  readonly waiting: boolean
}

export function HiveCurrentGoal({ data, run, selectedId, title, connected, waiting, onOpenTask }: TaskViewProps & {
  readonly onOpenTask?: () => void
}) {
  const stale = isStale(data, connected)
  const duration = data && run ? durationLabel(run, data, stale) : null
  const accepted = run?.children.filter((child) => child.receiptVerified && child.status === 'accepted').length ?? 0
  // This map header is a stable summary of the actual current run, independent
  // of which right-hand pane or historical run is selected.
  return <section className="hive-current-goal" aria-label={translate('Текущая цель')}>
    <div className="hive-current-goal__main">
      <span className="hive-task-kicker">{translate(run && run.status !== 'running' ? 'Последняя задача' : 'Текущая цель')}</span>
      <strong title={title ?? undefined}>{run ? title ?? runTitleFallback(run, waiting, stale) : emptyLabel(data, connected, selectedId)}</strong>
      {run?.status === 'running' && <span className="hive-current-goal__scope">{translate('Полный план не подтверждён')}</span>}
    </div>
    {run && <div className="hive-current-goal__status">
      <span className="hive-task-badge" data-status={stale && run.status === 'running' ? 'unknown' : waiting && run.status === 'running' ? 'blocked' : run.status}>{statusLabel(run, waiting, stale)}</span>
      {duration !== null && <span>{duration}</span>}
      {accepted > 0 && <span>{translate('Принято отчётов')}: {formatNumber(accepted)}</span>}
      {stale && <span>{translate('Последний сохранённый снимок')}</span>}
    </div>}
    {onOpenTask && <button type="button" className="hive-current-goal__open-task hive-link-button"
      aria-controls="hive-work-panel" onClick={onOpenTask}>{translate('Открыть задачу')}</button>}
  </section>
}

interface TaskPanelProps extends TaskViewProps {
  readonly onSelect: (id: string | null) => void
  readonly onJournal: (run: HiveTaskRun) => void
  readonly nameForChild: (id: string) => string | null
  readonly onHoverChild?: (id: string | null) => void
  readonly onSelectChild?: (id: string) => void
  readonly colorClassForChild?: (id: string, name: string) => string
}
export function HiveTaskPanel({
  data,
  run,
  selectedId,
  title,
  connected,
  waiting,
  onSelect,
  onJournal,
  nameForChild,
  onHoverChild,
  onSelectChild,
  colorClassForChild
}: TaskPanelProps) {
  const stale = isStale(data, connected)
  const locale = useAppLocale()
  const counts = useMemo(() => ({
    accepted: run?.children.filter((child) => child.receiptVerified && child.status === 'accepted').length ?? 0,
    working: !stale && run?.status === 'running' ? run.children.filter((child) => child.receiptVerified && child.status === 'running').length : 0
  }), [run, stale])
  return <div className="hive-task-panel">
    <header className="hive-task-panel__heading">
      <span className="hive-task-kicker">{translate('Задача')}</span>
      <h3>{run ? title ?? runTitleFallback(run, waiting, stale) : emptyLabel(data, connected, selectedId)}</h3>
      {run && <span className="hive-task-badge" data-status={stale && run.status === 'running' ? 'unknown' : waiting && run.status === 'running' ? 'blocked' : run.status}>{statusLabel(run, waiting, stale)}</span>}
    </header>
    {data && (data.runs.length > 1 || selectedId !== null) && <label className="hive-task-panel__select">
      <span>{translate('Выбрать запуск')}</span>
      <select value={selectedId ?? ''} onChange={(event) => onSelect(event.target.value || null)}>
        <option value="">{translate('Текущий или последний запуск')}</option>
        {selectedId !== null && !data.runs.some((entry) => entry.id === selectedId) && <option value={selectedId}>{translate('Выбранный запуск недоступен')}</option>}
        {data.runs.map((entry) => <option key={entry.id} value={entry.id}>{translate(RUN_LABELS[entry.status])} · {formatHiveTimestamp(entry.startedAtMs ?? entry.endedAtMs, locale)}</option>)}
      </select>
    </label>}
    {run && <>
      <div className="hive-task-panel__facts">
        <div><strong>{formatNumber(counts.accepted)}</strong><span>{translate('Принято отчётов')}</span></div>
        <div><strong>{stale ? '—' : formatNumber(counts.working)}</strong><span>{translate('Назначения в работе')}</span></div>
      </div>
      <div className="hive-task-panel__section">
        <h4>{translate('План задачи')}</h4>
        <p>{translate('Утверждённый состав этапов недоступен. Ниже записи о назначениях, не процент выполнения.')}</p>
      </div>
      <section className="hive-task-panel__section" aria-label={translate('Назначения агентов')}>
        <h4>{translate('Назначения агентов')}</h4>
        {run.children.length === 0 ? <p>{translate('Нет записей о назначениях в доступной истории.')}</p> :
          <ol className="hive-task-checklist">
            {run.children.map((child) => {
              const childStatus = stale && child.status === 'running' ? 'unknown' : child.status
              const name = (child.receiptVerified ? nameForChild(child.id) : null) ?? translate((child.receiptVerified && child.role !== null && ROLE_LABELS[child.role]) || 'Агент')
              const roleDotClass = colorClassForChild ? colorClassForChild(child.id, name) : ''
              const interactive = Boolean(onHoverChild || (onSelectChild && child.receiptVerified))
              return <li key={child.id} data-status={childStatus} data-interactive={interactive ? 'true' : undefined}
                onMouseEnter={onHoverChild ? () => onHoverChild(child.id) : undefined}
                onMouseLeave={onHoverChild ? () => onHoverChild(null) : undefined}
                onClick={onSelectChild && child.receiptVerified ? () => onSelectChild(child.id) : undefined}>
                <span className="hive-task-checklist__mark" aria-hidden="true">{childStatus === 'accepted' ? '✓' : childStatus === 'failed' ? '!' : childStatus === 'reported' ? '↗' : '·'}</span>
                <div>
                  <span className="hive-task-checklist__title-row">
                    <span className={`hive-task-checklist__role-dot${roleDotClass ? ` ${roleDotClass}` : ''}`} aria-hidden="true" />
                    <strong title={name}>{name}</strong>
                  </span>
                  <span>{translate(child.receiptVerified ? CHILD_LABELS[childStatus] : 'Запись не подтверждена')}</span>
                </div>
                <time>{formatHiveTimestamp(child.updatedAtMs, locale)}</time>
              </li>
            })}
          </ol>}
        {run.children.some((child) => !child.receiptVerified) && <p>{translate('Для старых записей подтверждение может отсутствовать.')}</p>}
        {run.childrenTruncated && <p>{translate('Показана только доступная часть истории.')}</p>}
      </section>
      <div className="hive-task-panel__foot">
        <span>{translate('Последний сохранённый снимок')}: {formatHiveTimestamp(data?.observedAtMs ?? null, locale)}</span>
        <button type="button" className="hive-link-button" onClick={() => onJournal(run)}>{translate('Показать журнал запуска')}</button>
      </div>
    </>}
    {data?.truncated && <p className="hive-task-panel__note">{translate('Показана только доступная часть истории.')}</p>}
  </div>
}
