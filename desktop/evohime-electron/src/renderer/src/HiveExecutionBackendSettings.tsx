import { useCallback, useEffect, useRef, useState } from 'react'
import type { CodexModel, CodexRateLimit, CodexRateLimitWindow, CodexStatus, CoreEvent } from '@shared/api'
import { CodexRateLimits } from './CodexRateLimits'
import { formatDateTime, translate } from './i18n'
import { useShellApi } from './shell-api'

export type HiveExecutionBackend = 'model_gateway' | 'codex_cli'

export interface HiveCodexAdmissionView {
  readonly available: boolean
  readonly limited: boolean
  readonly reason: string
  readonly retryAtMs: number | null
}

export interface HiveBackendSelection {
  readonly backend: HiveExecutionBackend
  readonly model: string | null
  readonly effort: string | null
}

export function readHiveBackendResult(event: CoreEvent | undefined): { accepted: boolean; error?: string } | null {
  if (event?.eventType !== 'hive_settings.saved') return null
  try {
    const value = JSON.parse(event.payload) as Record<string, unknown>
    if (value['setting_key'] !== 'hive_execution_backend' || typeof value['accepted'] !== 'boolean') return null
    const code = value['error_code']
    return {
      accepted: value['accepted'],
      ...(typeof code === 'string' && /^[a-z0-9_]{1,80}$/.test(code) ? { error: code } : {})
    }
  } catch { return null }
}

function validPercent(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 && value <= 100
}

function validWindow(value: CodexRateLimitWindow | null | undefined): CodexRateLimitWindow | null {
  if (!value || !validPercent(value.remainingPercent) || !validPercent(value.usedPercent)) return null
  return {
    usedPercent: value.usedPercent,
    remainingPercent: value.remainingPercent,
    resetsAt: typeof value.resetsAt === 'number' && Number.isSafeInteger(value.resetsAt) && value.resetsAt > 0 ? value.resetsAt : null,
    windowDurationMins: typeof value.windowDurationMins === 'number' && Number.isSafeInteger(value.windowDurationMins) && value.windowDurationMins > 0 ? value.windowDurationMins : null
  }
}

/** No API estimate or placeholder zero is a Codex account window. */
export function observedHiveCodexLimits(status: CodexStatus | null): readonly CodexRateLimit[] {
  if (!status || !status.installed || !status.available || !status.loggedIn || status.error ||
      typeof status.lastUpdatedMs !== 'number' || !Number.isSafeInteger(status.lastUpdatedMs) || status.lastUpdatedMs <= 0 ||
      !Array.isArray(status.rateLimits)) return []
  return status.rateLimits.flatMap((limit) => {
    const primary = validWindow(limit.primary)
    const secondary = validWindow(limit.secondary)
    const individual = validPercent(limit.individualRemainingPercent) ? limit.individualRemainingPercent : null
    if (!primary && !secondary && individual === null) return []
    return [{ ...limit, primary, secondary, individualRemainingPercent: individual,
      individualResetsAt: typeof limit.individualResetsAt === 'number' && Number.isSafeInteger(limit.individualResetsAt) && limit.individualResetsAt > 0 ? limit.individualResetsAt : null }]
  })
}

export function useHiveCodexStatus(enabled: boolean) {
  const api = useShellApi()
  const [status, setStatus] = useState<CodexStatus | null>(null)
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState(false)
  const generation = useRef(0)
  const load = useCallback(async (refresh: boolean) => {
    if (!api || !enabled) return
    const current = ++generation.current
    setBusy(true)
    setFailed(false)
    try {
      const outcome = await api.invoke(refresh ? 'codex.refresh' : 'codex.getStatus', {})
      if (current !== generation.current) return
      setStatus(outcome.ok ? outcome.value : null)
      setFailed(!outcome.ok)
    } catch {
      if (current === generation.current) { setStatus(null); setFailed(true) }
    } finally {
      if (current === generation.current) setBusy(false)
    }
  }, [api, enabled])
  useEffect(() => {
    if (enabled) void load(false)
    else { setStatus(null); setBusy(false); setFailed(false) }
    return () => { generation.current += 1 }
  }, [enabled, load])
  return { status, busy, failed, enabled, refresh: () => void load(true) }
}

