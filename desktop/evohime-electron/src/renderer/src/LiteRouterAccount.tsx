import { useEffect, useRef, useState } from 'react'
import type { ConnectionState, CoreEvent, LiteRouterKeySummary, ProviderSummary } from '@shared/api'
import { useProviderState } from './provider-state'
import { useShellApi } from './shell-api'
import { translate, formatDateTime, formatNumber } from './i18n'

type RecordValue = Record<string, unknown>
const EMPTY_KEYS: readonly LiteRouterKeySummary[] = []

function record(value: unknown): RecordValue {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as RecordValue : {}
}

function number(value: unknown): string {
  return typeof value === 'number' && Number.isFinite(value) ? formatNumber(value) : '—'
}

function date(value: unknown): string {
  if (typeof value !== 'string') return '—'
  const time = Date.parse(value)
  return Number.isFinite(time) ? formatDateTime(time) : '—'
}

function text(value: unknown): string {
  return typeof value === 'string' && value.trim().length > 0 ? value : '—'
}

function dayTime(value: unknown): number | null {
  if (typeof value !== 'string' || value.length < 10) return null
  const time = Date.parse(`${value.slice(0, 10)}T00:00:00Z`)
  return Number.isFinite(time) ? time : null
}

const COUNTER_KEYS = [
  'requests',
  'successful',
  'input_tokens',
  'output_tokens',
  'cached_tokens',
  'reasoning_tokens',
  'credits',
  'total'
] as const

/** Sums day/model counters inside the selected usage window. */
export function accountUsageTotals(
  usage: RecordValue,
  rangeDays: number
): Record<string, number> {
  const daily = Array.isArray(usage['daily']) ? usage['daily'].map(record) : []
  if (daily.length === 0) {
    const total = record(usage['total'])
    const result: Record<string, number> = {}
    for (const key of COUNTER_KEYS) {
      const value = total[key]
      if (typeof value === 'number' && Number.isFinite(value)) result[key] = value
    }
    return result
  }
  const end = dayTime(usage['end'])
  const times = daily.map((day) => dayTime(day['date'])).filter((value): value is number => value !== null)
  const reference = end ?? (times.length > 0 ? Math.max(...times) : null)
  const cutoff = reference === null ? null : reference - (Math.max(1, rangeDays) - 1) * 86_400_000
  const result: Record<string, number> = {}
  for (const day of daily) {
    const time = dayTime(day['date'])
    if (cutoff !== null && time !== null && time < cutoff) continue
    for (const key of COUNTER_KEYS) {
      const value = day[key]
      if (typeof value === 'number' && Number.isFinite(value)) {
        result[key] = (result[key] ?? 0) + value
      }
    }
  }
  return result
}

/** Maps a named key to the Core route override for its account snapshot. */
export function accountRouteFor(
  summary: ProviderSummary | null,
  key: LiteRouterKeySummary
): string {
  if (!key.selected) return `literouter-key-${key.id}`
  return summary?.provider === 'literouter' ? '' : 'literouter'
}

/** Display-only quota values; absent or inconsistent numbers stay unknown. */
export function quotaValues(raw: unknown) {
  const window = record(raw)
  const nonnegative = (value: unknown) => typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : null
  const limit = nonnegative(window['limit'])
  let used = nonnegative(window['used'])
  let remaining = nonnegative(window['remaining'])
  if (limit !== null) {
    if (used === null && remaining !== null && remaining <= limit) used = limit - remaining
    if (remaining === null && used !== null && used <= limit) remaining = limit - used
  }
  const consistent = limit === null || used === null || remaining === null || Math.abs(used + remaining - limit) < 0.000001 * Math.max(1, limit)
  const ratio = consistent && limit !== null && limit > 0 && used !== null && used <= limit ? used / limit : null
  return { limit, used, remaining, ratio, reset: date(window['frees_at'] ?? window['resets_at']) }
}

