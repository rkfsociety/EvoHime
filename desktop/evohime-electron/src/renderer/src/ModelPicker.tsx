import { formatNumber, translate } from './i18n'
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'

import type { ChatProviderMode, ConnectionState, CoreEvent, CodexModel, CodexRateLimit, ModelTier, ProviderProfileId } from '@shared/api'

import { useShellApi } from './shell-api'
import { CodexRateLimits } from './CodexRateLimits'
import { catalogErrorMessage, safeCatalogErrorCode } from './catalog-error'
import {
  modelMetadataHint,
  parseCoreModelDescriptor,
  type CoreModelDescriptor,
  type ModelUse
} from '@shared/model-capabilities'
import { useProviderState } from './provider-state'
import { UiIcon } from './UiIcon'

/**
 * Model selection for the next task, shown in the composer.
 *
 * The list is the provider's own catalogue, filtered by the tier chosen in
 * settings — the shell never hardcodes model names. API selection sends a
 * bounded command to Core, while Codex persists its selection and restarts
 * Core before the next task.
 */

const CONNECTED_STATES: readonly ConnectionState[] = ['connected', 'replaying', 'resyncing']

export interface ModelPickerProps {
  readonly connection: ConnectionState
  readonly events: readonly CoreEvent[]
  readonly provider?: ChatProviderMode
  /**
   * Vendor profile of the OpenAI-compatible transport. Without it the
   * catalogue request falls back to whichever profile is active in settings,
   * which is a different vendor than the one the composer shows.
   */
  readonly profileId?: ProviderProfileId | null
  readonly use?: ModelUse
  readonly onModelChange?: (model: string) => void
  readonly selectedModel?: string
  readonly onSelectChatModel?: (model: string) => void
  readonly disabled?: boolean
}

const MAX_CATALOG_AUTO_RETRIES = 3
const CATALOG_RETRY_BASE_MS = 3000
// If Core never answers the catalogue request (a request lost during startup
// replay, a dropped connection, a full command queue), the composer must not
// sit on «загрузка моделей…» forever: the watchdog converts the silence into
// the same retry path as a reported catalogue error.
const CATALOG_WATCHDOG_MS = 8000
const CATALOG_SILENCE_ERROR = 'Модели не загрузились — Core не ответил'
const FAVORITE_MODELS_STORAGE_KEY = 'evohime.favorite-models.v1'

function loadFavoriteModels(): ReadonlySet<string> {
  try {
    const raw = window.localStorage.getItem(FAVORITE_MODELS_STORAGE_KEY)
    if (!raw) return new Set()
    const parsed: unknown = JSON.parse(raw)
    if (!Array.isArray(parsed)) return new Set()
    return new Set(parsed.filter((item): item is string => typeof item === 'string' && item.length > 0))
  } catch {
    return new Set()
  }
}

function saveFavoriteModels(favorites: ReadonlySet<string>): void {
  try {
    window.localStorage.setItem(FAVORITE_MODELS_STORAGE_KEY, JSON.stringify([...favorites]))
  } catch {
    // Ignore storage quota or sandbox errors.
  }
}

function isPermanentAuthFailure(status: CatalogStatus | null): boolean {
  if (!status) return false
  return status.failureCode === 'unauthorized'
    || status.failureCode === 'invalid_api_key'
    // Core reports a route without a key as `needs_credential` and a rejected
    // key as `rejected`. Retrying those only delays the hint the user needs.
    || status.credentialStatus === 'needs_credential'
    || status.credentialStatus === 'rejected'
    || status.credentialStatus === 'missing'
    || status.credentialStatus === 'invalid'
}

export function ModelPicker(props: ModelPickerProps): React.JSX.Element | null {
  return <ActiveModelPicker {...props} />
}

