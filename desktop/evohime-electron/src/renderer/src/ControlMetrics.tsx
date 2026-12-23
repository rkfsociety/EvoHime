import type { ChatSummarySnapshot } from './chat-summary'
import type { ContextAnalytics } from './context-analytics'
import { formatNumber, useT } from './i18n'

/** Shared read-only metrics for the summary and workbench. */
export function ControlMetrics({ summary, analytics, showModel = true }: { readonly summary: ChatSummarySnapshot; readonly analytics?: ContextAnalytics; readonly showModel?: boolean }): React.JSX.Element {
  const t = useT()
  const running = summary.tasks.filter(task => task.status === 'running').length
  const input = analytics?.reportedInputTokens ?? null
  const output = analytics?.reportedOutputTokens ?? null
  return (
    <div className="control-metrics">
      <div><span>{t('Задачи')}</span><strong>{formatNumber(running)} / {formatNumber(summary.taskCount)}</strong></div>
      {showModel && <div><span>{t('Модель')}</span><strong title={summary.modelName ?? undefined}>{summary.modelName ?? '—'}</strong>
        {summary.providerName && <small>{summary.providerName}</small>}</div>}
      <div><span>{t('Токены')}</span><strong title={t('Расход по доступным ответам модели')}>{input === null ? '—' : formatNumber(input)} ↓ · {output === null ? '—' : formatNumber(output)} ↑</strong></div>
      <div><span>{t('Стоимость')}</span><strong>{summary.costMicros === null ? '—' : '$' + (summary.costMicros / 1_000_000).toFixed(4)}</strong></div>
    </div>
  )
}