function windowRow(label: string, raw: unknown, key: string): React.JSX.Element | null {
  const window = record(raw)
  if (Object.keys(window).length === 0) return null
  const quota = quotaValues(window)
  const remaining = `${translate('Осталось')}: ${number(quota.remaining)} / ${number(quota.limit)}`
  return (
    <div className="provider-form__account-window" key={key}>
      <div className="provider-form__quota-heading"><strong>{label}</strong><span>{remaining}</span></div>
      {quota.ratio !== null ? (
        <progress className="provider-form__quota-bar" aria-label={label} max={1} value={quota.ratio} />
      ) : <div className="provider-form__quota-bar--unknown" aria-hidden="true" />}
      <div className="provider-form__quota-heading provider-form__hint">
        <span>{translate('Использовано')}: {number(quota.used)}</span>
        <span>{translate('Восстановление')}: {quota.reset}</span>
      </div>
    </div>
  )
}

/** Displays the Core's read-only account projection. Key management stays in settings. */
export function LiteRouterAccount({ connection, events, revision = 0, showKey = true }: { connection: ConnectionState; events: readonly CoreEvent[]; revision?: number; showKey?: boolean }): React.JSX.Element {
  const api = useShellApi()
  const { summary } = useProviderState()
  const namedKeys: readonly LiteRouterKeySummary[] = summary?.liteRouterKeys ?? EMPTY_KEYS
  const selectedKey = namedKeys.find((key) => key.selected) ?? namedKeys[0]
  const keyId = selectedKey?.id ?? ''
  const routeId = selectedKey ? accountRouteFor(summary, selectedKey) : ''
  const activeModel = summary?.profiles?.literouter?.model ?? ''
  const summaryReady = summary !== null
  const [refreshTick, setRefreshTick] = useState(0)
  const previousRefreshTick = useRef(0)
  const [now, setNow] = useState(Date.now)
  const [data, setData] = useState<RecordValue>({})
  const [loading, setLoading] = useState(false)
  const previousKey = useRef<string | null>(null)
  const previousAccountEvent = useRef<CoreEvent | undefined>(undefined)
  const previousRevision = useRef(revision)
  const accountEvent = events.find((item) => {
    if (item.eventType !== 'literouter.account') return false
    try {
      const parsed = record(JSON.parse(item.payload))
      if (parsed['cached_only'] === true) return false
      if (typeof parsed['requested_route'] === 'string' && parsed['requested_route'] !== routeId) return false
      if (selectedKey?.credentialBinding && parsed['credential_binding'] !== undefined
        && parsed['credential_binding'] !== selectedKey.credentialBinding) return false
      if (Array.isArray(parsed['keys']) && selectedKey && namedKeys.some((key) =>
        !key.selected && !(parsed['keys'] as unknown[]).includes(`literouter-key-${key.id}`))) return false
      return true
    } catch { return true }
  })

  useEffect(() => {
    if ((previousKey.current && previousKey.current !== keyId) || previousRevision.current !== revision || (previousKey.current === null && revision > 0)) {
      setData({})
      previousAccountEvent.current = accountEvent
    }
    if (keyId) previousKey.current = keyId
    previousRevision.current = revision
  }, [keyId, revision, accountEvent])

  useEffect(() => {
    if (!accountEvent || previousAccountEvent.current === accountEvent) return
    previousAccountEvent.current = accountEvent
    try {
      const parsed = record(JSON.parse(accountEvent.payload))
      if (typeof parsed['requested_route'] === 'string' && parsed['requested_route'] !== routeId) return
      if (selectedKey?.credentialBinding && parsed['credential_binding'] !== undefined
        && parsed['credential_binding'] !== selectedKey.credentialBinding) return
      // A late snapshot for another selected key lists a different collection of named routes.
      if (Array.isArray(parsed['keys']) && selectedKey && namedKeys.some((key) =>
        !key.selected && !(parsed['keys'] as unknown[]).includes(`literouter-key-${key.id}`))) return
      setData(parsed['snapshot'] !== undefined || parsed['error'] !== undefined ? parsed : { snapshot: parsed })
    } catch {
      setData({ error: 'invalid_response' })
    }
    setLoading(false)
  }, [accountEvent, namedKeys, selectedKey, routeId])

  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 15_000)
    return () => window.clearInterval(timer)
  }, [])

  useEffect(() => {
    if (!api || connection !== 'connected' || !summaryReady || !keyId) return
    const manual = previousRefreshTick.current !== refreshTick
    previousRefreshTick.current = refreshTick
    let pending = false
    const refresh = (force = false) => {
      if (document.visibilityState === 'hidden' || pending) return
      pending = true
      if (force) setLoading(true)
      void api.invoke('core.listModelCatalog', {
        mode: force ? 'literouter_account_refresh' : 'literouter_account',
        ...(routeId.length > 0 ? { profile: routeId } : {})
      }).then((result) => {
        if (!result.ok) {
          setLoading(false)
          setData((old) => ({ ...old, error: 'account_unavailable' }))
        }
      }).catch(() => {
        setLoading(false)
        setData((old) => ({ ...old, error: 'account_unavailable' }))
      }).finally(() => { pending = false })
    }
    refresh(manual)
    const timer = window.setInterval(() => refresh(), CHAT_QUOTA_REFRESH_MS)
    const visible = () => refresh()
    document.addEventListener('visibilitychange', visible)
    return () => {
      window.clearInterval(timer)
      document.removeEventListener('visibilitychange', visible)
    }
  }, [api, connection, routeId, keyId, refreshTick, revision, summaryReady])

  const snapshot = record(data['snapshot'])
  const balance = record(snapshot['balance'])
  const hasBalance = Object.keys(balance).length > 0
  const failed = typeof data['error'] === 'string' || typeof snapshot['balance_error'] === 'string'
  const stale = failed || connection !== 'connected' || (hasBalance && !accountSnapshotFresh(snapshot, now))
  const status = connection !== 'connected' ? 'Нет подключения' : hasBalance && stale ? 'Данные устарели'
    : loading ? 'Загрузка…' : hasBalance ? 'Подключено'
    : failed ? 'Не удалось получить данные' : 'Нет данных'
  const free = record(balance['free'])
  const daily = record(balance['daily'])
  const key = record(balance['key'])
  const model = Array.isArray(free['per_model'])
    ? free['per_model'].map(record).find((row) => (row['model'] ?? row['id']) === activeModel)
    : undefined
  const keyWindow = { limit: key['daily_limit'], used: key['daily_used'], resets_at: key['resets_at'] }
  const keyName = selectedKey?.name.trim() || (selectedKey ? `${translate('Ключ')} ${namedKeys.indexOf(selectedKey) + 1}` : '—')

  return (
    <section className="provider-form__account" aria-label={translate('Аккаунт LiteRouter')}>
      <div className="provider-form__account-head">
        <div>
          <h3>LiteRouter · {translate('Аккаунт')}</h3>
          <p role="status" title={accountSnapshotTime(snapshot)} className={stale || failed ? 'provider-form__account-stale' : 'provider-form__hint'}>{translate(status)}</p>
        </div>
        <button type="button" disabled={loading || connection !== 'connected'} onClick={() => setRefreshTick((value) => value + 1)}>{translate('Обновить')}</button>
      </div>
      <dl className="provider-form__account-summary">
        {showKey ? <div><dt>{translate('Активный ключ')}</dt><dd>{keyName}</dd></div> : null}
        <div><dt>{translate('Тариф')}</dt><dd>{text(balance['plan'])}</dd></div>
        <div><dt>{translate('Доступные кредиты')}</dt><dd>{number(balance['spendable'])}</dd></div>
      </dl>
      {hasBalance ? (
        <article className="provider-form__account-card">
          <h4>{translate('Лимиты')}</h4>
          {windowRow(translate('Дневные кредиты'), daily, 'daily')}
          {typeof key['daily_limit'] === 'number' && key['daily_limit'] > 0 ? windowRow(translate('Дневной лимит ключа'), keyWindow, 'key') : null}
          {windowRow(translate('Бесплатные · час'), free['hourly'], 'hourly')}
          {windowRow(translate('Бесплатные · 4 часа'), free['four_hour'], 'four_hour')}
          {model ? <>
            <h4 className="provider-form__quota-model">{activeModel}</h4>
            {windowRow(translate('Час'), model['hourly'], 'model-hourly')}
            {windowRow(translate('4 часа'), model['four_hour'], 'model-four-hour')}
          </> : null}
        </article>
      ) : null}
      <div className="provider-form__account-links">
        <button type="button" onClick={() => { void api?.openExternal('https://literouter.com/api_dashboard.php') }}>{translate('Личный кабинет')}</button>
      </div>
    </section>
  )
}


