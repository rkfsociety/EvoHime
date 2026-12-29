import { useId, useRef, useState } from 'react'
import type { ConnectionState, ProviderKind, ProviderProfileId, ProviderSummary } from '@shared/api'
import { useProviderState } from './provider-state'
import { useShellApi } from './shell-api'
import { translate } from './i18n'

type CredentialFamily = NonNullable<ProviderSummary['credentialFamilies']>[number]

interface Props {
  readonly provider: Exclude<ProviderKind, 'ollama'>
  readonly profileId?: ProviderProfileId
  readonly family: CredentialFamily | undefined
  readonly routeReady: boolean
  readonly settingsBusy: boolean
  readonly connection: ConnectionState
  readonly onBusyChange: (busy: boolean) => void
  readonly onChanged: (summary: ProviderSummary) => void
}

/** One owner-controlled, write-only credential editor for every authenticated provider route. */
export function ProviderKeysManager({
  provider, profileId, family, routeReady, settingsBusy, connection, onBusyChange, onChanged
}: Props): React.JSX.Element {
  const api = useShellApi()
  const { apply, refresh } = useProviderState()
  const scope = { provider, ...(provider === 'openai_compatible' && profileId ? { profileId } : {}) }
  const keys = family?.keys ?? []
  const active = keys.find(key => key.id === family?.selectedKeyId)
  const [focusedId, setFocusedId] = useState<string | null>(null)
  const focused = keys.find(key => key.id === focusedId) ?? active ?? keys[0]
  const [mode, setMode] = useState<'add' | 'edit' | null>(null)
  const [name, setName] = useState('')
  const [apiKey, setApiKey] = useState('')
  const [busy, setBusy] = useState(false)
  const inFlight = useRef(false)
  const [status, setStatus] = useState<{ failed: boolean; message: string } | null>(null)
  const id = useId()
  const disabled = !api || !routeReady || !family || busy || settingsBusy
  const editing = mode !== null

  const closeEditor = () => {
    setMode(null)
    setName('')
    setApiKey('')
  }

  const openEditor = (next: 'add' | 'edit') => {
    if (disabled) return
    setMode(next)
    setName(next === 'edit' ? focused?.name ?? '' : '')
    setApiKey('')
    setStatus(null)
  }

  const begin = () => {
    if (disabled || inFlight.current) return false
    inFlight.current = true
    setBusy(true)
    onBusyChange(true)
    setStatus(null)
    return true
  }
  const end = () => {
    inFlight.current = false
    setBusy(false)
    onBusyChange(false)
  }
  const fail = () => setStatus({ failed: true, message: 'Не удалось изменить ключ. Обновите список ключей.' })
  const reload = async () => {
    if (!api || busy || settingsBusy || inFlight.current) return
    inFlight.current = true
    setBusy(true)
    onBusyChange(true)
    try {
      const current = await refresh()
      if (current === null) { fail(); return }
      closeEditor()
      setStatus(null)
    } catch { fail() } finally { end() }
  }
  const finish = (summary: ProviderSummary, message: string) => {
    // The form may hold unsaved model/rate-limit fields. Update the shared
    // inventory but do not reset those drafts or activate a different provider.
    onChanged(summary)
    apply(summary)
    closeEditor()
    setStatus({ failed: false, message })
  }

  const activate = async () => {
    if (!api || !family || !focused || focused.id === active?.id || !focused.configured || !begin()) return
    try {
      const outcome = await api.invoke('provider.credentials.select', { ...scope, keyId: focused.id, expectedRevision: family.revision })
      if (!outcome.ok) { fail(); return }
      finish(outcome.value.summary, 'Ключ выбран')
    } catch { fail() } finally { end() }
  }

  const save = async () => {
    if (!api || !family || mode === null || (mode === 'edit' && !focused) || !name.trim()
      || (mode === 'add' && !apiKey.trim()) || !begin()) return
    try {
      const outcome = await api.invoke('provider.credentials.save', {
        ...scope, expectedRevision: family.revision,
        ...(mode === 'edit' && focused ? { keyId: focused.id } : {}),
        name: name.trim(), apiKey: apiKey.trim()
      })
      if (!outcome.ok) { fail(); return }
      if (mode === 'add') {
        const updated = outcome.value.summary.credentialFamilies?.find(value =>
          value.provider === provider && value.profileId === scope.profileId)
        const added = updated?.keys.filter(key => !keys.some(previous => previous.id === key.id))
        if (added?.length === 1) setFocusedId(added[0]!.id)
      }
      finish(outcome.value.summary, mode === 'add'
        ? 'Ключ сохранён. Выберите его активным для использования.'
        : 'Ключ сохранён. Подключение проверяется отдельно.')
    } catch { fail() } finally { end() }
  }

  const remove = async () => {
    if (!api || !family || !focused || disabled || inFlight.current
      || !window.confirm(translate('Удалить выбранный ключ с этого устройства?')) || !begin()) return
    try {
      const outcome = await api.invoke('provider.credentials.remove', { ...scope, keyId: focused.id, expectedRevision: family.revision })
      if (!outcome.ok) { fail(); return }
      setFocusedId(null)
      finish(outcome.value.summary, 'Ключ удалён')
    } catch { fail() } finally { end() }
  }

  return (
    <section className="provider-form__keys" aria-label={translate('Ключи провайдера')}>
      <div className="provider-form__account-head">
        <h3>{translate('Ключи провайдера')}</h3>
      </div>
      {!routeReady ? <p className="provider-form__hint" role="status">{translate(keys.length > 0
        ? 'Верните сохранённый адрес, чтобы управлять его ключами.'
        : 'Сначала сохраните адрес и настройки провайдера.')}</p> : null}
      <p className="provider-form__hint">{active
        ? <>{translate('Активный ключ')}: {active.name || translate('Ключ')}</>
        : translate('Активный ключ не выбран')}</p>
      {keys.length > 0 ? (
        <label htmlFor={id + '-select'}>
          {translate('Сохранённые ключи')}
          <select id={id + '-select'} value={focused?.id ?? ''} disabled={disabled || editing}
            onChange={(event) => { setFocusedId(event.target.value); setStatus(null) }}>
            {keys.map((key, index) => (
              <option key={key.id} value={key.id}>{key.name.trim() || `${translate('Ключ')} ${index + 1}`}</option>
            ))}
          </select>
        </label>
      ) : null}
      {!editing ? (
        <div className="provider-form__actions">
          <button type="button" disabled={disabled} onClick={() => openEditor('add')}>{translate('Добавить ключ')}</button>
          {focused ? <>
            <button type="button" disabled={disabled || focused.id === active?.id || !focused.configured}
              onClick={() => { void activate() }}>{translate('Сделать активным')}</button>
            <button type="button" disabled={disabled} onClick={() => openEditor('edit')}>{translate('Изменить ключ')}</button>
            <button type="button" disabled={disabled} onClick={() => { void remove() }}>{translate('Удалить ключ')}</button>
          </> : null}
        </div>
      ) : (
        <form className="provider-form__key-editor" onSubmit={(event) => { event.preventDefault(); void save() }}>
          <p className="provider-form__hint">{translate('Ключи шифруются средствами Windows и хранятся только на этом устройстве.')}</p>
          <label htmlFor={id + '-name'}>{translate('Название ключа')}
            <input id={id + '-name'} value={name} maxLength={80} disabled={disabled}
              placeholder={translate('например, Работа')} onChange={(event) => setName(event.target.value)} />
          </label>
          <label htmlFor={id + '-value'}>{translate('Ключ API')}
            <input id={id + '-value'} type="password" autoComplete="new-password" spellCheck={false} value={apiKey} disabled={disabled}
              placeholder={mode === 'edit' ? translate('сохранён — введи новый, чтобы заменить') : ''}
              onChange={(event) => setApiKey(event.target.value)} />
          </label>
          <div className="provider-form__actions">
            <button type="submit" disabled={disabled || !name.trim() || (mode === 'add' && !apiKey.trim())}>{translate('Сохранить')}</button>
            <button type="button" disabled={busy} onClick={closeEditor}>{translate('Отмена')}</button>
          </div>
        </form>
      )}
      {connection !== 'connected' && keys.length > 0 ? <p className="provider-form__hint">{translate('Ключ сохранён локально. Проверка доступна после подключения Core.')}</p> : null}
      {status ? <p role={status.failed ? 'alert' : 'status'} className={status.failed ? 'shell__reason' : 'provider-form__hint'}>{translate(status.message)}</p> : null}
      {status?.failed ? <button type="button" disabled={!api || busy || settingsBusy}
        onClick={() => { void reload() }}>{translate('Обновить список ключей')}</button> : null}
    </section>
  )
}
