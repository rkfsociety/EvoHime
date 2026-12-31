import { randomUUID } from 'node:crypto'

import type { CoreEvent, ShellState } from '@shared/api'
import type { ShellLog } from './diagnostics/logger'
import type { CorePipeClient } from './ipc/pipe-client'

const CODEX_MODEL_UPDATE_TIMEOUT_MS = 10_000

type SelectionClient = Pick<CorePipeClient, 'on' | 'removeListener' | 'sendConnectedOnly' | 'sessionIdentity' | 'state'>

/** Persist a Codex selection only after this Core session confirms applying it. */
export function applyCodexModelSelection(
  model: string,
  dependencies: {
    readonly saveModel: (model: string) => void
    readonly client: SelectionClient
    readonly log: ShellLog
  }
): Promise<void> {
  const { client } = dependencies
  const requestId = randomUUID()
  const expected = client.sessionIdentity
  if (client.state.connection !== 'connected' || !expected.coreInstanceId || expected.sessionEpoch <= 0) {
    return Promise.reject(new Error('Core не подключён; модель Codex не сохранена.'))
  }

  return new Promise((resolve, reject) => {
    let settled = false
    let timer: NodeJS.Timeout | null = null
    const finish = (error?: Error): void => {
      if (settled) return
      settled = true
      if (timer) clearTimeout(timer)
      client.removeListener('core-event', receive)
      client.removeListener('state', onState)
      dependencies.log(error ? 'warn' : 'info', 'shell.codex_model_live_update', {
        appliedLive: error === undefined,
        status: error ? 'unconfirmed' : 'acknowledged'
      })
      if (error) reject(error)
      else resolve()
    }
    const onState = (state: ShellState): void => {
      if (state.connection !== 'connected') {
        finish(new Error('Сессия Core изменилась; подтверждение модели Codex не получено.'))
      }
    }
    const receive = (event: CoreEvent): void => {
      if (event.eventType !== 'provider.config.updated' || event.sequenceId !== 0
        || event.payload.length > 16_384 || event.coreInstanceId !== expected.coreInstanceId
        || Number(event.sessionEpoch ?? 0) !== expected.sessionEpoch) return
      if (client.sessionIdentity.coreInstanceId !== expected.coreInstanceId
        || client.sessionIdentity.sessionEpoch !== expected.sessionEpoch) {
        finish(new Error('Сессия Core изменилась; подтверждение модели Codex не получено.'))
        return
      }
      let reply: unknown
      try { reply = JSON.parse(event.payload) } catch { return }
      if (typeof reply !== 'object' || reply === null) return
      const result = reply as Record<string, unknown>
      if (result['request_id'] !== requestId || typeof result['applied'] !== 'boolean') return
      if (!result['applied']) {
        finish(new Error('Core отклонил обновление модели Codex; выбор не сохранён.'))
        return
      }
      try {
        dependencies.saveModel(model)
        finish()
      } catch {
        finish(new Error('Core применил модель Codex, но её не удалось сохранить локально.'))
      }
    }

    client.on('core-event', receive)
    client.on('state', onState)
    timer = setTimeout(() => {
      finish(new Error('Core не подтвердил применение модели Codex.'))
    }, CODEX_MODEL_UPDATE_TIMEOUT_MS)
    timer.unref?.()

    const envPayload = { CODEX_MODEL: model }
    const sent = client.sendConnectedOnly({
      requestId,
      updateProviderConfig: {
        schemaVersion: 1,
        requestId,
        envJson: Buffer.from(JSON.stringify(envPayload), 'utf8')
      }
    })
    if (!sent) finish(new Error('Команда обновления модели Codex не принята Core.'))
  })
}
