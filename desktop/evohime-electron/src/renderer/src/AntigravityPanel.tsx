import { useEffect, useRef, useState } from 'react'
import type { ConnectionState } from '@shared/api'
import type { AntigravityProbeStatus } from '@shared/antigravity-probe'
import { useShellApi } from './shell-api'
import { translate } from './i18n'

const NATIVE_VERSIONS = new Set(['1.6.5', '1.6.7'])
const PILOT_MODEL = 'gemini-4-carbon-medium'
const REASONING_SUFFIXES = new Set(['low', 'medium', 'high', 'xhigh'])
const PROBE_ERROR_LABEL: Record<Exclude<AntigravityProbeStatus['probe_error'], null>, string> = {
  busy: 'Проверка уже выполняется.',
  unsupported_platform: 'Проверка доступна только в Windows.',
  not_installed: 'CLI не найден.',
  invalid_executable: 'CLI не прошёл проверку безопасности.',
  workspace_unavailable: 'Нет подтверждённого проекта для проверки.',
  process_unavailable: 'Не удалось выполнить проверку CLI.',
  timeout: 'Проверка не завершилась вовремя.',
  output_limit: 'Каталог CLI превышает допустимый размер.',
  invalid_version: 'Версия CLI не подтверждена.',
  invalid_catalog: 'Каталог CLI не удалось проверить.',
  cleanup_unconfirmed: 'Процесс проверки не завершён; повторная проверка заблокирована.'
}

function modelLabel(id: string): string {
  if (id === PILOT_MODEL) return 'Carbon / Medium'
  const words = id.replace(/^gemini-/, '').split('-')
  return words.map(word => word.length <= 2 ? word.toUpperCase() : word.charAt(0).toUpperCase() + word.slice(1)).join(' ')
}

function modelGroup(id: string): string {
  const parts = id.split('-')
  const suffix = parts.at(-1)?.toLowerCase()
  return suffix && REASONING_SUFFIXES.has(suffix) ? parts.slice(0, -1).join('-') : id
}

function reasoningLabel(id: string): string | null {
  const suffix = id.split('-').at(-1)?.toLowerCase()
  return suffix && REASONING_SUFFIXES.has(suffix) ? suffix.charAt(0).toUpperCase() + suffix.slice(1) : null
}

/** Settings view for bounded metadata. It never starts an Antigravity request. */
export function AntigravityPanel({ connection, workspace }: {
  readonly connection: ConnectionState
  readonly workspace: string | null
}): React.JSX.Element {
  const api = useShellApi()
  const [status, setStatus] = useState<AntigravityProbeStatus | null>(null)
  const [checking, setChecking] = useState(false)
  const [failed, setFailed] = useState(false)
  const generation = useRef(0)

  useEffect(() => {
    generation.current += 1
    setStatus(null)
    setChecking(false)
    setFailed(false)
    return () => { generation.current += 1 }
  }, [api, connection, workspace])

  const check = async (): Promise<void> => {
    if (!api || connection !== 'connected' || !workspace || checking) return
    const stamp = ++generation.current
    setChecking(true)
    setFailed(false)
    setStatus(null)
    try {
      const probe = await api.invoke('core.antigravityProbe', {})
      if (stamp !== generation.current) return
      if (probe.ok) setStatus(probe.value)
      else setFailed(true)
    } catch {
      if (stamp === generation.current) setFailed(true)
    } finally {
      if (stamp === generation.current) setChecking(false)
    }
  }

  const supportedVersion = status?.cli_version !== null && status?.cli_version !== undefined
    && NATIVE_VERSIONS.has(status.cli_version)
  const pilotListed = status?.models.some(model => model.id === PILOT_MODEL) === true
  const models = status?.models ?? []
  const grouped = new Map<string, (typeof models)[number][]>()
  for (const model of models) {
    const group = modelGroup(model.id)
    grouped.set(group, [...(grouped.get(group) ?? []), model])
  }

  let summary: string
  if (connection !== 'connected') summary = 'Core не подключён.'
  else if (!workspace) summary = 'Открой зарегистрированный проект для проверки CLI.'
  else if (failed) summary = 'Core не подтвердил проверку CLI.'
  else if (!status) summary = 'Проверка ещё не выполнялась.'
  else if (status.probe_error) summary = PROBE_ERROR_LABEL[status.probe_error]
  else if (!status.installed) summary = 'CLI не найден.'
  else if (!supportedVersion) summary = 'Версия CLI не поддерживается.'
  else if (!pilotListed) summary = 'Модель Carbon / Medium отсутствует в каталоге.'
  else summary = 'Каталог найден; исполнение недоступно.'

  return (
    <section className="shell__panel provider-form antigravity-settings" aria-label={translate('Antigravity CLI')}>
      <div className="settings-panel__heading">
        <div>
          <p className="settings-modal__eyebrow">Локальный исполнитель</p>
          <h3>{translate('Antigravity CLI')}</h3>
        </div>
        <button type="button" className="button button--secondary" disabled={!api || connection !== 'connected' || !workspace || checking}
          onClick={() => void check()}>
          {translate(checking ? 'Проверяем Antigravity…' : 'Проверить авторизацию')}
        </button>
      </div>
      <p className="settings-info__badge" role="status">{translate(summary)}</p>
      {status?.installed && status.cli_version ? <p className="antigravity-settings__meta">
        {translate('CLI найден')} · {translate('Версия CLI')} {status.cli_version}
      </p> : null}
      {status ? <p className="settings-info__badge">{translate(status.login_status === 'signed_in' ? 'Вход выполнен' : status.login_status === 'signed_out' ? 'Вход не выполнен' : 'Статус входа неизвестен')}</p> : null}
      {status ? <details className="antigravity-settings__diagnostics">
        <summary>{translate('Диагностика')}</summary>
      {models.length ? <section className="antigravity-settings__catalog" aria-label={translate('Модели Antigravity')}>
        <h4>{translate('Модели Antigravity')}</h4>
        <ul>
          {[...grouped.entries()].map(([group, variants]) => <li key={group}>
            <span>{translate(modelLabel(variants.length === 1 ? variants[0]!.id : group))}</span>
            {variants.length > 1 ? <small>{variants.map(model => translate(reasoningLabel(model.id) ?? modelLabel(model.id))).join(' · ')}</small> : null}
          </li>)}
        </ul>
      </section> : null}
        <dl>
          <dt>{translate('Причина Core')}</dt><dd><code>{status.execution_block_reason}</code></dd>
          <dt>{translate('ACP')}</dt><dd>{translate('Readback выполняется Core при проверке допуска каждого запроса.')}</dd>
          {status.catalog_digest ? <><dt>{translate('Отпечаток каталога')}</dt><dd><code>{status.catalog_digest}</code></dd></> : null}
          {models.length ? <><dt>{translate('ID моделей')}</dt><dd><code>{models.map(model => model.id).join(', ')}</code></dd></> : null}
        </dl>
      </details> : null}
    </section>
  )
}
