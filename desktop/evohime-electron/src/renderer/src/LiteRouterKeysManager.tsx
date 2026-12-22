import { useState } from 'react'
import type { ConnectionState, LiteRouterKeySummary } from '@shared/api'
import { useProviderState } from './provider-state'
import { useShellApi } from './shell-api'
import { translate } from './i18n'

/** Secret-free manager for named LiteRouter credentials stored by the shell. */
export function LiteRouterKeysManager({ connection, onChanged }: { connection: ConnectionState; onChanged?: () => void }): React.JSX.Element {
  const api = useShellApi()
  const { summary, apply } = useProviderState()
  const keys: readonly LiteRouterKeySummary[] = summary?.liteRouterKeys ?? []
  const selected = keys.find((key) => key.selected) ?? keys[0]
  const [mode, setMode] = useState<'add' | 'edit' | null>(null)
  const [name, setName] = useState('')
  const [apiKey, setApiKey] = useState('')
  const [busy, setBusy] = useState(false)
  const [status, setStatus] = useState<string | null>(null)
  const [failed, setFailed] = useState(false)

  // Saving credentials is local; account verification is a separate read-only Core operation.
  const disabled = !api || busy
  const editing = mode !== null
  const closeEditor = () => {
    setMode(null)
    setName('')
    setApiKey('')
  }
  const openEditor = (next: 'add' | 'edit') => {
    setMode(next)
    setName(next === 'edit' ? selected?.name ?? '' : '')
    setApiKey('')
    setStatus(null)
    setFailed(false)
  }

  const selectKey = async (keyId: string) => {
    if (!api) return
    setBusy(true)
    setStatus(null)
    setFailed(false)
    try {
      const outcome = await api.invoke('provider.selectLiteRouterKey', { keyId })
      if (!outcome.ok) { setFailed(true); setStatus(outcome.message); return }
      closeEditor()
      apply(outcome.value.summary)
      onChanged?.()
      setStatus('Ключ выбран')
    } catch { setFailed(true); setStatus('Не удалось изменить ключ LiteRouter.') } finally { setBusy(false) }
  }

  const saveKey = async () => {
    if (!api || !mode || (mode === 'edit' && !selected)) return
    setBusy(true)
    setStatus(null)
    setFailed(false)
    try {
      const outcome = await api.invoke('provider.saveLiteRouterKey', {
        ...(mode === 'edit' && selected ? { keyId: selected.id } : {}),
        name: name.trim(),
        apiKey: apiKey.trim()
      })
      if (!outcome.ok) { setFailed(true); setStatus(outcome.message); return }
      apply(outcome.value.summary)
      closeEditor()
      onChanged?.()
      setStatus('Ключ сохранён. Подключение проверяется отдельно.')
    } catch { setFailed(true); setStatus('Не удалось изменить ключ LiteRouter.') } finally { setBusy(false) }
  }

  const removeKey = async () => {
    if (!api || !selected || !window.confirm(translate('Удалить выбранный ключ с этого устройства?'))) return
    setBusy(true)
    setStatus(null)
    setFailed(false)
    try {
      const outcome = await api.invoke('provider.removeLiteRouterKey', { keyId: selected.id })
      if (!outcome.ok) { setFailed(true); setStatus(outcome.message); return }
      closeEditor()
      apply(outcome.value.summary)
      onChanged?.()
      setStatus('Ключ удалён')
    } catch { setFailed(true); setStatus('Не удалось изменить ключ LiteRouter.') } finally { setBusy(false) }
  }

  return (
    <section className="provider-form__keys" aria-label={translate('Ключи LiteRouter')}>
      <div className="provider-form__account-head">
        <h3>{translate('Подключение LiteRouter')}</h3>
      </div>
      {keys.length > 0 ? (
        <label htmlFor="literouter-key-select">
          {translate('Активный ключ')}
          <select id="literouter-key-select" value={selected?.id ?? ''} disabled={disabled || editing}
            onChange={(event) => { void selectKey(event.target.value) }}>
            {keys.map((key, index) => (
              <option key={key.id} value={key.id}>{key.name.trim() || `${translate('Ключ')} ${index + 1}`}</option>
            ))}
          </select>
        </label>
      ) : <p className="provider-form__hint">{translate('Войдите в официальный кабинет, создайте API-ключ и вставьте его сюда.')}</p>}
      {!editing ? (
        <div className="provider-form__actions">
          <button type="button" disabled={disabled} onClick={() => openEditor('add')}>{translate(keys.length > 0 ? 'Добавить ключ' : 'Подключить LiteRouter')}</button>
          {selected ? <button type="button" disabled={disabled} onClick={() => openEditor('edit')}>{translate('Изменить ключ')}</button> : null}
          {keys.length === 0 ? <button type="button" onClick={() => { void api?.openExternal('https://literouter.com/api_dashboard_api_keys.php') }}>{translate('Войти в кабинет')}</button> : null}
        </div>
      ) : (
        <form className="provider-form__key-editor" onSubmit={(event) => { event.preventDefault(); void saveKey() }}>
          <p className="provider-form__hint">{translate('Ключи шифруются средствами Windows и хранятся только на этом устройстве.')}</p>
          <label htmlFor="literouter-key-name">{translate('Название ключа')}
            <input id="literouter-key-name" value={name} maxLength={80} disabled={disabled} placeholder={translate('например, Работа')}
              onChange={(event) => setName(event.target.value)} />
          </label>
          <label htmlFor="literouter-key-value">{translate('Ключ API')}
            <input id="literouter-key-value" type="password" autoComplete="new-password" spellCheck={false} value={apiKey} disabled={disabled}
              placeholder={mode === 'edit' ? translate('сохранён — введи новый, чтобы заменить') : 'lr_…'}
              onChange={(event) => setApiKey(event.target.value)} />
          </label>
          <div className="provider-form__actions">
            <button type="submit" disabled={disabled || (mode === 'add' && (!name.trim() || !apiKey.trim()))}>{translate('Сохранить')}</button>
            <button type="button" disabled={busy} onClick={closeEditor}>{translate('Отмена')}</button>
            {mode === 'edit' && selected ? <button type="button" disabled={disabled} onClick={() => { void removeKey() }}>{translate('Удалить ключ')}</button> : null}
            {mode === 'add' ? <button type="button" onClick={() => { void api?.openExternal('https://literouter.com/api_dashboard_api_keys.php') }}>{translate('Войти в кабинет')}</button> : null}
          </div>
        </form>
      )}
      {connection !== 'connected' && keys.length > 0 ? <p className="provider-form__hint">{translate('Ключ сохранён локально. Проверка доступна после подключения Core.')}</p> : null}
      {status !== null ? <p role={failed ? "alert" : "status"} className={failed ? "shell__reason" : "provider-form__hint"}>{translate(status)}</p> : null}
    </section>
  )
}
