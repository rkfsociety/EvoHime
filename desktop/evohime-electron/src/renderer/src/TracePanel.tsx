import { UiIcon } from './UiIcon'
import { formatNumber, translate, useAppLocale } from './i18n'
import { useEffect, useRef, useState } from 'react'
import { buildTaskIssueDraft, TASK_ISSUE_REPOSITORY, type TaskIssueDraft, type TaskIssueInput } from '@shared/task-issue-report'

import type { ConversationEventProjection, CoreEvent, ShellDiagnostic, ShellState } from '@shared/api'
import type { UpdateStatus } from '@shared/update'

import { useShellApi } from './shell-api'
import { filterEventsForChat } from './trace-filter'
import { useContextTelemetry, type ContextTelemetry } from './context-telemetry'
import {
  CONTEXT_CATEGORY_ORDER,
  categoryLabelKey,
  formatCachePercent,
  formatCompactTokens,
  type ContextAnalytics,
  type ContextCategory,
  type ContextSnapshot
} from './context-analytics'

export { filterEventsForChat } from './trace-filter'

export interface TraceDiagnostics {
  readonly errorCode: string
  readonly source: string
  readonly operation: string
  readonly pathForm?: string
  readonly pathScope?: string
  readonly pathBoundaryReason?: string
}

interface Props {
  readonly chatId: string | null
  /** Reloads the persisted task ids after a prompt or task changes the chat. */
  readonly chatRevision?: number
  readonly selectedModel?: string | null
  readonly telemetry?: ContextTelemetry
  readonly events: readonly CoreEvent[]
  readonly shellDiagnostics?: readonly ShellDiagnostic[]
  readonly state: ShellState | null
  readonly update?: UpdateStatus | null
  readonly workspace: string | null
  readonly onClose: () => void
  readonly reportRequest?: { readonly taskId: string; readonly nonce: number } | null
}

export function TracePanel({ chatId, chatRevision = 0, selectedModel, telemetry, events, shellDiagnostics = [], state, update = null, workspace, onClose, reportRequest = null }: Props): React.JSX.Element {
  const api = useShellApi()
  const locale = useAppLocale()
  const [saveStatus, setSaveStatus] = useState<string | null>(null)
  const [rawOpen, setRawOpen] = useState(false)
  const [issuePreview, setIssuePreview] = useState<{ input: TaskIssueInput; draft: TaskIssueDraft } | null>(null)
  const [issueSending, setIssueSending] = useState(false)
  const issueScopeRef = useRef(chatId)
  issueScopeRef.current = chatId
  const [issueUrl, setIssueUrl] = useState<string | null>(null)
  const handledReportRequest = useRef<number | null>(null)
  const [expandedCategory, setExpandedCategory] = useState<string | null>(null)
  const fallbackTelemetry = useContextTelemetry({chatId, chatRevision, selectedModel, events, enabled: telemetry === undefined})
  const { scopedChat, conversationEvents, analytics } = telemetry ?? fallbackTelemetry
  const traceEvents = filterEventsForChat(events, scopedChat)

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [onClose])

  const snapshot = analytics.latest

  const save = async () => {
    if (!api || !chatId || !scopedChat) return
    setSaveStatus('Сохраняю…')
    const outcome = await api.invoke('trace.export', { content: formatTrace(state, workspace, traceEvents, update, shellDiagnostics, conversationEvents) })
    if (!outcome.ok) {
      setSaveStatus(outcome.message)
      return
    }
    setSaveStatus(outcome.value.cancelled ? null : 'Трейс сохранён в Markdown-файл.')
  }

  const saveJsonl = async () => {
    if (!api || !chatId || !scopedChat) return
    const outcome = await api.invoke('trace.export', {
      kind: 'jsonl',
      content: formatTraceJsonl(chatId, traceEvents, conversationEvents)
    })
    setSaveStatus(outcome.ok ? outcome.value.cancelled ? null : 'Трейс сохранён в JSONL-файл.' : outcome.message)
  }

  const taskStates = collectTraceTaskStates(traceEvents, conversationEvents)
  const canReport = [...taskStates.values()].some(value => value === 'failed' || value === 'partial' || value === 'budget_exhausted')

  function makeIssuePreview(taskId?: string): { input: TaskIssueInput; draft: TaskIssueDraft } | null {
    if (!chatId || !scopedChat) return null
    const input: TaskIssueInput = {
      content: formatTraceJsonl(chatId, traceEvents, conversationEvents),
      ...(update?.installedModules?.core ? { coreVersion: update.installedModules.core } : {}),
      ...(update?.installedModules?.['ui-bundle'] ? { uiVersion: update.installedModules['ui-bundle'] } : {}),
      ...(taskId ? { taskId } : {})
    }
    const draft = buildTaskIssueDraft(input)
    return draft ? { input, draft } : null
  }

  useEffect(() => {
    setIssuePreview(null)
    setIssueUrl(null)
    handledReportRequest.current = null
  }, [chatId])

  useEffect(() => {
    if (!reportRequest || handledReportRequest.current === reportRequest.nonce || issueSending) return
    const preview = makeIssuePreview(reportRequest.taskId)
    if (!preview) return
    handledReportRequest.current = reportRequest.nonce
    setIssueUrl(null)
    setIssuePreview(preview)
  })

  function prepareIssue(): void {
    setIssueUrl(null)
    const preview = makeIssuePreview(reportRequest?.taskId)
    setIssuePreview(preview)
    if (!preview) setSaveStatus('Не удалось подготовить безопасный отчёт для этой задачи.')
  }

  async function sendIssue(): Promise<void> {
    if (!api || !issuePreview || issueSending) return
    const sendingChatId = chatId
    setIssueSending(true)
    setSaveStatus(null)
    try {
      const result = await api.invoke('trace.submitIssue', issuePreview.input)
      if (issueScopeRef.current !== sendingChatId) return
      if (!result.ok) {
        setSaveStatus(result.message)
        return
      }
      setIssueUrl(result.value.url)
      setIssuePreview(null)
      setSaveStatus('Отчёт создан в GitHub.')
    } catch {
      if (issueScopeRef.current === sendingChatId) setSaveStatus('Не удалось подтвердить отправку отчёта. Проверь GitHub перед повтором.')
    } finally { setIssueSending(false) }
  }

  return (
    <aside className="trace-panel context-panel" aria-label={translate("Контекст текущего чата")} aria-live="polite">
      <header className="trace-panel__header context-panel__header">
        <div className="context-panel__heading">
          <span className="context-panel__heading-icon" aria-hidden="true"><UiIcon name="pie-chart" size={18} /></span>
          <div>
            <h2>{translate("Контекст")}</h2>
            <p>
              {snapshot
                ? `${snapshot.model ?? translate('модель')} · ${translate(snapshot.source === 'actual' ? 'факт' : 'оценка')}`
                : selectedModel ? `${selectedModel} · ${translate("Ожидание обращения к модели.")}` : translate("Ожидание обращения к модели.")}
            </p>
          </div>
        </div>
        <div className="trace-panel__actions">
          <button type="button" className="context-panel__raw-toggle" aria-label={translate("Raw-трейс")} aria-expanded={rawOpen} onClick={() => setRawOpen(value => !value)}>Raw</button>
          <button
            type="button"
            className="context-panel__icon-button"
            aria-label={translate("Сохранить .md")}
            title={translate("Экспорт трейса")}
            disabled={!scopedChat}
            onClick={() => void save()}
          >
            <UiIcon name="download" size={16} />
          </button>
          <button type="button" disabled={!scopedChat} className="context-panel__export-button" aria-label={translate("Сохранить .jsonl")} onClick={() => void saveJsonl()} title={translate("Сохранить .jsonl")}>JSONL</button>
          <button type="button" className="trace-panel__close" aria-label={translate("Закрыть контекст")} onClick={onClose}><UiIcon name="x" size={18} /></button>
        </div>
      </header>
      <div className="trace-panel__content">
        {saveStatus ? <p className="trace-panel__reason" role="status">{translate(saveStatus)}</p> : null}
        {issueUrl ? <button className="context-panel__export-button" type="button" onClick={() => void api?.openExternal(issueUrl)}>{translate('Открыть issue')}</button> : null}
        {canReport && !issuePreview && !issueUrl ? (
          <button type="button" className="context-panel__export-button" disabled={!api || issueSending} onClick={prepareIssue}>{translate('Отправить ошибку в GitHub')}</button>
        ) : null}
        {issuePreview ? (
          <section className="context-issue-preview" aria-label={translate('Предпросмотр отчёта')}>
            <h3>{translate('Предпросмотр отчёта')}</h3>
            <p>{translate('Публичный issue:')} {TASK_ISSUE_REPOSITORY}</p>
            <p>{translate('Отправляются только диагностические метаданные. Сырые сообщения, файлы и результаты инструментов не отправляются.')}</p>
            <strong>{issuePreview.draft.title}</strong>
            <pre tabIndex={0}>{issuePreview.draft.body}</pre>
            <div className="context-issue-preview__actions">
              <button type="button" className="context-panel__export-button" disabled={issueSending} onClick={() => setIssuePreview(null)}>{translate('Отменить')}</button>
              <button type="button" className="context-panel__export-button" disabled={issueSending} onClick={() => void sendIssue()}>{translate(issueSending ? 'Отправляю…' : 'Подтвердить и отправить')}</button>
            </div>
          </section>
        ) : null}
        {state?.reason ? <p className="trace-panel__reason">{translate("Причина:")}{translate(safeTraceReason(state.reason))}</p> : null}
        <ContextAnalyticsView
          analytics={analytics}
          snapshot={snapshot}
          locale={locale}
          expandedCategory={expandedCategory}
          onToggleCategory={(key) => setExpandedCategory((current) => current === key ? null : key)}
        />
        {rawOpen ? (
          <section className="context-raw" aria-label={translate('Raw-трейс')}>
            <div className="context-raw__header">
              <h3>{translate('Raw-трейс')}</h3>
              <p>{translate(traceEvents.length)} {translate("событий текущего чата · новые сверху")}</p>
            </div>
            <dl className="trace-panel__summary">
              <div><dt>{translate("Подключение")}</dt><dd>{translate(state?.connection ?? translate("неизвестно"))}</dd></div>
              <div><dt>{translate("Core модуль")}</dt><dd>{translate(update?.installedModules?.core ?? '—')}</dd></div>
              <div><dt>Core runtime</dt><dd>{translate(state?.coreVersion ?? '—')}</dd></div>
              <div><dt>{translate("Протокол")}</dt><dd>{translate(state?.protocol ? `v${state.protocol.major}.${state.protocol.minor}` : '—')}</dd></div>
              <div><dt>{translate("Последний sequence")}</dt><dd>{translate(state?.lastSequence ?? 0)}</dd></div>
              <div><dt>Workspace</dt><dd title={workspace ?? undefined}>{workspace ?? translate("не выбран")}</dd></div>
            </dl>
            <OllamaFallbackNotice events={traceEvents} shellDiagnostics={shellDiagnostics} />
            <ShellDiagnosticsView diagnostics={shellDiagnostics} />
            {chatId !== null && conversationEvents.length > 0 ? (
              <section className="trace-panel__transcript" aria-label={translate('Транскрипт беседы')}>
                <h3>{translate('Транскрипт беседы')}</h3>
                <pre>{formatConversationTranscript(conversationEvents).join('\n')}</pre>
              </section>
            ) : null}
            {chatId === null ? (
              <p className="trace-panel__empty">{translate("Выбери чат, чтобы открыть его трейс.")}</p>
            ) : traceEvents.length === 0 ? (
              <p className="trace-panel__empty">{translate("События появятся после запуска задачи в этом чате.")}</p>
            ) : (
              <ol className="trace-panel__events">
                {translate(traceEvents.map((event) => (
                  <TraceEventItem key={`${event.sequenceId}-${event.eventType}`} event={event} />
                )))}
              </ol>
            )}
          </section>
        ) : null}
      </div>
    </aside>
  )
}

