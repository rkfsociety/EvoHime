import type { ReactNode } from 'react'
import { useT } from './i18n'

/** Shared heading for the observation controls. */
export function ObservationHeading({ title, description, status, active, icon }: {
  title: string
  description: string
  status: string
  active: boolean
  icon: 'activity' | 'local'
}): React.JSX.Element {
  const t = useT()
  return <header className="observation-card__header">
    <span className="observation-card__icon" aria-hidden="true">
      {icon === 'activity'
        ? <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round"><rect x="3" y="4" width="18" height="13" rx="2" /><path d="M8 21h8M12 17v4M7 11h3l2-4 3 7 2-3" /></svg>
        : <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round"><path d="M3 8a2 2 0 0 1 2-2h5l2 2h7a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /><path d="M8 13h8M8 16h5" /></svg>}
    </span>
    <div className="observation-card__intro"><h3>{t(title)}</h3><p>{t(description)}</p></div>
    <span className={'observation-status' + (active ? ' observation-status--active' : '')} role="status">{t(status)}</span>
  </header>
}

/** Groups a form control with its visible label. */
export function ObservationField({ label, children }: { label: string; children: ReactNode }): React.JSX.Element {
  const t = useT()
  return <label className="observation-field"><span>{t(label)}</span>{children}</label>
}
