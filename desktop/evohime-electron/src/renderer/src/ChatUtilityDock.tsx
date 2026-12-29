import type { ReactNode } from 'react'

import { useT } from './i18n'
import { UiIcon } from './UiIcon'

export type ChatDockPanel = 'workbench' | 'browser' | 'context'

/** One persistent right rail; opening a destination never adds another column. */
export function ChatUtilityDock({ active, onToggle, contextControl, children }: {
  readonly active: ChatDockPanel | null
  readonly onToggle: (panel: ChatDockPanel) => void
  readonly contextControl: ReactNode
  readonly children: ReactNode
}): React.JSX.Element {
  const t = useT()
  return <aside className="conversation-side-panels" aria-label={t('Дополнительные панели')}>
    <div className="conversation-dock__rail" role="group" aria-label={t('Дополнительные панели')}>
      <button type="button" className="conversation-dock__button"
        aria-label={t('Рабочая панель')} title={t('Рабочая панель')}
        aria-expanded={active === 'workbench'} aria-controls={active === 'workbench' ? 'chat-utility-content' : undefined}
        onClick={() => onToggle('workbench')}>
        <UiIcon name="panel-right" size={18} />
      </button>
      <button type="button" className="conversation-dock__button"
        aria-label={t('Открыть браузер')} title={t('Открыть браузер')}
        aria-expanded={active === 'browser'} aria-controls={active === 'browser' ? 'chat-utility-content' : undefined}
        onClick={() => onToggle('browser')}>
        <UiIcon name="globe" size={18} />
      </button>
      {contextControl}
    </div>
    {active !== null ? <div id="chat-utility-content" className="conversation-dock__content">{children}</div> : null}
  </aside>
}