/** Binary treemap, splitting along the longer axis; every area is weighted. */
function layoutContextTreemap(categories: readonly ContextCategory[]) {
  const tiles: { row: ContextCategory; x: number; y: number; width: number; height: number }[] = []
  function partition(rows: readonly ContextCategory[], x: number, y: number, width: number, height: number): void {
    if (rows.length === 0) return
    if (rows.length === 1) { tiles.push({ row: rows[0]!, x, y, width, height }); return }
    const total = rows.reduce((sum,row) => sum + row.tokens, 0)
    let split=1, first=rows[0]!.tokens
    while (split < rows.length - 1 && first + rows[split]!.tokens/2 < total/2) first += rows[split++]!.tokens
    const ratio = first / total
    if (width >= height) {
      partition(rows.slice(0,split), x, y, width*ratio, height)
      partition(rows.slice(split), x+width*ratio, y, width*(1-ratio), height)
    } else {
      partition(rows.slice(0,split), x, y, width, height*ratio)
      partition(rows.slice(split), x, y+height*ratio, width, height*(1-ratio))
    }
  }
  partition(categories.filter(row => row.tokens > 0), 0, 0, 100, 100)
  return tiles
}

/** Short tile labels never determine geometry; the legend retains all full names. */
function shortContextLabel(key: string, locale: 'ru' | 'en'): string {
  const labels: Readonly<Record<string, readonly [string, string]>> = {
    files: ['Файлы', 'Files'], terminal: ['Терминал', 'Terminal'],
    reasoning: ['Мысли', 'Reasoning'], messages: ['Сообщения', 'Messages'],
    instructions_tools: ['Инстр. и инст.', 'Instr. & tools'], memory: ['Память', 'Memory'],
    compression: ['Сжатие', 'Compression'], other_tools: ['Результаты', 'Tool results'],
    unallocated: ['Остаток', 'Other'], tool_catalog: ['Каталог', 'Tool catalog'],
    project_agents: ['Проект AGENTS', 'Project AGENTS'], global_agents: ['Глоб. AGENTS', 'Global AGENTS'],
    system_rules: ['Системные', 'System rules'], skills: ['Навыки', 'Skills'],
    mcp: ['MCP', 'MCP'], persistent_other: ['Прочие', 'Persistent']
  }
  return labels[key]?.[locale === 'en' ? 1 : 0] ?? key
}

