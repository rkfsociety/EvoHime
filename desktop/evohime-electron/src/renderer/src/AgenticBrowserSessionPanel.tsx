import { translate } from './i18n'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useShellApi } from './shell-api'

type Projection = {
  owner_scope?: string | undefined; session_id?: string | undefined; state?: string | undefined; revision?: number | undefined
  control_owner?: 'agent' | 'human' | undefined; url?: string | undefined
  error_code?: string | undefined; operation?: { preview_jpeg?: string } | undefined
}

export const DRAFT_BROWSER_OWNER = '__eva_browser_draft__'

type Action = 'status' | 'create' | 'navigate' | 'back' | 'forward' | 'reload' | 'takeControl' | 'returnControl' | 'close' | 'adopt'

export function projectBrowserPreview(payload: string, owner: string, requestId: string): Projection | null {
  try {
    const value = JSON.parse(payload) as { request_id?: string; projection_json?: Projection; status?: string; error_code?: string }
    const result = value.projection_json
    if (value.request_id !== requestId || result?.owner_scope !== owner) return null
    if (value.status !== 'ok') return { owner_scope: owner, error_code: value.error_code ?? 'browser_error' }
    const image = result.operation?.preview_jpeg
    let safeUrl: string | undefined
    if (typeof result.url === 'string') {
      const url = new URL(result.url)
      if (['http:', 'https:'].includes(url.protocol) && !url.username && !url.password) {
        url.search = ''
        url.hash = ''
        safeUrl = url.toString()
      }
    }
    return {
      owner_scope: owner,
      session_id: typeof result.session_id === 'string' ? result.session_id : undefined,
      state: result.state,
      revision: Number.isSafeInteger(result.revision) && (result.revision ?? -1) >= 0 ? result.revision : undefined,
      control_owner: result.control_owner === 'human' || result.control_owner === 'agent' ? result.control_owner : undefined,
      url: safeUrl,
      operation: typeof image === 'string' && image.length <= 256 * 1024 && /^[A-Za-z0-9+/=]+$/.test(image)
        ? { preview_jpeg: image } : undefined
    }
  } catch { return null }
}