function ActiveModelPicker({ connection, events, provider = 'literouter', profileId = null, use = 'agent', onModelChange, selectedModel, onSelectChatModel, disabled = false }: ModelPickerProps): React.JSX.Element | null {
  const api = useShellApi()
  const { shared, summary } = useProviderState()
  const connected = CONNECTED_STATES.includes(connection)
  const [fallbackTier, setFallbackTier] = useState<ModelTier | null>(null)
  const [models, setModels] = useState<readonly string[]>([])
  const [favoriteModels, setFavoriteModels] = useState<ReadonlySet<string>>(() => loadFavoriteModels())
  const [modelDescriptors, setModelDescriptors] = useState<readonly CoreModelDescriptor[]>([])
  const [current, setCurrent] = useState('')
  const [codexModels, setCodexModels] = useState<readonly CodexModel[]>([])
  const [codexRateLimits, setCodexRateLimits] = useState<readonly CodexRateLimit[]>([])
  const [codexDefaultModel, setCodexDefaultModel] = useState('')
  const [hideConfirmedUnsupported, setHideConfirmedUnsupported] = useState(false)
  const [manualModel, setManualModel] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [selectionError, setSelectionError] = useState<string | null>(null)
  const [catalogStatus, setCatalogStatus] = useState<CatalogStatus | null>(null)
  const [catalogRetryCount, setCatalogRetryCount] = useState(0)
  const [configLoaded, setConfigLoaded] = useState(false)
  // Whether Core answered for this route at all. An empty answer is a real
  // result, not a pending request: the picker must report it instead of
  // sitting on the loading label forever.
  const [catalogLoaded, setCatalogLoaded] = useState(false)
  const pendingSelection = useRef<string | null>(null)
  const autoSelectionBlocked = useRef(false)
  const catalogAnswered = useRef(false)
  const onModelChangeRef = useRef(onModelChange)
  onModelChangeRef.current = onModelChange
  const onSelectChatModelRef = useRef(onSelectChatModel)
  onSelectChatModelRef.current = onSelectChatModel
  const selectedModelRef = useRef(selectedModel)
  selectedModelRef.current = selectedModel
  const chatScoped = onSelectChatModel !== undefined

  useEffect(() => {
    setFallbackTier(null)
    setModels([])
    setModelDescriptors([])
    setCurrent(chatScoped ? (selectedModelRef.current ?? '') : '')
    setCodexModels([])
    setCodexRateLimits([])
    setCodexDefaultModel('')
    setHideConfirmedUnsupported(false)
    setManualModel('')
    setError(null)
    setSelectionError(null)
    setCatalogStatus(null)
    setCatalogRetryCount(0)
    setConfigLoaded(false)
    setCatalogLoaded(false)
    pendingSelection.current = null
    autoSelectionBlocked.current = false
    catalogAnswered.current = false
    // A chat-scoped picker receives its model from chat.session.model. Resetting
    // the global picker here must not clear the model persisted for the chat
    // during mount, reconnect, or a provider catalogue refresh.
    if (!chatScoped) onModelChangeRef.current?.('')
  }, [chatScoped, profileId, provider])

  useEffect(() => {
    if (shared || !api || provider === 'codex_cli') return
    void api.invoke('provider.get', {}).then((outcome) => {
      if (outcome.ok) setFallbackTier(outcome.value.tier === 'paid' ? 'paid' : 'free')
      // Without a snapshot there is no tier to ask for, and the picker would
      // stay on «загрузка моделей…» forever. Ask Core for its free catalogue
      // instead: Core answers with whatever the route actually offers.
      else setFallbackTier('free')
    })
  }, [api, provider, shared])

  // A compatible vendor keeps its own tier: comparing only the transport would
  // read the tier of whichever profile happens to be active in settings.
  const activeProfileMatches = provider !== 'openai_compatible'
    || (profileId ?? null) === (summary?.provider === 'openai_compatible' ? (summary.profileId ?? null) : null)
  const tier = shared && provider !== 'codex_cli'
    ? (summary?.provider === provider && activeProfileMatches
        ? summary.tier
        : (provider === 'openai_compatible' && profileId
            ? (summary?.compatibleProfiles?.[profileId]?.tier
                ?? summary?.profiles?.openai_compatible?.tier
                ?? null)
            : (summary?.profiles?.[provider]?.tier ?? null)))
    : fallbackTier

  useEffect(() => {
    if (selectedModel === undefined) return
    setCurrent(selectedModel)
  }, [selectedModel])

  useEffect(() => {
    if (!api || !connected || provider === 'codex_cli' || tier === null) return
    catalogAnswered.current = false
    void api.invoke('core.listModelCatalog', catalogRequest(tier, provider, profileId))
    void api.invoke('core.getModelConfig', {})
  }, [api, connected, profileId, provider, tier])

  // Core answers the catalogue through an event, not through the command
  // result. A lost answer — replayed startup, dropped link, saturated command
  // queue — used to leave the composer on «загрузка моделей…» indefinitely, so
  // sustained silence becomes a regular catalogue failure and joins the retry
  // path above.
  useEffect(() => {
    if (!connected || provider === 'codex_cli' || tier === null) return
    const timer = window.setTimeout(() => {
      if (catalogAnswered.current) return
      // A previous route may have left a healthy status behind; silence on the
      // new route is its own failure, so it must not be masked by that value.
      setCatalogStatus({
        state: 'unavailable',
        credentialStatus: null,
        failureCode: 'timeout',
        configuredModelEligible: null,
        providerIdentity: null
      })
      setError(CATALOG_SILENCE_ERROR)
    }, CATALOG_WATCHDOG_MS)
    return () => window.clearTimeout(timer)
  }, [catalogRetryCount, connected, profileId, provider, tier])

  useEffect(() => {
    if (!api || !connected || provider !== 'codex_cli') return
    void api.invoke('codex.refresh', {}).then((outcome) => {
      if (outcome.ok) {
        setCodexModels(outcome.value.models)
        setCodexRateLimits(outcome.value.rateLimits)
        setCodexDefaultModel(outcome.value.selectedModel)
        if (!chatScoped) {
          setCurrent(outcome.value.selectedModel)
          if (outcome.value.selectedModel.length > 0) onModelChangeRef.current?.(outcome.value.selectedModel)
        }
        setError(outcome.value.error)
      }
    })
  }, [api, connected, provider])

  useEffect(() => {
    if (!chatScoped || provider !== 'codex_cli') return
    const selected = selectedModel?.trim() ?? ''
    const next = selected || codexDefaultModel
    setCurrent(next)
    if (!selected && next) onSelectChatModelRef.current?.(next)
  }, [chatScoped, codexDefaultModel, provider, selectedModel])

  const catalog = useMemo(() => latest(events, 'model.catalog'), [events])
  const config = useMemo(() => latest(events, 'model.config'), [events])
  const selectionRejection = useMemo(() => latest(events, 'model.select.rejected'), [events])
  // Core answers a rejected selection with a typed event instead of closing the
  // IPC connection. Only react to it while this picker is waiting for its own
  // selection: replayed history must not surface a stale rejection as a fresh
  // error, and it must not let the automatic first-model choice run again.
  useEffect(() => {
    if (!selectionRejection || pendingSelection.current === null) return
    pendingSelection.current = null
    autoSelectionBlocked.current = true
    setCurrent('')
    const parsed = parseJson(selectionRejection.payload)
    const reason = typeof parsed['reason'] === 'string' ? parsed['reason'] : ''
    const code = safeCatalogErrorCode(reason)
    setSelectionError(
      code === null || code === 'catalog_unavailable'
        ? 'Core отклонил выбранную модель — возможно, она недоступна у провайдера.'
        : `Не удалось выбрать модель. ${catalogErrorMessage(code, provider === 'ollama' ? 'ollama' : 'provider')}`
    )
  }, [provider, selectionRejection])

  useEffect(() => {
    if (provider === 'codex_cli') return
    if (!catalog) return
    const parsed = parseJson(catalog.payload)
    // Every catalogue answer is broadcast to all pickers. Settings, the
    // operations panel and the composer ask for different routes, so an event
    // of another vendor must not overwrite this picker's list.
    if (!catalogMatchesScope(parsed, provider, profileId)) return
    if (provider === 'openai_compatible' && profileId === 'unorouter'
      && typeof parsed['mode'] === 'string' && parsed['mode'] !== tier) return
    catalogAnswered.current = true
    setCatalogLoaded(true)
    const catalogModels = Array.isArray(parsed['models'])
      ? parsed['models'].filter((model): model is string => typeof model === 'string' && model.trim().length > 0)
      : []
    const projection = asRecord(parsed['provider_catalog'])
    const projectedModels = Array.isArray(projection?.['models'])
      ? projection['models'].flatMap((model) => {
        const descriptor = parseCoreModelDescriptor(model)
        return descriptor === null ? [] : [descriptor]
      })
      : []
    setModelDescriptors(projectedModels)
    setModels([...new Set(catalogModels)].sort((left, right) => left.localeCompare(right)))
    const ollama = typeof parsed['ollama'] === 'object' && parsed['ollama'] !== null
      ? parsed['ollama'] as Record<string, unknown>
      : null
    const catalogError = provider === 'ollama' && typeof ollama?.['error'] === 'string'
      ? ollama['error']
      : parsed['error']
    setError(typeof catalogError === 'string' ? catalogError : null)
    const catalogProjection = asRecord(projection?.['catalog'])
    const providerProjection = asRecord(projection?.['provider'])
    const configuredModel = typeof catalogProjection?.['configured_model'] === 'string'
      ? catalogProjection['configured_model']
      : ''
    // Core reports the persisted route model in the catalogue projection. Use
    // it before the automatic first-model choice so a restart keeps the model
    // the user selected instead of silently picking the first entry.
    if (!chatScoped && current === '' && configuredModel.length > 0 && catalogModels.includes(configuredModel)) {
      setCurrent(configuredModel)
      onModelChangeRef.current?.(configuredModel)
    }
    const state = typeof catalogProjection?.['state'] === 'string' ? catalogProjection['state'] : null
    const failureCode = typeof catalogProjection?.['failure_code'] === 'string'
      ? catalogProjection['failure_code']
      : null
    const credentialStatus = typeof providerProjection?.['credential_status'] === 'string'
      ? providerProjection['credential_status']
      : null
    const providerIdentity = typeof providerProjection?.['profile_id'] === 'string'
      ? providerProjection['profile_id']
      : typeof providerProjection?.['id'] === 'string'
        ? providerProjection['id']
        : null
    const configuredModelEligible = typeof catalogProjection?.['configured_model_eligible'] === 'boolean'
      ? catalogProjection['configured_model_eligible']
      : null
    setCatalogStatus(state ? { state, credentialStatus, failureCode, configuredModelEligible, providerIdentity } : null)
  }, [catalog, chatScoped, current, profileId, provider, tier, use])

  useEffect(() => {
    if (provider === 'codex_cli') return
    if (!config) return
    if (chatScoped) {
      setConfigLoaded(true)
      return
    }
    const parsed = parseJson(config.payload)
    if (typeof parsed['model'] === 'string') {
      if (pendingSelection.current === parsed['model']) pendingSelection.current = null
      setCurrent(parsed['model'])
      onModelChangeRef.current?.(parsed['model'])
    }
    setConfigLoaded(true)
  }, [chatScoped, config, provider])

  const select = useCallback(
    async (model: string) => {
      if (!api) return
      setCurrent(model)
      setError(null)
      setSelectionError(null)
      if (onSelectChatModel) {
        onSelectChatModel(model)
        onModelChangeRef.current?.(model)
        return
      }
      pendingSelection.current = model
      autoSelectionBlocked.current = false
      const outcome = provider === 'codex_cli'
        ? await api.invoke('codex.selectModel', { model })
        : await api.invoke('core.selectModel', { model })
      if (!outcome.ok) {
        pendingSelection.current = null
        setSelectionError(outcome.message)
      } else onModelChangeRef.current?.(model)
    },
    [api, onSelectChatModel, provider]
  )

  const toggleFavorite = useCallback((modelId: string) => {
    setFavoriteModels((previous) => {
      const next = new Set(previous)
      if (next.has(modelId)) {
        next.delete(modelId)
      } else {
        next.add(modelId)
      }
      saveFavoriteModels(next)
      return next
    })
  }, [])

  const requiredCapability = use === 'agent' ? 'tool_calls' : 'chat'
  const catalogModels = useMemo(() => {
    const raw = provider === 'codex_cli'
      ? codexModels.map((model) => ({
        value: model.id,
        label: model.displayName || model.id,
        favorite: favoriteModels.has(model.id),
        reasoningEfforts: model.supportedReasoningEfforts
      }))
      : models.map((model) => ({
        value: model,
        label: model,
        favorite: favoriteModels.has(model),
        descriptor: modelDescriptors.find((item) => item.id === model)
      }))
    return [...raw].sort((left, right) => {
      if (left.favorite !== right.favorite) return left.favorite ? -1 : 1
      return left.label.localeCompare(right.label)
    })
  }, [codexModels, favoriteModels, modelDescriptors, models, provider])
  const visibleModels = useMemo(() => {
    if (provider === 'codex_cli' || !hideConfirmedUnsupported) return catalogModels
    return catalogModels.filter((model) => {
      const descriptor = modelDescriptors.find((item) => item.id === model.value)
      const capability = descriptor?.capabilities.find((item) => item.capability === requiredCapability)
      return capability?.state !== 'unsupported' || capability.provenance === 'unknown'
    })
  }, [catalogModels, hideConfirmedUnsupported, modelDescriptors, provider, requiredCapability])

  // A dropdown whose value is not in its own list still renders the first
  // option, which would show one model while Core used another — the route
  // default, which need not even exist in this tier. Commit to what is shown.
  useEffect(() => {
    const available = visibleModels.map((model) => model.value)
    if (!configLoaded || disabled || autoSelectionBlocked.current || available.length === 0
      || (chatScoped && provider === 'codex_cli')) return
    if (chatScoped && selectedModel !== undefined && selectedModel.length > 0) return
    if (current !== '' && catalogModels.some((model) => model.value === current)) return
    const first = available[0]
    if (first !== undefined) void select(first)
  }, [catalogModels, chatScoped, configLoaded, current, disabled, provider, select, selectedModel, visibleModels])

  const discoveryUnsupported = catalogStatus?.state === 'discovery_unsupported'
  const retryingCatalog = error !== null
    && !discoveryUnsupported
    && connected
    && provider !== 'codex_cli'
    && tier !== null
    && !isPermanentAuthFailure(catalogStatus)
    && catalogRetryCount < MAX_CATALOG_AUTO_RETRIES

  useEffect(() => {
    if (error === null) {
      setCatalogRetryCount(0)
      return
    }
    if (!retryingCatalog || !api || tier === null) return
    const delayMs = CATALOG_RETRY_BASE_MS * (2 ** catalogRetryCount)
    const timer = window.setTimeout(() => {
      setCatalogRetryCount((count) => count + 1)
      void api.invoke('core.listModelCatalog', catalogRequest(tier, provider, profileId))
    }, delayMs)
    return () => window.clearTimeout(timer)
  }, [api, catalogRetryCount, error, profileId, provider, retryingCatalog, tier])

  if (!connected) {
    return null
  }

  if (retryingCatalog) {
    return (
      <span className="model-picker model-picker--retrying" role="status">
        {translate('Загрузка моделей…')}
      </span>
    )
  }

  if (error !== null && !discoveryUnsupported) {
    // A catalogue failure is almost always a missing or rejected key; say so
    // where the user is, instead of leaving an empty dropdown. Silence of Core
    // is a different problem and must not send the user to the key settings.
    return (
      <span className="model-picker model-picker--error" role="status">
        {translate(catalogStatus?.failureCode === 'model_not_found'
          ? translate("Модель не найдена у провайдера — выбери доступную модель")
          : provider === 'ollama'
            ? translate("Модели недоступны — запусти Ollama")
            : catalogStatus?.failureCode === 'timeout'
              ? translate(CATALOG_SILENCE_ERROR)
              : translate("Модели недоступны — проверь ключ в настройках"))}
      </span>
    )
  }

  if (provider !== 'codex_cli' && catalogLoaded && models.length === 0 && !discoveryUnsupported) {
    // Core answered the route with nothing to pick from. A disabled dropdown
    // labelled «загрузка моделей…» looks like a stuck request, so report the
    // real reason instead.
    return (
      <span className="model-picker model-picker--error" role="status">
        {translate(emptyCatalogReason(catalogStatus, profileId))}
      </span>
    )
  }

  const known = catalogModels.some((model) => model.value === current)
  const selectedDescriptor = modelDescriptors.find((model) => model.id === current)
  const manualModelId = manualModel.trim()
  const canSelectManualModel = manualModelId.length > 0
    && manualModelId.length <= 256
    && !Array.from(manualModelId).some((character) => character.charCodeAt(0) < 32 || character.charCodeAt(0) === 127)

  return (
    <>
      <ModelDropdown
        models={visibleModels}
        current={known || (discoveryUnsupported && current) ? current : ''}
        onSelect={(model) => void select(model)}
        onToggleFavorite={toggleFavorite}
        disabled={disabled}
        {...(provider !== 'codex_cli' && models.length > 0
          ? {
              capabilityFilter: {
                checked: hideConfirmedUnsupported,
                label: `Скрыть модели, для которых Core подтвердил отсутствие ${requiredCapability}`,
                onChange: setHideConfirmedUnsupported
              }
            }
          : {})}
      />
      {selectionError !== null ? (
        <span className="model-picker__hint" role="alert">{translate(selectionError)}</span>
      ) : null}
      {provider !== 'codex_cli' && models.length > 0 ? (
        <span className="model-picker__hint" title={modelMetadataHint(selectedDescriptor, use)}>
          {translate(modelMetadataHint(selectedDescriptor, use))}
        </span>
      ) : null}
      {provider !== 'codex_cli' && catalogStatus !== null ? (
        <>
          {catalogStatus.providerIdentity !== null ? (
            <span className="model-picker__catalog-status" role="status">
              {translate("Профиль Core:")} {translate(catalogStatus.providerIdentity)}
            </span>
          ) : null}
          <span className={`model-picker__catalog-status model-picker__catalog-status--${catalogStatus.state}`} role="status">
            {translate(catalogStatusLabel(catalogStatus))}
          </span>
          {catalogStatus.configuredModelEligible === false ? (
            <span className="model-picker__catalog-status model-picker__catalog-status--unavailable" role="status">
              {translate("Выбранная модель не подтверждена Core для этого маршрута")}</span>
          ) : null}
        </>
      ) : null}
      {discoveryUnsupported && provider !== 'codex_cli' ? (
        <div className="model-picker__manual-model">
          <span className="model-picker__catalog-status" role="status">
            {translate("Каталог не поддерживается; можно указать model ID вручную. Core отправит его выбранному провайдеру без подтверждения capabilities.")}</span>
          <label>
            Model ID
            <input
              value={manualModel}
              maxLength={256}
              autoComplete="off"
              spellCheck={false}
              onChange={(event) => setManualModel(event.target.value)}
              disabled={disabled}
            />
          </label>
          <button type="button" onClick={() => void select(manualModelId)} disabled={disabled || !canSelectManualModel}>
            {translate("Использовать эту модель")}</button>
        </div>
      ) : null}
      {translate(provider === 'codex_cli' ? <CodexRateLimits rateLimits={codexRateLimits} compact /> : null)}
    </>
  )
}