export type HiveCodexStatusView = ReturnType<typeof useHiveCodexStatus>

export function HiveCodexLimitView({ view, admission }: {
  readonly view: HiveCodexStatusView
  readonly admission?: HiveCodexAdmissionView | null
}): React.JSX.Element {
  const status = view.status
  const windows = view.failed || view.busy ? [] : observedHiveCodexLimits(status)
  const updated = typeof status?.lastUpdatedMs === 'number' && Number.isSafeInteger(status.lastUpdatedMs) && status.lastUpdatedMs > 0
    ? formatDateTime(new Date(status.lastUpdatedMs)) : null
  return (
    <div className="hive-codex-limits" data-testid="hive-codex-limits">
      {admission ? <small role="status">{translate(admission.limited ? 'Core ожидает лимита Codex'
        : admission.available ? 'Core допускает запуск Codex' : 'Codex недоступен для Улья')}
        {admission.reason ? ` · ${translate(admission.reason)}` : ''}
        {admission.limited && admission.retryAtMs !== null ? ` · ${translate('Проверка')}: ${formatDateTime(new Date(admission.retryAtMs))}` : ''}
      </small> : <small>{translate('Состояние допуска Core неизвестно')}</small>}
      {windows.length ? <CodexRateLimits rateLimits={windows} /> : <small>{translate('Лимиты Codex пока недоступны')}</small>}
      {updated ? <small>{translate('Наблюдалось')}: {updated}</small> : null}
      <button type="button" className="hive-link-button" disabled={!view.enabled || view.busy} onClick={view.refresh}>
        {translate(view.busy ? 'Обновление…' : 'Обновить')}
      </button>
    </div>
  )
}

function efforts(model: CodexModel | undefined): readonly string[] {
  if (!model) return []
  return [...new Set((model.supportedReasoningEfforts ?? []).filter((value) => /^[a-z0-9_]{1,24}$/.test(value)))]
}

export function hiveCodexEffortLabel(effort: string): string {
  const labels: Record<string, string> = {
    none: 'Выкл', minimal: 'Минимальный', low: 'Низкий', medium: 'Средний',
    high: 'Высокий', xhigh: 'Очень высокий', max: 'Максимальный'
  }
  return translate(labels[effort] ?? effort)
}

function defaultEffort(model: CodexModel | undefined): string {
  const allowed = efforts(model)
  return allowed.includes(model?.defaultReasoningEffort ?? '') ? model!.defaultReasoningEffort : allowed[0] ?? ''
}

interface Pending {
  readonly selection: HiveBackendSelection
  readonly sequence: number
  readonly coreInstanceId: string | undefined
  readonly sessionEpoch: number | undefined
  readonly acknowledged: boolean
}

interface EditorProps {
  readonly connected: boolean
  readonly saved: HiveBackendSelection
  readonly draftBackend: HiveExecutionBackend
  readonly onBackendChange: (backend: HiveExecutionBackend) => void
  readonly view: HiveCodexStatusView
  readonly admission: HiveCodexAdmissionView | null
  readonly resultEvent: CoreEvent | undefined
  readonly requestSnapshot: () => void
}