export function ContextAnalyticsView({
  analytics,
  snapshot,
  locale,
  expandedCategory,
  onToggleCategory
}: {
  readonly analytics: ContextAnalytics
  readonly snapshot: ContextSnapshot | null
  readonly locale: 'ru' | 'en'
  readonly expandedCategory: string | null
  readonly onToggleCategory: (key: string) => void
}): React.JSX.Element {
  const t = (text: string) => translate(text, locale)
  const categories = snapshot?.categories ?? []
  const categoryTotal = categories.reduce((sum, category) => sum + category.tokens, 0)
  const mapTiles = layoutContextTreemap(categories)
  const percent = snapshot?.percent ?? null
  const used = snapshot?.usedTokens ?? null
  const limit = snapshot?.limitTokens ?? null
  const compression = snapshot?.compression ?? []
  const ladderLevels = snapshot?.ladderLevels ?? []
  const history = analytics.history
  const [historyMode, setHistoryMode] = useState<'added' | 'total' | 'cache'>('total')
  const [showEmptyCategories, setShowEmptyCategories] = useState(false)
  const historyBars = history.map((sample, index) => {
    const prior = index > 0 && history[index - 1]?.taskId === sample.taskId && history[index - 1]?.sessionKey === sample.sessionKey && history[index - 1]?.model === sample.model ? history[index - 1] : undefined
    const additions = sample.categories.map(row => ({ ...row, tokens: Math.max(0, row.tokens - (prior?.categories.find(old => old.key === row.key)?.tokens ?? 0)) }))
    const segments = historyMode === 'added' ? additions : historyMode === 'total' ? sample.categories : []
    const value = historyMode === 'cache' ? sample.cachedTokens : segments.reduce((sum, row) => sum + row.tokens, 0)
    return { sample, prior, segments, value }
  })
  const maxHistory = Math.max(1, ...historyBars.map(row => row.value ?? 0))
  const maxGrowth = history.slice(1).reduce((max, row, i) => row.taskId === history[i]?.taskId && row.sessionKey === history[i]?.sessionKey && row.model === history[i]?.model ? Math.max(max, row.tokens - history[i]!.tokens) : max, 0)
  const compressionSourceCount = compression.reduce((sum, entry) => sum + entry.sourceCount, 0)
  const sessionKeys = ['terminal', 'files', 'reasoning', 'messages', 'memory', 'other_tools', 'compression', 'unallocated']
  const persistentKeys = ['tool_catalog', 'project_agents', 'system_rules', 'skills', 'global_agents', 'mcp', 'persistent_other', 'instructions_tools']
  const categoryGroups = [
    { title: 'Сессия', keys: [...sessionKeys, ...categories.map(row => row.key).filter(key => !sessionKeys.includes(key) && !persistentKeys.includes(key))] },
    { title: 'Настройки и правила', keys: persistentKeys }
  ].map(({ title, keys }) => ({ title, rows: keys.map(key => ({ key, category: categories.find(row => row.key === key) })) }))
  const hiddenCount = categoryGroups.reduce((count, group) => count + group.rows.filter(({ category }) => !category || category.tokens === 0).length, 0)

  return (
    <>
      <section className="context-overview" aria-label={t('Заполнение контекстного окна')}>
        <div className="context-overview__top">
          <div className="context-overview__usage">
            <strong>{percent !== null ? `${percent}%` : '—'}</strong>
            <div className="context-overview__input">
              <small>{t(used === null ? 'Входные токены' : snapshot?.source === 'actual' ? 'Входные токены · факт' : 'Входные токены · оценка')}</small>
              <span title={used !== null ? formatNumber(used) : undefined}>
                {used !== null ? `${formatCompactTokens(used, locale)} / ${limit !== null ? formatCompactTokens(limit, locale) : '—'}` : t('Ожидание обращения к модели.')}
              </span>
            </div>
          </div>
          <div
            className={`context-overview__cache${snapshot?.cachePercent != null ? ' context-overview__cache--known' : ''}`}
            title={t('Доля входных токенов, прочитанных из кеша провайдера')}
          >
            <span>{t('Кеш')}</span>
            <strong>{snapshot?.cachePercent != null ? formatCachePercent(snapshot.cachePercent) : '—'}</strong>
            <small aria-label={t('Входные токены из кеша')} title={snapshot?.cacheTokens != null ? formatNumber(snapshot.cacheTokens) : undefined}>{snapshot?.cacheTokens != null ? formatCompactTokens(snapshot.cacheTokens, locale) : '—'}</small>
          </div>
        </div>
        <div
          className="context-progress"
          role="progressbar"
          aria-label={t('Заполнение контекстного окна')}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={percent ?? undefined}
        >
          {percent !== null && categoryTotal > 0 ? (
            <span className="context-progress__fill context-progress__fill--segmented" style={{ width: `${percent}%` }}>
              {categories.map((category) => (
                <span
                  key={category.key}
                  className={`context-progress__segment ${categoryClass(category.key)}`}
                  style={{ width: `${(category.tokens / categoryTotal) * 100}%` }}
                />
              ))}
            </span>
          ) : (
            <span className="context-progress__fill" style={{ width: `${percent ?? 0}%` }} />
          )}
        </div>
        <div className="context-overview__meta">
          {analytics.agents.length > 0 ? (
            <span>{analytics.agents.length} {t('агентов Улья')}</span>
          ) : null}
          {snapshot?.toolCount != null ? (
            <span>{snapshot.toolCount} {t('инструментов')}</span>
          ) : null}
        </div>
        {compression.length > 0 || ladderLevels.length > 0 ? (
          <details className="context-compression">
            <summary>
              <UiIcon name="box" size={14} />
              <span>
                {t('Сжатие контекста')}
                {compression.length > 0
                  ? `: ${compression.length} ${t('сводок')} · ${compressionSourceCount} ${t('источников')}`
                  : `: ${ladderLevels.join(' · ')}`}
              </span>
            </summary>
            {compression.length > 0 ? (
              <ul className="context-compression__list">
                {compression.map((entry, index) => (
                  <li key={`${entry.summaryId}-${index}`}>
                    <span>{entry.sourceCount} {t('источников')}</span>
                    <span>{t('сжатие')} {Math.round(entry.ratioPermille / 10)}%</span>
                    {entry.fallback ? <span>{t('запасной вариант')}</span> : null}
                  </li>
                ))}
              </ul>
            ) : null}
          </details>
        ) : null}
      </section>

      {mapTiles.length === 0 ? (
        <p className="context-empty">{t(categories.length === 0 ? 'Детализация появится после первого обращения к модели.' : 'Нет активных категорий')}</p>
      ) : (
        <>
          <section className="context-map" aria-label={t('Карта контекста')}>
            <div className="context-map__heading"><h3>{t('Карта контекста')}</h3>
              <span>{t('Оценка распределения')} · {formatCompactTokens(categoryTotal, locale)}</span>
            </div>
            <div className="context-treemap" aria-label={t('Карта контекста')}>
              {mapTiles.map(({ row, x, y, width, height }) => {
                const share = row.tokens / categoryTotal * 100
                const label = t(categoryLabelKey(row.key))
                const short = shortContextLabel(row.key, locale)
                const detail = `${label}: ${formatNumber(row.tokens)} · ${formatShare(share)} · ${t('оценка')}`
                return <button key={row.key} type="button" className={`context-treemap__tile ${categoryClass(row.key)}`}
                  style={{ left: `${x}%`, top: `${y}%`, width: `${width}%`, height: `${height}%` }}
                  title={detail} aria-label={detail}
                  onClick={() => onToggleCategory(row.key)} aria-expanded={expandedCategory === row.key}
                >
                  <span className="context-treemap__compact-label" aria-hidden="true">{short}</span>
                  <span className="context-treemap__content" aria-hidden="true">
                    <span className="context-treemap__label"><span className="context-category-dot" /><span>{label}</span></span>
                    <strong>{formatShare(share)} · {formatCompactTokens(row.tokens, locale)}</strong>
                  </span>
                </button>
              })}
            </div>
            {mapTiles.length > 0 ? <div className="context-treemap__legend">
              {mapTiles.map(({ row }) => <button key={row.key} type="button"
                className={`context-treemap__legend-item ${categoryClass(row.key)}`}
                title={`${t(categoryLabelKey(row.key))}: ${formatNumber(row.tokens)} · ${formatShare(row.tokens / categoryTotal * 100)} · ${t('оценка')}`}
                onClick={() => onToggleCategory(row.key)} aria-expanded={expandedCategory === row.key}>
                <span className="context-category-dot" aria-hidden="true" />
                <span>{t(categoryLabelKey(row.key))}</span>
                <strong>{formatShare(row.tokens / categoryTotal * 100)}</strong>
              </button>)}
            </div> : null}
            <p className="context-empty">{t('Доли категорий рассчитаны по оценкам Core, а не измерены провайдером.')}</p>
          </section>
        </>
      )}

      <section className="context-dynamics" aria-label={t('Динамика контекста')}>
        <div className="context-dynamics__heading"><h3>{t('Динамика контекста')}</h3>
          <div className="context-dynamics__modes">{([['added','Добавлено'],['total','Всего'],['cache','Кеш']] as const).map(([mode,label]) =>
            <button type="button" key={mode} aria-pressed={historyMode === mode} onClick={() => setHistoryMode(mode)}>{t(label)}</button>
          )}</div>
        </div>
        {history.length === 0 ? <p className="context-empty">{t('Ожидание обращения к модели.')}</p> : <>
          <p className="context-dynamics__totals">{t('Начальный')}: {formatCompactTokens(history[0]!.tokens, locale)} · {t('Текущий')}: {formatCompactTokens(history.at(-1)!.tokens, locale)} · {t('Макс. прирост')}: {formatCompactTokens(maxGrowth, locale)}</p>
          <p className="context-dynamics__basis">{t(historyMode === 'cache' ? 'Кеш провайдера' : 'Столбцы: оценка распределения')}</p>
          <div className="context-dynamics__chart" role="group" aria-label={`${t('Динамика контекста')}: ${history.length}`}>
            {historyBars.map(({sample, prior, value, segments}, index) => <div key={sample.key} className="context-dynamics__column">
              <button type="button" className={`context-dynamics__stack${sample.compressed ? ' context-dynamics__stack--compressed' : ''}${value === null ? ' context-dynamics__stack--unknown' : value === 0 ? ' context-dynamics__stack--zero' : ''}`}
                style={{height: `${value !== null ? Math.max(2, value/maxHistory*100) : 2}%`}}
                title={`#${sample.iteration === null ? index + 1 : sample.iteration + 1}: ${value === null ? '—' : formatNumber(value)} · ${t('Всего')}: ${formatNumber(sample.tokens)} · ${t('Кеш')}: ${sample.cachedTokens === null ? '—' : formatNumber(sample.cachedTokens)} · ${prior ? formatNumber(sample.tokens-prior.tokens) : '—'} · ${t(sample.source === 'actual' ? 'факт' : 'оценка')}`}
                aria-label={`${t('Запрос')} ${index + 1}: ${value === null ? '—' : formatNumber(value)} · ${t('Входные токены')}: ${formatNumber(sample.tokens)} · ${t(sample.source === 'actual' ? 'факт' : 'оценка')}`}
              >
                {value !== null && value > 0 ? segments.map(row => row.tokens > 0 && <span key={row.key} className={`context-dynamics__segment ${categoryClass(row.key)}`} style={{height: `${row.tokens/value*100}%`}} />) : null}
              </button>
              <small>{sample.compressed ? '↓' : ''}{sample.iteration === null ? index + 1 : sample.iteration + 1}</small>
            </div>)}
          </div>
        </>}
      </section>

      {hiddenCount > 0 ? <div className="context-categories__controls">
        <button type="button" className="context-categories__toggle" aria-pressed={showEmptyCategories} onClick={() => setShowEmptyCategories(value => !value)}>
          {t(showEmptyCategories ? 'Скрыть пустые категории' : 'Показать пустые категории')} ({hiddenCount})
        </button>
      </div> : null}
      {categoryGroups.map(({title, rows}) => {
        const visibleRows = showEmptyCategories ? rows : rows.filter(({ category }) => category && category.tokens > 0)
        return <section className="context-categories" key={title}>
          <h3>{t(title)} · {rows.some(row => row.category !== undefined) ? formatCompactTokens(rows.reduce((sum,row) => sum + (row.category?.tokens ?? 0), 0), locale) : '—'}</h3>
          <ul className="context-category-list">{visibleRows.map(({key,category}) => {
            const expanded = expandedCategory === key
            const share = categoryTotal > 0 && category ? category.tokens/categoryTotal*100 : 0
            return <li key={key}>
              <button type="button" className={`context-category-row context-category-row--compact ${categoryClass(key)}`} aria-expanded={expanded} disabled={!category} onClick={() => onToggleCategory(key)}>
                <span className="context-card__label"><span className="context-category-dot" aria-hidden="true" />{t(categoryLabelKey(key))}</span>
                <span className="context-row-bar"><span style={{width: `${share}%`}} /></span>
                <span>{category ? formatCompactTokens(category.tokens, locale) : '—'}</span><span>{category ? formatShare(share) : '—'}</span>
              </button>
              {expanded && category ? <CategoryDetails category={category} compression={compression} locale={locale} /> : null}
            </li>
          })}</ul>
        </section>
      })}

      {analytics.agents.length > 0 ? (
        <section className="context-agents" aria-label={t('Агенты Улья')}>
          <h3>{t('Агенты Улья')}</h3>
          <ul className="context-agents__list">
            {analytics.agents.map((agent) => (
              <li key={agent.taskId} className="context-agents__row">
                <div className="context-agents__main">
                  <strong>{agent.displayName ?? agent.role}</strong>
                  <small>{agent.state ?? t('неизвестно')}</small>
                </div>
                <div className="context-agents__metrics">
                  <span>{agent.latest?.percent != null ? `${agent.latest.percent}%` : '—'}</span>
                  {agent.latest?.usedTokens != null && agent.latest.limitTokens != null ? (
                    <span>
                      {formatCompactTokens(agent.latest.usedTokens, locale)} / {formatCompactTokens(agent.latest.limitTokens, locale)}
                    </span>
                  ) : null}
                  <span>
                    {t('Кеш')} {agent.cachePercent != null ? formatCachePercent(agent.cachePercent) : '—'}
                  </span>
                </div>
              </li>
            ))}
          </ul>
        </section>
      ) : null}
    </>
  )
}