/** Live, bounded preview only. All browsing effects remain in the Core worker. */
export function AgenticBrowserSessionPanel({ onClose, chatId, workspace = null, onChatOpened }: {
  readonly onClose: () => void
  readonly chatId: string | null
  readonly workspace?: string | null
  readonly onChatOpened?: (chatId: string) => void
}) {
  const ownerScope = chatId ?? DRAFT_BROWSER_OWNER
  const api = useShellApi()
  const [projection, setProjection] = useState<Projection | null>(null)
  const [address, setAddress] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const latest = useRef<Projection | null>(null)
  const pending = useRef<{ id: string; action: Action; time: number; owner: string; sessionId?: string | undefined } | null>(null)
  const stagedChat = useRef<{ id: string; workspace: string | null } | null>(null)
  const onChatOpenedRef = useRef(onChatOpened)
  onChatOpenedRef.current = onChatOpened
  const active = useRef(true)

  const send = useCallback(async (action: Action, url?: string) => {
    if (!api || !active.current) return
    if (pending.current && (action === 'status' || pending.current.action !== 'status')) return
    const id = crypto.randomUUID()
    const common = { requestId: id, ownerScope, idempotencyKey: id }
    const current = latest.current
    if (action !== 'status' && action !== 'create' && (!current?.session_id || current.revision === undefined)) return
    pending.current = { id, action, time: Date.now(), owner: ownerScope }
    if (action !== 'status') { setBusy(true); setError(null) }
    const bound = { ...common, sessionId: current?.session_id ?? '', expectedRevision: current?.revision ?? 0 }
    try {
      if (action === 'adopt') {
        if (chatId || current?.control_owner !== 'human' || !current.url) throw new Error('not_available')
        let target = stagedChat.current?.workspace === workspace ? stagedChat.current.id : null
        if (!target) {
          const created = await api.invoke('chat.create', { workspacePath: workspace })
          if (!created.ok || !created.value) throw new Error('chat_create_failed')
          target = created.value.id
          stagedChat.current = { id: target, workspace }
        }
        if (!active.current || pending.current?.id !== id) return
        pending.current = { id, action, time: Date.now(), owner: target, sessionId: current.session_id }
        const accepted = await api.invoke('agenticBrowserSession.adopt', { ...bound, ownerScope: target })
        if (!accepted.ok || !accepted.value.accepted) throw new Error('not_accepted')
        return
      }
      const result = action === 'status' ? await api.invoke('agenticBrowserSession.status', common) :
        action === 'create' ? await api.invoke('agenticBrowserSession.create', common) :
        action === 'navigate' ? await api.invoke('agenticBrowserSession.navigate', { ...bound, url: url ?? '' }) :
        action === 'back' ? await api.invoke('agenticBrowserSession.back', bound) :
        action === 'forward' ? await api.invoke('agenticBrowserSession.forward', bound) :
        action === 'reload' ? await api.invoke('agenticBrowserSession.reload', bound) :
        action === 'takeControl' ? await api.invoke('agenticBrowserSession.takeControl', bound) :
        action === 'returnControl' ? await api.invoke('agenticBrowserSession.returnControl', bound) :
        await api.invoke('agenticBrowserSession.close', bound)
      if (!result.ok || !result.value.accepted) throw new Error('not_accepted')
    } catch {
      if (active.current && pending.current?.id === id) {
        pending.current = null
        setBusy(false)
        setError(translate('Не удалось получить состояние браузера'))
      }
    }
  }, [api, chatId, ownerScope, workspace])

  useEffect(() => {
    active.current = true
    if (!api) return
    const unsubscribe = api.subscribe(event => {
      if (event.kind !== 'core-event' || event.event.eventType !== 'agentic_browser_session.result') return
      const request = pending.current
      if (!request) return
      const result = projectBrowserPreview(event.event.payload, request.owner, request.id)
      if (!result) return
      pending.current = null
      setBusy(false)
      if (result.error_code) {
        if (result.error_code !== 'browser_busy') setError(translate('Действие браузера не выполнено. Обновите состояние.'))
        return
      }
      if (request.action === 'adopt') {
        if (result.session_id !== request.sessionId || result.control_owner !== 'agent') {
          setError(translate('Действие браузера не выполнено. Обновите состояние.'))
          return
        }
        stagedChat.current = null
        onChatOpenedRef.current?.(request.owner)
        return
      }
      if (request.action !== 'status') setError(null)
      // No previous chat or previous session image may remain visible.
      const previous = latest.current
      if (!result.operation && request.action !== 'status' && previous?.session_id === result.session_id && previous?.revision === result.revision) {
        result.operation = previous?.operation
      }
      latest.current = result
      setProjection(result)
    })
    void send('status')
    const timer = window.setInterval(() => {
      if (pending.current && Date.now() - pending.current.time >= 45_000) {
        pending.current = null
        setBusy(false)
        setError(translate('Не удалось получить состояние браузера'))
      }
      void send('status')
    }, 2_500)
    return () => { active.current = false; unsubscribe(); window.clearInterval(timer); pending.current = null }
  }, [api, send])

  const open = !!projection?.session_id && projection.state !== 'closed'
  const human = projection?.control_owner === 'human'
  const image = projection?.operation?.preview_jpeg
  return <section className="panel browser-session-panel" aria-label={translate('Браузер Евы')}>
    <div className="panel__header">
      <div><h2>{translate('Браузер Евы')}</h2><span>{translate(open ? human ? 'Навигация пользователя' : 'Управление у Евы' : 'Отдельная безопасная вкладка')}</span></div>
      <button type="button" onClick={onClose}>{translate('Скрыть')}</button>
    </div>
    <>
      {!open ? <button type="button" disabled={busy} onClick={() => void send('create')}>{translate('Открыть браузер')}</button> : <>
        <div className="browser-session-toolbar" role="group" aria-label={translate('Навигация браузера')}>
          <button type="button" disabled={busy || !human} onClick={() => void send('back')} aria-label={translate('Назад')}>←</button>
          <button type="button" disabled={busy || !human} onClick={() => void send('forward')} aria-label={translate('Вперёд')}>→</button>
          <button type="button" disabled={busy || !human} onClick={() => void send('reload')} aria-label={translate('Обновить страницу')}>↻</button>
          <input type="url" aria-label={translate('Адрес страницы')} placeholder="https://example.com" disabled={!human || busy}
            value={human ? address ?? projection?.url ?? '' : projection?.url ?? ''}
            onChange={event => setAddress(event.target.value)} onKeyDown={event => { if (event.key === 'Enter' && (address ?? '').trim()) { void send('navigate', (address ?? '').trim()); setAddress(null) } }} />
          <button type="button" disabled={busy || !human || !(address ?? '').trim()} onClick={() => { void send('navigate', (address ?? '').trim()); setAddress(null) }}>{translate('Перейти')}</button>
        </div>
        <div className="browser-session-preview">
          {image ? <img src={'data:image/jpeg;base64,' + image} alt={translate('Предпросмотр открытой страницы')} /> : <p>{translate('Страница ещё не открыта')}</p>}
        </div>
        <div className="browser-session-toolbar">
          {!chatId ? <button type="button" disabled={busy || !human || !projection?.url || !onChatOpened} onClick={() => void send('adopt')}>{translate('Передать открытую вкладку Еве')}</button> :
          <button type="button" disabled={busy} onClick={() => void send(human ? 'returnControl' : 'takeControl')}>{translate(human ? 'Передать управление Еве' : 'Приостановить управление Евы')}</button>}
          <button type="button" disabled={busy} onClick={() => void send('close')}>{translate('Закрыть вкладку')}</button>
        </div>
      </>}
      <p className="browser-session-caption">{translate(chatId ? 'Предпросмотр без управления мышью ПК. Попросите Еву выполнить действия в чате.' : 'Откройте страницу, затем передайте эту вкладку Еве, чтобы начать чат с ней.')}</p>
      {error && <p role="alert">{error}</p>}
      {busy && <p role="status">{translate('Выполняется действие браузера…')}</p>}
    </>
  </section>
}