export function HiveExecutionBackendSettings({ connected, saved, draftBackend, onBackendChange, view, admission, resultEvent, requestSnapshot }: EditorProps): React.JSX.Element {
  const api = useShellApi()
  const [model, setModel] = useState(saved.model ?? '')
  const [effort, setEffort] = useState(saved.effort ?? '')
  const [pending, setPending] = useState<Pending | null>(null)
  const [message, setMessage] = useState<'idle' | 'saved' | 'rejected' | 'unconfirmed'>('idle')
  const [errorCode, setErrorCode] = useState('')
  const status = view.status
  const models = status?.available && status.loggedIn && !view.failed && Array.isArray(status.models) ? status.models : []
  const selectedModel = models.find((item) => item.model === model)
  const selectedEfforts = efforts(selectedModel)
  const ready = Boolean(status?.installed && status.available && status.loggedIn && !status.error && !view.busy && !view.failed && selectedModel &&
    selectedEfforts.includes(effort))
  const changed = draftBackend !== saved.backend ||
    (draftBackend === 'codex_cli' && (model !== (saved.model ?? '') || effort !== (saved.effort ?? '')))

  useEffect(() => { setModel(saved.model ?? ''); setEffort(saved.effort ?? '') }, [saved.backend, saved.model, saved.effort])
  useEffect(() => {
    if (draftBackend !== 'codex_cli' || !models.length || model) return
    const initial = models.find((item) => item.isDefault) ?? models[0]
    if (initial) { setModel(initial.model); setEffort(defaultEffort(initial)) }
  }, [draftBackend, models, model])
  useEffect(() => {
    if (!selectedModel || effort || !selectedEfforts.length) return
    setEffort(defaultEffort(selectedModel))
  }, [selectedModel, effort, selectedEfforts.length])

  useEffect(() => {
    if (!pending || !resultEvent || resultEvent.sequenceId <= pending.sequence ||
        (pending.coreInstanceId && resultEvent.coreInstanceId !== pending.coreInstanceId) ||
        (pending.sessionEpoch !== undefined && resultEvent.sessionEpoch !== pending.sessionEpoch)) return
    const result = readHiveBackendResult(resultEvent)
    if (!result) return
    if (!result.accepted) {
      setPending(null)
      setMessage('rejected')
      setErrorCode(result.error ?? '')
    } else if (!pending.acknowledged) {
      setPending({ ...pending, acknowledged: true })
      requestSnapshot()
    }
  }, [pending, resultEvent, requestSnapshot])

  useEffect(() => {
    if (!pending?.acknowledged) return
    const target = pending.selection
    if (saved.backend !== target.backend || (target.backend === 'codex_cli' &&
        (saved.model !== target.model || (target.effort !== null && saved.effort !== target.effort)))) return
    setPending(null)
    setMessage('saved')
    onBackendChange(saved.backend)
  }, [pending, saved.backend, saved.model, saved.effort, onBackendChange])

  useEffect(() => {
    if (!pending) return
    const timer = window.setTimeout(() => { setPending(null); setMessage('unconfirmed'); requestSnapshot() }, 30000)
    return () => window.clearTimeout(timer)
  }, [pending, requestSnapshot])

  const apply = async (): Promise<void> => {
    if (!api || pending || !connected || !changed || (draftBackend === 'codex_cli' && !ready)) return
    const selection: HiveBackendSelection = draftBackend === 'codex_cli'
      ? { backend: draftBackend, model, effort: effort || null } : { backend: draftBackend, model: null, effort: null }
    setMessage('idle')
    setErrorCode('')
    setPending({ selection, sequence: resultEvent?.sequenceId ?? -1, coreInstanceId: resultEvent?.coreInstanceId, sessionEpoch: resultEvent?.sessionEpoch, acknowledged: false })
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_execution_backend',
        value: JSON.stringify(selection.backend === 'codex_cli' ? { backend: selection.backend, model: selection.model,
          ...(selection.effort ? { reasoning_effort: selection.effort } : {}) } : { backend: selection.backend })
      })
      // Shell accepted means queued; Core's fresh saved event/snapshot is still required.
      if (!outcome.ok || !outcome.value.accepted) {
        setPending(null)
        setMessage('rejected')
      }
    } catch {
      setPending(null)
      setMessage('unconfirmed')
    }
  }

  return (
    <section className="hive-settings-section hive-provider-route" aria-label={translate('Исполнитель Улья')}>
      <h3 className="hive-settings-section__title">{translate('Исполнитель Улья')}</h3>
      <label className="hive-provider">
        <span>{translate('Исполнитель')}</span>
        <select aria-label={translate('Исполнитель Улья')} value={draftBackend} disabled={!connected || pending !== null}
          onChange={(event) => { onBackendChange(event.target.value as HiveExecutionBackend); setMessage('idle'); setErrorCode('') }}>
          <option value="model_gateway">{translate('API-провайдер')}</option>
          <option value="codex_cli">Codex CLI · ChatGPT</option>
        </select>
      </label>
      <small className="hive-settings-hint">{translate('Активный исполнитель')}: {saved.backend === 'codex_cli' ? 'Codex CLI' : translate('API-провайдер')}</small>
      {draftBackend === 'codex_cli' ? (
        <>
          <div className="hive-settings-modal__row">
            <small role="status" className="hive-settings-hint">
              {translate(view.busy ? 'Проверяем вход в Codex…' : view.failed || !status ? 'Состояние Codex недоступно'
                : !status.installed ? 'Codex CLI не установлен' : !status.loggedIn ? 'Требуется вход через ChatGPT'
                  : !status.available || status.error ? 'Codex CLI недоступен' : 'Codex CLI готов')}
            </small>
            <button type="button" disabled={!view.enabled || view.busy || pending !== null} onClick={view.refresh}>{translate('Обновить')}</button>
          </div>
          <div className="hive-settings-modal__grid hive-settings-modal__grid--balanced">
            <label className="hive-provider">
              <span>{translate('Модель Codex Улья')}</span>
              <select aria-label={translate('Модель Codex Улья')} value={model} disabled={!connected || pending !== null || view.busy || !models.length}
                onChange={(event) => { const next = models.find((item) => item.model === event.target.value); setModel(event.target.value); setEffort(defaultEffort(next)); setMessage('idle') }}>
                {!model || !selectedModel ? <option value={model} disabled>{model || translate('Модель ещё не известна')}</option> : null}
                {models.map((item) => <option key={item.id} value={item.model}>{item.displayName || item.model}</option>)}
              </select>
            </label>
            <label className="hive-provider">
              <span>{translate('Рассуждения Codex Улья')}</span>
              <select aria-label={translate('Рассуждения Codex Улья')} value={effort} disabled={!connected || pending !== null || !selectedEfforts.length}
                onChange={(event) => { setEffort(event.target.value); setMessage('idle') }}>
                {!selectedEfforts.includes(effort) ? <option value={effort} disabled>{effort || translate('Не сообщено')}</option> : null}
                {selectedEfforts.map((value) => <option value={value} key={value}>{hiveCodexEffortLabel(value)}</option>)}
              </select>
            </label>
          </div>
          <HiveCodexLimitView view={view} admission={saved.backend === 'codex_cli' ? admission : null} />
          <small className="hive-settings-hint">{translate('Используется вход в Codex через ChatGPT. API-ключи и их лимиты сохраняются, но не используются; автоматического перехода на API нет.')}</small>
          <small className="hive-settings-hint">{translate('После потери процесса сессия Codex не возобновляется автоматически. Требуется сверка результата.')}</small>
        </>
      ) : null}
      <button type="button" className="hive-settings-btn--primary" disabled={!connected || pending !== null || !changed || (draftBackend === 'codex_cli' && !ready)} onClick={() => void apply()}>
        {translate(pending ? 'Сохранение…' : 'Применить исполнителя')}
      </button>
      {pending ? <small role="status" className="hive-settings-hint">{translate('Ожидается подтверждение Core')}</small> : null}
      {message === 'saved' ? <small role="status" className="hive-settings-hint hive-settings-hint--success">{translate('Исполнитель Улья сохранён')}</small> : null}
      {message === 'rejected' ? <p role="alert" className="hive-console__error">{translate('Core отклонил исполнителя Улья.')}{errorCode ? ` (${errorCode})` : ''}</p> : null}
      {message === 'unconfirmed' ? <p role="alert" className="hive-console__error">{translate('Core не подтвердил смену исполнителя. Проверьте активный исполнитель.')}</p> : null}
    </section>
  )
}
