import { type CSSProperties } from 'react'

import type { CoreEvent } from '@shared/api'

import { formatCachePercent, formatCompactTokens } from './context-analytics'
import { useAppLocale, useT } from './i18n'
import { useContextTelemetry, type ContextTelemetry } from './context-telemetry'
import { UiIcon } from './UiIcon'

export interface ContextIndicatorProps {
  readonly chatId: string | null
  readonly chatRevision?: number
  readonly selectedModel?: string | null
  readonly telemetry?: ContextTelemetry
  readonly events: readonly CoreEvent[]
  readonly open: boolean
  readonly onToggle: () => void
}

/**
 * Interactive top-bar context indicator. It derives the latest real context
 * window usage from Core events and updates as new model events arrive.
 */
export function ContextIndicator({
  chatId,
  chatRevision = 0,
  selectedModel,
  telemetry,
  events,
  open,
  onToggle
}: ContextIndicatorProps): React.JSX.Element {
  const t = useT()
  const locale = useAppLocale()
  const fallbackTelemetry = useContextTelemetry({chatId, chatRevision, selectedModel, events, enabled: telemetry === undefined, loadOlder: false})
  const { analytics } = telemetry ?? fallbackTelemetry
  const snapshot = analytics.latest
  const percent = snapshot?.percent ?? null
  const detail = snapshot
    ? [
        percent !== null ? `${percent}%` : null,
        snapshot.usedTokens !== null && snapshot.limitTokens !== null
          ? `${formatCompactTokens(snapshot.usedTokens, locale)} / ${formatCompactTokens(snapshot.limitTokens, locale)}`
          : null,
        snapshot.cachePercent !== null
          ? `${t('Кеш')} ${formatCachePercent(snapshot.cachePercent)}`
          : null
      ]
        .filter((part): part is string => part !== null)
        .join(' · ')
    : ''
  const tooltip = detail.length > 0 ? `${t('Контекст')}: ${detail} · ${t(snapshot?.source === 'actual' ? 'факт' : 'оценка')}` : t('Контекст')
  const ringStyle = { '--context-percent': `${percent ?? 0}%` } as unknown as CSSProperties

  return (
    <button
      type="button"
      className={`topbar__context${open ? ' topbar__context--active' : ''}`}
      aria-label={open ? t('Закрыть контекст') : t('Открыть контекст')}
      aria-pressed={open}
      title={tooltip}
      onClick={onToggle}
    >
      <span className="topbar__context-ring" style={ringStyle} aria-hidden="true">
        <span className="topbar__context-ring-core"><UiIcon name="pie-chart" size={12} /></span>
      </span>
      <span className="topbar__context-label">{t('Контекст')}</span>
      {percent !== null ? <span className="topbar__context-percent">{percent}%</span> : null}
    </button>
  )
}
