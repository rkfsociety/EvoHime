import type { CoreEvent } from '@shared/api'

export type RecoveryUiState = 'RECOVERING' | 'RESUMABLE' | 'BLOCKED' | 'WAITING_APPROVAL' | 'FAILED' | 'UNKNOWN_OUTCOME'

export interface RecoveryNotice {
  readonly state: RecoveryUiState
  readonly taskId: string
  readonly reason: string
  readonly reasonCode: string
  readonly correlationId: string
  readonly phase?: string | undefined
  readonly canCancel: boolean
  /** Core event this notice was built from; shown in the details view. */
  readonly eventType: string
  readonly sequenceId: number
  /** Already redacted payload of that event, for the details view. */
  readonly details: Record<string, unknown>
}

/**
 * Converts only redacted Core events into the small recovery contract exposed
 * by the shell. The renderer never infers an approval or a retry from prose.
 *
 * `events` arrive newest first (see App), so the first match wins: a stale
 * failure must not outlive the recovery events that came after it.
 */
export function latestRecoveryNotice(events: readonly CoreEvent[]): RecoveryNotice | null {
  const terminalTasks = new Set<string>()
  for (const event of events) {
    // Events are newest first. Only a terminal event newer than an approval
    // supersedes it; a later approval may belong to a resumed task.
    if (event.eventType === 'task.completed' || event.eventType === 'task.failed' || event.eventType === 'task.stopped' || event.eventType === 'task.cancelled') {
      terminalTasks.add(event.taskId)
    }
    const payload = parsePayload(event.payload)
    const common = {
      taskId: event.taskId,
      canCancel: payloadBoolean(payload, 'can_cancel'),
      reasonCode: stringField(payload, 'reason_code') ?? stringField(payload, 'error_code') ?? event.eventType,
      eventType: event.eventType,
      sequenceId: event.sequenceId,
      details: projectDetails(payload)
    }
    if (event.eventType === 'storage.progress') {
      return {
        ...common,
        state: 'RECOVERING',
        reason: stringField(payload, 'message') ?? 'Core выполняет восстановление.',
        correlationId: stringField(payload, 'operation_id') ?? event.taskId,
        phase: stringField(payload, 'phase') ?? undefined
      }
    }
    if (event.eventType === 'approval.required') {
      // Approval events are durable and may be replayed after their task was
      // stopped. A terminal task event supersedes every earlier approval for
      // that task; it must not be shown again on the next shell launch.
      if (terminalTasks.has(event.taskId)) {
        continue
      }
      return {
        ...common,
        state: 'WAITING_APPROVAL',
        reason: 'Core ожидает явного подтверждения эффекта.',
        correlationId: stringField(payload, 'approval_id') ?? event.taskId
      }
    }
    if (terminalTasks.has(event.taskId) && event.eventType.startsWith('run.')) continue
    if (event.eventType === 'run.recovery.blocked') {
      return {
        ...common,
        state: 'BLOCKED',
        reason: stringField(payload, 'reason') ?? 'Восстановление заблокировано после проверки.',
        correlationId: stringField(payload, 'operation_id') ?? event.taskId
      }
    }
    if (event.eventType === 'run.unknown_outcome' || event.eventType === 'run.recovery.unknown_outcome') {
      return {
        ...common,
        state: 'UNKNOWN_OUTCOME',
        reason: stringField(payload, 'reason') ?? 'Результат операции неизвестен после сбоя; повторный запуск заблокирован.',
        correlationId: stringField(payload, 'operation_id') ?? stringField(payload, 'run_id') ?? event.taskId
      }
    }
    if (event.eventType === 'run.reconciliation.completed') {
      return {
        ...common,
        state: 'RESUMABLE',
        reason: 'Core подтвердил результат после восстановления.',
        correlationId: stringField(payload, 'run_id') ?? event.taskId
      }
    }
    if (event.eventType === 'task.failed') {
      const errorCode = stringField(payload, 'error_code')
      return {
        ...common,
        state: 'FAILED',
        reason: failureReasonText(errorCode, numberField(payload, 'http_status')),
        correlationId: stringField(payload, 'request_id') ?? event.taskId
      }
    }
  }
  return null
}

const SAFE_DETAIL_KEYS = new Set(['operation_id', 'run_id', 'request_id', 'reason_code', 'phase', 'can_cancel', 'status', 'http_status'])
const MAX_DETAIL_CHARS = 512

/**
 * Human-readable reason for the stable failure codes Core publishes in
 * `error_code`. Unknown codes fall back to the code itself so a new Core class
 * is still visible instead of being hidden behind a generic message.
 */
