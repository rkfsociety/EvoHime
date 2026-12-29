import { WorkbenchFileReference, useWorkbenchFileReference } from './FileReferencePreview'
import { translate } from './i18n'
import { useEffect, useMemo, useRef, useState } from 'react'

import type { ConnectionState, CoreEvent, ConversationWorkbenchProjection, WorkbenchPresentation } from '@shared/api'

import { useShellApi } from './shell-api'
import { buildChatSummary, parseBackgroundRunsEvent } from './chat-summary'
import { formatNumber } from './i18n'
import { useContextTelemetry, type ContextTelemetry } from './context-telemetry'

const TAB_IDS = ['files', 'diff', 'tasks', 'terminal', 'browser', 'usage'] as const
const TAB_LABELS: Readonly<Record<string, string>> = { files: 'Файлы', diff: 'Изменения', tasks: 'Задачи', terminal: 'Терминал', browser: 'Браузер', usage: 'Токены' } as const

interface WorkbenchRefreshQueue {
  running: boolean
  pending: (() => Promise<void>) | null
}

export function WorkbenchPanel({
  connection,
  chatId,
  telemetry,
  workspace,
  events,
  onClose
}: {
  readonly connection: ConnectionState
  readonly chatId: string | null
  readonly telemetry?: ContextTelemetry
  readonly workspace: string | null
  readonly events: readonly CoreEvent[]
  readonly onClose: () => void
}): React.JSX.Element {
  const fileReference = useWorkbenchFileReference()
  const api = useShellApi()
  const fallbackTelemetry = useContextTelemetry({chatId, events, enabled: telemetry === undefined})
  const { scopedChat: chat, analytics } = telemetry ?? fallbackTelemetry
  const snapshot = analytics.latest
  const [notice, setNotice] = useState<string | null>(null)
  const backgroundRuns = useMemo(() => parseBackgroundRunsEvent(events), [events])
  const summary = useMemo(() => buildChatSummary(events, chat?.id === chatId ? chat : null), [events, chat, chatId])
  const [projection, setProjection] = useState<ConversationWorkbenchProjection | null>(null)
  const [presentation, setPresentation] = useState<WorkbenchPresentation>({ activeTab: 'tasks', splitRatio: 0.5, collapsed: false })
  const refreshQueue = useRef<WorkbenchRefreshQueue>({ running: false, pending: null })
  const latestConversationSequence = useMemo(() => events
    .map((event) => event.conversationEventLog)
    .filter((page) => page?.conversationId === chatId)
    .reduce((latest, page) => Math.max(latest, page?.newestSequence ?? 0), 0), [events, chatId])

  useEffect(() => {
    setProjection(null)
    if (!api || !chatId || !workspace) return
    let alive = true
    void api.invoke('chat.getWorkbenchPresentation', { chatId }).then((result) => {
      if (alive && result.ok) setPresentation(result.value)
    })
    return () => { alive = false }
  }, [api, chatId, workspace])

  useEffect(() => {
    if (!api || !chatId || !workspace) return
    let alive = true
    const request = async (): Promise<void> => {
      if (!alive) return
      await api.invoke('core.getConversationWorkbench', {
        conversationId: chatId,
        workspaceId: workspace,
        afterSequence: 0,
        limit: 100
      }).catch(() => undefined)
    }
    const timer = window.setTimeout(() => {
      void enqueueWorkbenchRefresh(refreshQueue.current, request)
    }, latestConversationSequence === 0 ? 0 : 80)
    return () => {
      alive = false
      window.clearTimeout(timer)
    }
  }, [api, chatId, workspace, latestConversationSequence])

  useEffect(() => {
    const incoming = events.find((event) => event.conversationWorkbench?.conversationId === chatId)?.conversationWorkbench
    if (incoming && incoming.conversationId === chatId) setProjection(incoming)
  }, [events, chatId])

  useEffect(() => {
    if (!api || !workspace || connection !== 'connected') return
    void api.invoke('core.backgroundExecution', { operation: 'list_runs', ownerScope: workspace }).catch(() => undefined)
  }, [api, workspace, connection])

  const savePresentation = (next: WorkbenchPresentation): void => {
    setPresentation(next)
    if (api && chatId) void api.invoke('chat.saveWorkbenchPresentation', { chatId, presentation: next })
  }

  const stopTask = async (taskId: string): Promise<void> => {
    if (!api) return
    const result = await api.invoke('core.stopTask', { taskId })
    setNotice(result.ok ? translate('Запрос остановки отправлен') : result.message)
  }

  const selected = useMemo(() => projection?.tabs.find((tab) => tab.id === presentation.activeTab) ?? null, [projection, presentation.activeTab])
  if (!chatId) return (
    <section className="workbench workbench--empty" aria-label="Conversation Workbench">
      <header className="workbench__header">
        <div><h3>{translate('Рабочая панель')}</h3><span>{translate("Дополнительная панель")}</span></div>
        <button type="button" onClick={onClose}>{translate("Скрыть")}</button>
      </header>
      <p>{translate("Откройте чат, чтобы привязать рабочую поверхность к conversation.")}</p>
    </section>
  )

  return (
    <section className={`workbench${presentation.collapsed ? ' workbench--collapsed' : ''}`} aria-label="Conversation Workbench">
      <header className="workbench__header">
        <div><h3>{translate('Рабочая панель')}</h3><span>{translate(connection === 'connected' ? 'Текущий чат' : 'Ожидание Core')}</span></div>
        <div className="workbench__actions">
          <button type="button" onClick={() => savePresentation({ ...presentation, collapsed: !presentation.collapsed })}>{translate(presentation.collapsed ? translate("Развернуть") : translate("Свернуть"))}</button>
          <button type="button" onClick={onClose}>{translate("Скрыть")}</button>
        </div>
      </header>
      {fileReference ? <WorkbenchFileReference /> : !presentation.collapsed ? <>
        {notice && <p role="status" className="workbench__muted">{notice}</p>}
        <div className="workbench__tabs" role="tablist" aria-label={translate("Вкладки conversation")}>
          {(projection?.tabs ?? TAB_IDS.map((id) => ({ id, label: id, availability: 'unavailable', reason: 'projection_pending', badgeSource: 'core', persistence: 'presentation_only' }))).map((tab) => (
            <button key={tab.id} type="button" role="tab" aria-selected={tab.id === presentation.activeTab} disabled={tab.availability !== 'available'} className={tab.id === presentation.activeTab ? 'workbench__tab workbench__tab--active' : 'workbench__tab'} onClick={() => savePresentation({ ...presentation, activeTab: tab.id })} title={tab.reason || undefined}>
              {translate(TAB_LABELS[tab.id] ?? tab.label)}
            </button>
          ))}
        </div>
        <div className="workbench__body" key={presentation.activeTab}>
          {!projection ? <p className="workbench__muted">{translate('Ожидание Core')}</p> : selected?.availability === 'unavailable' ? (
            <p className="workbench__muted">{translate('Вкладка недоступна:')} {translate(selected.reason)}</p>
          ) : presentation.activeTab === 'usage' ? (
            <dl className="workbench__facts" title={translate('Расход по доступным ответам модели')}>
              <div><dt>{translate('Входные токены')}</dt><dd>{analytics.reportedInputTokens === null ? '—' : formatNumber(analytics.reportedInputTokens)}</dd></div>
              <div><dt>{translate('Выходные токены')}</dt><dd>{analytics.reportedOutputTokens === null ? '—' : formatNumber(analytics.reportedOutputTokens)}</dd></div>
              <div><dt>{translate('Контекст')}</dt><dd>{snapshot?.percent == null ? '—' : snapshot.percent + '% · ' + translate(snapshot.source === 'actual' ? 'факт' : 'оценка')}</dd></div>
            </dl>
          ) : (
            <>
              <h4>{translate('Задачи')}</h4>
              {summary.tasks.length === 0 ? <p className="workbench__muted">{translate('Нет данных о задачах')}</p> : (
                <ul className="workbench__items">
                  {summary.tasks.map((task, index) => (
                    <li key={task.taskId}>
                      <span className={'workbench__status workbench__status--' + task.status}>{translate(
                        task.status === 'running' ? 'В работе' : task.status === 'completed' ? 'Завершено' :
                          task.status === 'failed' ? 'Ошибка' : 'Остановлено'
                      )}</span>
                      <span title={task.taskId}>{translate('Задача')} {index + 1}</span>
                      {task.status === 'running' && connection === 'connected' && (
                        <button type="button" onClick={() => void stopTask(task.taskId)}>{translate('Остановить')}</button>
                      )}
                      {task.error && <small>{task.error}</small>}
                    </li>
                  ))}
                </ul>
              )}
              {summary.pendingApprovals.length > 0 && (
                <p className="workbench__muted">{translate('Ожидают разрешения')}: {formatNumber(summary.pendingApprovals.length)}</p>
              )}
              <h4>{translate('Фоновые задачи')}</h4>
              {backgroundRuns.length > 0 ? (
                <ul className="workbench__items">
                  {backgroundRuns.map(run => <li key={run.runId}><span className="workbench__status">{run.status}</span><code>{run.label}</code></li>)}
                </ul>
              ) : <p className="workbench__muted">{translate('Нет данных о фоновых задачах')}</p>}
              <h4>{translate('Инструменты')}</h4>
              {summary.shells.length === 0 && summary.touchedFiles.length === 0 ? (
                <p className="workbench__muted">{translate('Нет данных об инструментах')}</p>
              ) : (
                <ul className="workbench__items">
                  {summary.shells.map(shell => <li key={shell.id}><span>{translate(shell.status === 'running' ? 'В работе' : 'Завершено')}</span><code>{shell.command}</code></li>)}
                  {summary.touchedFiles.map(file => <li key={file.path}><span>{translate(file.action === 'write' ? 'Правка' : 'Чтение')}</span><code>{file.path}</code></li>)}
                </ul>
              )}
            </>
          )}
        </div>
      </> : null}
    </section>
  )
}

async function enqueueWorkbenchRefresh(queue: WorkbenchRefreshQueue, request: () => Promise<void>): Promise<void> {
  if (queue.running) {
    queue.pending = request
    return
  }
  queue.running = true
  let next: (() => Promise<void>) | null = request
  try {
    while (next) {
      queue.pending = null
      await next()
      next = queue.pending
    }
  } finally {
    queue.running = false
  }
}
