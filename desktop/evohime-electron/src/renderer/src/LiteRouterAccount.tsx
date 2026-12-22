import { useEffect, useState } from 'react'
import type { ConnectionState, CoreEvent } from '@shared/api'
import { useShellApi } from './shell-api'
import { translate, formatDateTime } from './i18n'

type RecordValue = Record<string, unknown>
function record(value: unknown): RecordValue {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as RecordValue : {}
}
function number(value: unknown): string {
  return typeof value === 'number' && Number.isFinite(value) ? String(value) : '—'
}
function date(value: unknown): string {
  if (typeof value !== 'string') return '—'
  const time = Date.parse(value)
  return Number.isFinite(time) ? formatDateTime(time) : '—'
}

/** Displays the Core's read-only account projection. */
export function LiteRouterAccount({ connection, events }: { connection: ConnectionState; events: readonly CoreEvent[] }): React.JSX.Element {
  const api = useShellApi()
  const [key, setKey] = useState('')
  const [data, setData] = useState<RecordValue>({})
  const [loading, setLoading] = useState(false)
  const accountEvent = events.find(item => item.eventType === 'literouter.account')
  const refresh = () => {
    if (!api || connection !== 'connected') return
    setLoading(true)
    void api.invoke('core.listModelCatalog', { mode: 'literouter_account', ...(key ? { profile: key } : {}) })
      .then(result => { if (!result.ok) setLoading(false) })
      .catch(() => setLoading(false))
  }
  useEffect(() => {
    if (!accountEvent) return
    try { setData(record(JSON.parse(accountEvent.payload))) } catch { setData({ error: 'invalid_response' }) }
    setLoading(false)
  }, [accountEvent])
  useEffect(() => {
    if (!api || connection !== 'connected') return
    setLoading(true)
    void api.invoke('core.listModelCatalog', { mode: 'literouter_account', ...(key ? { profile: key } : {}) })
      .then(result => { if (!result.ok) setLoading(false) }).catch(() => setLoading(false))
  }, [api, connection, key])
  const snapshot = record(data['snapshot'])
  const balance = record(snapshot['balance'])
  const free = record(balance['free'])
  const daily = record(balance['daily'])
  const usage = record(snapshot['usage'])
  const total = record(usage['total'])
  const keys = Array.isArray(data['keys']) ? data['keys'].filter((v): v is string => typeof v === 'string') : []
  return <section className="provider-form__account">
    <h3>LiteRouter · {translate('Аккаунт')}</h3>
    <label>{translate('Сохранённый ключ')} <select value={key} onChange={event => setKey(event.target.value)}>
      <option value="">{translate('Основной')}</option>
      {keys.map(id => <option key={id} value={id}>{id}</option>)}
    </select></label>
    <button type="button" disabled={loading || connection !== 'connected'} onClick={refresh}>{translate('Обновить')}</button>
    {loading && <p role="status">{translate('Загрузка…')}</p>}
    {typeof data['error'] === 'string' && <p role="status">{translate('Не удалось получить данные')}: {data['error']}</p>}
    {Object.keys(balance).length > 0 && <>
      {snapshot['stale'] === true && <p role="status">{translate('Данные устарели')} · {date(new Date(Number(snapshot['fetched_at_ms'])).toISOString())}</p>}
      <p>{translate('Тариф')} · {String(balance['plan'] ?? '—')} · {date(balance['plan_ends_at'])}</p>
      <p>{translate('Дневные кредиты')} · {number(daily['remaining'])} / {number(daily['limit'])} · {date(daily['resets_at'])}</p>
      <p>{translate('Постоянные кредиты')} · {number(balance['permanent_credit'])}</p>
      <p>{translate('Доступные кредиты')} · {number(balance['spendable'])}</p>
      <p>{translate('Дневной лимит ключа')} · {number(record(balance['key'])['daily_used'])} / {number(record(balance['key'])['daily_limit'])}</p>
      {(['hourly', 'four_hour'] as const).map((kind, index) => {
        const window = record(free[kind])
        return <p key={kind}>{index === 0 ? translate('Бесплатные · час') : translate('Бесплатные · 4 часа')} · {number(window['remaining'])} / {number(window['limit'])} · {date(window['frees_at'])}</p>
      })}
      {Array.isArray(free['per_model']) && free['per_model'].map((raw, index) => {
        const model = record(raw)
        return <div key={index}>{String(model['model'] ?? model['id'] ?? '—')}
          {(['hourly', 'four_hour'] as const).map(kind => {
            const window = record(model[kind])
            return <p key={kind}>{kind} · {number(window['remaining'])} / {number(window['limit'])} · {date(window['frees_at'])}</p>
          })}
        </div>
      })}
      <p>{translate('Запросы')} · {number(total['requests'])} · {translate('Токены')} · {number(total['input_tokens'])} / {number(total['output_tokens'])}</p>
      {Array.isArray(usage['daily']) && <details><summary>{translate('Статистика по дням и моделям')}</summary>
        {usage['daily'].map((raw, index) => {
          const day = record(raw)
          return <div key={index}><p>{String(day['date'] ?? '')} · {number(day['requests'])}</p>
            {Array.isArray(day['models']) && day['models'].map((item, i) => {
              const model = record(item)
              return <p key={i}>{String(model['model'] ?? model['id'] ?? '—')} · {number(model['requests'])} · {number(model['credits'])}</p>
            })}
          </div>
        })}
      </details>}
      {snapshot['usage_error'] && <p>{translate('Статистика недоступна')}</p>}
    </>}
    <button type="button" onClick={() => { void api?.openExternal('https://literouter.com/api_dashboard_api_keys.php') }}>{translate('Управление ключами')}</button>
    <button type="button" onClick={() => { void api?.openExternal('https://literouter.com/api_dashboard_billing.php') }}>{translate('Управление тарифом')}</button>
  </section>
}
