import { translate } from './i18n'
import { useEffect, useState } from 'react'
import { useShellApi } from './shell-api'

type Projection = { status?: string; state?: string; protocol?: string; control_level?: string; auth_state?: string; capability_hash?: string; projection_json?: { contract_id?: string; contract_version?: number; preset_count?: number; active_runs?: number; active_run_count?: number; core_control_level?: string; raw_payload?: boolean; credentials?: string | boolean; auth_state?: string; capability_hash?: string; backend_class?: string; protocol?: string; protocol_version?: number; profile_count?: number; card_count?: number; binding_count?: number }; error_code?: string }

export function ExternalCodingAgentAdapterPanel(): React.JSX.Element {
  const api = useShellApi(); const [projection, setProjection] = useState<Projection | null>(null); const [a2aProjection, setA2aProjection] = useState<Projection | null>(null)
  useEffect(() => { if (!api) return; const unsubscribe = api.subscribe((event) => { if (event.kind !== 'core-event' || !['external_coding_agent_adapter.result', 'agent_client_protocol_bridge.result'].includes(event.event.eventType)) return; try { const parsed = JSON.parse(event.event.payload) as Projection; if (parsed.protocol === 'a2a' || parsed.projection_json?.protocol === 'a2a') setA2aProjection(parsed); else setProjection(parsed) } catch { setProjection({ status: 'invalid_projection' }) } }); void api.invoke('externalCodingAgentAdapter.status', { requestId: crypto.randomUUID(), ownerScope: 'external-coding-agent-adapter', idempotencyKey: crypto.randomUUID() }); void api.invoke('externalCodingAgentAdapter.a2aStatus', { requestId: crypto.randomUUID(), ownerScope: 'external-coding-agent-adapter', idempotencyKey: crypto.randomUUID() }); void api.invoke('agentClientProtocolBridge.status', { requestId: crypto.randomUUID(), ownerScope: 'external-agent-acp', idempotencyKey: crypto.randomUUID() }); return unsubscribe }, [api])
  const meta = projection?.projection_json
  const a2aMeta = a2aProjection?.projection_json
  return (
    <section className="settings-info settings-agent-overview" aria-label="External Coding Agent Adapter">
      <h3>{translate("Внешние агенты")}</h3>
      <p role="status">{translate("Состояние:")} {translate(projection?.state ?? translate("ожидание Core"))}</p>
      <dl className="settings-agent-overview__metrics">
        <div><dt>{translate("Протокол")}</dt><dd>{translate(projection?.protocol ?? meta?.contract_id ?? translate("нет"))}</dd></div>
        <div><dt>{translate("Профили агентов")}</dt><dd>{translate(meta?.preset_count ?? 0)}</dd></div>
        <div><dt>{translate("Активные задачи")}</dt><dd>{translate(meta?.active_runs ?? meta?.active_run_count ?? 0)}</dd></div>
        <div><dt>{translate("Уровень контроля")}</dt><dd>{translate(projection?.control_level ?? meta?.core_control_level ?? 'unavailable')}</dd></div>
      </dl>
      {projection && projection.status !== 'ok' && <p role="alert">{translate("Ошибка:")} {translate(projection.error_code || projection.status)}</p>}
      <details className="settings-advanced">
        <summary>{translate("Технические сведения")}</summary>
        <p>ACP auth: {translate(projection?.auth_state ?? meta?.auth_state ?? 'unknown')} · backend: {translate(meta?.backend_class ?? 'external agent')} · capability hash: {translate(projection?.capability_hash ?? meta?.capability_hash ?? translate("нет"))}</p>
        <p>A2A v{translate(a2aMeta?.protocol_version ?? 1)}: {translate("профили:")} {translate(a2aMeta?.profile_count ?? 0)} · {translate("карты:")} {translate(a2aMeta?.card_count ?? 0)} · {translate("задачи:")} {translate(a2aMeta?.binding_count ?? 0)}</p>
        <p>{translate("Credentials: только declared slots; raw payload:")}{translate(meta?.raw_payload === false ? translate("не передаётся") : translate("запрещён"))}{translate(". Opaque executor не считается fully approval controlled.")}</p>
      </details>
    </section>
  )
}
