import type { ChatSummarySnapshot } from './chat-summary'
import { formatNumber, useT } from './i18n'

/** Shared read-only metrics for the summary and workbench. */
export function ControlMetrics({ summary, showModel = true }: { readonly summary: ChatSummarySnapshot; readonly showModel?: boolean }): React.JSX.Element {
  const t = useT()
  const running = summary.tasks.filter(task => task.status === 'running').length
  return (
    <div className="control-metrics">
      <div><span>{t('Агенты')}</span><strong>{formatNumber(running)} / {formatNumber(summary.taskCount)}</strong></div>
      {showModel && <div><span>{t('Модель')}</span><strong title={summary.modelName ?? undefined}>{summary.modelName ?? '—'}</strong>
        {summary.providerName && <small>{summary.providerName}</small>}</div>}
      <div><span>{t('Токены')}</span><strong>{formatNumber(summary.inputTokens)} ↓ · {formatNumber(summary.outputTokens)} ↑</strong></div>
      <div><span>{t('Стоимость')}</span><strong>{summary.costMicros === null ? '—' : '$' + (summary.costMicros / 1_000_000).toFixed(4)}</strong></div>
    </div>
  )
}
