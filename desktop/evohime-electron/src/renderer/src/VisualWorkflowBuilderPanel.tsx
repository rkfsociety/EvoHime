import { translate } from './i18n'
import { useEffect, useState } from 'react'

import type { ConnectionState, CoreEvent } from '@shared/api'
import { useShellApi } from './shell-api'

interface Props {
  readonly connection: ConnectionState
  readonly events: readonly CoreEvent[]
  readonly workspace: string | null
  readonly draftId: string
  readonly ownerScope: string | null
}

interface BuilderCommandResult {
  readonly draft_id?: string
  readonly status?: string
  readonly revision?: number
  readonly execution_hash?: string
  readonly layout_hash?: string
  readonly error_code?: string
  readonly draft_json?: string
  readonly handoff_handle?: string
  readonly blocks?: readonly {
    readonly block_id: string
    readonly block_version: number
    readonly display_name: string
    readonly action_kind: string
    readonly adapter_id?: string
    readonly capability_id?: string
    readonly input_schema_hash?: string
    readonly output_schema_hash?: string
    readonly descriptor_hash?: string
    readonly service_id?: string
    readonly service_version?: string
    readonly service_capability_id?: string
    readonly required_service_permissions?: readonly string[]
    readonly registration_state?: string
    readonly compatibility_state?: string
    readonly lifecycle_state?: string
    readonly trust_owner?: string
    readonly trust_state?: string
    readonly signature_status?: string
    readonly reason_code?: string
    readonly inputs: readonly { readonly name: string; readonly value_type: string; readonly required: boolean }[]
    readonly outputs: readonly { readonly name: string; readonly value_type: string; readonly required: boolean }[]
  }[]
}