// Poll more frequently than the Core's one-minute account cache, so a poll
// just before cache expiry cannot postpone the next update for a full minute.
const CHAT_QUOTA_REFRESH_MS = 15_000
const CHAT_QUOTA_STALE_MS = 120_000

function accountSnapshotTime(snapshot: RecordValue): string {
  const at = record(snapshot['balance'])['at']
  if (typeof at === 'string' && Number.isFinite(Date.parse(at))) return formatDateTime(Date.parse(at))
  const fetchedAt = snapshot['fetched_at_ms']
  return typeof fetchedAt === 'number' && Number.isFinite(fetchedAt) ? formatDateTime(fetchedAt) : '—'
}

function accountSnapshotFresh(snapshot: RecordValue, now: number): boolean {
  const fetchedAt = snapshot['fetched_at_ms']
  const providerAt = record(snapshot['balance'])['at']
  const observedAt = typeof providerAt === 'string' ? Date.parse(providerAt) : NaN
  const freshTime = (time: number) => Number.isFinite(time) && time <= now + 30_000 && now - time <= CHAT_QUOTA_STALE_MS
  return typeof fetchedAt === 'number' && freshTime(fetchedAt)
    && (!Number.isFinite(observedAt) || freshTime(observedAt))
    && snapshot['stale'] !== true && typeof snapshot['balance_error'] !== 'string'
}

