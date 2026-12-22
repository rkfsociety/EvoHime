import { useEffect, useState } from 'react'
import type { ConnectionState, LiteRouterKeySummary } from '@shared/api'
import { useProviderState } from './provider-state'
import { useShellApi } from './shell-api'
import { translate } from './i18n'

/** Secret-free manager for named LiteRouter credentials stored by the shell. */
export function LiteRouterKeysManager({ connection }: { connection: ConnectionState }): React.JSX.Element {
  const api = useShellApi()
  const { summary, apply } = useProviderState()
  const keys: readonly LiteRouterKeySummary[] = summary?.liteRouterKeys ?? []
  const selected = keys.find((key) => key.selected) ?? keys[0]
  const [rename, setRename] = useState('')
  const [name, setName] = useState('')
  const [apiKey, setApiKey] = useState('')
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState<string | null>(null)

  useEffect(() => {
    setRename(selected?.name ?? '')
  }, [selected?.id, selected?.name])

  const disabled = !api || connection !== 'connected' || busy

  const selectKey = async (keyId: string) => {
    if (!api) return
    setBusy(true)
    setStatus(null)
    const outcome = await api.invoke('provider.selectLiteRouterKey', { keyId })
    setBusy(false)
    if (!outcome.ok) {
      setStatus(outcome.message)
      return
    }
    apply(outcome.value.summary)
    setStatus('Ключ выбран')
  }

  const saveRename = async () => {
    if (!api || !selected) return
    setBusy(true)
    setStatus(null)
    const outcome = await api.invoke('provider.saveLiteRouterKey', {
      keyId: selected.id,
      name: rename,
      apiKey: ''
    })
    setBusy(false)
    if (!outcome.ok) {
      setStatus(outcome.message)
      return
    }
    apply(outcome.value.summary)
    setStatus('Название ключа сохранено')
  }

  const removeKey = async () => {
    if (!api || !selected) return
    setBusy(true)
    setStatus(null)
    const outcome = await api.invoke('provider.removeLiteRouterKey', { keyId: selected.id })
    setBusy(false)
    if (!outcome.ok) {
      setStatus(outcome.message)
      return
    }
    apply(outcome.value.summary)
    setStatus('Ключ удалён')
  }

  const addKey = async () => {
    if (!api) return
    setBusy(true)
    setStatus(null)
    const outcome = await api.invoke('provider.saveLiteRouterKey', {
      name: name.trim(),
      apiKey: apiKey.trim()
    })
    setBusy(false)
    if (!outcome.ok) {
      setStatus(outcome.message)
      return
    }
    apply(outcome.value.summary)
    setName('')
    setApiKey('')
    setStatus('Ключ добавлен')
  }

  return (
    <section className="provider-form__keys" aria-label={translate('Ключи LiteRouter')}>
      <h3>{translate('Ключи LiteRouter')}</h3>
      <p className="provider-form__hint">
        {translate('Ключи шифруются средствами Windows и хранятся только на этом устройстве.')}
      </p>
      {keys.length > 0 ? (
        <>
          <label htmlFor="literouter-key-select">
            {translate('Активный ключ')}
            <select
              id="literouter-key-select"
              value={selected?.id ?? ''}
              disabled={disabled}
              onChange={(event) => { void selectKey(event.target.value) }}
            >
              {keys.map((key, index) => (
                <option key={key.id} value={key.id}>
                  {key.name.trim().length > 0 ? key.name : `${translate('Ключ')} ${index + 1}`}
                </option>
              ))}
            </select>
          </label>
          <div className="provider-form__key-row">
            <label htmlFor="literouter-key-name">
              {translate('Название ключа')}
              <input
                id="literouter-key-name"
                value={rename}
                maxLength={80}
                disabled={disabled}
                onChange={(event) => setRename(event.target.value)}
              />
            </label>
            <button type="button" disabled={disabled} onClick={() => { void saveRename() }}>
              {translate('Сохранить название')}
            </button>
            <button type="button" disabled={disabled} onClick={() => { void removeKey() }}>
              {translate('Удалить ключ')}
            </button>
          </div>
        </>
      ) : null}
      <div className="provider-form__key-row">
        <label htmlFor="literouter-new-key-name">
          {translate('Название нового ключа')}
          <input
            id="literouter-new-key-name"
            value={name}
            maxLength={80}
            disabled={disabled}
            placeholder={translate('например, Работа')}
            onChange={(event) => setName(event.target.value)}
          />
        </label>
        <label htmlFor="literouter-new-key-value">
          {translate('Новый ключ API')}
          <input
            id="literouter-new-key-value"
            type="password"
            autoComplete="off"
            spellCheck={false}
            value={apiKey}
            disabled={disabled}
            placeholder="lr_…"
            onChange={(event) => setApiKey(event.target.value)}
          />
        </label>
        <button
          type="button"
          disabled={disabled || name.trim().length === 0 || apiKey.trim().length === 0}
          onClick={() => { void addKey() }}
        >
          {translate('Добавить ключ')}
        </button>
      </div>
      {status !== null ? <p role="status" className="provider-form__hint">{translate(status)}</p> : null}
    </section>
  )
}
