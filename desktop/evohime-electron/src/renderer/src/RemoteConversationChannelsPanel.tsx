import { translate, useAppLocale } from './i18n'
import { useEffect, useState } from 'react'
import { useShellApi } from './shell-api'
import type { ConnectionState } from '@shared/api'

export function RemoteConversationChannelsPanel({ connection, events }: { readonly connection: ConnectionState; readonly events: readonly { readonly eventType: string; readonly payload: string }[] }): React.JSX.Element {
  const api = useShellApi()
  const locale = useAppLocale()
  const [id, setId] = useState('')
  const [version, setVersion] = useState('0')
  const [payload, setPayload] = useState('')
  const [result, setResult] = useState('')
  const [message, setMessage] = useState('')
  const en = locale === 'en'
  useEffect(() => {
    const event = events.find(item => item.eventType === 'remote_conversation_channels.result')
    if (event) setResult(event.payload)
  }, [events])
  const send = async (operation: 'save' | 'inspect' | 'revoke'): Promise<void> => {
    const expectedVersion = Number(version)
    if (!api || connection !== 'connected' || !id.trim() ||
        !/^\d+$/.test(version) || !Number.isSafeInteger(expectedVersion) ||
        (operation === 'save' && !payload.trim())) {
      setMessage(en ? 'Connection, channel ID, version and configuration are required.' : 'Нужны подключение, ID канала, версия и конфигурация.')
      return
    }
    const response = await api.invoke('core.remoteConversationChannels', {
      operation,
      connectionId: id.trim(),
      payload: operation === 'save' ? payload.trim() : '',
      expectedVersion,
      idempotencyKey: crypto.randomUUID(),
    })
    setMessage(response.ok ? '' : response.message)
  }
  return <section aria-label="Remote Conversation Channels">
    <h3>Remote Conversation Channels</h3>
    <p>{en ? 'External transport is unavailable. You can save an inactive configuration, inspect its version and revoke it. Pairing and incoming messages are disabled until an authenticated adapter is available.' : 'Внешняя связь недоступна. Можно сохранить неактивную конфигурацию, посмотреть её версию и отозвать. Привязка и получение сообщений отключены до появления адаптера с аутентификацией.'}</p>
    <label>Connection ID <input value={id} onChange={event => { setId(event.target.value); setVersion('0'); setResult('') }} maxLength={128}/></label>
    <label>{en ? 'Stored version (from inspect)' : 'Версия записи (из inspect)'} <input value={version} onChange={event => setVersion(event.target.value)} inputMode="numeric" maxLength={16}/></label>
    <label>Channel JSON <textarea value={payload} onChange={event => setPayload(event.target.value)} maxLength={64 * 1024}/></label>
    <div>{(['save', 'inspect', 'revoke'] as const).map(operation => <button key={operation} type="button" onClick={() => void send(operation)}>{translate(operation)}</button>)}</div>
    {result ? <pre>{translate(result)}</pre> : null}
    {message ? <p role="status">{translate(message)}</p> : null}
  </section>
}
