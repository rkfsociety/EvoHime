import { useEffect, useMemo, useState, type CSSProperties } from 'react'

import type { CoreEvent } from '@shared/api'

import { buildContextAnalytics, formatCachePercent, formatCompactTokens } from './context-analytics'
import { useAppLocale, useT } from './i18n'
import { useShellApi } from './shell-api'
import { UiIcon } from './UiIcon'

export interface ContextIndicatorProps {
  readonly chatId: string | null
  readonly chatRevision?: number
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
  events,
  open,
  onToggle
}: ContextIndicatorProps): React.JSX.Element {
  const api = useShellApi()
  const t = useT()
  const locale = useAppLocale()
  const [taskIds, setTaskIds] = useState<readonly string[] | null>(chatId === null ? null : [])

  useEffect(() => {
    if (chatId === null) {
      setTaskIds(null)
      return
    }
    setTaskIds([])
    if (!api) return
    let active = true
    void api
      .invoke('chat.open', { chatId })
      .then((outcome) => {
        if (active) setTaskIds(outcome.ok && outcome.value ? outcome.value.taskIds : [])
      })
      .catch(() => {
        if (active) setTaskIds([])
      })
    return () => {
      active = false
    }
  }, [api, chatId, chatRevision])

  const analytics = useMemo(() => buildContextAnalytics({ events, taskIds }), [events, taskIds])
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
  const tooltip = detail.length > 0 ? `${t('Контекст')}: ${detail}` : t('Контекст')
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
