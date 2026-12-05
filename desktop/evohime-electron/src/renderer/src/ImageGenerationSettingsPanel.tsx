import { useCallback, useEffect, useMemo, useState } from 'react'

import type { ConnectionState, CoreEvent } from '@shared/api'
import { useShellApi } from './shell-api'
import { translate, useT } from './i18n'

interface Props {
  readonly connection: ConnectionState
}

interface ImageModelOption {
  readonly route_id: string
  readonly provider_id: string
  readonly model_id: string
  readonly name: string | null
}

interface ImageModelCatalog {
  readonly status: string
  readonly error_code?: string
  readonly models: readonly ImageModelOption[]
  readonly unavailable_routes?: readonly { readonly provider_id: string; readonly reason_code: string }[]
}

interface SavedImageSettings {
  readonly route_id: string
  readonly model_id: string
}

const CONNECTED_STATES: readonly ConnectionState[] = ['connected', 'replaying', 'resyncing']

function parseProjection(event: CoreEvent): Record<string, unknown> | null {
  try {
    const parsed: unknown = JSON.parse(event.imageGeneration ?? event.payload)
    return typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed)
      ? parsed as Record<string, unknown>
      : null
  } catch {
    return null
  }
}

function parseCatalog(value: unknown): ImageModelCatalog | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null
  const record = value as Record<string, unknown>
  const models = Array.isArray(record['models'])
    ? record['models'].flatMap((entry): ImageModelOption[] => {
        if (typeof entry !== 'object' || entry === null || Array.isArray(entry)) return []
        const row = entry as Record<string, unknown>
        if (typeof row['route_id'] !== 'string' || typeof row['provider_id'] !== 'string' || typeof row['model_id'] !== 'string') return []
        return [{
          route_id: row['route_id'],
          provider_id: row['provider_id'],
          model_id: row['model_id'],
          name: typeof row['name'] === 'string' ? row['name'] : null
        }]
      })
    : []
  return {
    status: typeof record['status'] === 'string' ? record['status'] : 'unknown',
    ...(typeof record['error_code'] === 'string' ? { error_code: record['error_code'] } : {}),
    models,
    unavailable_routes: Array.isArray(record['unavailable_routes'])
      ? record['unavailable_routes'].flatMap((route) => {
          if (typeof route !== 'object' || route === null || Array.isArray(route)) return []
          const row = route as Record<string, unknown>
          return typeof row['provider_id'] === 'string' && typeof row['reason_code'] === 'string'
            ? [{ provider_id: row['provider_id'], reason_code: row['reason_code'] }]
            : []
        })
      : []
  }
}

function parseSettings(value: unknown): SavedImageSettings | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null
  const record = value as Record<string, unknown>
  return typeof record['route_id'] === 'string' && typeof record['model_id'] === 'string'
    ? { route_id: record['route_id'], model_id: record['model_id'] }
    : null
}

