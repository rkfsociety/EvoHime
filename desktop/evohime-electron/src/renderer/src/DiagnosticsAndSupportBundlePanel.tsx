import { translate } from './i18n'
import { useEffect, useMemo, useState } from 'react'

import type { ConnectionState, CoreEvent } from '@shared/api'
import type { UpdateStatus } from '@shared/update'

import { useShellApi } from './shell-api'

interface Props {
  readonly connection: ConnectionState
  readonly events: readonly CoreEvent[]
  readonly update?: UpdateStatus | null
  readonly onUpdate?: ((status: UpdateStatus) => void) | undefined
}

export function DiagnosticsAndSupportBundlePanel({ connection, events, update, onUpdate }: Props): React.JSX.Element {
  const api = useShellApi()
  const [notice, setNotice] = useState<string | null>(null)
  const [sending, setSending] = useState(false)
  const [saving, setSaving] = useState(false)
  const [hours, setHours] = useState<1 | 24 | 168 | 336>(24)
  const [checking, setChecking] = useState(false)
  const [conversationId, setConversationId] = useState('')
  const [runId, setRunId] = useState('')
  const event = events.find((item) => item.eventType === 'diagnostics.snapshot')
  const snapshot = useMemo(() => {
    if (!event) return null
    try { return JSON.parse(event.payload) as Record<string, unknown> } catch { return null }
  }, [event])
  const connected = connection === 'connected' || connection === 'replaying' || connection === 'resyncing'

  useEffect(() => {
    if (!api || !connected) return
    void api.invoke('core.createDiagnosticsSnapshot', { maxEventCount: 200, maxLogBytes: 64 * 1024 })
  }, [api, connected])

  async function refresh(): Promise<void> {
    if (!api) return
    setNotice(null)
    const result = await api.invoke('core.createDiagnosticsSnapshot', { ...(conversationId.trim() ? { conversationId: conversationId.trim() } : {}), ...(runId.trim() ? { runId: runId.trim() } : {}), maxEventCount: 200, maxLogBytes: 64 * 1024 })
    if (!result.ok) setNotice(result.message)
  }

  async function checkModules(): Promise<void> {
    if (!api || checking) return
    setChecking(true)
    setNotice(translate('Проверяю совместимость установленных модулей…'))
    try {
      const result = await api.invoke('update.check', {})
      if (!result.ok) {
        setNotice(result.message)
        return
      }
      onUpdate?.(result.value)
      const count = result.value.availableModules?.length ?? 0
      if (result.value.phase === 'failed') setNotice(result.value.error ?? result.value.message)
      else if (count > 0 && result.value.phase === 'available') setNotice(`${translate('Проверка завершена: доступны обновления модулей')} — ${count}.`)
      else if (result.value.phase === 'up-to-date') setNotice(translate('Проверка завершена: установленные модули актуальны.'))
      else setNotice(result.value.error ?? result.value.message)
    } catch {
      setNotice(translate('Не удалось проверить совместимость модулей. Повтори попытку.'))
    } finally {
      setChecking(false)
    }
  }

  async function save(): Promise<void> {
    if (!api || saving) return
    setSaving(true)
    try {
      const result = await api.invoke('shell.exportDiagnostics', { hours })
      setNotice(result.ok ? (result.value.cancelled ? translate('Сохранение отменено.') : `${translate('Диагностика сохранена')}: ${result.value.path}`) : result.message)
    } catch {
      setNotice(translate('Не удалось сохранить диагностический отчёт.'))
    } finally { setSaving(false) }
  }

  async function copyDraft(): Promise<void> {
    if (!api) return
    const draft = typeof snapshot?.['issue_draft'] === 'string' ? snapshot['issue_draft'] : 'Сначала запусти snapshot диагностики.'
    setNotice(await api.writeClipboardText(draft) ? 'Issue draft скопирован.' : 'Не удалось скопировать issue draft.')
  }

  async function submit(): Promise<void> {
    if (!api || sending) return
    if (!window.confirm(translate('Отправить redacted support bundle в публичный GitHub issue для анализа?'))) return
    setSending(true)
    setNotice('Отправляю redacted support bundle…')
    const result = await api.invoke('shell.submitDiagnostics', {})
    setSending(false)
    if (!result.ok) {
      setNotice(result.message)
      return
    }
    const opened = await api.openExternal(result.value.url)
    setNotice(opened ? `Issue создан и открыт: ${result.value.url}` : `Issue создан: ${result.value.url}`)
  }

  const health = Array.isArray(snapshot?.['health']) ? snapshot['health'] as readonly Record<string, unknown>[] : []
  const redaction = snapshot?.['redaction'] as Record<string, unknown> | undefined
  return (
    <section className="settings-info diagnostics-settings" aria-label={translate("Диагностика и support bundle")}>
      <h3>{translate("Диагностика и support bundle")}</h3>
      <p>{translate("Проверяйте состояние приложения и сохраняйте обезличенный отчёт. Он отправляется в GitHub только по вашему решению.")}</p>
      <p>{translate('История запусков берётся из локальных журналов за последние 14 дней, включая удалённые чаты, если записи ещё сохранены. Отсутствующие данные не восстанавливаются.')}</p>
      <label className="settings-field">
        <span>{translate('Период отчёта')}</span>
        <select value={hours} onChange={(event) => {
          const value = Number(event.target.value)
          if (value === 1 || value === 24 || value === 168 || value === 336) setHours(value)
        }}>
          <option value={1}>{translate('Последний час')}</option>
          <option value={24}>{translate('Последние сутки')}</option>
          <option value={168}>{translate('Последние 7 дней')}</option>
          <option value={336}>{translate('Последние 14 дней')}</option>
        </select>
      </label>
      <div className="safety__actions diagnostics-settings__actions">
        <button type="button" disabled={!api || saving} onClick={() => void save()}>{translate(saving ? 'Сохраняю…' : 'Сохранить диагностический отчёт')}</button>
      </div>
      <p>{translate('ZIP остаётся на вашем устройстве. Имена моделей и инструментов заменяются псевдонимами; содержимое сообщений и файлов не включается в историю запусков.')}</p>
      <h4>{translate('Совместимость модулей')}</h4>
      <p>{translate('Проверяет установленные версии и наличие совместимых обновлений.')}</p>
      <button type="button" disabled={!api || checking} onClick={() => void checkModules()}>
        {translate(checking ? 'Проверяю…' : 'Проверить совместимость')}
      </button>
      {update?.installedModules && Object.keys(update.installedModules).length > 0 ? (
        <dl className="settings-info__details diagnostics-settings__modules">
          {Object.entries(update.installedModules).map(([module, version]) => {
            const available = update?.availableModuleVersions?.[module]
            return <div key={module}><dt>{translate(module)}</dt><dd>{version}{available && available !== version ? ` → ${available}` : ''}</dd></div>
          })}
        </dl>
      ) : <p>{translate('Установленные версии модулей ещё не получены.')}</p>}
      <details className="settings-advanced">
        <summary>{translate('Дополнительные сведения и отправка')}</summary>
        <p>{translate('Публичная отправка требует отдельного подтверждения и не включает историю запусков из локального ZIP.')}</p>
      <div className="diagnostics-settings__filters">
        <label>
          <span>{translate("Идентификатор conversation")}</span>
          <input aria-label={translate("Идентификатор conversation")} placeholder={translate("conversation id (необязательно)")} value={conversationId} onChange={(event) => setConversationId(event.target.value)} />
        </label>
        <label>
          <span>{translate("Идентификатор failed run")}</span>
          <input aria-label={translate("Идентификатор failed run")} placeholder={translate("failed run id (необязательно)")} value={runId} onChange={(event) => setRunId(event.target.value)} />
        </label>
      </div>
      <div className="safety__actions diagnostics-settings__actions">
        <button type="button" disabled={!api || !connected} onClick={() => void refresh()}>{translate("Обновить preview")}</button>
        <button type="button" disabled={!api || !connected || !snapshot || sending} onClick={() => void submit()}>{translate(sending ? translate("Отправка…") : translate("Отправить в GitHub issue"))}</button>
        <button type="button" disabled={!api || !snapshot} onClick={() => void copyDraft()}>{translate("Скопировать issue draft")}</button>
      </div>
      </details>
      {snapshot ? <details className="settings-advanced">
        <summary>{translate("Сведения о диагностике")}</summary>
        <p role="status">schema v{translate(String(snapshot['schema_version'] ?? '?'))} · scope {translate(String(snapshot['scope'] ?? 'unknown'))} · duration {translate(health[0] ? String(health[0]['duration_ms'] ?? 0) : '0')} ms · run {translate(String((snapshot['selected_run'] as Record<string, unknown> | undefined)?.['run_status'] ?? translate("не выбран")))}</p>
        <ul>{health.map((item) => <li key={String(item['id'])}>{translate(String(item['id']))}: {translate(String(item['status']))} — {translate(String(item['reason_code']))}</li>)}</ul>
        <p>Redaction: raw payloads {translate(redaction?.['raw_payloads_included'] === false ? translate("исключены") : translate("не подтверждено"))} · blocked sections {translate(Array.isArray(redaction?.['blocked_sections']) ? redaction?.['blocked_sections'].length : 0)}</p>
      </details> : <p role="status">{translate("Snapshot ещё не получен от Core.")}</p>}
      {notice ? <p role="alert">{translate(notice)}</p> : null}
    </section>
  )
}
