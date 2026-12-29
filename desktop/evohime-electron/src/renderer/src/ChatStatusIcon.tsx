import { useT } from './i18n'
import './chat-status-icon.css'

export type ChatStatusKind = 'running' | 'queued' | 'failed' | 'completed'

const descriptions: Record<ChatStatusKind, string> = {
  running: 'Агент работает',
  queued: 'В очереди',
  failed: 'Ошибка',
  completed: 'Есть завершённые задачи'
}

/** Only durable activity states reach this component. Unread remains separate. */
export function ChatStatusIcon({ status }: { readonly status: ChatStatusKind }): React.JSX.Element {
  const t = useT()
  const label = t(descriptions[status])
  return (
    <span role="img" title={label} aria-label={label} className={`chat-status-icon chat-status-icon--${status}`}>
      <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" focusable="false">
        {status === 'running' && <>
          <path className="chat-status-icon__bar" d="M4 8v4" />
          <path className="chat-status-icon__bar" d="M8 4v12" />
          <path className="chat-status-icon__bar" d="M12 6v8" />
          <path className="chat-status-icon__bar" d="M16 8v4" />
        </>}
        {status === 'queued' && <>
          <path d="M5 3.5h10M5 16.5h10M6.5 3.7v2.1a4 4 0 0 0 2.2 3.5l1.3.7-1.3.7a4 4 0 0 0-2.2 3.5v2.1M13.5 3.7v2.1a4 4 0 0 1-2.2 3.5l-1.3.7 1.3.7a4 4 0 0 1 2.2 3.5v2.1" />
          <path className="chat-status-icon__sand" d="M8.2 14.8h3.6" />
        </>}
        {status === 'failed' && <>
          <circle cx="10" cy="10" r="7" />
          <path d="M10 6.5v4.2" />
          <circle cx="10" cy="13.5" r=".7" fill="currentColor" stroke="none" />
        </>}
        {status === 'completed' && <>
          <circle cx="10" cy="10" r="7" />
          <path d="m6.8 10 2.1 2.2 4.3-4.5" />
        </>}
      </svg>
    </span>
  )
}
