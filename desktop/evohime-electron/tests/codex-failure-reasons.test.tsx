// @vitest-environment jsdom
import { describe, expect, it } from 'vitest'
import { failureReasonText } from '../src/renderer/src/recovery-state'
import { translate } from '../src/renderer/src/i18n'

describe('Codex terminal failure reasons', () => {
  it.each([
    ['hive_codex_storage_error', 'Не удалось сохранить состояние сессии Codex.', 'Could not save the Codex session state.'],
    ['hive_codex_isolation_unavailable', 'Не удалось подтвердить безопасную изоляцию Codex.', 'Could not confirm safe Codex isolation.'],
    ['hive_codex_invalid_tool_catalog', 'Codex получил недопустимый каталог инструментов.', 'Codex received an invalid tool catalog.'],
    ['hive_codex_invalid_turn', 'Получено недопустимое состояние хода Codex.', 'Codex returned an invalid turn state.'],
    ['hive_codex_turn_failed', 'Ход Codex завершился ошибкой.', 'The Codex turn failed.'],
    ['hive_codex_turn_interrupted', 'Ход Codex был прерван.', 'The Codex turn was interrupted.'],
    ['hive_codex_input_limit', 'Контекст Codex превышает допустимый объём или содержит неподдерживаемые изображения.', 'The Codex context exceeds the allowed size or contains unsupported images.'],
    ['hive_codex_included_limit_reached', 'Достигнут включённый лимит Codex.', 'The included Codex usage limit has been reached.'],
    ['hive_codex_limits_unavailable', 'Не удалось подтвердить доступный лимит Codex.', 'Could not verify the available Codex usage limit.'],
    ['hive_codex_transport_closed', 'Соединение с Codex закрыто.', 'The Codex connection has closed.'],
    ['hive_codex_protocol_error', 'Получен некорректный ответ протокола Codex.', 'Codex returned an invalid protocol response.'],
    ['hive_codex_protocol_frame_limit', 'Сообщение Codex превышает допустимый размер.', 'A Codex message exceeds the allowed size.'],
    ['hive_codex_protocol_capacity', 'Достигнут предел одновременных запросов Codex.', 'The Codex concurrent request capacity has been reached.'],
    ['hive_codex_protocol_timeout', 'Codex не ответил вовремя. Результат запроса требует проверки.', 'Codex did not respond in time. The request outcome needs verification.'],
    ['hive_codex_rpc_rejected', 'Codex отклонил запрос Core.', 'Codex rejected the Core request.'],
  ])('localizes bounded failure %s', (code, ru, en) => {
    expect(failureReasonText(code)).toBe(ru)
    expect(translate(failureReasonText(code), 'en')).toBe(en)
  })
})