const CAPABILITY_LABELS: Readonly<Record<string, string>> = {
  chat: 'Текст',
  vision: 'Изображения на входе',
  image_input: 'Изображения на входе',
  image_output: 'Генерация изображений',
  tool_calls: 'Вызов инструментов',
  reasoning: 'Рассуждения',
  streaming: 'Потоковый ответ',
  structured_output: 'Структурированный ответ',
  audio_input: 'Аудио на входе',
  audio_output: 'Аудио на выходе',
  embeddings: 'Эмбеддинги'
}

interface ModelFact { readonly label: string; readonly value: string }

/** Only authenticated catalogue metadata supplies facts. Missing or unknown
 * provenance never becomes a negative capability or name-based assumption. */
export function modelCapabilityFacts(descriptor?: CoreModelDescriptor, reasoningEfforts?: readonly string[]): readonly ModelFact[] {
  const capabilities = descriptor?.capabilities ?? []
  const labels = new Map<string,string[]>()
  for (const capability of ['chat','vision','tool_calls','reasoning', ...capabilities.map(item => item.capability)]) {
    const label = Object.prototype.hasOwnProperty.call(CAPABILITY_LABELS,capability) ? CAPABILITY_LABELS[capability]! : capability
    const keys = labels.get(label) ?? []
    if (!keys.includes(capability)) labels.set(label,[...keys,capability])
  }
  const rows = [...labels].slice(0,12).map(([label,keys]) => {
    const confirmed = capabilities.filter(item => keys.includes(item.capability) && item.provenance !== 'unknown')
    const supported = confirmed.some(item=>item.state==='supported')
    const unsupported = confirmed.some(item=>item.state==='unsupported')
    return { label: translate(label), value: translate(supported && !unsupported ? 'Поддерживается' : unsupported && !supported ? 'Не поддерживается' : 'Нет сведений') }
  })
  const reasoningLabels: Readonly<Record<string,string>> = {off:'Выкл',low:'Низкий',medium:'Средний',high:'Высокий',max:'Максимальный',auto:'Авто'}
  const effortFacts = reasoningEfforts?.length ? [{label:translate('Уровни рассуждения'),value:reasoningEfforts.map(value=>translate(Object.prototype.hasOwnProperty.call(reasoningLabels,value)?reasoningLabels[value]!:value)).join(', ')}] : []
  return [...rows, ...effortFacts, {label:translate('Контекст (токены)'),value:descriptor?.contextTokens === null || descriptor?.contextTokens === undefined ? '—' : formatNumber(descriptor.contextTokens)},
    {label:translate('Макс. вывод (токены)'),value:descriptor?.maxOutputTokens === null || descriptor?.maxOutputTokens === undefined ? '—' : formatNumber(descriptor.maxOutputTokens)}]
}

