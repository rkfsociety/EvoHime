import { translate } from './i18n'
import { useEffect, useRef, useState } from 'react'
import { useShellApi } from './shell-api'
import type { ConnectionState } from '@shared/api'

type Operation = 'propose' | 'transition' | 'get'
type Projection = { readonly handoff_id?: string; readonly version?: number }

export function TypedAgentHandoffContractPanel({ connection, events }: { readonly connection: ConnectionState; readonly events: readonly { readonly eventType: string; readonly payload: string }[] }): React.JSX.Element {
  const api = useShellApi()
  const [handoffId, setHandoffId] = useState('')
  const [packetJson, setPacketJson] = useState('')
  const [reason, setReason] = useState('')
  const [result, setResult] = useState<unknown>(null)
  const [observed, setObserved] = useState<{ id: string; version: number } | null>(null)
  const [message, setMessage] = useState('')
  const lastOperation = useRef<{ signature: string; key: string } | null>(null)

  useEffect(() => {
    const id = handoffId.trim()
    for (const event of events) {
      if (event.eventType !== 'typed_agent_handoff_contract.result') continue
      try {
        const payload = JSON.parse(event.payload) as Projection | null
        if (!payload || payload.handoff_id !== id) continue
        setResult(payload)
        if (typeof payload.version === 'number' && Number.isSafeInteger(payload.version) && payload.version > 0) {
          const version = payload.version
          setObserved(current => current?.id === id && current.version > version ? current : { id, version })
        }
        setMessage('')
        break
      } catch {
        setMessage('Core вернул некорректную handoff projection.')
      }
    }
  }, [events, handoffId])

  const send = async (operation: Operation): Promise<void> => {
    const id = handoffId.trim()
    if (!api || connection !== 'connected' || !id || (operation !== 'get' && (!reason.trim() || !packetJson.trim()))) {
      setMessage('Нужны подключение, handoff ID и для изменения reason и bounded JSON.')
      return
    }
    const version = observed?.id === id ? observed.version : null
    if (operation === 'transition' && version === null) {
      setMessage('Сначала получите текущую версию через get.')
      return
    }
    const expectedVersion = operation === 'transition' ? (version ?? 0) : 0
    const packet = operation === 'get' ? '' : packetJson.trim()
    const detail = operation === 'get' ? '' : reason.trim()
    const signature = JSON.stringify([operation, id, packet, detail, expectedVersion])
    const previous = lastOperation.current
    const receipt = previous?.signature === signature ? previous : { signature, key: crypto.randomUUID() }
    lastOperation.current = receipt
    const response = await api.invoke('core.typedAgentHandoffContract', {
      operation,
      handoffId: id,
      packetJson: packet,
      // Compatibility wire field only: Core derives controller identity from
      // the authenticated connection and ignores this declared actor.
      actor: operation === 'get' ? '' : 'local-controller',
      reason: detail,
      expectedVersion,
      idempotencyKey: receipt.key
    })
    if (!response.ok) setMessage(response.message)
  }

  return <section aria-label="Typed Agent Handoff Contract">
    <h3>Typed Agent Handoff</h3>
    <p>{translate("Lifecycle ownership transfer с ACK/NACK; refs и context budget проверяются Core, capabilities не наследуются.")}</p>
    <p>{translate("Identity is verified by Core. Metadata only; does not launch a task.")}</p>
    <label>Handoff ID <input value={handoffId} onChange={(event) => {
      setHandoffId(event.target.value)
      setObserved(null)
      setResult(null)
      lastOperation.current = null
    }} maxLength={512} /></label>
    <label>Reason <input value={reason} onChange={(event) => setReason(event.target.value)} maxLength={512} /></label>
    <label>Packet JSON / next state JSON <textarea value={packetJson} onChange={(event) => setPacketJson(event.target.value)} maxLength={256 * 1024} /></label>
    <p>{translate("Observed revision")}: {observed?.id === handoffId.trim() ? observed.version : '—'}</p>
    <div>{(['propose', 'transition', 'get'] as const).map((operation) => <button key={operation} type="button" onClick={() => void send(operation)}>{translate(operation)}</button>)}</div>
    {result ? <pre>{translate(JSON.stringify(result, null, 2))}</pre> : null}
    {message ? <p role="status">{translate(message)}</p> : null}
  </section>
}
