import { useEffect, useRef, useState } from 'react'
import type { AntigravityProbeStatus } from '@shared/antigravity-probe'
import { useShellApi } from './shell-api'
import { translate } from './i18n'

/** Inspection only. Never changes the active chat route or sends a model prompt. */
export function AntigravityCatalogPreview({ connected, contextKey }: {
  readonly connected: boolean
  readonly contextKey: string
}): React.JSX.Element {
  const api = useShellApi()
  const generation = useRef(0)
  const [status, setStatus] = useState<AntigravityProbeStatus | null>(null)
  const [busy, setBusy] = useState(false)
  const [failed, setFailed] = useState(false)
  const [draftModel, setDraftModel] = useState('')
  useEffect(() => {
    generation.current += 1
    setStatus(null); setBusy(false); setFailed(false); setDraftModel('')
    return () => { generation.current += 1 }
  }, [api, connected, contextKey])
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
    <details className="model-picker__hint">
      <summary>Antigravity CLI</summary>
      <small role="status">{translate('Исполнение пока недоступно')}</small>
      <small>{translate('Это список идентификаторов CLI. Возможности ACP и уровни размышлений отдельно не проверены; текущая модель чата не изменится.')}</small>
      <button type="button" disabled={!connected || !api || busy} onClick={() => void probe()}>
        {translate(busy ? 'Проверяем Antigravity…' : 'Проверить и показать модели')}
      </button>
      {failed ? <small role="alert">{translate('Core не подтвердил проверку Antigravity.')}</small> : null}
      {status ? <>
        {status.installed || status.probe_error === 'not_installed' ? <small>{translate(status.installed ? 'Antigravity CLI найден' : 'Antigravity CLI не найден')}{status.cli_version ? ' · ' + status.cli_version : ''}</small> : null}
        {status.probe_error ? <small role="status">{translate(status.probe_error === 'busy' ? 'Проверка уже выполняется.' : status.probe_error === 'cleanup_unconfirmed' ? 'Завершение проверки не подтверждено; повторный запуск заблокирован.' : 'Проверка метаданных неполная.')}</small> : null}
        {status.models.length > 0 ? <label>
          {translate('Предпросмотр модели')}
          <select value={draftModel} onChange={event => setDraftModel(event.target.value)} aria-label={translate('Предпросмотр модели Antigravity')}>
            <option value="">{translate('Выберите модель для просмотра')}</option>
            {status.models.map(model => <option key={model.id} value={model.id}>{model.id}</option>)}
          </select>
        </label> : null}
        {selected ? <small>{translate('Идентификатор CLI')}: {selected.id}</small> : null}
      </> : null}
    </details>
  )
}