interface ModelHintAnchor { readonly value: string; readonly rect: DOMRect }

type OverlayRect = Pick<DOMRect, 'left' | 'right' | 'top' | 'bottom'>

/** Place the catalogue outside the workspace scroll hierarchy. */
export function modelMenuPosition(rect: OverlayRect, viewportWidth: number, viewportHeight: number, preferBelow = false, preferredWidth = 380) {
  const edge = 8, gap = 6
  const width = Math.min(preferredWidth, Math.max(1, viewportWidth - 2 * edge))
  const left = Math.max(edge, Math.min(rect.left, viewportWidth - edge - width))
  const above = Math.max(0, rect.top - gap - edge)
  const below = Math.max(0, viewportHeight - rect.bottom - gap - edge)
  const opensBelow = preferBelow ? (below >= 320 || below >= above) : (above < 320 && below > above)
  const maxHeight = Math.max(1, Math.min(320, opensBelow ? below : above))
  return opensBelow
    ? { left, width, maxHeight, top: Math.max(edge, rect.bottom + gap) }
    : { left, width, maxHeight, bottom: Math.max(edge, viewportHeight - rect.top + gap) }
}
export function modelHintPosition(rect: OverlayRect, viewportWidth: number, viewportHeight: number, menuRect: OverlayRect = rect) {
  const gap = 8
  const width = Math.min(284, Math.max(1, viewportWidth - 2 * gap))
  const rightSpace = viewportWidth - menuRect.right - 2 * gap
  const leftSpace = menuRect.left - 2 * gap
  const maxHeight = Math.min(420, Math.max(1, viewportHeight - 2 * gap))
  const top = Math.max(gap, Math.min(rect.top, viewportHeight - gap - maxHeight))
  if (rightSpace >= width) return { left: menuRect.right + gap, top, width, maxHeight }
  if (leftSpace >= width) return { left: menuRect.left - gap - width, top, width, maxHeight }
  // Prefer a narrower non-overlapping side when the window is constrained.
  const side = Math.max(leftSpace, rightSpace)
  if (side >= 180) return { left: rightSpace >= leftSpace ? menuRect.right + gap : gap, top, width: side, maxHeight }
  // On narrow screens use the available vertical space rather than cover the list.
  const above = menuRect.top - 2 * gap
  const below = viewportHeight - menuRect.bottom - 2 * gap
  const left = Math.max(gap, Math.min(menuRect.left, viewportWidth - gap - width))
  if (below >= above) return { left, top: Math.max(gap, menuRect.bottom + gap), width, maxHeight: Math.max(1, Math.min(420, below)) }
  const height = Math.max(1, Math.min(420, above))
  return { left, top: Math.max(gap, menuRect.top - gap - height), width, maxHeight: height }
}