/** Account snapshots are accepted only for the chosen route and the current named-key set. */
export function chatQuotaSnapshot(events: readonly CoreEvent[], summary: ProviderSummary | null): RecordValue {
  const keys = summary?.liteRouterKeys ?? EMPTY_KEYS
  const selected = keys.find(key => key.selected)
  if (!selected?.credentialBinding || summary?.profiles?.literouter?.configured !== true) return {}
  const requestedRoute = accountRouteFor(summary, selected)
  const expectedAliases = keys.filter(key => !key.selected).map(key => `literouter-key-${key.id}`).sort().join('\n')
  for (const event of events) {
    if (event.eventType !== 'literouter.account') continue
    try {
      const parsed = record(JSON.parse(event.payload))
      if (parsed['requested_route'] !== requestedRoute || parsed['credential_binding'] !== selected.credentialBinding || !Array.isArray(parsed['keys'])) continue
      const aliases = (parsed['keys'] as unknown[])
        .filter((key): key is string => typeof key === 'string' && key.startsWith('literouter-key-'))
        .sort().join('\n')
      if (aliases !== expectedAliases) continue
      if (typeof parsed['error'] === 'string') return { error: parsed['error'] }
      const route = parsed['route']
      if (typeof route !== 'string' || route.length === 0 || !parsed['keys'].includes(route)) continue
      if (requestedRoute !== '' ? route !== requestedRoute : route.startsWith('literouter-key-') || route === 'hive' || route === 'hive_fallback') continue
      return record(parsed['snapshot'])
    } catch { /* malformed or legacy snapshots never supply current quota facts */ }
  }
  return {}
}

function chatQuotaWindow(raw: unknown) {
  const quota = quotaValues(raw)
  if (quota.limit !== null && (quota.remaining !== null && quota.remaining > quota.limit
    || quota.used !== null && quota.used > quota.limit
    || quota.used !== null && quota.remaining !== null
      && Math.abs(quota.used + quota.remaining - quota.limit) >= 0.000001 * Math.max(1, quota.limit))) {
    return { ...quota, remaining: null, ratio: null }
  }
  return quota
}

