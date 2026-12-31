import { useEffect, useRef, useState } from 'react'
import type { ConnectionState } from '@shared/api'
import type { AntigravityProbeStatus } from '@shared/antigravity-probe'
import { useShellApi } from './shell-api'
import { translate } from './i18n'

const NATIVE_VERSIONS = new Set(['1.6.5', '1.6.7'])
const PILOT_MODEL = 'gemini-4-carbon-medium'
const PROBE_ERROR_LABEL: Record<Exclude<AntigravityProbeStatus['probe_error'], null>, string> = {
  busy: 'Проверка метаданных уже выполняется.',
  unsupported_platform: 'Нативная проверка метаданных поддерживается только в Windows.',
  not_installed: 'Antigravity CLI не найден.',
  invalid_executable: 'Исполняемый файл CLI не прошёл проверку безопасности.',
  workspace_unavailable: 'Не удалось подтвердить зарегистрированный проект для изолированной проверки.',
  process_unavailable: 'Не удалось запустить отдельный процесс проверки метаданных.',
  timeout: 'Проверка метаданных превысила допустимое время.',
  output_limit: 'Ответ CLI превысил допустимый размер метаданных.',
  invalid_version: 'Формат или совместимость версии CLI не подтверждены.',
  invalid_catalog: 'CLI вернул некорректный или несовместимый каталог.',
  cleanup_unconfirmed: 'Завершение процесса проверки не подтверждено; повторная проверка заблокирована.'
}

/** Settings view for bounded metadata. It never starts an Antigravity request. */
export function AntigravityPanel({ connection, workspace }: {
  readonly connection: ConnectionState
  readonly workspace: string | null
}): React.JSX.Element {
  const api = useShellApi()
  const [status, setStatus] = useState<AntigravityProbeStatus | null>(null)
  const [ownerAdmissionCapability, setOwnerAdmissionCapability] = useState(false)
  const [checking, setChecking] = useState(false)
  const [failed, setFailed] = useState(false)
  const generation = useRef(0)

  useEffect(() => {
    generation.current += 1
    setStatus(null)
    setOwnerAdmissionCapability(false)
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
      const [shell, probe] = await Promise.all([
        api.invoke('shell.getState', {}),
        api.invoke('core.antigravityProbe', {})
      ])
      if (stamp !== generation.current) return
      const capabilities = shell.ok && Array.isArray(shell.value.capabilities) ? shell.value.capabilities : []
      setOwnerAdmissionCapability(capabilities.includes('ordinary_chat_native_owner_v2')
        && capabilities.includes('ordinary_chat_turn_queue'))
      if (probe.ok) setStatus(probe.value)
      else setFailed(true)
    } catch {
      if (stamp === generation.current) {
        setFailed(true)
        setOwnerAdmissionCapability(false)
      }
    } finally {
      if (stamp === generation.current) setChecking(false)
    }
  }

  const supportedVersion = status?.cli_version !== null && status?.cli_version !== undefined
    && NATIVE_VERSIONS.has(status.cli_version)
  const hasPilotModel = status?.models.some(model => model.id === PILOT_MODEL) === true

  let summary: string
  if (connection !== 'connected') summary = 'Core не подключён: обнаружение Antigravity недоступно.'
  else if (!workspace) summary = 'Открой зарегистрированный проект, чтобы проверить Antigravity CLI.'
  else if (failed) summary = 'Core не подтвердил проверку Antigravity.'
  else if (!status) summary = 'Нажми «Проверить Antigravity CLI», чтобы получить локальные метаданные.'
  else if (status.probe_error) summary = PROBE_ERROR_LABEL[status.probe_error]
  else if (!status.installed) summary = 'В метаданных CLI не обнаружен; Core не подтвердил отсутствие CLI отдельной ошибкой not_installed.'
  else if (!supportedVersion) summary = `${translate('Версия CLI не поддерживается')}: ${status.cli_version ?? translate('неизвестна')} · ${translate('Поддерживаются только 1.6.5 и 1.6.7.')}`
  else if (!ownerAdmissionCapability) summary = 'В этой сессии не подтверждены native owner v2 и очередь обычного чата.'
  else if (!hasPilotModel) summary = 'В локальном каталоге отсутствует gemini-4-carbon-medium — единственная модель с известной нативной привязкой.'
  else if (status.cli_version === '1.6.7') summary = 'Каталог CLI 1.6.7 найден. Он не подтверждает исполнение; модель и конфигурация требуют ACP readback при каждом допуске.'
  else summary = 'Каталог CLI 1.6.5 найден. Probe не разрешает исполнение; Carbon / Medium требует отдельного допуска владельца и ACP readback на каждый запрос.'

  return (
    <section className="shell__panel provider-form antigravity-settings" aria-label={translate('Antigravity CLI')}>
      <div className="settings-panel__heading">
        <div>
          <p className="settings-modal__eyebrow">Локальный исполнитель</p>
          <h3>{translate('Antigravity CLI')}</h3>
        </div>
        <button type="button" className="button button--secondary" disabled={!api || connection !== 'connected' || !workspace || checking}
          onClick={() => void check()}>
          {translate(checking ? 'Проверяем Antigravity…' : 'Проверить Antigravity CLI')}
        </button>
      </div>
      <p className="settings-info__text">{translate('Это локальный CLI-исполнитель. Он не является API-провайдером и не использует ключ API.')}</p>
      <p className="settings-info__badge" role="status">{translate(summary)}</p>
      {status?.cli_version ? <p>{translate('Версия CLI')}: <code>{status.cli_version}</code></p> : null}
      {status ? <section className="antigravity-settings__admission" aria-label={translate('Состояние нативного допуска')}>
        <strong>{translate('Метаданные не подтверждают доступность исполнения.')}</strong>
        <small>{translate('Каталог не авторизует запуск. Перед каждым запросом Core должен отдельно подтвердить native owner admission, затем выполнить ACP readback до отправки prompt.')}
          {' '}<code>{status.execution_block_reason}</code></small>
      </section> : null}
      {status?.models.length ? <section aria-label={translate('Модели Antigravity')}>
        <h4>{translate('Модели из локального каталога')}</h4>
        <ul className="antigravity-settings__models">
          {status.models.map(model => <li key={model.id}>
            <code>{model.id}</code>
            <small>{model.id === PILOT_MODEL && supportedVersion && ownerAdmissionCapability
              ? translate(status?.cli_version === '1.6.7'
                ? 'Кандидат из каталога: Carbon / Medium. Это не подтверждение исполнения; owner admission и ACP readback обязательны на каждый запрос.'
                : 'Carbon / Medium найден в каталоге. Исполнение не подтверждено; owner admission и ACP readback обязательны на каждый запрос.')
              : translate('Только метаданные: точная проверенная привязка модели/режима отсутствует; запуск запрещён.')}</small>
          </li>)}
        </ul>
      </section> : null}
      {status ? <p className="settings-info__text">{translate('Выбор исполнителя сам по себе ничего не запускает. Нет fallback; запуск Antigravity из Улья не поддерживается без независимой изоляции.')}</p> : null}
    </section>
  )
}