export interface ModelDropdownProps {
  readonly models: readonly ModelOption[]
  readonly current: string
  readonly onSelect: (model: string) => void
  readonly onToggleFavorite?: (model: string) => void
  readonly label?: string
  readonly disabled?: boolean
  readonly capabilityFilter?: {
    readonly checked: boolean
    readonly label: string
    readonly onChange: (checked: boolean) => void
  }
}

interface ModelOption {
  readonly value: string
  readonly label: string
  readonly favorite: boolean
  readonly descriptor?: CoreModelDescriptor | undefined
  readonly reasoningEfforts?: readonly string[] | undefined
}

interface CatalogStatus {
  readonly state: string
  readonly credentialStatus: string | null
  readonly failureCode: string | null
  readonly configuredModelEligible: boolean | null
  readonly providerIdentity: string | null
}

function catalogStatusLabel(status: CatalogStatus): string {
  if (status.failureCode === 'model_not_found') return 'Каталог: модель не найдена у провайдера'
  if (status.failureCode === 'timeout') return 'Каталог: Core не ответил'
  if (status.credentialStatus === 'needs_credential') return 'Каталог: нужен ключ'
  if (status.credentialStatus === 'rejected') return 'Каталог: ключ отклонён'
  switch (status.state) {
    case 'fresh': return 'Каталог актуален'
    case 'expired': return 'Каталог истёк; маршрут временно отключён'
    case 'stale': return 'Каталог из кэша; маршрут временно отключён'
    case 'unavailable': return 'Каталог недоступен'
    case 'discovery_unsupported': return 'Каталог не поддерживается'
    case 'credential_rejected': return 'Каталог: ключ отклонён'
    case 'unobserved': return 'Каталог ещё не проверен'
    default: return 'Каталог: состояние неизвестно'
  }
}