const FAILURE_REASON_TEXT: Readonly<Record<string, string>> = {
  permission_denied: 'Действие остановлено из-за ограничения доступа. Проверь режим доступа и правила проекта.',
  task_failed: 'Операция завершилась ошибкой.',
  hive_codex_recovery_required: 'Сессия Codex требует сверки состояния. Не повторяй задачу автоматически; сначала проверь результат прежнего запуска.',
  hive_codex_storage_error: 'Не удалось сохранить состояние сессии Codex.',
  hive_codex_isolation_unavailable: 'Не удалось подтвердить безопасную изоляцию Codex.',
  hive_codex_invalid_tool_catalog: 'Codex получил недопустимый каталог инструментов.',
  hive_codex_invalid_turn: 'Получено недопустимое состояние хода Codex.',
  hive_codex_turn_failed: 'Ход Codex завершился ошибкой.',
  hive_codex_turn_interrupted: 'Ход Codex был прерван.',
  hive_codex_input_limit: 'Контекст Codex превышает допустимый объём или содержит неподдерживаемые изображения.',
  hive_codex_included_limit_reached: 'Достигнут включённый лимит Codex.',
  hive_codex_limits_unavailable: 'Не удалось подтвердить доступный лимит Codex.',
  hive_codex_transport_closed: 'Соединение с Codex закрыто.',
  hive_codex_protocol_error: 'Получен некорректный ответ протокола Codex.',
  hive_codex_protocol_frame_limit: 'Сообщение Codex превышает допустимый размер.',
  hive_codex_protocol_capacity: 'Достигнут предел одновременных запросов Codex.',
  hive_codex_protocol_timeout: 'Codex не ответил вовремя. Результат запроса требует проверки.',
  hive_codex_rpc_rejected: 'Codex отклонил запрос Core.',
  tool_iteration_limit: 'Задача исчерпала лимит шагов: модель не смогла продвинуть выполнение.',
  provider_auth_rejected:
    'Провайдер отклонил ключ доступа: проверь API key выбранного провайдера в настройках.',
  provider_quota_exhausted: 'У провайдера закончилась квота или баланс: пополни счёт или выбери другой профиль.',
  provider_model_not_found:
    'Провайдер не знает выбранную модель: выбери модель из списка, доступного у провайдера.',
  provider_context_length_exceeded:
    'Запрос не помещается в контекст модели: сократи задачу или выбери модель с большим контекстом.',
  provider_unsupported_parameter:
    'Провайдер не принимает этот параметр: выбери подходящую модель или профиль.',
  provider_rate_limited: 'Провайдер ограничил частоту запросов: повтори задачу позже.',
  provider_request_rejected:
    'Провайдер отклонил запрос: проверь выбранную модель и параметры профиля.',
  provider_timeout: 'Провайдер не ответил вовремя: повтори задачу позже.',
  provider_unreachable: 'Нет связи с провайдером: проверь подключение и адрес в настройках.',
  provider_unavailable: 'Провайдер временно недоступен. Повтори позже или выбери другой маршрут модели.',
  provider_configuration: 'Провайдер настроен неверно: проверь профиль и ключ в настройках.',
  prompt_strategy_snapshot_unavailable: 'Не удалось восстановить сохранённый снимок стратегии запроса.',
  provider_stream: 'Ответ провайдера не удалось прочитать: повтори задачу позже.',
  provider_transport: 'Нет связи с провайдером: проверь подключение и адрес в настройках.',
  provider_api: 'Провайдер вернул ошибку: повтори позже или выбери другую модель.'
}

/**
 * Returns the localized reason for a stable failure code, or the code itself
 * for a class this renderer does not know yet.
 */
export function failureReasonText(code: string | null, httpStatus: number | null = null): string {
  if (!code) return 'Операция завершилась ошибкой.'
  const reason = FAILURE_REASON_TEXT[code] ?? code
  if (!code.startsWith('provider_') || httpStatus === null || !Number.isInteger(httpStatus) || httpStatus < 100 || httpStatus > 599) {
    return reason
  }
  const firstSentenceEnd = reason.indexOf('.')
  if (firstSentenceEnd >= 0) {
    return `${reason.slice(0, firstSentenceEnd)} (HTTP ${httpStatus})${reason.slice(firstSentenceEnd)}`
  }
  return `${reason} (HTTP ${httpStatus})`
}

function projectDetails(payload: Record<string, unknown>): Record<string, unknown> {
  const details: Record<string, unknown> = {}
  for (const key of SAFE_DETAIL_KEYS) {
    const value = payload[key]
    if (typeof value === 'string') details[key] = value.slice(0, MAX_DETAIL_CHARS)
    else if (typeof value === 'boolean' || typeof value === 'number') details[key] = value
  }
  return details
}

function parsePayload(payload: string): Record<string, unknown> {
  try {
  const value: unknown = JSON.parse(payload)
    if (typeof value !== 'object' || value === null) return {}
    const record = value as Record<string, unknown>
    // Core event payloads are externally tagged (for example
    // {"ApprovalRequired": {...}}); accept the flat form too for older logs.
    const keys = Object.keys(record)
    if (keys.length === 1 && keys[0] !== undefined &&
        typeof record[keys[0]] === 'object' && record[keys[0]] !== null) {
      return record[keys[0]] as Record<string, unknown>
    }
    return record
  } catch {
    return {}
  }
}

function stringField(payload: Record<string, unknown>, key: string): string | null {
  const value = payload[key]
  return typeof value === 'string' && value.length > 0 ? value : null
}

function numberField(payload: Record<string, unknown>, key: string): number | null {
  const value = payload[key]
  return typeof value === 'number' && Number.isFinite(value) ? value : null
}

function payloadBoolean(payload: Record<string, unknown>, key: string): boolean {
  return payload[key] === true
}