export function VisualWorkflowBuilderPanel({ connection, events, workspace, draftId, ownerScope }: Props): React.JSX.Element {
  const api = useShellApi()
  const draftOwnerScope = ownerScope ?? workspace
  const [draft, setDraft] = useState('')
  const [revision, setRevision] = useState(0)
  const [notice, setNotice] = useState<string | null>(null)
  const [runId, setRunId] = useState('')
  const last = events.find((event) => event.eventType === 'workflow_builder.result')
  const lastResult: BuilderCommandResult = last ? (() => { try { return JSON.parse(last.payload) as BuilderCommandResult } catch { return {} } })() : {}
  const matchingResult: BuilderCommandResult = lastResult.draft_id === draftId ? lastResult : {}
  useEffect(() => {
    if (!last || lastResult.draft_id !== draftId) return
    if (typeof lastResult.revision === 'number') setRevision(lastResult.revision)
    if (typeof lastResult.draft_json === 'string') setDraft(lastResult.draft_json)
    if (lastResult.error_code) setNotice(`Core: ${lastResult.error_code}`)
    else if (lastResult.status === 'recovered') setNotice('Draft загружен из Core.')
  }, [last?.payload, draftId])

  useEffect(() => {
    setDraft('')
    setRevision(0)
    setNotice(null)
  }, [draftId, ownerScope])

  useEffect(() => {
    if (!ownerScope || !api || !draftOwnerScope || !['connected', 'replaying', 'resyncing'].includes(connection)) return
    void api.invoke('workflowBuilder.command', {
      requestId: crypto.randomUUID(),
      ownerScope: draftOwnerScope,
      draftId,
      operation: 'recover',
      payload: '',
      expectedRevision: 0,
      idempotencyKey: crypto.randomUUID()
    })
  }, [api, connection, draftId, draftOwnerScope, ownerScope])
  const nodes = (() => {
    try {
      const parsed = JSON.parse(draft) as { graph?: { nodes?: Array<{ id?: string; node_type?: unknown }> } }
      return parsed.graph?.nodes?.filter((node): node is { id: string; node_type?: unknown } => typeof node.id === 'string') ?? []
    } catch { return [] }
  })()

  async function validate(): Promise<void> {
    if (!api || !draftOwnerScope) { setNotice('Сначала выбери рабочую папку и подключи ядро.'); return }
    const outcome = await api.invoke('workflowBuilder.command', {
      requestId: crypto.randomUUID(), ownerScope: draftOwnerScope, draftId, operation: 'validate',
      payload: draft, expectedRevision: revision, idempotencyKey: crypto.randomUUID()
    })
    if (!outcome.ok) setNotice(outcome.message)
  }

  async function command(operation: string, payload = ''): Promise<void> {
    if (!api || !draftOwnerScope) { setNotice('Сначала выбери рабочую папку и подключи ядро.'); return }
    const outcome = await api.invoke('workflowBuilder.command', { requestId: crypto.randomUUID(), ownerScope: draftOwnerScope, draftId, operation, payload, expectedRevision: revision, idempotencyKey: crypto.randomUUID() })
    if (!outcome.ok) setNotice(outcome.message)
  }

  return <section className="settings-info workflow-builder" aria-label={translate("Визуальный конструктор workflow")}>
    <h3>{translate("Визуальный конструктор")}</h3>
    <p>{translate("Core проверяет typed workflow draft. Редактор не выполняет граф и не получает его полномочия.")}</p>
    <p>Draft: <code>{translate(draftId)}</code> · revision {translate(revision)}</p>
    <textarea aria-label="Workflow draft JSON" value={draft} onChange={(event) => setDraft(event.target.value)} rows={8} />
    <div className="workflow-builder__canvas" aria-label="Canvas typed workflow">
      {nodes.length === 0 ? <p>{translate("Добавь узлы в typed draft JSON — они появятся на canvas.")}</p> : nodes.map((node) => <article className="workflow-builder__node" key={node.id}><strong>{translate(node.id)}</strong><small>{translate(typeof node.node_type === 'string' ? node.node_type : 'typed block')}</small></article>)}
    </div>
    <div className="workflow-builder__actions">
      <button type="button" disabled={!api || !['connected', 'replaying', 'resyncing'].includes(connection)} onClick={() => void validate()}>{translate("Проверить draft")}</button>{translate(' ')}
      <button type="button" disabled={!api || !draftOwnerScope} onClick={() => void command('save', draft)}>{translate("Сохранить draft")}</button>{translate(' ')}
      <button type="button" disabled={!api || !draftOwnerScope} onClick={() => void command('issue_handoff')}>{translate("Передать Composer")}</button>{translate(' ')}
      <button type="button" disabled={!api || !draftOwnerScope || !matchingResult.handoff_handle} onClick={() => void command('publish', matchingResult.handoff_handle ?? '')}>{translate("Опубликовать")}</button>{translate(' ')}
      <button type="button" disabled={!api || !draftOwnerScope} onClick={() => void command('recover')}>{translate("Восстановить")}</button>
      {translate(' ')}<button type="button" disabled={!api || !draftOwnerScope} onClick={() => void command('catalog')}>{translate("Каталог блоков")}</button>
      {translate(' ')}<button type="button" disabled={!api || !runId} onClick={() => void command('inspect', runId)}>{translate("Инспекция запуска")}</button>
    </div>
    <label>{translate("Run ID для inspection")}<input value={runId} onChange={(event) => setRunId(event.target.value)} /></label>
    {notice ? <p role="alert">{translate(notice)}</p> : null}
    {last && matchingResult.status ? <p role="status">Core: {translate(matchingResult.status)}{translate(matchingResult.error_code ? ` · ${matchingResult.error_code}` : '')}{translate(matchingResult.execution_hash ? ` · graph ${matchingResult.execution_hash}` : '')}{translate(matchingResult.layout_hash ? ` · layout ${matchingResult.layout_hash}` : '')}</p> : null}
    {matchingResult.status === 'catalog' && matchingResult.blocks ? <section aria-label={translate('Каталог возможностей')}>
      <h4>{translate('Зарегистрированные Core блоки')}</h4>
      {matchingResult.blocks.length === 0 ? <p>{translate('Каталог пуст.')}</p> : matchingResult.blocks.map((block) => <article key={`${block.block_id}@${block.block_version}`}>
        <strong>{translate(block.display_name)}</strong>{' '}<code>{block.block_id}@{block.block_version}</code>
        <small>{translate(`Тип: ${block.action_kind}`)}</small>
        <small>{translate(`Состояние: ${block.lifecycle_state ?? "unknown"} · регистрация: ${block.registration_state ?? "unknown"} · совместимость: ${block.compatibility_state ?? "unknown"}`)}</small>
        <small>{translate(`Adapter: ${block.adapter_id ?? "unknown"} · capability: ${block.capability_id || 'не подключена'}`)}</small>
        <small>{translate(`Core owner: ${block.service_id || 'недоступен'}${block.service_version ? `@${block.service_version}` : ''} · permission authority: ${(block.required_service_permissions ?? []).join(', ') || 'нет данных'}`)}</small>
        <small>{translate(`Trust: ${block.trust_owner ?? "unknown"} / ${block.trust_state ?? "unknown"}; подпись: ${block.signature_status ?? "unknown"}`)}</small>
        {block.reason_code ? <small>{translate(`Причина: ${block.reason_code}`)}</small> : null}
        <small>{translate(`Schema SHA-256: in ${block.input_schema_hash ?? "unknown"} · out ${block.output_schema_hash ?? "unknown"}`)}</small>
        <small>{translate(`Descriptor SHA-256: ${block.descriptor_hash ?? "unknown"}`)}</small>
        <small>{translate(`Входы: ${block.inputs.map((port) => `${port.name}:${port.value_type}${port.required ? '*' : ''}`).join(', ') || 'нет'}`)}</small>
        <small>{translate(`Выходы: ${block.outputs.map((port) => `${port.name}:${port.value_type}${port.required ? '*' : ''}`).join(', ') || 'нет'}`)}</small>
      </article>)}</section> : null}
  </section>
}
