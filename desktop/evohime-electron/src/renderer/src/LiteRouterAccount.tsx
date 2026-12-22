import { useEffect, useMemo, useState } from 'react'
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

function windowRow(
  label: string,
  raw: unknown,
  key: string
): React.JSX.Element | null {
  const window = record(raw)
  if (Object.keys(window).length === 0) return null
  return (
    <div className="provider-form__account-window" key={key}>
      <span>{translate(label)}</span>
      <strong>{number(window['remaining'])} / {number(window['limit'])}</strong>
      <span>{translate('Восстановление')}: {date(window['frees_at'] ?? window['resets_at'])}</span>
    </div>
  )
}

/** Displays the Core's read-only account projection. */
export function LiteRouterAccount({ connection, events }: { connection: ConnectionState; events: readonly CoreEvent[] }): React.JSX.Element {
  const api = useShellApi()
  const { summary } = useProviderState()
  const namedKeys: readonly LiteRouterKeySummary[] = summary?.liteRouterKeys ?? EMPTY_KEYS
  const defaultKeyId = namedKeys.find((key) => key.selected)?.id ?? namedKeys[0]?.id ?? ''
  const [selectedKeyId, setSelectedKeyId] = useState(defaultKeyId)
  const [rangeDays, setRangeDays] = useState<7 | 30>(30)
  const [refreshTick, setRefreshTick] = useState(0)
  const [data, setData] = useState<RecordValue>({})
  const [loading, setLoading] = useState(false)
  const accountEvent = events.find((item) => item.eventType === 'literouter.account')

  useEffect(() => {
    if (!namedKeys.some((key) => key.id === selectedKeyId)) setSelectedKeyId(defaultKeyId)
  }, [defaultKeyId, namedKeys, selectedKeyId])

  const selectedKey = namedKeys.find((key) => key.id === selectedKeyId)
  const routeId = selectedKey ? accountRouteFor(summary, selectedKey) : ''

  const refresh = () => {
    if (!api || connection !== 'connected') return
    setRefreshTick((value) => value + 1)
  }

  useEffect(() => {
    if (!accountEvent) return
    try {
      const parsed = record(JSON.parse(accountEvent.payload))
      setData(parsed['snapshot'] !== undefined || parsed['error'] !== undefined ? parsed : { snapshot: parsed })
    } catch {
      setData({ error: 'invalid_response' })
    }
    setLoading(false)
  }, [accountEvent])

  useEffect(() => {
    if (!api || connection !== 'connected') return
    setLoading(true)
    void api.invoke('core.listModelCatalog', {
      mode: 'literouter_account',
      ...(routeId.length > 0 ? { profile: routeId } : {})
    }).then((result) => {
      if (!result.ok) setLoading(false)
    }).catch(() => setLoading(false))
  }, [api, connection, routeId, refreshTick])

  const dataError = typeof data['error'] === 'string' ? data['error'] : null
  const snapshot = record(data['snapshot'])
  const balanceError = typeof snapshot['balance_error'] === 'string' ? snapshot['balance_error'] : null
  const balance = record(snapshot['balance'])
  const free = record(balance['free'])
  const daily = record(balance['daily'])
  const keyLimit = record(balance['key'])
  const usage = record(snapshot['usage'])
  const usageError = snapshot['usage_error']
  const totals = useMemo(() => accountUsageTotals(usage, rangeDays), [usage, rangeDays])
  const usageDays = Array.isArray(usage['daily']) ? usage['daily'].map(record) : []
  const perModel = Array.isArray(free['per_model']) ? free['per_model'].map(record) : []
  const fetchedMs = typeof snapshot['fetched_at_ms'] === 'number' ? snapshot['fetched_at_ms'] : null

  return (
    <section className="provider-form__account" aria-label={translate('Аккаунт LiteRouter')}>
      <div className="provider-form__account-head">
        <div>
          <h3>LiteRouter · {translate('Аккаунт')}</h3>
          <p className="provider-form__hint">{translate('Официальные данные баланса, квот и статистики обновляются не чаще раза в минуту.')}</p>
        </div>
        <button type="button" disabled={loading || connection !== 'connected'} onClick={refresh}>{translate('Обновить')}</button>
      </div>

      {namedKeys.length > 0 ? (
        <label htmlFor="literouter-account-key">
          {translate('Сохранённый ключ')}
          <select
            id="literouter-account-key"
            value={selectedKeyId}
            onChange={(event) => {
              setSelectedKeyId(event.target.value)
              setData({})
            }}
          >
            {namedKeys.map((key, index) => (
              <option key={key.id} value={key.id}>
                {key.name.trim().length > 0 ? key.name : `${translate('Ключ')} ${index + 1}`}
              </option>
            ))}
          </select>
        </label>
      ) : null}

      {loading ? <p role="status">{translate('Загрузка…')}</p> : null}
      {dataError !== null ? (
        <p role="status" className="provider-form__account-error">{translate('Не удалось получить данные')}: {dataError}</p>
      ) : null}

      {Object.keys(balance).length > 0 ? (
        <div className="provider-form__account-grid">
          <article className="provider-form__account-card">
            <h4>{translate('Тариф и кредиты')}</h4>
            {snapshot['stale'] === true ? (
              <p role="status" className="provider-form__account-stale">
                {translate('Данные устарели')} · {fetchedMs !== null ? date(new Date(fetchedMs).toISOString()) : '—'}
              </p>
            ) : null}
            {balanceError !== null ? (
              <p className="provider-form__account-error">{translate('Ошибка обновления баланса')}: {balanceError}</p>
            ) : null}
            <dl>
              <div><dt>{translate('Тариф')}</dt><dd>{text(balance['plan'])}{typeof balance['plan_billing'] === 'string' ? ` · ${balance['plan_billing']}` : ''}</dd></div>
              <div><dt>{translate('Действует до')}</dt><dd>{date(balance['plan_ends_at'])}</dd></div>
              <div><dt>{translate('Доступные кредиты')}</dt><dd>{number(balance['spendable'])}</dd></div>
              <div><dt>{translate('Постоянные кредиты')}</dt><dd>{number(balance['permanent_credit'])}</dd></div>
              <div><dt>{translate('Дневные кредиты')}</dt><dd>{number(daily['remaining'])} / {number(daily['limit'])} · {translate('сброс')} {date(daily['resets_at'])}</dd></div>
              <div><dt>{translate('Дневной лимит ключа')}</dt><dd>{number(keyLimit['daily_used'])} / {number(keyLimit['daily_limit'])}{typeof keyLimit['per_request_limit'] === 'number' ? ` · ${translate('за запрос')} ${number(keyLimit['per_request_limit'])}` : ''}</dd></div>
            </dl>
          </article>

          <article className="provider-form__account-card">
            <h4>{translate('Бесплатные окна')}</h4>
            {windowRow('Бесплатные · час', free['hourly'], 'hourly')}
            {windowRow('Бесплатные · 4 часа', free['four_hour'], 'four_hour')}
            {perModel.length === 0 ? <p className="provider-form__hint">{translate('Отдельных окон по моделям нет.')}</p> : null}
            {perModel.map((model, index) => (
              <div className="provider-form__account-model" key={`${text(model['model'] ?? model['id'])}-${index}`}>
                <strong>{text(model['model'] ?? model['id'])}</strong>
                {windowRow('Час', model['hourly'], 'hourly')}
                {windowRow('4 часа', model['four_hour'], 'four_hour')}
              </div>
            ))}
          </article>

          <article className="provider-form__account-card provider-form__account-card--wide">
            <div className="provider-form__account-usage-head">
              <h4>{translate('Статистика')}</h4>
              <div className="provider-form__account-range" role="group" aria-label={translate('Период статистики')}>
                <button type="button" aria-pressed={rangeDays === 7} onClick={() => setRangeDays(7)}>{translate('7 дней')}</button>
                <button type="button" aria-pressed={rangeDays === 30} onClick={() => setRangeDays(30)}>{translate('30 дней')}</button>
              </div>
            </div>
            {typeof usageError === 'string' ? (
              <p className="provider-form__account-error">{translate('Статистика недоступна')}: {usageError}</p>
            ) : Object.keys(usage).length === 0 ? (
              <p className="provider-form__hint">{translate('Статистика пока недоступна.')}</p>
            ) : (
              <>
                <p className="provider-form__hint">
                  {text(usage['start'])} — {text(usage['end'])} · {translate('запросов')} {number(totals['requests'])}
                  {typeof totals['successful'] === 'number' ? ` · ${translate('успешных')} ${number(totals['successful'])}` : ''}
                </p>
                <dl>
                  <div><dt>{translate('Токены')}</dt><dd>{number(totals['input_tokens'])} / {number(totals['output_tokens'])}</dd></div>
                  <div><dt>{translate('Кэш')}</dt><dd>{number(totals['cached_tokens'])}</dd></div>
                  <div><dt>{translate('Рассуждения')}</dt><dd>{number(totals['reasoning_tokens'])}</dd></div>
                  <div><dt>{translate('Кредиты')}</dt><dd>{number(totals['credits'])} · {translate('всего')} {number(totals['total'])}</dd></div>
                </dl>
                {usageDays.length > 0 ? (
                  <details>
                    <summary>{translate('Статистика по дням и моделям')}</summary>
                    {usageDays.map((day, index) => (
                      <div className="provider-form__account-day" key={`${text(day['date'])}-${index}`}>
                        <p><strong>{text(day['date'])}</strong> · {translate('запросов')} {number(day['requests'])} · {translate('токены')} {number(day['input_tokens'])} / {number(day['output_tokens'])} · {translate('кредиты')} {number(day['credits'])}</p>
                        {Array.isArray(day['models']) ? day['models'].map(record).map((model, modelIndex) => (
                          <p key={modelIndex} className="provider-form__account-model-row">
                            {text(model['model'] ?? model['id'])} · {translate('запросов')} {number(model['requests'])} · {translate('токены')} {number(model['input_tokens'])} / {number(model['output_tokens'])} · {translate('кредиты')} {number(model['credits'])}
                          </p>
                        )) : null}
                      </div>
                    ))}
                  </details>
                ) : null}
              </>
            )}
          </article>
        </div>
      ) : null}

      <div className="provider-form__account-links">
        <button type="button" onClick={() => { void api?.openExternal('https://literouter.com/api_dashboard_api_keys.php') }}>{translate('Управление ключами в кабинете')}</button>
        <button type="button" onClick={() => { void api?.openExternal('https://literouter.com/api_dashboard_billing.php') }}>{translate('Управление тарифом в кабинете')}</button>
      </div>
    </section>
  )
}