/**
 * Why Core answered a route with an empty catalogue.
 *
 * An empty list is not an error in the payload: the route simply has nothing
 * to offer. The reason matters, because «add a key» is wrong advice for a
 * route whose provider has no models at all.
 */
function emptyCatalogReason(status: CatalogStatus | null, profileId: ProviderProfileId | null): string {
  if (status?.credentialStatus === 'needs_credential') {
    return profileId
      ? 'У этого провайдера нет сохранённого ключа — добавь его в настройках'
      : 'У провайдера нет сохранённого ключа — добавь его в настройках'
  }
  if (status?.credentialStatus === 'rejected' || status?.state === 'credential_rejected') {
    return 'Провайдер отклонил ключ — проверь его в настройках'
  }
  if (status?.state === 'unavailable') return 'Провайдер не отдал список моделей — проверь ключ в настройках'
  return 'Провайдер вернул пустой список моделей для выбранного тарифа'
}

/**
 * Own dropdown instead of a native `select`.
 *
 * Windows draws a native option list with its own colours, which came out as
 * grey text on white inside the dark composer. This one is styled by the app,
 * and a catalogue of dozens of models needs a filter anyway.
 */
/** Searchable model list used by the composer and provider settings. */
export function ModelDropdown({ models, current, onSelect, onToggleFavorite, label, disabled = false, capabilityFilter }: ModelDropdownProps): React.JSX.Element {
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState('')
  const [hoverHint,setHoverHint]=useState<ModelHintAnchor|null>(null)
  const [focusHint,setFocusHint]=useState<ModelHintAnchor|null>(null)
  const hintId=useId()
  const root = useRef<HTMLDivElement | null>(null)
  const trigger = useRef<HTMLButtonElement | null>(null)
  const menu = useRef<HTMLDivElement | null>(null)
  const search = useRef<HTMLInputElement | null>(null)
  const [menuPosition, setMenuPosition] = useState<React.CSSProperties | null>(null)
  const [inlineMenu, setInlineMenu] = useState(false)

  useLayoutEffect(() => {
    if (open) search.current?.focus({ preventScroll: true })
  }, [open])

  useEffect(() => {
    if (!open) { setHoverHint(null);setFocusHint(null);return }
    const close = () => setOpen(false)
    const onScroll = (event: Event): void => {
      if (!(event.target instanceof Node) || !menu.current?.contains(event.target)) close()
    }
    const onPointerDown = (event: MouseEvent): void => {
      const target = event.target as Node
      if (!root.current?.contains(target) && !menu.current?.contains(target)) close()
    }
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault()
        event.stopPropagation()
        close()
        trigger.current?.focus({ preventScroll: true })
      }
    }
    document.addEventListener('mousedown', onPointerDown)
    document.addEventListener('keydown', onKeyDown)
    window.addEventListener('resize', close)
    window.addEventListener('scroll', onScroll, true)
    return () => {
      document.removeEventListener('mousedown', onPointerDown)
      document.removeEventListener('keydown', onKeyDown)
      window.removeEventListener('resize', close)
      window.removeEventListener('scroll', onScroll, true)
    }
  }, [open])

  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase()
    return needle.length === 0
      ? models
      : models.filter((model) => `${model.label} ${model.value}`.toLowerCase().includes(needle))
  }, [models, query])

  const anchor=hoverHint??focusHint
  const hintModel=open&&anchor?visible.find(model=>model.value===anchor.value):undefined
  const catalogue = open && menuPosition ? (
        <div className={`model-picker__menu${inlineMenu ? ' model-picker__menu--inline' : ''}`} ref={menu} style={menuPosition} role="listbox" aria-label={translate("Список моделей")}>
          <input
            className="model-picker__search"
            ref={search}
            value={query}
            placeholder={translate("Поиск модели…")}
            aria-label={translate("Поиск модели")}
            onChange={(event) => setQuery(event.target.value)}
          />
          {capabilityFilter ? (
            <label className="model-picker__capability-filter">
              <input
                type="checkbox"
                checked={capabilityFilter.checked}
                onChange={(event) => capabilityFilter.onChange(event.target.checked)}
                disabled={disabled}
              />
              {translate(capabilityFilter.label)}
            </label>
          ) : null}
          <ul onScroll={()=>{setHoverHint(null);setFocusHint(null)}}>
            {visible.length === 0 ? (
              <li className="model-picker__none">{translate("Ничего не найдено")}</li>
            ) : (
              visible.map((model,index) => (
                <li
                  key={model.value}
                  className="model-picker__option-row"
                >
                  <button
                    type="button"
                    role="option"
                    aria-selected={model.value === current}
                    aria-describedby={`${hintId}-${index}`}
                    onMouseEnter={event=>setHoverHint({value:model.value,rect:event.currentTarget.getBoundingClientRect()})}
                    onMouseLeave={()=>setHoverHint(null)}
                    onFocus={event=>setFocusHint({value:model.value,rect:event.currentTarget.getBoundingClientRect()})}
                    onBlur={()=>setFocusHint(null)}
                    onClick={() => {
                      onSelect(model.value)
                      setOpen(false)
                    }}
                  >
                    <span className="model-picker__option-label" title={model.value}>{translate(model.label)}</span>
                  </button>
                  <span className="visually-hidden" id={`${hintId}-${index}`}>{modelCapabilityFacts(model.descriptor,model.reasoningEfforts).map(fact=>`${fact.label}: ${fact.value}`).join('; ')}</span>
                  {onToggleFavorite && <button
                    type="button"
                    className={`model-picker__star${model.favorite ? ' model-picker__star--active' : ''}`}
                    aria-label={model.favorite ? translate('Убрать из избранного') : translate('Добавить в избранное')}
                    aria-pressed={model.favorite}
                    title={model.favorite ? translate('Убрать из избранного') : translate('Добавить в избранное')}
                    onClick={(event) => {
                      event.stopPropagation()
                      onToggleFavorite?.(model.value)
                    }}
                  >
                    {model.favorite ? '★' : '☆'}
                  </button>}
                </li>
              ))
            )}
          </ul>
        </div>
  ) : null
  return (
    <div className="model-picker" ref={root}>
      <button
        type="button"
        className="model-picker__button"
        ref={trigger}
        aria-label={label ?? translate("Модель")}
        aria-expanded={open}
        title={current || undefined}
        disabled={disabled || models.length === 0}
        onClick={(event) => {
          if (open) { setOpen(false); return }
          const button = event.currentTarget
          const rect = button.getBoundingClientRect()
          const inHive = Boolean(button.closest('.hive-model-picker'))
          const preferBelow = inHive || Boolean(button.closest('.repair-selection__controls'))
          const position = modelMenuPosition(rect, window.innerWidth, window.innerHeight, preferBelow, inHive ? Math.max(240, rect.width) : 380)
          // Modal descendants must remain in the dialog's accessibility scope.
          // Its existing positioned control provides a local overlay anchor.
          const local = Boolean(button.closest('[role="dialog"]'))
          setInlineMenu(local)
          setMenuPosition(local
            ? { width: inHive ? '100%' : position.width, maxWidth: 'calc(100vw - 24px)', maxHeight: position.maxHeight, left: 0,
                ...(position.top !== undefined ? { top: 'calc(100% + 6px)' } : { bottom: 'calc(100% + 6px)' }) }
            : position)
          setQuery('')
          setOpen(true)
        }}
      >
        <span className="model-picker__value">{translate(current || models.find((model) => model.value === current)?.label || translate("загрузка моделей…"))}</span>
        <span className="model-picker__chevron" aria-hidden="true"><UiIcon name="chevron-down" size={12} /></span>
      </button>

      {catalogue ? (inlineMenu ? catalogue : createPortal(catalogue, document.body)) : null}
      {anchor&&hintModel ? createPortal(
        <div className="model-picker__facts" role="tooltip" style={modelHintPosition(anchor.rect,window.innerWidth,window.innerHeight,menu.current?.getBoundingClientRect())}>
          <strong>{translate('Возможности модели')}</strong>
          <dl>{modelCapabilityFacts(hintModel.descriptor,hintModel.reasoningEfforts).map(fact=><div key={fact.label}><dt>{fact.label}</dt><dd>{fact.value}</dd></div>)}</dl>
          <small>{translate('Только сведения каталога Core; прочерк означает отсутствие данных.')}</small>
        </div>,document.body) : null}
    </div>
  )
}