/** Read-only, compact quota strip using the same account observer as settings.
 * It never generates model requests, guesses quotas, or presents model windows as account windows.
 */
export function LiteRouterChatQuota({ connection, events, summary, model, running }: {
  readonly connection: ConnectionState
  readonly events: readonly CoreEvent[]
  readonly summary: ProviderSummary | null
  readonly model: string
  readonly running: boolean
}): React.JSX.Element {
  const api = useShellApi()
  const selectedKey = summary?.liteRouterKeys?.find(key => key.selected)
  const keyId = selectedKey?.id ?? ''
  const routeId = selectedKey ? accountRouteFor(summary, selectedKey) : ''
  const configured = summary?.profiles?.literouter?.configured === true
  const credentialBinding = selectedKey?.credentialBinding ?? ''
  const [now, setNow] = useState(Date.now)
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 30_000)
    return () => window.clearInterval(timer)
  }, [])
  useEffect(() => {
    // Official balance/usage endpoints are read-only and cached by Core for
    // one minute. Refresh during execution as well; the executing router may
    // use a different process cache, so cache-only polling can freeze quotas.
    if (!api || connection !== 'connected' || !configured || !keyId || !credentialBinding) return
    let pending = false
    const refresh = () => {
      if (document.visibilityState === 'hidden' || pending) return
      pending = true
      void api.invoke('core.listModelCatalog', {
        mode: 'literouter_account',
        ...(routeId ? { profile: routeId } : {})
      }).catch(() => undefined).finally(() => { pending = false })
    }
    refresh()
    const timer = window.setInterval(refresh, CHAT_QUOTA_REFRESH_MS)
    document.addEventListener('visibilitychange', refresh)
    return () => {
      window.clearInterval(timer)
      document.removeEventListener('visibilitychange', refresh)
    }
  }, [api, connection, configured, keyId, routeId, credentialBinding, running])

  const snapshot = chatQuotaSnapshot(events, summary)
  const fresh = connection === 'connected' && accountSnapshotFresh(snapshot, now)
  const balance = record(snapshot['balance'])
  const free = record(balance['free'])
  const selectedModel = Array.isArray(free['per_model'])
    ? free['per_model'].map(record).find(row => (row['model'] ?? row['id']) === model)
    : undefined
  const rows: { label: string; raw: unknown }[] = []
  if (model.endsWith(':free')) {
    rows.push({ label: 'Бесплатные · час', raw: free['hourly'] }, { label: 'Бесплатные · 4 часа', raw: free['four_hour'] })
    if (selectedModel) {
      rows.push({ label: 'Модель · час', raw: selectedModel['hourly'] }, { label: 'Модель · 4 часа', raw: selectedModel['four_hour'] })
    }
  } else if (model.length > 0) {
    rows.push({ label: 'Дневные кредиты', raw: balance['daily'] })
  }
  const hasData = Object.keys(balance).length > 0
  return <section className="composer__literouter-quotas" aria-label={translate('Лимиты LiteRouter')}>
    {(rows[0]?.label !== 'Дневные кредиты' || !hasData || !fresh) && <span className="composer__quota-title">{translate('Лимиты LiteRouter')}</span>}
    {hasData && !fresh ? <span className="composer__quota-stale">{translate('Нет свежих данных')}</span>
      : !hasData || rows.length === 0 ? <span>{translate('Нет данных')}</span> : rows.map(({label,raw}) => {
      const quota = chatQuotaWindow(raw)
      const remaining = `${number(quota.remaining)} / ${number(quota.limit)}`
      const restore = `${translate('Восстановление')}: ${quota.reset}`
      return <span className="composer__quota-chip" key={label} title={quota.reset === '—' ? undefined : restore}>
        <span>{translate(label)}</span>
        <strong>{remaining}</strong>
      </span>
    })}
  </section>
}