export function ImageGenerationSettingsPanel({ connection }: Props): React.JSX.Element {
  const t = useT()
  const api = useShellApi()
  const connected = CONNECTED_STATES.includes(connection)
  const [catalog, setCatalog] = useState<ImageModelCatalog | null>(null)
  const [saved, setSaved] = useState<SavedImageSettings | null>(null)
  const [routeId, setRouteId] = useState('')
  const [modelId, setModelId] = useState('')
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState('')

  const requestRefresh = useCallback(() => {
    if (!api || !connected) return
    setStatus(translate('Загружаю список моделей…'))
    void api.invoke('imageGeneration.catalog', {})
    void api.invoke('imageGeneration.settings.get', {})
  }, [api, connected])

  useEffect(() => {
    if (!api || !connected) return
    return api.subscribe((event) => {
      if (event.kind !== 'core-event' || event.event.eventType !== 'image_generation.result') return
      const projection = parseProjection(event.event)
      if (!projection) return
      if (projection['operation'] === 'catalog') {
        const next = parseCatalog(projection)
        if (next) {
          setCatalog(next)
          setStatus(next.status === 'ok' ? '' : translate(next.error_code ?? 'catalog_unavailable'))
        }
      } else if (projection['operation'] === 'settings.get' && projection['status'] === 'ok') {
        const next = parseSettings(projection['settings'])
        setSaved(next)
        setRouteId(next?.route_id ?? '')
        setModelId(next?.model_id ?? '')
      } else if (projection['operation'] === 'settings.save') {
        if (projection['status'] === 'saved') {
          const next = parseSettings(projection['settings'])
          setSaved(next)
          setRouteId(next?.route_id ?? '')
          setModelId(next?.model_id ?? '')
          setStatus(translate('Настройки генерации изображений сохранены.'))
        } else {
          setStatus(translate(typeof projection['error_code'] === 'string' ? projection['error_code'] : 'settings_save_failed'))
        }
        setBusy(false)
      }
    })
  }, [api, connected])

  useEffect(() => {
    requestRefresh()
  }, [requestRefresh])

  const routeOptions = useMemo(() => {
    const seen = new Set<string>()
    return (catalog?.models ?? []).flatMap((model) => {
      if (seen.has(model.route_id)) return []
      seen.add(model.route_id)
      return [{ id: model.route_id, provider: model.provider_id }]
    })
  }, [catalog?.models])
  const modelsForRoute = useMemo(
    () => (catalog?.models ?? []).filter((model) => model.route_id === routeId),
    [catalog?.models, routeId]
  )
  const savedChoiceIsAvailable = saved === null || (catalog?.models ?? []).some(
    (model) => model.route_id === saved.route_id && model.model_id === saved.model_id
  )
  const selectionChanged = routeId !== (saved?.route_id ?? '') || modelId !== (saved?.model_id ?? '')

  const save = async (): Promise<void> => {
    if (!api || !connected || !routeId || !modelId || busy) return
    setBusy(true)
    setStatus(translate('Проверяю поддержку модели в Core…'))
    const outcome = await api.invoke('imageGeneration.settings.save', { routeId, modelId })
    if (!outcome.ok) {
      setBusy(false)
      setStatus(outcome.message)
    }
  }

  return (
    <section className="settings-info" aria-label={translate('Генерация изображений')}>
      <div className="settings-info__heading">
        <div>
          <h3>{t('Генерация изображений')}</h3>
          <p>{t('Выбери провайдера и модель. В списке показаны только модели, поддержку которых подтвердил провайдер.')}</p>
        </div>
        <button type="button" onClick={requestRefresh} disabled={!connected || busy}>{t('Обновить список')}</button>
      </div>
      {!connected ? <p>{t('Core недоступен.')}</p> : null}
      {connected && catalog?.models.length === 0 ? (
        <p>{t('Провайдеры пока не сообщили модели с поддержкой генерации изображений.')}</p>
      ) : null}
      <div className="settings-form-grid">
        <label className="field">
          <span>{t('Провайдер')}</span>
          <select
            value={routeId}
            disabled={!connected || busy || routeOptions.length === 0}
            onChange={(event) => {
              setRouteId(event.target.value)
              setModelId('')
              setStatus('')
            }}
          >
            <option value="">{t('Выбери провайдера')}</option>
            {routeOptions.map((option) => <option key={option.id} value={option.id}>{translate(option.provider)} · {option.id}</option>)}
          </select>
        </label>
        <label className="field">
          <span>{t('Модель изображения')}</span>
          <select
            value={modelId}
            disabled={!connected || busy || modelsForRoute.length === 0}
            onChange={(event) => { setModelId(event.target.value); setStatus('') }}
          >
            <option value="">{t('Выбери модель')}</option>
            {modelsForRoute.map((model) => <option key={model.model_id} value={model.model_id}>{model.name ?? model.model_id}</option>)}
          </select>
        </label>
      </div>
      {saved && !savedChoiceIsAvailable ? <p className="settings-info__warning">{t('Сохранённая модель больше не подтверждена провайдером. Выбери модель из обновлённого списка.')}</p> : null}
      <div className="settings-actions">
        <button type="button" onClick={() => void save()} disabled={!connected || busy || !routeId || !modelId || !selectionChanged}>
          {t(busy ? 'Сохранение…' : 'Сохранить выбор')}
        </button>
        {saved && savedChoiceIsAvailable ? <small>{t('Сейчас используется:')} {translate(routeOptions.find((option) => option.id === saved.route_id)?.provider ?? saved.route_id)} · {translate(saved.model_id)}</small> : null}
        {status ? <small role="status">{t(status)}</small> : null}
      </div>
      {catalog?.unavailable_routes && catalog.unavailable_routes.length > 0 ? (
        <details>
          <summary>{t('Некоторые каталоги сейчас недоступны')}</summary>
          <ul>{catalog.unavailable_routes.map((route) => <li key={`${route.provider_id}:${route.reason_code}`}>{translate(route.provider_id)} · {translate(route.reason_code)}</li>)}</ul>
        </details>
      ) : null}
    </section>
  )
}
