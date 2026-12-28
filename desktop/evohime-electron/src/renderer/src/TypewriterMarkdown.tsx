import { useEffect, useMemo, useState } from 'react'
import { MarkdownMessage } from './MarkdownMessage'
import { translate, useAppLocale } from './i18n'

// Bounded presentation only: the complete answer is always available to copy
// and to task actions. Absolute receipt time prevents replay after remount.
const DURATION_MS = 850
const TICK_MS = 40

export function TypewriterMarkdown({ text, startedAt, onFrame }: {
  readonly text: string
  readonly startedAt?: number | undefined
  readonly onFrame?: (() => void) | undefined
}): React.JSX.Element {
  useAppLocale()
  const characters = useMemo(() => Array.from(text), [text])
  const [now, setNow] = useState(Date.now)
  const [skipped, setSkipped] = useState(false)
  const [reducedMotion, setReducedMotion] = useState(() => window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false)
  const elapsed = startedAt === undefined ? DURATION_MS : Math.max(0, Math.max(now, Date.now()) - startedAt)
  const complete = skipped || reducedMotion || elapsed >= DURATION_MS || characters.length === 0
  useEffect(() => {
    const media = window.matchMedia?.('(prefers-reduced-motion: reduce)')
    if (!media) return
    const changed = () => setReducedMotion(media.matches)
    media.addEventListener?.('change', changed)
    return () => media.removeEventListener?.('change', changed)
  }, [])
  useEffect(() => {
    if (complete) return
    const timer = window.setInterval(() => setNow(Date.now()), TICK_MS)
    return () => window.clearInterval(timer)
  }, [complete])
  useEffect(() => {
    if (startedAt !== undefined) onFrame?.()
  }, [now, startedAt, complete, onFrame])
  if (complete) return <MarkdownMessage text={text} />
  const count = Math.max(1, Math.ceil(characters.length * elapsed / DURATION_MS))
  return <div className="chat-typewriter">
    <span className="chat-typewriter__text" aria-hidden="true">{characters.slice(0, count).join('')}</span>
    <button type="button" className="chat-typewriter__skip" onClick={() => setSkipped(true)}>{translate('Показать полностью')}</button>
  </div>
}