function CategoryDetails({
  category,
  compression,
  locale
}: {
  readonly category: ContextCategory
  readonly compression: ContextSnapshot['compression']
  readonly locale: 'ru' | 'en'
}): React.JSX.Element {
  return (
    <div className="context-category-detail">
      <div className="context-category-detail__summary">
        {formatNumber(category.items)} {translate('элементов')} · {formatCompactTokens(category.tokens, locale)} {translate('токенов')} · {translate('оценка')}
      </div>
      {category.sources.length > 0 ? (
        <ul className="context-category-detail__sources">
          {category.sources.map((source) => (
            <li key={source.source}>
              <span>{source.source}</span>
              <span>{formatNumber(source.items)}</span>
              <strong>{formatCompactTokens(source.tokens, locale)}</strong>
            </li>
          ))}
        </ul>
      ) : null}
      {category.key === 'compression' && compression.length > 0 ? (
        <ul className="context-category-detail__sources">
          {compression.map((entry, index) => (
            <li key={`${entry.summaryId}-${index}`}>
              <span>{entry.summaryId}</span>
              <span>{entry.sourceCount} {translate('источников')}</span>
              <strong>{Math.round(entry.ratioPermille / 10)}%</strong>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  )
}

function categoryClass(key: string): string {
  const safe = CONTEXT_CATEGORY_ORDER.includes(key) ? key : 'other_tools'
  return `context-cat--${safe}`
}

function formatShare(value: number): string {
  if (value > 0 && value < 1) return '<1%'
  return `${Math.round(value)}%`
}

type TraceTaskState = 'accepted' | 'running' | 'finalized' | 'completed' | 'partial' | 'budget_exhausted' | 'waiting_for_ci' | 'failed' | 'stopped' | 'unknown'

const terminalTraceStates: ReadonlySet<TraceTaskState> = new Set([
  'completed', 'partial', 'budget_exhausted', 'waiting_for_ci', 'failed', 'stopped', 'unknown'
])

function traceCompletedState(payload: Record<string, unknown> | null, previous?: TraceTaskState): TraceTaskState {
  // Native completion uses terminal_status; the redacted runtime projection
  // uses status. A legacy event without either field must not overwrite
  // independently observed typed terminal information.
  const value = payload?.terminal_status ?? payload?.status
  if (value === 'partial' || value === 'budget_exhausted' || value === 'waiting_for_ci') return value
  if (value === 'success' || value === 'completed') return 'completed'
  if (value === undefined || value === null) {
    return previous && terminalTraceStates.has(previous) ? previous : 'completed'
  }
  return 'unknown'
}

function collectTraceTaskStates(events: readonly CoreEvent[], conversation: readonly ConversationEventProjection[]): Map<string, TraceTaskState> {
  const states = new Map<string, TraceTaskState>()
  const terminal = (taskId: string, state: TraceTaskState): void => { states.set(taskId, state) }
  const progressRank: Readonly<Record<'accepted' | 'running' | 'finalized', number>> = {
    accepted: 0, running: 1, finalized: 2
  }
  const progress = (taskId: string, state: 'accepted' | 'running' | 'finalized'): void => {
    const previous = states.get(taskId)
    if (!previous || (previous === 'accepted' || previous === 'running' || previous === 'finalized') && progressRank[state] >= progressRank[previous]) {
      states.set(taskId, state)
    }
  }

  for (const event of [...events].sort((a, b) => a.sequenceId - b.sequenceId)) {
    if (!event.taskId) continue
    if (event.eventType === 'task.started') progress(event.taskId, 'running')
    if (event.eventType === 'task.completed') {
      const payload = parseTraceObject(formatTraceEventPayload(event.eventType, event.payload))
      terminal(event.taskId, traceCompletedState(payload, states.get(event.taskId)))
    }
    if (event.eventType === 'task.failed') terminal(event.taskId, 'failed')
    if (event.eventType === 'task.stopped') terminal(event.taskId, 'stopped')
  }

  // The conversation log contains the durable outcome. A finalized assistant
  // message alone is not proof of success; the typed task event is authoritative.
  for (const event of [...conversation].sort((a, b) => a.sequence - b.sequence)) {
    if (!event.taskId) continue
    if (event.kind === 'user_message_accepted') progress(event.taskId, 'accepted')
    if (event.kind === 'task_started') progress(event.taskId, 'running')
    if (event.kind === 'assistant_message_finalized') progress(event.taskId, 'finalized')
    if (event.kind === 'task_completed') {
      terminal(event.taskId, traceCompletedState(safeTracePayload(event.payload), states.get(event.taskId)))
    }
    if (event.kind === 'task_failed') terminal(event.taskId, 'failed')
    if (event.kind === 'assistant_message_failed' && !terminalTraceStates.has(states.get(event.taskId) ?? 'accepted')) {
      terminal(event.taskId, 'failed')
    }
    if (event.kind === 'task_stopped') terminal(event.taskId, 'stopped')
  }
  return states
}

/** Export the existing Core projections with a versioned header and redaction. */
export function formatTraceJsonl(chatId: string | null, events: readonly CoreEvent[], conversation: readonly ConversationEventProjection[]): string {
  const taskStates = Object.fromEntries(collectTraceTaskStates(events, conversation))
  const lines: unknown[] = [{
    schema: 1, kind: 'export_summary', chatId,
    taskStates,
    conversationEvents: conversation.length, runtimeEvents: events.length
  }]
  for (const event of conversation) {
    lines.push({ schema: 1, source: 'conversation', ...event, payload: redactTraceValue(event.payload) })
  }
  for (const event of events) {
    let payload: unknown = event.payload
    try { payload = JSON.parse(event.payload) } catch { /* redact plain text below */ }
    lines.push({ schema: 1, source: 'runtime', sequence: event.sequenceId, taskId: event.taskId,
      kind: event.eventType, payload: redactTraceValue(payload) })
  }
  return lines.map(line => JSON.stringify(line)).join('\n') + '\n'
}

function TraceEventItem({ event }: { readonly event: CoreEvent }): React.JSX.Element {
  const payload = formatTraceEventPayload(event.eventType, event.payload)
  const diagnostics = parseTraceDiagnostics(payload)
  return (
    <li className="trace-event">
      <div className="trace-event__meta">
        <code>{translate(event.eventType)}</code>
        <span>#{translate(event.sequenceId)}</span>
      </div>
      {event.taskId ? <small className="trace-event__task">task: {translate(event.taskId)}</small> : null}
      {translate(diagnostics ? <TraceDiagnosticsView diagnostics={diagnostics} /> : null)}
      <pre>{translate(payload)}</pre>
    </li>
  )
}

function TraceDiagnosticsView({ diagnostics }: { readonly diagnostics: TraceDiagnostics }): React.JSX.Element {
  return (
    <dl className="trace-event__diagnostics" aria-label={translate("Диагностика ошибки")}>
      <div><dt>{translate("Код ошибки")}</dt><dd><code>{translate(diagnostics.errorCode)}</code></dd></div>
      <div><dt>{translate("Источник")}</dt><dd><code>{translate(diagnostics.source)}</code></dd></div>
      <div><dt>{translate("Операция")}</dt><dd><code>{translate(diagnostics.operation)}</code></dd></div>
      {diagnostics.pathForm ? <div><dt>{translate("Форма пути")}</dt><dd><code>{translate(diagnostics.pathForm)}</code></dd></div> : null}
      {diagnostics.pathScope ? <div><dt>{translate("Область пути")}</dt><dd><code>{translate(diagnostics.pathScope)}</code></dd></div> : null}
      {diagnostics.pathBoundaryReason ? <div><dt>{translate("Причина границы")}</dt><dd><code>{translate(diagnostics.pathBoundaryReason)}</code></dd></div> : null}
    </dl>
  )
}

function OllamaFallbackNotice({ events, shellDiagnostics }: { readonly events: readonly CoreEvent[]; readonly shellDiagnostics: readonly ShellDiagnostic[] }): React.JSX.Element | null {
  const ollamaFailure = events.some((event) => {
    if (event.eventType !== 'task.failed') return false
    const diagnostics = parseTraceDiagnostics(formatTraceEventPayload(event.eventType, event.payload))
    return diagnostics?.operation === 'ollama.download'
  })
  if (!ollamaFailure) return null
  const observed = shellDiagnostics.some((diagnostic) => diagnostic.event === 'shell.ollama_download_fallback')
  return <p className="trace-panel__reason" role="status">Ollama download fallback: {translate(observed ? translate("подтверждён") : translate("не подтверждён в shell-событиях"))}</p>
}

function ShellDiagnosticsView({ diagnostics }: { readonly diagnostics: readonly ShellDiagnostic[] }): React.JSX.Element | null {
  if (diagnostics.length === 0) return null
  return (
    <section className="trace-panel__shell-diagnostics" aria-label={translate("События оболочки")}>
      <h3>{translate("События оболочки")}</h3>
      <ul>
        {diagnostics.map((diagnostic) => (
          <li key={diagnostic.event}>
            <code>{translate(diagnostic.event)}</code>
            <span>error_code={translate(diagnostic.errorCode)} · source={translate(diagnostic.source)} · operation={translate(diagnostic.operation)}</span>
          </li>
        ))}
      </ul>
    </section>
  )
}

const TRACE_URL_PATTERN = /\b(?:https?|wss?|file|ftp):\/\/[^\s"'<>]+/gi
const TRACE_SENSITIVE_FIELD_PATTERN = /^(?:prompt|secret|token|password|api[_-]?key|authorization|credential)$/i
const TRACE_SENSITIVE_ASSIGNMENT_PATTERN = /(["']?(?:prompt|secret|token|password|api[_-]?key|authorization|credential)["']?\s*[:=]\s*)(?:"[^"]*"|'[^']*'|[^\s,}]+)/gi

function formatPayload(payload: string): string {
  if (!payload) return 'без payload'
  try {
    return JSON.stringify(redactTraceValue(JSON.parse(payload)), null, 2) ?? '[REDACTED]'
  } catch {
    return '[REDACTED]'
  }
}

function redactTraceValue(value: unknown, key = ''): unknown {
  if (TRACE_SENSITIVE_FIELD_PATTERN.test(key)) return '[REDACTED]'
  if (typeof value === 'string') return redactTraceText(value)
  if (Array.isArray(value)) return value.map((item) => redactTraceValue(item))
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value).map(([entryKey, entryValue]) => [entryKey, redactTraceValue(entryValue, entryKey)])
    )
  }
  return value
}

function redactTraceText(value: string): string {
  return value
    .replace(TRACE_URL_PATTERN, '[URL]')
    .replace(TRACE_SENSITIVE_ASSIGNMENT_PATTERN, '$1[REDACTED]')
}

function formatTraceEventPayload(eventType: string, payload: string): string {
  if (eventType !== 'task.failed') return formatPayload(payload)
  const diagnostics = parseTraceDiagnostics(payload) ?? {
    errorCode: 'task_failed',
    source: 'core',
    operation: 'task.execute'
  }
  const result: Record<string, unknown> = {
    redacted: true,
    conversation_projection: true,
    terminal: true,
    error_code: diagnostics.errorCode,
    source: diagnostics.source,
    operation: diagnostics.operation
  }
  if (diagnostics.pathForm) result.path_form = diagnostics.pathForm
  if (diagnostics.pathScope) result.path_scope = diagnostics.pathScope
  if (diagnostics.pathBoundaryReason) result.path_boundary_reason = diagnostics.pathBoundaryReason
  return JSON.stringify(result, null, 2)
}

export function parseTraceDiagnostics(payload: string): TraceDiagnostics | null {
  try {
    const value: unknown = JSON.parse(payload)
    if (!value || typeof value !== 'object' || Array.isArray(value)) return null
    const record = value as Record<string, unknown>
    const errorCode = safeTraceToken(record.error_code)
    const source = safeTraceToken(record.source ?? record.error_source)
    const operation = safeTraceToken(record.operation ?? record.operation_name ?? record.tool_name)
    if (!errorCode || !source || !operation) return null
    const pathForm = safeTraceToken(record.path_form)
    const pathScope = safeTraceToken(record.path_scope)
    const pathBoundaryReason = safeTraceToken(record.path_boundary_reason)
    return {
      errorCode,
      source,
      operation,
      ...(pathForm ? { pathForm } : {}),
      ...(pathScope ? { pathScope } : {}),
      ...(pathBoundaryReason ? { pathBoundaryReason } : {})
    }
  } catch {
    return null
  }
}

function safeTraceToken(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const token = value.trim()
  if (
    !token ||
    [...token].length > 128 ||
    !/^[A-Za-z0-9_.:-]+$/.test(token) ||
    /secret|token|password|bearer|sk-/i.test(token)
  ) return null
  return token
}

function safeTraceReason(reason: string | null): string {
  if (!reason?.trim()) return 'none'
  const token = safeTraceToken(reason)
  if (token) return token
  const lower = reason.toLowerCase()
  if (lower.includes('err_blocked_by_client')) return 'client_blocked'
  if (lower.includes('timeout') || lower.includes('timed out')) return 'timeout'
  if (lower.includes('permission') || lower.includes('access denied')) return 'permission_denied'
  if (lower.includes('protocol') || lower.includes('frame') || lower.includes('replay')) return 'protocol_error'
  return 'unavailable'
}

/**
 * Renders the Core-owned conversation log as a chat-like transcript: the
 * prompt, the assistant text, each tool call with its arguments, each tool
 * result and the terminal error. This is the part of a trace that explains to
 * another model what the agent actually did and what stopped it.
 */
export function formatConversationTranscript(events: readonly ConversationEventProjection[]): string[] {
  const lines: string[] = []
  let stream = ''
  let streamTask: string | null = null
  const flushStream = () => {
    if (stream.trim().length > 0) {
      lines.push('### Ассистент')
      lines.push(redactTraceText(stream))
      lines.push('')
    }
    stream = ''
    streamTask = null
  }
  for (const event of events) {
    const payload = safeTracePayload(event.payload)
    const task = event.taskId || '—'
    switch (event.kind) {
      case 'assistant_message_delta':
        if (streamTask !== null && streamTask !== event.taskId) flushStream()
        streamTask = event.taskId
        stream += textField(payload, 'content')
        break
      case 'assistant_message_finalized': {
        // A streamed answer and its authoritative copy carry the same text;
        // keep only one so a finalized turn is not duplicated in the export.
        const content = textField(payload, 'content')
        const alreadyStreamed = stream.length > 0 && stream === content
        flushStream()
        if (!alreadyStreamed && content.trim().length > 0) {
          lines.push(`### Ассистент, итог (task=${task})`)
          lines.push(redactTraceText(content))
          lines.push('')
        }
        break
      }
      case 'user_message_accepted':
        flushStream()
        lines.push(`### Пользователь (task=${task})`)
        lines.push(redactTraceText(textField(payload, 'content')))
        lines.push('')
        break
      case 'tool_started': {
        flushStream()
        lines.push(`#### → ${safeTraceToken(payload['tool_name']) ?? 'tool'}`)
        const args = textField(payload, 'arguments')
        if (args.trim().length > 0) {
          lines.push('```json')
          lines.push(redactTraceText(args))
          lines.push('```')
        }
        break
      }
      case 'tool_output': {
        flushStream()
        lines.push(`#### ← ${safeTraceToken(payload['tool_name']) ?? 'tool'}`)
        lines.push('```')
        lines.push(redactTraceText(textField(payload, 'output')))
        lines.push('```')
        lines.push('')
        break
      }
      // `task.failed` duplicates `assistant_message_failed` with the same
      // bounded payload, so only the message copy is rendered.
      case 'assistant_message_failed': {
        flushStream()
        lines.push(`#### Ошибка задачи (task=${task})`)
        lines.push(
          `error_code=${safeTraceToken(payload['error_code']) ?? 'task_failed'} ` +
          `source=${safeTraceToken(payload['source']) ?? 'core'} ` +
          `operation=${safeTraceToken(payload['operation']) ?? 'task.execute'}`
        )
        const pathForm = safeTraceToken(payload['path_form'])
        if (pathForm) {
          lines.push(
            `path_form=${pathForm} ` +
            `path_scope=${safeTraceToken(payload['path_scope']) ?? 'unknown'} ` +
            `path_boundary_reason=${safeTraceToken(payload['path_boundary_reason']) ?? 'unknown'}`
          )
        }
        lines.push('')
        break
      }
      case 'usage_snapshot': {
        flushStream()
        lines.push(
          `#### Модель: ${safeTraceToken(payload['model']) ?? 'unknown'} ` +
          `(токены ↓${numberField(payload, 'input_tokens')}/↑${numberField(payload, 'output_tokens')})`
        )
        lines.push('')
        break
      }
      case 'model_trace': {
        // Keep request/response lifecycle metadata visible in exports; the raw
        // model payload is intentionally absent at the Core boundary.
        const phase = safeTraceToken(payload['phase'])
        if (phase === 'request' || phase === 'response') {
          flushStream()
          lines.push(
            `#### Модель ${phase === 'request' ? '→ запрос' : '← ответ'} ` +
            `(iteration=${numberField(payload, 'iteration')}, ` +
            `model=${safeTraceToken(payload['model']) ?? 'unknown'}, ` +
            `route=${safeTraceToken(payload['route']) ?? 'unknown'})`
          )
          lines.push(
            `messages=${numberField(payload, 'message_count')} ` +
            `tools=${numberField(payload, 'tool_count')} ` +
            `tool_calls=${numberField(payload, 'tool_call_count')} ` +
            `input_tokens=${numberField(payload, 'input_tokens')} ` +
            `output_tokens=${numberField(payload, 'output_tokens')} ` +
            `latency_ms=${numberField(payload, 'latency_ms')}`
          )
          lines.push('')
        }
        break
      }
      default:
        break
    }
  }
  flushStream()
  return lines
}

function safeTracePayload(value: unknown): Record<string, unknown> {
  const redacted = redactTraceValue(value)
  return redacted !== null && typeof redacted === 'object' && !Array.isArray(redacted)
    ? (redacted as Record<string, unknown>)
    : {}
}

function textField(payload: Record<string, unknown>, key: string): string {
  const value = payload[key]
  return typeof value === 'string' ? value : ''
}

function numberField(payload: Record<string, unknown>, key: string): number {
  const value = payload[key]
  return typeof value === 'number' && Number.isFinite(value) ? value : 0
}

export function formatTrace(
  state: ShellState | null,
  workspace: string | null,
  events: readonly CoreEvent[],
  update: UpdateStatus | null = null,
  shellDiagnostics: readonly ShellDiagnostic[] = [],
  conversation: readonly ConversationEventProjection[] = []
): string {
  const lines = [
    'EvoHime trace',
    `captured_at: ${new Date().toISOString()}`,
    `connection: ${state?.connection ?? 'unknown'}`,
    `core_module_version: ${update?.installedModules?.core ?? 'unknown'}`,
    `core_runtime_version: ${state?.coreVersion ?? 'unknown'}`,
    `protocol: ${state?.protocol ? `${state.protocol.major}.${state.protocol.minor}` : 'unknown'}`,
    `last_sequence: ${state?.lastSequence ?? 0}`,
    `reconnect_attempts: ${state?.reconnectAttempts ?? 0}`,
    `workspace: ${workspace ?? 'none'}`,
    `reason: ${safeTraceReason(state?.reason ?? null)}`,
    `events: ${events.length}`,
    `conversation_events: ${conversation.length}`,
    ''
  ]

  appendTraceSummary(lines, events, conversation)

  // The readable part of the trace: the Core-owned conversation log with the
  // prompt, assistant text, tool calls and tool output. Content is already
  // guardrail-redacted in Core; renderer redaction only repeats URL and
  // sensitive-assignment masking the export boundary requires.
  if (conversation.length > 0) {
    lines.push('transcript:')
    lines.push(...formatConversationTranscript(conversation))
  }

  const diagnostics = events.flatMap((event) => {
    const value = parseTraceDiagnostics(formatTraceEventPayload(event.eventType, event.payload))
    return value ? [{ event, value }] : []
  })
  if (diagnostics.length > 0) {
    lines.push('diagnostics:')
    for (const { event, value } of diagnostics) {
      lines.push(`- sequence=${event.sequenceId} event=${event.eventType} error_code=${value.errorCode} source=${value.source} operation=${value.operation}`)
    }
    lines.push('')
  }

  const ollamaFailure = diagnostics.some(({ value }) => value.operation === 'ollama.download')
  if (ollamaFailure) {
    const observed = shellDiagnostics.some((diagnostic) => diagnostic.event === 'shell.ollama_download_fallback')
    lines.push('ollama_fallback:')
    lines.push(`- event=shell.ollama_download_fallback observed=${observed ? 'yes' : 'no'}`)
    lines.push('')
  }

  if (shellDiagnostics.length > 0) {
    lines.push('shell_diagnostics:')
    for (const diagnostic of shellDiagnostics) {
      lines.push(`- event=${diagnostic.event} error_code=${diagnostic.errorCode} source=${diagnostic.source} operation=${diagnostic.operation}`)
    }
    lines.push('')
  }

  for (const event of events) {
    lines.push(`[${event.sequenceId}] ${event.eventType}${event.taskId ? ` task=${event.taskId}` : ''}`)
    lines.push(formatTraceEventPayload(event.eventType, event.payload))
    lines.push('')
  }
  return lines.join('\n')
}

interface TraceToolSummary {
  readonly started: number
  readonly outputs: number
  readonly telemetry: number
  readonly ok: number
  readonly failed: number
}

function appendTraceSummary(lines: string[], events: readonly CoreEvent[], conversation: readonly ConversationEventProjection[]): void {
  const counts = new Map<string, number>()
  const tools = new Map<string, TraceToolSummary>()
  const routingStatuses = new Map<string, number>()
  const toolFailures: string[] = []
  const modelContexts: string[] = []
  let explicitToolUnavailable = false
  const sequences = events.map((event) => event.sequenceId).filter(Number.isFinite)
  let successful = 0
  let partial = 0
  let budgetExhausted = 0
  let waitingForCi = 0
  let failed = 0
  let stopped = 0
  let unknown = 0
  for (const state of collectTraceTaskStates(events, conversation).values()) {
    if (state === 'completed') successful += 1
    else if (state === 'partial') partial += 1
    else if (state === 'budget_exhausted') budgetExhausted += 1
    else if (state === 'waiting_for_ci') waitingForCi += 1
    else if (state === 'failed') failed += 1
    else if (state === 'stopped') stopped += 1
    else if (state === 'finalized' || state === 'unknown') unknown += 1
  }

  for (const event of events) {
    counts.set(event.eventType, (counts.get(event.eventType) ?? 0) + 1)
    const payload = parseTraceObject(formatTraceEventPayload(event.eventType, event.payload))
    const tool = safeTraceToken(payload?.tool_name) ?? 'unknown'
    if (event.eventType === 'tool.started' || event.eventType === 'tool.output' || event.eventType === 'tool.telemetry') {
      const current = tools.get(tool) ?? { started: 0, outputs: 0, telemetry: 0, ok: 0, failed: 0 }
      const next = { ...current }
      if (event.eventType === 'tool.started') next.started += 1
      if (event.eventType === 'tool.output') next.outputs += 1
      if (event.eventType === 'tool.telemetry') {
        next.telemetry += 1
        if (payload?.ok === true) next.ok += 1
        if (payload?.ok === false) next.failed += 1
        if (payload?.ok === false && (payload?.path_form || payload?.path_scope || payload?.path_boundary_reason)) {
          const iteration = typeof payload.iteration === 'number' ? payload.iteration : 'unknown'
          const failureKind = safeTraceToken(payload.failure_kind) ?? 'unknown'
          const pathForm = safeTraceToken(payload.path_form) ?? 'unknown'
          const pathScope = safeTraceToken(payload.path_scope) ?? 'unknown'
          const boundaryReason = safeTraceToken(payload.path_boundary_reason) ?? 'unknown'
          toolFailures.push(`- tool=${tool} iteration=${iteration} failure_kind=${failureKind} path_form=${pathForm} path_scope=${pathScope} path_boundary_reason=${boundaryReason}`)
        }
      }
      tools.set(tool, next)
    }
    if (event.eventType === 'routing.terminal') {
      const status = safeTraceToken(payload?.terminal_status) ?? 'unknown'
      routingStatuses.set(status, (routingStatuses.get(status) ?? 0) + 1)
    }
    if (event.eventType === 'model.context') {
      const iteration = typeof payload?.iteration === 'number' ? payload.iteration : null
      const maxIterations = typeof payload?.max_iterations === 'number' ? payload.max_iterations : null
      const toolCallsAllowed = typeof payload?.tool_calls_allowed === 'boolean' ? payload.tool_calls_allowed : null
      const terminalReason = safeTraceToken(payload?.terminal_reason)
      if (iteration !== null || maxIterations !== null || toolCallsAllowed !== null || terminalReason !== null) {
        modelContexts.push(
          `- sequence=${event.sequenceId} iteration=${iteration ?? 'unknown'} max_iterations=${maxIterations ?? 'unknown'} ` +
          `tool_calls_allowed=${toolCallsAllowed === null ? 'unknown' : toolCallsAllowed ? 'yes' : 'no'} ` +
          `terminal_reason=${terminalReason ?? 'none'}`
        )
      }
    }
    if (event.eventType === 'tool.telemetry' && payload?.ok === false) {
      const failureKind = safeTraceToken(payload.failure_kind) ?? ''
      explicitToolUnavailable ||= /tool[_-]?(unavailable|disabled)|catalog[_-]?(unavailable|missing)/i.test(failureKind)
    }
    if (event.eventType === 'task.failed') {
      const errorCode = safeTraceToken(payload?.error_code) ?? ''
      explicitToolUnavailable ||= /tool[_-]?(unavailable|disabled)|catalog[_-]?(unavailable|missing)/i.test(errorCode)
    }
  }

  const uniqueSequences = new Set(sequences)
  const firstSequence = sequences.length > 0 ? Math.min(...sequences) : 0
  const lastSequence = sequences.length > 0 ? Math.max(...sequences) : 0
  const contiguous = sequences.length > 0 && uniqueSequences.size === lastSequence - firstSequence + 1

  lines.push('summary:')
  lines.push(`- sequence_range=${firstSequence}..${lastSequence} unique=${uniqueSequences.size} contiguous=${contiguous ? 'yes' : 'no'}`)
  lines.push(`- task_outcome=success:${successful} partial:${partial} budget_exhausted:${budgetExhausted} failed:${failed} stopped:${stopped} unknown:${unknown} waiting_for_ci:${waitingForCi}`)
  lines.push('event_counts:')
  for (const [eventType, count] of [...counts.entries()].sort(([left], [right]) => left.localeCompare(right))) {
    lines.push(`- ${eventType}=${count}`)
  }

  if (tools.size > 0) {
    lines.push('tool_summary:')
    for (const [tool, summary] of [...tools.entries()].sort(([left], [right]) => left.localeCompare(right))) {
      const pending = Math.max(summary.started - summary.outputs, 0)
      lines.push(`- tool=${tool} started=${summary.started} outputs=${summary.outputs} telemetry=${summary.telemetry} ok=${summary.ok} failed=${summary.failed} pending=${pending}`)
    }
  }

  if (toolFailures.length > 0) {
    lines.push('tool_failures:')
    lines.push(...toolFailures)
  }

  if (routingStatuses.size > 0) {
    lines.push('routing_statuses:')
    for (const [status, count] of [...routingStatuses.entries()].sort(([left], [right]) => left.localeCompare(right))) {
      lines.push(`- ${status}=${count}`)
    }
  }
  lines.push('trace_evidence:')
  lines.push(`- explicit_tool_unavailability=${explicitToolUnavailable ? 'observed' : 'not_observed'}`)
  lines.push('- model_text_claims_are_evidence=no')
  if (modelContexts.length > 0) {
    lines.push('- model_context_lifecycle:')
    lines.push(...modelContexts)
  } else {
    lines.push('- model_context_lifecycle=not_available_in_export')
  }
  lines.push('')
}

function parseTraceObject(payload: string): Record<string, unknown> | null {
  try {
    const value: unknown = JSON.parse(payload)
    if (!value || typeof value !== 'object' || Array.isArray(value)) return null
    return value as Record<string, unknown>
  } catch {
    return null
  }
}
