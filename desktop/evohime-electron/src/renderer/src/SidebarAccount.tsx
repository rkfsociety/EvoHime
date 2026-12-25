import { useT } from './i18n'
import { UiIcon } from './UiIcon'

interface SidebarAccountProps {
  readonly name: string | null
  readonly identityTooltip: string
  readonly settingsOpen: boolean
  readonly onOpenSettings: () => void
}

/** One direct Settings entry in both full and compact navigation. Identity is not a button. */
export function SidebarAccount({ name, identityTooltip, settingsOpen, onOpenSettings }: SidebarAccountProps): React.JSX.Element {
  const t = useT()
  const label = t('Настройки')

  return (
    <div className="account">
      <div className="account__identity">
        <span className="account__avatar" aria-hidden="true">{(name ?? '?').slice(0, 1).toUpperCase()}</span>
        <span className="account__copy">
          <span className="account__name" title={identityTooltip}>{name ?? '…'}</span>
        </span>
      </div>
      <button
        type="button"
        className="account__settings"
        aria-label={label}
        title={label}
        aria-haspopup="dialog"
        aria-current={settingsOpen ? 'page' : undefined}
        onClick={onOpenSettings}
      >
        <UiIcon name="settings" size={22} />
      </button>
    </div>
  )
}
