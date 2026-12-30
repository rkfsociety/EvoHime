import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import type { AntigravityProbeStatus } from '@shared/antigravity-probe'
import { useShellApi } from './shell-api'
import { translate } from './i18n'

/** Match the model picker’s fixed-viewport policy without importing its circular component dependency. */
export function antigravityCatalogPosition(rect: Pick<DOMRect, 'top' | 'bottom' | 'left'>, viewportWidth: number, viewportHeight: number): React.CSSProperties {
  const edge = 8, gap = 6
  const width = Math.min(360, Math.max(1, viewportWidth - edge * 2))
  const left = Math.max(edge, Math.min(rect.left, viewportWidth - edge - width))
  const above = Math.max(0, rect.top - gap - edge)
  const below = Math.max(0, viewportHeight - rect.bottom - gap - edge)
  const openAbove = above >= below || above >= 250
  return { left, width, maxHeight: Math.max(1, Math.min(560, openAbove ? above : below)),
    ...(openAbove ? { bottom: Math.max(edge, viewportHeight - rect.top + gap) } : { top: Math.max(edge, rect.bottom + gap) }) }
}

/** Inspection only. Never changes the active chat route or sends a model prompt. */
export function AntigravityCatalogPreview({ connected, contextKey }: {
  readonly connected: boolean
  readonly contextKey: string
}): React.JSX.Element {
  const api = useShellApi()
  const generation = useRef(0)
  const anchor = useRef<HTMLButtonElement>(null)
  const popup = useRef<HTMLDivElement>(null)
  const popupId = useId()
  const [open, setOpen] = useState(false)
  const [position, setPosition] = useState<React.CSSProperties | null>(null)
  const [status, setStatus] = useState<AntigravityProbeStatus | null>(null)
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState(false)
  const [draftModel, setDraftModel] = useState('')
  useEffect(() => {
    generation.current += 1
    setStatus(null); setBusy(false); setFailed(false); setDraftModel(''); setOpen(false); setPosition(null)
    return () => { generation.current += 1 }
  }, [api, connected, contextKey])
  useLayoutEffect(() => {
    if (!open) return
    const reposition = () => {
      if (anchor.current) setPosition(antigravityCatalogPosition(anchor.current.getBoundingClientRect(), window.innerWidth, window.innerHeight))
    }
    const dismiss = (event: PointerEvent) => {
      if (event.target instanceof Node && !anchor.current?.contains(event.target) && !popup.current?.contains(event.target)) setOpen(false)
    }
    const escape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') { setOpen(false); anchor.current?.focus() }
    }
    reposition()
    window.addEventListener('resize', reposition)
    window.addEventListener('scroll', reposition, true)
    document.addEventListener('pointerdown', dismiss)
    document.addEventListener('keydown', escape)
    return () => {
      window.removeEventListener('resize', reposition)
      window.removeEventListener('scroll', reposition, true)
      document.removeEventListener('pointerdown', dismiss)
      document.removeEventListener('keydown', escape)
    }
  }, [open])
  const probe = async () => {
    if (!api || !connected || busy) return
    const stamp = ++generation.current
    setBusy(true); setFailed(false); setStatus(null); setDraftModel('')
    try {
      const result = await api.invoke('core.antigravityProbe', {})
      if (stamp !== generation.current) return
      if (result.ok) setStatus(result.value)
      else setFailed(true)
    } catch {
      if (stamp === generation.current) setFailed(true)
    } finally {
      if (stamp === generation.current) setBusy(false)
    }
  }
  const selected = status?.models.find(model => model.id === draftModel)
  return (
    <div className="antigravity-catalog-preview">
      <button ref={anchor} type="button" className="antigravity-catalog-preview__toggle" aria-expanded={open} aria-controls={open ? popupId : undefined}
        onClick={() => setOpen(value => !value)}>Antigravity CLI</button>
      {open && position ? createPortal(
      <div ref={popup} id={popupId} className="antigravity-catalog-preview__body" style={position}>
        <small>{translate('Предпросмотр каталога: выбор ID ничего не запускает, не отправляет prompt и не меняет модель чата.')}</small>
        <button type="button" disabled={!connected || !api || busy} onClick={() => void probe()}>
          {translate(busy ? 'Проверяем Antigravity…' : 'Проверить и показать модели')}
        </button>
        {failed ? <small role="alert">{translate('Core не подтвердил проверку Antigravity.')}</small> : null}
        {status ? <>
          {status.installed || status.probe_error === 'not_installed' ? <small>{translate(status.installed ? 'Antigravity CLI найден' : 'Antigravity CLI не найден')}{status.cli_version ? ' · ' + status.cli_version : ''}</small> : null}
          {status.probe_error ? <small role="status">{translate(status.probe_error === 'busy' ? 'Проверка уже выполняется.' : status.probe_error === 'cleanup_unconfirmed' ? 'Завершение проверки не подтверждено; повторный запуск заблокирован.' : 'Проверка метаданных неполная.')}</small> : null}
          <section className="antigravity-execution-status" aria-label={translate('Статус нативного исполнения')}>
            <strong>{translate('Нативное исполнение (разовое подтверждение)')}</strong>
            <small role="status">{translate('Core сообщил: исполнение недоступно.')}</small>
            <small>{translate('Причина Core')}: <code>{status.execution_block_reason}</code></small>
            <small>{translate('Разовое native-authority подтверждение не запрашивается, пока Core не подтвердит готовность исполнителя.')}</small>
          </section>
          {status.models.length > 0 ? <label>
            {translate('Предпросмотр модели')}
            <select value={draftModel} onChange={event => setDraftModel(event.target.value)} aria-label={translate('Предпросмотр модели Antigravity')}>
              <option value="">{translate('Выберите модель для просмотра')}</option>
              {status.models.map(model => <option key={model.id} value={model.id}>{model.id}</option>)}
            </select>
          </label> : null}
          {selected ? <small>{translate('Полный точный ID CLI')}: <code className="antigravity-catalog-id" aria-label={translate('Полный точный ID CLI')}>{selected.id}</code></small> : null}
        </> : null}
      </div>, document.body) : null}
    </div>
  )
}