function latest(events: readonly CoreEvent[], eventType: string): CoreEvent | null {
  return events.find((event) => event.eventType === eventType) ?? null
}

/** Provider kinds that answer a catalogue request; Codex keeps its own list. */
type CatalogProvider = Exclude<ChatProviderMode, 'codex_cli'>

/**
 * Catalogue request for one composer route.
 *
 * Core resolves the profile first: without it the request answers for the
 * profile active in settings, which is a different vendor whenever several
 * OpenAI-compatible keys are stored.
 */
function catalogRequest(
  mode: ModelTier,
  provider: CatalogProvider,
  profileId: ProviderProfileId | null
): { mode: ModelTier; provider: CatalogProvider; profileId?: ProviderProfileId } {
  return {
    mode,
    provider,
    ...(provider === 'openai_compatible' && profileId ? { profileId } : {})
  }
}

/**
 * Whether a broadcast catalogue belongs to this picker's route.
 *
 * Settings, the operations panel and the composer ask for different routes,
 * while Core broadcasts every answer to all listeners. Without this check the
 * composer shows the models of whichever answer arrived last.
 */
function catalogMatchesScope(
  parsed: Record<string, unknown>,
  provider: CatalogProvider,
  profileId: ProviderProfileId | null
): boolean {
  const projection = asRecord(parsed['provider_catalog'])
  const identity = asRecord(projection?.['provider'])
  const profile = typeof identity?.['profile_id'] === 'string' ? identity['profile_id'] : null
  const vendor = typeof identity?.['id'] === 'string' ? identity['id'] : null
  const transport = typeof identity?.['transport'] === 'string' ? identity['transport'] : null
  const ids = [profile, vendor].filter((value): value is string => value !== null)
  // An older Core build answers without a projection at all; such an event
  // carries no route identity and cannot be attributed to another vendor.
  if (ids.length === 0 && transport === null) return true
  if (provider === 'openai_compatible') {
    // Every stored vendor profile is a distinct route with its own model ids.
    if (profileId !== null) return ids.includes(profileId)
    // Without an explicit profile Core answers for its default compatible
    // route. LiteRouter shares the same transport, so the transport alone does
    // not identify the answer: the vendor id must not belong to a route of
    // another kind.
    if (ids.length === 0) return transport === 'openai_compatible'
    return ids.every((id) => !OTHER_TRANSPORT_IDS.includes(id))
      || ids.includes('openai_compatible')
      || ids.includes('custom_openai_compatible')
  }
  // LiteRouter, Responses and Ollama report their transport name as their id,
  // while a compatible vendor reports its own name — never the transport.
  return ids.includes(provider)
}

/** Core route ids that belong to a transport other than the compatible one. */
const OTHER_TRANSPORT_IDS: readonly string[] = ['literouter', 'openai_responses', 'ollama', 'local', 'mock']

function parseJson(payload: string): Record<string, unknown> {
  try {
    const value: unknown = JSON.parse(payload)
    return typeof value === 'object' && value !== null ? (value as Record<string, unknown>) : {}
  } catch {
    return {}
  }
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null ? value as Record<string, unknown> : null
}
