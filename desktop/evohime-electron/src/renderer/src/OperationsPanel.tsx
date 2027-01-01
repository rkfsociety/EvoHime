import { formatNumber, hiveAgentDisplayName, translate, useAppLocale } from './i18n'
import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'

import { HIVE_SYSTEM_CHAT_ID } from '@shared/api'
import type { AmbientProposal, AmbientProposalList, ChatProviderMode, ConnectionState, ConversationEventProjection, CoreEvent, LimitResetSchedule, ModelTier, ProviderLimits, RepairStatus } from '@shared/api'
import {
  activeAgentsForProject,
  findCityIslandForProject,
  findHoneycombProjectCity,
  selectHoneycombCityWorld,
  syncLiveHiveWorld
} from '@shared/hive-city-map'
import type { HiveCityMapSnapshot } from '@shared/hive-city-map'
import { LimitResetScheduleFields, formatResetTime, parseResetTime } from './ModelSettingsBlock'

import { useShellApi } from './shell-api'
import { LocalAssistantHiveProposals, useLocalAssistantHasProposals } from './LocalAssistantAccessPanel'
import { useProviderState } from './provider-state'
import { ModelPicker } from './ModelPicker'
import { HiveCatalogDropdown } from './HiveCatalogDropdown'
import { HiveCodexLimitView, HiveExecutionBackendSettings, hiveCodexEffortLabel, readHiveBackendResult, useHiveCodexStatus } from './HiveExecutionBackendSettings'
import type { HiveCodexAdmissionView, HiveExecutionBackend } from './HiveExecutionBackendSettings'
import './hive-settings.css'
import { HiveProjectInstructionEditor } from './HiveProjectInstructionEditor'
import { HiveProjectSpecialists } from './HiveProjectSpecialists'
import { AnalysisKernelPanel } from './AnalysisKernelPanel'
import { UiIcon } from './UiIcon'
import type { UiIconName } from './UiIcon'
import { HivePulseScene } from './components/hive'
import type { StudioSceneProfile, StudioSceneTargets } from './components/hive/pulse-studio-diagnostics'
import { formatHiveTimestamp, HiveCurrentGoal, HiveTaskPanel, readHiveTaskRuns, selectHiveTaskRun } from './HiveTaskPanel'
import type { HiveTaskRun } from './HiveTaskPanel'
import { HIVE_PULSE_COLORS } from './components/hive/pulse-effects'
import { catalogErrorMessage, safeCatalogErrorCode } from './catalog-error'
import { canonicalTool } from './tool-names'
import { failureReasonText } from './recovery-state'
import {
  applyConversationEvents,
  applyInitialConversationHistory,
  conversationEvents,
  createConversationProjection,
  prependConversationEvents,
  resumeAtRetainedBoundary
} from './conversation-projection'
import { collectRecoveryBlockedTaskIds, collectResolvedApprovalIds, collectSessionStartSequence, taskSurvivesRestart } from './approval-state'

interface Props {
  readonly connection: ConnectionState
  readonly events: readonly CoreEvent[]
  readonly repair?: RepairStatus | null
  readonly resolvedApprovalIds?: readonly string[]
  readonly onApprovalResolved?: (approvalId: string) => void
}

interface HiveDashboardProps extends Pick<Props, 'connection' | 'events' | 'resolvedApprovalIds' | 'onApprovalResolved'> {
  readonly simulation?: {
    readonly singlePass?: boolean
    readonly world: import('@shared/hive-city-map').HoneycombWorldState
    readonly timeScale: number
    readonly sceneProfile?: StudioSceneProfile | undefined
    readonly sceneCapture?: ((targets: StudioSceneTargets) => void) | undefined
  }
  readonly onChatOpened?: (chatId: string) => void
  readonly onChatTouched?: () => void
  readonly onComposerBusyChange?: (busy: boolean) => void
  readonly openChatRequested?: boolean
  readonly onChatRequestHandled?: () => void
  /** Read-only presentation context for the shell header, distinct from chat workspace. */
  readonly onProjectSelected?: (project: { readonly name: string; readonly path: string } | null) => void
}

interface HiveChatMessage {
  readonly id: string
  readonly role: 'user' | 'queen'
  readonly text: string
  readonly failed?: boolean
  readonly waitingForCi?: boolean
}

interface HiveUserPrompt {
  readonly taskId: string
  readonly text: string
  readonly sequenceHint: number
}

interface ApprovalRequestView {
  readonly approvalId: string
  readonly taskId: string
  readonly summary: string
  readonly permission: string
  readonly scope: string
  readonly toolName: string
  /** Оценка стоимости действия из `preview`; `null`, если Core её не дал. */
  readonly costUsd: number | null
}

const REPAIR_PROVIDER_LABELS: Record<ChatProviderMode, string> = {
  literouter: 'LiteRouter',
  openai_compatible: 'OpenAI API',
  openai_responses: 'OpenAI Responses',
  ollama: 'Ollama',
  codex_cli: 'Codex CLI'
}

const REPAIR_PHASE_LABELS: Record<RepairStatus['phase'], string> = {
  idle: 'Ожидание ошибок',
  available: 'Можно начать исправление',
  preparing: 'Подготовка исправления',
  diagnosing: 'Анализ ошибок',
  ready_to_commit: 'Нужно подтвердить изменения',
  committing: 'Сохранение изменений',
  ready_to_push: 'Нужно отправить изменения',
  pushing: 'Отправка изменений',
  waiting_ci: 'Ожидание проверок',
  ready_to_update: 'Можно подготовить обновление',
  failed: 'Исправление не удалось',
  cancelled: 'Исправление остановлено'
}

const REPAIR_SUMMARY_LIMIT = 220
const REPAIR_EVIDENCE_LIMIT = 140

function boundedDiagnostic(value: string, limit = REPAIR_SUMMARY_LIMIT): string {
  if (value.length <= limit) return value
  return `${value.slice(0, limit).trimEnd()}…`
}

/** A separate export from the persisted repair queue, not the rolling trace. */
export function formatRepairErrors(status: RepairStatus, exportedAt: string): string {
  const token = (value: unknown): string => typeof value === 'string' &&
    /^[A-Za-z0-9_.:-]{1,128}$/.test(value) && !/secret|password|bearer|token|sk-|api[_-]?key/i.test(value)
    ? value : 'unknown'
  const count = (value: unknown): number => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : 0
  const lines = ['# EvoHime — Repair errors', '', 'Exported: ' + exportedAt,
    'Pending candidates: ' + count(status.errorCount), 'Archived candidates: ' + count(status.archivedErrorCount),
    'Phase: ' + token(status.phase), 'CI: ' + token(status.ciState),
    'Repair provider: ' + token(status.provider), 'Repair model: ' + token(status.model),
    'Archived does not mean fixed. Legacy entries may have only aggregate counts.',
    'Raw errors, prompts, paths and credentials are omitted.', '']
  const append = (title: string, total: number, groups: NonNullable<RepairStatus['failureGroups']>,
    records: NonNullable<RepairStatus['failureRecords']>): void => {
    const grouped = groups.reduce((sum, group) => sum + count(group.count), 0)
    lines.push('## ' + title, '', 'Total: ' + count(total), 'Detailed records retained: ' + records.length,
      'Candidates without retained group: ' + Math.max(0, count(total) - grouped),
      '| Fingerprint | Error code | Count |', '| --- | --- | --- |')
    for (const group of groups) lines.push('| ' + token(group.fingerprint) + ' | ' + token(group.code) + ' | ' + count(group.count) + ' |')
    lines.push('', '| UTC | Task digest | Sequence | Error code | Source | Operation | Core version |',
      '| --- | --- | --- | --- | --- | --- | --- |')
    for (const row of records) lines.push('| ' + new Date(count(row.atMs)).toISOString() + ' | ' +
      token(row.taskDigest) + ' | ' + count(row.sequence) + ' | ' + token(row.code) + ' | ' +
      token(row.source) + ' | ' + token(row.operation) + ' | ' + token(row.coreVersion) + ' |')
    lines.push('')
  }
  append('Pending', status.errorCount, status.failureGroups ?? [], status.failureRecords ?? [])
  for (const batch of status.failureArchives ?? []) {
    append('Archived ' + new Date(count(batch.atMs)).toISOString(), batch.count, batch.groups, batch.records)
  }
  lines.push('## Repair stages', '', '| UTC | Phase | Result | CI | Commit |', '| --- | --- | --- | --- | --- |')
  for (const entry of status.evidence ?? []) lines.push('| ' + new Date(count(entry.atMs)).toISOString() + ' | ' +
    token(entry.phase) + ' | ' + token(entry.result) + ' | ' + token(entry.ciState) + ' | ' + token(entry.commit) + ' |')
  return lines.join('\n') + '\n'
}

function RepairCard({ status, connection, events }: { readonly status: RepairStatus; readonly connection: ConnectionState; readonly events: readonly CoreEvent[] }): React.JSX.Element {
  const api = useShellApi()
  const [message, setMessage] = useState('')
  const [archiveConfirm, setArchiveConfirm] = useState(false)
  const [exporting, setExporting] = useState(false)
  const provider: ChatProviderMode = 'codex_cli'
  const [model, setModel] = useState('')
  const active = ['preparing', 'diagnosing', 'committing', 'pushing', 'waiting_ci'].includes(status.phase)
  const connected = CONNECTED_STATES.includes(connection)
  const selectionReady = connected && model.trim().length > 0

  const command = async (name: 'repair.start' | 'repair.cancel' | 'repair.commit' | 'repair.push' | 'repair.refreshCI' | 'repair.archive', payload: unknown): Promise<void> => {
    if (!api) return
    const outcome = await api.invoke(name, payload as never)
    setMessage(outcome.ok ? outcome.value.summary : outcome.message)
  }

  const exportErrors = async (): Promise<void> => {
    if (!api || exporting) return
    setExporting(true)
    try {
      const outcome = await api.invoke('trace.export', {
        kind: 'repair', content: formatRepairErrors(status, new Date().toISOString())
      })
      if (!outcome.ok) setMessage(outcome.message)
      else if (!outcome.value.cancelled) setMessage('Отчёт об ошибках сохранён.')
    } catch {
      setMessage('Не удалось сохранить отчёт об ошибках.')
    } finally {
      setExporting(false)
    }
  }
  const canArchive = status.errorCount > 0 && ['idle', 'available', 'failed', 'cancelled', 'ready_to_update'].includes(status.phase)
  const retryable = status.phase === 'available' || (status.phase === 'failed' && status.errorCount >= 3)
  const action = retryable
    ? { label: status.phase === 'failed' ? 'Повторить' : 'Починить', name: 'repair.start' as const, payload: { workspacePath: '', provider, model }, disabled: !selectionReady }
    : status.phase === 'ready_to_commit'
      ? { label: 'Применить и закоммитить', name: 'repair.commit' as const, payload: {}, disabled: false }
      : status.phase === 'ready_to_push'
        ? { label: 'Отправить в GitHub', name: 'repair.push' as const, payload: {}, disabled: false }
        : status.phase === 'waiting_ci'
          ? { label: 'Проверить GitHub Actions', name: 'repair.refreshCI' as const, payload: {}, disabled: false }
          : null

  return (
    <article className={`operations-card operations-card--repair${status.error ? ' operations-card--warning' : ''}`}>
      <div className="operations-card__topline">
        <span className="operations-card__phase">{translate(REPAIR_PHASE_LABELS[status.phase] ?? status.phase)}</span>
      </div>
      <h3>{translate("Исправление ошибок")}</h3>
      <div className="operations-card__metric">
        <strong>{translate(status.errorCount)}</strong>
        <span>{translate("ошибок для анализа")}</span>
      </div>
      {(status.archivedErrorCount ?? 0) > 0 ? <small>{translate("В архиве:")} {status.archivedErrorCount}</small> : null}
      {status.summary ? <small>{translate(boundedDiagnostic(status.summary))}</small> : null}
      {status.error ? <small className="operations-card__error">{translate(boundedDiagnostic(status.error))}</small> : null}
      <div className="repair-selection" aria-label={translate("Провайдер и модель самоисправления")}>
        <span className="repair-selection__title">{translate("Чем анализировать")}</span>
        <div className="repair-selection__controls">
          <select aria-label={translate("Провайдер самоисправления")} value={provider} disabled>
            <option value="codex_cli">Codex CLI</option>
          </select>
          <ModelPicker
            connection={connection}
            events={events}
            provider={provider}
            use="agent"
            onModelChange={setModel}
            disabled={active}
          />
        </div>
        {model ? <small>{translate("Выбрано:")} {translate(REPAIR_PROVIDER_LABELS[provider])} · {translate(model)}</small> : <small>{translate("Выбери доступную модель — без неё запуск запрещён.")}</small>}
      </div>
      <div className="operations-card__actions">
        <button type="button" disabled={exporting || !api} onClick={() => void exportErrors()}>{translate("Экспорт ошибок")}</button>
        {canArchive ? <button type="button" onClick={() => {
          if (!archiveConfirm) { setArchiveConfirm(true); return }
          setArchiveConfirm(false)
          void command('repair.archive', {})
        }}>{translate(archiveConfirm ? 'Подтвердить архивирование' : 'Архивировать очередь')}</button> : null}
        {archiveConfirm && canArchive ? <button type="button" onClick={() => setArchiveConfirm(false)}>{translate("Отмена")}</button> : null}
        {action ? <button type="button" disabled={action.disabled || (active && action.name !== 'repair.refreshCI')} onClick={() => void command(action.name, action.payload)}>{translate(action.label)}</button> : null}
        {status.phase === 'ready_to_update' ? <button type="button" onClick={() => void api?.invoke('update.prepare', {})}>{translate("Подготовить обновление")}</button> : null}
        {active ? <button type="button" onClick={() => void command('repair.cancel', {})}>{translate("Остановить")}</button> : null}
      </div>
      {message ? <small>{translate(message)}</small> : null}
    </article>
  )
}

function RepairDiagnostics({ status }: { readonly status: RepairStatus }): React.JSX.Element {
  return (
    <section className="operations-section" aria-label={translate("Подробности исправления ошибок")}>
      <h3>{translate("Подробности исправления ошибок")}</h3>
      <small>{translate("Состояние исправления:")} {translate(status.phase)}</small>
      {(status.failureGroups ?? []).length > 0 ? (
        <details><summary>{translate("Группы ошибок")}</summary>
          {(status.failureGroups ?? []).map((group) => <div key={group.fingerprint}>{group.code} · {group.count}</div>)}
        </details>
      ) : null}
      {status.summary ? (
        <div className="operations-card__diagnostic">
          <small>{translate(boundedDiagnostic(status.summary))}</small>
          {status.summary.length > REPAIR_SUMMARY_LIMIT ? (
            <details>
              <summary>{translate("Показать полный отчёт")}</summary>
              <pre>{translate(status.summary)}</pre>
            </details>
          ) : null}
        </div>
      ) : null}
      {status.provider && status.model ? <small>{translate("Последний run:")} {translate(REPAIR_PROVIDER_LABELS[status.provider])} · {translate(status.model)}</small> : null}
      {status.commit ? <small>commit {translate(status.commit.slice(0, 12))} · CI: {translate(status.ciState)}</small> : null}
      {status.evidence && status.evidence.length > 0 ? (
        <div className="operations-card__evidence">
          {status.evidence.slice(-4).map((entry) => (
            <small key={`${entry.phase}-${entry.atMs}`} title={entry.detail}>
              {translate(entry.phase)}: {translate(entry.result)} · {translate(boundedDiagnostic(entry.detail, REPAIR_EVIDENCE_LIMIT))}
            </small>
          ))}
        </div>
      ) : null}
    </section>
  )
}

const CONNECTED_STATES: readonly ConnectionState[] = ['connected', 'replaying', 'resyncing']

/**
 * Metadata of one memory record as Core reports it. There is deliberately no
 * `statement` field: `memory.pending` and `memory.conflicts` never carry a
 * body, so the panel cannot leak one even by accident.
 */
interface MemoryMetadata {
  readonly id: string
  readonly kind: string
  readonly canonical_subject: string | null
  readonly confirmation_state: string
  readonly privacy_class: string
  readonly source_trust: string
  readonly model_confidence: number
  readonly verification_confidence: number
  readonly validation_status: string
  readonly policy_version: string
  readonly authority?: string
  readonly durability?: string
  readonly confidence?: number
  readonly expires_at_ms: string | null
}

interface MemoryConflict {
  readonly pending: MemoryMetadata
  readonly active: MemoryMetadata
  readonly conflict_key: string
  readonly supersession_chain: readonly string[]
}

interface MemoryExtractionDiagnostic {
  readonly stage: 'source' | 'extractor' | 'candidate' | 'finalization' | 'recovery'
  readonly status: 'attempted' | 'skipped' | 'captured' | 'rejected' | 'duplicate' | 'conflict' | 'superseded' | 'deferred' | 'recovered' | 'committed' | 'stale' | 'failed'
  readonly origin: 'dialog' | 'ambient' | 'recovery'
  readonly reason_code: string | null
  readonly source_id: string | null
  readonly backlog: number
  readonly conflict_count: number
  readonly suppressed_reentry_count: number
}

const MEMORY_EXTRACTION_STATUS_LABELS: Record<MemoryExtractionDiagnostic['status'], string> = {
  attempted: 'выполняется',
  skipped: 'пропущено',
  captured: 'источник сохранён',
  rejected: 'кандидат отклонён',
  duplicate: 'дубликат',
  conflict: 'конфликт',
  superseded: 'заменено новой версией',
  deferred: 'отложено',
  recovered: 'восстановлено',
  committed: 'зафиксировано',
  stale: 'источник устарел',
  failed: 'ошибка'
}

interface WorkspaceIndexStatus {
  readonly workspace_key: string
  readonly generation: number | null
  readonly status: string
  readonly indexed_files: number
  readonly chunks: number
  readonly excluded: number
  readonly dirty: boolean
  readonly published_at: number | null
  readonly vector_mode: string
  readonly vector_index_id: string | null
}

interface WorkspaceSearchPayload {
  readonly search: {
    readonly query_id: string
    readonly evidence: readonly { readonly relative_path: string; readonly lines: readonly number[] | null }[]
    readonly diagnostics: { readonly mode: string; readonly coverage: number; readonly stop_reason: string }
    readonly uncertainty: string | null
  }
}

interface ChildTimelineItem {
  readonly child_task_id?: string
  readonly role?: string
  readonly state?: string
  readonly revision?: number
  readonly reason_code?: string | null
  readonly lease_live?: boolean
  readonly dead_letter?: boolean
  readonly parent_sequence?: number
  readonly depth?: number
  readonly budget?: { readonly max_tokens?: number; readonly max_time_seconds?: number; readonly max_tool_calls?: number }
  readonly report_status?: string | null
  readonly report_summary?: string | null
  readonly spawned_subagents?: number
  readonly planned_ceiling?: number
  readonly extensions_granted?: number
  readonly lazy_waiting?: number
  readonly in_flight_subagents?: number
  readonly extension_requested?: boolean
}

interface RetainedChildProjection {
  readonly child_id?: string
  readonly role?: string
  readonly stable_name?: string
  readonly lifecycle?: string
  readonly revision?: number
  readonly registry_version?: number
  readonly last_active_at_ms?: number
  readonly retained_until_ms?: number
  readonly pending_count?: number
  readonly invalidation_reason?: string
  readonly last_delivery_outcome?: string
}

const HIVE_SESSION_STATUS_LABELS: Record<string, string> = {
  starting: 'Запуск сессии', waiting: 'Сессия ожидает', running: 'Сессия выполняется',
  completed: 'Сессия завершена', failed: 'Ошибка сессии', interrupted: 'Сессия прервана',
  recovery_required: 'Требуется сверка результата', unavailable: 'Сессия недоступна'
}

/** Normalized, bounded view of Core's `hive_state.snapshot` payload. */
interface HiveHostMetricView {
  readonly value: number
  readonly observedAtMs: number
  readonly expiresAtMs: number
}

interface HiveHostResourcesView {
  readonly observedAtMs: number
  readonly cpu: HiveHostMetricView | null
  readonly memoryAvailable: HiveHostMetricView | null
  readonly storageFree: HiveHostMetricView | null
  readonly gpu: HiveHostMetricView | null
}

// Match Core's default PressurePolicy maximum age. Its own freshness cap may
// be stricter than this, and a disconnected or expired sample is never live.
const HIVE_HOST_MAX_AGE_MS = 5_000
// A last-known display is never an authoritative pressure sample.
const HIVE_HOST_LAST_KNOWN_MS = 15_000

function readHiveHostMetric(value: unknown): HiveHostMetricView | null {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null
  const metric = value as Record<string, unknown>
  const measured = metric['value'], observed = metric['observed_at_ms'], freshness = metric['freshness_ms']
  if (metric['status'] !== 'available' || metric['unit'] !== 'percent' ||
    typeof metric['source'] !== 'string' || metric['source'].trim().length === 0 || metric['source'].length > 96 ||
    typeof measured !== 'number' || !Number.isFinite(measured) || measured < 0 || measured > 100 ||
    typeof observed !== 'number' || !Number.isSafeInteger(observed) || observed <= 0 ||
    typeof freshness !== 'number' || !Number.isSafeInteger(freshness) || freshness < 0) return null
  const expiresAtMs = observed + Math.min(freshness, HIVE_HOST_MAX_AGE_MS)
  if (!Number.isSafeInteger(expiresAtMs)) return null
  return { value: measured, observedAtMs: observed, expiresAtMs }
}

function readHiveHostResources(value: unknown): HiveHostResourcesView | null {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return null
  const host = value as Record<string, unknown>
  const observed = host['observed_at_ms']
  if (typeof observed !== 'number' || !Number.isSafeInteger(observed) || observed <= 0) return null
  return {
    observedAtMs: observed,
    cpu: readHiveHostMetric(host['cpu_percent']),
    memoryAvailable: readHiveHostMetric(host['memory_available_percent']),
    storageFree: readHiveHostMetric(host['storage_free_percent']),
    gpu: readHiveHostMetric(host['gpu_percent'])
  }
}

function currentHiveHostPercent(metric: HiveHostMetricView | null | undefined, nowMs: number, invert = false): number | null {
  if (!metric || nowMs < metric.observedAtMs || nowMs > metric.expiresAtMs) return null
  return Math.round(invert ? 100 - metric.value : metric.value)
}

interface HiveStateView {
  readonly hostResources: HiveHostResourcesView | null
  readonly queen: { readonly status: string; readonly name: string; readonly reason: string; readonly wakeAtMs: number | null }
  readonly metrics: {
    readonly totalAgentsOnline: number | null
    readonly activeTasks: number | null
    readonly tasksToday: number
    readonly averageTaskTimeSec: number
    readonly efficiencyPercent: number
  }
  readonly departments: readonly {
    readonly role: string
    readonly activeCount: number
    readonly maxCapacity: number
  }[]
  readonly activeAgents: readonly {
    readonly id: string
    readonly displayName?: string
    readonly projectId?: string
    readonly role: string
    readonly currentAction: string
    readonly depth: number
    readonly spawnedSubagents: number
    readonly ceiling: number
    readonly session?: {
      readonly backend: HiveExecutionBackend
      readonly model: string
      readonly status: string
      readonly startedAtMs: number
      readonly updatedAtMs: number
    }
  }[]
  readonly taskFlow: { readonly processing: number; readonly analyzing: number; readonly generatingPlan: number }
  readonly limits: { readonly maxSubagentsPerWorker: number; readonly maxParallelSubagents: number | null; readonly parallelSubagentsScope: 'project' | null; readonly codexCliBatchLimit: number | null; readonly codexCliBatchLimitReason: 'adapter' | null }
  readonly budget: {
    readonly provider: string
    readonly historyAvailable: boolean
    readonly observedWindows: { readonly minute: boolean; readonly fourHours: boolean; readonly day: boolean }
    readonly model: string
    readonly requestsLastMinute: number
    readonly requestsLastHour: number
    readonly requestsLast4Hours: number
    readonly requestsLastDay: number
    readonly limits: ProviderLimits
    readonly minuteExhausted: boolean
    readonly exhausted: boolean
    readonly dailyCostAvailable: boolean
    readonly dailyCostNanoUsd: number | null
    readonly dailyTokenQuota: number | null
    readonly dailyTokensRemaining: number | null
    readonly quotaResetUtcMidnight: boolean
    readonly fallbackProvider: string | null
    readonly fallbackModel: string | null
    readonly fallbackTokensRemaining: number | null
    readonly fallbackTokensUsed: number
    readonly fallbackDailyTokenQuota: number | null
    readonly fallbackQuotaResetUtcMidnight: boolean
  }
  readonly dailyBudgetUsd: number
  readonly watchedRepositories: readonly {
    readonly path: string
    readonly status: 'idle' | 'scanning' | 'working' | 'error'
    readonly lastScannedAtMs: number | null
    readonly currentTask: string | null
  }[]
  readonly projectPermissions: Readonly<Record<string, HiveProjectPermissionsView>>
  readonly projects: readonly HiveProjectSummaryView[]
  readonly hiveProviderProfile: string | null
  readonly hiveModel: string | null
  readonly hiveExecutionBackend: HiveExecutionBackend
  readonly hiveCodexModel: string | null
  readonly hiveCodexReasoningEffort: string | null
  readonly hiveCodexStatus: HiveCodexAdmissionView | null
  readonly hiveFallbackProviderProfile: string | null
  readonly hiveFallbackModel: string | null
  readonly hiveProviderLimits: ProviderLimits
  readonly hiveRequestIntervalMs: number
  readonly hiveFallbackProviderLimits: ProviderLimits
  readonly hiveDailyTokenQuota: number
  readonly hiveFallbackDailyTokenQuota: number
  readonly hiveTokenQuotaConfigured: boolean
  readonly hiveFallbackTokenQuotaConfigured: boolean
  readonly hiveQuotaResetUtcMidnight: boolean
  readonly hiveFallbackQuotaResetUtcMidnight: boolean
  readonly hiveResetSchedule: LimitResetSchedule
  readonly hiveFallbackResetSchedule: LimitResetSchedule
  readonly hiveProviderConfigs: Readonly<Record<string, HiveProviderRouteSettingsView>>
  readonly hiveFallbackProviderConfigs: Readonly<Record<string, HiveProviderRouteSettingsView>>
  readonly hiveLimitSettingsByModel: boolean
  readonly proactiveEvolutionEnabled: boolean
  /** Null for old Core snapshots without explicit admission-mode support. */
  readonly autonomousAdmissionPaused: boolean | null
  readonly hiveReasoningEffort: 'auto' | 'off' | 'low' | 'medium' | 'high' | 'xhigh' | 'max'
  readonly hiveMaxContextTokens: number | null
  readonly hiveContextCompressionTokens: number | null
  readonly observationStatus: string
  readonly nextWakeAtMs: number | null
}

interface HiveProjectPermissionsView {
  readonly read: boolean
  readonly edit: boolean
  readonly run_commands: boolean
  readonly commit: boolean
  readonly push: boolean
  readonly git_push_policy: HiveGitPushPolicyView
  readonly allow_self_tools: boolean
  readonly allow_autonomous_pulse: boolean
}

interface HiveProjectSnapshotPermissionsView extends Omit<HiveProjectPermissionsView, 'allow_autonomous_pulse'> {
  /** Null when older or partial Core snapshots omit the scheduling grant. */
  readonly allow_autonomous_pulse: boolean | null
}

type HiveGitPushPolicyView = 'manual' | 'after_each_commit' | 'after_goal_completion'
type HiveProjectBooleanPermissionView = Exclude<keyof HiveProjectPermissionsView, 'git_push_policy'>

function parseHiveGitPushPolicy(value: unknown): HiveGitPushPolicyView {
  return value === 'after_each_commit' || value === 'after_goal_completion' ? value : 'manual'
}

type HiveProjectSurveyPhaseView = 'not_studied' | 'studying' | 'completed' | 'partial' | 'stale'

function surveyPhaseLabel(phase: HiveProjectSurveyPhaseView | null): string {
  switch (phase) {
    case 'not_studied': return 'Не изучен'
    case 'studying': return 'Изучается'
    case 'completed': return 'Разведка завершена'
    case 'partial': return 'Частично изучен'
    case 'stale': return 'Нужно обновить знания'
    default: return 'Статус изучения неизвестен'
  }
}

interface HiveProjectSummaryView {
  readonly projectId: string
  readonly path: string
  readonly name: string
  readonly permissions: HiveProjectSnapshotPermissionsView
  readonly queenStatus: string
  readonly activeAgentsCount: number | null
  /** Undefined: older Core; null: explicitly inherit its default. */
  readonly maxParallelSubagents?: number | null
  readonly directBatchCeiling: number | null
  readonly attentionCount: number
  readonly dailyCostNanoUsd: number | null
  readonly requestsToday: number
  readonly surveyStale: boolean
  readonly surveyPhase: HiveProjectSurveyPhaseView | null
  readonly lastSurveyAtMs: number | null
  readonly paused: boolean | null
}

type HiveSummaryPeriod = 'day' | 'week' | 'month'

interface HiveModelActivityView {
  readonly input_tokens: number | null
  readonly output_tokens: number | null
  readonly total_tokens: number | null
  readonly cached_input_tokens: number | null
  readonly usage_samples: number | null
  readonly cache_samples: number | null
  readonly model_requests: number | null
  readonly mean_response_ms: number | null
  readonly latency_samples: number | null
  readonly codex_logical_turns: number | null
  readonly usage_available: boolean
  readonly requests_available: boolean
  readonly truncated: boolean
}

function readHiveModelActivity(value: unknown): HiveModelActivityView | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null
  const row = value as Record<string, unknown>
  const count = (key: string): number | null => {
    const n = row[key]
    return typeof n === 'number' && Number.isSafeInteger(n) && n >= 0 ? n : null
  }
  return {
    input_tokens: count('input_tokens'), output_tokens: count('output_tokens'),
    total_tokens: count('total_tokens'), cached_input_tokens: count('cached_input_tokens'),
    usage_samples: count('usage_samples'), cache_samples: count('cache_samples'),
    model_requests: count('model_requests'), mean_response_ms: count('mean_response_ms'),
    latency_samples: count('latency_samples'), codex_logical_turns: count('codex_logical_turns'),
    usage_available: row['usage_available'] === true,
    requests_available: row['requests_available'] === true,
    truncated: row['truncated'] === true
  }
}

function measuredSummaryNumber(value: number | null | undefined): string {
  return typeof value === 'number' ? formatNumber(value) : '—'
}

interface HiveSummaryFailureView {
  readonly timestamp_ms: number | null
  readonly state: 'failed' | 'rejected' | 'timed_out'
  readonly role: string | null
  readonly error_code: string | null
  readonly phase: string | null
  readonly http_status: number | null
}

function readHiveSummaryFailures(value: unknown): readonly HiveSummaryFailureView[] | null {
  if (!Array.isArray(value)) return null
  const token = (item: unknown) => typeof item === 'string' && /^[a-z][a-z0-9_.-]{0,63}$/.test(item) ? item : null
  return value.slice(0, 20).flatMap((item): HiveSummaryFailureView[] => {
    if (!item || typeof item !== 'object' || Array.isArray(item)) return []
    const row = item as Record<string, unknown>
    const state = row['state']
    if (state !== 'failed' && state !== 'rejected' && state !== 'timed_out') return []
    const time = row['timestamp_ms']
    return [{
      timestamp_ms: typeof time === 'number' && Number.isSafeInteger(time) && time > 0 && time <= 8_640_000_000_000_000 ? time : null,
      state, role: token(row['role']), error_code: token(row['error_code']), phase: token(row['phase']),
      http_status: typeof row['http_status'] === 'number' && Number.isInteger(row['http_status']) && row['http_status'] >= 100 && row['http_status'] <= 599 ? row['http_status'] : null
    }]
  })
}

function HiveSummaryFailures({ title, count, rows }: {
  readonly title: string
  readonly count: number | null
  readonly rows: readonly HiveSummaryFailureView[] | null
}) {
  const locale = useAppLocale()
  return (
    <details className="hive-summary-failure-list" aria-label={title}>
      <summary><span>{title}</span><strong>{count ?? '—'}</strong></summary>
      {rows === null ? <p className="hive-summary-card__note">{translate('Подробности недоступны для этой версии журнала.')}</p>
        : rows.length === 0 ? <p className="hive-summary-card__note">{translate('В доступной истории за период нет записей.')}</p>
          : <ul>
            {rows.map((row, index) => (
              <li key={index}>
                <div className="hive-summary-failure-list__heading">
                  <strong>{translate(row.state === 'rejected' ? 'Отклонено' : row.state === 'timed_out' ? 'Истекло время ожидания' : 'С ошибкой')}</strong>
                  {row.timestamp_ms == null ? <span>—</span> : <time dateTime={new Date(row.timestamp_ms).toISOString()}>
                    {formatHiveTimestamp(row.timestamp_ms, locale)}
                  </time>}
                </div>
                {row.role ? <span>{translate(HIVE_ROLE_AGENT_LABELS[row.role] ?? (row.role === 'queen' ? 'Королева Ева' : 'Агент'))}</span> : null}
                <p>{row.error_code ? translate(failureReasonText(row.error_code)) : translate('Причина не записана в журнале.')}{row.http_status != null ? <span> (HTTP {row.http_status})</span> : null}</p>
                {row.error_code || row.phase ? <small>{[row.error_code, row.phase].filter(Boolean).join(' · ')}</small> : null}
              </li>
            ))}
          </ul>}
      {rows !== null && count !== null && rows.length < count ? <p className="hive-summary-card__note">{translate('Показаны только последние доступные записи.')}</p> : null}
    </details>
  )
}

interface HiveActivityCountsView {
  readonly tasks_started: number
  readonly tasks_completed: number
  readonly tasks_successful: number | null
  readonly tasks_partial: number | null
  readonly tasks_budget_exhausted: number | null
  readonly tasks_waiting_for_ci: number | null
  readonly tasks_other_completion: number | null
  readonly child_failures: number | null
  readonly task_failure_details: readonly HiveSummaryFailureView[] | null
  readonly child_failure_details: readonly HiveSummaryFailureView[] | null
  readonly tasks_failed: number
  readonly tasks_stopped: number
  readonly delegated_agents: number
  readonly files_targeted: number
  readonly file_write_calls: number
  readonly successful_file_writes: number
  readonly command_calls: number
  readonly read_calls: number
  readonly tool_calls: number
  readonly model_activity: HiveModelActivityView | null
}

interface HiveActivitySummaryView {
  readonly project_id: string
  readonly truncated: boolean
  readonly periods: Readonly<Record<HiveSummaryPeriod, HiveActivityCountsView>>
}

function readHiveActivitySummary(event: CoreEvent | undefined, projectId: string): HiveActivitySummaryView | null {
  if (!event || event.eventType !== 'hive_project.detail') return null
  const detail = eventBody(event)
  if (detail['project_id'] !== projectId || typeof detail['history'] !== 'object' || detail['history'] === null) return null
  const history = detail['history'] as Record<string, unknown>
  const periods = history['periods'] as Record<string, unknown> | undefined
  if (!periods || history['project_id'] !== projectId) return null
  const toCounts = (value: unknown): HiveActivityCountsView | null => {
    if (!value || typeof value !== 'object') return null
    const row = value as Record<string, unknown>
    const keys = ['tasks_started', 'tasks_completed', 'tasks_failed', 'tasks_stopped', 'delegated_agents', 'files_targeted', 'file_write_calls', 'successful_file_writes', 'command_calls', 'read_calls', 'tool_calls'] as const
    if (keys.some((key) => typeof row[key] !== 'number' || !Number.isFinite(row[key]))) return null
    const count = (key: string) => typeof row[key] === 'number' && Number.isSafeInteger(row[key]) && (row[key] as number) >= 0 ? row[key] as number : null
    return {
      ...(row as unknown as HiveActivityCountsView),
      tasks_successful: count('tasks_successful'), tasks_partial: count('tasks_partial'),
      tasks_budget_exhausted: count('tasks_budget_exhausted'), tasks_waiting_for_ci: count('tasks_waiting_for_ci'), tasks_other_completion: count('tasks_other_completion'),
      child_failures: count('child_failures'),
      task_failure_details: readHiveSummaryFailures(row['task_failure_details']),
      child_failure_details: readHiveSummaryFailures(row['child_failure_details']),
      model_activity: readHiveModelActivity(row['model_activity'])
    }
  }
  const day = toCounts(periods['day'])
  const week = toCounts(periods['week'])
  const month = toCounts(periods['month'])
  if (!day || !week || !month) return null
  return {
    project_id: projectId,
    truncated: history['truncated'] === true,
    periods: { day, week, month }
  }
}

const DEFAULT_HIVE_PROJECT_PERMISSIONS: HiveProjectPermissionsView = {
  read: true,
  edit: false,
  run_commands: false,
  commit: false,
  push: false,
  git_push_policy: 'manual',
  allow_self_tools: false,
  allow_autonomous_pulse: false
}

interface HiveModelTokenWeightsView {
  readonly token_multiplier: number
  readonly cache_token_multiplier: number
}

interface HiveProviderModelSettingsView {
  readonly limits: ProviderLimits
  readonly dailyTokenQuota: number
  readonly quotaResetUtcMidnight: boolean
  readonly resetSchedule: LimitResetSchedule
  readonly tokenQuotaConfigured: boolean
}

interface HiveProviderRouteSettingsView {
  readonly model: string | null
  readonly limits: ProviderLimits
  readonly modelSettings?: Readonly<Record<string, HiveProviderModelSettingsView>>
  readonly dailyTokenQuota: number
  readonly quotaResetUtcMidnight: boolean
  readonly resetSchedule: LimitResetSchedule
  readonly tokenQuotaConfigured: boolean
  readonly modelTokenWeights?: Readonly<Record<string, HiveModelTokenWeightsView>>
}

/** Normalized view of the independent `hive.observation_status` projection. */
interface HiveObservationStateView {
  readonly status: string
  readonly reason: string
  readonly enabled: boolean
  readonly nextWakeAtMs: number | null
}

const KIND_LABELS: Record<string, string> = {
  preference: 'предпочтение',
  constraint: 'ограничение',
  decision: 'решение',
  entity: 'факт',
  lesson: 'урок',
  session_summary: 'сводка сессии'
}

const TRUST_LABELS: Record<string, string> = {
  user: 'сказал пользователь',
  tool_output: 'вывод инструмента',
  document: 'документ',
  model_inference: 'вывод модели',
  ambient: 'услышано'
}

const PROPOSAL_KIND_LABELS: Record<string, string> = {
  suggestion: 'предложенная задача',
  reminder: 'напоминание'
}

/** Источник кандидата в фильтре очереди. */
type SourceFilter = 'all' | 'ambient' | 'dialog'

const SOURCE_FILTERS: readonly { readonly value: SourceFilter; readonly label: string }[] = [
  { value: 'all', label: 'Все источники' },
  { value: 'dialog', label: 'Из диалога' },
  { value: 'ambient', label: 'Услышано' }
]

function parsePayload<T>(event: CoreEvent | undefined, key: string): T | null {
  if (!event) return null
  try {
    const parsed = JSON.parse(event.payload) as Record<string, unknown>
    return (parsed[key] as T) ?? null
  } catch {
    return null
  }
}

function parseMemoryExtractionDiagnostic(event: CoreEvent): MemoryExtractionDiagnostic | null {
  let parsed: unknown
  try {
    parsed = JSON.parse(event.payload)
  } catch {
    return null
  }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return null
  const payload = (parsed as Record<string, unknown>)['MemoryExtractionDiagnostic']
  if (payload === null || typeof payload !== 'object' || Array.isArray(payload)) return null
  const value = payload as Record<string, unknown>
  const stages: readonly string[] = ['source', 'extractor', 'candidate', 'finalization', 'recovery']
  const statuses: readonly string[] = ['attempted', 'skipped', 'captured', 'rejected', 'duplicate', 'conflict', 'superseded', 'deferred', 'recovered', 'committed', 'stale', 'failed']
  const origins: readonly string[] = ['dialog', 'ambient', 'recovery']
  const counter = (key: string): number | null => {
    const count = value[key]
    return typeof count === 'number' && Number.isSafeInteger(count) && count >= 0 && count <= 1_000_000
      ? count
      : null
  }
  const backlog = counter('backlog')
  const conflictCount = counter('conflict_count')
  const suppressedReentryCount = counter('suppressed_reentry_count')
  if (
    typeof value['stage'] !== 'string' || !stages.includes(value['stage']) ||
    typeof value['status'] !== 'string' || !statuses.includes(value['status']) ||
    typeof value['origin'] !== 'string' || !origins.includes(value['origin']) ||
    backlog === null || conflictCount === null || suppressedReentryCount === null
  ) return null
  const reason = value['reason_code']
  const sourceId = value['source_id']
  if (reason !== null && (typeof reason !== 'string' || reason.length > 64 || !/^[a-z0-9_]+$/.test(reason))) return null
  if (sourceId !== null && (typeof sourceId !== 'string' || sourceId.length > 128 || !/^[a-zA-Z0-9:_-]+$/.test(sourceId))) return null
  return {
    stage: value['stage'] as MemoryExtractionDiagnostic['stage'],
    status: value['status'] as MemoryExtractionDiagnostic['status'],
    origin: value['origin'] as MemoryExtractionDiagnostic['origin'],
    reason_code: reason as string | null,
    source_id: sourceId as string | null,
    backlog,
    conflict_count: conflictCount,
    suppressed_reentry_count: suppressedReentryCount
  }
}

/**
 * Parses Core's hive snapshot defensively.
 *
 * The payload crosses IPC from Core, but the renderer still clamps every number
 * and string: a malformed or oversized projection must render as safe defaults
 * instead of escaping into the DOM.
 */
function parseHiveState(event: { readonly payload: string } | undefined): HiveStateView | null {
  if (!event) return null
  let parsed: unknown
  try {
    parsed = JSON.parse(event.payload)
  } catch {
    return null
  }
  if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return null
  const root = parsed as Record<string, unknown>
  const backend = root['hive_execution_backend']
  if (backend !== undefined && backend !== 'model_gateway' && backend !== 'codex_cli') return null
  // Оболочка и Core выпускаются отдельными модулями, поэтому опубликованный
  // Core может отставать от UI. Известные версии проекции читаются с defaults
  // для отсутствующих секций; неизвестная версия отклоняется целиком.
  const version = root['schema_version']
  // Верхняя граница соответствует HIVE_STATE_SCHEMA_VERSION в evohime-hive-contract.
  if (typeof version !== 'number' || !Number.isInteger(version) || version < 1 || version > 9) return null
  const record = (value: unknown): Record<string, unknown> =>
    value !== null && typeof value === 'object' && !Array.isArray(value)
      ? (value as Record<string, unknown>)
      : {}
  const text = (value: unknown, max = 128): string =>
    typeof value === 'string' ? value.slice(0, max) : ''
  const count = (value: unknown, max: number): number =>
    typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? Math.min(value, max) : 0
  const list = (value: unknown, max: number): readonly Record<string, unknown>[] =>
    Array.isArray(value)
      ? value.filter((item) => item !== null && typeof item === 'object' && !Array.isArray(item)).slice(0, max) as Record<string, unknown>[]
      : []
  const parseHiveProviderConfigsMap = (raw: unknown): Readonly<Record<string, HiveProviderRouteSettingsView>> => {
    const mapRecord = record(raw)
    const result: Record<string, HiveProviderRouteSettingsView> = {}
    for (const [provider, entryRaw] of Object.entries(mapRecord)) {
      const key = provider.trim().toLowerCase()
      if (!key || !entryRaw || typeof entryRaw !== 'object' || Array.isArray(entryRaw)) continue
      const entry = entryRaw as Record<string, unknown>
      const reset = record(entry['reset_schedule'])
      const quotaResetUtcMidnight = entry['quota_reset_utc_midnight'] === true
      const rawWeights = record(entry['model_token_weights'])
      const modelTokenWeights: Record<string, HiveModelTokenWeightsView> = {}
      for (const [modelName, weightRaw] of Object.entries(rawWeights)) {
        const trimmedModel = modelName.trim()
        const wRec = record(weightRaw)
        const tokenMult = typeof wRec['token_multiplier'] === 'number' && Number.isFinite(wRec['token_multiplier'])
          ? wRec['token_multiplier']
          : 1
        const cacheMult = typeof wRec['cache_token_multiplier'] === 'number' && Number.isFinite(wRec['cache_token_multiplier'])
          ? wRec['cache_token_multiplier']
          : 1
        if (trimmedModel.length > 0 && tokenMult >= 0 && tokenMult <= 100 && cacheMult >= 0 && cacheMult <= 10) {
          modelTokenWeights[trimmedModel] = { token_multiplier: tokenMult, cache_token_multiplier: cacheMult }
        }
      }
      const rawModelSettings = record(entry['model_settings'])
      const modelSettings: Record<string, {
        readonly limits: ProviderLimits
        readonly dailyTokenQuota: number
        readonly quotaResetUtcMidnight: boolean
        readonly resetSchedule: LimitResetSchedule
        readonly tokenQuotaConfigured: boolean
      }> = {}
      for (const [modelName, settingsRaw] of Object.entries(rawModelSettings)) {
        const trimmedModel = modelName.trim()
        if (!trimmedModel || trimmedModel.length > 128) continue
        const modelEntry = record(settingsRaw)
        const modelLimits = record(modelEntry['limits'])
        const modelReset = record(modelEntry['reset_schedule'])
        const modelQuotaReset = modelEntry['quota_reset_utc_midnight'] === true
        modelSettings[trimmedModel] = {
          limits: {
            rpm: count(modelLimits['rpm'], 4_294_967_295),
            rph: count(modelLimits['rph'], 4_294_967_295),
            rp4h: count(modelLimits['rp4h'], 4_294_967_295),
            rpd: count(modelLimits['rpd'], 4_294_967_295)
          },
          dailyTokenQuota: count(modelEntry['daily_token_quota'], 1_000_000_000_000),
          quotaResetUtcMidnight: modelQuotaReset,
          resetSchedule: {
            enabled: modelReset['enabled'] === true || modelQuotaReset,
            time_minutes: count(modelReset['time_minutes'], 1_439),
            utc_offset_hours: typeof modelReset['utc_offset_hours'] === 'number' && Number.isInteger(modelReset['utc_offset_hours'])
              ? Math.max(-12, Math.min(14, modelReset['utc_offset_hours']))
              : 0
          },
          tokenQuotaConfigured: modelEntry['token_quota_configured'] === true
        }
      }
      result[key] = {
        model: typeof entry['model'] === 'string' && entry['model'].trim().length > 0
          ? entry['model'].trim().slice(0, 128)
          : null,
        limits: {
          rpm: count(record(entry['limits'])['rpm'], 4_294_967_295),
          rph: count(record(entry['limits'])['rph'], 4_294_967_295),
          rp4h: count(record(entry['limits'])['rp4h'], 4_294_967_295),
          rpd: count(record(entry['limits'])['rpd'], 4_294_967_295)
        },
        dailyTokenQuota: count(entry['daily_token_quota'], 1_000_000_000_000),
        quotaResetUtcMidnight,
        resetSchedule: {
          enabled: reset['enabled'] === true || quotaResetUtcMidnight,
          time_minutes: count(reset['time_minutes'], 1_439),
          utc_offset_hours: typeof reset['utc_offset_hours'] === 'number' && Number.isInteger(reset['utc_offset_hours'])
            ? Math.max(-12, Math.min(14, reset['utc_offset_hours']))
            : 0
        },
        tokenQuotaConfigured: entry['token_quota_configured'] === true,
        ...(Object.keys(modelSettings).length > 0 ? { modelSettings } : {}),
        ...(Object.keys(modelTokenWeights).length > 0 ? { modelTokenWeights } : {})
      }
    }
    return result
  }
  const queen = record(root['queen'])
  const metrics = record(root['metrics'])
  const taskFlow = record(root['task_flow'])
  const limits = record(root['limits'])
  const budget = record(root['budget'])
  const rawLimits = record(budget['limits'])
  const codexStatus = record(root['hive_codex_status'])
  const codexReason = text(codexStatus['reason'], 80)
  const codexRetry = codexStatus['retry_at_ms']
  const hiveCodexStatus: HiveCodexAdmissionView | null = typeof codexStatus['available'] === 'boolean' &&
    typeof codexStatus['limited'] === 'boolean' ? {
      available: codexStatus['available'], limited: codexStatus['limited'],
      reason: /^[a-z0-9_]{1,80}$/.test(codexReason) ? codexReason : '',
      retryAtMs: typeof codexRetry === 'number' && Number.isSafeInteger(codexRetry) && codexRetry > 0 ? codexRetry : null
    } : null
  return {
    hostResources: readHiveHostResources(root['host_resources']),
    queen: {
      status: text(queen['status'], 32),
      name: text(queen['name'], 64),
      reason: text(queen['reason'], 180),
      wakeAtMs: typeof queen['wake_at_ms'] === 'number' && Number.isSafeInteger(queen['wake_at_ms']) ? queen['wake_at_ms'] : null
    },
    metrics: {
      totalAgentsOnline: typeof metrics['total_agents_online'] === 'number' &&
        Number.isSafeInteger(metrics['total_agents_online']) && metrics['total_agents_online'] >= 0
        ? count(metrics['total_agents_online'], 65_535) : null,
      activeTasks: typeof metrics['active_tasks'] === 'number' &&
        Number.isSafeInteger(metrics['active_tasks']) && metrics['active_tasks'] >= 0
        ? count(metrics['active_tasks'], 65_535) : null,
      tasksToday: count(metrics['tasks_today'], 1_000_000),
      averageTaskTimeSec: count(metrics['average_task_time_sec'], 86_400),
      efficiencyPercent: count(metrics['efficiency_percent'], 100)
    },
    departments: list(root['departments'], 16).map((item) => ({
      role: text(item['role']),
      activeCount: count(item['active_count'], 65_535),
      maxCapacity: count(item['max_capacity'], 65_535)
    })),
    activeAgents: list(root['active_agents'], 64).map((item) => {
      const displayName = typeof item['display_name'] === 'string' ? item['display_name'].trim() : ''
      const projectId = text(item['project_id'], 128)
      const session = record(item['session'])
      const sessionBackend = session['backend']
      const sessionStatus = text(session['status'], 32)
      const sessionModel = text(session['model'], 128)
      const started = session['started_at_ms']
      const updated = session['updated_at_ms']
      const sessionView: HiveStateView['activeAgents'][number]['session'] | null = (sessionBackend === 'codex_cli' || sessionBackend === 'model_gateway') &&
        ['starting', 'waiting', 'running', 'completed', 'failed', 'interrupted', 'recovery_required', 'unavailable'].includes(sessionStatus) &&
        sessionModel && typeof started === 'number' && Number.isSafeInteger(started) && started > 0 &&
        typeof updated === 'number' && Number.isSafeInteger(updated) && updated >= started
        ? { backend: sessionBackend, model: sessionModel, status: sessionStatus, startedAtMs: started, updatedAtMs: updated }
        : null
      return {
        id: text(item['id']),
        ...(displayName ? { displayName } : {}),
        ...(projectId ? { projectId } : {}),
        role: text(item['role']),
        currentAction: text(item['current_action'], 64),
        depth: count(item['depth'], 255),
        spawnedSubagents: count(item['spawned_subagents'], 65_535),
        ceiling: count(item['ceiling'], 65_535),
        ...(sessionView ? { session: sessionView } : {})
      }
    }),
    taskFlow: {
      processing: count(taskFlow['processing'], 255),
      analyzing: count(taskFlow['analyzing'], 255),
      generatingPlan: count(taskFlow['generating_plan'], 255)
    },
    limits: {
      maxSubagentsPerWorker: count(limits['max_subagents_per_worker'], 65_535),
      maxParallelSubagents: typeof limits['max_parallel_subagents'] === 'number' &&
        Number.isSafeInteger(limits['max_parallel_subagents']) && limits['max_parallel_subagents'] >= 0
        ? count(limits['max_parallel_subagents'], 4_294_967_295) : null,
      parallelSubagentsScope: limits['parallel_subagents_scope'] === 'project' ? 'project' : null,
      codexCliBatchLimit: typeof limits['codex_cli_batch_limit'] === 'number' &&
        Number.isSafeInteger(limits['codex_cli_batch_limit']) && limits['codex_cli_batch_limit'] > 0
        ? count(limits['codex_cli_batch_limit'], 4_294_967_295) : null,
      codexCliBatchLimitReason: limits['codex_cli_batch_limit_reason'] === 'adapter' ? 'adapter' : null
    },
    budget: {
      provider: text(budget['provider'], 64),
      historyAvailable: budget['history_available'] === true,
      observedWindows: {
        minute: typeof budget['requests_last_minute'] === 'number' && Number.isSafeInteger(budget['requests_last_minute']) && budget['requests_last_minute'] >= 0,
        fourHours: typeof budget['requests_last_4_hours'] === 'number' && Number.isSafeInteger(budget['requests_last_4_hours']) && budget['requests_last_4_hours'] >= 0,
        day: typeof budget['requests_last_day'] === 'number' && Number.isSafeInteger(budget['requests_last_day']) && budget['requests_last_day'] >= 0
      },
      model: text(budget['model'], 128),
      requestsLastHour: count(budget['requests_last_hour'], 1_000_000),
      requestsLast4Hours: count(budget['requests_last_4_hours'], 1_000_000),
      requestsLastMinute: count(budget['requests_last_minute'], 1_000_000),
      requestsLastDay: count(budget['requests_last_day'], 1_000_000),
      // A zero cap is Core's "no configured limit", and it must stay zero here.
      limits: {
        rpm: rawLimits['rpm'] !== undefined ? count(rawLimits['rpm'], 1_000_000) : count(budget['minute_cap'], 1_000_000),
        rph: rawLimits['rph'] !== undefined ? count(rawLimits['rph'], 1_000_000) : count(budget['hour_cap'], 1_000_000),
        rp4h: rawLimits['rp4h'] !== undefined ? count(rawLimits['rp4h'], 1_000_000) : count(budget['four_hour_cap'], 1_000_000),
        rpd: rawLimits['rpd'] !== undefined ? count(rawLimits['rpd'], 1_000_000) : count(budget['day_cap'], 1_000_000)
      },
      minuteExhausted: budget['minute_exhausted'] === true,
      exhausted: budget['history_available'] === true && (budget['minute_exhausted'] === true || budget['hour_exhausted'] === true || budget['four_hour_exhausted'] === true || budget['day_exhausted'] === true),
      dailyCostAvailable: budget['daily_cost_available'] === true,
      dailyCostNanoUsd: typeof budget['daily_cost_nano_usd'] === 'number' && Number.isSafeInteger(budget['daily_cost_nano_usd']) && budget['daily_cost_nano_usd'] >= 0
        ? budget['daily_cost_nano_usd']
        : null,
      dailyTokenQuota: typeof budget['daily_token_quota'] === 'number' && Number.isSafeInteger(budget['daily_token_quota']) && budget['daily_token_quota'] >= 0
        ? budget['daily_token_quota']
        : null,
      dailyTokensRemaining: typeof budget['daily_tokens_remaining'] === 'number' && Number.isSafeInteger(budget['daily_tokens_remaining']) && budget['daily_tokens_remaining'] >= 0
        ? budget['daily_tokens_remaining']
        : null,
      quotaResetUtcMidnight: budget['quota_reset_utc_midnight'] === true,
      fallbackProvider: typeof budget['fallback_provider'] === 'string' && budget['fallback_provider'].length > 0
        ? text(budget['fallback_provider'], 64)
        : null,
      fallbackModel: typeof budget['fallback_model'] === 'string' && budget['fallback_model'].trim().length > 0
        ? text(budget['fallback_model'], 128)
        : null,
      fallbackTokensRemaining: typeof budget['fallback_tokens_remaining'] === 'number' && Number.isSafeInteger(budget['fallback_tokens_remaining']) && budget['fallback_tokens_remaining'] >= 0
        ? budget['fallback_tokens_remaining']
        : null,
      fallbackTokensUsed: typeof budget['fallback_tokens_used'] === 'number' && Number.isSafeInteger(budget['fallback_tokens_used']) && budget['fallback_tokens_used'] >= 0
        ? budget['fallback_tokens_used']
        : 0,
      fallbackDailyTokenQuota: typeof budget['fallback_daily_token_quota'] === 'number' && Number.isSafeInteger(budget['fallback_daily_token_quota']) && budget['fallback_daily_token_quota'] >= 0
        ? budget['fallback_daily_token_quota']
        : null,
      fallbackQuotaResetUtcMidnight: budget['fallback_quota_reset_utc_midnight'] === true
    },
    dailyBudgetUsd: typeof root['daily_budget_usd'] === 'number' && Number.isFinite(root['daily_budget_usd']) && root['daily_budget_usd'] >= 0
      ? Math.min(root['daily_budget_usd'], 10_000)
      : 0,
     watchedRepositories: Array.isArray(root['watched_repositories'])
       ? root['watched_repositories'].flatMap((raw) => {
           if (typeof raw === 'string') {
             return raw.trim().length > 0 ? [{ path: raw.slice(0, 4_096), status: 'idle' as const, lastScannedAtMs: null, currentTask: null }] : []
           }
           if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) return []
           const item = raw as Record<string, unknown>
           const path = typeof item['path'] === 'string' ? item['path'].trim().slice(0, 4_096) : ''
           if (!path) return []
           const status: HiveStateView['watchedRepositories'][number]['status'] = item['status'] === 'scanning' || item['status'] === 'working' || item['status'] === 'error' ? item['status'] : 'idle'
           return [{
             path,
             status,
             lastScannedAtMs: typeof item['last_scanned_at_ms'] === 'number' && Number.isSafeInteger(item['last_scanned_at_ms']) ? item['last_scanned_at_ms'] : null,
             currentTask: typeof item['current_task'] === 'string' && item['current_task'].trim().length > 0 ? item['current_task'].slice(0, 180) : null
           }]
         })
        : [],
    projectPermissions: Object.fromEntries(Object.entries(record(root['project_permissions']))
      .filter(([, value]) => value !== null && typeof value === 'object' && !Array.isArray(value))
      .slice(0, 256)
      .map(([path, value]) => {
        const permissions = value as Record<string, unknown>
        return [path.slice(0, 4_096), {
          read: permissions['read'] !== false,
          edit: permissions['edit'] === true,
          run_commands: permissions['run_commands'] === true,
          commit: permissions['commit'] === true,
          push: permissions['push'] === true,
          git_push_policy: parseHiveGitPushPolicy(permissions['git_push_policy']),
          allow_self_tools: permissions['allow_self_tools'] === true,
          allow_autonomous_pulse: permissions['allow_autonomous_pulse'] === true
        } satisfies HiveProjectPermissionsView]
      })),
    projects: Array.isArray(root['projects'])
      ? root['projects'].flatMap((raw): HiveProjectSummaryView[] => {
          if (raw === null || typeof raw !== 'object' || Array.isArray(raw)) return []
          const item = raw as Record<string, unknown>
          const projectId = typeof item['project_id'] === 'string' ? item['project_id'].trim() : ''
          const path = typeof item['path'] === 'string' ? item['path'].trim().slice(0, 4_096) : ''
          if (!projectId || !path) return []
          const name = typeof item['name'] === 'string' && item['name'].trim().length > 0 ? item['name'].trim() : path
          const perms = record(item['permissions'])
          const queen = record(item['queen'])
          return [{
            projectId,
            path,
            name,
            permissions: {
              read: perms['read'] !== false,
              edit: perms['edit'] === true,
              run_commands: perms['run_commands'] === true,
              commit: perms['commit'] === true,
              push: perms['push'] === true,
              git_push_policy: parseHiveGitPushPolicy(perms['git_push_policy']),
              allow_self_tools: perms['allow_self_tools'] === true,
              allow_autonomous_pulse: typeof perms['allow_autonomous_pulse'] === 'boolean'
                ? perms['allow_autonomous_pulse'] : null
            },
            queenStatus: typeof queen['status'] === 'string' ? queen['status'] : 'idle',
            activeAgentsCount: typeof item['active_agents_count'] === 'number' &&
              Number.isSafeInteger(item['active_agents_count']) && item['active_agents_count'] >= 0
              ? count(item['active_agents_count'], 65_535) : null,
            ...(item['max_parallel_subagents'] === null ? { maxParallelSubagents: null }
              : typeof item['max_parallel_subagents'] === 'number' && Number.isSafeInteger(item['max_parallel_subagents']) &&
                item['max_parallel_subagents'] >= 0 && item['max_parallel_subagents'] <= 256
                ? { maxParallelSubagents: item['max_parallel_subagents'] } : {}),
            directBatchCeiling: typeof item['direct_batch_ceiling'] === 'number' && Number.isSafeInteger(item['direct_batch_ceiling']) &&
              item['direct_batch_ceiling'] >= 0 ? count(item['direct_batch_ceiling'], 4_294_967_295) : null,
            attentionCount: typeof item['attention_count'] === 'number' ? item['attention_count'] : 0,
            dailyCostNanoUsd: typeof item['daily_cost_nano_usd'] === 'number' ? item['daily_cost_nano_usd'] : null,
            requestsToday: typeof item['requests_today'] === 'number' ? item['requests_today'] : 0,
            surveyStale: item['survey_stale'] === true,
            surveyPhase: item['survey_phase'] === 'not_studied' || item['survey_phase'] === 'studying' ||
              item['survey_phase'] === 'completed' || item['survey_phase'] === 'partial' || item['survey_phase'] === 'stale'
              ? item['survey_phase'] : null,
            lastSurveyAtMs: typeof item['last_scanned_at_ms'] === 'number' &&
              Number.isSafeInteger(item['last_scanned_at_ms']) && item['last_scanned_at_ms'] > 0 &&
              item['last_scanned_at_ms'] < 8_640_000_000_000_000 ? item['last_scanned_at_ms'] : null,
            paused: typeof item['paused'] === 'boolean' ? item['paused'] : null
          }]
        })
      : [],
    hiveExecutionBackend: backend === 'codex_cli' ? 'codex_cli' : 'model_gateway',
    hiveCodexModel: text(root['hive_codex_model'], 128).trim() || null,
    hiveCodexReasoningEffort: text(root['hive_codex_reasoning_effort'], 24).trim() || null,
    hiveCodexStatus,
    hiveProviderProfile: typeof root['hive_provider_profile'] === 'string' && root['hive_provider_profile'].trim().length > 0
      ? root['hive_provider_profile'].slice(0, 128)
      : null,
    hiveModel: typeof root['hive_model'] === 'string' && root['hive_model'].trim().length > 0
      ? root['hive_model'].slice(0, 128)
      : null,
    hiveFallbackProviderProfile: typeof root['hive_fallback_provider_profile'] === 'string' && root['hive_fallback_provider_profile'].trim().length > 0
      ? root['hive_fallback_provider_profile'].slice(0, 128)
      : null,
    hiveFallbackModel: typeof root['hive_fallback_model'] === 'string' && root['hive_fallback_model'].trim().length > 0
      ? root['hive_fallback_model'].slice(0, 128)
      : null,
    hiveRequestIntervalMs: count(root['hive_request_interval_ms'], 3_600_000),
    hiveProviderLimits: {
      rpm: count(record(root['hive_provider_limits'])['rpm'], 4_294_967_295),
      rph: count(record(root['hive_provider_limits'])['rph'], 4_294_967_295),
      rp4h: count(record(root['hive_provider_limits'])['rp4h'], 4_294_967_295),
      rpd: count(record(root['hive_provider_limits'])['rpd'], 4_294_967_295)
    },
    hiveFallbackProviderLimits: {
      rpm: count(record(root['hive_fallback_provider_limits'])['rpm'], 4_294_967_295),
      rph: count(record(root['hive_fallback_provider_limits'])['rph'], 4_294_967_295),
      rp4h: count(record(root['hive_fallback_provider_limits'])['rp4h'], 4_294_967_295),
      rpd: count(record(root['hive_fallback_provider_limits'])['rpd'], 4_294_967_295)
    },
    hiveDailyTokenQuota: count(root['hive_daily_token_quota'], 1_000_000_000_000),
    hiveFallbackDailyTokenQuota: count(root['hive_fallback_daily_token_quota'], 1_000_000_000_000),
    hiveTokenQuotaConfigured: root['hive_token_quota_configured'] === true,
    hiveFallbackTokenQuotaConfigured: root['hive_fallback_token_quota_configured'] === true,
    hiveQuotaResetUtcMidnight: root['hive_quota_reset_utc_midnight'] === true,
    hiveFallbackQuotaResetUtcMidnight: root['hive_fallback_quota_reset_utc_midnight'] === true,
    hiveResetSchedule: {
      enabled: record(root['hive_reset_schedule'])['enabled'] === true || root['hive_quota_reset_utc_midnight'] === true,
      time_minutes: count(record(root['hive_reset_schedule'])['time_minutes'], 1_439),
      utc_offset_hours: typeof record(root['hive_reset_schedule'])['utc_offset_hours'] === 'number'
        && Number.isInteger(record(root['hive_reset_schedule'])['utc_offset_hours'])
        ? Math.max(-12, Math.min(14, record(root['hive_reset_schedule'])['utc_offset_hours'] as number))
        : 0
    },
    hiveFallbackResetSchedule: {
      enabled: record(root['hive_fallback_reset_schedule'])['enabled'] === true || root['hive_fallback_quota_reset_utc_midnight'] === true,
      time_minutes: count(record(root['hive_fallback_reset_schedule'])['time_minutes'], 1_439),
      utc_offset_hours: typeof record(root['hive_fallback_reset_schedule'])['utc_offset_hours'] === 'number'
        && Number.isInteger(record(root['hive_fallback_reset_schedule'])['utc_offset_hours'])
        ? Math.max(-12, Math.min(14, record(root['hive_fallback_reset_schedule'])['utc_offset_hours'] as number))
        : 0
    },
    hiveProviderConfigs: parseHiveProviderConfigsMap(root['hive_provider_configs']),
    hiveFallbackProviderConfigs: parseHiveProviderConfigsMap(root['hive_fallback_provider_configs']),
    hiveLimitSettingsByModel: root['hive_limit_settings_by_model'] === true,
    proactiveEvolutionEnabled: root['proactive_evolution_enabled'] === true,
    autonomousAdmissionPaused: typeof root['autonomous_admission_paused'] === 'boolean'
      ? root['autonomous_admission_paused'] : null,
    hiveReasoningEffort:
      root['hive_reasoning_effort'] === 'off' ||
      root['hive_reasoning_effort'] === 'low' ||
      root['hive_reasoning_effort'] === 'medium' ||
      root['hive_reasoning_effort'] === 'high' || root['hive_reasoning_effort'] === 'xhigh' || root['hive_reasoning_effort'] === 'max'
        ? root['hive_reasoning_effort']
        : 'auto',
    hiveMaxContextTokens:
      typeof root['hive_max_context_tokens'] === 'number' && Number.isInteger(root['hive_max_context_tokens']) && root['hive_max_context_tokens'] > 0
        ? root['hive_max_context_tokens']
        : null,
    hiveContextCompressionTokens:
      typeof root['hive_context_compression_tokens'] === 'number' && Number.isInteger(root['hive_context_compression_tokens']) && root['hive_context_compression_tokens'] > 0
        ? root['hive_context_compression_tokens']
        : null,
    observationStatus: text(root['observation_status'] ?? root['pulse_status'], 32),
    nextWakeAtMs: typeof root['next_wake_at_ms'] === 'number' && Number.isSafeInteger(root['next_wake_at_ms'])
      ? root['next_wake_at_ms']
      : null
  }
}

function parseHiveObservationState(event: { readonly payload: string } | undefined): HiveObservationStateView | null {
  if (!event) return null
  try {
    const parsed = JSON.parse(event.payload) as Record<string, unknown>
    if (parsed['schema_version'] !== 1 || parsed['owner'] !== 'hive_observation') return null
    const status = parsed['status']
    if (typeof status !== 'string' || status.length > 32) return null
    const nextWakeAtMs = parsed['next_wake_at_ms']
    return {
      status: status.slice(0, 32),
      reason: typeof parsed['reason'] === 'string' && parsed['reason'].length <= 64
        ? parsed['reason']
        : '',
      enabled: parsed['enabled'] === true,
      nextWakeAtMs: typeof nextWakeAtMs === 'number' && Number.isSafeInteger(nextWakeAtMs)
        ? nextWakeAtMs
        : null
    }
  } catch {
    return null
  }
}

/** Project-scoped workspace preflight failures, never raw Git stderr. */
function hiveGitSyncFailureLabel(reason: string): string | null {
  switch (reason) {
    case 'hive_git_sync_state_unknown': return 'Git: не удалось проверить checkout'
    case 'hive_git_sync_head_unavailable': return 'Git: нет подтверждённого коммита HEAD'
    case 'hive_git_sync_operation_in_progress': return 'Git: завершите текущую операцию с историей'
    case 'hive_git_sync_upstream_unavailable': return 'Git: проверьте отслеживаемую ветку'
    case 'hive_git_sync_fetch_failed': return 'Git: не удалось обновить удалённую ветку'
    case 'hive_git_sync_upstream_changed': return 'Git: состояние удалённой ветки изменилось'
    case 'hive_git_sync_checkout_changed': return 'Git: checkout изменился, повторим проверку'
    case 'hive_git_sync_relation_unknown': return 'Git: не удалось сравнить версии'
    case 'hive_git_sync_diverged': return 'Git: локальная и удалённая ветки разошлись'
    case 'hive_git_sync_dirty_behind': return 'Git: локальные правки мешают обновлению'
    case 'hive_git_sync_fast_forward_failed': return 'Git: не удалось безопасно обновить checkout'
    default: return null
  }
}

/** Display only known reason codes; never print an arbitrary provider response. */
function hiveLimitWaitLabel(reason: string): string | null {
  switch (reason) {
    case 'configured_rpm_window': return 'Улей ждёт: минутный лимит настроек'
    case 'configured_rph_window': return 'Улей ждёт: часовой лимит настроек'
    case 'configured_rp4h_window': return 'Улей ждёт: лимит за 4 часа'
    case 'configured_rpd_window': return 'Улей ждёт: суточный лимит настроек'
    case 'configured_request_windows': return 'Улей ждёт: лимиты настроек'
    case 'configured_token_quota_exhausted':
    case 'routmy_quota_exhausted': return 'Улей ждёт: настроенный лимит токенов'
    case 'provider_rate_limited': return 'Улей ждёт: сигнал ограничения провайдера'
    case 'provider_quota_reset_known': return 'Улей ждёт: исчерпана квота модели'
    case 'provider_quota_reset_unknown': return 'Улей ждёт: квота исчерпана, время восстановления неизвестно'
    case 'provider_account_quota_exhausted':
    case 'literouter_all_models_exhausted': return 'Улей ждёт: лимит аккаунта провайдера'
    case 'daily_budget_exhausted': return 'Улей ждёт: дневной бюджет'
    case 'multiple_limit_windows': return 'Улей ждёт: несколько ограничений'
    default: return null
  }
}

function normalizeRepositoryPath(raw: string): string {
  return raw.trim().replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase()
}

function sameRepositoryPath(left: string, right: string): boolean {
  const a = normalizeRepositoryPath(left)
  const b = normalizeRepositoryPath(right)
  return a.length > 0 && a === b
}

type HiveRequestLimitsDraft = {
  readonly rpm: number
  readonly rph: number | null
  readonly rp4h: number | null
  readonly rpd: number | null
}

function hiveLimitsDraftFromStored(limits: ProviderLimits): HiveRequestLimitsDraft {
  return {
    rpm: limits.rpm,
    // Values matching the conventional RPM-derived windows are treated as
    // automatic, including settings written by older versions of the UI.
    // The empty state (`rpm == 0`, zero windows) is automatic as well, so an
    // untouched editor keeps deriving both windows from a freshly typed RPM
    // instead of pinning them to an explicit zero.
    rph: limits.rph === limits.rpm * 60 ? null : limits.rph,
    rp4h: (limits.rp4h ?? 0) === limits.rpm * 240 ? null : (limits.rp4h ?? null),
    rpd: limits.rpd === limits.rpm * 1440 ? null : limits.rpd
  }
}

function modelSettingsFor(
  config: HiveProviderRouteSettingsView | null,
  model: string
): HiveProviderModelSettingsView | undefined {
  const entries = Object.entries(config?.modelSettings ?? {})
  const normalizedModel = model.trim().toLocaleLowerCase()
  return entries.find(([key]) => key.trim().toLocaleLowerCase() === normalizedModel)?.[1]
}

type HiveResetScheduleDraft = {
  readonly enabled: boolean
  readonly resetTime: string
  readonly utcOffsetHours: number
}

function hiveResetDraftFromStored(schedule: LimitResetSchedule): HiveResetScheduleDraft {
  return {
    enabled: schedule.enabled,
    resetTime: formatResetTime(schedule.time_minutes),
    utcOffsetHours: schedule.utc_offset_hours
  }
}

function HiveRequestLimitsEditor({
  title,
  prefix,
  modelLabel,
  limits,
  quota,
  tokenMultiplier,
  cacheTokenMultiplier,
  resetSchedule,
  disabled,
  onLimitsChange,
  onQuotaChange,
  onTokenMultiplierChange,
  onCacheTokenMultiplierChange,
  onResetScheduleChange
}: {
  readonly title: string
  readonly prefix: 'hive-primary' | 'hive-fallback'
  readonly modelLabel: string
  readonly limits: HiveRequestLimitsDraft
  readonly quota: string
  readonly tokenMultiplier: string
  readonly cacheTokenMultiplier: string
  readonly resetSchedule: HiveResetScheduleDraft
  readonly disabled: boolean
  readonly onLimitsChange: (limits: HiveRequestLimitsDraft) => void
  readonly onQuotaChange: (quota: string) => void
  readonly onTokenMultiplierChange: (value: string) => void
  readonly onCacheTokenMultiplierChange: (value: string) => void
  readonly onResetScheduleChange: (schedule: HiveResetScheduleDraft) => void
}): React.JSX.Element {
  return (
    <fieldset className="provider-form__tier hive-limit-route" aria-label={translate(title)}>
      <legend>{translate(title)}</legend>
      <span className="hive-limit-route__model" title={modelLabel}>{modelLabel}</span>
      <div className="provider-form__grid hive-limit-route__rates">
        {(['rpm', 'rph', 'rp4h', 'rpd'] as const).map((key) => (
          <label key={key} htmlFor={`${prefix}-${key}`}>
            {key.toUpperCase()}
            <input
              id={`${prefix}-${key}`}
              aria-label={`${translate(title)} ${key.toUpperCase()}`}
              type="number"
              min={0}
              max={4_294_967_295}
              step={1}
              value={limits[key] ?? ''}
              disabled={disabled}
              placeholder={key === 'rpm' ? undefined : 'авто'}
              onChange={(event) => {
                const raw = event.target.value
                onLimitsChange({ ...limits, [key]: raw === '' ? (key === 'rpm' ? 0 : null) : Number(raw) })
              }}
            />
          </label>
        ))}
      </div>
      <label className="hive-limit-route__quota" htmlFor={`${prefix}-daily-token-quota`}>
        {translate('Дневная квота токенов (0 — без лимита)')}
        <input
          id={`${prefix}-daily-token-quota`}
          type="number"
          min={0}
          max={1_000_000_000_000}
          step={1}
          value={quota}
          disabled={disabled}
          onChange={(event) => onQuotaChange(event.target.value)}
        />
      </label>
      <div className="provider-form__grid hive-limit-route__weights">
        <label htmlFor={`${prefix}-token-multiplier`}>
          {translate('Множитель токенов')}
          <input
            id={`${prefix}-token-multiplier`}
            aria-label={`${translate('Множитель токенов')} (${modelLabel})`}
            type="number"
            min={0}
            max={100}
            step="any"
            placeholder="1"
            value={tokenMultiplier}
            disabled={disabled}
            onChange={(event) => onTokenMultiplierChange(event.target.value)}
          />
        </label>
        <label htmlFor={`${prefix}-cache-multiplier`}>
          {translate('Учёт кэша (0–1)')}
          <input
            id={`${prefix}-cache-multiplier`}
            type="number"
            min={0}
            max={10}
            step="any"
            placeholder="1"
            value={cacheTokenMultiplier}
            disabled={disabled}
            onChange={(event) => onCacheTokenMultiplierChange(event.target.value)}
          />
        </label>
      </div>
      <div className="hive-limit-route__reset">
        <LimitResetScheduleFields
          idPrefix={prefix}
          enabled={resetSchedule.enabled}
          resetTime={resetSchedule.resetTime}
          utcOffsetHours={resetSchedule.utcOffsetHours}
          disabled={disabled}
          onEnabledChange={(enabled) => onResetScheduleChange({ ...resetSchedule, enabled })}
          onResetTimeChange={(resetTime) => onResetScheduleChange({ ...resetSchedule, resetTime })}
          onUtcOffsetChange={(utcOffsetHours) => onResetScheduleChange({ ...resetSchedule, utcOffsetHours })}
        />
      </div>
    </fieldset>
  )
}

// `events` holds the newest event first (App.tsx prepends on receipt), so
// the latest match is the FIRST one found here — not the last.
function latest(events: readonly CoreEvent[], eventType: string): CoreEvent | undefined {
  return events.find((event) => event.eventType === eventType)
}

const FINISHED_AGENT_ACTIONS = new Set([
  'completed', 'failed', 'rejected', 'aborted', 'timed out', 'cancelled'
])

const HIVE_AGENT_ACTION_LABELS: Record<string, string> = {
  thinking: 'Обдумывает задачу',
  reasoning: 'Обдумывает задачу',
  'waiting for approval': 'Ожидает разрешения',
  retry: 'Повторяет попытку',
  task: 'Получает задачу',
  report: 'Передаёт отчёт',
  read: 'Читает файл',
  write: 'Записывает файл',
  queued: 'В очереди',
  executing: 'Работает',
  running: 'Работает',
  'validating report': 'Проверяет отчёт',
  'waiting for parent': 'Ожидает подтверждения',
  'revising plan': 'Уточняет план',
  completed: 'Задача завершена',
  rejected: 'Отклонено',
  failed: 'Ошибка',
  aborted: 'Задача остановлена',
  'timed out': 'Время ожидания истекло',
  cancelled: 'Отменено',
  reading: 'Читает файлы'
}

function dispatchLabel(dispatch: import('@shared/hive-city-map').HoneycombPulseDispatch): string {
  switch (dispatch.pulseKind) {
    case 'task': return translate('Поручение от Королевы')
    case 'report': return translate('Отчёт Королеве')
    case 'analysis': return translate('Анализ для Королевы')
    case 'decision': return translate('Решение для Королевы')
    case 'file_access':
      if (dispatch.accessKind === 'exec') return translate('Запуск команды')
      if (dispatch.accessKind === 'read') return translate('Чтение файла')
      if (dispatch.accessKind === 'write') return translate('Запись файла')
      return translate('Работа с файлом')
  }
}

type HiveOverviewAgentState = 'running' | 'waiting' | 'queued' | 'failed'

function overviewAgentState(agent: HiveStateView['activeAgents'][number]): HiveOverviewAgentState | null {
  // Native lifecycle is authoritative; legacy actions are counted only when known.
  const state = agent.session?.status ?? agent.currentAction.trim().toLowerCase()
  if (['running', 'executing', 'reading', 'read', 'write', 'thinking', 'reasoning', 'retry', 'task', 'report', 'validating report', 'revising plan'].includes(state)) return 'running'
  if (['starting', 'waiting', 'waiting for approval', 'waiting for parent'].includes(state)) return 'waiting'
  if (state === 'queued') return 'queued'
  if (state === 'failed' || state === 'timed out') return 'failed'
  return null
}

/** A bounded list must never be treated as a complete project census. */
function overviewAgentBreakdown(count: number | null, agents: HiveStateView['activeAgents']): Readonly<Record<HiveOverviewAgentState, number>> | null {
  if (count === null || agents.length !== count || agents.some((agent) => !agent.id) || new Set(agents.map((agent) => agent.id)).size !== count) return null
  const result = { running: 0, waiting: 0, queued: 0, failed: 0 }
  for (const agent of agents) {
    const state = overviewAgentState(agent)
    if (state === null) return null
    result[state] += 1
  }
  return result
}

function hiveAgentActionLabel(action: string): string {
  const normalized = action.trim().toLowerCase()
  return translate(HIVE_AGENT_ACTION_LABELS[normalized] ?? TOOL_ACTION_LABELS[normalized] ?? action)
}

const HIVE_REFRESH_INTERVAL_MS = 2000
const HIVE_PREFERENCE_KEY = 'evohime.hive.dashboard.v1'
const QUEEN_TYPING_WATCHDOG_MS = 60_000

const MAX_CLEARED_UI_IDS = 200

interface HivePreference {
  readonly clearedLogIds?: readonly string[]
  readonly logsClearedAtMs?: number
  readonly clearedChatMessageIds?: readonly string[]
}

function normalizeClearedIds(value: unknown): readonly string[] | undefined {
  if (!Array.isArray(value)) return undefined
  const ids = value.filter((item): item is string => typeof item === 'string' && item.length > 0)
  return ids.length > 0 ? ids.slice(-MAX_CLEARED_UI_IDS) : undefined
}

/** Единственный владелец этого состояния — оболочка: это режим отображения. */
function loadHivePreference(): HivePreference {
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(HIVE_PREFERENCE_KEY) ?? 'null')
    if (stored === null || typeof stored !== 'object' || Array.isArray(stored)) {
      return {}
    }
    const record = stored as Record<string, unknown>
    const clearedLogIds = normalizeClearedIds(record['clearedLogIds'])
    const clearedChatMessageIds = normalizeClearedIds(record['clearedChatMessageIds'])
    return {
      ...(clearedLogIds ? { clearedLogIds } : {}),
      ...(typeof record.logsClearedAtMs === 'number' && Number.isSafeInteger(record.logsClearedAtMs) && record.logsClearedAtMs > 0 ? { logsClearedAtMs: record.logsClearedAtMs } : {}),
      ...(clearedChatMessageIds ? { clearedChatMessageIds } : {})
    }
  } catch {
    return {}
  }
}

function saveHivePreference(preference: HivePreference): void {
  try {
    window.localStorage.setItem(HIVE_PREFERENCE_KEY, JSON.stringify(preference))
  } catch {
    // Storage may be unavailable; the in-memory mode stays active.
  }
}

function formatMoney(nanoUsd: number): string {
  const usd = nanoUsd / 1_000_000_000
  if (!Number.isFinite(usd) || usd <= 0) return '$0.00'
  if (usd < 0.01) return `$${usd.toFixed(9).replace(/0+$/, '').replace(/\.$/, '')}`
  return `$${usd.toFixed(2)}`
}

function formatClock(atMs: number): string {
  const at = new Date(atMs)
  if (!Number.isFinite(at.getTime())) return '—'
  return at.toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' })
}

const QUEEN_REASON_LABELS: Record<string, string> = {
  provider_minute_cap_reached: 'лимит запросов за минуту достигнут',
  provider_hour_cap_reached: 'лимит запросов за час достигнут',
  provider_4h_cap_reached: 'лимит запросов за 4 часа достигнут',
  provider_day_cap_reached: 'лимит запросов за сутки достигнут',
  provider_request_cap_reached: 'лимит запросов провайдера достигнут'
}

type HiveLogLevel = 'success' | 'warning' | 'info'

interface HiveLogEntry {
  readonly id: string
  readonly at: string
  readonly level: HiveLogLevel
  readonly text: string
  readonly reason: string
  readonly taskId: string
  readonly eventType: string
  readonly timestampMs: number | undefined
  readonly sequenceId?: number
  readonly sessionEpoch?: number
  readonly diagnostics?: string
  readonly origin?: 'conversation' | 'core'
  readonly timestampSource?: 'recorded' | 'observed' | 'unknown'
}

function localizedHiveLogDescription(entry: HiveLogEntry): string {
  const label = translate(entry.text)
  return entry.reason ? `${label}: ${translate(entry.reason)}` : label
}

const HIVE_LOG_ICONS: Record<HiveLogLevel, UiIconName> = {
  success: 'check-circle',
  warning: 'alert-triangle',
  info: 'circle'
}

function hiveActivityEventIcon(eventType: string, level: HiveLogLevel): UiIconName {
  switch (eventType) {
    case 'approval.required': return 'lock'
    case 'task.started': return 'workflow'
    case 'task.completed': return level === 'warning' ? 'alert-triangle' : 'check-circle'
    case 'task.failed': return 'alert-triangle'
    case 'task.stopped': return 'stop'
    case 'tool.started': return 'terminal'
    case 'tool.output': return 'activity'
    default: return HIVE_LOG_ICONS[level]
  }
}

function hiveAgentMonogram(actor: string): string {
  const initials = actor.trim().split(/\s+/).filter((part) => /[\p{L}\p{N}]/u.test(part)).filter((part) => !/^\d+$/.test(part)).slice(0, 2)
    .map((part) => Array.from(part)[0] ?? '')
    .join('')
  return initials.toLocaleUpperCase('ru-RU') || 'Е'
}

function hiveAgentColorIndex(actor: string): number {
  let hash = 0
  for (const character of actor.toLocaleLowerCase('ru-RU')) {
    hash = (hash * 31 + character.charCodeAt(0)) | 0
  }
  return Math.abs(hash % 6)
}

/** Понятные подписи для частых событий; незнакомый тип показывается как есть. */
const HIVE_LOG_LABELS: Record<string, string> = {
  'task.started': 'Задача запущена',
  'task.completed': 'Задача завершена',
  'task.failed': 'Задача остановлена с ошибкой',
  'task.stopped': 'Задача остановлена',
  'hive.task.watchdog': 'Долго нет новых событий выполнения',
  'approval.required': 'Требуется подтверждение действия',
  'tool.started': 'Инструмент запущен',
  'tool.output': 'Инструмент вернул вывод',
  'child.workflow': 'Шаг дочерней задачи',
  'runtime.schedule_completed': 'Autonomous Cycle: расписание выполнено',
  'runtime.schedule_failed': 'Autonomous Cycle: ошибка расписания',
  'runtime.schedule_dead_letter': 'Autonomous Cycle: задание в dead-letter'
}

function hiveToolFailure(body: Record<string, unknown>): string | undefined {
  const output = typeof body['output'] === 'string' ? body['output'] : ''
  const code = body['error_code']
  if (typeof code === 'string' && SAFE_HIVE_FAILURE_CODE_PATTERN.test(code)
    && !/secret|password|bearer|token|sk-|api[_-]?key/i.test(code)) return code
  if (body['ok'] !== false && !/^(resource not found|tool execution failed|permission denied)/i.test(output)) return undefined
  if (/unknown Hive role/i.test(output)) return 'hive_role_not_registered'
  if (/permission denied/i.test(output)) return 'permission_denied'
  if (/resource not found/i.test(output)) return 'resource_not_found'
  if (/hive_delegate_agent/i.test(output)) return 'hive_delegation_failed'
  return 'tool_execution_failed'
}

function isWaitingForCi(body: Record<string, unknown>): boolean {
  return (body['terminal_status'] ?? body['status']) === 'waiting_for_ci'
}

function isIncompleteHiveCompletion(body: Record<string, unknown>): boolean {
  const status = body['terminal_status'] ?? body['status']
  return typeof status === 'string' && status !== 'completed' && status !== 'success' && status !== 'waiting_for_ci' && status.length > 0
}

export function hiveLogLevel(event: CoreEvent): HiveLogLevel {
  const eventType = event.eventType
  if (eventType === 'task.completed' && isWaitingForCi(eventBody(event))) return 'info'
  if (eventType === 'task.completed' && isIncompleteHiveCompletion(eventBody(event))) return 'warning'
  if (eventType === 'tool.output' && hiveToolFailure(eventBody(event))) return 'warning'
  if (eventType === 'approval.required') return 'warning'
  if (/(failed|denied|dead_letter|error|cancelled|timed_out|stopped)/.test(eventType)) return 'warning'
  if (/(completed|succeeded|accepted|resolved)/.test(eventType)) return 'success'
  return 'info'
}

function coreEventKey(event: CoreEvent): string {
  return `${event.coreInstanceId ?? 'legacy'}:${event.sessionEpoch ?? 0}:${event.sequenceId}:${event.taskId}:${event.eventType}`
}

const MAX_HIVE_LOGS_CLIPBOARD_CHARS = 60_000
const MAX_HIVE_LOG_PAYLOAD_CHARS = 1000
const HIVE_LOGS_CLIPBOARD_LIMIT = 100
const HIVE_LOGS_EXPORT_LIMIT = 500
const SAFE_HIVE_FAILURE_CODE_PATTERN = /^[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,63}$/

/** Служебные события: в компактном списке логов скрыты, чтобы не заглушать действия Евы. */
const HIVE_LOG_NOISE_EVENTS: ReadonlySet<string> = new Set([
  'task.checkpoint.saved',
  'routing.terminal',
  'tool.telemetry'
])

const QUEEN_ACTIVITY_EVENTS: ReadonlySet<string> = new Set([
  'task.started', 'task.completed', 'task.failed', 'task.stopped',
  'approval.required'
])

const TOOL_ACTION_LABELS: Record<string, string> = {
  hive_delegate_agent: 'поручает задачу агенту',
  hive_register_role: 'создаёт роль агента',
  read: 'читает файл',
  eva_workspace_read_file: 'читает файл',
  edit: 'правит файл',
  write: 'пишет файл',
  grep: 'ищет по файлам',
  eva_workspace_write_file: 'пишет файл',
  eva_workspace_run_command: 'запускает команду',
  eva_workspace_git: 'работает с git',
  eva_workspace_git_status: 'проверяет состояние проекта',
  eva_workspace_git_diff: 'смотрит изменения в проекте',
  eva_workspace_git_commit: 'фиксирует изменения в проекте',
  eva_workspace_git_push: 'отправляет изменения проекта',
  glob: 'ищет файлы по маске',
  list_dir: 'смотрит содержимое папки',
  browser_open_page: 'открывает страницу',
  run_analysis: 'запускает анализ',
  run_script: 'запускает скрипт',
  goal_create: 'создаёт цель',
  goal_verify: 'проверяет цель',
  workflow_start: 'запускает workflow',
  workflow_get_status: 'проверяет workflow',
  workflow_cancel: 'отменяет workflow',
  workflow_get_catalog: 'смотрит каталог workflow'
}

// Only user-facing actions with known argument shapes belong in the activity feed.
const HIVE_ACTIVITY_TOOLS: ReadonlySet<string> = new Set([
  'hive_delegate_agent', 'read', 'eva_workspace_read_file', 'edit', 'write', 'grep',
  'eva_workspace_write_file', 'glob', 'list_dir', 'browser_open_page',
  'run_analysis', 'goal_create', 'goal_verify'
])

const QUEEN_ORCHESTRATION_TOOLS: ReadonlySet<string> = new Set([
  'hive_delegate_agent',
  'hive_register_role',
  'goal_create',
  'goal_verify'
])

/** Разбирает payload события; Core оборачивает тело в единственный ключ-вариант (`ToolStarted` и т. п.). */
function eventBody(event: CoreEvent): Record<string, unknown> {
  if (typeof event.payload !== 'string' || event.payload.trim().length === 0) return {}
  try {
    const parsed: unknown = JSON.parse(event.payload)
    if (parsed === null || typeof parsed !== 'object' || Array.isArray(parsed)) return {}
    const root = parsed as Record<string, unknown>
    const keys = Object.keys(root)
    const only = keys.length === 1 ? root[keys[0] as string] : undefined
    return only !== null && typeof only === 'object' && !Array.isArray(only)
      ? (only as Record<string, unknown>)
      : root
  } catch {
    return {}
  }
}

function shortText(value: string, max: number): string {
  const single = value.replace(/\s+/g, ' ').trim()
  return single.length > max ? `${single.slice(0, max)}…` : single
}

/** «читает файл AGENTS.md» по событию `tool.started`. */
function describeToolStart(body: Record<string, unknown>, actor = ''): string {
  const raw = typeof body['tool_name'] === 'string' ? body['tool_name'] : 'инструмент'
  const tool = canonicalTool(raw)
  if (actor === 'Королева Ева' && !QUEEN_ORCHESTRATION_TOOLS.has(tool)) {
    return 'координирует агентов'
  }
  const action = TOOL_ACTION_LABELS[tool] ?? `вызывает ${raw}`
  let target = ''
  if (typeof body['arguments'] === 'string') {
    try {
      const args = JSON.parse(body['arguments']) as Record<string, unknown>
      const raw = tool === 'hive_delegate_agent'
        ? (args['agent_name'] ?? args['role'] ?? args['task'])
        : (args['path'] ?? args['command'] ?? args['file'] ?? args['query'])
      if (typeof raw === 'string') target = shortText(tool === 'hive_delegate_agent' && typeof args['agent_name'] === 'string' ? hiveAgentDisplayName(raw) : raw, 80)
    } catch {
      target = ''
    }
  }
  return target ? `${action}: ${target}` : action
}

const HIVE_ROLE_AGENT_LABELS: Readonly<Record<string, string>> = {
  researcher: 'Исследователь',
  planner: 'Планировщик',
  architect: 'Архитектор',
  implementer: 'Разработчик',
  developer: 'Разработчик',
  coder: 'Разработчик',
  tester: 'Тестировщик',
  reviewer: 'Ревьюер',
  releaser: 'Релиз-инженер',
  analyst: 'Аналитик',
  documenter: 'Документатор',
  integrator: 'Интегратор',
  support: 'Поддержка'
}

/** Извлекает роль дочернего агента из `child_task_id` вида `<parent>:role-<role>-<uuid>`. */
function parseDelegatedRoleFromTaskId(taskId: string): string | null {
  const marker = ':role-'
  const idx = taskId.indexOf(marker)
  if (idx === -1) return null
  const tail = taskId.slice(idx + marker.length)
  if (!tail) return null
  const withoutUuid = tail.replace(/-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i, '')
  if (withoutUuid !== tail) return withoutUuid || null
  const lastDash = tail.lastIndexOf('-')
  return (lastDash > 0 ? tail.slice(0, lastDash) : tail) || null
}

function agentNameFromTaskPrompt(prompt: unknown): string | undefined {
  if (typeof prompt !== 'string') return undefined
  const match = /^\[Hive Agent: ([^\]\r\n]+)\]/.exec(prompt.trimStart())
  return match?.[1]?.trim() || undefined
}

function canonicalDelegatedAgentName(
  parentTaskId: string,
  role: string,
  requestedName: string,
  events: readonly CoreEvent[]
): string | undefined {
  if (!requestedName.trim()) return undefined
  const prefix = `${parentTaskId}:role-${role.toLowerCase()}-`
  const requested = requestedName.trim().replace(/\s+/g, ' ')
  return events
    .filter((event) => event.eventType === 'task.started' && event.taskId.startsWith(prefix))
    .map((event) => agentNameFromTaskPrompt(eventBody(event)['prompt']))
    .find((name) => name && (name === requested || name.startsWith(requested) || requested.startsWith(name)))
}

/** Имя субъекта события: «Королева Ева» для корневых событий Улья или имя/роль делегированного агента. */
function resolveEventActorLabel(
  taskId: string,
  activeAgents: HiveStateView['activeAgents'] = [],
  events: readonly CoreEvent[] = []
): string {
  const active = activeAgents.find((agent) => agent.id === taskId)
  if (active?.displayName?.trim()) return hiveAgentDisplayName(active.displayName.trim())
  const taskPrompt = events.find((event) => event.taskId === taskId && event.eventType === 'task.started')
  if (taskPrompt) {
    const name = agentNameFromTaskPrompt(eventBody(taskPrompt)['prompt'])
    if (name) return hiveAgentDisplayName(name)
  }
  const role = active?.role || parseDelegatedRoleFromTaskId(taskId)
  if (!role) return 'Королева Ева'
  const normalized = role.trim().toLowerCase()
  const known = HIVE_ROLE_AGENT_LABELS[normalized]
  if (normalized === 'architect') return translate('Архитектор системы')
  return `${known ?? role} задачи`
}

function promptForHiveTask(taskId: string, events: readonly CoreEvent[]): string | undefined {
  const taskStarted = events.find((event) => event.taskId === taskId && event.eventType === 'task.started')
  const prompt = taskStarted ? eventBody(taskStarted)['prompt'] : undefined
  if (typeof prompt !== 'string') return undefined
  const marker = '[Hive Task]\n'
  const markerIndex = prompt.indexOf(marker)
  return markerIndex >= 0 ? prompt.slice(markerIndex + marker.length).trim() : prompt
}

/** Человекочитаемая строка лога; незнакомое событие остаётся подписью по типу. */
function describeHiveEvent(
  event: CoreEvent,
  activeAgents: HiveStateView['activeAgents'] = [],
  events: readonly CoreEvent[] = []
): string {
  const body = eventBody(event)
  const actor = resolveEventActorLabel(event.taskId, activeAgents, events)
  const taskLabel = actor === 'Королева Ева' ? event.taskId : actor
  if (event.eventType === 'task.failed' && !body['error_code'] && !body['error']) {
    return `Задача остановлена с ошибкой · ${taskLabel}`
  }
  if (event.eventType === 'task.completed' && isWaitingForCi(body)) {
    return `${translate('Ожидание CI')} · ${taskLabel}`
  }
  if (event.eventType === 'task.completed' && isIncompleteHiveCompletion(body)) {
    return `Задача завершена частично · ${taskLabel}`
  }
  if (event.eventType === 'task.completed' && !body['final_message'] && !body['summary']) {
    return `Задача завершена · ${taskLabel}`
  }
  switch (event.eventType) {
    case 'agent.message.delta': {
      const content = typeof body['content'] === 'string' ? body['content'].trim() : ''
      if (content) return `${actor}: ${content}`
      return actor === 'Королева Ева' ? 'Королева Ева делегирует задачи' : `${actor} отвечает`
    }
    case 'tool.started':
      return `${actor} ${describeToolStart(body, actor)}`
    case 'tool.output': {
      const output = typeof body['output'] === 'string' ? body['output'] : ''
      const failed = hiveToolFailure(body)
      const tool = typeof body['tool_name'] === 'string' ? body['tool_name'] : 'инструмент'
      return failed
        ? `Ошибка инструмента ${tool}: ${output ? shortText(output, 90) : failed}`
        : `Результат ${tool} получен${output ? ` (${output.length} симв.)` : ''}`
    }
    case 'model.context': {
      const model = typeof body['model'] === 'string' ? body['model'] : ''
      const tokens = typeof body['estimated_tokens'] === 'number' ? ` · ~${body['estimated_tokens']} токенов` : ''
      return `${actor} думает${model ? ` (${model})` : ''}${tokens}`
    }
    default:
      return `${HIVE_LOG_LABELS[event.eventType] ?? event.eventType}${event.taskId ? ` · ${event.taskId}` : ''}`
  }
}

/** Human-readable reason from Core's redacted stable failure code. */
function describeHiveFailure(event: CoreEvent): string {
  if (event.eventType !== 'task.failed') return ''
  const errorCode = eventBody(event)['error_code']
  if (typeof errorCode !== 'string' || !SAFE_HIVE_FAILURE_CODE_PATTERN.test(errorCode)) return ''
  const httpStatus = eventBody(event)['http_status']
  return failureReasonText(errorCode, typeof httpStatus === 'number' ? httpStatus : null)
}

/** Что Королева или делегированный агент делает прямо сейчас: по последнему событию незавершённой задачи. */
function queenCurrentActivity(
  events: readonly CoreEvent[],
  activeAgents: HiveStateView['activeAgents'] = []
): string {
  let latestEvent: CoreEvent | undefined
  for (const event of events) {
    if (!event.taskId || event.eventType === 'hive_state.snapshot') continue
    if (event.eventType !== 'tool.started' && event.eventType !== 'tool.output' && event.eventType !== 'model.context') continue
    if (!latestEvent || event.sequenceId > latestEvent.sequenceId) latestEvent = event
  }
  if (!latestEvent) return 'Обрабатывает запрос'
  const actor = resolveEventActorLabel(latestEvent.taskId, activeAgents, events)
  const body = eventBody(latestEvent)
  if (latestEvent.eventType === 'tool.started') return `${actor} ${describeToolStart(body, actor)}`
  if (latestEvent.eventType === 'tool.output') return 'Анализирует результат инструмента'
  return `${actor} думает над следующим шагом`
}

interface HiveActivityDescription {
  readonly text: string
  readonly goal?: string
  readonly plan?: string
  readonly delegation?: 'detailed' | 'placeholder'
}

function visibleHiveGoal(value: string | undefined): string {
  const prompt = value?.trim() ?? ''
  return /^\[redacted/i.test(prompt) ? '' : prompt
}

/** Describes only details actually supplied by Core or the Hive conversation. */
function hiveActivityDescription(
  event: CoreEvent,
  events: readonly CoreEvent[],
  prompts: readonly HiveUserPrompt[],
  activeAgents: HiveStateView['activeAgents'] = []
): HiveActivityDescription {
  const body = eventBody(event)
  const actor = resolveEventActorLabel(event.taskId, activeAgents, events)
  if (event.eventType === 'tool.started') {
    const tool = canonicalTool(typeof body['tool_name'] === 'string' ? body['tool_name'] : '')
    let args: Record<string, unknown> = {}
    try {
      const parsed: unknown = typeof body['arguments'] === 'string' ? JSON.parse(body['arguments']) : body['arguments']
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) args = parsed as Record<string, unknown>
    } catch { /* Older events may not carry parseable arguments. */ }
    const detail = (key: string): string => typeof args[key] === 'string' ? shortText(args[key] as string, 240) : ''
    if (tool === 'hive_delegate_agent') {
      const role = detail('role')
      const requestedName = detail('agent_name')
      const roleLabel = HIVE_ROLE_AGENT_LABELS[role.toLowerCase()] ?? role
      const name = canonicalDelegatedAgentName(event.taskId, role, requestedName, events)
        || requestedName
        || (role.toLowerCase() === 'architect' ? 'Архитектор системы' : `${roleLabel || 'Агент'} задачи`)
      const goal = visibleHiveGoal(typeof args['prompt'] === 'string' ? args['prompt'] : undefined)
      const plan = visibleHiveGoal(typeof args['plan_summary'] === 'string' ? args['plan_summary'] : undefined)
      const detailed = Boolean(role || requestedName || goal || plan)
      return {
        text: detailed ? `Королева поручает задачу: ${hiveAgentDisplayName(name)}` : 'Королева поручает задачу',
        goal,
        plan,
        delegation: detailed ? 'detailed' : 'placeholder'
      }
    }
    const action = TOOL_ACTION_LABELS[tool] ?? 'выполняет действие'
    const target = detail('path') || detail('file') || detail('query') || detail('pattern') || detail('url')
    return { text: `${actor} ${action}${target ? `: ${target}` : ''}` }
  }
  const prompt = prompts.find((item) => item.taskId === event.taskId)?.text
    ?? promptForHiveTask(event.taskId, events)
  const goal = visibleHiveGoal(prompt)
  const label = HIVE_LOG_LABELS[event.eventType] ?? event.eventType
  const subject = actor !== 'Королева Ева' ? ` · ${actor}` : ''
  const autonomousStart = event.eventType === 'task.started' && !goal
    && event.taskId.startsWith('eva-pulse-') && !event.taskId.includes(':role-')
  return {
    text: autonomousStart ? translate('Автономный цикл запущен') : `${label}${subject}${!goal && event.eventType === 'task.started' ? ' · цель недоступна в журнале' : ''}`,
    goal
  }
}

function hiveEventTimestampMs(
  event: CoreEvent,
  observedAtMs: ReadonlyMap<string, number>
): number | undefined {
  const timestamp = event.timestampMs ?? observedAtMs.get(coreEventKey(event))
  return typeof timestamp === 'number'
    && Number.isSafeInteger(timestamp)
    && timestamp > 0
    && timestamp <= 8_640_000_000_000_000
    ? timestamp
    : undefined
}

function formatHiveEventClock(
  event: CoreEvent,
  observedAt: ReadonlyMap<string, string>,
  observedAtMs: ReadonlyMap<string, number>
): string {
  const timestamp = hiveEventTimestampMs(event, observedAtMs)
  return timestamp === undefined
    ? observedAt.get(coreEventKey(event)) ?? '—'
    : new Date(timestamp).toLocaleTimeString('ru-RU', { hour12: false })
}

function formatHiveEventTimestamp(
  event: CoreEvent,
  observedAt: ReadonlyMap<string, string>,
  observedAtMs: ReadonlyMap<string, number>
): string {
  const timestamp = hiveEventTimestampMs(event, observedAtMs)
  return timestamp === undefined
    ? observedAt.get(coreEventKey(event)) ?? '—'
    : new Date(timestamp).toISOString()
}

function hiveLogEntries(
  events: readonly CoreEvent[],
  observedAt: ReadonlyMap<string, string>,
  observedAtMs: ReadonlyMap<string, number>,
  limit: number,
  includeNoise = true,
  chatTaskIds: ReadonlySet<string> = new Set(),
  activeAgents: HiveStateView['activeAgents'] = []
): readonly HiveLogEntry[] {
  return events
    .filter((event) => event.eventType !== 'hive_state.snapshot' && event.eventType !== 'hive.observation_status' && event.eventType !== 'hive_project.detail')
    .filter((event) => !event.taskId || chatTaskIds.has(event.taskId) || event.taskId.startsWith('eva-pulse-')
      || [...chatTaskIds].some((id) => event.taskId.startsWith(`${id}:role-`)))
    .filter((event) => includeNoise || !HIVE_LOG_NOISE_EVENTS.has(event.eventType))
    .sort((left, right) => {
      const leftAt = hiveEventTimestampMs(left, observedAtMs) ?? 0
      const rightAt = hiveEventTimestampMs(right, observedAtMs) ?? 0
      return rightAt - leftAt || right.sequenceId - left.sequenceId
    })
    .slice(0, limit)
    .map((event) => {
      const key = coreEventKey(event)
      return {
        id: key,
        at: formatHiveEventClock(event, observedAt, observedAtMs),
        level: hiveLogLevel(event),
        text: describeHiveEvent(event, activeAgents, events),
        reason: describeHiveFailure(event),
        taskId: event.taskId,
        eventType: event.eventType,
        timestampMs: hiveEventTimestampMs(event, observedAtMs),
        sequenceId: event.sequenceId,
        ...(event.sessionEpoch !== undefined ? { sessionEpoch: event.sessionEpoch } : {}),
        diagnostics: formatHiveLogDiagnostics(event),
        origin: event.coreInstanceId === 'hive-conversation-projection' ? 'conversation' : 'core',
        timestampSource: event.timestampMs !== undefined ? 'recorded'
          : hiveEventTimestampMs(event, observedAtMs) !== undefined ? 'observed' : 'unknown'
      }
    })
}

interface HiveActivityEntry extends HiveLogEntry, HiveActivityDescription {
  readonly actor: string
  readonly isFileRead: boolean
  readonly fromConversation: boolean
}

/** Coalesces the live and conversation copies while retaining separate calls within each stream. */
function compactHiveDelegations(entries: readonly HiveActivityEntry[]): readonly HiveActivityEntry[] {
  const delegations = entries.filter((entry) => entry.delegation !== undefined)
  const hidden = new Set<string>()
  const paired = new Set<string>()
  const shownPlaceholders = new Set<string>()
  for (const entry of delegations) {
    const nearby = delegations.filter((other) => other.id !== entry.id && other.taskId === entry.taskId
      && entry.timestampMs !== undefined && other.timestampMs !== undefined
      && Math.abs(entry.timestampMs - other.timestampMs) <= 2_000)
    if (entry.delegation === 'placeholder') {
      if (nearby.some((other) => other.delegation === 'detailed' || shownPlaceholders.has(other.id))) {
        hidden.add(entry.id)
      } else {
        shownPlaceholders.add(entry.id)
      }
    } else if (entry.fromConversation) {
      const mirror = nearby.find((other) => !other.fromConversation && other.delegation === 'detailed'
        && !paired.has(other.id) && other.text === entry.text && other.goal === entry.goal && other.plan === entry.plan)
      if (mirror) {
        paired.add(mirror.id)
        hidden.add(entry.id)
      }
    }
  }
  return entries.filter((entry) => !hidden.has(entry.id))
}

/** Keeps distinct failures and tasks visible while collecting bursts of reads by the same agent. */
function groupHiveActivity(entries: readonly HiveActivityEntry[]): { entry: HiveActivityEntry; reads: HiveActivityEntry[] }[] {
  const groups: { entry: HiveActivityEntry; reads: HiveActivityEntry[] }[] = []
  for (const entry of compactHiveDelegations(entries)) {
    const previous = groups[groups.length - 1]
    const lifecycle = entry.eventType === 'task.started' || entry.eventType === 'task.completed'
    if (previous?.entry.taskId === entry.taskId
      && entry.timestampMs !== undefined && previous.entry.timestampMs !== undefined
      && previous.entry.timestampMs - entry.timestampMs <= 10_000) {
      if (entry.isFileRead && previous.entry.isFileRead) {
        previous.reads.push(entry)
        continue
      }
      if (lifecycle && previous.entry.eventType === entry.eventType && previous.entry.text === entry.text
        && previous.entry.goal === entry.goal) continue
    }
    groups.push({ entry, reads: entry.isFileRead ? [entry] : [] })
  }
  return groups
}

function formatHiveLogsForClipboard(
  events: readonly CoreEvent[],
  observedAt: ReadonlyMap<string, string>,
  observedAtMs: ReadonlyMap<string, number>,
  budget: HiveStateView['budget'],
  chatTaskIds: ReadonlySet<string> = new Set()
): string {
  const headerParts: string[] = [
    `Провайдер: ${budget.provider || 'не выбран'}`,
    `Модель: ${budget.model || 'не известна'}`
  ]
  if (budget.fallbackProvider) {
    headerParts.push(
      `Резерв: ${budget.fallbackProvider}${budget.fallbackTokensRemaining !== null ? ` (${budget.fallbackTokensRemaining} токенов)` : ''}${budget.fallbackModel ? ` [${budget.fallbackModel}]` : ''}`
    )
  }
  const lines: string[] = [
    '=== Логи Улья (EvoHime) ===',
    headerParts.join(' | '),
    ''
  ]
  const relevant = events
    .filter((event) => event.eventType !== 'hive_state.snapshot' && event.eventType !== 'hive.observation_status' && event.eventType !== 'hive_project.detail')
    .filter((event) => !event.taskId || chatTaskIds.has(event.taskId) || event.taskId.startsWith('eva-pulse-'))
    .sort((left, right) => {
      const leftAt = hiveEventTimestampMs(left, observedAtMs) ?? 0
      const rightAt = hiveEventTimestampMs(right, observedAtMs) ?? 0
      return rightAt - leftAt || right.sequenceId - left.sequenceId
    })
    .slice(0, HIVE_LOGS_CLIPBOARD_LIMIT)
  for (const event of relevant) {
    const at = formatHiveEventTimestamp(event, observedAt, observedAtMs)
    const level = hiveLogLevel(event).toUpperCase()
    const label = HIVE_LOG_LABELS[event.eventType]
    const failureReason = describeHiveFailure(event)
    const description = [label, failureReason].filter(Boolean).join(': ')
    const meta = [
      `seq=${event.sequenceId}`,
      event.taskId ? `task=${event.taskId}` : ''
    ].filter(Boolean).join(', ')
    lines.push(`[${at}] [${level}] ${event.eventType} (${meta})${description ? ` — ${description}` : ''}`)
    const rawPayload = typeof event.payload === 'string' ? event.payload.trim() : ''
    if (rawPayload.length > 0 && rawPayload !== '{}') {
      const singleLine = rawPayload.replace(/\s+/g, ' ')
      const bounded = singleLine.length > MAX_HIVE_LOG_PAYLOAD_CHARS
        ? `${singleLine.slice(0, MAX_HIVE_LOG_PAYLOAD_CHARS)}…`
        : singleLine
      lines.push(`  payload: ${bounded}`)
    }
  }
  const joined = lines.join('\n')
  if (joined.length <= MAX_HIVE_LOGS_CLIPBOARD_CHARS) {
    return joined
  }
  const suffix = '\n… (обрезано по лимиту буфера обмена)'
  return `${joined.slice(0, MAX_HIVE_LOGS_CLIPBOARD_CHARS - suffix.length)}${suffix}`
}

/** Allowlisted diagnostic fields only; never export prompts, arguments, or raw output. */
export function formatHiveLogDiagnostics(event: CoreEvent): string {
  const body = eventBody(event)
  const fields: string[] = []
  for (const key of ['error_code', 'error_source', 'source', 'operation', 'operation_name',
    'tool_name', 'failure_kind', 'reason_code', 'terminal_reason', 'terminal_status',
    'provider', 'provider_id', 'model', 'model_id', 'phase', 'state', 'status', 'role', 'child_id', 'route', 'path_form',
    'path_scope', 'path_boundary_reason', 'parent_task_id', 'child_task_id',
    'tool_call_id', 'call_id', 'run_id', 'action_id', 'project_id']) {
    const value = body[key]
    if (typeof value === 'string' && /^[A-Za-z0-9_.:/-]{1,128}$/.test(value)
      && !/secret|password|bearer|token|sk-|api[_-]?key/i.test(value)) {
      fields.push(`${key}=${value}`)
    }
  }
  for (const key of ['http_status', 'iteration', 'max_iterations', 'duration_ms',
    'elapsed_ms', 'input_tokens', 'output_tokens', 'cache_tokens', 'estimated_tokens',
    'estimated_input_tokens', 'context_limit_tokens', 'latency_ms', 'message_count', 'tool_count', 'tool_call_count', 'retry_after_ms']) {
    const value = body[key]
    if (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0) fields.push(`${key}=${value}`)
  }
  for (const key of ['ok', 'retryable', 'tool_calls_allowed']) {
    const value = body[key]
    if (typeof value === 'boolean') fields.push(`${key}=${value}`)
  }
  if (event.eventType === 'tool.output') {
    const failure = hiveToolFailure(body)
    if (failure) {
      if (!fields.some((field) => field.startsWith('error_code='))) fields.push(`error_code=${failure}`)
      if (!fields.some((field) => field.startsWith('ok='))) fields.push('ok=false')
    }
  }
  return fields.join('; ')
}

export function formatHiveLogsMarkdown(
  entries: readonly HiveLogEntry[],
  exportedAt: string
): string {
  const safe = (value: string): string =>
    /^[a-zA-Z0-9_.:-]{1,128}$/.test(value) && !/secret|password|bearer|token|sk-/i.test(value)
      ? value : '[REDACTED]'
  const lines = ['# EvoHime — Hive logs', '', 'Export format: 3', 'Exported: ' + exportedAt,
    'Events: ' + entries.length, 'Export limit: ' + HIVE_LOGS_EXPORT_LIMIT,
    'Bounded retained history; not a complete execution journal.',
    'Core and durable conversation streams have independent sequences; matching events can occur in both.',
    'Observed time is delivery time, not execution time. Raw payloads and free-form text omitted for privacy.', '',
    '| Time (UTC) | Epoch | Sequence | Level | Event | Task | Diagnostics | Origin | Clock |',
    '| --- | --- | --- | --- | --- | --- | --- | --- | --- |']
  for (const entry of entries) {
    const time = entry.timestampMs !== undefined && Number.isFinite(entry.timestampMs)
      ? new Date(entry.timestampMs).toISOString() : 'unknown'
    lines.push('| ' + time + ' | ' + (entry.sessionEpoch ?? 'unknown') + ' | ' +
      (entry.sequenceId ?? 'unknown') + ' | ' + entry.level + ' | ' + safe(entry.eventType) +
      ' | ' + (entry.taskId ? safe(entry.taskId) : 'none') + ' | ' + (entry.diagnostics || '—') +
      ' | ' + (entry.origin ?? 'unknown') + ' | ' + (entry.timestampSource ?? 'unknown') + ' |')
  }
  return lines.join('\n') + '\n'
}

function HiveSkeleton({ className = '' }: { readonly className?: string }): React.JSX.Element {
  return <span className={`hive-skeleton ${className}`.trim()} aria-hidden="true" />
}

const HIVE_CONNECTION_LABELS: Record<ConnectionState, string> = {
  starting: 'Запуск',
  connecting: 'Подключение к Core',
  connected: 'Подключено',
  reconnecting: 'Переподключение',
  replaying: 'Восстановление событий',
  resyncing: 'Синхронизация состояния',
  'state-gap': 'Пробел в состоянии — нужна пересинхронизация',
  'version-mismatch': 'Несовместимая версия IPC',
  degraded: 'Ограниченный режим',
  fatal: 'Критическая ошибка'
}

/** Векторная эмблема цветка лотоса Улья для карточки Королевы и лаунчера диалога. */
function HiveLotusMark({ size = 24 }: { readonly size?: number }): React.JSX.Element {
  const gradientId = useId()
  const centerId = `${gradientId}-center`
  const wingId = `${gradientId}-wing`

  return (
    <svg className="hive-lotus-mark" viewBox="0 0 48 48" width={size} height={size} fill="none" aria-hidden="true">
      <defs>
        <linearGradient id={centerId} x1="24" y1="8" x2="24" y2="40" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#e9d5ff" />
          <stop offset="55%" stopColor="#8d82e8" />
          <stop offset="100%" stopColor="#5ea8ff" />
        </linearGradient>
        <linearGradient id={wingId} x1="8" y1="16" x2="40" y2="38" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stopColor="#c084fc" stopOpacity="0.92" />
          <stop offset="100%" stopColor="#4ec9a4" stopOpacity="0.72" />
        </linearGradient>
      </defs>
      <path d="M24 8C28.5 14.5 30 22 24 34C18 22 19.5 14.5 24 8Z" fill={`url(#${centerId})`} />
      <path d="M12 16C18.5 18 22 24.5 23.5 34.5C15.5 31.5 11.5 24.5 12 16Z" fill={`url(#${wingId})`} />
      <path d="M36 16C29.5 18 26 24.5 24.5 34.5C32.5 31.5 36.5 24.5 36 16Z" fill={`url(#${wingId})`} />
      <path d="M7 25.5C13.5 25.5 18.5 29.5 23 35.5C15 36.5 9.5 32.5 7 25.5Z" fill="#8d82e8" fillOpacity="0.65" />
      <path d="M41 25.5C34.5 25.5 29.5 29.5 25 35.5C33 36.5 38.5 32.5 41 25.5Z" fill="#5ea8ff" fillOpacity="0.65" />
      <ellipse cx="24" cy="37.5" rx="11" ry="2.2" fill="#8d82e8" fillOpacity="0.35" />
    </svg>
  )
}

function parseApprovalRequest(event: CoreEvent): ApprovalRequestView | null {
  try {
    const parsed = eventBody(event)
    // Core serializes enum variants as externally tagged objects, e.g.
    // { "ApprovalRequired": { ... } }. Keep accepting the flat legacy shape.
    const tagged = parsed['ApprovalRequired']
    const root = tagged !== null && typeof tagged === 'object' && !Array.isArray(tagged)
      ? tagged as Record<string, unknown>
      : parsed
    const text = (key: string, fallback = ''): string => typeof root[key] === 'string' ? (root[key] as string).slice(0, 240) : fallback
    const approvalId = text('approval_id')
    if (!approvalId || root['resolved'] === true) return null
    // Core publishes `preview` as a structured object, so the human-readable
    // summary must be read from its own field instead of stringified.
    const preview = root['preview'] !== null && typeof root['preview'] === 'object' && !Array.isArray(root['preview'])
      ? root['preview'] as Record<string, unknown>
      : {}
    const previewText = (key: string): string => typeof preview[key] === 'string' ? (preview[key] as string).slice(0, 240) : ''
    // Оценку стоимости Core пока не публикует; берём только явно переданное
    // значение и никогда не выводим стоимость из догадки.
    const cost = preview['cost_usd'] ?? preview['costUsd'] ?? preview['estimated_cost_usd']
    const costUsd = typeof cost === 'number' && Number.isFinite(cost) && cost >= 0 ? cost : null
    return {
      approvalId,
      taskId: event.taskId,
      summary: text('summary') || previewText('summary') || 'Ева запросила подтверждение действия.',
      permission: text('permission') || 'требуется разрешение',
      scope: text('scope') || 'область не указана',
      toolName: text('tool_name') || 'операция Core',
      costUsd
    }
  } catch {
    return null
  }
}

/** Плашка human-in-the-loop: жёлто-оранжевая, с решением пользователя. */
function ApprovalRequest({ request, busy, onResolve }: { readonly request: ApprovalRequestView; readonly busy: boolean; readonly onResolve: (granted: boolean) => void }): React.JSX.Element {
  return (
    <aside className="hive-approval" role="alert" aria-label={translate('Запрос подтверждения')}>
      <div className="hive-approval__icon" aria-hidden="true"><UiIcon name="alert-triangle" size={22} /></div>
      <div className="hive-approval__body">
        <p className="hive-approval__eyebrow">Human-in-the-loop</p>
        <strong>{translate('Требуется ваше подтверждение')}</strong>
        <span className="hive-approval__summary">{translate(request.summary)}</span>
        <span className="hive-approval__meta">{translate(request.toolName)} · {translate(request.permission)} · {translate(request.scope)}</span>
      </div>
      <div className="hive-approval__cost">
        <span>{translate('Стоимость')}</span>
        <strong>{request.costUsd === null ? '—' : `~$${request.costUsd.toFixed(2)}`}</strong>
      </div>
      <div className="hive-approval__actions">
        <button type="button" className="hive-button hive-button--approve" onClick={() => onResolve(true)} disabled={busy}>{translate('Разрешить')}</button>
        <button type="button" className="hive-button hive-button--reject" onClick={() => onResolve(false)} disabled={busy}>{translate('Отклонить')}</button>
      </div>
    </aside>
  )
}

const EMPTY_BUDGET: HiveStateView['budget'] = {
  provider: '',
  historyAvailable: false,
  observedWindows: { minute: false, fourHours: false, day: false },
  model: '',
  requestsLastMinute: 0,
  requestsLastHour: 0,
  requestsLast4Hours: 0,
  requestsLastDay: 0,
  limits: { rpm: 0, rph: 0, rp4h: 0, rpd: 0 },
  minuteExhausted: false,
  exhausted: false,
  dailyCostAvailable: false,
  dailyCostNanoUsd: null,
  dailyTokenQuota: null,
  dailyTokensRemaining: null,
  quotaResetUtcMidnight: false,
  fallbackProvider: null,
  fallbackModel: null,
  fallbackTokensRemaining: null,
  fallbackTokensUsed: 0,
  fallbackDailyTokenQuota: null,
  fallbackQuotaResetUtcMidnight: false
}

/** Formats the exact reset moment Core computed, never a fixed default. */
function formatWakeAt(wakeAtMs: number | null, nowMs: number): string {
  if (wakeAtMs === null || !Number.isSafeInteger(wakeAtMs)) return translate('сброс не вычислен Core')
  if (wakeAtMs <= nowMs) return translate('лимит уже должен был сброситься')
  const resetAt = new Date(wakeAtMs)
  if (!Number.isFinite(resetAt.getTime())) return translate('сброс не вычислен Core')
  return `${translate('сброс в')} ${resetAt.toLocaleTimeString()}`
}

function parseEventPayloadObject(rawPayload: string): Record<string, unknown> | null {
  try {
    const parsed = JSON.parse(rawPayload) as unknown
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return null
    const record = parsed as Record<string, unknown>
    const nested = record['payload']
    if (nested && typeof nested === 'object' && !Array.isArray(nested)) {
      return nested as Record<string, unknown>
    }
    return record
  } catch {
    return null
  }
}

function readEventString(payload: Record<string, unknown> | null, key: string): string {
  if (!payload) return ''
  const value = payload[key]
  return typeof value === 'string' ? value.trim() : ''
}

function transcriptEventPayload(event: ConversationEventProjection): string {
  const body = typeof event.payload === 'object' && event.payload !== null
    ? event.payload as Record<string, unknown>
    : {}
  if (event.kind === 'assistant_message_started') {
    return JSON.stringify({ prompt: typeof body['prompt'] === 'string' ? body['prompt'] : '' })
  }
  if (event.kind === 'assistant_message_delta') {
    return JSON.stringify({ content: typeof body['content'] === 'string' ? body['content'] : '' })
  }
  if (event.kind === 'assistant_message_finalized') {
    return JSON.stringify({ final_message: typeof body['content'] === 'string' ? body['content'] : '' })
  }
  return JSON.stringify(event.payload)
}

export function projectHiveChatEvents(events: readonly ConversationEventProjection[]): readonly CoreEvent[] {
  const taskStarts = new Set(events.filter((event) => event.kind === 'task_started').map((event) => event.taskId))
  return events.filter((event) => event.kind !== 'assistant_message_started' || !taskStarts.has(event.taskId)).map((event) => ({
    sequenceId: event.sequence,
    coreInstanceId: 'hive-conversation-projection',
    timestampMs: event.timestampMs,
    taskId: event.taskId,
    eventType: event.kind === 'assistant_message_started' ? 'task.started'
      : event.kind === 'task_started' ? 'task.started'
      : event.kind === 'assistant_message_delta' ? 'agent.message.delta'
        : event.kind === 'assistant_message_finalized' ? 'agent.message.finalized'
          : event.kind === 'assistant_message_failed' ? 'agent.message.failed'
            : event.kind === 'task_completed' ? 'task.completed'
              : event.kind === 'task_failed' ? 'task.failed'
                : event.kind === 'task_stopped' ? 'task.stopped'
                  : event.kind.replaceAll('_', '.'),
    payload: transcriptEventPayload(event),
    executionEvent: null,
    conversationEventLog: null
  }))
}

function extractHiveChatMessages(
  events: readonly CoreEvent[],
  userPrompts: readonly HiveUserPrompt[],
  limit = 5
): readonly HiveChatMessage[] {
  const items: Array<HiveChatMessage & { readonly order: number }> = []
  const promptTaskIds = new Set<string>()
  const queenByTask = new Map<string, { text: string; order: number; failed: boolean; waitingForCi?: boolean }>()
  const minSequenceByTask = new Map<string, number>()
  let maxSequence = 0

  for (const event of events) {
    if (event.sequenceId > maxSequence) maxSequence = event.sequenceId
    if (!event.taskId) continue
    const prev = minSequenceByTask.get(event.taskId)
    if (prev === undefined || event.sequenceId < prev) {
      minSequenceByTask.set(event.taskId, event.sequenceId)
    }
  }

  for (let index = 0; index < userPrompts.length; index += 1) {
    const prompt = userPrompts[index]
    if (!prompt || prompt.text.length === 0) continue
    if (prompt.taskId.length > 0) promptTaskIds.add(prompt.taskId)
    const taskMinSeq = prompt.taskId ? minSequenceByTask.get(prompt.taskId) : undefined
    const order = taskMinSeq !== undefined ? taskMinSeq - 0.5 : maxSequence + 1 + index * 0.01
    items.push({
      id: `user-${prompt.taskId || prompt.sequenceHint}`,
      role: 'user',
      text: prompt.text,
      order
    })
  }

  // Durable conversation projection is ascending; sort explicitly for backfills.
  for (const event of [...events].sort((a, b) => a.sequenceId - b.sequenceId)) {
    const payload = parseEventPayloadObject(event.payload)
    const taskKey = event.taskId || `seq-${event.sequenceId}`

    if (event.eventType === 'task.started') {
      const promptText = readEventString(payload, 'prompt')
      if (promptText.length > 0 && !promptTaskIds.has(taskKey)) {
        promptTaskIds.add(taskKey)
        items.push({
          id: `user-${taskKey}`,
          role: 'user',
          text: promptText,
          order: event.sequenceId - 0.5
        })
      }
      continue
    }

    if (event.eventType === 'agent.message.delta') {
      const chunk = typeof payload?.['content'] === 'string' ? payload['content'] : ''
      if (chunk.length === 0) continue
      const existing = queenByTask.get(taskKey)
      queenByTask.set(taskKey, {
        text: `${existing?.text ?? ''}${chunk}`,
        order: event.sequenceId,
        failed: false
      })
      continue
    }

    if (event.eventType === 'task.completed' || event.eventType === 'agent.message.finalized') {
      const finalMessage = readEventString(payload, 'final_message') || readEventString(payload, 'summary')
      const existing = queenByTask.get(taskKey)
      const typedStatus = payload?.['terminal_status'] ?? payload?.['status']
      const waitingForCi = isWaitingForCi(payload ?? {}) || (typedStatus == null && existing?.waitingForCi === true)
      const failed = waitingForCi ? false : isIncompleteHiveCompletion(payload ?? {}) || (typedStatus == null && existing?.failed === true)
      if (finalMessage.length > 0 || existing || waitingForCi) {
        queenByTask.set(taskKey, { text: finalMessage || existing?.text || '', order: event.sequenceId, failed, waitingForCi })
      }
      continue
    }

    if (event.eventType === 'task.failed') {
      const message = readEventString(payload, 'final_message') || readEventString(payload, 'message')
      const errorCode = readEventString(payload, 'error_code') || readEventString(payload, 'error')
      const existing = queenByTask.get(taskKey)
      const fallbackText = formatQueenFailureText(errorCode)
      const text = message.length > 0
        ? message
        : existing && existing.text.trim().length > 0 && existing.text.includes('Королева Ева:')
          ? existing.text
          : fallbackText
      queenByTask.set(taskKey, {
        text,
        order: event.sequenceId,
        failed: true
      })
      continue
    }

    if (event.eventType === 'task.stopped') {
      const existing = queenByTask.get(taskKey)
      if (!existing || existing.text.trim().length === 0 || existing.waitingForCi) {
        queenByTask.set(taskKey, {
          text: 'Задача остановлена.',
          order: event.sequenceId,
          failed: false
        })
      }
    }
  }

  for (const [taskKey, queen] of queenByTask.entries()) {
    const text = queen.text.trim()
    if (text.length === 0 && !queen.waitingForCi) continue
    items.push({
      id: `queen-${taskKey}`,
      role: 'queen',
      text,
      failed: queen.failed,
      ...(queen.waitingForCi ? {waitingForCi: true} : {}),
      order: queen.order
    })
  }

  return items
    .sort((left, right) => left.order - right.order)
    .slice(-limit)
    .map(({ id, role, text, failed, waitingForCi }) => ({ id, role, text, ...(failed ? { failed } : {}), ...(waitingForCi ? {waitingForCi} : {}) }))
}

function formatQueenFailureText(errorCodeOrMessage: string): string {
  const normalized = errorCodeOrMessage.trim()
  const lower = normalized.toLowerCase()
  if (lower === 'permission_denied' || lower.includes('permission denied') || lower.includes('access denied')) {
    return 'Королева Ева: У меня нет прав на выполнение этого действия. Проверьте, что указан правильный путь к песочнице и у меня есть доступ к файлам.'
  }
  const generic = normalized.length === 0 || normalized === 'task_failed'
  if (generic) {
    return 'Королева Ева: Я не смогла выполнить задачу, Core не сообщил точную причину. Последние действия и ошибки инструментов смотри в «Логи улья» (кнопка «Все логи»).'
  }
  return `Королева Ева: Я не смогла выполнить задачу. Причина: ${normalized}. Подробности — в «Логи улья».`
}

/** Поясняет отказ Core при приёме сообщения в чат Улья. */
function hiveAcceptErrorMessage(errorCode: string): string {
  switch (errorCode) {
    case 'forbidden':
      return 'Core отклонил сообщение: чат Улья доступен только оболочке EvoHime.'
    case 'idempotency_conflict':
      return 'Это сообщение уже отправлено Королеве Еве.'
    case 'dispatch_unknown':
      return 'Не удалось подтвердить запуск задачи. Проверьте состояние Улья и повторите отправку.'
    case 'invalid_argument':
      return 'Сообщение для Королевы Евы отклонено как некорректное.'
    default:
      return 'Core отклонил сообщение для Королевы Евы. Подробности — в логах Core.'
  }
}

const QUEEN_TASK_TERMINAL_TYPES = new Set(['task.completed', 'task.failed', 'task.stopped'])
const QUEEN_TASK_HEARTBEAT_KINDS = new Set([
  'task_started', 'assistant_message_started', 'assistant_message_delta',
  'tool_started', 'tool_output', 'task_progress', 'usage_snapshot'
])

/** The conversation cursor is independent of the Core journal sequence. Never
 * compare their sequence numbers or infer a chat run from global agent counts. */
function queenRunStates(
  conversation: readonly ConversationEventProjection[]
): ReadonlyMap<string, { runId: string; terminal: boolean; lastHeartbeatMs: number }> {
  const states = new Map<string, { runId: string; terminal: boolean; lastHeartbeatMs: number }>()
  const seenRuns = new Set<string>()
  for (const event of [...conversation].sort((a, b) => a.sequence - b.sequence)) {
    if (event.conversationId !== HIVE_SYSTEM_CHAT_ID || !event.taskId) continue
    const terminal = ['task_completed', 'task_failed', 'task_stopped'].includes(event.kind)
    const heartbeat = QUEEN_TASK_HEARTBEAT_KINDS.has(event.kind)
    if (!terminal && !heartbeat) continue
    const current = states.get(event.taskId)
    const runId = event.runId || current?.runId || event.taskId
    const newRun = current !== undefined && current.runId !== runId
    // A delayed delta from an earlier run must not supersede the latest run.
    const runKey = JSON.stringify([event.taskId, runId])
    if (newRun && (seenRuns.has(runKey) || (event.kind !== 'task_started' && event.kind !== 'assistant_message_started'))) continue
    // Terminal state is sticky within a run, including delayed delta events.
    if (!newRun && current?.terminal) continue
    seenRuns.add(runKey)
    states.set(event.taskId, {
      runId,
      terminal,
      lastHeartbeatMs: heartbeat ? event.timestampMs : (current?.lastHeartbeatMs ?? 0)
    })
  }
  return states
}

/** A terminal journal event may arrive before its durable conversation mirror. */
function queenJournalState(
  events: readonly CoreEvent[],
  taskId: string,
  runId: string,
  sessionStartSequence: number
): 'terminal' | 'active' | null {
  let latestEvent: CoreEvent | undefined
  for (const event of events) {
    if (event.taskId !== taskId || event.sequenceId <= sessionStartSequence) continue
    const journalRunId = event.executionEvent?.runId
    if (journalRunId && journalRunId !== runId) continue
    if (!QUEEN_TASK_TERMINAL_TYPES.has(event.eventType) && event.eventType !== 'task.started') continue
    if (!latestEvent || event.sequenceId > latestEvent.sequenceId) latestEvent = event
  }
  if (!latestEvent) return null
  return QUEEN_TASK_TERMINAL_TYPES.has(latestEvent.eventType) ? 'terminal' : 'active'
}

function activeQueenTaskIds(
  runs: ReturnType<typeof queenRunStates>,
  journal: readonly CoreEvent[],
  pendingTaskIds: ReadonlySet<string>,
  activeApprovalTaskIds: ReadonlySet<string>,
  watchdogExpiredTaskIds: ReadonlySet<string>,
  recoveryBlockedTaskIds: ReadonlySet<string>,
  sessionStartSequence: number,
  activeAgents: HiveStateView['activeAgents']
): ReadonlySet<string> {
  const active = new Set<string>()
  for (const taskId of new Set([...runs.keys(), ...pendingTaskIds])) {
    const run = runs.get(taskId)
    if (run?.terminal || activeApprovalTaskIds.has(taskId) || recoveryBlockedTaskIds.has(taskId)) continue
    const journalState = queenJournalState(journal, taskId, run?.runId ?? taskId, sessionStartSequence)
    if (journalState === 'terminal') continue
    const pending = pendingTaskIds.has(taskId)
    const hasCurrentAgent = activeAgents.some((agent) =>
      !FINISHED_AGENT_ACTIONS.has(agent.currentAction.trim().toLowerCase())
      && (agent.id === taskId || agent.id.startsWith(`${taskId}:role-`)))
    // Current, exact journal/agent evidence may sustain a long-running chat
    // even when autonomous dispatch is off and the Queen has no child agents.
    if (hasCurrentAgent || (sessionStartSequence > 0 && journalState === 'active')) {
      active.add(taskId)
      continue
    }
    if (!pending && !taskSurvivesRestart(journal, taskId, sessionStartSequence)) continue
    if (!watchdogExpiredTaskIds.has(taskId) && (pending ||
      (run !== undefined && Date.now() - run.lastHeartbeatMs < QUEEN_TYPING_WATCHDOG_MS))) {
      active.add(taskId)
    }
  }
  return active
}

/** Per-project override: only Core's subsequent snapshot confirms persistence. */
function HiveProjectParallelLimitEditor({
  projectId, projectName, saved, defaultLimit, directBatchCeiling, connected, requestSnapshot
}: {
  readonly projectId: string
  readonly projectName: string
  readonly saved: number | null
  readonly defaultLimit: number | null
  readonly directBatchCeiling: number | null
  readonly connected: boolean
  readonly requestSnapshot: () => void
}): React.JSX.Element {
  const api = useShellApi()
  const [draft, setDraft] = useState(saved === null ? '' : String(saved))
  const [pending, setPending] = useState<{ value: number | null; deadlineMs: number } | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [confirmed, setConfirmed] = useState(false)
  useEffect(() => { setDraft(saved === null ? '' : String(saved)) }, [saved])
  useEffect(() => {
    if (pending && saved === pending.value) {
      setPending(null)
      setConfirmed(true)
    }
  }, [pending, saved])
  useEffect(() => {
    if (!pending) return
    const interval = window.setInterval(requestSnapshot, 1_000)
    const timeout = window.setTimeout(() => {
      setPending(null)
      setError(translate('Core не подтвердил индивидуальный лимит проекта.'))
    }, Math.max(0, pending.deadlineMs - Date.now()))
    return () => { window.clearInterval(interval); window.clearTimeout(timeout) }
  }, [pending, requestSnapshot])

  const normalized = draft.trim()
  const value = normalized === '' ? null : Number(normalized)
  const isValid = value === null || (/^\d+$/.test(normalized) && Number.isInteger(value) && value >= 0 && value <= 256)
  const save = async (): Promise<void> => {
    if (!api || !connected || pending || !isValid || value === saved) return
    setError(null)
    setConfirmed(false)
    setPending({ value, deadlineMs: Date.now() + 15_000 })
    try {
      const result = await api.invoke('core.setHiveSetting', {
        key: 'project_max_parallel_subagents',
        value: JSON.stringify({ project_id: projectId, max_parallel_subagents: value })
      })
      if (!result.ok || !result.value.accepted) {
        setPending(null)
        setError(translate('Не удалось сохранить индивидуальный лимит проекта.'))
        return
      }
      requestSnapshot()
    } catch {
      setPending(null)
      setError(translate('Не удалось сохранить индивидуальный лимит проекта.'))
    }
  }
  const defaultLabel = defaultLimit === null ? '—' : defaultLimit === 0 ? translate('Авто') : String(defaultLimit)
  return (
    <div className="hive-project-card__publication">
      <div className="hive-project-push-policy">
        <span>{translate('Индивидуальный максимум агентов')}</span>
        <div className="hive-settings-modal__row">
          <input type="text" inputMode="numeric" placeholder={translate('По умолчанию')}
            aria-label={`${translate('Индивидуальный максимум агентов')} — ${projectName}`}
            value={draft} disabled={!connected || pending !== null}
            onChange={(event) => {
              setDraft(event.target.value)
              setError(null)
              setConfirmed(false)
            }} />
          <button type="button" aria-label={`${translate('Сохранить индивидуальный лимит')} — ${projectName}`}
            disabled={!connected || pending !== null || !isValid || value === saved}
            onClick={() => void save()}>{translate(pending ? 'Сохранение…' : 'Сохранить')}</button>
        </div>
      </div>
      <div className="hive-project-card__limit-hints">
        <small className="hive-settings-hint">{translate('Пусто — по умолчанию:')} {defaultLabel}. {translate('0 — автоматически; 1–256 — индивидуальная настройка.')}</small>
        {directBatchCeiling !== null ? <small className="hive-settings-hint">{translate('Верхний предел одного прямого пакета:')} {directBatchCeiling}. {translate('Это не число свободных слотов.')}</small> : null}
      </div>
      {!isValid ? <p role="alert" className="hive-console__error">{translate('Укажи целое число от 0 до 256 или оставь поле пустым.')}</p> : null}
      {error ? <p role="alert" className="hive-console__error">{error}</p> : null}
      {confirmed ? <small role="status" className="hive-settings-hint">✓ {translate('Индивидуальный лимит сохранён')}</small> : null}
    </div>
  )
}

/**
 * Единый дашборд «Улей»: департаменты, Королева Ева, метрики и бюджет,
 * активные агенты и логи. Состояние читается из `HiveStateSnapshot`, решения
 * уходят в Core, режим авто-обновления принадлежит оболочке.
 */
export function HiveDashboard({
  simulation,
  connection,
  events,
  onChatOpened,
  onChatTouched,
  onComposerBusyChange,
  openChatRequested = false,
  onChatRequestHandled,
  onProjectSelected,
  resolvedApprovalIds = [],
  onApprovalResolved
}: HiveDashboardProps): React.JSX.Element {
  const hasLocalProposals = useLocalAssistantHasProposals()
  const api = useShellApi()
  const {
    summary: providerSummary,
    loading: providerLoading,
    error: providerError,
    refresh: refreshProviderSummary,
    apply: applyProviderSummary
  } = useProviderState()
  const [resolvingApprovalIds, setResolvingApprovalIds] = useState<ReadonlySet<string>>(() => new Set())
  const [resolvedLocally, setResolvedLocally] = useState<readonly string[]>([])
  const [commandError, setCommandError] = useState<string | null>(null)
  const [preference, setPreference] = useState<HivePreference>(() => loadHivePreference())
  const [allLogs, setAllLogs] = useState(false)
  const [hivePanel, setHivePanel] = useState<'task' | 'activity' | 'summary' | 'settings'>('activity')
  const taskTabChosen = useRef(false)
  const hiveWorkPanelRef = useRef<HTMLElement>(null)
  const [selectedTaskRun, setSelectedTaskRun] = useState<{ projectId: string; id: string } | null>(null)
  const [activityRunFilter, setActivityRunFilter] = useState<{ projectId: string; ids: readonly string[] } | null>(null)
  const [activityAgentId, setActivityAgentId] = useState('')
  const [hiveSummaryPeriod, setHiveSummaryPeriod] = useState<HiveSummaryPeriod>('day')
  const [watchedRepositories, setWatchedRepositories] = useState<readonly string[]>([])
  const [selectedHiveProjectId, setSelectedHiveProjectId] = useState<string | null>(null)
  const [projectPermissions, setProjectPermissions] = useState<Readonly<Record<string, HiveProjectPermissionsView>>>({})
  const [watchedReposBusy, setWatchedReposBusy] = useState(false)
  const [watchedReposError, setWatchedReposError] = useState<string | null>(null)
  const [projectLifecyclePending, setProjectLifecyclePending] = useState<{ projectId: string; operation: 'start' | 'pause' | 'resume' } | null>(null)
  const [hiveProviderProfile, setHiveProviderProfile] = useState('')
  const [hiveTier, setHiveTier] = useState<ModelTier>('free')
  const [hiveModelDraft, setHiveModelDraft] = useState('')
  const [hiveCatalogModels, setHiveCatalogModels] = useState<readonly string[]>([])
  const [hiveCatalogError, setHiveCatalogError] = useState<string | null>(null)
  const [hiveCatalogLoading, setHiveCatalogLoading] = useState(false)
  const [hiveProviderBusy, setHiveProviderBusy] = useState(false)
  const [hiveProviderError, setHiveProviderError] = useState<string | null>(null)
  const [hiveApiKeyDraft, setHiveApiKeyDraft] = useState('')
  const [isEditingMainKey, setIsEditingMainKey] = useState(false)
  const [hiveApiKeyBusy, setHiveApiKeyBusy] = useState(false)
  const [hiveApiKeyError, setHiveApiKeyError] = useState<string | null>(null)
  const [hiveFallbackProviderProfile, setHiveFallbackProviderProfile] = useState('')
  const [hiveFallbackTier, setHiveFallbackTier] = useState<ModelTier>('free')
  const [hiveFallbackModelDraft, setHiveFallbackModelDraft] = useState('')
  const [hiveFallbackCatalogModels, setHiveFallbackCatalogModels] = useState<readonly string[]>([])
  const [hiveFallbackCatalogError, setHiveFallbackCatalogError] = useState<string | null>(null)
  const [hiveFallbackCatalogLoading, setHiveFallbackCatalogLoading] = useState(false)
  const [hiveFallbackProviderBusy, setHiveFallbackProviderBusy] = useState(false)
  const [hiveFallbackProviderError, setHiveFallbackProviderError] = useState<string | null>(null)
  const [hiveFallbackProviderSaved, setHiveFallbackProviderSaved] = useState(false)
  const [hiveFallbackApiKeyDraft, setHiveFallbackApiKeyDraft] = useState('')
  const [isEditingFallbackKey, setIsEditingFallbackKey] = useState(false)
  const [hiveFallbackApiKeyBusy, setHiveFallbackApiKeyBusy] = useState(false)
  const [hiveFallbackApiKeyError, setHiveFallbackApiKeyError] = useState<string | null>(null)
  const [hiveFallbackApiKeySaved, setHiveFallbackApiKeySaved] = useState(false)
  const [dailyBudgetDraft, setDailyBudgetDraft] = useState('')
  const [dailyBudgetBusy, setDailyBudgetBusy] = useState(false)
  const [dailyBudgetError, setDailyBudgetError] = useState<string | null>(null)
  const [hiveProviderSaved, setHiveProviderSaved] = useState(false)
  const [hiveApiKeySaved, setHiveApiKeySaved] = useState(false)
  const [dailyBudgetSaved, setDailyBudgetSaved] = useState(false)
  const effectiveHiveProvider = hiveProviderProfile.trim().toLowerCase() || 'rout'
  const hiveApiKeyConfigured = providerSummary?.hiveApiKeysConfigured?.[effectiveHiveProvider] === true
  const effectiveHiveFallbackProvider = hiveFallbackProviderProfile.trim().toLowerCase()
  const hiveFallbackApiKeyConfigured = effectiveHiveFallbackProvider.length > 0
    && providerSummary?.hiveFallbackApiKeysConfigured?.[effectiveHiveFallbackProvider] === true
  const [hivePrimaryLimitsDraft, setHivePrimaryLimitsDraft] = useState<HiveRequestLimitsDraft>({ rpm: 0, rph: null, rp4h: null, rpd: null })
  const [hivePrimaryLimitsEditedKey, setHivePrimaryLimitsEditedKey] = useState<string | null>(null)
  const [hiveFallbackLimitsDraft, setHiveFallbackLimitsDraft] = useState<HiveRequestLimitsDraft>({ rpm: 0, rph: null, rp4h: null, rpd: null })
  const primaryModelDraftChangeRef = useRef<string | null>(null)
  const fallbackModelDraftChangeRef = useRef<string | null>(null)
  const [hivePrimaryQuotaDraft, setHivePrimaryQuotaDraft] = useState('0')
  const [hiveFallbackQuotaDraft, setHiveFallbackQuotaDraft] = useState('0')
  const [hivePrimaryTokenMultiplierDraft, setHivePrimaryTokenMultiplierDraft] = useState('')
  const [hivePrimaryCacheMultiplierDraft, setHivePrimaryCacheMultiplierDraft] = useState('')
  const [hiveFallbackTokenMultiplierDraft, setHiveFallbackTokenMultiplierDraft] = useState('')
  const [hiveFallbackCacheMultiplierDraft, setHiveFallbackCacheMultiplierDraft] = useState('')
  const [hivePrimaryResetDraft, setHivePrimaryResetDraft] = useState<HiveResetScheduleDraft>({ enabled: false, resetTime: '00:00', utcOffsetHours: 0 })
  const [hiveFallbackResetDraft, setHiveFallbackResetDraft] = useState<HiveResetScheduleDraft>({ enabled: false, resetTime: '00:00', utcOffsetHours: 0 })
  const [hiveMaxContextDraft, setHiveMaxContextDraft] = useState('0')
  const [hiveRequestIntervalDraft, setHiveRequestIntervalDraft] = useState('0')
  const [hiveContextCompressionDraft, setHiveContextCompressionDraft] = useState('0')
  const [hiveLimitsBusy, setHiveLimitsBusy] = useState(false)
  const [hiveLimitsError, setHiveLimitsError] = useState<string | null>(null)
  const [hiveLimitsSaved, setHiveLimitsSaved] = useState(false)
  const [hiveParallelLimitDraft, setHiveParallelLimitDraft] = useState('0')
  const [hiveParallelLimitBusy, setHiveParallelLimitBusy] = useState(false)
  const [hiveParallelLimitError, setHiveParallelLimitError] = useState<string | null>(null)
  const [hiveParallelLimitSaved, setHiveParallelLimitSaved] = useState(false)
  const [proactiveEvolutionEnabled, setProactiveEvolutionEnabled] = useState(false)
  const [hiveReasoningEffort, setHiveReasoningEffort] = useState<'auto' | 'off' | 'low' | 'medium' | 'high' | 'xhigh' | 'max'>('auto')
  const [hiveReasoningBusy, setHiveReasoningBusy] = useState(false)
  const [proactiveEvolutionBusy, setProactiveEvolutionBusy] = useState(false)
  const [autonomyModePending, setAutonomyModePending] = useState<'run' | 'drain' | 'stop' | null>(null)
  const [proactiveEvolutionError, setProactiveEvolutionError] = useState<string | null>(null)
  const [hiveSettingsOpen, setHiveSettingsOpen] = useState(false)
  const [hiveBackendDraft, setHiveBackendDraft] = useState<HiveExecutionBackend>('model_gateway')
  const [hiveSettingsTab, setHiveSettingsTab] = useState<'projects' | 'providers' | 'limits'>('projects')
  const hiveSettingsTriggerRef = useRef<HTMLButtonElement>(null)
  const hiveSettingsDialogRef = useRef<HTMLElement>(null)
  const specialistNavigationBlocked = useCallback(() => Boolean(hiveSettingsDialogRef.current?.querySelector('[data-specialist-navigation-blocked="true"]')), [])
  const closeHiveSettings = useCallback(() => {
    if (specialistNavigationBlocked()) return
    setHiveSettingsOpen(false)
    requestAnimationFrame(() => hiveSettingsTriggerRef.current?.focus())
  }, [specialistNavigationBlocked])
  const [hiveChatOpen, setHiveChatOpen] = useState(false)
  useEffect(() => {
    if (!openChatRequested) return
    setHiveChatOpen(true)
    onChatRequestHandled?.()
  }, [openChatRequested, onChatRequestHandled])
  const [observedAt, setObservedAt] = useState<ReadonlyMap<string, string>>(() => new Map())
  const [observedAtMs, setObservedAtMs] = useState<ReadonlyMap<string, number>>(() => new Map())
  const logListRef = useRef<HTMLOListElement | null>(null)
  const [logsExportState, setLogsExportState] = useState<'idle' | 'saving' | 'saved' | 'failed'>('idle')
  const [logsCopyState, setLogsCopyState] = useState<'idle' | 'copied' | 'failed'>('idle')
  const logsCopyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const [chatDraft, setChatDraft] = useState('')
  const [sendingMessage, setSendingMessage] = useState(false)
  const [pendingTaskIds, setPendingTaskIds] = useState<ReadonlySet<string>>(() => new Set())
  const hiveChatComposerBusy = chatDraft.length > 0 || sendingMessage || pendingTaskIds.size > 0 || hiveSettingsOpen
  useEffect(() => { onComposerBusyChange?.(hiveChatComposerBusy) }, [hiveChatComposerBusy, onComposerBusyChange])
  const [typingWatchdogExpiredTaskIds, setTypingWatchdogExpiredTaskIds] = useState<ReadonlySet<string>>(() => new Set())
  const [localPrompts, setLocalPrompts] = useState<readonly HiveUserPrompt[]>([])
  const [historyPrompts, setHistoryPrompts] = useState<readonly HiveUserPrompt[]>([])
  const [hiveConversationLogEvents, setHiveConversationLogEvents] = useState<readonly ConversationEventProjection[]>([])
  const hiveConversationRef = useRef(createConversationProjection(HIVE_SYSTEM_CHAT_ID))
  const hiveSubscriptionRef = useRef<{ key: string; requestId: string } | null>(null)
  const hiveSeenPagesRef = useRef(new Set<string>())
  const hiveBackfillCursorRef = useRef<number | null>(null)

  const connected = CONNECTED_STATES.includes(connection)
  const [directHiveStateEvent, setDirectHiveStateEvent] = useState<{ readonly payload: string } | undefined>(undefined)
  const [directObservationEvent, setDirectObservationEvent] = useState<{ readonly payload: string } | undefined>(undefined)
  // Pause is decided by Core, not a possibly older/newer daemon projection.
  const coreHiveStateEvent = latest(events, 'hive_state.snapshot')
  const coreHiveState = useMemo(() => parseHiveState(coreHiveStateEvent), [coreHiveStateEvent])
  const hostSample = connected ? coreHiveState?.hostResources ?? null : null
  const [lastHostSample, setLastHostSample] = useState<HiveHostResourcesView | null>(null)
  useEffect(() => {
    if (!connected) {
      setLastHostSample(null)
      return
    }
    const now = Date.now()
    if (!hostSample || now < hostSample.observedAtMs || now - hostSample.observedAtMs > HIVE_HOST_MAX_AGE_MS) return
    if (![hostSample.cpu, hostSample.memoryAvailable, hostSample.storageFree, hostSample.gpu]
      .some((metric) => currentHiveHostPercent(metric, now) !== null)) return
    setLastHostSample((previous) => !previous || hostSample.observedAtMs > previous.observedAtMs ? hostSample : previous)
  }, [connected, hostSample])
  // Repaint on actual live or last-known expiry, without requesting a sensor sample.
  const [hostExpiryTick, setHostExpiryTick] = useState(0)
  useEffect(() => {
    if (!connected) return
    const now = Date.now()
    const expiries: number[] = []
    if (hostSample && hostSample.observedAtMs <= now && hostSample.observedAtMs + HIVE_HOST_MAX_AGE_MS >= now) {
      expiries.push(hostSample.observedAtMs + HIVE_HOST_MAX_AGE_MS)
      for (const metric of [hostSample.cpu, hostSample.memoryAvailable, hostSample.storageFree, hostSample.gpu]) {
        if (metric && metric.observedAtMs <= now && metric.expiresAtMs >= now) expiries.push(metric.expiresAtMs)
      }
    }
    if (lastHostSample && lastHostSample.observedAtMs <= now && lastHostSample.observedAtMs + HIVE_HOST_LAST_KNOWN_MS >= now) {
      expiries.push(lastHostSample.observedAtMs + HIVE_HOST_LAST_KNOWN_MS)
    }
    if (!expiries.length) return
    const timer = window.setTimeout(() => setHostExpiryTick((tick) => tick + 1), Math.min(...expiries) - now + 1)
    return () => window.clearTimeout(timer)
  }, [connected, hostSample, lastHostSample, hostExpiryTick])
  const hiveEventSource = directHiveStateEvent ?? coreHiveStateEvent
  const observationEventSource = directObservationEvent ?? latest(events, 'hive.observation_status')
  const hive = useMemo(() => parseHiveState(hiveEventSource), [hiveEventSource])
  const hiveProjects = hive?.projects ?? []
  const selectedHiveProject = useMemo(() => {
    if (hiveProjects.length === 0) return null
    return selectedHiveProjectId === null ? hiveProjects[0] ?? null : hiveProjects.find((item) => item.projectId === selectedHiveProjectId) ?? null
  }, [hiveProjects, selectedHiveProjectId])
  // Only Core can confirm the explicit admission control. Older snapshots
  // intentionally leave the secondary action unavailable.
  const autonomyOwner = coreHiveState ?? hive
  const autonomousAdmissionPaused = coreHiveState?.autonomousAdmissionPaused ?? null
  const autonomyModeSupported = autonomousAdmissionPaused !== null
  // The daemon can advertise the capability before the Core event arrives.
  // Permit only an explicit drain in that window; never infer resume or success.
  const drainSupported = autonomyModeSupported || typeof hive?.autonomousAdmissionPaused === 'boolean'
  // Backend settings are owned by Core; a daemon snapshot may lag a settings acknowledgement.
  const backendOwner = coreHiveState ?? hive
  const savedHiveBackend = {
    backend: backendOwner?.hiveExecutionBackend ?? 'model_gateway',
    model: backendOwner?.hiveCodexModel ?? null,
    effort: backendOwner?.hiveCodexReasoningEffort ?? null
  } as const
  const codexHiveActive = savedHiveBackend.backend === 'codex_cli'
  const hiveCodexAdmission = codexHiveActive ? hive?.hiveCodexStatus ?? backendOwner?.hiveCodexStatus ?? null : null
  const codexHiveSelected = hiveSettingsOpen && hiveBackendDraft === 'codex_cli'
  const hideHiveApiSettings = codexHiveActive || codexHiveSelected
  const hiveCodexView = useHiveCodexStatus(connected && (codexHiveActive || codexHiveSelected))
  useEffect(() => { setHiveBackendDraft(savedHiveBackend.backend) }, [savedHiveBackend.backend, hiveSettingsOpen])
  const hiveBackendResult = useMemo(() => events.find((event) => readHiveBackendResult(event) !== null), [events])
  const parallelLimitOwner = backendOwner?.limits.maxParallelSubagents != null ? backendOwner : hive
  const hiveParallelLimitFromSnapshot = parallelLimitOwner?.limits.maxParallelSubagents
  const projectParallelLimitEnforced = coreHiveState?.limits.parallelSubagentsScope === 'project'
  const projectOverridesSupported = coreHiveState?.projects.some((project) => project.maxParallelSubagents !== undefined) === true
  const codexBatchLimit = coreHiveState?.limits.codexCliBatchLimit ?? null
  const codexBatchReason = coreHiveState?.limits.codexCliBatchLimitReason ?? null
  const codexBatchLabel = codexBatchLimit === null ? translate('Codex CLI: предел пакета неизвестен')
    : `${translate('Codex CLI: один пакет — до')} ${codexBatchLimit}${codexBatchReason === 'adapter' ? ` (${translate('ограничение адаптера')})` : ''}`
  useEffect(() => {
    if (typeof hiveParallelLimitFromSnapshot === 'number') {
      setHiveParallelLimitDraft(String(hiveParallelLimitFromSnapshot))
    }
  }, [hiveParallelLimitFromSnapshot])
  const hasHiveSnapshot = hiveEventSource !== undefined
  const observationState = useMemo(() => parseHiveObservationState(observationEventSource), [observationEventSource])
  const providerWindows = useMemo((): string[] => {
    try {
      const payload = JSON.parse(observationEventSource?.payload ?? '{}') as Record<string, unknown>
      const models = payload['provider_limit_windows']
      if (!Array.isArray(models)) return []
      return models.flatMap((model: { model?: unknown; windows?: unknown }) => {
        if (typeof model.model !== 'string' || !Array.isArray(model.windows)) return []
        return model.windows.flatMap((window: { kind?: unknown; limit?: unknown; remaining?: unknown; reset_at_ms?: unknown; source?: unknown }) => {
          if (typeof window.kind !== 'string' || typeof window.limit !== 'number' || typeof window.remaining !== 'number') return []
          const reset = typeof window.reset_at_ms === 'number' ? new Date(window.reset_at_ms).toLocaleString() : '—'
          return [`${model.model} · ${window.kind.toUpperCase()} · ${window.remaining}/${window.limit} · ${reset} · ${window.source === 'provider' ? 'API' : '≈'}`]
        })
      })
    } catch { return [] }
  }, [observationEventSource])
  const hiveChatTaskIds = useMemo(
    () => new Set([...hiveConversationLogEvents, ...localPrompts.map((prompt) => ({ taskId: prompt.taskId }))]
      .map((item) => item.taskId)
      .filter(Boolean)),
    [hiveConversationLogEvents, localPrompts]
  )
  const watchedReposKey = hive ? hive.watchedRepositories.map((repository) => repository.path).join('\n') : ''
  useEffect(() => {
    if (!hive) return
    setWatchedRepositories(hive.watchedRepositories.map((repository) => repository.path))
  }, [watchedReposKey])
  useEffect(() => {
    if (!hive) return
    setProjectPermissions(hive.projectPermissions)
  }, [hive?.projectPermissions])
  useEffect(() => {
    if (!hive) return
    setHiveProviderProfile(hive.hiveProviderProfile ?? '')
  }, [hive?.hiveProviderProfile])
  useEffect(() => {
    if (!hive) return
    setHiveFallbackProviderProfile(hive.hiveFallbackProviderProfile ?? '')
  }, [hive?.hiveFallbackProviderProfile])
  const activeSnapshotPrimaryProfile = (hive?.hiveProviderProfile ?? '').trim().toLowerCase() || 'rout'
  const savedPrimaryProviderConfigBase: HiveProviderRouteSettingsView | null = hive
    ? (hive.hiveProviderConfigs[effectiveHiveProvider] ?? (effectiveHiveProvider === activeSnapshotPrimaryProfile
        ? {
            model: hive.hiveModel,
            limits: hive.hiveProviderLimits,
            dailyTokenQuota: hive.hiveDailyTokenQuota,
            quotaResetUtcMidnight: hive.hiveQuotaResetUtcMidnight,
            resetSchedule: hive.hiveResetSchedule,
            tokenQuotaConfigured: hive.hiveTokenQuotaConfigured
          }
        : null))
    : null
  const savedPrimaryProviderConfigKey = JSON.stringify(savedPrimaryProviderConfigBase)
  useEffect(() => {
    if (!hive) return
    const configuredModel = (
      savedPrimaryProviderConfigBase?.model
      ?? (effectiveHiveProvider === activeSnapshotPrimaryProfile ? hive.hiveModel : null)
      ?? ''
    ).trim()
    setHiveModelDraft(configuredModel)
    if ((effectiveHiveProvider === 'literouter' || effectiveHiveProvider === 'unorouter')) {
      setHiveTier(configuredModel.length === 0 || configuredModel.endsWith(':free') ? 'free' : 'paid')
    }
  }, [Boolean(hive), effectiveHiveProvider, savedPrimaryProviderConfigKey, hive?.hiveModel])
  const selectedPrimaryModel = hiveModelDraft.trim()
  const primaryLimitsDraftKey = JSON.stringify([effectiveHiveProvider, selectedPrimaryModel])
  const selectedPrimaryModelSettings = modelSettingsFor(savedPrimaryProviderConfigBase, selectedPrimaryModel)
  const savedPrimaryProviderConfig: HiveProviderRouteSettingsView | null = savedPrimaryProviderConfigBase
    ? {
        ...savedPrimaryProviderConfigBase,
        ...(selectedPrimaryModelSettings ?? (hive?.hiveLimitSettingsByModel
          ? {}
          : {
              limits: savedPrimaryProviderConfigBase.limits,
              dailyTokenQuota: savedPrimaryProviderConfigBase.dailyTokenQuota,
              quotaResetUtcMidnight: savedPrimaryProviderConfigBase.quotaResetUtcMidnight,
              resetSchedule: savedPrimaryProviderConfigBase.resetSchedule,
              tokenQuotaConfigured: savedPrimaryProviderConfigBase.tokenQuotaConfigured
            }))
      }
    : null
  const selectedPrimaryConfigKey = JSON.stringify({
    provider: effectiveHiveProvider,
    model: selectedPrimaryModel,
    config: savedPrimaryProviderConfig
  })
  const primaryLimitsEditorDraft = hivePrimaryLimitsEditedKey === primaryLimitsDraftKey
    ? hivePrimaryLimitsDraft
    : hiveLimitsDraftFromStored(savedPrimaryProviderConfig?.limits ?? { rpm: 0, rph: 0, rp4h: 0, rpd: 0 })
  useEffect(() => {
    if (!hive) return
    if (primaryModelDraftChangeRef.current !== null) {
      primaryModelDraftChangeRef.current = null
      return
    }
    setHivePrimaryLimitsDraft(
      hiveLimitsDraftFromStored(savedPrimaryProviderConfig?.limits ?? { rpm: 0, rph: 0, rp4h: 0, rpd: 0 })
    )
    setHivePrimaryQuotaDraft(
      String(savedPrimaryProviderConfig?.tokenQuotaConfigured ? savedPrimaryProviderConfig.dailyTokenQuota : 0)
    )
    setHivePrimaryResetDraft(
      hiveResetDraftFromStored(
        savedPrimaryProviderConfig?.resetSchedule ?? { enabled: false, time_minutes: 0, utc_offset_hours: 0 }
      )
    )
    const primaryWeightKey = selectedPrimaryModel || '*'
    const primaryWeights = savedPrimaryProviderConfig?.modelTokenWeights?.[primaryWeightKey]
    setHivePrimaryTokenMultiplierDraft(
      primaryWeights && primaryWeights.token_multiplier !== 1 ? String(primaryWeights.token_multiplier) : ''
    )
    setHivePrimaryCacheMultiplierDraft(
      primaryWeights && primaryWeights.cache_token_multiplier !== 1 ? String(primaryWeights.cache_token_multiplier) : ''
    )
  }, [Boolean(hive), selectedPrimaryConfigKey])
  const activeSnapshotFallbackProfile = (hive?.hiveFallbackProviderProfile ?? '').trim().toLowerCase()
  const savedFallbackProviderConfigBase: HiveProviderRouteSettingsView | null = hive && effectiveHiveFallbackProvider.length > 0
    ? (hive.hiveFallbackProviderConfigs[effectiveHiveFallbackProvider] ?? (effectiveHiveFallbackProvider === activeSnapshotFallbackProfile
        ? {
            model: hive.hiveFallbackModel,
            limits: hive.hiveFallbackProviderLimits,
            dailyTokenQuota: hive.hiveFallbackDailyTokenQuota,
            quotaResetUtcMidnight: hive.hiveFallbackQuotaResetUtcMidnight,
            resetSchedule: hive.hiveFallbackResetSchedule,
            tokenQuotaConfigured: hive.hiveFallbackTokenQuotaConfigured
          }
        : null))
    : null
  const savedFallbackProviderConfigKey = JSON.stringify(savedFallbackProviderConfigBase)
  useEffect(() => {
    if (!hive) return
    const configuredModel = (
      savedFallbackProviderConfigBase?.model
      ?? (effectiveHiveFallbackProvider === activeSnapshotFallbackProfile ? hive.hiveFallbackModel : null)
      ?? ''
    ).trim()
    setHiveFallbackModelDraft(configuredModel)
    if ((effectiveHiveFallbackProvider === 'literouter' || effectiveHiveFallbackProvider === 'unorouter')) {
      setHiveFallbackTier(configuredModel.length === 0 || configuredModel.endsWith(':free') ? 'free' : 'paid')
    }
  }, [Boolean(hive), effectiveHiveFallbackProvider, savedFallbackProviderConfigKey, hive?.hiveFallbackModel])
  const selectedFallbackModel = hiveFallbackModelDraft.trim()
  const selectedFallbackModelSettings = modelSettingsFor(savedFallbackProviderConfigBase, selectedFallbackModel)
  const savedFallbackProviderConfig: HiveProviderRouteSettingsView | null = savedFallbackProviderConfigBase
    ? {
        ...savedFallbackProviderConfigBase,
        ...(selectedFallbackModelSettings ?? (hive?.hiveLimitSettingsByModel
          ? {}
          : {
              limits: savedFallbackProviderConfigBase.limits,
              dailyTokenQuota: savedFallbackProviderConfigBase.dailyTokenQuota,
              quotaResetUtcMidnight: savedFallbackProviderConfigBase.quotaResetUtcMidnight,
              resetSchedule: savedFallbackProviderConfigBase.resetSchedule,
              tokenQuotaConfigured: savedFallbackProviderConfigBase.tokenQuotaConfigured
            }))
      }
    : null
  const selectedFallbackConfigKey = JSON.stringify({
    provider: effectiveHiveFallbackProvider,
    model: selectedFallbackModel,
    config: savedFallbackProviderConfig
  })
  useEffect(() => {
    if (!hive) return
    if (fallbackModelDraftChangeRef.current !== null) {
      fallbackModelDraftChangeRef.current = null
      return
    }
    setHiveFallbackLimitsDraft(
      hiveLimitsDraftFromStored(savedFallbackProviderConfig?.limits ?? { rpm: 0, rph: 0, rp4h: 0, rpd: 0 })
    )
    setHiveFallbackQuotaDraft(
      String(savedFallbackProviderConfig?.tokenQuotaConfigured ? savedFallbackProviderConfig.dailyTokenQuota : 0)
    )
    setHiveFallbackResetDraft(
      hiveResetDraftFromStored(
        savedFallbackProviderConfig?.resetSchedule ?? { enabled: false, time_minutes: 0, utc_offset_hours: 0 }
      )
    )
    const fallbackWeightKey = selectedFallbackModel || '*'
    const fallbackWeights = savedFallbackProviderConfig?.modelTokenWeights?.[fallbackWeightKey]
    setHiveFallbackTokenMultiplierDraft(
      fallbackWeights && fallbackWeights.token_multiplier !== 1 ? String(fallbackWeights.token_multiplier) : ''
    )
    setHiveFallbackCacheMultiplierDraft(
      fallbackWeights && fallbackWeights.cache_token_multiplier !== 1 ? String(fallbackWeights.cache_token_multiplier) : ''
    )
  }, [Boolean(hive), selectedFallbackConfigKey])
  const loadHiveCatalog = useCallback((): void => {
    if (!api || !connected || !hiveSettingsOpen || hideHiveApiSettings) return
    setHiveCatalogModels([])
    setHiveCatalogError(null)
    setHiveCatalogLoading(true)
    const trimmedProfile = hiveProviderProfile.trim()
    const profileArg = (trimmedProfile === 'literouter' || trimmedProfile === 'unorouter')
      ? `${trimmedProfile}:${hiveTier}`
      : trimmedProfile
    void api.invoke('core.listModelCatalog', {
      mode: 'hive_catalog',
      ...(profileArg ? { profile: profileArg } : {})
    }).then((outcome) => {
      if (!outcome.ok) setHiveCatalogError('Не удалось получить каталог моделей.')
    }).catch(() => {
      setHiveCatalogError('Не удалось получить каталог моделей.')
    }).finally(() => setHiveCatalogLoading(false))
  }, [api, connected, hiveProviderProfile, hiveTier, hiveSettingsOpen, hideHiveApiSettings])
  useEffect(() => {
    loadHiveCatalog()
  }, [loadHiveCatalog])
  const loadHiveFallbackCatalog = useCallback(async (): Promise<void> => {
    if (!api || !connected || !hiveSettingsOpen || hideHiveApiSettings) return
    const trimmedProfile = hiveFallbackProviderProfile.trim()
    if (!trimmedProfile) {
      setHiveFallbackCatalogModels([])
      setHiveFallbackCatalogError(null)
      setHiveFallbackCatalogLoading(false)
      return
    }
    setHiveFallbackCatalogModels([])
    setHiveFallbackCatalogError(null)
    setHiveFallbackCatalogLoading(true)
    const profileArg = (trimmedProfile === 'literouter' || trimmedProfile === 'unorouter')
      ? `${trimmedProfile}:${hiveFallbackTier}`
      : trimmedProfile
    try {
      const outcome = await api.invoke('core.listModelCatalog', {
        mode: 'hive_fallback_catalog',
        profile: profileArg
      })
      if (!outcome.ok) setHiveFallbackCatalogError('Не удалось получить каталог моделей.')
    } catch {
      setHiveFallbackCatalogError('Не удалось получить каталог моделей.')
    } finally {
      setHiveFallbackCatalogLoading(false)
    }
  }, [api, connected, hiveFallbackProviderProfile, hiveFallbackTier, hiveSettingsOpen, hideHiveApiSettings])
  useEffect(() => {
    void loadHiveFallbackCatalog()
  }, [loadHiveFallbackCatalog])
  const hiveModelCatalogEvent = latest(events, 'hive.model.catalog')
  useEffect(() => {
    if (!hiveSettingsOpen || !hiveModelCatalogEvent) return
    try {
      const parsed = JSON.parse(hiveModelCatalogEvent.payload) as { profile?: unknown; tier?: unknown; models?: unknown; error?: unknown }
      const trimmedProfile = hiveProviderProfile.trim()
      if (trimmedProfile.length > 0 && typeof parsed.profile === 'string' && parsed.profile.trim().length > 0 && parsed.profile.trim() !== trimmedProfile) {
        return
      }
      if ((trimmedProfile === 'literouter' || trimmedProfile === 'unorouter') && typeof parsed.tier === 'string' && parsed.tier !== hiveTier) {
        return
      }
      setHiveCatalogLoading(false)
      if (Array.isArray(parsed.models)) {
        let models = parsed.models.filter((item): item is string => typeof item === 'string' && item.trim().length > 0)
        if ((trimmedProfile === 'literouter' || trimmedProfile === 'unorouter')) {
          models = models.filter((modelId) => (hiveTier === 'free' ? modelId.endsWith(':free') : !modelId.endsWith(':free')))
        }
        setHiveCatalogModels([...new Set(models)])
      }
      const errorCode = safeCatalogErrorCode(parsed.error)
      setHiveCatalogError(errorCode ? catalogErrorMessage(errorCode) : null)
    } catch {
      // Ignore malformed catalog payload
    }
  }, [hiveModelCatalogEvent, hiveProviderProfile, hiveTier, hiveSettingsOpen])
  const hiveFallbackModelCatalogEvent = latest(events, 'hive.fallback_model.catalog')
  useEffect(() => {
    const trimmedProfile = hiveFallbackProviderProfile.trim()
    if (!trimmedProfile || !hiveFallbackModelCatalogEvent) return
    try {
      const parsed = JSON.parse(hiveFallbackModelCatalogEvent.payload) as { profile?: unknown; tier?: unknown; models?: unknown; error?: unknown }
      if (typeof parsed.profile === 'string' && parsed.profile.trim().length > 0 && parsed.profile.trim() !== trimmedProfile) {
        return
      }
      if ((trimmedProfile === 'literouter' || trimmedProfile === 'unorouter') && typeof parsed.tier === 'string' && parsed.tier !== hiveFallbackTier) {
        return
      }
      setHiveFallbackCatalogLoading(false)
      if (Array.isArray(parsed.models)) {
        let models = parsed.models.filter((item): item is string => typeof item === 'string' && item.trim().length > 0)
        if ((trimmedProfile === 'literouter' || trimmedProfile === 'unorouter')) {
          models = models.filter((modelId) => (hiveFallbackTier === 'free' ? modelId.endsWith(':free') : !modelId.endsWith(':free')))
        }
        setHiveFallbackCatalogModels([...new Set(models)])
      }
      const errorCode = safeCatalogErrorCode(parsed.error)
      setHiveFallbackCatalogError(errorCode ? catalogErrorMessage(errorCode) : null)
    } catch {
      // Ignore malformed catalog payload
    }
  }, [hiveFallbackModelCatalogEvent, hiveFallbackProviderProfile, hiveFallbackTier])
  useEffect(() => {
    if (!hive) return
    setDailyBudgetDraft(String(hive.dailyBudgetUsd))
  }, [hive?.dailyBudgetUsd])
  useEffect(() => {
    if (!hive) return
    setProactiveEvolutionEnabled(autonomyOwner?.proactiveEvolutionEnabled ?? hive.proactiveEvolutionEnabled)
    setHiveReasoningEffort(hive.hiveReasoningEffort)
    setHiveMaxContextDraft(String(hive.hiveMaxContextTokens ?? 0))
    setHiveContextCompressionDraft(String(hive.hiveContextCompressionTokens ?? 0))
  }, [hive?.hiveContextCompressionTokens, hive?.hiveMaxContextTokens, hive?.hiveReasoningEffort, autonomyOwner?.proactiveEvolutionEnabled])
  useEffect(() => {
    if (hive) setHiveRequestIntervalDraft(String(hive.hiveRequestIntervalMs))
  }, [hive?.hiveRequestIntervalMs])
  const hiveSettingsResult = latest(events, 'hive_settings.saved')
  useEffect(() => {
    if (!hiveSettingsResult) return
    try {
      const result = JSON.parse(hiveSettingsResult.payload) as {
        accepted?: boolean
        setting_key?: string
        watched_repositories?: readonly string[]
        hive_state_snapshot?: Record<string, unknown>
        hive_provider_profile?: string | null
        hive_model?: string | null
        hive_fallback_provider_profile?: string | null
        hive_fallback_model?: string | null
        daily_budget_usd?: number | null
        proactive_evolution_enabled?: boolean
        hive_reasoning_effort?: string | null
        hive_max_context_tokens?: number | null
        hive_context_compression_tokens?: number | null
        max_parallel_subagents?: number
        error_code?: string
      }
      if (result.setting_key === 'max_parallel_subagents') {
        setHiveParallelLimitBusy(false)
        setHiveParallelLimitSaved(result.accepted === true)
        setHiveParallelLimitError(result.accepted ? null : (result.error_code || 'Core отклонил лимит одновременных агентов.'))
        if (result.accepted && typeof result.max_parallel_subagents === 'number') {
          setHiveParallelLimitDraft(String(result.max_parallel_subagents))
        }
        return
      }
      if (result.setting_key === 'hive_request_limits') {
        setHiveLimitsBusy(false)
        setHiveLimitsSaved(result.accepted === true)
        setHiveLimitsError(result.accepted ? null : (result.error_code || 'Core отклонил лимиты Улья.'))
        return
      }
      if (result.setting_key === 'watched_repositories') {
        if (Array.isArray(result.watched_repositories)) {
          setWatchedRepositories(result.watched_repositories)
        }
        if (result.accepted && result.hive_state_snapshot) {
          setDirectHiveStateEvent({ payload: JSON.stringify(result.hive_state_snapshot) })
        }
        setWatchedReposError(result.accepted ? null : (result.error_code || 'Не удалось обновить список проектов.'))
        return
      }
      if (result.setting_key === 'hive_provider_profile') {
        if (result.accepted) {
          setHiveProviderProfile(result.hive_provider_profile ?? '')
          setHiveProviderError(null)
        } else {
          setHiveProviderError(result.error_code || 'Не удалось сохранить провайдера Улья.')
        }
        return
      }
      if (result.setting_key === 'hive_model') {
        if (result.accepted) {
          setHiveModelDraft(result.hive_model ?? '')
          setHiveProviderError(null)
        } else {
          setHiveProviderError(result.error_code || 'Не удалось сохранить модель Улья.')
        }
        return
      }
      if (result.setting_key === 'hive_fallback_provider_profile') {
        if (result.accepted) {
          setHiveFallbackProviderProfile(result.hive_fallback_provider_profile ?? '')
          setHiveFallbackProviderError(null)
        } else {
          setHiveFallbackProviderError(result.error_code || 'Не удалось сохранить резервного провайдера Улья.')
        }
        return
      }
      if (result.setting_key === 'hive_fallback_model') {
        if (result.accepted) {
          setHiveFallbackModelDraft(result.hive_fallback_model ?? '')
          setHiveFallbackProviderError(null)
        } else {
          setHiveFallbackProviderError(result.error_code || 'Не удалось сохранить резервную модель Улья.')
        }
        return
      }
      if (result.setting_key === 'hive_autonomy_mode') {
        if (result.accepted !== true) {
          setAutonomyModePending(null)
          setProactiveEvolutionBusy(false)
          setProactiveEvolutionError('Не удалось изменить режим автономности. Обновите состояние и повторите.')
        }
        // A successful ACK alone is not the authoritative admission snapshot.
        return
      }
      if (result.setting_key === 'proactive_evolution_enabled') {
        if (typeof result.proactive_evolution_enabled === 'boolean') {
          setProactiveEvolutionEnabled(result.proactive_evolution_enabled)
        }
        setProactiveEvolutionError(result.accepted ? null : (result.error_code || 'Не удалось сохранить настройку.'))
        return
      }
      if (result.setting_key === 'hive_reasoning_effort') {
        const nextEffort = result.hive_reasoning_effort
        setHiveReasoningEffort(
          nextEffort === 'off' || nextEffort === 'low' || nextEffort === 'medium' || nextEffort === 'high' || nextEffort === 'xhigh' || nextEffort === 'max'
            ? nextEffort
            : 'auto'
        )
        setProactiveEvolutionError(result.accepted ? null : (result.error_code || 'Не удалось сохранить уровень рассуждений.'))
        return
      }
      if (result.setting_key === 'hive_max_context_tokens') {
        if (result.accepted) {
          setHiveMaxContextDraft(String(result.hive_max_context_tokens ?? 0))
        } else {
          setHiveLimitsBusy(false)
          setHiveLimitsError(result.error_code || 'Core отклонил размер контекста Улья.')
        }
        return
      }
      if (result.setting_key === 'hive_context_compression_tokens') {
        if (result.accepted) {
          setHiveContextCompressionDraft(String(result.hive_context_compression_tokens ?? 0))
        } else {
          setHiveLimitsBusy(false)
          setHiveLimitsError(result.error_code || 'Core отклонил порог сжатия контекста Улья.')
        }
        return
      }
      if (typeof result.daily_budget_usd === 'number' && Number.isFinite(result.daily_budget_usd)) {
        if (result.accepted) {
          setDailyBudgetDraft(String(result.daily_budget_usd))
          setDailyBudgetError(null)
        } else {
          setDailyBudgetError(result.error_code || 'Дневной лимит отклонён Core.')
        }
      }
    } catch {
      // Некорректный JSON ответа настройки: конкретные обработчики выше уже
      // показали ошибку своего поля, дублировать её здесь нечем.
    }
  }, [hiveSettingsResult])

  // Метка времени ставится в момент, когда оболочка получила событие: Core не
  // публикует wall-clock для каждого события, а выдумывать время нельзя.
  useEffect(() => {
    setObservedAt((current) => {
      let next = new Map(current)
      if (next.size > 2000) {
        next = new Map()
        for (const event of events) {
          const key = coreEventKey(event)
          const seen = current.get(key)
          if (seen) next.set(key, seen)
        }
      }
      let changed = next.size !== current.size
      for (const event of events) {
        const key = coreEventKey(event)
        if (next.has(key)) continue
        next.set(key, new Date().toLocaleTimeString('ru-RU', { hour12: false }))
        changed = true
      }
      return changed ? next : current
    })
    setObservedAtMs((current) => {
      let next = new Map(current)
      if (next.size > 2000) {
        next = new Map()
        for (const event of events) {
          const key = coreEventKey(event)
          const seen = current.get(key)
          if (seen !== undefined) next.set(key, seen)
        }
      }
      let changed = next.size !== current.size
      let receivedAt = Date.now()
      for (const event of events) {
        const key = coreEventKey(event)
        if (next.has(key)) continue
        // Keep same-millisecond arrivals ordered by the order in which the
        // shell received them; Date.now() alone is too coarse for a burst.
        next.set(key, receivedAt++)
        changed = true
      }
      return changed ? next : current
    })
  }, [events])

  const requestSnapshot = useCallback((coreRequested = false): void => {
    if (!api) return
    void api
      .invoke('hive.getState', {})
      .then((outcome) => {
        if (outcome.ok && outcome.value.available) {
          setDirectHiveStateEvent({
            payload: JSON.stringify(outcome.value.snapshot)
          })
          return
        }
        if (!coreRequested) return api.invoke('core.getHiveState', {}).catch(() => undefined)
      })
      .catch(() => {
        if (!coreRequested) return api.invoke('core.getHiveState', {}).catch(() => undefined)
      })
    void api
      .invoke('hive.getObservationStatus', {})
      .then((outcome) => {
        if (outcome.ok && outcome.value.available) {
          setDirectObservationEvent({
            payload: JSON.stringify(outcome.value.snapshot)
          })
          return
        }
        return api.invoke('core.getHiveObservationStatus', {}).catch(() => undefined)
      })
      .catch(() => api.invoke('core.getHiveObservationStatus', {}).catch(() => undefined))
  }, [api])

  const requestBackendSnapshot = useCallback((): void => {
    if (api) void api.invoke('core.getHiveState', {}).catch(() => undefined)
    requestSnapshot(true)
  }, [api, requestSnapshot])

  useEffect(() => {
    if (!autonomyModePending || !hiveSettingsResult) return
    const saved = eventBody(hiveSettingsResult)
    if (saved['setting_key'] === 'hive_autonomy_mode' && saved['accepted'] === true) requestBackendSnapshot()
  }, [autonomyModePending, hiveSettingsResult, requestBackendSnapshot])

  useEffect(() => {
    if (!autonomyModePending) return
    const enabled = coreHiveState?.proactiveEvolutionEnabled
    const admissionPaused = coreHiveState?.autonomousAdmissionPaused
    const confirmed = autonomyModePending === 'run' ? enabled === true && admissionPaused === false
      : autonomyModePending === 'drain' ? enabled === true && admissionPaused === true
        : enabled === false && admissionPaused === false
    if (confirmed) {
      setAutonomyModePending(null)
      setProactiveEvolutionBusy(false)
      return
    }
    const timer = window.setTimeout(() => {
      setAutonomyModePending(null)
      setProactiveEvolutionBusy(false)
      setProactiveEvolutionError('Core не подтвердил режим автономности.')
      requestBackendSnapshot()
    }, 10_000)
    return () => window.clearTimeout(timer)
  }, [autonomyModePending, coreHiveState?.proactiveEvolutionEnabled, coreHiveState?.autonomousAdmissionPaused, requestBackendSnapshot])

  // Snapshot polling uses a fixed read-only interval. Autonomous observation
  // runs independently inside Core/daemon.
  useEffect(() => {
    if (!api || !connected) return
    requestBackendSnapshot()
    // The daemon projection can be available while an external signed client
    // changes Core-owned autonomy. Refresh the authoritative snapshot as well.
    const timer = window.setInterval(requestBackendSnapshot, HIVE_REFRESH_INTERVAL_MS)
    return () => window.clearInterval(timer)
  }, [api, connected, requestBackendSnapshot])

  // Мир Улья (города/кластеры/dispatch-пульсы) синхронизируется дельтами
  // напрямую у evohime-hive-daemon: демонирующий клиент сам деградирует
  // любой сбой до available:false.
  const [liveWorld, setHoneycombWorld] = useState<import('@shared/hive-city-map').HoneycombWorldState | null>(null)
  const honeycombWorld = simulation?.world ?? liveWorld
  const honeycombWorldRef = useRef<import('@shared/hive-city-map').HoneycombWorldState | null>(null)
  const [projectCityMapSnapshot, setProjectCityMapSnapshot] = useState<HiveCityMapSnapshot | null>(null)
  const projectCityMapSnapshotRef = useRef<HiveCityMapSnapshot | null>(null)
  const [projectCityMapUnavailable, setProjectCityMapUnavailable] = useState(false)
  const projectCityMapInFlightRef = useRef(false)
  const requestProjectCityMap = useCallback((): void => {
    if (!api || projectCityMapInFlightRef.current) return
    projectCityMapInFlightRef.current = true
    void api.invoke('hive.getCityMap', {}).then((outcome) => {
      if (outcome.ok && outcome.value.available) {
        const nextSnapshot = outcome.value.snapshot
        if (projectCityMapSnapshotRef.current?.revision_hash !== nextSnapshot.revision_hash) {
          projectCityMapSnapshotRef.current = nextSnapshot
          setProjectCityMapSnapshot(nextSnapshot)
        }
        setProjectCityMapUnavailable(false)
      } else if (projectCityMapSnapshotRef.current === null) {
        setProjectCityMapUnavailable(true)
      }
    }).catch(() => {
      if (projectCityMapSnapshotRef.current === null) setProjectCityMapUnavailable(true)
    }).finally(() => {
      projectCityMapInFlightRef.current = false
    })
  }, [api])
  useEffect(() => {
    if (!api || !connected) return
    requestProjectCityMap()
    const timer = window.setInterval(requestProjectCityMap, HIVE_REFRESH_INTERVAL_MS)
    return () => window.clearInterval(timer)
  }, [api, connected, requestProjectCityMap])
  const cityMapInFlightRef = useRef(false)
  const requestCityMap = useCallback((): void => {
    if (!api || cityMapInFlightRef.current) return
    cityMapInFlightRef.current = true
    const currentWorld = honeycombWorldRef.current
    if (currentWorld !== null) {
      const refreshFullWorld = (): Promise<void> => api
        .invoke('hive.getHoneycombWorld', {})
        .then((full) => {
          if (full.ok && full.value.available) {
            honeycombWorldRef.current = full.value.world
            setHoneycombWorld(full.value.world)
          }
        })
        .catch(() => undefined)
      void api
        .invoke('hive.getHoneycombDelta', { fromRevision: currentWorld.revision })
        .then(async (outcome) => {
          if (!outcome.ok || !outcome.value.available) {
            await refreshFullWorld()
            return
          }
          const delta = outcome.value.delta
          if (delta.requiresFullResync) {
            await refreshFullWorld()
            return
          }
          if (delta.events.length > 0 || delta.toRevision !== currentWorld.revision) {
            const { applyHoneycombDelta } = await import('@shared/hive-city-map')
            const updated = applyHoneycombDelta(currentWorld, delta)
            honeycombWorldRef.current = updated
            setHoneycombWorld(updated)
          }
        })
        .catch(() => refreshFullWorld())
        .finally(() => {
          cityMapInFlightRef.current = false
        })
    } else {
      void api
        .invoke('hive.getHoneycombWorld', {})
        .then((outcome) => {
          if (outcome.ok && outcome.value.available) {
            honeycombWorldRef.current = outcome.value.world
            setHoneycombWorld(outcome.value.world)
          }
        })
        .catch(() => undefined)
        .finally(() => {
          cityMapInFlightRef.current = false
        })
    }
  }, [api])

  // Burst после изменений рабочей папки/списка проектов: пока revision_hash
  // не сменится (или 12 тиков по 500 ms), перечитываем карту чаще обычного.
  // Перезапуск заменяет прежний burst — параллельных интервалов не бывает.
  const cityMapBurstTimerRef = useRef<number | null>(null)
  const startCityMapBurst = useCallback((): void => {
    if (cityMapBurstTimerRef.current !== null) {
      window.clearInterval(cityMapBurstTimerRef.current)
    }
    let ticks = 0
    cityMapBurstTimerRef.current = window.setInterval(() => {
      requestCityMap()
      ticks += 1
      if (ticks >= 12) {
        if (cityMapBurstTimerRef.current !== null) {
          window.clearInterval(cityMapBurstTimerRef.current)
          cityMapBurstTimerRef.current = null
        }
      }
    }, 500)
  }, [requestCityMap])

  useEffect(() => {
    return () => {
      if (cityMapBurstTimerRef.current !== null) {
        window.clearInterval(cityMapBurstTimerRef.current)
        cityMapBurstTimerRef.current = null
      }
    }
  }, [])

  useEffect(() => {
    if (!api || !connected) return
    requestCityMap()
    const timer = window.setInterval(requestCityMap, HIVE_REFRESH_INTERVAL_MS)
    return () => window.clearInterval(timer)
  }, [api, connected, requestCityMap])

  useEffect(() => {
    if (!api) {
      setHistoryPrompts([])
      return
    }
    let cancelled = false
    void api.invoke('chat.open', { chatId: HIVE_SYSTEM_CHAT_ID }).then((outcome) => {
      if (cancelled || !outcome.ok || !outcome.value) return
      const loaded = outcome.value.messages.map((message, index) => ({
        taskId: message.taskId,
        text: message.prompt,
        sequenceHint: index + 1
      }))
      setHistoryPrompts(loaded)
    }).catch(() => undefined)
    return () => {
      cancelled = true
    }
  }, [api])

  useEffect(() => {
    hiveSeenPagesRef.current.clear()
    hiveBackfillCursorRef.current = null
    if (!api || !connected) return

    const requestHistory = (): void => {
      void api.invoke('core.getConversationEvents', {
        conversationId: HIVE_SYSTEM_CHAT_ID,
        limit: 200
      })
    }
    requestHistory()
    return () => {
      hiveSubscriptionRef.current = null
    }
  }, [api, connected])

  useEffect(() => {
    if (!api || !connected) return
    const subscriptionKey = `${HIVE_SYSTEM_CHAT_ID}:${connection}`
    if (hiveSubscriptionRef.current?.key === subscriptionKey) return
    const current = hiveConversationRef.current
    const afterSequence = current.sync.state === 'gap'
      ? current.lastSequence
      : current.sync.state === 'cursor-expired'
        ? Math.max(0, current.sync.earliestAvailableSequence - 1)
        : current.lastSequence
    const requestId = `${subscriptionKey}:${Date.now()}`
    hiveSubscriptionRef.current = { key: subscriptionKey, requestId }
    void api.invoke('core.subscribeConversationEvents', {
      conversationId: HIVE_SYSTEM_CHAT_ID,
      afterSequence,
      limit: 200
    }).then((outcome) => {
      if (!outcome.ok && hiveSubscriptionRef.current?.requestId === requestId) {
        hiveSubscriptionRef.current = null
      }
    }).catch(() => {
      if (hiveSubscriptionRef.current?.requestId === requestId) {
        hiveSubscriptionRef.current = null
      }
    })
  }, [api, connected, connection])

  useEffect(() => {
    const pages: NonNullable<CoreEvent['conversationEventLog']>[] = []
    for (const event of events) {
      const page = event.conversationEventLog
      if (page?.conversationId !== HIVE_SYSTEM_CHAT_ID) continue
      const key = event.sequenceId === 0
        ? `${event.coreInstanceId ?? 'legacy'}:${event.sessionEpoch ?? 0}:${page.operation}:${page.conversationId}:${page.errorCode}:${page.events.map((item) => `${item.sequence}:${item.eventId}`).join(',')}`
        : `${event.coreInstanceId ?? 'legacy'}:${event.sessionEpoch ?? 0}:${event.sequenceId}:${page.operation}:${page.oldestSequence}:${page.newestSequence}`
      if (hiveSeenPagesRef.current.has(key)) continue
      hiveSeenPagesRef.current.add(key)
      if (hiveSeenPagesRef.current.size > 1000) {
        const oldest = hiveSeenPagesRef.current.values().next().value
        if (oldest) hiveSeenPagesRef.current.delete(oldest)
      }
      pages.push(page)
    }
    if (pages.length === 0) return

    let next = hiveConversationRef.current
    let acceptError = ''
    for (const page of [...pages].reverse()) {
      if (page.errorCode === 'cursor_expired') {
        next = { ...next, sync: { state: 'cursor-expired', earliestAvailableSequence: page.earliestAvailableSequence } }
        continue
      }
      if (page.operation === 'accept' && page.errorCode !== '') {
        acceptError = page.errorCode
        continue
      }
      if (page.errorCode !== '') continue
      if (next.sync.state === 'cursor-expired' && page.events[0]?.sequence === page.earliestAvailableSequence) {
        next = resumeAtRetainedBoundary(next, page.earliestAvailableSequence)
      }
      const known = conversationEvents(next)
      const olderPage = known.length > 0 && page.events.length > 0
        && page.events.every((item) => item.sequence < (known[0]?.sequence ?? Number.MAX_SAFE_INTEGER))
      if (olderPage) {
        next = prependConversationEvents(next, page.events)
      } else if (page.operation === 'live' || page.operation === 'subscribed') {
        next = applyConversationEvents(next, page.events)
      } else if (!next.historyReady) {
        next = applyInitialConversationHistory(next, page.events)
      } else {
        next = applyConversationEvents(next, page.events)
      }
    }
    if (next.sync.state === 'gap') {
      void api?.invoke('core.getConversationEvents', {
        conversationId: HIVE_SYSTEM_CHAT_ID,
        afterSequence: next.lastSequence,
        limit: 200
      })
    }
    if (acceptError !== '') {
      // A rejected `startTask` never reaches the task stream, so it cannot
      // produce a terminal event; without this the indicator would stay on.
      const started = new Set(conversationEvents(next).map((item) => item.taskId))
      setPendingTaskIds((current) => {
        const remaining = [...current].filter((taskId) => started.has(taskId))
        return remaining.length === current.size ? current : new Set(remaining)
      })
      setCommandError(hiveAcceptErrorMessage(acceptError))
    }
    if (next === hiveConversationRef.current) return
    hiveConversationRef.current = next
    setHiveConversationLogEvents(conversationEvents(next))
  }, [api, events])

  // Core's durable conversation API enforces 200 rows per page. Backfill
  // older retained pages for diagnostics without moving the live cursor.
  useEffect(() => {
    if (!api || !connected || hiveConversationLogEvents.length < 200 ||
      hiveConversationLogEvents.length >= HIVE_LOGS_EXPORT_LIMIT) return
    const beforeSequence = hiveConversationLogEvents[0]?.sequence
    if (!beforeSequence || beforeSequence <= 1 || hiveBackfillCursorRef.current === beforeSequence) return
    hiveBackfillCursorRef.current = beforeSequence
    void api.invoke('core.getConversationEvents', {
      conversationId: HIVE_SYSTEM_CHAT_ID, beforeSequence, limit: 200
    }).catch(() => undefined)
  }, [api, connected, hiveConversationLogEvents])

  useEffect(() => {
    if (pendingTaskIds.size === 0) return
    const terminalTypes = new Set(['task.completed', 'task.failed', 'task.stopped'])
    const chatEvents = projectHiveChatEvents(hiveConversationLogEvents)
    setPendingTaskIds((current) => {
      let changed = false
      const next = new Set(current)
      for (const taskId of current) {
        if (chatEvents.some((event) => event.taskId === taskId && terminalTypes.has(event.eventType))) {
          next.delete(taskId)
          changed = true
        }
      }
      return changed ? next : current
    })
  }, [hiveConversationLogEvents, pendingTaskIds.size])

  const hiveEvents = useMemo(
    () => [
      ...projectHiveChatEvents(hiveConversationLogEvents),
        ...events.filter((event) => event.eventType === 'hive_state.snapshot'
          || event.eventType.startsWith('hive.')
          || event.eventType.startsWith('eva_pulse.'))
    ],
    [events, hiveConversationLogEvents]
  )
  // A task accepted from an EvaPulse signal has no chat binding, so its
  // approval and terminal state reach the Hive view only by the Hive-owned task
  // prefix. The projection stays separate from `hiveEvents` so pane counters
  // and logs keep counting Hive-owned work only.
  const hiveApprovalEvents = useMemo(
    () => [
      ...hiveEvents,
      ...events.filter((event) => event.taskId.startsWith('eva-pulse-'))
    ],
    [events, hiveEvents]
  )
  const hiveChatEvents = useMemo(
    () => projectHiveChatEvents(hiveConversationLogEvents),
    [hiveConversationLogEvents]
  )

  const recoveryBlockedTaskIds = useMemo(
    () => collectRecoveryBlockedTaskIds(events),
    [events]
  )
  const sessionStartSequence = useMemo(
    () => collectSessionStartSequence(events),
    [events]
  )
  const resolvedApprovals = useMemo(
    () => collectResolvedApprovalIds([...events, ...hiveApprovalEvents, ...hiveChatEvents], [...resolvedApprovalIds, ...resolvedLocally]),
    [events, hiveApprovalEvents, hiveChatEvents, resolvedApprovalIds, resolvedLocally]
  )

  const activeApprovals = useMemo(() => {
    const terminalTypes = new Set(['task.completed', 'task.failed', 'task.stopped'])
    const byId = new Map<string, { request: ApprovalRequestView; sequence: number }>()
    const newestFirst = [...hiveApprovalEvents].sort((left, right) => right.sequenceId - left.sequenceId)
    const terminated = (event: CoreEvent): boolean =>
      (event.taskId.length > 0 && recoveryBlockedTaskIds.has(event.taskId))
      || (event.taskId.length > 0 && !taskSurvivesRestart(events, event.taskId, sessionStartSequence))
      || hiveApprovalEvents.some((candidate) => candidate.taskId === event.taskId
        && candidate.sequenceId > event.sequenceId && terminalTypes.has(candidate.eventType))
    for (const event of newestFirst) {
      if (event.eventType !== 'approval.required') continue
      if (terminated(event)) continue
      const request = parseApprovalRequest(event)
      if (!request || resolvedApprovals.has(request.approvalId)) continue
      if (!byId.has(request.approvalId)) byId.set(request.approvalId, { request, sequence: event.sequenceId })
    }
    return [...byId.entries()]
      .filter(([approvalId]) => !resolvedApprovals.has(approvalId))
      .map(([, item]) => item.request)
  }, [hiveApprovalEvents, recoveryBlockedTaskIds, resolvedApprovals, events, sessionStartSequence])

  const approvalsFromConversationLog = useMemo(() => {
    const terminalTypes = new Set(['task.completed', 'task.failed', 'task.stopped'])
    const requests = new Map<string, { request: ApprovalRequestView; sequence: number }>()
    const orderedEvents = [...hiveChatEvents].sort((left, right) => right.sequenceId - left.sequenceId)
    for (const event of orderedEvents) {
      if (event.eventType !== 'approval.required') continue
      if (event.taskId.length > 0 && recoveryBlockedTaskIds.has(event.taskId)) continue
      if (event.taskId.length > 0 && !taskSurvivesRestart(events, event.taskId, sessionStartSequence)) continue
      if (orderedEvents.some((candidate) => candidate.taskId === event.taskId
        && candidate.sequenceId > event.sequenceId && terminalTypes.has(candidate.eventType))) continue
      const request = parseApprovalRequest(event)
      if (!request || resolvedApprovals.has(request.approvalId) || requests.has(request.approvalId)) continue
      requests.set(request.approvalId, { request, sequence: event.sequenceId })
    }
    return [...requests.values()].map((entry) => entry.request)
  }, [hiveChatEvents, recoveryBlockedTaskIds, resolvedApprovals, events, sessionStartSequence])
  const effectiveActiveApprovals = useMemo(() => {
    const merged = new Map<string, ApprovalRequestView>()
    for (const request of activeApprovals) merged.set(request.approvalId, request)
    for (const request of approvalsFromConversationLog) merged.set(request.approvalId, request)
    return [...merged.values()]
  }, [activeApprovals, approvalsFromConversationLog])

  const approvalResolved = useCallback(async (approval: ApprovalRequestView, granted: boolean) => {
    if (!api || resolvingApprovalIds.has(approval.approvalId)) return
    setResolvingApprovalIds((current) => new Set(current).add(approval.approvalId))
    setCommandError(null)
    try {
      const outcome = await api.invoke('core.resolveApproval', {
        approvalId: approval.approvalId,
        granted,
        idempotencyKey: `approval:${approval.approvalId}:${granted ? 'grant' : 'reject'}`,
        ...(granted ? {} : { rejectionReason: 'rejected_by_user' })
      })
      if (outcome.ok) {
        setResolvedLocally((current) => current.includes(approval.approvalId) ? current : [...current, approval.approvalId])
        onApprovalResolved?.(approval.approvalId)
      } else {
        setCommandError(outcome.message)
      }
    } catch {
      setCommandError('Не удалось отправить решение в Core; запрос остаётся ожидающим.')
    } finally {
      setResolvingApprovalIds((current) => {
        const next = new Set(current)
        next.delete(approval.approvalId)
        return next
      })
    }
  }, [api, onApprovalResolved, resolvingApprovalIds])

  const saveDailyBudget = useCallback(async (): Promise<void> => {
    if (!api) return
    const raw = dailyBudgetDraft.trim()
    const parsed = Number(raw)
    if (raw.length === 0 || !Number.isFinite(parsed) || parsed < 0 || parsed > 10_000) {
      setDailyBudgetError('Укажите число от 0 до 10000.')
      return
    }
    setDailyBudgetBusy(true)
    setDailyBudgetError(null)
    setDailyBudgetSaved(false)
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'daily_budget_usd',
        value: String(parsed)
      })
      if (!outcome.ok) {
        setDailyBudgetError(outcome.message)
        return
      }
      setDailyBudgetSaved(true)
      requestSnapshot()
    } catch {
      setDailyBudgetError('Не удалось сохранить дневной лимит: Core не ответил.')
    } finally {
      setDailyBudgetBusy(false)
    }
  }, [api, dailyBudgetDraft, requestSnapshot])

  const saveHiveParallelLimit = useCallback(async (): Promise<void> => {
    const value = hiveParallelLimitDraft.trim() === '' ? NaN : Number(hiveParallelLimitDraft)
    if (!Number.isInteger(value) || value < 0 || value > 4_294_967_295) {
      setHiveParallelLimitError('Укажи целое число от 0 до 4294967295.')
      setHiveParallelLimitSaved(false)
      return
    }
    setHiveParallelLimitBusy(true)
    setHiveParallelLimitError(null)
    setHiveParallelLimitSaved(false)
    try {
      const outcome = await api?.invoke('core.setHiveSetting', {
        key: 'max_parallel_subagents',
        value: String(value)
      })
      if (!outcome?.ok) {
        setHiveParallelLimitBusy(false)
        setHiveParallelLimitError(outcome?.message ?? 'Core не ответил на сохранение.')
        return
      }
      setHiveParallelLimitBusy(false)
      setHiveParallelLimitSaved(true)
      requestSnapshot()
    } catch {
      setHiveParallelLimitBusy(false)
      setHiveParallelLimitError('Не удалось сохранить лимит одновременных агентов.')
    }
  }, [api, hiveParallelLimitDraft, requestSnapshot])

  const saveHiveRequestLimits = useCallback(async (): Promise<void> => {
    if (!api) return
    const resolveLimits = (draft: HiveRequestLimitsDraft): ProviderLimits => ({
      rpm: draft.rpm,
      rph: draft.rph ?? (draft.rpm > 0 ? draft.rpm * 60 : 0),
      rp4h: draft.rp4h ?? (draft.rpm > 0 ? draft.rpm * 240 : 0),
      rpd: draft.rpd ?? (draft.rpm > 0 ? draft.rpm * 1440 : 0)
    })
    const primaryLimits = resolveLimits(primaryLimitsEditorDraft)
    const fallbackLimits = resolveLimits(hiveFallbackLimitsDraft)
    const values = [primaryLimits.rpm, primaryLimits.rph, primaryLimits.rp4h ?? 0, primaryLimits.rpd,
      fallbackLimits.rpm, fallbackLimits.rph, fallbackLimits.rp4h ?? 0, fallbackLimits.rpd]
    const requestInterval = Number(hiveRequestIntervalDraft.trim() || '0')
    if (!Number.isSafeInteger(requestInterval) || requestInterval < 0 || requestInterval > 3_600_000) {
      setHiveLimitsError('Интервал запросов должен быть целым числом от 0 до 3600000 мс.')
      return
    }
    const primaryQuota = Number(hivePrimaryQuotaDraft)
    const fallbackQuota = Number(hiveFallbackQuotaDraft)
    if (values.some((value) => !Number.isInteger(value) || value < 0 || value > 4_294_967_295)
      || !Number.isSafeInteger(primaryQuota) || primaryQuota < 0 || primaryQuota > 1_000_000_000_000
      || !Number.isSafeInteger(fallbackQuota) || fallbackQuota < 0 || fallbackQuota > 1_000_000_000_000) {
      setHiveLimitsError('Лимиты запросов должны быть целыми числами от 0 до 4294967295, квота токенов — целым числом от 0 до 1000000000000.')
      return
    }
    const primaryResetTime = hivePrimaryResetDraft.enabled ? parseResetTime(hivePrimaryResetDraft.resetTime) : 0
    const fallbackResetTime = hiveFallbackResetDraft.enabled ? parseResetTime(hiveFallbackResetDraft.resetTime) : 0
    if (primaryResetTime === null || fallbackResetTime === null) {
      setHiveLimitsError('Укажи корректное время сброса лимитов в формате ЧЧ:ММ.')
      return
    }
    const maxContextTokens = Number(hiveMaxContextDraft.trim() || '0')
    const contextCompressionTokens = Number(hiveContextCompressionDraft.trim() || '0')
    if (
      !Number.isInteger(maxContextTokens) || maxContextTokens < 0 || maxContextTokens > 1_000_000_000
      || !Number.isInteger(contextCompressionTokens) || contextCompressionTokens < 0 || contextCompressionTokens > 1_000_000_000
    ) {
      setHiveLimitsError('Размер контекста и порог сжатия Улья должны быть целыми числами от 0 до 1000000000.')
      return
    }
    const buildWeightsMap = (
      existing: Readonly<Record<string, HiveModelTokenWeightsView>> | undefined,
      modelKey: string,
      rawTokenMult: string,
      rawCacheMult: string
    ): Record<string, HiveModelTokenWeightsView> | null => {
      const tokenStr = rawTokenMult.trim().replace(',', '.')
      const cacheStr = rawCacheMult.trim().replace(',', '.')
      const tokenMult = tokenStr.length > 0 ? Number(tokenStr) : 1
      const cacheMult = cacheStr.length > 0 ? Number(cacheStr) : 1
      if (!Number.isFinite(tokenMult) || tokenMult < 0 || tokenMult > 100
        || !Number.isFinite(cacheMult) || cacheMult < 0 || cacheMult > 10) {
        return null
      }
      const next: Record<string, HiveModelTokenWeightsView> = { ...(existing ?? {}) }
      if (tokenMult === 1 && cacheMult === 1) {
        delete next[modelKey]
      } else {
        next[modelKey] = { token_multiplier: tokenMult, cache_token_multiplier: cacheMult }
      }
      return next
    }
    const primaryWeightKey = hiveModelDraft.trim() || '*'
    const fallbackWeightKey = hiveFallbackModelDraft.trim() || '*'
    const primaryModelWeights = buildWeightsMap(
      savedPrimaryProviderConfig?.modelTokenWeights,
      primaryWeightKey,
      hivePrimaryTokenMultiplierDraft,
      hivePrimaryCacheMultiplierDraft
    )
    const fallbackModelWeights = buildWeightsMap(
      savedFallbackProviderConfig?.modelTokenWeights,
        fallbackWeightKey,
      hiveFallbackTokenMultiplierDraft,
      hiveFallbackCacheMultiplierDraft
    )
    if (primaryModelWeights === null || fallbackModelWeights === null) {
      setHiveLimitsError('Множитель токенов должен быть от 0 до 100, а учёт кэша — от 0 до 10.')
      return
    }
    setHiveLimitsBusy(true)
    setHiveLimitsError(null)
    setHiveLimitsSaved(false)
    try {
      const primaryResetSchedule: LimitResetSchedule = {
        enabled: hivePrimaryResetDraft.enabled,
        time_minutes: primaryResetTime,
        utc_offset_hours: hivePrimaryResetDraft.utcOffsetHours
      }
      const fallbackResetSchedule: LimitResetSchedule = {
        enabled: hiveFallbackResetDraft.enabled,
        time_minutes: fallbackResetTime,
        utc_offset_hours: hiveFallbackResetDraft.utcOffsetHours
      }
      const includePrimaryWeights = Object.keys(primaryModelWeights).length > 0
        || Object.keys(savedPrimaryProviderConfig?.modelTokenWeights ?? {}).length > 0
      const includeFallbackWeights = Object.keys(fallbackModelWeights).length > 0
        || Object.keys(savedFallbackProviderConfig?.modelTokenWeights ?? {}).length > 0
      const value = JSON.stringify({
        primary_profile: effectiveHiveProvider,
        fallback_profile: effectiveHiveFallbackProvider || null,
        primary_model: hiveModelDraft.trim() || null,
        primary_model_provided: true,
        fallback_model: hiveFallbackModelDraft.trim() || null,
        fallback_model_provided: true,
        primary_limits: primaryLimits,
        hive_request_interval_ms: requestInterval,
        fallback_limits: fallbackLimits,
        primary_token_quota: primaryQuota,
        fallback_token_quota: fallbackQuota,
        primary_quota_reset_utc_midnight: primaryResetSchedule.enabled,
        fallback_quota_reset_utc_midnight: fallbackResetSchedule.enabled,
        primary_reset_schedule: primaryResetSchedule,
        fallback_reset_schedule: fallbackResetSchedule,
        ...(includePrimaryWeights ? { primary_model_token_weights: primaryModelWeights } : {}),
        ...(includeFallbackWeights ? { fallback_model_token_weights: fallbackModelWeights } : {})
      })
      const maxContextOutcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_max_context_tokens',
        value: String(maxContextTokens)
      })
      if (!maxContextOutcome.ok) {
        setHiveLimitsError(maxContextOutcome.message)
        setHiveLimitsBusy(false)
        return
      }
      const compressionOutcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_context_compression_tokens',
        value: String(contextCompressionTokens)
      })
      if (!compressionOutcome.ok) {
        setHiveLimitsError(compressionOutcome.message)
        setHiveLimitsBusy(false)
        return
      }
      const outcome = await api.invoke('core.setHiveSetting', { key: 'hive_request_limits', value })
      if (!outcome.ok) {
        setHiveLimitsError(outcome.message)
        setHiveLimitsBusy(false)
        return
      }
      requestSnapshot()
    } catch {
      setHiveLimitsError('Не удалось сохранить лимиты Улья: Core не ответил.')
      setHiveLimitsBusy(false)
    }
  }, [
    api,
    effectiveHiveFallbackProvider,
    effectiveHiveProvider,
    hiveContextCompressionDraft,
    hiveFallbackCacheMultiplierDraft,
    hiveFallbackLimitsDraft,
    hiveFallbackModelDraft,
    hiveFallbackQuotaDraft,
    hiveFallbackResetDraft,
    hiveFallbackTokenMultiplierDraft,
    hiveMaxContextDraft,
    hiveRequestIntervalDraft,
    hiveModelDraft,
    hivePrimaryCacheMultiplierDraft,
    primaryLimitsEditorDraft,
    hivePrimaryQuotaDraft,
    hivePrimaryResetDraft,
    hivePrimaryTokenMultiplierDraft,
    requestSnapshot,
    savedFallbackProviderConfig,
    savedPrimaryProviderConfig
  ])

  const changeAutonomyMode = useCallback(async (mode: 'run' | 'drain' | 'stop'): Promise<void> => {
    if (!api || (mode === 'drain' ? !drainSupported : !autonomyModeSupported)) return
    setProactiveEvolutionBusy(true)
    setAutonomyModePending(mode)
    setProactiveEvolutionError(null)
    try {
      const outcome = await api.invoke('core.setHiveSetting', { key: 'hive_autonomy_mode', value: mode })
      if (!outcome.ok) {
        setAutonomyModePending(null)
        setProactiveEvolutionBusy(false)
        setProactiveEvolutionError(outcome.message)
        return
      }
      requestBackendSnapshot()
    } catch {
      setAutonomyModePending(null)
      setProactiveEvolutionBusy(false)
      setProactiveEvolutionError('Не удалось изменить режим автономности. Обновите состояние и повторите.')
    }
  }, [api, autonomyModeSupported, drainSupported, requestBackendSnapshot])

  const toggleProactiveEvolution = useCallback(async (nextEnabled: boolean): Promise<void> => {
    if (!api) return
    if (autonomyModeSupported) {
      await changeAutonomyMode(nextEnabled ? 'run' : 'stop')
      return
    }
    setProactiveEvolutionBusy(true)
    setProactiveEvolutionError(null)
    setProactiveEvolutionEnabled(nextEnabled)
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'proactive_evolution_enabled',
        value: nextEnabled ? 'true' : 'false'
      })
      if (!outcome.ok) {
        setProactiveEvolutionEnabled(!nextEnabled)
        setProactiveEvolutionError(outcome.message)
        return
      }
      requestSnapshot()
    } catch {
      setProactiveEvolutionEnabled(!nextEnabled)
      setProactiveEvolutionError('Не удалось сохранить настройку: Core не ответил.')
    } finally {
      setProactiveEvolutionBusy(false)
    }
  }, [api, requestSnapshot, autonomyModeSupported, changeAutonomyMode])

  const changeHiveReasoningEffort = useCallback(async (nextEffort: 'auto' | 'off' | 'low' | 'medium' | 'high' | 'xhigh' | 'max'): Promise<void> => {
    if (!api) return
    const previous = hiveReasoningEffort
    setHiveReasoningBusy(true)
    setProactiveEvolutionError(null)
    setHiveReasoningEffort(nextEffort)
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_reasoning_effort',
        value: nextEffort
      })
      if (!outcome.ok) {
        setHiveReasoningEffort(previous)
        setProactiveEvolutionError(outcome.message)
        return
      }
      requestSnapshot()
    } catch {
      setHiveReasoningEffort(previous)
      setProactiveEvolutionError('Не удалось сохранить уровень рассуждений: Core не ответил.')
    } finally {
      setHiveReasoningBusy(false)
    }
  }, [api, hiveReasoningEffort, requestSnapshot])

  const addWatchedRepository = useCallback(async (): Promise<void> => {
    if (!api) return
    setWatchedReposBusy(true)
    setWatchedReposError(null)
    try {
      const selected = await api.invoke('shell.pickHiveProjectFolder', {})
      if (!selected.ok) {
        setWatchedReposError(selected.message)
        return
      }
      if (selected.value.cancelled) return
      const path = selected.value.path.trim()
      if (path.length === 0) {
        setWatchedReposError('Не удалось определить выбранную папку.')
        return
      }
      if (watchedRepositories.some((repo) => sameRepositoryPath(repo, path))) {
        setWatchedReposError('Этот проект уже добавлен в список.')
        return
      }
      const nextRepos = [...watchedRepositories, path]
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'watched_repositories',
        value: JSON.stringify(nextRepos)
      })
      if (!outcome.ok) {
        setWatchedReposError(outcome.message)
        return
      }
      setWatchedRepositories(nextRepos)
      requestSnapshot()
      startCityMapBurst()
    } catch {
      setWatchedReposError('Не удалось выбрать или добавить проект.')
    } finally {
      setWatchedReposBusy(false)
    }
  }, [api, requestSnapshot, startCityMapBurst, watchedRepositories])

  const removeWatchedRepository = useCallback(async (targetPath: string): Promise<void> => {
    if (!api) return
    setWatchedReposBusy(true)
    setWatchedReposError(null)
    try {
      const nextRepos = watchedRepositories.filter((item) => item !== targetPath)
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'watched_repositories',
        value: JSON.stringify(nextRepos)
      })
      if (!outcome.ok) {
        setWatchedReposError(outcome.message)
        return
      }
      setWatchedRepositories(nextRepos)
      requestSnapshot()
      startCityMapBurst()
    } catch {
      setWatchedReposError('Не удалось удалить проект: Core не ответил.')
    } finally {
      setWatchedReposBusy(false)
    }
  }, [api, requestSnapshot, startCityMapBurst, watchedRepositories])

  useEffect(() => {
    if (hiveSettingsOpen) void api?.invoke('core.getHiveState', {}).catch(() => undefined)
  }, [api, hiveSettingsOpen])

  // The shell acknowledges transport, not persistence. Confirm the transition
  // only from a new Hive state snapshot and never mutate permissions locally.
  const setProjectLifecycle = useCallback(async (projectId: string, operation: 'start' | 'pause' | 'resume'): Promise<void> => {
    if (!api || projectLifecyclePending) return
    setWatchedReposError(null)
    setProjectLifecyclePending({ projectId, operation })
    try {
      const result = await api.invoke('core.hiveProjectLifecycle', { operation, projectId })
      if (!result.ok || !result.value.accepted) {
        setProjectLifecyclePending(null)
        setWatchedReposError(result.ok ? translate('Не удалось изменить состояние проекта.') : result.message)
        return
      }
      requestSnapshot()
      void api.invoke('core.getHiveState', {}).catch(() => undefined)
    } catch {
      setProjectLifecyclePending(null)
      setWatchedReposError(translate('Не удалось изменить состояние проекта.'))
    }
  }, [api, projectLifecyclePending, requestSnapshot])

  useEffect(() => {
    if (!projectLifecyclePending) return
    const project = coreHiveState?.projects.find((item) => item.projectId === projectLifecyclePending.projectId)
    const confirmed = projectLifecyclePending.operation === 'start'
      ? project?.paused === false && project.permissions.allow_autonomous_pulse
      : project?.paused === (projectLifecyclePending.operation === 'pause')
    if (confirmed) {
      setProjectLifecyclePending(null)
    }
  }, [coreHiveState, projectLifecyclePending])

  useEffect(() => {
    if (!projectLifecyclePending) return
    const interval = window.setInterval(() => {
      requestSnapshot()
      void api?.invoke('core.getHiveState', {}).catch(() => undefined)
    }, 1_000)
    const timeout = window.setTimeout(() => {
      setProjectLifecyclePending(null)
      setWatchedReposError(translate('Core не подтвердил изменение состояния проекта.'))
    }, 15_000)
    return () => { window.clearInterval(interval); window.clearTimeout(timeout) }
  }, [api, projectLifecyclePending, requestSnapshot])

  const updateProjectPermission = useCallback(async (
    path: string,
    permission: HiveProjectBooleanPermissionView,
    enabled: boolean
  ): Promise<void> => {
    if (!api) return
    const existingKey = Object.keys(projectPermissions).find((key) => sameRepositoryPath(key, path)) ?? path
    const previous = projectPermissions
    const next = {
      ...projectPermissions,
      [existingKey]: {
        ...(projectPermissions[existingKey] ?? DEFAULT_HIVE_PROJECT_PERMISSIONS),
        [permission]: enabled,
        ...((permission === 'push' || permission === 'commit') && !enabled
          ? { git_push_policy: 'manual' as const }
          : {})
      }
    }
    setProjectPermissions(next)
    setWatchedReposError(null)
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'project_permissions',
        value: JSON.stringify(next)
      })
      if (!outcome.ok) {
        setProjectPermissions(previous)
        setWatchedReposError(outcome.message)
        return
      }
      const matchedProject = hive?.projects.find((item) => sameRepositoryPath(item.path, path))
      if (matchedProject) {
        await api.invoke('core.hiveProjectLifecycle', {
          operation: 'update',
          projectId: matchedProject.projectId,
          permissionsJson: JSON.stringify(next[existingKey])
        }).catch(() => undefined)
      }
      requestSnapshot()
    } catch {
      setProjectPermissions(previous)
      setWatchedReposError('Не удалось сохранить разрешения проекта: Core не ответил.')
    }
  }, [api, projectPermissions, requestSnapshot])

  const updateProjectPushPolicy = useCallback(async (
    path: string,
    policy: HiveGitPushPolicyView
  ): Promise<void> => {
    if (!api) return
    const existingKey = Object.keys(projectPermissions).find((key) => sameRepositoryPath(key, path)) ?? path
    const previous = projectPermissions
    const current = projectPermissions[existingKey] ?? DEFAULT_HIVE_PROJECT_PERMISSIONS
    const next = {
      ...projectPermissions,
      [existingKey]: {
        ...current,
        commit: policy === 'manual' ? current.commit : true,
        push: policy === 'manual' ? current.push : true,
        git_push_policy: policy
      }
    }
    setProjectPermissions(next)
    setWatchedReposError(null)
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'project_permissions',
        value: JSON.stringify(next)
      })
      if (!outcome.ok) {
        setProjectPermissions(previous)
        setWatchedReposError(outcome.message)
        return
      }
      const matchedProject = hive?.projects.find((item) => sameRepositoryPath(item.path, path))
      if (matchedProject) {
        await api.invoke('core.hiveProjectLifecycle', {
          operation: 'update',
          projectId: matchedProject.projectId,
          permissionsJson: JSON.stringify(next[existingKey])
        }).catch(() => undefined)
      }
      requestSnapshot()
    } catch {
      setProjectPermissions(previous)
      setWatchedReposError('Не удалось сохранить режим публикации проекта: Core не ответил.')
    }
  }, [api, hive?.projects, projectPermissions, requestSnapshot])

  const saveHiveProviderSettings = useCallback(async (): Promise<void> => {
    if (!api) return
    setHiveProviderBusy(true)
    setHiveProviderError(null)
    setHiveProviderSaved(false)
    try {
      const profileOutcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_provider_profile',
        value: hiveProviderProfile.trim()
      })
      if (!profileOutcome.ok) {
        setHiveProviderError(profileOutcome.message)
        return
      }
      const modelOutcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_model',
        value: hiveModelDraft.trim()
      })
      if (!modelOutcome.ok) {
        setHiveProviderError(modelOutcome.message)
        return
      }
      setHiveProviderSaved(true)
      requestSnapshot()
    } catch {
      setHiveProviderError('Не удалось сохранить провайдера Улья: Core не ответил.')
    } finally {
      setHiveProviderBusy(false)
    }
  }, [api, hiveModelDraft, hiveProviderProfile, requestSnapshot])

  const saveHiveApiKey = useCallback(async (): Promise<void> => {
    if (!api) return
    const trimmedKey = hiveApiKeyDraft.trim()
    setHiveApiKeyBusy(true)
    setHiveApiKeyError(null)
    setHiveApiKeySaved(false)
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_api_key',
        value: trimmedKey,
        provider: effectiveHiveProvider
      })
      if (!outcome.ok) {
        setHiveApiKeyError(outcome.message)
        return
      }
      setHiveApiKeyDraft('')
      setIsEditingMainKey(false)
      setHiveApiKeySaved(true)
      if (providerSummary) {
        const nextHiveKeys = { ...(providerSummary.hiveApiKeysConfigured ?? {}) }
        if (trimmedKey.length > 0) {
          nextHiveKeys[effectiveHiveProvider] = true
        } else {
          delete nextHiveKeys[effectiveHiveProvider]
        }
        applyProviderSummary({
          ...providerSummary,
          hiveApiKeyConfigured: Object.values(nextHiveKeys).some(Boolean),
          hiveApiKeysConfigured: nextHiveKeys
        })
      } else {
        void refreshProviderSummary()
      }
      requestSnapshot()
      loadHiveCatalog()
    } catch {
      setHiveApiKeyError('Не удалось сохранить API-ключ Улья: Core не ответил.')
    } finally {
      setHiveApiKeyBusy(false)
    }
  }, [api, applyProviderSummary, effectiveHiveProvider, hiveApiKeyDraft, loadHiveCatalog, providerSummary, refreshProviderSummary, requestSnapshot])

  const saveHiveFallbackProviderSettings = useCallback(async (): Promise<void> => {
    if (!api) return
    setHiveFallbackProviderBusy(true)
    setHiveFallbackProviderError(null)
    setHiveFallbackProviderSaved(false)
    try {
      const profileOutcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_fallback_provider_profile',
        value: hiveFallbackProviderProfile.trim()
      })
      if (!profileOutcome.ok) {
        setHiveFallbackProviderError(profileOutcome.message)
        return
      }
      const modelOutcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_fallback_model',
        value: hiveFallbackModelDraft.trim()
      })
      if (!modelOutcome.ok) {
        setHiveFallbackProviderError(modelOutcome.message)
        return
      }
      setHiveFallbackProviderSaved(true)
      requestSnapshot()
    } catch {
      setHiveFallbackProviderError('Не удалось сохранить резервного провайдера Улья: Core не ответил.')
    } finally {
      setHiveFallbackProviderBusy(false)
    }
  }, [api, hiveFallbackModelDraft, hiveFallbackProviderProfile, requestSnapshot])

  const saveHiveFallbackApiKey = useCallback(async (): Promise<void> => {
    if (!api) return
    if (effectiveHiveFallbackProvider.length === 0) {
      setHiveFallbackApiKeyError('Сначала выберите резервный провайдер Улья.')
      return
    }
    const trimmedKey = hiveFallbackApiKeyDraft.trim()
    setHiveFallbackApiKeyBusy(true)
    setHiveFallbackApiKeyError(null)
    setHiveFallbackApiKeySaved(false)
    setHiveFallbackCatalogError(null)
    try {
      const outcome = await api.invoke('core.setHiveSetting', {
        key: 'hive_fallback_api_key',
        value: trimmedKey,
        provider: effectiveHiveFallbackProvider
      })
      if (!outcome.ok) {
        setHiveFallbackApiKeyError(outcome.message)
        return
      }
      setHiveFallbackApiKeyDraft('')
      setIsEditingFallbackKey(false)
      setHiveFallbackApiKeySaved(true)
      setHiveFallbackCatalogError(null)
      if (providerSummary) {
        const nextFallbackKeys = { ...(providerSummary.hiveFallbackApiKeysConfigured ?? {}) }
        if (trimmedKey.length > 0) {
          nextFallbackKeys[effectiveHiveFallbackProvider] = true
        } else {
          delete nextFallbackKeys[effectiveHiveFallbackProvider]
        }
        applyProviderSummary({
          ...providerSummary,
          hiveFallbackApiKeyConfigured: Object.values(nextFallbackKeys).some(Boolean),
          hiveFallbackApiKeysConfigured: nextFallbackKeys
        })
      } else {
        void refreshProviderSummary()
      }
      requestSnapshot()
      void loadHiveFallbackCatalog()
    } catch {
      setHiveFallbackApiKeyError('Не удалось сохранить резервный API-ключ Улья: Core не ответил.')
    } finally {
      setHiveFallbackApiKeyBusy(false)
    }
  }, [api, applyProviderSummary, effectiveHiveFallbackProvider, hiveFallbackApiKeyDraft, loadHiveFallbackCatalog, providerSummary, refreshProviderSummary, requestSnapshot])

  const openHiveChat = useCallback(async (): Promise<void> => {
    if (!api) return
    setCommandError(null)
    try {
      const outcome = await api.invoke('chat.open', { chatId: HIVE_SYSTEM_CHAT_ID })
      if (!outcome.ok) {
        setCommandError(outcome.message)
        return
      }
      if (outcome.value) {
        setHistoryPrompts(
          outcome.value.messages.map((message, index) => ({
            taskId: message.taskId,
            text: message.prompt,
            sequenceHint: index + 1
          }))
        )
      }
      onChatOpened?.(HIVE_SYSTEM_CHAT_ID)
    } catch {
      setCommandError('Не удалось открыть чат Улья.')
    }
  }, [api, onChatOpened])

  const sendHiveMessage = useCallback(async (): Promise<void> => {
    const text = chatDraft.trim()
    if (!api || !connected || sendingMessage || text.length === 0) return
    if (!selectedHiveProject) { setCommandError(translate('Выберите проект')); return }
    const nextTaskId = typeof globalThis.crypto?.randomUUID === 'function'
      ? `hive-${globalThis.crypto.randomUUID()}`
      : `hive-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`
    const clientMessageId = typeof globalThis.crypto?.randomUUID === 'function'
      ? globalThis.crypto.randomUUID()
      : `msg-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`
    setSendingMessage(true)
    setCommandError(null)
    try {
      setLocalPrompts((current) => [
        ...current,
        { taskId: nextTaskId, text, sequenceHint: current.length + 1 }
      ])
      setPendingTaskIds((current) => new Set(current).add(nextTaskId))
      setChatDraft('')

      const outcome = await api.invoke('core.startTask', {
        taskId: nextTaskId,
        prompt: text,
        workspacePath: '',
        conversationId: HIVE_SYSTEM_CHAT_ID,
        clientMessageId,
        hiveProjectId: selectedHiveProject.projectId,
        preferredRouteHint: 'hive',
        executionKind: 'dialogue'
      })
      if (!outcome.ok) {
        setPendingTaskIds((current) => {
          const next = new Set(current)
          next.delete(nextTaskId)
          return next
        })
        setCommandError(outcome.message)
        return
      }

      const stored = await api.invoke('chat.appendPrompt', {
        chatId: HIVE_SYSTEM_CHAT_ID,
        taskId: nextTaskId,
        clientMessageId,
        prompt: text
      })
      if (stored.ok && stored.value) {
        setHistoryPrompts(
          stored.value.messages.map((message, index) => ({
            taskId: message.taskId,
            text: message.prompt,
            sequenceHint: index + 1
          }))
        )
      }
      onChatTouched?.()
    } catch {
      setPendingTaskIds((current) => {
        const next = new Set(current)
        next.delete(nextTaskId)
        return next
      })
      setLocalPrompts((current) => current.filter((prompt) => prompt.taskId !== nextTaskId))
      setCommandError('Не удалось отправить сообщение Королеве Еве.')
    } finally {
      setSendingMessage(false)
    }
  }, [api, chatDraft, connected, onChatTouched, sendingMessage, selectedHiveProject])

  const budget = hive?.budget ?? EMPTY_BUDGET
  const activeTasks = connected ? hive?.metrics.activeTasks ?? '—' : '—'
  // The saved maximum is not a project constraint until Core explicitly reports that scope.
  const configuredParallelLimit = hiveParallelLimitFromSnapshot
  // An invalid legacy snapshot is intentionally rendered as an empty projection
  // for compatibility. A missing projection, however, is a loading state: never
  // present transport defaults as real metrics while Core is unavailable.
  const hiveLoading = hive === null && (!connected || !hasHiveSnapshot)
  const paused = codexHiveActive ? hiveCodexAdmission?.limited === true : hive?.queen.status === 'budget_exhausted' && budget.historyAvailable
  const waitingApproval = effectiveActiveApprovals.length > 0
  const wakeAtMs = codexHiveActive ? hiveCodexAdmission?.retryAtMs ?? null : hive?.queen.wakeAtMs ?? null
  const observationNextWakeAtMs = observationState?.nextWakeAtMs ?? hive?.nextWakeAtMs ?? null
  const observationStatus = observationState?.status ?? hive?.observationStatus ?? ''
  const observationLimitLabel = observationStatus === 'waiting_for_limits'
    ? hiveLimitWaitLabel(observationState?.reason ?? '')
    : null
  const gitSyncReasonLabel = observationStatus === 'sleeping'
    ? hiveGitSyncFailureLabel(observationState?.reason ?? '')
    : null
  const nextObservationAtMs = observationNextWakeAtMs ?? (paused ? wakeAtMs : null)
  const drainStatusLabel = autonomousAdmissionPaused === true && observationState?.reason === 'autonomous_admission_draining'
    ? 'Улей завершает текущие задачи'
    : autonomousAdmissionPaused === true && observationState?.reason === 'autonomous_admission_paused'
      ? 'Автономные циклы остановлены'
      : null
  const observationStatusLabel = drainStatusLabel ?? (observationStatus === 'observing' || observationStatus === 'active'
    ? 'Улей наблюдает'
    : observationStatus === 'waiting_for_limits'
      ? observationLimitLabel ?? 'Улей ожидает (лимиты)'
      : observationStatus === 'waiting_for_tasks' || observationStatus === 'disabled'
        ? 'Улей ожидает (задачи)'
        : observationStatus === 'sleeping'
          ? gitSyncReasonLabel ?? 'Ошибка наблюдения'
          : 'Ожидание...')
  const averageTaskTimeSec = hive?.metrics.averageTaskTimeSec ?? 0
  // The Core contract uses 0 both for absent samples and a rounded sub-second mean.
  const averageTimeLabel = averageTaskTimeSec > 0 ? `${averageTaskTimeSec}с` : '—'
  const dailyBudgetUsd = hive?.dailyBudgetUsd ?? 0
  const spentUsd = budget.dailyCostAvailable && budget.dailyCostNanoUsd !== null ? budget.dailyCostNanoUsd / 1_000_000_000 : null
  const spendPercent = spentUsd === null || dailyBudgetUsd <= 0 ? 0 : Math.min(100, Math.round((spentUsd / dailyBudgetUsd) * 100))
  const remainingUsd = Math.max(0, dailyBudgetUsd - (spentUsd ?? 0))
  const spentLabel = budget.dailyCostAvailable && budget.dailyCostNanoUsd !== null ? formatMoney(budget.dailyCostNanoUsd) : '—'
  const requestSummary = [
    `${budget.historyAvailable ? budget.requestsLastMinute : '—'}${budget.limits.rpm > 0 ? ` / ${budget.limits.rpm}` : ''} ${translate('за минуту')}`,
    `${budget.historyAvailable ? budget.requestsLastHour : '—'}${budget.limits.rph > 0 ? ` / ${budget.limits.rph}` : ''} ${translate('за час')}`,
    `${budget.historyAvailable ? budget.requestsLast4Hours : '—'}${(budget.limits.rp4h ?? 0) > 0 ? ` / ${budget.limits.rp4h}` : ''} ${translate('за 4 часа')}`,
    `${budget.historyAvailable ? budget.requestsLastDay : '—'}${budget.limits.rpd > 0 ? ` / ${budget.limits.rpd}` : ''} ${translate('за сутки')}`
  ].join(' · ')
  const configuredCaps = budget.limits.rpm > 0 || budget.limits.rph > 0 || (budget.limits.rp4h ?? 0) > 0 || budget.limits.rpd > 0
  const hasTokenQuota = budget.dailyTokenQuota !== null && budget.dailyTokenQuota > 0
  const formatTokenQuota = (value: number): string => String(value).replace(/\B(?=(\d{3})+(?!\d))/g, ' ')
  const dailyTokenQuotaText = hasTokenQuota && budget.dailyTokenQuota !== null
    ? `${translate('Дневной лимит:')} ${formatTokenQuota(budget.dailyTokenQuota)} ${translate('токенов')}${budget.quotaResetUtcMidnight ? ` (${translate('сброс в 00:00 UTC')})` : ''}`
    : null
  const snapshotBudgetLabel = budget.provider === 'literouter' || budget.provider === 'openrouter'
    ? `LiteRouter${budget.model.toLowerCase().includes(':free') ? ' (Free)' : ''}`
    : budget.provider === 'rout'
      ? 'Rout (Free)'
      : budget.provider.toLowerCase().includes('deepseek')
        ? 'DeepSeek API'
        : budget.provider || translate('провайдер не выбран')
  const routmyConfigured = budget.fallbackProvider === 'rout'
    || providerSummary?.compatibleProfiles?.rout?.configured === true
  const fallbackLabel = budget.fallbackProvider === 'rout'
    ? 'Rout'
    : budget.fallbackProvider === 'literouter'
      ? 'LiteRouter'
      : budget.fallbackProvider
  const effectiveFallbackModel = budget.fallbackModel || hive?.hiveFallbackModel || null
  const fallbackTokenSummary = budget.fallbackTokensRemaining !== null
    ? ` (${budget.fallbackTokensRemaining} ${translate('токенов')})`
    : budget.fallbackTokensUsed > 0
      ? ` (${translate('потрачено')} ${budget.fallbackTokensUsed} ${translate('токенов')})`
      : ''
  const tokenQuotaStatusText = hasTokenQuota && budget.dailyTokenQuota !== null
    ? `${translate('Осталось токенов:')} ${budget.dailyTokensRemaining ?? budget.dailyTokenQuota}${budget.quotaResetUtcMidnight ? ` ${translate('до 00:00 UTC')}` : ''}`
    : null
  const fallbackStatusText = (budget.provider === 'literouter' || budget.provider === 'openrouter') && routmyConfigured
    ? `${translate('Резерв: Rout')}${fallbackTokenSummary || ` (${budget.fallbackTokensUsed} ${translate('токенов')})`}${effectiveFallbackModel ? ` · ${translate('Модель резерва:')} ${effectiveFallbackModel}` : ''}`
    : fallbackLabel
      ? `${translate('Резерв:')} ${fallbackLabel}${fallbackTokenSummary}${effectiveFallbackModel ? ` · ${translate('Модель резерва:')} ${effectiveFallbackModel}` : ''}`
      : null
  const clearedLogIdSet = useMemo(
    () => new Set(preference.clearedLogIds ?? []),
    [preference.clearedLogIds]
  )
  const clearedChatMessageIdSet = useMemo(
    () => new Set(preference.clearedChatMessageIds ?? []),
    [preference.clearedChatMessageIds]
  )
  const logAfterClear = (event: CoreEvent): boolean => {
    if (clearedLogIdSet.has(coreEventKey(event))) return false
    if (preference.logsClearedAtMs === undefined) return true
    // Unknown original timestamps cannot safely distinguish replay from new events.
    return typeof event.timestampMs === 'number' && event.timestampMs > preference.logsClearedAtMs
  }
  const currentLogEvents = hiveEvents.filter(logAfterClear)
  const realLogs = hiveLogEntries(
    currentLogEvents,
    observedAt,
    observedAtMs,
    allLogs ? 40 : 6,
    allLogs,
    hiveChatTaskIds,
    hive?.activeAgents
  )
  const logs = useMemo(
    () => realLogs.filter((entry) => !clearedLogIdSet.has(entry.id)),
    [clearedLogIdSet, realLogs]
  )
  const activityEvents = [
    ...hiveEvents,
    ...events.filter((event) => {
      if (!event.taskId.startsWith('eva-pulse-')
        && ![...hiveChatTaskIds].some((id) => event.taskId.startsWith(`${id}:role-`))) return false
      // Delegation copies are matched below by their content, since stream sequences are independent.
      if (event.eventType === 'tool.started'
        && canonicalTool(String(eventBody(event)['tool_name'] ?? '')) === 'hive_delegate_agent') return true
      return !hiveEvents.some((projected) => projected.taskId === event.taskId
        && projected.sequenceId === event.sequenceId && projected.eventType === event.eventType)
    })
  ]
  const rawActivity = hiveLogEntries(
    activityEvents.filter((event) => logAfterClear(event) && Boolean(event.taskId) && (
      QUEEN_ACTIVITY_EVENTS.has(event.eventType)
      || (event.eventType === 'tool.started' && HIVE_ACTIVITY_TOOLS.has(
        canonicalTool(String(eventBody(event)['tool_name'] ?? ''))))
      || (event.eventType === 'tool.output' && Boolean(hiveToolFailure(eventBody(event))))
    )),
    observedAt, observedAtMs, 40, true, hiveChatTaskIds, hive?.activeAgents
  ).map((entry): HiveActivityEntry => {
    const source = activityEvents.find((event) => coreEventKey(event) === entry.id)
    const tool = source && entry.eventType === 'tool.started'
      ? canonicalTool(String(eventBody(source)['tool_name'] ?? ''))
      : ''
    const description = source && (QUEEN_ACTIVITY_EVENTS.has(entry.eventType) || entry.eventType === 'tool.started')
      ? hiveActivityDescription(source, activityEvents, [...localPrompts, ...historyPrompts], hive?.activeAgents)
      : { text: entry.text.replace(/ · (?:eva-pulse-[\w-]+|task-[\w-]+)$/, '') }
    return {
      ...entry,
      ...description,
      actor: resolveEventActorLabel(entry.taskId, hive?.activeAgents, activityEvents),
      isFileRead: tool === 'read' || tool === 'eva_workspace_read_file',
      fromConversation: source !== undefined && hiveEvents.includes(source)
    }
  })

  const visibleActivity = rawActivity.filter((entry) => !clearedLogIdSet.has(entry.id))
  const latestLogId = logs[0]?.id ?? null
  useEffect(() => {
    if (logListRef.current) {
      logListRef.current.scrollTop = 0
    }
  }, [latestLogId, allLogs])
  useEffect(() => {
    return () => {
      if (logsCopyTimerRef.current !== null) {
        clearTimeout(logsCopyTimerRef.current)
      }
    }
  }, [])
  const exportHiveLogs = async (): Promise<void> => {
    if (!api || logsExportState === 'saving') return
    // Export both sources explicitly: the conversation log omits some Core
    // execution diagnostics and uses a separate sequence space.
    const coreEvents = events.filter((event) => event.taskId && (
      event.taskId.startsWith('eva-pulse-') || hiveChatTaskIds.has(event.taskId) ||
      [...hiveChatTaskIds].some((id) => event.taskId.startsWith(`${id}:role-`))
    ) && !event.conversationEventLog)
    const byKey = new Map([...currentLogEvents, ...coreEvents.filter(logAfterClear)]
      .map((event) => [coreEventKey(event), event]))
    const entries = hiveLogEntries([...byKey.values()], observedAt, observedAtMs, HIVE_LOGS_EXPORT_LIMIT, true, hiveChatTaskIds, hive?.activeAgents)
      .filter((entry) => !clearedLogIdSet.has(entry.id))
    if (entries.length === 0) return
    setLogsExportState('saving')
    try {
      const outcome = await api.invoke('trace.export', { content: formatHiveLogsMarkdown(entries, new Date().toISOString()) })
      setLogsExportState(!outcome.ok ? 'failed' : outcome.value.cancelled ? 'idle' : 'saved')
    } catch {
      setLogsExportState('failed')
    }
  }
  const copyHiveLogs = useCallback(async (): Promise<void> => {
    const formatted = formatHiveLogsForClipboard(currentLogEvents, observedAt, observedAtMs, budget, hiveChatTaskIds)
    if (formatted.length === 0) return
    let copied = false
    try {
      if (api) {
        copied = await api.writeClipboardText(formatted)
      } else if (typeof navigator !== 'undefined' && navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(formatted)
        copied = true
      }
    } catch {
      copied = false
    }
    setLogsCopyState(copied ? 'copied' : 'failed')
    if (logsCopyTimerRef.current !== null) {
      clearTimeout(logsCopyTimerRef.current)
    }
    logsCopyTimerRef.current = setTimeout(() => {
      setLogsCopyState('idle')
      logsCopyTimerRef.current = null
    }, 2000)
  }, [api, budget, hiveChatTaskIds, currentLogEvents, observedAt, observedAtMs])
  const combinedPrompts = useMemo(() => {
    const byTask = new Map<string, HiveUserPrompt>()
    for (const item of historyPrompts) {
      byTask.set(item.taskId || `hist-${item.sequenceHint}`, item)
    }
    for (const item of localPrompts) {
      if (!byTask.has(item.taskId)) {
        byTask.set(item.taskId || `local-${item.sequenceHint}`, item)
      }
    }
    return [...byTask.values()]
  }, [historyPrompts, localPrompts])
  const rawHiveChatMessages = useMemo(
    () => extractHiveChatMessages(hiveChatEvents, combinedPrompts, 5),
    [combinedPrompts, hiveChatEvents]
  )
  const hiveChatMessages = useMemo(
    () => rawHiveChatMessages.filter((message) => !clearedChatMessageIdSet.has(message.id)),
    [clearedChatMessageIdSet, rawHiveChatMessages]
  )
  const clearHiveLogs = (): void => {
    const cutoff = Date.now()
    setPreference((current) => {
      const next: HivePreference = { ...current, logsClearedAtMs: Math.max(current.logsClearedAtMs ?? 0, cutoff) }
      saveHivePreference(next)
      return next
    })
    setLogsExportState('idle')
    setLogsCopyState('idle')
  }
  const clearHiveChat = useCallback((): void => {
    const idsToClear = hiveChatMessages.map((message) => message.id)
    if (idsToClear.length === 0) return
    setPreference((current) => {
      const merged = [...new Set([...(current.clearedChatMessageIds ?? []), ...idsToClear])].slice(-MAX_CLEARED_UI_IDS)
      const next: HivePreference = { ...current, clearedChatMessageIds: merged }
      saveHivePreference(next)
      return next
    })
  }, [hiveChatMessages])
  const activeApprovalTaskIds = useMemo(
    () => new Set(effectiveActiveApprovals.map((approval) => approval.taskId).filter(Boolean)),
    [effectiveActiveApprovals]
  )
  const queenRuns = useMemo(() => queenRunStates(hiveConversationLogEvents), [hiveConversationLogEvents])
  useEffect(() => {
    const timers: ReturnType<typeof setTimeout>[] = []
    const unfinished = new Set([...queenRuns.entries()].filter(([, run]) => !run.terminal).map(([taskId]) => taskId))
    for (const taskId of pendingTaskIds) {
      if (!queenRuns.get(taskId)?.terminal) unfinished.add(taskId)
    }
    setTypingWatchdogExpiredTaskIds((current) => {
      const next = new Set([...current].filter((taskId) => unfinished.has(taskId)))
      return next.size === current.size ? current : next
    })
    for (const taskId of unfinished) {
      const run = queenRuns.get(taskId)
      const remaining = run === undefined ? QUEEN_TYPING_WATCHDOG_MS
        : Math.max(0, QUEEN_TYPING_WATCHDOG_MS - Math.max(0, Date.now() - run.lastHeartbeatMs))
      if (remaining > 0) setTypingWatchdogExpiredTaskIds((current) => {
        if (!current.has(taskId) || run === undefined) return current
        const next = new Set(current)
        next.delete(taskId)
        return next
      })
      timers.push(setTimeout(() => {
        setTypingWatchdogExpiredTaskIds((current) => current.has(taskId) ? current : new Set(current).add(taskId))
      }, remaining))
    }
    return () => { for (const timer of timers) clearTimeout(timer) }
  }, [queenRuns, pendingTaskIds])
  const queenActiveTaskIds = useMemo(
    () => activeQueenTaskIds(queenRuns, events, pendingTaskIds, activeApprovalTaskIds,
      typingWatchdogExpiredTaskIds, recoveryBlockedTaskIds, sessionStartSequence, hive?.activeAgents ?? []),
    [queenRuns, events, pendingTaskIds, activeApprovalTaskIds, typingWatchdogExpiredTaskIds,
      recoveryBlockedTaskIds, sessionStartSequence, hive?.activeAgents]
  )
  const queenTyping = connected && (sendingMessage || queenActiveTaskIds.size > 0)
  const hasActiveHiveAgents = (hive?.activeAgents.length ?? 0) > 0
  const queenWorking = (queenTyping || hasActiveHiveAgents) && !paused && !waitingApproval
  const workingAgentCount = hive?.activeAgents.filter(
    (agent) => !FINISHED_AGENT_ACTIONS.has(agent.currentAction.trim().toLowerCase())
  ).length ?? 0
  const queenActivity = useMemo(
    () => (queenTyping ? queenCurrentActivity(projectHiveChatEvents(hiveConversationLogEvents.filter((event) =>
      queenActiveTaskIds.has(event.taskId) && (!event.runId || event.runId === queenRuns.get(event.taskId)?.runId))), hive?.activeAgents) : ''),
    [hive?.activeAgents, hiveConversationLogEvents, queenActiveTaskIds, queenRuns, queenTyping]
  )
  useEffect(() => {
    if (!hiveChatOpen || hiveSettingsOpen || typeof window === 'undefined') return undefined
    const onKeyDown = (keyboardEvent: KeyboardEvent): void => {
      if (keyboardEvent.key === 'Escape') {
        setHiveChatOpen(false)
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [hiveChatOpen, hiveSettingsOpen])
  // Верхний бейдж показывает наличие Self-Tools хотя бы у одного проекта.
  // Глобальная автономность отображается отдельно.
  const hiveSelfToolsEnabled = hiveProjects.some((item) => item.permissions.allow_self_tools)
  const globalAutonomyLabel = !hive
    ? 'Автономность Королевы: нет данных'
    : proactiveEvolutionEnabled
      ? autonomousAdmissionPaused
        ? 'Автономность Королевы: новые циклы приостановлены'
        : 'Автономность Королевы: включена'
      : 'Автономность Королевы: выключена'
  // These are projected running agents, not reservations or a count of available slots.
  const projectOnlineLabel = connected ? selectedHiveProject?.activeAgentsCount ?? '—' : '—'
  const totalOnlineLabel = connected ? hive?.metrics.totalAgentsOnline ?? '—' : '—'
  const selectedCoreProject = coreHiveState?.projects.find((item) => selectedHiveProject !== null &&
    item.projectId === selectedHiveProject.projectId && sameRepositoryPath(item.path, selectedHiveProject.path))
  const selectedSurveyPhase = connected ? selectedHiveProject?.surveyPhase ?? null : null
  const selectedLastSurveyAt = connected ? selectedHiveProject?.lastSurveyAtMs ?? null : null
  const selectedLifecycleOperation = !selectedCoreProject || selectedCoreProject.paused === null ||
    selectedCoreProject.permissions.allow_autonomous_pulse === null ? null
    : !selectedCoreProject.permissions.allow_autonomous_pulse ? 'start'
      : selectedCoreProject.paused ? 'resume' : 'pause'
  const selectedConfiguredLimit = selectedCoreProject?.maxParallelSubagents ?? configuredParallelLimit
  const selectedCapacityLabel = selectedConfiguredLimit == null ? '—'
    : selectedConfiguredLimit === 0 ? translate('Авто') : String(selectedConfiguredLimit)
  const workerSummaryLabel = projectParallelLimitEnforced && selectedHiveProject
    ? `${translate('Проект:')} ${projectOnlineLabel} / ${selectedCapacityLabel} · ${translate('Весь улей:')} ${totalOnlineLabel}`
    : `${translate('Проект:')} ${projectOnlineLabel} · ${translate('Весь улей:')} ${totalOnlineLabel} · ${translate('Настройка:')} ${selectedCapacityLabel}`
  const headerProjectName = selectedHiveProject?.name
  const headerProjectPath = selectedHiveProject?.path
  useEffect(() => {
    onProjectSelected?.(headerProjectName !== undefined && headerProjectPath !== undefined
      ? { name: headerProjectName, path: headerProjectPath }
      : null)
  }, [headerProjectName, headerProjectPath, onProjectSelected])
  useEffect(() => () => onProjectSelected?.(null), [onProjectSelected])
  const selectedHoneycombCity = useMemo(() => {
    if (!honeycombWorld) return null
    if (selectedHiveProject) return findHoneycombProjectCity(honeycombWorld, selectedHiveProject)
    return honeycombWorld.cities.find((city) => city.id === honeycombWorld.primaryCityId)
      ?? honeycombWorld.cities[0]
      ?? null
  }, [honeycombWorld, selectedHiveProject])
  const selectedHiveProjectIndex = selectedHiveProject
    ? hiveProjects.findIndex((project) => project.projectId === selectedHiveProject.projectId)
    : 0
  const selectedProjectMap = useMemo(() => projectCityMapSnapshot
    ? findCityIslandForProject(projectCityMapSnapshot, selectedHiveProject?.name, selectedHiveProjectIndex, selectedHiveProject?.path)
    : null,
  [projectCityMapSnapshot, selectedHiveProject?.name, selectedHiveProjectIndex, selectedHiveProject?.path])
  const cityMapAvailability = !projectCityMapSnapshot
    ? !api || !connected || projectCityMapUnavailable ? 'unavailable' : 'loading'
    : !selectedProjectMap
      ? projectCityMapSnapshot.capital.source === 'embedded_manifest' && projectCityMapSnapshot.capital.workspace_key === undefined ? 'loading' : 'project-not-found'
      : selectedProjectMap.status === 'unavailable'
        ? 'unavailable'
        : selectedProjectMap.source === 'embedded_manifest' ? 'loading' : 'available'
  const selectedProjectIdForDetail = selectedHiveProject?.projectId ?? null
  const selectedHiveActiveAgents = useMemo(
    () => activeAgentsForProject(
      hive?.activeAgents ?? EMPTY_ACTIVE_AGENTS,
      selectedHiveProject?.projectId,
      hive?.projects.length ?? 0
    ),
    [hive?.activeAgents, hive?.projects.length, selectedHiveProject?.projectId]
  )
  const [hoveredTaskChildId, setHoveredTaskChildId] = useState<string | null>(null)
  const [cinemaMode, setCinemaMode] = useState(false)
  const selectedActivityAgentId = selectedHiveActiveAgents.some((agent) => agent.id === activityAgentId)
    ? activityAgentId : ''
  const selectActivityAgent = (id: string | null): void => {
    setActivityAgentId(id ?? '')
    setActivityRunFilter(null)
    if (id) {
      taskTabChosen.current = true
      setHivePanel('activity')
    }
  }
  const exactRunFilter = activityRunFilter?.projectId === selectedProjectIdForDetail ? activityRunFilter : null
  const activity = groupHiveActivity(exactRunFilter
    ? visibleActivity.filter((entry) => exactRunFilter.ids.includes(entry.taskId))
    : selectedActivityAgentId
      ? visibleActivity.filter((entry) => entry.taskId === selectedActivityAgentId)
      : visibleActivity)
  const latestHiveTerminalKey = events.reduce((latest, event) => {
    if (!event.taskId.startsWith('eva-pulse-') || !['task.completed', 'task.failed', 'task.stopped'].includes(event.eventType)) return latest
    return event.sequenceId > latest.sequenceId ? { sequenceId: event.sequenceId, taskId: event.taskId } : latest
  }, { sequenceId: 0, taskId: '' })
  const hiveDetailEvent = events.find((event) => {
    if (event.eventType !== 'hive_project.detail') return false
    return eventBody(event)['project_id'] === selectedProjectIdForDetail
  })
  const taskRuns = useMemo(() => {
    if (!selectedProjectIdForDetail) return null
    // A reply from an earlier request can arrive out of order. Core's
    // observed-at value belongs to that projection, unlike arrival order.
    let latest: ReturnType<typeof readHiveTaskRuns> = null
    for (const event of events) {
      if (event.eventType !== 'hive_project.detail') continue
      const candidate = readHiveTaskRuns(eventBody(event), selectedProjectIdForDetail)
      if (candidate && (!latest || candidate.observedAtMs > latest.observedAtMs)) latest = candidate
    }
    return latest
  }, [events, selectedProjectIdForDetail])
  const selectedRunId = selectedTaskRun && selectedTaskRun.projectId === selectedProjectIdForDetail ? selectedTaskRun.id : null
  const selectedRun = selectHiveTaskRun(taskRuns, selectedRunId)
  // The card intentionally tracks the live/current run even while the user
  // inspects an older run in the Task tab.
  const currentRun = selectHiveTaskRun(taskRuns, null)
  const goalForRun = (run: HiveTaskRun | null): string | null => {
    if (!run) return null
    const prompt = [...localPrompts, ...historyPrompts].find((item) => item.taskId === run.id)?.text
      ?? promptForHiveTask(run.id, activityEvents)
    const goal = visibleHiveGoal(prompt)
    return goal ? shortText(goal, 180) : null
  }
  const waitingForRun = (run: HiveTaskRun | null): boolean => Boolean(run && (
    activeApprovalTaskIds.has(run.id) || run.children.some((child) => child.receiptVerified && activeApprovalTaskIds.has(child.id))))
  useEffect(() => {
    // Default to the useful task workspace once an actual run first arrives;
    // never steal the user's chosen tab on a later refresh.
    if (!taskTabChosen.current && currentRun?.status === 'running') {
      taskTabChosen.current = true
      setHivePanel('task')
    }
  }, [currentRun?.id, currentRun?.status])
  useEffect(() => {
    setSelectedTaskRun(null)
    setActivityRunFilter(null)
  }, [selectedProjectIdForDetail])
  const openCurrentTaskPanel = (): void => {
    taskTabChosen.current = true
    setSelectedTaskRun(null)
    setHivePanel('task')
    const panel = hiveWorkPanelRef.current
    panel?.querySelector<HTMLButtonElement>('[data-hive-panel-tab="task"]')?.focus({ preventScroll: true })
    // User-initiated navigation only: live task updates never move the viewport.
    panel?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' })
  }
  const openRunJournal = (run: HiveTaskRun): void => {
    if (!selectedProjectIdForDetail) return
    setActivityAgentId('')
    setActivityRunFilter({ projectId: selectedProjectIdForDetail, ids: [run.id, ...run.children.filter((child) => child.receiptVerified).map((child) => child.id)] })
    taskTabChosen.current = true
    setHivePanel('activity')
  }
  const hiveActivitySummary = selectedProjectIdForDetail
    ? readHiveActivitySummary(hiveDetailEvent, selectedProjectIdForDetail)
    : null
  const periodSummary = hiveActivitySummary?.periods[hiveSummaryPeriod] ?? null
  const modelActivity = periodSummary?.model_activity ?? null

  useEffect(() => {
    if (!api || !connected || !selectedProjectIdForDetail) {
      return
    }
    const refresh = (): void => {
      void api.invoke('core.hiveProjectDetail', {
        projectId: selectedProjectIdForDetail,
        includeAgents: true,
        includeChat: true,
        chatLimit: 50
      }).catch(() => undefined)
    }
    refresh()
    const timer = window.setInterval(refresh, 30_000)
    return () => window.clearInterval(timer)
  }, [api, connected, selectedProjectIdForDetail, latestHiveTerminalKey.sequenceId, latestHiveTerminalKey.taskId])

  const sceneWorld = useMemo<import('@shared/hive-city-map').HoneycombWorldState | undefined>(() => {
    if (!honeycombWorld || !selectedHoneycombCity) return undefined
    const activeAgents = selectedHiveActiveAgents
    const hasActiveAgentWork = activeAgents.some(
      (agent) => (agent.currentAction ?? '').trim().toLowerCase() !== 'completed'
    )
    const queenHasForegroundWork = queenTyping && !waitingApproval
    const hasForegroundWork = hasActiveAgentWork || queenHasForegroundWork
    const effectivePaused = (!proactiveEvolutionEnabled || paused || honeycombWorld.paused) && !hasForegroundWork
    const selectedWorld = selectHoneycombCityWorld(honeycombWorld, selectedHoneycombCity.id)
    if (!selectedWorld) return undefined
    const syncedWorld = syncLiveHiveWorld(selectedWorld, activeAgents, {
      paused: effectivePaused,
      queenWorking: hasForegroundWork
    })
    return syncedWorld
  }, [honeycombWorld, selectedHoneycombCity, selectedHiveActiveAgents, paused, proactiveEvolutionEnabled, queenTyping, waitingApproval])
  const dispatchByAgent = new Map(sceneWorld?.activeDispatches.map((item) => [item.agentId, item] as const))
  const busyNodes = sceneWorld?.cities.flatMap((city) =>
    city.sectors.flatMap((sector) => sector.agents.filter((node) => node.busy))
  ) ?? []
  const liveProjectMap = selectedProjectMap?.source === 'live_workspace'
    && ((selectedHoneycombCity?.modules.length ?? 0) === 0 || selectedProjectMap.status === 'partial' || selectedProjectMap.status === 'stale')
    ? selectedProjectMap
    : null
  const minuteLimit = connected && !codexHiveActive && budget.historyAvailable && budget.observedWindows.minute && budget.limits.rpm > 0
    ? { used: budget.requestsLastMinute, cap: budget.limits.rpm }
    : null

  const overviewProjectCount = typeof projectOnlineLabel === 'number' ? projectOnlineLabel : null
  const overviewCapacity = connected && projectParallelLimitEnforced && selectedHiveProject ? selectedConfiguredLimit ?? null : null
  const overviewCapacityLabel = overviewCapacity === 0 ? translate('Авто') : overviewCapacity ?? '—'
  const overviewBreakdown = overviewAgentBreakdown(overviewProjectCount, selectedHiveActiveAgents)
  const overviewPercent = overviewProjectCount !== null && overviewCapacity !== null && overviewCapacity > 0
    ? Math.max(0, Math.min(100, 100 * overviewProjectCount / overviewCapacity)) : null
  const overviewActiveTasks = activeTasks
  // Task graph rows do not establish an authoritative Hive execution queue.
  // Do not request or count them as such. Host measurements are Core-owned;
  // the daemon's preferred Hive state is deliberately not their source.
  const hostNow = Date.now()
  const currentHost = hostSample && hostNow >= hostSample.observedAtMs && hostNow - hostSample.observedAtMs <= HIVE_HOST_MAX_AGE_MS ? hostSample : null
  const rawHost = coreHiveStateEvent ? eventBody(coreHiveStateEvent)['host_resources'] : null
  const displayHostMetric = (
    key: 'cpu' | 'memoryAvailable' | 'storageFree' | 'gpu',
    wireKey: string,
    invert = false
  ): { percent: number | null; stale: boolean } => {
    const percent = currentHiveHostPercent(currentHost?.[key], hostNow, invert)
    if (percent !== null) return { percent, stale: false }
    const cached = lastHostSample?.[key]
    if (!connected || !lastHostSample || !cached || hostNow < cached.observedAtMs ||
      hostNow - cached.observedAtMs > HIVE_HOST_LAST_KNOWN_MS ||
      hostNow - lastHostSample.observedAtMs > HIVE_HOST_LAST_KNOWN_MS) return { percent: null, stale: false }
    // An older replay or explicit malformed/unsupported measurement must not
    // resurrect cached values. Only a missing projection or a matching sample
    // whose freshness expired can be displayed as visibly last-known.
    const wire = rawHost && typeof rawHost === 'object' && !Array.isArray(rawHost)
      ? (rawHost as Record<string, unknown>)[wireKey] : null
    const sameSample = hostSample?.observedAtMs === lastHostSample.observedAtMs
    const explicitlyStale = wire !== null && typeof wire === 'object' && !Array.isArray(wire) &&
      (wire as Record<string, unknown>)['status'] === 'stale' &&
      (wire as Record<string, unknown>)['observed_at_ms'] === cached.observedAtMs
    const expiredMetric = hostSample?.[key]?.observedAtMs === cached.observedAtMs &&
      hostNow > cached.expiresAtMs
    if (rawHost != null && !(sameSample && (explicitlyStale || expiredMetric))) return { percent: null, stale: false }
    return { percent: Math.round(invert ? 100 - cached.value : cached.value), stale: true }
  }
  const overviewHost = [
    { label: 'CPU', ...displayHostMetric('cpu', 'cpu_percent') },
    { label: 'RAM', ...displayHostMetric('memoryAvailable', 'memory_available_percent', true) },
    { label: 'GPU', ...displayHostMetric('gpu', 'gpu_percent') },
    { label: translate('Диск'), ...displayHostMetric('storageFree', 'storage_free_percent', true) }
  ]
  const hostValueLabel = (percent: number | null, stale = false): string => percent === null ? '—' : `${stale ? '~' : ''}${percent}%`
  const overviewRpm = connected && !codexHiveActive && budget.historyAvailable && budget.observedWindows.minute
    ? `${budget.requestsLastMinute} / ${budget.limits.rpm > 0 ? budget.limits.rpm : '—'}` : '—'
  const overviewBudget = connected && !codexHiveActive && spentUsd !== null
    ? `${spentLabel} / ${dailyBudgetUsd > 0 ? `$${dailyBudgetUsd.toFixed(2)}` : '—'}` : '—'
  const overviewWindows = connected && !codexHiveActive && budget.historyAvailable ? [
    `${translate('за 4 часа')}: ${budget.observedWindows.fourHours ? budget.requestsLast4Hours : '—'} / ${(budget.limits.rp4h ?? 0) > 0 ? budget.limits.rp4h : '—'}`,
    `${translate('за сутки')}: ${budget.observedWindows.day ? budget.requestsLastDay : '—'} / ${budget.limits.rpd > 0 ? budget.limits.rpd : '—'}`
  ].join(' · ') : null

  return (
    <section className="hive-console" aria-label={translate('Улей (Hive)')}>
      <div className={`hive-stage hive-stage--dashboard${cinemaMode ? ' hive-stage--cinema' : ''}`}>
        <header className="hive-toolbar">
          {hiveProjects.length > 0 ? (
            <label className="hive-toolbar__project" htmlFor="hive-world-project-select" data-testid="hive-project-switcher">
              <select
                id="hive-world-project-select"
                aria-label={translate('Выбор проекта Улья')}
                title={selectedHiveProject?.name ?? translate('Проект не выбран')}
                value={selectedHiveProject?.projectId ?? ''}
                onChange={(event) => {
                  setSelectedHiveProjectId(event.target.value)
                  setActivityAgentId('')
                }}
              >
                {selectedHiveProject === null ? <option value="" disabled>{translate('Выберите проект')}</option> : null}
                {hiveProjects.map((project) => (
                  <option key={project.projectId} value={project.projectId}>
                    {project.name}
                  </option>
                ))}
              </select>
              <span className="hive-toolbar__study" data-testid="hive-project-survey-status"
                data-phase={selectedSurveyPhase ?? 'unknown'}
                title={selectedLastSurveyAt ? `${translate(surveyPhaseLabel(selectedSurveyPhase))} · ${new Date(selectedLastSurveyAt).toLocaleString()}`
                  : translate(surveyPhaseLabel(selectedSurveyPhase))}>
                {translate(surveyPhaseLabel(selectedSurveyPhase))}
              </span>
            </label>
          ) : null}
          {selectedHiveProject ? (
            <button type="button" className="hive-link-button hive-toolbar__project-action"
              data-testid="hive-toolbar-project-action"
              aria-label={`${translate(selectedLifecycleOperation === 'start' ? 'Запустить проект'
                : selectedLifecycleOperation === 'resume' ? 'Возобновить проект'
                  : selectedLifecycleOperation === 'pause' ? 'Приостановить проект' : 'Состояние неизвестно')} ${selectedHiveProject.name}`}
              disabled={!connected || watchedReposBusy || projectLifecyclePending !== null || !selectedCoreProject || selectedLifecycleOperation === null}
              onClick={() => { if (selectedCoreProject && selectedLifecycleOperation) void setProjectLifecycle(selectedCoreProject.projectId, selectedLifecycleOperation) }}>
              {translate(projectLifecyclePending && projectLifecyclePending.projectId === selectedCoreProject?.projectId ? 'Сохранение…'
                : selectedLifecycleOperation === 'start' ? 'Запустить проект'
                  : selectedLifecycleOperation === 'resume' ? 'Возобновить' : selectedLifecycleOperation === 'pause' ? 'Пауза' : 'Недоступно')}
            </button>
          ) : null}
          <div className="hive-toolbar__status">
            <span className={`hive-toolbar__indicator${workingAgentCount > 0 && !paused && !waitingApproval
                ? ' is-working'
                : paused || observationStatus === 'waiting_for_limits' ? ' is-waiting' : queenWorking ? ' is-working' : ''}`}
              data-testid={workingAgentCount > 0 ? 'hive-active-work-status' : undefined}>
              {workingAgentCount > 0 && !paused && !waitingApproval
                ? translate('Агенты работают')
                : translate(observationLimitLabel ?? gitSyncReasonLabel ?? (paused ? 'Ожидает (лимиты)' : observationStatusLabel))}
            </span>
            {workingAgentCount > 0 && !paused && !waitingApproval && observationStatus ? (
              <span className={`hive-toolbar__indicator${observationStatus === 'waiting_for_limits' ? ' is-waiting' : ''}`}>{translate(observationStatusLabel)}</span>
            ) : null}
            <span className="hive-toolbar__workers" title={translate(projectParallelLimitEnforced ? 'Работающие агенты выбранного проекта / настроенный максимум этого проекта. Весь улей показывает работающих агентов во всех проектах. Это не число занятых или свободных слотов.' : 'Работающие агенты выбранного проекта и всего улья. Настроенное значение не подтверждает предел для проекта. Фактическая параллельность зависит от исполнителя, лимитов и независимости задач.')} data-testid="hive-parallel-capacity">
              <span>{workerSummaryLabel}</span>
            </span>
            {codexHiveActive ? <span className="hive-toolbar__workers" title={translate('Ограничение одного пакета не является общим лимитом проекта или квотой подписки. Доступность может меняться.')}>{codexBatchLabel}</span> : null}
            <div className="hive-toolbar__overview" aria-label={translate('Обзор Улья')}>
              <span title={translate('Весь улей:')}>{translate('Задачи:')} {overviewActiveTasks}</span>
              <span title={translate('Нет подтверждённой очереди Улья')}>{translate('Очередь:')} —</span>
              <span data-testid="hive-overview-budget">{translate('Бюджет:')} {overviewBudget}</span>
              <span>{`RPM: ${overviewRpm}`}</span>
              <span title={translate(overviewHost.some(({ stale }) => stale) ? 'Последний замер — данные устарели' : 'Ресурсы системы')} data-testid="hive-overview-host-summary">{overviewHost.map(({ label, percent, stale }) => `${label} ${hostValueLabel(percent, stale)}`).join(' · ')}</span>
            </div>
          </div>
          <div className="hive-console__controls">
            {!connected ? (
              <span className={`status-pill status-pill--${connection}`}>
                {translate(HIVE_CONNECTION_LABELS[connection])}
              </span>
            ) : null}
          <label className="hive-settings-toggle hive-toolbar__autonomy" htmlFor="queen-autonomy-toggle">
            <span>{translate('Автономность Королевы')}</span>
            <input
              id="queen-autonomy-toggle"
              type="checkbox"
              role="switch"
              aria-label={translate('Автономность Королевы')}
              checked={proactiveEvolutionEnabled}
              disabled={!connected || proactiveEvolutionBusy}
              onChange={(changeEvent) => void toggleProactiveEvolution(changeEvent.target.checked)}
            />
          </label>
            {drainSupported && proactiveEvolutionEnabled ? (
              <button
                type="button"
                className="hive-link-button"
                disabled={!connected || proactiveEvolutionBusy}
                title={translate(autonomousAdmissionPaused
                  ? 'Разрешить новые автономные циклы'
                  : 'Не запускать новые циклы; уже допущенные продолжат работу.')}
                onClick={() => void changeAutonomyMode(autonomousAdmissionPaused ? 'run' : 'drain')}
              >
                {translate(autonomousAdmissionPaused ? 'Продолжить циклы' : 'Остановить после текущих задач')}
              </button>
            ) : null}
            <button
              type="button"
              className={`hive-settings-trigger hive-chat-icon-btn${hiveChatOpen ? ' is-active' : ''}`}
              aria-label={translate('Написать Еве')}
              title={translate('Написать Еве')}
              aria-expanded={hiveChatOpen}
              aria-controls="hive-chat-drawer"
              onClick={() => setHiveChatOpen((open) => !open)}
            >
              <UiIcon name="message" size={16} />
              <span className="hive-chat-icon-btn__label">{translate('Написать Еве')}</span>
              {effectiveActiveApprovals.length > 0 ? (
                <span className="hive-chat-icon-btn__badge">{effectiveActiveApprovals.length}</span>
              ) : null}
            </button>
            <button
              type="button"
              className="hive-settings-trigger"
              ref={hiveSettingsTriggerRef}
              aria-label={translate('Настройки улья')}
              title={translate('Настройки улья')}
              aria-expanded={hiveSettingsOpen}
              onClick={() => setHiveSettingsOpen(true)}
            >
              <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <circle cx="12" cy="12" r="3" />
                <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
              </svg>
            </button>
          </div>
        </header>

        {effectiveActiveApprovals.length > 0 || commandError || hasLocalProposals || proactiveEvolutionError ? (
          <div className="hive-hud-alerts">
            <LocalAssistantHiveProposals />
            {effectiveActiveApprovals.map((approval) => (
              <ApprovalRequest
                key={approval.approvalId}
                request={approval}
                busy={resolvingApprovalIds.has(approval.approvalId)}
                onResolve={(granted) => void approvalResolved(approval, granted)}
              />
            ))}
            {commandError ? <p role="alert" className="hive-console__error">{translate(commandError)}</p> : null}
            {proactiveEvolutionError ? <p role="alert" className="hive-console__error">{translate(proactiveEvolutionError)}</p> : null}
          </div>
        ) : null}
        {/* Reserve a stable live status slot: provider cooldown must never resize the map. */}
        <div className="hive-work-notices" role="status" aria-live="polite">
          {paused ? (
            <p className="hive-budget-card__notice">
              {`${translate(QUEEN_REASON_LABELS[hive?.queen.reason ?? ''] ?? hive?.queen.reason ?? 'лимит провайдера')} · ${formatWakeAt(wakeAtMs, Date.now())}`}
            </p>
          ) : null}
        </div>

        <section className="hive-hud-agents" aria-label={translate('Активные агенты')}>
          <div className="hive-panel__head hive-hud-agents__head">
            <div className="hive-hud-agents__title">
              <span
                className={`hive-hud-agents__dot${selectedHiveActiveAgents.length > 0 ? ' is-online' : ''}`}
                aria-hidden="true"
              />
              <h3>{translate('Активные агенты')} ({selectedHiveActiveAgents.length}){connected && selectedHiveProject?.activeAgentsCount != null
                && selectedHiveProject.activeAgentsCount > selectedHiveActiveAgents.length
                ? <small className="hive-hud-agents__scope" data-testid="hive-agent-projection-count">{translate('Показано')} {selectedHiveActiveAgents.length} {translate('из')} {selectedHiveProject.activeAgentsCount}</small> : null}</h3>
            </div>
          </div>
          {hiveLoading ? (
            <ul className="hive-agent-list hive-agent-list--loading" aria-label={translate('Загрузка агентов')}>
              {[1, 2, 3].map((item) => <li key={item}><HiveSkeleton className="hive-skeleton--agent" /></li>)}
            </ul>
          ) : selectedHiveActiveAgents.length > 0 ? (
            <ul className="hive-agent-list">
              {selectedHiveActiveAgents.map((agent) => {
                const agentName = hiveAgentDisplayName(agent.displayName || agent.id || translate('Агент улья'))
                const label = agent.displayName?.trim().toLowerCase()
                const matches = label ? busyNodes.filter((node) =>
                  node.name.trim().toLowerCase() === label || node.topic.trim().toLowerCase() === label
                ) : []
                const dispatch = dispatchByAgent.get(agent.id)
                  ?? (matches.length === 1 ? dispatchByAgent.get(matches[0]!.id) : undefined)
                const dispatchText = dispatch ? dispatchLabel(dispatch) : ''
                const actionText = agent.currentAction && !(dispatch && ['read', 'write', 'task', 'report'].includes(agent.currentAction))
                  ? hiveAgentActionLabel(agent.currentAction) : ''
                const primaryText = dispatchText || actionText
                const secondaryText = dispatch?.filePath || (dispatchText ? actionText : '')
                const session = agent.session
                const sessionLabel = session ? [session.backend === 'codex_cli' ? 'Codex CLI' : translate('API-провайдер'),
                  session.model, translate(HIVE_SESSION_STATUS_LABELS[session.status] ?? session.status)].join(' · ') : ''
                const cardLabel = [agentName, dispatchText, dispatch?.filePath, actionText, sessionLabel].filter(Boolean).join(' · ')
                return (
                  <li key={agent.id}>
                    <button
                      type="button"
                      className="hive-agent-button"
                      aria-label={cardLabel}
                      title={cardLabel}
                      aria-pressed={selectedActivityAgentId === agent.id}
                      onMouseEnter={() => setHoveredTaskChildId(agent.id)}
                      onMouseLeave={() => setHoveredTaskChildId(null)}
                      onClick={() => selectActivityAgent(selectedActivityAgentId === agent.id ? null : agent.id)}
                    >
                      <span className={`hive-agent-button__avatar hive-activity-row__agent--${hiveAgentColorIndex(agentName)}`} aria-hidden="true">
                        {hiveAgentMonogram(agentName)}
                      </span>
                      <span className="hive-agent-button__label">
                        <strong title={agentName}>{agentName}</strong>
                        <small className={`hive-agent-button__primary${dispatchText ? ' hive-agent-dispatch' : ''}`}
                          title={primaryText || undefined} aria-hidden={!primaryText || undefined}>{primaryText}</small>
                        <small className={`hive-agent-button__detail${dispatch?.filePath ? ' hive-agent-path' : ''}`}
                          title={[sessionLabel, secondaryText].filter(Boolean).join(' · ') || undefined} aria-hidden={!secondaryText && !session || undefined}>
                          {session ? <span className="hive-agent-session-badge" data-session-status={session.status}
                            data-testid="hive-agent-session" title={sessionLabel}>{session.backend === 'codex_cli' ? 'Codex CLI' : 'API'}</span> : null}
                          {secondaryText}
                        </small>
                      </span>
                      <span className="hive-agent-button__activity" aria-hidden="true">
                        {!FINISHED_AGENT_ACTIONS.has(agent.currentAction.trim().toLowerCase()) ? (
                          <span className="hive-agent__eq"><i /><i /><i /><i /></span>
                        ) : null}
                      </span>
                    </button>
                  </li>
                )
              })}
            </ul>
          ) : (
            <p className="hive-empty hive-hud-agents__empty">
              {connected
                ? translate('Активных агентов нет.')
                : translate('Core недоступен — ожидается актуальная проекция.')}
            </p>
          )}
        </section>
        <section className="hive-stage__departments" aria-label={translate('Департаменты улья')}>
          <HiveCurrentGoal data={taskRuns} run={currentRun} selectedId={null} title={goalForRun(currentRun)}
            connected={connected} waiting={waitingForRun(currentRun)} onOpenTask={openCurrentTaskPanel} />
          <header className="hive-map-heading">
            <h3><UiIcon name="workflow" size={16} />{translate('Карта проекта')}</h3>
            <ul className="hive-map-legend" aria-label={translate('Цвета пульсов')}>
              {([
                [HIVE_PULSE_COLORS.read, 'Чтение'],
                [HIVE_PULSE_COLORS.write, 'Запись'],
                [HIVE_PULSE_COLORS.report, 'Отчёт'],
                [HIVE_PULSE_COLORS.analysis, 'Анализ'],
                [HIVE_PULSE_COLORS.decision, 'Решение']
              ] as const).map(([color, label]) => (
                <li key={label}><i aria-hidden="true" style={{ backgroundColor: color }} />{translate(label)}</li>
              ))}
            </ul>
            <button
              type="button"
              className="hive-map-cinema-btn"
              aria-pressed={cinemaMode}
              title={translate(cinemaMode ? 'Вернуть боковые панели' : 'Развернуть космос на весь экран')}
              onClick={() => setCinemaMode((prev) => !prev)}
            >
              {translate(cinemaMode ? 'Вернуть панели' : 'Чистый космос')}
            </button>
          </header>
          <HivePulseScene
            key={selectedHiveProject?.projectId}
            status={observationStatus}
            activeAgentsOnly
            overview
            selectedAgentId={hoveredTaskChildId || selectedActivityAgentId || null}
            onAgentSelectionChange={selectActivityAgent}
            world={sceneWorld}
            projectMap={liveProjectMap}
            projectName={selectedHiveProject?.name}
            projectPath={selectedHiveProject?.path}
            mapUnavailableReason={selectedProjectMap?.source === 'live_workspace' ? selectedProjectMap.reason : null}
            oneShotDispatches={!simulation || simulation.singlePass === true}
            timeScale={simulation?.timeScale}
            studioProfile={simulation?.sceneProfile}
            studioCapture={simulation?.sceneCapture}
            mapAvailability={simulation ? 'available' : cityMapAvailability}
            queenWorking={queenWorking}
            activeAgents={selectedHiveActiveAgents}
            approvalIds={activeApprovalTaskIds}
            outcomes={rawActivity.filter((entry) => entry.eventType === 'task.failed' || entry.eventType === 'task.completed')}
            projectActiveAgentsCount={selectedHiveProject?.activeAgentsCount ?? undefined}
          />
        </section>

        <aside className="hive-work-panel" id="hive-work-panel" ref={hiveWorkPanelRef}>
          <div className="hive-work-panel__tabs" role="group" aria-label={translate('Панель Улья')}>
            {([['task', 'Задача'], ['activity', 'Активность'], ['summary', 'Сводка'], ['settings', 'Настройки']] as const).map(([id, label]) => (
              <button key={id} type="button" data-hive-panel-tab={id} title={translate(label)} aria-pressed={hivePanel === id} onClick={() => {
                taskTabChosen.current = true
                setHivePanel(id)
              }}>
                {translate(label)}
              </button>
            ))}
          </div>
          <div className="hive-work-panel__body hive-work-panel__body--task" hidden={hivePanel !== 'task'}>
            <HiveTaskPanel data={taskRuns} run={selectedRun} selectedId={selectedRunId} title={goalForRun(selectedRun)}
              connected={connected} waiting={waitingForRun(selectedRun)}
              onSelect={(id) => setSelectedTaskRun(id && selectedProjectIdForDetail ? { projectId: selectedProjectIdForDetail, id } : null)}
              onJournal={openRunJournal}
              onHoverChild={setHoveredTaskChildId}
              onSelectChild={(id) => selectActivityAgent(selectedActivityAgentId === id ? null : id)}
              colorClassForChild={(_id, name) => `hive-activity-row__agent--${hiveAgentColorIndex(name)}`}
              nameForChild={(id) => {
                const child = selectedHiveActiveAgents.find((agent) => agent.id === id)
                return child?.displayName ? hiveAgentDisplayName(child.displayName) : null
              }} />
          </div>
          <div className="hive-work-panel__body hive-work-panel__body--summary" hidden={hivePanel !== 'summary'}>
            <section className="hive-summary-card" aria-label={translate('Сводка работы Улья')}>
              <div className="hive-summary-card__heading">
                <div>
                  <strong>{selectedHiveProject?.name ?? translate('Проект не выбран')}</strong>
                </div>
                <span className="hive-summary-card__scope">{translate('по проекту')}</span>
              </div>
              <div className="hive-summary-card__periods" role="group" aria-label={translate('Период сводки')}>
                {([
                  ['day', 'Сутки'],
                  ['week', 'Неделя'],
                  ['month', 'Месяц']
                ] as const).map(([value, label]) => (
                  <button
                    key={value}
                    type="button"
                    className={hiveSummaryPeriod === value ? 'is-active' : undefined}
                    aria-pressed={hiveSummaryPeriod === value}
                    onClick={() => setHiveSummaryPeriod(value)}
                  >
                    {translate(label)}
                  </button>
                ))}
              </div>
              {periodSummary ? (
                <>
                  <div className="hive-summary-card__metrics hive-summary-card__metrics--outcomes"
                    role="group"
                    aria-label={translate('Результаты за период')}
                  >
                    <div>
                      <strong>{periodSummary.tasks_started}</strong>
                      <span>{translate('Начато')}</span>
                    </div>
                    <div>
                      <strong>{periodSummary.tasks_completed}</strong>
                      <span>{translate('Завершено')}</span>
                    </div>
                    <div className={periodSummary.tasks_failed > 0 ? 'is-warning' : undefined}>
                      <strong>{periodSummary.tasks_failed}</strong>
                      <span>{translate('С ошибкой')}</span>
                    </div>
                    <div>
                      <strong>{periodSummary.tasks_stopped}</strong>
                      <span>{translate('Остановлено')}</span>
                    </div>
                  </div>
                  {periodSummary.tasks_successful != null && periodSummary.tasks_partial != null ? (
                    <div className="hive-summary-breakdown" aria-label={translate('Из завершённых задач')}>
                      <span>{translate('Из завершённых задач')}</span>
                      <div><strong>{periodSummary.tasks_successful}</strong> {translate('Успешно')}</div>
                      <div><strong>{periodSummary.tasks_partial}</strong> {translate('Частично')}</div>
                      {periodSummary.tasks_budget_exhausted ? <div><strong>{periodSummary.tasks_budget_exhausted}</strong> {translate('Исчерпан бюджет')}</div> : null}
                      {periodSummary.tasks_waiting_for_ci ? <div><strong>{periodSummary.tasks_waiting_for_ci}</strong> {translate('Ожидание CI')}</div> : null}
                      {periodSummary.tasks_other_completion ? <div><strong>{periodSummary.tasks_other_completion}</strong> {translate('Другой статус')}</div> : null}
                    </div>
                  ) : <p className="hive-summary-card__note">{translate('Завершения включают частичные результаты; разбивка статусов недоступна.')}</p>}
                  <section className="hive-summary-group" aria-label={translate('Разбор ошибок')}>
                    <h3>{translate('Разбор ошибок')}</h3>
                    <HiveSummaryFailures title={translate('Ошибки задач за период')} count={periodSummary.tasks_failed} rows={periodSummary.task_failure_details} />
                    <HiveSummaryFailures title={translate('Неудачные назначения за период')} count={periodSummary.child_failures} rows={periodSummary.child_failure_details} />
                    <p className="hive-summary-card__note">{translate('События задач и состояния дочерних назначений могут пересекаться. Их числа не складываются.')}</p>
                    {selectedHiveProject && selectedHiveProject.attentionCount > 0 ? (
                      <details className="hive-summary-card__details">
                        <summary>{translate('Недавний снимок Улья')}: {selectedHiveProject.attentionCount}</summary>
                        <p className="hive-summary-card__note">{translate('Снимок недавних неудачных назначений ограничен последними событиями и не зависит от выбранного периода.')}</p>
                      </details>
                    ) : null}
                  </section>
                  <section className="hive-summary-group" aria-label={translate('Модели и токены')}>
                    <h3>{translate('Модели и токены')}</h3>
                    <div className="hive-summary-group__row">
                      <div><strong>{measuredSummaryNumber(modelActivity?.total_tokens)}</strong><span>{translate('Всего токенов API')}</span></div>
                      <div><strong>{measuredSummaryNumber(modelActivity?.input_tokens)}</strong><span>{translate('Входные')}</span></div>
                      <div><strong>{measuredSummaryNumber(modelActivity?.output_tokens)}</strong><span>{translate('Выходные')}</span></div>
                    </div>
                    <div className="hive-summary-group__row">
                      <div><strong>{measuredSummaryNumber(modelActivity?.cached_input_tokens)}</strong><span>{translate('Из кеша')}</span></div>
                      <div><strong>{measuredSummaryNumber(modelActivity?.model_requests)}</strong><span>{translate('Отправок API')}</span></div>
                      <div><strong>{modelActivity?.mean_response_ms == null ? '—' : `${formatNumber(modelActivity.mean_response_ms)} ${translate('мс')}`}</strong><span>{translate('Средний ответ')}</span></div>
                    </div>
                    <div className="hive-summary-card__note">
                      {translate('Запущенные ходы Codex')}: <strong>{measuredSummaryNumber(modelActivity?.codex_logical_turns)}</strong>
                    </div>
                    {modelActivity?.usage_samples != null || modelActivity?.latency_samples != null ? (
                      <p className="hive-summary-card__note">
                        {modelActivity?.usage_samples != null ? `${translate('Отчёты о токенах')}: ${formatNumber(modelActivity.usage_samples)} · ${translate('кеш')}: ${measuredSummaryNumber(modelActivity.cache_samples)}` : translate('Расход токенов не подтверждён')}
                        {' · '}
                        {modelActivity?.latency_samples != null ? `${translate('Ответы с временем')}: ${formatNumber(modelActivity.latency_samples)}/${measuredSummaryNumber(modelActivity.model_requests)}` : translate('Время ответа не подтверждено')}
                      </p>
                    ) : <p className="hive-summary-card__note">{translate(modelActivity && (!modelActivity.usage_available || !modelActivity.requests_available)
                      ? 'Часть журнала измерений недоступна.' : 'Нет подтверждённых измерений моделей за период.')}</p>}
                    {modelActivity?.truncated || hiveActivitySummary?.truncated ? <p className="hive-summary-card__note">{translate('Показана только доступная часть истории.')}</p> : null}
                    <details className="hive-summary-card__details">
                      <summary>{translate('Как считаются метрики')}</summary>
                      <p className="hive-summary-card__note">{translate('Токены — только записанные отчёты API, кеш входит во входные. Запросы — подтверждённые отправки Core, не скрытые HTTP-повторы. Ходы Codex считаются отдельно; их токены и время не оценены. Прежняя история может быть неполной.')}</p>
                    </details>
                  </section>
                  <section className="hive-summary-group" aria-label={translate('Работа агентов')}>
                    <h3>{translate('Работа агентов')}</h3>
                    <div className="hive-summary-group__row">
                      <div>
                        <strong>{periodSummary.delegated_agents}</strong>
                        <span>{translate('подзадач')}</span>
                      </div>
                      <div>
                        <strong>{periodSummary.read_calls}</strong>
                        <span>{translate('Чтений и поисков')}</span>
                      </div>
                      <div>
                        <strong>{periodSummary.command_calls}</strong>
                        <span>{translate('Команд запущено')}</span>
                      </div>
                    </div>
                  </section>
                  <section className="hive-summary-group" aria-label={translate('Запись файлов')}>
                    <h3>{translate('Запись файлов')}</h3>
                    <div className="hive-summary-group__row">
                      <div>
                        <strong>{periodSummary.file_write_calls}</strong>
                        <span>{translate('Попыток записи')}</span>
                      </div>
                      <div>
                        <strong>{periodSummary.files_targeted}</strong>
                        <span>{translate('Целей записи')}</span>
                      </div>
                      <div>
                        <strong>{periodSummary.successful_file_writes}</strong>
                        <span>{translate('Успешных записей')}</span>
                      </div>
                    </div>
                    <details className="hive-summary-card__details">
                      <summary>{translate('Подробнее')}</summary>
                      <p className="hive-summary-card__note">
                        {hiveActivitySummary?.truncated
                          ? translate('Журнал большой: показаны данные из последних записей.')
                          : translate('Число файлов считается по целям вызовов записи; история до обновления может быть неполной.')}
                      </p>
                    </details>
                  </section>
                </>
              ) : (
                <div className="hive-summary-card__empty-state">
                  <span className="hive-summary-card__empty-mark" aria-hidden="true">
                    <UiIcon name="activity" size={22} />
                  </span>
                  <p className="hive-summary-card__empty">
                    {selectedHiveProject
                      ? connected ? translate('Сводка загружается или за период ещё нет задач.') : translate('Ожидается подключение Core.')
                      : translate('Зарегистрируй проект, чтобы увидеть его сводку.')}
                  </p>
                </div>
              )}
            </section>
          </div>
          <div className="hive-work-panel__body hive-work-panel__body--settings" hidden={hivePanel !== 'settings'}>
            <div className="hive-settings-quick-controls">
              {!codexHiveActive ? <label className="hive-settings-toggle" htmlFor="hive-reasoning-effort-select">
                <span>{translate('Уровень рассуждений')}</span>
                <select
                  id="hive-reasoning-effort-select"
                  aria-label={translate('Уровень рассуждений Улья')}
                  value={hiveReasoningEffort}
                  disabled={!connected || hiveReasoningBusy}
                  onChange={(changeEvent) =>
                    void changeHiveReasoningEffort(changeEvent.target.value as 'auto' | 'off' | 'low' | 'medium' | 'high' | 'xhigh' | 'max')
                  }
                >
                  <option value="auto">{translate('Авто')}</option>
                  <option value="off">{translate('Выкл')}</option>
                  <option value="low">{translate('Низкий')}</option>
                  <option value="medium">{translate('Средний')}</option>
                  <option value="high">{translate('Высокий')}</option>
                  <option value="max">{translate('Максимальный')}</option>
                </select>
              </label> : <span>Codex CLI · {savedHiveBackend.model || translate('Модель ещё не известна')}{savedHiveBackend.effort ? ` · ${hiveCodexEffortLabel(savedHiveBackend.effort)}` : ''}</span>}
            </div>
            <div className="hive-settings-quick-controls">
              <strong>{translate(codexHiveActive ? 'Лимиты Codex' : 'Лимиты провайдеров')}</strong>
              {codexHiveActive ? <HiveCodexLimitView view={hiveCodexView} admission={hiveCodexAdmission} /> :
                providerWindows.length ? providerWindows.map((line, index) => <div key={index}>{line}</div>) :
                <span>{translate('Нет данных о лимитах')}</span>}
            </div>
            <button type="button" className="hive-link-button" onClick={() => setHiveSettingsOpen(true)}>{translate('Все настройки Улья')}</button>
          </div>
          <section
            className={`hive-dock__card hive-dock__card--logs${allLogs ? ' hive-dock__card--logs-expanded' : ''}`}
            hidden={hivePanel !== 'activity'}
            aria-label={translate('Ход работы Королевы')}
          >
            <dl className="hive-work-panel__metrics">
              <div><dt>{translate('Задач в работе')}</dt><dd>{hiveLoading ? '—' : activeTasks}</dd></div>
              <div><dt>{translate('Среднее время')}</dt><dd>{hiveLoading ? '—' : averageTimeLabel}</dd></div>
              {nextObservationAtMs !== null ? (
                <div>
                  <dt>{translate('Проверка')}</dt>
                  <dd>{formatClock(nextObservationAtMs)}</dd>
                </div>
              ) : observationStatus === 'observing' || observationStatus === 'active' ? (
                <div>
                  <dt>{translate('Проверка')}</dt>
                  <dd className="hive-work-panel__metric-status">{translate('Наблюдение активно')}</dd>
                </div>
              ) : null}
            </dl>
            <div className="hive-panel__head">
              <h3>{translate('Ход работы Королевы')}</h3>
              <div className="hive-panel__actions">
                <button
                  type="button"
                  className="hive-link-button"
                  disabled={visibleActivity.length === 0 && logs.length === 0}
                  onClick={clearHiveLogs}
                >
                  {translate('Очистить')}
                </button>
              </div>
            </div>
            {exactRunFilter && <div className="hive-task-run-filter">
              <span>{translate('Доступные записи запуска (недавние события)')}</span>
              <button type="button" className="hive-link-button" onClick={() => setActivityRunFilter(null)}>{translate('Показать весь журнал')}</button>
            </div>}
            <select
              className="hive-activity-filter"
              aria-label={translate('Фильтр по агенту')}
              value={selectedActivityAgentId}
              onChange={(event) => selectActivityAgent(event.target.value || null)}
            >
              <option value="">{translate('Все агенты')}</option>
              {selectedHiveActiveAgents.map((agent) => (
                <option key={agent.id} value={agent.id}>{hiveAgentDisplayName(agent.displayName || agent.id)}</option>
              ))}
            </select>
            {activity.length ? (
              <ol className="hive-activity-list">
                {activity.map(({ entry, reads }) => (
                  <li key={entry.id} className={`hive-activity-row hive-activity-row--${entry.level}`} data-failed={entry.eventType === 'task.failed' || undefined}>
                    <div className="hive-activity-row__meta">
                      <span
                        className="hive-activity-row__kind"
                        title={HIVE_LOG_LABELS[entry.eventType] ?? entry.eventType}
                        aria-hidden="true"
                      >
                        <UiIcon name={hiveActivityEventIcon(entry.eventType, entry.level)} size={13} />
                      </span>
                      <span
                        className={`hive-activity-row__agent hive-activity-row__agent--${hiveAgentColorIndex(entry.actor)}`}
                        title={entry.actor}
                        aria-hidden="true"
                      >
                        {hiveAgentMonogram(entry.actor)}
                      </span>
                      <time>{entry.at}</time>
                    </div>
                    {reads.length > 1 ? (
                      <details className="hive-activity-details">
                        <summary>{entry.actor} · {translate('Запросы на чтение файлов')} ×{reads.length}</summary>
                        <ul>{reads.map((read) => <li key={read.id}>{localizedHiveLogDescription(read)}</li>)}</ul>
                      </details>
                    ) : entry.goal || entry.plan ? (
                      <details className="hive-activity-details">
                        <summary>{localizedHiveLogDescription(entry)}</summary>
                        {entry.goal ? <p><strong>{translate('Цель:')}</strong> {entry.goal}</p> : null}
                        {entry.plan ? <p><strong>{translate('План:')}</strong> {entry.plan}</p> : null}
                      </details>
                    ) : <span>{localizedHiveLogDescription(entry)}</span>}
                  </li>
                ))}
              </ol>
            ) : <p className="hive-empty hive-empty--compact">{translate('Действий пока нет.')}</p>}
            <details className="hive-technical-logs" onToggle={(event) => setAllLogs(event.currentTarget.open)}>
              <summary>{translate('Подробные логи')}</summary>
              <section aria-label={translate('Логи улья')}>
              <div className="hive-panel__head">
              <h3>{translate('Логи улья')}</h3>
              <div className="hive-panel__actions">
                {logs.length === 0 ? <span className="hive-badge">{translate('нет событий')}</span> : null}
                <button
                  type="button"
                  className="hive-link-button"
                  disabled={logs.length === 0}
                  onClick={() => void copyHiveLogs()}
                >
                  {translate(
                    logsCopyState === 'copied'
                      ? 'Скопировано'
                      : logsCopyState === 'failed'
                        ? 'Ошибка копирования'
                        : 'Копировать'
                  )}
                </button>
                <button
                  type="button"
                  className="hive-link-button"
                  disabled={!api || logs.length === 0 || logsExportState === 'saving'}
                  onClick={() => void exportHiveLogs()}
                >
                  {translate('Сохранить .md')}
                </button>
                {logsExportState !== 'idle' ? <span role="status">{translate(logsExportState === 'saving' ? 'Сохраняю…' : logsExportState === 'saved' ? 'Логи сохранены' : 'Ошибка сохранения логов')}</span> : null}
                <button
                  type="button"
                  className="hive-link-button"
                  disabled={logsExportState === 'saving'}
                  onClick={clearHiveLogs}
                >
                  {translate('Очистить')}
                </button>
              </div>
            </div>
            <ol ref={logListRef} className={`hive-log-list${allLogs ? ' hive-log-list--expanded' : ''}`}>
              {logs.map((entry) => {
                const description = localizedHiveLogDescription(entry)
                return (
                  <li key={entry.id} className={`hive-log-row hive-log-row--${entry.level}`}>
                    <span className="hive-log-row__icon" aria-hidden="true"><UiIcon name={HIVE_LOG_ICONS[entry.level]} size={14} /></span>
                    <time className="hive-log-row__time">{entry.at}</time>
                    <span className="hive-log-row__text" title={description}>{description}</span>
                  </li>
                )
              })}
            </ol>
            {logs.length === 0 ? <p className="hive-empty hive-empty--compact">{translate('Событий пока нет.')}</p> : null}
              </section>
            </details>
          </section>
        </aside>

        <details className="hive-overview" data-testid="hive-overview" open>
          <summary>{translate('Обзор Улья')}</summary>
          <div className="hive-overview__grid">
            <section className="hive-overview__card" aria-label={translate('Агенты по проекту')}>
              <h3><UiIcon name="chat" size={15} />{translate('Агенты')}</h3>
              <div className="hive-overview__split">
                <div className="hive-overview__ring" style={overviewPercent === null ? undefined : { background: `conic-gradient(var(--hive-green) ${overviewPercent}%, var(--bg-active) 0)` }}>
                  <div><strong data-testid="hive-overview-project-count">{overviewProjectCount ?? '—'}</strong><small> / {overviewCapacityLabel}</small></div>
                </div>
                <dl className="hive-overview__rows" data-testid="hive-overview-agent-breakdown">
                  {([['running', 'Работают'], ['waiting', 'Ожидают'], ['queued', 'В очереди'], ['failed', 'Ошибка']] as const).map(([state, label]) => (
                    <div key={state}><dt><i className={`hive-overview__dot--${state}`} aria-hidden="true" />{translate(label)}</dt><dd>{overviewBreakdown?.[state] ?? '—'}</dd></div>
                  ))}
                </dl>
              </div>
            </section>
            <section className="hive-overview__card" aria-label={translate('Очередь задач')} title={translate('Нет подтверждённой очереди Улья')}>
              <h3><UiIcon name="list-checks" size={15} />{translate('Очередь задач')}</h3>
              <div className="hive-overview__split">
                <div className="hive-overview__ring"><div><strong>—</strong><small>{translate('В очереди')}</small></div></div>
                <dl className="hive-overview__rows" data-testid="hive-overview-queue">
                  {([['failed', 'Высокий'], ['queued', 'Средний'], ['running', 'Низкий']] as const).map(([state, label]) => (
                    <div key={label}><dt><i className={`hive-overview__dot--${state}`} aria-hidden="true" />{translate(label)}</dt><dd>—</dd></div>
                  ))}
                </dl>
              </div>
            </section>
            <section className="hive-overview__card" aria-label={translate('Ресурсы системы')}>
              <h3><UiIcon name="activity" size={15} />{translate('Ресурсы системы')}</h3>
              <dl className="hive-overview__rows hive-overview__resources" data-testid="hive-overview-resources">
                {overviewHost.map(({ label, percent, stale }) => (
                  <div key={label} data-stale={stale} title={stale ? translate('Последний замер — данные устарели')
                    : label === translate('Диск') ? translate('Занятое место на измеренном томе') : undefined}>
                    <dt>{label}</dt><dd><span aria-hidden="true" className="hive-overview__track">
                      {percent !== null ? <i style={{ width: `${percent}%` }} /> : null}
                    </span>{hostValueLabel(percent, stale)}</dd>
                  </div>
                ))}
              </dl>
            </section>
            <section className="hive-overview__card" aria-label={translate('Активность Улья')}>
              <h3><UiIcon name="pulse" size={15} />{translate('Последние события')}</h3>
              <ol className="hive-overview__activity" data-testid="hive-overview-recent">
                {visibleActivity.slice(0, 4).map((entry) => {
                  const description = localizedHiveLogDescription(entry)
                  return <li key={entry.id} title={description}><UiIcon name={hiveActivityEventIcon(entry.eventType, entry.level)} size={12} /><span>{`${entry.at} · ${description}`}</span></li>
                })}
              </ol>
              {visibleActivity.length === 0 ? <small>{translate('Нет данных')}</small> : null}
            </section>
          </div>
        </details>

        <footer className="hive-provider-bar">
          <span className="hive-budget-card__provider-tag">{codexHiveActive ? 'Codex CLI' : snapshotBudgetLabel}</span>
          <span title={codexHiveActive ? savedHiveBackend.model ?? undefined : budget.model}>{(codexHiveActive ? savedHiveBackend.model : budget.model) ? `${translate('Текущая модель:')} ${codexHiveActive ? savedHiveBackend.model : budget.model}` : translate('Модель ещё не известна')}</span>
          <details className="hive-provider-bar__details">
            <summary>
              {minuteLimit ? (
                <>
                  <span>{`${translate('Лимит:')} ${minuteLimit.used} / ${minuteLimit.cap} ${translate('за минуту')}`}</span>
                  <span
                    className={`hive-provider-bar__meter${minuteLimit.used >= minuteLimit.cap ? ' is-full' : ''}`}
                    aria-hidden="true"
                    data-testid="hive-rpm-meter"
                  >
                    <i style={{ width: `${Math.min(100, 100 * minuteLimit.used / minuteLimit.cap)}%` }} />
                  </span>
                </>
              ) : translate('Лимиты')}
            </summary>
            <section className="hive-dock__card hive-dock__card--budget" aria-label={translate('Провайдер и лимиты')}>
              <div className="hive-budget-card">
                <div className="hive-budget-card__head">
                  <h3>{translate(codexHiveActive ? 'Лимиты Codex' : budget.dailyCostAvailable ? 'Бюджет и провайдер' : 'Провайдер и лимиты')}</h3>
                </div>
                {codexHiveActive ? <HiveCodexLimitView view={hiveCodexView} admission={hiveCodexAdmission} /> : <>
                {hiveLoading ? (
                  <div className="hive-budget-skeleton" aria-label={translate('Загрузка бюджета')}>
                    <HiveSkeleton className="hive-skeleton--line" /><HiveSkeleton className="hive-skeleton--bar" /><HiveSkeleton className="hive-skeleton--line hive-skeleton--wide" />
                  </div>
                ) : budget.dailyCostAvailable ? (
                  <>
                    <div className="hive-budget-card__spent">
                      <span>{translate('Потрачено сегодня')}</span>
                      <strong>{spentLabel} / ${dailyBudgetUsd.toFixed(2)}</strong>
                    </div>
                    <div
                      className="hive-progress"
                      role="progressbar"
                      aria-label={translate('Расход дневного бюджета')}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={spendPercent}
                    >
                      <span style={{ width: `${spendPercent}%` }} />
                    </div>
                    <p className="hive-budget-card__limit">
                      {translate('Лимит:')} ${dailyBudgetUsd.toFixed(2)}{translate('/день')} • {translate('Остаток:')} ${remainingUsd.toFixed(2)}
                    </p>
                    {hiveProjects.length > 0 ? (
                      <>
                        <small className="hive-settings-hint">
                          {translate('Общий дневной потолок для всех проектов.')}
                        </small>
                        <ul className="hive-budget-card__projects" data-testid="hive-budget-projects">
                          {hiveProjects.map((project) => (
                            <li key={project.projectId}>
                              <span>{project.name}</span>
                              <span>
                                {project.requestsToday} {translate('запр.')}
                                {project.dailyCostNanoUsd !== null ? ` · ${formatMoney(project.dailyCostNanoUsd)}` : ''}
                              </span>
                            </li>
                          ))}
                        </ul>
                      </>
                    ) : null}
                  </>
                ) : null}
                {(!hasTokenQuota || configuredCaps) ? (
                  <p className="hive-budget-card__requests">
                    {translate('Лимит запросов провайдера')}: {requestSummary}
                  </p>
                ) : null}
                {dailyTokenQuotaText ? (
                  <p className="hive-budget-card__requests">
                    {dailyTokenQuotaText}
                  </p>
                ) : null}
                {effectiveFallbackModel && !fallbackStatusText ? (
                  <p className="hive-budget-card__model">{translate('Модель резерва:')} {effectiveFallbackModel}</p>
                ) : null}
                {!configuredCaps && !hasTokenQuota ? (
                  <p className="hive-budget-card__requests">{translate('лимиты запросов не настроены')}</p>
                ) : null}
                {!budget.historyAvailable ? (
                  <p className="hive-budget-card__requests">{translate('история отправок недоступна')}</p>
                ) : null}
                {tokenQuotaStatusText ? <p className="hive-budget-card__routmy">{tokenQuotaStatusText}</p> : null}
                {fallbackStatusText ? <p className="hive-budget-card__routmy">{fallbackStatusText}</p> : null}
                {budget.exhausted ? <p className="hive-budget-card__notice">{translate('Лимит запросов исчерпан — Core приостановит отправку до сброса окна.')}</p> : null}
                </>}
              </div>
            </section>
          </details>
          {overviewWindows ? <span className="hive-provider-bar__flow" data-testid="hive-overview-flow">{overviewWindows}</span> : null}
        </footer>

        {hiveChatOpen ? (
          <>
            <div
              className="hive-chat-drawer__backdrop"
              aria-hidden="true"
              onClick={() => setHiveChatOpen(false)}
            />
            <aside id="hive-chat-drawer" className="hive-chat-drawer" aria-label={translate('Диалог с Королевой Евой')}>
              <div className="hive-panel__head hive-chat-drawer__head">
                <div className="hive-chat-drawer__title">
                  <HiveLotusMark size={20} />
                  <h2>{translate('Диалог с Королевой Евой')}</h2>
                </div>
                <div className="hive-panel__actions">
                  <button
                    type="button"
                    className="hive-link-button"
                    disabled={hiveChatMessages.length === 0}
                    onClick={clearHiveChat}
                  >
                    {translate('Очистить')}
                  </button>
                  <button
                    type="button"
                    className="hive-link-button"
                    onClick={() => void openHiveChat()}
                  >
                    {translate('Открыть чат Улья')}
                  </button>
                  <span className="hive-badge">
                    {translate(queenTyping ? 'в процессе' : 'на связи')}
                  </span>
                  <button
                    type="button"
                    className="hive-chat-drawer__close"
                    aria-label={translate('Закрыть диалог')}
                    onClick={() => setHiveChatOpen(false)}
                  >
                    <UiIcon name="x" size={16} />
                  </button>
                </div>
              </div>

              <div className="hive-chat__messages" role="log" aria-live="polite">
                {hiveChatMessages.length === 0 && effectiveActiveApprovals.length === 0 && !queenTyping ? (
                  <p className="hive-empty">{translate('Напиши Королеве Еве — здесь отобразятся последние сообщения диалога.')}</p>
                ) : null}
                {hiveChatMessages.map((message) => (
                  <div
                    key={message.id}
                    className={`hive-chat__message hive-chat__message--${message.role}${message.failed ? ' hive-chat__message--failed' : ''}`}
                  >
                    <span className="hive-chat__author">
                      {translate(message.role === 'user' ? 'Вы' : 'Королева Ева')}
                    </span>
                    {message.waitingForCi ? <strong className="message__note message__note--pending">{translate('Ожидание CI')}</strong> : null}
                    <p className="hive-chat__text">{message.text}</p>
                  </div>
                ))}
                {effectiveActiveApprovals.map((approval) => (
                  <div key={`chat-approval-${approval.approvalId}`} className="hive-chat__approval" data-testid="hive-chat-approval">
                    <div className="hive-chat__approval-body">
                      <span className="hive-chat__author">{translate('Запрос подтверждения')}</span>
                      <p className="hive-chat__text">{approval.summary}</p>
                      <small>{approval.toolName} · {approval.permission} · {approval.scope}</small>
                    </div>
                    <div className="hive-approval__actions">
                      <button
                        type="button"
                        className="hive-button hive-button--approve"
                        disabled={resolvingApprovalIds.has(approval.approvalId)}
                        onClick={() => void approvalResolved(approval, true)}
                      >
                        {translate('Разрешить')}
                      </button>
                      <button
                        type="button"
                        className="hive-button hive-button--reject"
                        disabled={resolvingApprovalIds.has(approval.approvalId)}
                        onClick={() => void approvalResolved(approval, false)}
                      >
                        {translate('Отклонить')}
                      </button>
                    </div>
                  </div>
                ))}
                {queenTyping ? (
                  <div className="hive-chat__typing" data-testid="queen-typing-indicator" role="status" aria-live="polite">
                    <span>{translate('Королева печатает')}</span>
                    <small className="hive-chat__activity" data-testid="queen-activity"> · {translate(queenActivity)}</small>
                    <span className="hive-chat__dots" aria-hidden="true">
                      <span />
                      <span />
                      <span />
                    </span>
                  </div>
                ) : null}
              </div>

              <form
                className="hive-chat__composer"
                onSubmit={(submitEvent) => {
                  submitEvent.preventDefault()
                  void sendHiveMessage()
                }}
              >
                <input
                  type="text"
                  className="hive-chat__input"
                  aria-label={translate('Сообщение Королеве Еве')}
                  placeholder={translate(selectedHiveProject ? 'Напиши задачу или вопрос Королеве Еве...' : 'Выберите проект')}
                  value={chatDraft}
                  onChange={(changeEvent) => setChatDraft(changeEvent.target.value)}
                  disabled={!connected || sendingMessage}
                />
                <button
                  type="submit"
                  className="hive-chat__send"
                  disabled={!connected || sendingMessage || !selectedHiveProject || chatDraft.trim().length === 0}
                >
                  <span className="hive-chat__send-icon" aria-hidden="true">➤</span>{translate('Отправить')}
                </button>
              </form>
            </aside>
          </>
        ) : null}
      </div>

      {hiveSettingsOpen ? createPortal(
        <div
          className="settings-modal hive-settings-overlay"
          role="presentation"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) closeHiveSettings()
          }}
        >
          <section
            className="settings-modal__window hive-settings-modal hive-settings-redesign"
            ref={hiveSettingsDialogRef}
            role="dialog"
            aria-modal="true"
            aria-labelledby="hive-settings-title"
            onKeyDown={(event) => {
              if (event.key === 'Escape') {
                event.preventDefault()
                event.stopPropagation()
                closeHiveSettings()
              } else if (event.key === 'Tab') {
                const focusable = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(
                  'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), summary, [tabindex="0"]'
                )).filter((element) => element.tabIndex >= 0
                  && element.closest('[hidden]') === null
                  && (element.tagName === 'SUMMARY' || element.closest('details:not([open])') === null))
                const first = focusable[0]
                const last = focusable.at(-1)
                if (first && last && event.shiftKey && document.activeElement === first) {
                  event.preventDefault()
                  last.focus()
                } else if (first && last && !event.shiftKey && document.activeElement === last) {
                  event.preventDefault()
                  first.focus()
                }
              }
            }}
          >
            <header className="settings-modal__header hive-settings-header">
              <div className="hive-settings-header__identity">
                <span className="hive-settings-header__icon" aria-hidden="true"><UiIcon name="settings" size={23} /></span>
                <div>
                  <h2 id="hive-settings-title">{translate('Настройки улья')}</h2>
                  <p>{translate('Проекты, модели и ресурсы одной системы')}</p>
                </div>
              </div>
              <button
                type="button"
                className="settings-modal__close"
                aria-label={translate('Закрыть настройки')}
                autoFocus
                onClick={closeHiveSettings}
              >
                <UiIcon name="x" size={18} />
              </button>
            </header>
            <nav
              className="hive-settings-tabs"
              role="tablist"
              aria-label={translate('Разделы настроек улья')}
              onKeyDown={(event) => {
                const tabs = ['projects', 'providers', 'limits'] as const
                const index = tabs.indexOf(hiveSettingsTab)
                const next = event.key === 'ArrowRight' ? tabs[(index + 1) % tabs.length]
                  : event.key === 'ArrowLeft' ? tabs[(index + tabs.length - 1) % tabs.length]
                    : event.key === 'Home' ? tabs[0] : event.key === 'End' ? tabs.at(-1) : undefined
                if (!next) return
                event.preventDefault()
                if (specialistNavigationBlocked()) return
                setHiveSettingsTab(next)
                event.currentTarget.querySelector<HTMLButtonElement>(`[data-hive-settings-tab="${next}"]`)?.focus()
              }}
            >
              {([
                ['projects', 'Проекты', 'folder'],
                ['providers', 'Провайдеры', 'globe'],
                ['limits', 'Лимиты и бюджет', 'pie-chart']
              ] as const).map(([id, label, icon]) => (
                <button
                  key={id}
                  id={`hive-settings-tab-${id}`}
                  data-hive-settings-tab={id}
                  type="button"
                  role="tab"
                  aria-selected={hiveSettingsTab === id}
                  aria-controls="hive-settings-panel"
                  tabIndex={hiveSettingsTab === id ? 0 : -1}
                  className={`hive-settings-tab${hiveSettingsTab === id ? ' hive-settings-tab--active' : ''}`}
                  onClick={() => { if (!specialistNavigationBlocked()) setHiveSettingsTab(id) }}
                >
                  <UiIcon name={icon} size={16} />
                  <span>{translate(label)}</span>
                </button>
              ))}
            </nav>
            <div className="hive-settings-statusline" aria-label={translate('Состояние автономности')}>
              <span className="hive-settings-statusline__item" data-active={hiveSelfToolsEnabled} data-testid="hive-self-tools-status">
                <span className="hive-settings-statusline__dot" aria-hidden="true" />
                {translate(!hive ? 'Инструменты развития: нет данных' : hiveSelfToolsEnabled ? 'Инструменты развития: включены' : 'Инструменты развития: выключены')}
              </span>
              <span className="hive-settings-statusline__item" data-active={Boolean(hive && proactiveEvolutionEnabled)} data-testid="hive-global-autonomy-status">
                <span className="hive-settings-statusline__dot" aria-hidden="true" />
                {translate(globalAutonomyLabel)}
              </span>
            </div>
            <div
              id="hive-settings-panel"
              key={hiveSettingsTab}
              className="settings-modal__content hive-settings-modal__body"
              data-hive-settings-tab={hiveSettingsTab}
              role="tabpanel"
              aria-labelledby={`hive-settings-tab-${hiveSettingsTab}`}
              tabIndex={0}
            >
              {hiveSettingsTab === 'projects' ? (
                <section className="hive-settings-section hive-settings-projects" data-testid="watched-repositories-section">
                  <div className="hive-settings-projects__header">
                    <div className="hive-settings-projects__intro">
                      <h3>{translate('Проекты Улья')} <span className="hive-settings-projects__count">{watchedRepositories.length}</span></h3>
                      <p className="hive-settings-modal__lead">{translate('Выберите разрешённые действия для каждого проекта.')}</p>
                    </div>
                    <button
                      type="button"
                      className="hive-settings-btn--primary hive-settings-projects__add"
                      disabled={!connected || watchedReposBusy}
                      onClick={() => void addWatchedRepository()}
                    >
                      <UiIcon name="folder-plus" size={17} />
                      {translate('Добавить проект')}
                    </button>
                  </div>
                  <details className="hive-settings-disclosure">
                    <summary>{translate('Как работают разрешения')}</summary>
                    <p>{translate('Запуск разрешает циклы только для этого проекта. Общая автономность Королевы управляется отдельно.')}</p>
                  </details>
                  {watchedRepositories.length > 0 ? (
                    <ul className="hive-watched-repos">
                      {watchedRepositories.map((repo) => {
                        const current = Object.entries(projectPermissions)
                          .find(([path]) => sameRepositoryPath(path, repo))?.[1]
                          ?? DEFAULT_HIVE_PROJECT_PERMISSIONS
                        const registered = hiveProjects.find((project) => sameRepositoryPath(project.path, repo))
                        const coreProject = coreHiveState?.projects.find((project) => project.projectId === registered?.projectId && sameRepositoryPath(project.path, repo))
                        const projectName = registered?.name?.trim() || repo.split(/[\\/]/).filter(Boolean).at(-1) || repo
                        const groups = [
                          ['Рабочая папка', 'folder', [
                            ['read', 'Чтение'],
                            ['edit', 'Редактирование'],
                            ['run_commands', 'Команды и тесты']
                          ]],
                          ['Версии и публикация', 'git-branch', [
                            ['commit', 'Коммиты'],
                            ['push', 'Отправка в Git']
                          ]],
                          ['Самостоятельная работа', 'sparkles', [
                            ['allow_self_tools', 'Инструменты развития']
                          ]]
                        ] as const
                        return (
                          <li key={repo} className="hive-watched-repos__item">
                            <header className="hive-project-card__header">
                              <span className="hive-project-card__icon" aria-hidden="true"><UiIcon name="folder" size={22} /></span>
                              <div className="hive-project-card__identity">
                                <h4 title={projectName}>{projectName}</h4>
                                <span className="hive-watched-repos__path" title={repo}>{repo}</span>
                                {coreProject ? <span className="hive-project-card__state" role="status">
                                  {translate(coreProject.paused === null || coreProject.permissions.allow_autonomous_pulse === null ? 'Состояние неизвестно'
                                    : !coreProject.permissions.allow_autonomous_pulse ? 'Не запущен'
                                      : coreProject.paused ? 'На паузе' : 'Разрешён')}
                                </span> : null}
                                {registered ? <span className="hive-project-card__state hive-project-card__study"
                                  data-phase={connected ? registered.surveyPhase ?? 'unknown' : 'unknown'}>
                                  {translate(surveyPhaseLabel(connected ? registered.surveyPhase : null))}
                                </span> : null}
                              </div>
                              {coreProject ? (
                                (() => {
                                  const operation = coreProject.paused === null || coreProject.permissions.allow_autonomous_pulse === null
                                    ? null
                                    : !coreProject.permissions.allow_autonomous_pulse
                                      ? 'start' as const
                                      : coreProject.paused ? 'resume' as const : 'pause' as const
                                  const actionLabel = operation === null ? 'Недоступно'
                                    : operation === 'start' ? 'Запустить проект'
                                      : operation === 'resume' ? 'Возобновить' : 'Пауза'
                                  return (
                                    <button
                                      type="button"
                                      className="hive-project-card__pause"
                                      aria-label={`${translate(operation === null ? 'Состояние неизвестно' : operation === 'start' ? 'Запустить проект' : operation === 'resume' ? 'Возобновить проект' : 'Приостановить проект')} ${repo}`}
                                      title={translate(operation === 'start' ? 'Разрешить автономные циклы только для этого проекта.' : operation === null ? 'Состояние проекта пока не подтверждено.' : 'Остановить новые назначения; текущая работа завершится безопасно.')}
                                      disabled={!connected || watchedReposBusy || projectLifecyclePending !== null || operation === null}
                                      onClick={() => { if (operation) void setProjectLifecycle(coreProject.projectId, operation) }}
                                    >
                                      {translate(projectLifecyclePending?.projectId === coreProject.projectId ? 'Сохранение…' : actionLabel)}
                                    </button>
                                  )
                                })()
                              ) : null}
                              <button
                                type="button"
                                className="hive-watched-repos__remove"
                                aria-label={`${translate('Удалить проект')} ${repo}`}
                                disabled={!connected || watchedReposBusy}
                                onClick={() => { if (!specialistNavigationBlocked()) void removeWatchedRepository(repo) }}
                              >
                                <UiIcon name="x" size={14} />
                                {translate('Удалить')}
                              </button>
                            </header>
                            <div className="hive-project-permissions" aria-label={`${translate('Разрешения проекта')} ${repo}`}>
                              {groups.map(([group, icon, permissions]) => (
                                <fieldset key={group} className="hive-project-permission-group">
                                  <legend><UiIcon name={icon} size={14} />{translate(group)}</legend>
                                  {permissions.map(([permission, label]) => (
                                    <label key={permission} className="hive-project-permission" data-enabled={current[permission]}>
                                      <input
                                        type="checkbox"
                                        aria-label={`${translate(label)} — ${repo}`}
                                        checked={current[permission]}
                                        disabled={!connected || watchedReposBusy}
                                        onChange={(event) => void updateProjectPermission(repo, permission, event.target.checked)}
                                      />
                                      <span>{translate(label)}</span>
                                    </label>
                                  ))}
                                </fieldset>
                              ))}
                            </div>
                            {coreProject?.maxParallelSubagents !== undefined ? (
                              <HiveProjectParallelLimitEditor key={`${coreProject.projectId}:parallel`} projectId={coreProject.projectId}
                                projectName={projectName} saved={coreProject.maxParallelSubagents} defaultLimit={configuredParallelLimit ?? null}
                                directBatchCeiling={coreProject.directBatchCeiling} connected={connected && !watchedReposBusy}
                                requestSnapshot={requestBackendSnapshot} />
                            ) : null}
                            {coreProject ? <HiveProjectInstructionEditor key={coreProject.projectId}
                              projectId={coreProject.projectId} projectName={projectName} enabled={connected && !watchedReposBusy} /> : null}
                            {coreProject ? <HiveProjectSpecialists key={coreProject.projectId+':specialists'} projectId={coreProject.projectId}
                              projectName={projectName} enabled={connected && !watchedReposBusy} /> : null}
                            <div className="hive-project-card__publication">
                              <label className="hive-project-push-policy">
                                <span>{translate('Публикация изменений в Git')}</span>
                                <select
                                  aria-label={`${translate('Режим Git push')} — ${repo}`}
                                  value={current.git_push_policy}
                                  disabled={!connected || watchedReposBusy}
                                  onChange={(event) => void updateProjectPushPolicy(repo, event.target.value as HiveGitPushPolicyView)}
                                >
                                  <option value="manual">{translate('Только вручную')}</option>
                                  <option value="after_each_commit">{translate('После каждого коммита')}</option>
                                  <option value="after_goal_completion">{translate('После завершения цели')}</option>
                                </select>
                              </label>
                              {current.git_push_policy !== 'manual' ? (
                                <p className="hive-project-card__notice"><UiIcon name="alert-triangle" size={15} />{translate('Автоматический режим включает разрешения Commit и Push.')}</p>
                              ) : null}
                              <details className="hive-settings-disclosure hive-settings-disclosure--compact">
                                <summary>{translate('Правила публикации')}</summary>
                                <p>{translate('Настройка Улья задаёт приоритет публикации и переопределяет противоречащие ей правила проекта.')}</p>
                              </details>
                            </div>
                          </li>
                        )
                      })}
                    </ul>
                  ) : (
                    <div className="hive-settings-projects__empty">
                      <UiIcon name="folder-plus" size={30} />
                      <p>{translate('Список сторонних проектов пуст.')}</p>
                      <small>{translate('Добавьте папку проекта, чтобы настроить разрешения.')}</small>
                    </div>
                  )}
                  {watchedReposError ? (
                    <p role="alert" className="hive-console__error">{translate(watchedReposError)}</p>
                  ) : null}
                </section>
              ) : null}

              {hiveSettingsTab === 'providers' ? (
                <>
                <HiveExecutionBackendSettings connected={connected && backendOwner !== null} saved={savedHiveBackend}
                  draftBackend={hiveBackendDraft} onBackendChange={setHiveBackendDraft} view={hiveCodexView}
                  admission={hiveCodexAdmission} resultEvent={hiveBackendResult} requestSnapshot={requestBackendSnapshot} />
                {!hideHiveApiSettings ? <div className="hive-settings-columns hive-provider-routes">
                  <section className="hive-settings-section hive-provider-route">
                    <h3 className="hive-settings-section__title"><UiIcon name="globe" size={17} />{translate('Основной маршрут')}</h3>
                <div className={`hive-settings-modal__grid${(hiveProviderProfile.trim() === 'literouter' || hiveProviderProfile.trim() === 'unorouter') ? ' hive-settings-modal__grid--with-tier' : ''}`}>
                  <label className="hive-provider" htmlFor="hive-provider-profile-select">
                    <span>{translate('Провайдер Улья')}</span>
                    <select
                      id="hive-provider-profile-select"
                      aria-label={translate('Провайдер Улья')}
                      value={hiveProviderProfile}
                      disabled={!connected || hiveProviderBusy}
                      onChange={(changeEvent) => {
                        setHiveProviderProfile(changeEvent.target.value)
                        setHiveProviderError(null)
                        setHiveProviderSaved(false)
                        setIsEditingMainKey(false)
                        setHiveApiKeyDraft('')
                        setHiveApiKeyError(null)
                        setHiveApiKeySaved(false)
                      }}
                    >
                      <option value="">{translate('По умолчанию (Rout.my)')}</option>
                      <option value="literouter">LiteRouter</option>
                      <option value="rout">Rout.my</option>
                      <option value="deepseek">DeepSeek</option>
                      <option value="unorouter">UnoRouter</option>
                      <option value="openai_compatible">OpenAI-Compatible</option>
                      <option value="openai_responses">OpenAI Responses</option>
                      <option value="ollama">Ollama</option>
                    </select>
                  </label>
                  {(hiveProviderProfile.trim() === 'literouter' || hiveProviderProfile.trim() === 'unorouter') ? (
                    <label className="hive-provider" htmlFor="hive-tier-select">
                      <span>{translate('Режим моделей Улья')}</span>
                      <select
                        id="hive-tier-select"
                        aria-label={translate('Режим моделей Улья')}
                        value={hiveTier}
                        disabled={!connected || hiveProviderBusy}
                        onChange={(changeEvent) => {
                          const nextTier = changeEvent.target.value as ModelTier
                          setHiveTier(nextTier)
                          if (hiveModelDraft.trim().length > 0) {
                            const isFree = hiveModelDraft.trim().endsWith(':free')
                            if ((nextTier === 'free' && !isFree) || (nextTier === 'paid' && isFree)) {
                              setHiveModelDraft('')
                            }
                          }
                          setHiveProviderError(null)
                          setHiveProviderSaved(false)
                        }}
                      >
                        <option value="free">{translate('Бесплатные (:free)')}</option>
                        <option value="paid">{translate('Платные')}</option>
                      </select>
                    </label>
                  ) : null}
                  <div className="hive-provider hive-settings-model">
                    <span>{translate('Модель Улья')}</span>
                    <div className="hive-settings-modal__row">
                      <HiveCatalogDropdown
                        label={translate('Модель Улья')}
                        models={hiveCatalogModels}
                        current={hiveModelDraft.trim()}
                        includeCurrent={((hiveProviderProfile.trim() !== 'literouter' && hiveProviderProfile.trim() !== 'unorouter') ||
                          (hiveTier === 'free' ? hiveModelDraft.trim().endsWith(':free') : !hiveModelDraft.trim().endsWith(':free')))}
                        disabled={!connected || hiveProviderBusy}
                        onSelect={(nextModel) => {
                          primaryModelDraftChangeRef.current = nextModel.trim()
                          setHiveModelDraft(nextModel)
                          const modelSettings = modelSettingsFor(savedPrimaryProviderConfigBase, nextModel)
                          const nextLimits = modelSettings?.limits ?? savedPrimaryProviderConfigBase?.limits
                          if (nextLimits) setHivePrimaryLimitsDraft(hiveLimitsDraftFromStored(nextLimits))
                          const nextQuotaConfigured = modelSettings?.tokenQuotaConfigured
                            ?? savedPrimaryProviderConfigBase?.tokenQuotaConfigured
                            ?? false
                          const nextQuota = modelSettings?.dailyTokenQuota ?? savedPrimaryProviderConfigBase?.dailyTokenQuota ?? 0
                          setHivePrimaryQuotaDraft(String(nextQuotaConfigured ? nextQuota : 0))
                          setHivePrimaryResetDraft(hiveResetDraftFromStored(
                            modelSettings?.resetSchedule ?? savedPrimaryProviderConfigBase?.resetSchedule
                              ?? { enabled: false, time_minutes: 0, utc_offset_hours: 0 }
                          ))
                          const primaryWeightKey = nextModel || '*'
                          const primaryWeights = savedPrimaryProviderConfigBase?.modelTokenWeights?.[primaryWeightKey]
                          setHivePrimaryTokenMultiplierDraft(
                            primaryWeights && primaryWeights.token_multiplier !== 1 ? String(primaryWeights.token_multiplier) : ''
                          )
                          setHivePrimaryCacheMultiplierDraft(
                            primaryWeights && primaryWeights.cache_token_multiplier !== 1 ? String(primaryWeights.cache_token_multiplier) : ''
                          )
                          setHiveProviderError(null)
                          setHiveProviderSaved(false)
                        }}
                      />
                      <button
                        type="button"
                        disabled={!connected || hiveProviderBusy}
                        onClick={() => void saveHiveProviderSettings()}
                      >
                        {translate(hiveProviderBusy ? 'Сохранение…' : 'Сохранить провайдер Улья')}
                      </button>
                    </div>
                  </div>
                </div>
                {hiveCatalogLoading ? <small role="status" className="hive-settings-hint">{translate('Загрузка каталога моделей…')}</small> : null}
                {hiveCatalogError ? <p role="alert" className="hive-console__error">{translate('Каталог моделей:')}{' '}{translate(hiveCatalogError)}</p> : null}
                {hiveProviderError ? (
                  <p role="alert" className="hive-console__error">{translate(hiveProviderError)}</p>
                ) : hiveProviderSaved ? (
                  <small role="status" className="hive-settings-hint">✓ {translate('Провайдер и модель Улья сохранены')}</small>
                ) : null}
                {providerLoading || (!providerError && providerSummary === null) ? (
                  <div className="hive-provider">
                    <span>{translate('API-ключ Улья (обязателен для работы Улья)')}</span>
                    <small role="status" className="hive-settings-hint">{translate('Загрузка настроек API-ключа…')}</small>
                  </div>
                ) : providerError ? (
                  <div className="hive-provider">
                    <span>{translate('API-ключ Улья (обязателен для работы Улья)')}</span>
                    <div className="hive-settings-modal__row">
                      <p role="alert" className="hive-console__error">{translate(providerError)}</p>
                      <button type="button" disabled={!connected} onClick={() => void refreshProviderSummary()}>
                        {translate('Повторить')}
                      </button>
                    </div>
                  </div>
                ) : hiveApiKeyConfigured && !isEditingMainKey ? (
                  <div className="hive-provider">
                    <span>{translate('API-ключ Улья (обязателен для работы Улья)')}</span>
                    <div className="hive-settings-modal__row">
                      <small role="status" className="hive-settings-hint hive-settings-hint--success">{translate('API-ключ сохранен ✓')}</small>
                      <button type="button" disabled={!connected} onClick={() => setIsEditingMainKey(true)}>{translate('Изменить')}</button>
                    </div>
                  </div>
                ) : (
                  <label className="hive-provider" htmlFor="hive-api-key-input">
                    <span>{translate('API-ключ Улья (обязателен для работы Улья)')}</span>
                    <div className="hive-settings-modal__row">
                      <input
                        id="hive-api-key-input"
                        type="password"
                        aria-label={translate('API-ключ Улья (обязателен для работы Улья)')}
                        value={hiveApiKeyDraft}
                        disabled={!connected || hiveApiKeyBusy}
                        onChange={(changeEvent) => {
                          setHiveApiKeyDraft(changeEvent.target.value)
                          setHiveApiKeyError(null)
                          setHiveApiKeySaved(false)
                        }}
                        placeholder="sk-..."
                      />
                      <button type="button" disabled={!connected || hiveApiKeyBusy} onClick={() => void saveHiveApiKey()}>
                        {translate(hiveApiKeyBusy ? 'Сохранение…' : 'Сохранить ключ')}
                      </button>
                      {isEditingMainKey ? <button type="button" disabled={hiveApiKeyBusy} onClick={() => { setHiveApiKeyDraft(''); setIsEditingMainKey(false) }}>{translate('Отмена')}</button> : null}
                    </div>
                  </label>
                )}
                {hiveApiKeyError ? (
                  <p role="alert" className="hive-console__error">{translate(hiveApiKeyError)}</p>
                ) : hiveApiKeySaved ? (
                  <small role="status" className="hive-settings-hint">✓ {translate('API-ключ Улья сохранён')}</small>
                ) : null}
              </section>

              <section className="hive-settings-section hive-provider-route">
                    <h3 className="hive-settings-section__title"><UiIcon name="repeat" size={17} />{translate('Резервный маршрут')}</h3>
                <div className={`hive-settings-modal__grid${(hiveFallbackProviderProfile.trim() === 'literouter' || hiveFallbackProviderProfile.trim() === 'unorouter') ? ' hive-settings-modal__grid--with-tier' : ''}`}>
                  <label className="hive-provider" htmlFor="hive-fallback-provider-profile-select">
                    <span>{translate('Резервный провайдер Улья')}</span>
                    <select
                      id="hive-fallback-provider-profile-select"
                      aria-label={translate('Резервный провайдер Улья')}
                      value={hiveFallbackProviderProfile}
                      disabled={!connected || hiveFallbackProviderBusy}
                      onChange={(changeEvent) => {
                        setHiveFallbackProviderProfile(changeEvent.target.value)
                        setHiveFallbackProviderError(null)
                        setHiveFallbackProviderSaved(false)
                        setIsEditingFallbackKey(false)
                        setHiveFallbackApiKeyDraft('')
                        setHiveFallbackApiKeyError(null)
                        setHiveFallbackApiKeySaved(false)
                      }}
                    >
                      <option value="">{translate('Отключён')}</option>
                      <option value="rout">Rout.my</option>
                      <option value="literouter">LiteRouter</option>
                      <option value="deepseek">DeepSeek</option>
                      <option value="unorouter">UnoRouter</option>
                      <option value="openai_compatible">OpenAI-Compatible</option>
                      <option value="openai_responses">OpenAI Responses</option>
                      <option value="ollama">Ollama</option>
                    </select>
                  </label>
                  {(hiveFallbackProviderProfile.trim() === 'literouter' || hiveFallbackProviderProfile.trim() === 'unorouter') ? (
                    <label className="hive-provider" htmlFor="hive-fallback-tier-select">
                      <span>{translate('Режим резервных моделей')}</span>
                      <select
                        id="hive-fallback-tier-select"
                        aria-label={translate('Режим резервных моделей')}
                        value={hiveFallbackTier}
                        disabled={!connected || hiveFallbackProviderBusy}
                        onChange={(changeEvent) => {
                          const nextTier = changeEvent.target.value as ModelTier
                          setHiveFallbackTier(nextTier)
                          if (hiveFallbackModelDraft.trim().length > 0) {
                            const isFree = hiveFallbackModelDraft.trim().endsWith(':free')
                            if ((nextTier === 'free' && !isFree) || (nextTier === 'paid' && isFree)) {
                              setHiveFallbackModelDraft('')
                            }
                          }
                          setHiveFallbackProviderError(null)
                          setHiveFallbackProviderSaved(false)
                        }}
                      >
                        <option value="free">{translate('Бесплатные (:free)')}</option>
                        <option value="paid">{translate('Платные')}</option>
                      </select>
                    </label>
                  ) : null}
                  <div className="hive-provider hive-settings-model">
                    <span>{translate('Резервная модель Улья')}</span>
                    <div className="hive-settings-modal__row">
                      <HiveCatalogDropdown
                        label={translate('Резервная модель Улья')}
                        models={hiveFallbackCatalogModels}
                        current={hiveFallbackModelDraft.trim()}
                        includeCurrent={((hiveFallbackProviderProfile.trim() !== 'literouter' && hiveFallbackProviderProfile.trim() !== 'unorouter') ||
                          (hiveFallbackTier === 'free' ? hiveFallbackModelDraft.trim().endsWith(':free') : !hiveFallbackModelDraft.trim().endsWith(':free')))}
                        disabled={!connected || hiveFallbackProviderBusy || hiveFallbackProviderProfile.trim().length === 0}
                        onSelect={(nextModel) => {
                          fallbackModelDraftChangeRef.current = nextModel.trim()
                          setHiveFallbackModelDraft(nextModel)
                          const modelSettings = modelSettingsFor(savedFallbackProviderConfigBase, nextModel)
                          const nextLimits = modelSettings?.limits ?? savedFallbackProviderConfigBase?.limits
                          if (nextLimits) setHiveFallbackLimitsDraft(hiveLimitsDraftFromStored(nextLimits))
                          const nextQuotaConfigured = modelSettings?.tokenQuotaConfigured
                            ?? savedFallbackProviderConfigBase?.tokenQuotaConfigured
                            ?? false
                          const nextQuota = modelSettings?.dailyTokenQuota ?? savedFallbackProviderConfigBase?.dailyTokenQuota ?? 0
                          setHiveFallbackQuotaDraft(String(nextQuotaConfigured ? nextQuota : 0))
                          setHiveFallbackResetDraft(hiveResetDraftFromStored(
                            modelSettings?.resetSchedule ?? savedFallbackProviderConfigBase?.resetSchedule
                              ?? { enabled: false, time_minutes: 0, utc_offset_hours: 0 }
                          ))
                          const fallbackWeightKey = nextModel || '*'
                          const fallbackWeights = savedFallbackProviderConfigBase?.modelTokenWeights?.[fallbackWeightKey]
                          setHiveFallbackTokenMultiplierDraft(
                            fallbackWeights && fallbackWeights.token_multiplier !== 1 ? String(fallbackWeights.token_multiplier) : ''
                          )
                          setHiveFallbackCacheMultiplierDraft(
                            fallbackWeights && fallbackWeights.cache_token_multiplier !== 1 ? String(fallbackWeights.cache_token_multiplier) : ''
                          )
                          setHiveFallbackProviderError(null)
                          setHiveFallbackProviderSaved(false)
                        }}
                      />
                      <button
                        type="button"
                        disabled={!connected || hiveFallbackProviderBusy}
                        onClick={() => void saveHiveFallbackProviderSettings()}
                      >
                        {translate(hiveFallbackProviderBusy ? 'Сохранение…' : 'Сохранить резервный провайдер')}
                      </button>
                    </div>
                  </div>
                </div>
                {hiveFallbackCatalogLoading ? <small role="status" className="hive-settings-hint">{translate('Загрузка каталога моделей…')}</small> : null}
                {hiveFallbackCatalogError ? <p role="alert" className="hive-console__error">{translate('Каталог резервных моделей:')}{' '}{translate(hiveFallbackCatalogError)}</p> : null}
                {hiveFallbackProviderError ? (
                  <p role="alert" className="hive-console__error">{translate(hiveFallbackProviderError)}</p>
                ) : hiveFallbackProviderSaved ? (
                  <small role="status" className="hive-settings-hint">✓ {translate('Резервный провайдер и модель Улья сохранены')}</small>
                ) : null}
                {hiveFallbackApiKeyConfigured && !isEditingFallbackKey ? (
                  <div className="hive-provider">
                    <span>{translate('Резервный API-ключ Улья')}</span>
                    <div className="hive-settings-modal__row">
                      <small role="status" className="hive-settings-hint hive-settings-hint--success">{translate('Резервный API-ключ сохранен ✓')}</small>
                      <button type="button" disabled={!connected} onClick={() => setIsEditingFallbackKey(true)}>{translate('Изменить')}</button>
                    </div>
                  </div>
                ) : (
                  <label className="hive-provider" htmlFor="hive-fallback-api-key-input">
                    <span>{translate('Резервный API-ключ Улья')}</span>
                    <div className="hive-settings-modal__row">
                      <input
                        id="hive-fallback-api-key-input"
                        type="password"
                        aria-label={translate('Резервный API-ключ Улья')}
                        value={hiveFallbackApiKeyDraft}
                        disabled={!connected || hiveFallbackApiKeyBusy || effectiveHiveFallbackProvider.length === 0}
                        onChange={(changeEvent) => {
                          setHiveFallbackApiKeyDraft(changeEvent.target.value)
                          setHiveFallbackApiKeyError(null)
                          setHiveFallbackApiKeySaved(false)
                        }}
                        placeholder="sk-..."
                      />
                      <button type="button" disabled={!connected || hiveFallbackApiKeyBusy || effectiveHiveFallbackProvider.length === 0} onClick={() => void saveHiveFallbackApiKey()}>
                        {translate(hiveFallbackApiKeyBusy ? 'Сохранение…' : 'Сохранить резервный ключ')}
                      </button>
                      {isEditingFallbackKey ? <button type="button" disabled={hiveFallbackApiKeyBusy} onClick={() => { setHiveFallbackApiKeyDraft(''); setIsEditingFallbackKey(false) }}>{translate('Отмена')}</button> : null}
                    </div>
                  </label>
                )}
                {hiveFallbackApiKeyError ? (
                  <p role="alert" className="hive-console__error">{translate(hiveFallbackApiKeyError)}</p>
                ) : hiveFallbackApiKeySaved ? (
                  <small role="status" className="hive-settings-hint">✓ {translate('Резервный API-ключ Улья сохранён')}</small>
                ) : null}
              </section>
                </div> : null}
                </>
              ) : null}

              {hiveSettingsTab === 'limits' ? (
                <>
                  {hideHiveApiSettings ? (
                    <section className="hive-settings-section hive-settings-limits-card">
                      <h3>{translate('Лимиты Codex')}</h3>
                      <HiveCodexLimitView view={hiveCodexView} admission={hiveCodexAdmission} />
                      {codexHiveActive ? <p className="hive-settings-hint">{codexBatchLabel}. {translate('Ограничение одного пакета не является общим лимитом проекта или квотой подписки. Доступность может меняться.')}</p> : null}
                      <small className="hive-settings-hint">{translate('Настройки API сохранены и вернутся при выборе API-провайдера.')}</small>
                    </section>
                  ) : <section className="hive-settings-section hive-settings-limits-card">
                    <h3>{translate('Лимиты запросов и токенов Улья')}</h3>
                    <small className="hive-settings-hint">{translate('Настройки действуют только на изолированные основной и резервный маршруты Улья. Ноль означает без ограничения.')}</small>
                    <label className="hive-provider" htmlFor="hive-request-interval-ms">
                      <span>{translate('Минимальный интервал запросов Улья, мс (0 = авто)')}</span>
                      <input
                        id="hive-request-interval-ms"
                        type="number"
                        min={0}
                        max={3_600_000}
                        step={1}
                        value={hiveRequestIntervalDraft}
                        disabled={!connected || hiveLimitsBusy}
                        onChange={(event) => {
                          setHiveRequestIntervalDraft(event.target.value)
                          setHiveLimitsError(null)
                          setHiveLimitsSaved(false)
                        }}
                      />
                    </label>
                    <small className="hive-settings-hint">
                      {translate('Авто: интервал по RPM. Ручное значение увеличивает минимум, не отменяя квоты провайдера.')}
                      {primaryLimitsEditorDraft.rpm > 0 ? ` ${Math.max(Math.ceil(60_000 / primaryLimitsEditorDraft.rpm), Number(hiveRequestIntervalDraft) || 0)} ms` : ''}
                    </small>
                    <div className="hive-settings-columns hive-limit-routes">
                      <HiveRequestLimitsEditor
                        title="Лимиты основного маршрута Улья"
                        prefix="hive-primary"
                        modelLabel={hiveModelDraft.trim() || translate('по умолчанию')}
                        limits={primaryLimitsEditorDraft}
                        quota={hivePrimaryQuotaDraft}
                        tokenMultiplier={hivePrimaryTokenMultiplierDraft}
                        cacheTokenMultiplier={hivePrimaryCacheMultiplierDraft}
                        resetSchedule={hivePrimaryResetDraft}
                        disabled={!connected || hiveLimitsBusy}
                        onLimitsChange={(draft) => {
                          setHivePrimaryLimitsDraft(draft)
                          setHivePrimaryLimitsEditedKey(primaryLimitsDraftKey)
                        }}
                        onQuotaChange={setHivePrimaryQuotaDraft}
                        onTokenMultiplierChange={setHivePrimaryTokenMultiplierDraft}
                        onCacheTokenMultiplierChange={setHivePrimaryCacheMultiplierDraft}
                        onResetScheduleChange={setHivePrimaryResetDraft}
                      />
                      <HiveRequestLimitsEditor
                        title="Лимиты резервного маршрута Улья"
                        prefix="hive-fallback"
                        modelLabel={hiveFallbackModelDraft.trim() || translate('по умолчанию')}
                        limits={hiveFallbackLimitsDraft}
                        quota={hiveFallbackQuotaDraft}
                        tokenMultiplier={hiveFallbackTokenMultiplierDraft}
                        cacheTokenMultiplier={hiveFallbackCacheMultiplierDraft}
                        resetSchedule={hiveFallbackResetDraft}
                        disabled={!connected || hiveLimitsBusy}
                        onLimitsChange={setHiveFallbackLimitsDraft}
                        onQuotaChange={setHiveFallbackQuotaDraft}
                        onTokenMultiplierChange={setHiveFallbackTokenMultiplierDraft}
                        onCacheTokenMultiplierChange={setHiveFallbackCacheMultiplierDraft}
                        onResetScheduleChange={setHiveFallbackResetDraft}
                      />
                    </div>
                <div className="hive-settings-modal__grid hive-settings-modal__grid--balanced">
                  <label className="hive-provider" htmlFor="hive-max-context-tokens-input">
                    <span>{translate('Макс. размер контекста Улья (токены, 0 = авто)')}</span>
                    <input
                      id="hive-max-context-tokens-input"
                      type="number"
                      min={0}
                      max={1_000_000_000}
                      step={1}
                      value={hiveMaxContextDraft}
                      disabled={!connected || hiveLimitsBusy}
                      onChange={(event) => {
                        setHiveMaxContextDraft(event.target.value)
                        setHiveLimitsError(null)
                        setHiveLimitsSaved(false)
                      }}
                    />
                  </label>
                  <label className="hive-provider" htmlFor="hive-context-compression-tokens-input">
                    <span>{translate('Сжатие контекста Улья при (токены, 0 = авто)')}</span>
                    <input
                      id="hive-context-compression-tokens-input"
                      type="number"
                      min={0}
                      max={1_000_000_000}
                      step={1}
                      value={hiveContextCompressionDraft}
                      disabled={!connected || hiveLimitsBusy}
                      onChange={(event) => {
                        setHiveContextCompressionDraft(event.target.value)
                        setHiveLimitsError(null)
                        setHiveLimitsSaved(false)
                      }}
                    />
                  </label>
                </div>
                <button type="button" disabled={!connected || hiveLimitsBusy} onClick={() => void saveHiveRequestLimits()}>
                  {translate(hiveLimitsBusy ? 'Сохранение…' : 'Сохранить лимиты Улья')}
                </button>
                {hiveLimitsError ? <p role="alert" className="hive-console__error">{translate(hiveLimitsError)}</p> : null}
                {hiveLimitsSaved ? <small role="status" className="hive-settings-hint">✓ {translate('Лимиты Улья сохранены')}</small> : null}
              </section>}

              <div className="hive-settings-columns hive-settings-compact-cards">
                  <section className="hive-settings-section hive-settings-compact-card">
                    <h3 className="hive-settings-section__title"><UiIcon name="target" size={17} />{translate(projectParallelLimitEnforced ? 'Лимит на проект по умолчанию' : projectOverridesSupported ? 'Настройка параллельности по умолчанию' : 'Настройка параллельности агентов')}</h3>
                    <small className="hive-settings-hint">{translate(projectParallelLimitEnforced ? 'Проекты без индивидуальной настройки наследуют этот максимум. 0 — автоматически; исполнитель и лимиты могут уменьшать фактическое число.' : projectOverridesSupported ? 'Проекты без индивидуальной настройки наследуют это значение. 0 — автоматически. Фактический предел зависит от исполнителя и доступных задач.' : '0 — автоматически. Положительное число сохраняет желаемый максимум; предел на проект не подтверждён этой версией ядра.')}</small>
                    <div className="hive-settings-modal__row">
                      <input
                        id="hive-max-parallel-agents-input"
                        type="number"
                        min={0}
                        max={4_294_967_295}
                        step={1}
                        aria-label={translate(projectParallelLimitEnforced ? 'Максимум одновременных агентов на проект' : 'Максимум одновременных агентов')}
                        value={hiveParallelLimitDraft}
                        disabled={!connected || hiveParallelLimitBusy}
                        onChange={(event) => {
                          setHiveParallelLimitDraft(event.target.value)
                          setHiveParallelLimitError(null)
                          setHiveParallelLimitSaved(false)
                        }}
                      />
                      <button type="button" disabled={!connected || hiveParallelLimitBusy} onClick={() => void saveHiveParallelLimit()}>
                        {translate(hiveParallelLimitBusy ? 'Сохранение…' : 'Сохранить лимит агентов')}
                      </button>
                    </div>
                    {hiveParallelLimitError ? <p role="alert" className="hive-console__error">{translate(hiveParallelLimitError)}</p> : null}
                    {hiveParallelLimitSaved ? <small role="status" className="hive-settings-hint">✓ {translate('Лимит агентов сохранён')}</small> : null}
                  </section>
              <section className="hive-settings-section hive-settings-compact-card">
                <h3 className="hive-settings-section__title"><UiIcon name="activity" size={17} />{translate('Бюджет и автономность')}</h3>
                <div className="hive-settings-modal__grid hive-settings-modal__grid--balanced">
                  {!hideHiveApiSettings ? <label className="hive-provider" htmlFor="daily-budget-usd-input">
                    <span>{translate('Дневной лимит бюджета ($)')}</span>
                    <div className="hive-settings-modal__row">
                      <input
                        id="daily-budget-usd-input"
                        type="number"
                        min="0"
                        max="10000"
                        step="0.01"
                        aria-label={translate('Дневной лимит бюджета ($)')}
                        value={dailyBudgetDraft}
                        onChange={(changeEvent) => {
                          setDailyBudgetDraft(changeEvent.target.value)
                          setDailyBudgetError(null)
                          setDailyBudgetSaved(false)
                        }}
                      />
                      <button
                        type="button"
                        disabled={!connected || dailyBudgetBusy}
                        onClick={() => void saveDailyBudget()}
                      >
                        {translate(dailyBudgetBusy ? 'Сохранение…' : 'Сохранить лимит')}
                      </button>
                    </div>
                  </label> : null}
                  <label className="hive-settings-toggle" htmlFor="proactive-evolution-toggle">
                    <span>{translate('Проактивное саморазвитие')}</span>
                    <input
                      id="proactive-evolution-toggle"
                      type="checkbox"
                      role="switch"
                      aria-label={translate('Проактивное саморазвитие')}
                      checked={proactiveEvolutionEnabled}
                      disabled={!connected || proactiveEvolutionBusy}
                      onChange={(changeEvent) => void toggleProactiveEvolution(changeEvent.target.checked)}
                    />
                  </label>
                </div>
                {!hideHiveApiSettings && (dailyBudgetError ? (
                  <p role="alert" className="hive-console__error">{translate(dailyBudgetError)}</p>
                ) : dailyBudgetSaved ? (
                  <small role="status" className="hive-settings-hint">✓ {translate('Дневной лимит сохранён')}</small>
                ) : !budget.dailyCostAvailable ? (
                  <small className="hive-settings-hint">
                    {translate('Текущий провайдер не использует денежный биллинг — ограничение идёт по лимитам запросов и токенов, значение 0 не блокирует работу.')}
                  </small>
                ) : null)}
                {paused ? (
              <p className="hive-budget-card__notice">
                {`${translate(QUEEN_REASON_LABELS[hive?.queen.reason ?? ''] ?? hive?.queen.reason ?? 'лимит провайдера')} · ${formatWakeAt(wakeAtMs, Date.now())}`}
              </p>
            ) : null}
            {proactiveEvolutionError ? (
                  <p role="alert" className="hive-console__error">{translate(proactiveEvolutionError)}</p>
                ) : null}
              </section>
              </div>
                </>
              ) : null}
            </div>
          </section>
        </div>,
        document.body
      ) : null}
    </section>
  )
}

/** Read-only projection of Core-owned memory/child/schedule state. */
const EMPTY_ACTIVE_AGENTS: readonly never[] = []

export function OperationsPanel({ connection, events, repair, mode = 'user', onOpenDiagnostics }: Props & {
  readonly mode?: 'user' | 'diagnostics'
  readonly onOpenDiagnostics?: () => void
}): React.JSX.Element {
  const diagnosticMode = mode === 'diagnostics'
  const api = useShellApi()
  const [workspacePath, setWorkspacePath] = useState<string | null>(null)
  const [selected, setSelected] = useState<readonly string[]>([])
  const [message, setMessage] = useState<string | null>(null)
  const [editing, setEditing] = useState<string | null>(null)
  const [draft, setDraft] = useState('')
  const [embeddingEnabled, setEmbeddingEnabled] = useState(false)
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>('all')
  const [proposals, setProposals] = useState<AmbientProposalList | null>(null)
  const [deciding, setDeciding] = useState<string | null>(null)
  const [knowledgeQuery, setKnowledgeQuery] = useState('')

  const connected = CONNECTED_STATES.includes(connection)
  const projectionReady = connection === 'connected'
  const eventSummary = useMemo(() => {
    const counts = new Map<string, number>()
    const childProjection: { readonly event: CoreEvent; readonly item: ChildTimelineItem }[] = []
    let activeChildren = 0
    let deadLetters = 0
    let liveLeases = 0
    const retainedChildren: RetainedChildProjection[] = []
    for (const event of events) {
      counts.set(event.eventType, (counts.get(event.eventType) ?? 0) + 1)
      if (event.eventType === 'retained_child' || event.eventType === 'retained_child.list') {
        try {
          const payload = JSON.parse(event.payload) as { children?: RetainedChildProjection[] }
          if (payload.children) retainedChildren.push(...payload.children)
          else retainedChildren.push(payload as RetainedChildProjection)
        } catch { /* malformed Core payload is ignored, never rendered as authority */ }
      }
      if (!event.eventType.startsWith('child.')) continue
      let item: ChildTimelineItem
      try { item = JSON.parse(event.payload) as ChildTimelineItem } catch { item = {} }
      childProjection.push({ event, item })
      if (item.lease_live === true) liveLeases += 1
      if (item.dead_letter === true) deadLetters += 1
      if (item.lease_live === true && item.dead_letter !== true) activeChildren += 1
    }
    return { counts, childProjection, retainedChildren, activeChildren, deadLetters, liveLeases }
  }, [events])
  const count = (name: string): number => eventSummary.counts.get(name) ?? 0
  const { childProjection, retainedChildren, activeChildren, deadLetters, liveLeases } = eventSummary
  const pulseFailed = count('runtime.schedule_failed') + count('runtime.schedule_dead_letter')
  const toolCalls = count('tool.started')
  const toolOutputs = count('tool.output')
  const approvalRequests = count('approval.required')

  const pendingEvent = latest(events, 'memory.pending')
  const pending = useMemo(
    () => parsePayload<readonly MemoryMetadata[]>(pendingEvent, 'records') ?? [],
    [pendingEvent]
  )
  const counts = useMemo(
    () => parsePayload<Record<string, number>>(pendingEvent, 'counts') ?? {},
    [pendingEvent]
  )
  // Фильтр только скрывает строки: решение всё равно принимает пользователь
  // по каждой записи, и скрытая строка не может быть подтверждена вслепую —
  // выбор с неё снимается вместе с ней.
  const visiblePending = useMemo(
    () =>
      pending.filter((record) =>
        sourceFilter === 'all'
          ? true
          : sourceFilter === 'ambient'
            ? record.source_trust === 'ambient'
            : record.source_trust !== 'ambient'
      ),
    [pending, sourceFilter]
  )
  const ambientCount = useMemo(
    () => pending.filter((record) => record.source_trust === 'ambient').length,
    [pending]
  )
  // Показываются только ждущие решения карточки. Решённое и просроченное ядро
  // и так не отдаёт, но полагаться на это молча нельзя.
  const openProposals = useMemo(
    () => (proposals?.proposals ?? []).filter((proposal) => proposal.state === 'proposed'),
    [proposals]
  )
  const conflicts = useMemo(
    () => parsePayload<readonly MemoryConflict[]>(latest(events, 'memory.conflicts'), 'conflicts') ?? [],
    [events]
  )
  const extractionDiagnostics = useMemo(
    () => events
      .filter((event) => event.eventType === 'memory.extraction')
      .map(parseMemoryExtractionDiagnostic)
      .filter((value): value is MemoryExtractionDiagnostic => value !== null),
    [events]
  )
  const latestExtraction = extractionDiagnostics[0] ?? null
  const observedReentries = extractionDiagnostics.reduce(
    (total, item) => total + item.suppressed_reentry_count,
    0
  )
  const lastExtractionFailure = extractionDiagnostics.find((item) => item.status === 'failed') ?? null
  const indexStatus = useMemo(
    () => parsePayload<WorkspaceIndexStatus>(latest(events, 'workspace.index_status'), 'status'),
    [events]
  )
  const searchPayload = useMemo(
    () => parsePayload<WorkspaceSearchPayload['search']>(latest(events, 'workspace.knowledge'), 'search'),
    [events]
  )

  useEffect(() => {
    if (!api) return
    void api.invoke('workspace.list', {}).then((outcome) => {
      if (outcome.ok) setWorkspacePath(outcome.value.selected)
    })
  }, [api])

  const refresh = useCallback(() => {
    if (!api || !connected || !workspacePath) return
    const request = { scopeKind: 'project', projectId: 'workspace', workspacePath, limit: 50 }
    void api.invoke('core.listMemoryPending', request)
    void api.invoke('core.getMemoryConflicts', request)
    void api.invoke('core.getIndexStatus', { workspacePath })
  }, [api, connected, workspacePath])

  useEffect(() => {
    if (!api || !connected) return
    if (diagnosticMode) void api.invoke('core.listRetainedChildren', { limit: 16 })
    void api.invoke('core.listRefinementCandidates', { ownerScope: 'workspace', limit: 32 })
  }, [api, connected, diagnosticMode])

  const refinementList = useMemo(
    () => latest(events, 'refinement.list')?.refinementList?.candidates ?? [],
    [events]
  )

  const refinementAction = useCallback(async (candidateId: string, revision: number, version: number, action: 'approve' | 'reject' | 'activate' | 'rollback') => {
    if (!api) return
    const outcome = await api.invoke('core.refinementAction', {
      candidateId,
      revision,
      expectedVersion: version,
      action,
      approvalToken: action === 'activate' ? `user-${Date.now()}` : '',
      idempotencyKey: `refinement-${candidateId}-${revision}-${action}-${version}`
    })
    setMessage(outcome.ok ? 'Решение по улучшению передано Еве.' : outcome.message)
    if (outcome.ok) void api.invoke('core.listRefinementCandidates', { ownerScope: 'workspace', limit: 32 })
  }, [api])

  const deleteRetainedChild = useCallback(async (child: RetainedChildProjection): Promise<void> => {
    if (!api || !child.child_id || child.registry_version === undefined) return
    const outcome = await api.invoke('core.deleteRetainedChild', {
      childId: child.child_id,
      expectedRegistryVersion: child.registry_version
    })
    setMessage(outcome.ok ? `Сохранённый child ${child.child_id} удалён.` : outcome.message)
    if (outcome.ok) void api.invoke('core.listRetainedChildren', { limit: 16 })
  }, [api])

  // Предложения не привязаны к воркспейсу: речь у стола не принадлежит
  // рабочему каталогу, поэтому список запрашивается отдельно от очереди
  // памяти и не ждёт выбранной папки.
  const refreshProposals = useCallback(async () => {
    if (!api || !connected || diagnosticMode) return
    const outcome = await api.invoke('ambient.listProposals', { limit: 50 })
    if (!outcome.ok) setMessage(outcome.message)
  }, [api, connected, diagnosticMode])

  const updateIndex = useCallback(async (rebuild: boolean) => {
    if (!api || !workspacePath) return
    setMessage(rebuild ? 'Полная пересборка индекса запущена…' : 'Инкрементальная индексация запущена…')
    const outcome = await api.invoke(rebuild ? 'core.rebuildIndex' : 'core.indexWorkspace', {
      workspacePath,
      enableEmbeddings: embeddingEnabled
    })
    setMessage(outcome.ok ? 'Команда индексации передана Core.' : outcome.message)
  }, [api, embeddingEnabled, workspacePath])

  const searchKnowledge = useCallback(async () => {
    if (!api || !workspacePath || knowledgeQuery.trim().length === 0) return
    const outcome = await api.invoke('core.searchWorkspaceKnowledge', {
      workspacePath,
      query: knowledgeQuery,
      hybrid: embeddingEnabled
    })
    setMessage(outcome.ok ? 'Поиск выполняется в Core.' : outcome.message)
  }, [api, embeddingEnabled, knowledgeQuery, workspacePath])

  useEffect(() => {
    refresh()
  }, [refresh])

  const proposalListEvent = latest(events, 'ambient.proposals')
  useEffect(() => {
    if (!proposalListEvent) return
    try {
      setProposals(JSON.parse(proposalListEvent.payload) as AmbientProposalList)
    } catch {
      setProposals(null)
    }
  }, [proposalListEvent])

  // Каждая durable-запись `ambient.proposal` — сигнал «список изменился», а не
  // сам список: текста карточки в ней нет, поэтому её нельзя отрисовать, но по
  // ней можно перечитать.
  const proposalSignal = events.filter((event) => event.eventType === 'ambient.proposal').length
  useEffect(() => {
    void refreshProposals()
  }, [refreshProposals, proposalSignal])

  useEffect(() => {
    const visible = new Set(visiblePending.map((record) => record.id))
    setSelected((current) => {
      const kept = current.filter((id) => visible.has(id))
      return kept.length === current.length ? current : kept
    })
  }, [visiblePending])

  // Confirm and reject are approval-gated on the Core side; the shell only
  // forwards the decision the user just made in this panel.
  const decide = useCallback(
    async (command: 'core.confirmMemory' | 'core.rejectMemory') => {
      if (!api || selected.length === 0) return
      const stamp = `${Date.now()}-${selected.join(',')}`
      const outcome = await api.invoke(command, {
        ids: selected,
        approvalId: `memory-${stamp}`,
        idempotencyKey: `memory-${stamp}`
      })
      setMessage(
        outcome.ok
          ? `Решение отправлено в Core для ${selected.length} записей.`
          : outcome.message
      )
      setSelected([])
      refresh()
    },
    [api, refresh, selected]
  )

  // "Изменить" and "только на эту сессию" share one Core command: neither
  // confirms the record, so both leave it in the queue (or, for a
  // session-only note, out of persistent memory entirely).
  const revise = useCallback(
    async (id: string, statement: string, sessionOnly: boolean) => {
      if (!api) return
      const stamp = `${Date.now()}-${id}`
      const outcome = await api.invoke('core.reviseMemoryCandidate', {
        id,
        statement,
        sessionOnly,
        sessionId: sessionOnly ? `shell-${stamp}` : '',
        approvalId: `memory-${stamp}`,
        idempotencyKey: `memory-${stamp}`
      })
      setMessage(
        outcome.ok
          ? sessionOnly
            ? 'Запись оставлена только на эту сессию и не попадёт в постоянную память.'
            : 'Правка отправлена в Core; запись всё ещё ждёт подтверждения.'
          : outcome.message
      )
      setEditing(null)
      setDraft('')
      refresh()
    },
    [api, refresh]
  )

  // Решение по карточке. Ключ идемпотентности считается один раз на карточку и
  // на решение: повторный клик по той же кнопке возвращает первое решение, а
  // не создаёт вторую задачу.
  const decideProposal = useCallback(
    async (proposal: AmbientProposal, choice: 'accept' | 'decline' | 'mute') => {
      if (!api || deciding !== null) return
      setDeciding(proposal.proposal_id)
      const outcome = await api.invoke('ambient.resolveProposal', {
        proposalId: proposal.proposal_id,
        accepted: choice === 'accept',
        mute: choice === 'mute',
        idempotencyKey: `proposal-${proposal.proposal_id}-${choice}`
      })
      setMessage(
        outcome.ok
          ? choice === 'accept'
            ? 'Решение отправлено в Core: запись появится в списке задач.'
            : choice === 'mute'
              ? 'Больше не предлагать такое: решение отправлено в Core.'
              : 'Предложение отклонено.'
          : outcome.message
      )
      setDeciding(null)
      await refreshProposals()
    },
    [api, deciding, refreshProposals]
  )

  const resolveConflict = useCallback(
    async (conflict: MemoryConflict) => {
      if (!api) return
      const stamp = `${Date.now()}-${conflict.pending.id}`
      const outcome = await api.invoke('core.supersedeMemory', {
        oldId: conflict.active.id,
        newId: conflict.pending.id,
        reason: 'user_choice',
        approvalId: `memory-${stamp}`,
        idempotencyKey: `memory-${stamp}`
      })
      setMessage(outcome.ok ? 'Замена записи отправлена в Core.' : outcome.message)
      refresh()
    },
    [api, refresh]
  )

  const toggle = (id: string) =>
    setSelected((current) =>
      current.includes(id) ? current.filter((entry) => entry !== id) : [...current, id]
    )

  // Presentation only: all decisions, errors, counters and actions still come
  // from the existing Core projections. Never turn absent data into success.
  const repairAttention = repair != null && (repair.errorCount > 0 || Boolean(repair.error) ||
    !['idle', 'cancelled'].includes(repair.phase))
  const memoryAttention = pending.length > 0 || conflicts.length > 0 ||
    (projectionReady && (counts['pending_confirmation'] ?? 0) > 0)
  const refinementAttention = refinementList.some((candidate) => ['proposed', 'approved'].includes(candidate.status) || Boolean(candidate.errorCode))
  const extractionNeedsAttention = latestExtraction !== null &&
    ['failed', 'deferred', 'conflict', 'stale'].includes(latestExtraction.status)
  const childNeedsAttention = childProjection.some(({ item }) => item.extension_requested === true)
  const hasDiagnosticsWarning = Boolean(projectionReady && (pulseFailed || deadLetters || extractionNeedsAttention ||
    childNeedsAttention || indexStatus?.dirty))
  const visibleRefinements = diagnosticMode ? refinementList : refinementList.filter((candidate) => ['proposed', 'approved'].includes(candidate.status) || Boolean(candidate.errorCode))
  const hasVisibleRequests = memoryAttention || openProposals.length > 0 || refinementAttention || repairAttention

  const repairPanel = () => (
      repair ? (
        <div className="operations-grid operations-grid--featured">
          <RepairCard status={repair} connection={connection} events={events} />
        </div>
      ) : null
  )
  const metricsPanel = () => (
      <div className="operations-grid operations-grid--metrics">
        <article className={`operations-card ${projectionReady && pending.length ? 'operations-card--warning' : ''}`}>
          <div className="operations-card__topline">
            <span className="operations-card__eyebrow">Memory queue</span>
            <span className="operations-card__phase">{translate(projectionReady ? (pending.length ? 'pending' : 'clear') : 'offline')}</span>
          </div>
          <h3>{translate("Память: подтверждение")}</h3>
          <div className="operations-card__metric">
            <strong>{translate(projectionReady ? (counts['pending_confirmation'] ?? 0) : '—')}</strong>
            <span>{translate(projectionReady ? translate("ждут решения") : translate("состояние не подтверждено"))}</span>
          </div>
          <small>
            {translate(projectionReady
              ? `${counts['confirmed'] ?? 0} активных · ${counts['expired'] ?? 0} истекло · ${counts['rejected'] ?? 0} отклонено`
              : translate("Core недоступен — ожидается актуальная проекция"))}
          </small>
        </article>
        <article className={`operations-card ${projectionReady && conflicts.length ? 'operations-card--warning' : ''}`}>
          <div className="operations-card__topline">
            <span className="operations-card__eyebrow">Conflicts</span>
            <span className="operations-card__phase">{translate(projectionReady ? (conflicts.length ? 'conflict' : 'clear') : 'offline')}</span>
          </div>
          <h3>{translate("Конфликты памяти")}</h3>
          <div className="operations-card__metric">
            <strong>{translate(projectionReady ? conflicts.length : '—')}</strong>
            <span>{translate(projectionReady ? translate("неразрешённых") : translate("состояние не подтверждено"))}</span>
          </div>
          <small>{translate(projectionReady ? translate("Старая запись остаётся активной, пока выбор не сделан") : translate("Core недоступен — ожидается актуальная проекция"))}</small>
        </article>
        <article className={`operations-card ${latestExtraction && ['failed', 'deferred', 'conflict', 'stale'].includes(latestExtraction.status) ? 'operations-card--warning' : ''}`}>
          <div className="operations-card__topline">
            <span className="operations-card__eyebrow">Extraction</span>
            <span className="operations-card__phase">{translate(projectionReady ? (latestExtraction?.status ?? 'idle') : 'offline')}</span>
          </div>
          <h3>{translate("Извлечение памяти")}</h3>
          <div className="operations-card__metric">
            <strong>{translate(projectionReady ? (latestExtraction ? MEMORY_EXTRACTION_STATUS_LABELS[latestExtraction.status] : '—') : '—')}</strong>
            <span>{translate(projectionReady ? (latestExtraction ? `${latestExtraction.stage} · ${latestExtraction.origin}` : translate("состояние ещё не получено")) : translate("состояние не подтверждено"))}</span>
          </div>
          <small>{translate(projectionReady && latestExtraction ? `${latestExtraction.backlog} в очереди восстановления · ${latestExtraction.conflict_count} конфликтов в последнем проходе · ${observedReentries} подавлено как повторный запуск` : translate("Core недоступен — ожидается актуальная проекция"))}</small>
          {projectionReady && lastExtractionFailure ? <small>{translate("Последний сбой:")} {translate(lastExtractionFailure.reason_code ?? 'unknown')} · {translate(lastExtractionFailure.stage)}</small> : null}
        </article>
        <article className="operations-card">
          <div className="operations-card__topline">
            <span className="operations-card__eyebrow">Child runtime</span>
            <span className="operations-card__phase">{translate(projectionReady ? (activeChildren > 0 ? 'active' : 'idle') : 'offline')}</span>
          </div>
          <h3>Child jobs</h3>
          <div className="operations-card__metric">
            <strong>{translate(projectionReady ? activeChildren : '—')}</strong>
            <span>{translate(projectionReady ? translate("активных children") : translate("состояние не подтверждено"))}</span>
          </div>
          <small>{translate(projectionReady ? `${liveLeases} leases · ${deadLetters} dead-letter · ${count('child.report.accepted')} принятых отчётов` : translate("Core недоступен — ожидается актуальная проекция"))}</small>
        </article>
        <article className={`operations-card ${!projectionReady || pulseFailed ? 'operations-card--warning' : ''}`}>
          <div className="operations-card__topline">
            <span className="operations-card__eyebrow">Autonomous Cycle</span>
            <span className="operations-card__phase">{translate(!projectionReady ? 'syncing' : pulseFailed ? 'warning' : 'healthy')}</span>
          </div>
          <h3>{translate("Наблюдение Улья")}</h3>
          <div className="operations-card__metric">
            <strong>{translate(!projectionReady ? (CONNECTED_STATES.includes(connection) ? translate("Синхронизация") : translate("Недоступно")) : pulseFailed ? translate("Внимание") : 'OK')}</strong>
            <span>
              {translate(!projectionReady
                ? translate("состояние цикла не подтверждено")
                : pulseFailed
                  ? translate("есть ошибки расписаний")
                  : translate("ошибок не обнаружено"))}
            </span>
          </div>
          <small>
            {translate(projectionReady
              ? `${count('runtime.schedule_completed')} completed · ${count('runtime.schedule_requeued')} requeued · ${count('runtime.schedule_dead_letter')} dead-letter`
              : translate("Core недоступен — ожидается актуальная проекция"))}
          </small>
        </article>
        <article className={`operations-card ${toolCalls !== toolOutputs ? 'operations-card--warning' : ''}`}>
          <div className="operations-card__topline">
            <span className="operations-card__eyebrow">Tools</span>
            <span className="operations-card__phase">{translate(projectionReady ? (toolCalls !== toolOutputs ? 'pending' : 'synced') : 'offline')}</span>
          </div>
          <h3>{translate("Инструменты")}</h3>
          <div className="operations-card__metric">
            <strong>{translate(projectionReady ? toolCalls : '—')}</strong>
            <span>{translate(projectionReady ? translate("вызовов в текущем replay") : translate("состояние не подтверждено"))}</span>
          </div>
          <small>{translate(projectionReady ? `${toolOutputs} результатов · ${approvalRequests} запросов approval` : translate("Core недоступен — ожидается актуальная проекция"))}</small>
        </article>
      </div>
  )
  const knowledgePanel = () => (
      <section className="operations-section operations-section--knowledge" aria-label={translate("Локальный индекс workspace")}>
        <div className="operations-section__header">
          <div>
            <p className="panel__eyebrow">Workspace intelligence</p>
            <h3>{translate("Локальные знания workspace")}</h3>
          </div>
          <span className="operations-section__hint">{translate("индекс Core")}</span>
        </div>
        <p>
          {translate(indexStatus
            ? `${indexStatus.indexed_files} файлов · ${indexStatus.chunks} фрагментов · ${indexStatus.excluded} исключено · поколение ${indexStatus.generation ?? '—'} · ${indexStatus.vector_mode}`
            : translate("Состояние индекса ещё не получено."))}
          {translate(indexStatus?.dirty ? translate(" · индекс требует обновления") : '')}
        </p>
        <div className="operations-actions">
          <label className="operations-checkbox">
            <input
              type="checkbox"
              checked={embeddingEnabled}
              onChange={(input) => setEmbeddingEnabled(input.target.checked)}
            />
            {translate("локальные embeddings")}
          </label>
          <button type="button" disabled={!connected || !workspacePath} onClick={() => void updateIndex(false)}>
            {translate("Обновить индекс")}</button>
          <button type="button" disabled={!connected || !workspacePath} onClick={() => void updateIndex(true)}>
            {translate("Пересобрать полностью")}</button>
          <button
            type="button"
            disabled={!workspacePath}
            onClick={() => {
              if (api && workspacePath) void api.invoke('core.cancelWorkspaceIndex', { workspacePath })
            }}
          >
            {translate("Отменить")}</button>
          <button type="button" disabled={!connected || !workspacePath} onClick={refresh}>
            {translate("Обновить статус")}</button>
        </div>
        <div className="operations-actions operations-actions--search">
          <input
            type="search"
            aria-label={translate("Поиск по локальному индексу")}
            placeholder={translate("Найти symbol, путь или факт")}
            value={knowledgeQuery}
            onChange={(input) => setKnowledgeQuery(input.target.value)}
          />
          <button type="button" disabled={!workspacePath || knowledgeQuery.trim().length === 0} onClick={() => void searchKnowledge()}>
            {translate("Найти")}</button>
        </div>
        {searchPayload ? (
          <p>
            {translate(searchPayload.evidence.length)} {translate("источников · coverage")} {translate(searchPayload.diagnostics.coverage.toFixed(2))} · {translate(searchPayload.diagnostics.mode)} · {translate(searchPayload.diagnostics.stop_reason)}
            {translate(searchPayload.uncertainty ? ` · ${searchPayload.uncertainty}` : '')}
          </p>
        ) : null}
      </section>
  )
  const refinementPanel = () => (
      <section className="operations-section" aria-label={translate("Предложения по улучшению")}>
        <div className="operations-section__header">
          <div>
            <h3>{translate("Предложения по улучшению")}</h3>
          </div>
        </div>
        <p>{translate("Здесь можно проверить и принять предлагаемые улучшения. Они не применяются этой панелью без вашего решения.")}</p>
        {visibleRefinements.length === 0 ? <p className="empty-state">{translate("Предложений по улучшению пока нет.")}</p> : (
          <ol className="operations-timeline">
            {visibleRefinements.map((candidate) => (
              <li key={`${candidate.candidateId}-${candidate.revision}`}>
                <strong>{candidate.title}</strong>
                <span>{translate("Статус:")} {translate(diagnosticMode ? candidate.status : ({ draft: 'Черновик', evaluating: 'Оценивается', proposed: 'Ждёт решения', approved: 'Одобрено', active: 'Применено', superseded: 'Заменено', rolled_back: 'Отменено', rejected: 'Отклонено', failed_evaluation: 'Ошибка оценки' } as Record<string, string>)[candidate.status] ?? 'Неизвестный статус')}</span>
                {diagnosticMode ? <small>{translate("Уверенность:")} {formatNumber(candidate.confidence)}% · {translate("Подтверждения:")} {formatNumber(candidate.evidenceCount)}</small> : null}
                {candidate.errorCode ? <small>{diagnosticMode ? <>{translate("ошибка:")}{translate(candidate.errorCode)}</> : translate("Не удалось оценить улучшение. Подробности в настройках.")}</small> : null}
                <div className="operations-actions">
                  {candidate.status === 'proposed' ? <button type="button" onClick={() => void refinementAction(candidate.candidateId, candidate.revision, candidate.version, 'approve')}>{translate("Одобрить")}</button> : null}
                  {candidate.status === 'approved' ? <button type="button" onClick={() => void refinementAction(candidate.candidateId, candidate.revision, candidate.version, 'activate')}>{translate("Активировать")}</button> : null}
                  {candidate.status === 'active' ? <button type="button" onClick={() => void refinementAction(candidate.candidateId, candidate.revision, candidate.version, 'rollback')}>{translate("Откатить")}</button> : null}
                  {candidate.status !== 'active' && candidate.status !== 'rejected' ? <button type="button" onClick={() => void refinementAction(candidate.candidateId, candidate.revision, candidate.version, 'reject')}>{translate("Отклонить")}</button> : null}
                </div>
              </li>
            ))}
          </ol>
        )}
      </section>
  )
  const proposalPanel = () => (
      <section className="operations-section" aria-label={translate("Предложения по услышанному")}>
        <div className="operations-section__header">
          <div>
            <h3>{translate("Предложения по услышанному")}</h3>
          </div>
        </div>
        <p>
          {translate("Ева может предложить напоминание или задачу. Она выполнит действие только после вашего решения.")}{proposals ? <> {translate("Ограничение: не больше")} {formatNumber(proposals.max_per_hour)} {translate("в час и")} {formatNumber(proposals.max_per_day)} {translate("в сутки")}.</> : null}
        </p>
        {openProposals.length === 0 ? (
          <p className="empty-state">{translate("Предложений нет: Ева ничего не предлагает.")}</p>
        ) : (
          <ol className="operations-timeline" aria-label={translate("Карточки предложений")}>
            {openProposals.map((proposal) => (
              <li key={proposal.proposal_id}>
                <code>{translate(PROPOSAL_KIND_LABELS[proposal.kind] ?? proposal.kind)}</code>
                <span className="operations-badge operations-badge--ambient">{translate("услышано")}</span>
                <span>
                  {proposal.title}
                  {translate(proposal.occurrences > 1 ? ` · упомянуто ${proposal.occurrences} раза` : '')}
                  {translate(proposal.source_episode_id ? '' : translate(" · источник удалён"))}
                </span>
                <div className="operations-actions">
                  <button
                    type="button"
                    disabled={deciding !== null}
                    onClick={() => void decideProposal(proposal, 'accept')}
                  >
                    {translate(proposal.kind === 'reminder' ? translate("Напомнить") : translate("Создать задачу"))}
                  </button>
                  <button
                    type="button"
                    disabled={deciding !== null}
                    onClick={() => void decideProposal(proposal, 'decline')}
                  >
                    {translate("Не надо")}</button>
                  <button
                    type="button"
                    disabled={deciding !== null}
                    onClick={() => void decideProposal(proposal, 'mute')}
                  >
                    {translate("Больше не предлагать такое")}</button>
                </div>
              </li>
            ))}
          </ol>
        )}
      </section>
  )
  const memoryPanel = () => (
      <section className="operations-section" aria-label={translate("Очередь памяти и конфликты")}>
        <div className="operations-section__header">
          <div>
            <h3>{translate("Что сохранить в памяти")}</h3>
          </div>
        </div>
        {pending.length > 0 ? (
          <>
            <div className="operations-actions">
              <label htmlFor="memory-source-filter">{translate("Источник")}</label>
              <select
                id="memory-source-filter"
                value={sourceFilter}
                onChange={(input) => setSourceFilter(input.target.value as SourceFilter)}
              >
                {SOURCE_FILTERS.map((option) => (
                  <option key={option.value} value={option.value}>
                    {translate(option.label)}
                  </option>
                ))}
              </select>
              <small>{translate("услышано:")} {translate(ambientCount)} {translate("из")} {translate(pending.length)}</small>
            </div>
            <ol className="operations-timeline" aria-label={translate("Кандидаты в память")}>
              {visiblePending.map((record) => (
                <li key={record.id}>
                  <label className="operations-checkbox">
                    <input
                      type="checkbox"
                      checked={selected.includes(record.id)}
                      onChange={() => toggle(record.id)}
                    />
                    <code>{translate(KIND_LABELS[record.kind] ?? record.kind)}</code>
                  </label>
                  {record.source_trust === 'ambient' ? (
                    <span className="operations-badge operations-badge--ambient">{translate("услышано")}</span>
                  ) : null}
                  <span>
                    {translate(record.canonical_subject ?? translate("без темы"))} ·{translate(' ')}
                    {translate(TRUST_LABELS[record.source_trust] ?? record.source_trust)}
                    {translate(record.privacy_class === 'normal' ? '' : translate(" · содержимое скрыто"))}
                    {translate(record.source_trust === 'ambient' ? translate(" · говорящий не подтверждён") : '')}
                  </span>
                  <div className="operations-actions">
                    {editing === record.id ? (
                      <>
                        <input
                          type="text"
                          aria-label={translate("Новая формулировка")}
                          value={draft}
                          onChange={(input) => setDraft(input.target.value)}
                        />
                        <button
                          type="button"
                          disabled={draft.trim().length === 0}
                          onClick={() => void revise(record.id, draft, false)}
                        >
                          {translate("Сохранить правку")}</button>
                        <button type="button" onClick={() => setEditing(null)}>
                          {translate("Отмена")}</button>
                      </>
                    ) : (
                      <>
                        <button
                          type="button"
                          onClick={() => {
                            setEditing(record.id)
                            setDraft('')
                          }}
                        >
                          {translate("Изменить")}</button>
                        <button type="button" onClick={() => void revise(record.id, '', true)}>
                          {translate("Только на эту сессию")}</button>
                      </>
                    )}
                  </div>
                </li>
              ))}
            </ol>
            <div className="operations-actions">
              <button type="button" disabled={selected.length === 0} onClick={() => void decide('core.confirmMemory')}>
                {translate("Сохранить выбранные")}</button>
              <button type="button" disabled={selected.length === 0} onClick={() => void decide('core.rejectMemory')}>
                {translate("Отклонить выбранные")}</button>
            </div>
          </>
        ) : (
          <p className="empty-state">{translate("Пока нет полученных записей для подтверждения.")}</p>
        )}

        {conflicts.length > 0 ? <h4>{translate("Конфликты памяти")}</h4> : null}
        {conflicts.length > 0 ? (
          <ol className="operations-timeline" aria-label={translate("Конфликты памяти")}>
            {conflicts.map((conflict) => (
              <li key={conflict.pending.id}>
                <strong>{translate(conflict.pending.canonical_subject ?? conflict.active.canonical_subject ?? "без темы")}</strong>
                <span>{translate("Старая запись остаётся активной, пока выбор не сделан")}</span>
                <button type="button" onClick={() => void resolveConflict(conflict)}>
                  {translate("Заменить новой записью")}</button>
              </li>
            ))}
          </ol>
        ) : null}
      </section>
  )
  const childPanel = () => (
      <section className="operations-section" aria-label={translate("События и контексты child-задач")}>
        <div className="operations-section__header">
          <div>
            <p className="panel__eyebrow">Child runtime</p>
            <h3>{translate("Дочерние задачи и контексты")}</h3>
          </div>
          <span className="operations-section__hint">bounded timeline</span>
        </div>
        {childProjection.length > 0 ? (
          <ol className="operations-timeline" aria-label={translate("Последние child события")}>
            {childProjection.slice(0, 8).map(({ event, item }) => (
              <li key={`${event.sequenceId}-${event.eventType}`}>
                <code>{translate(item.role ?? 'child')} · {translate(item.state ?? event.eventType)}{item.report_status ? ` · ${translate(item.report_status)}` : ''}</code>
                <span>{translate(item.child_task_id ?? translate("идентификатор скрыт"))} · depth={item.depth ?? 1}{translate(item.depth === 2 ? ' · hop 2' : '')} · rev {translate(item.revision ?? 0)}{translate(item.reason_code ? ` · ${item.reason_code}` : '')}{translate(item.dead_letter ? ' · dead-letter' : '')}</span>
                {item.report_summary ? <small>{translate(item.report_summary)}</small> : null}
                {item.planned_ceiling ? (
                  <small>
                    {translate(`подагенты ${item.spawned_subagents ?? 0} / ${item.planned_ceiling}`)}
                    {item.extensions_granted ? ` · ${translate('расширений')} ${item.extensions_granted}` : ''}
                    {item.in_flight_subagents ? ` · ${translate('в работе')} ${item.in_flight_subagents}` : ''}
                    {item.lazy_waiting ? ` · ${translate('ожиданий')} ${item.lazy_waiting}` : ''}
                  </small>
                ) : null}
                {item.extension_requested ? (
                  <small>{translate('ожидает решения')} · {translate("расширение grant'а запрошено")}</small>
                ) : null}
              </li>
            ))}
          </ol>
        ) : <p className="empty-state">{translate("Child timeline появится после запуска bounded read-only задачи.")}</p>}

        {retainedChildren.length > 0 ? (
          <ol className="operations-timeline" aria-label={translate("Сохранённые child контексты")}>
            {retainedChildren.slice(0, 16).map((child, index) => (
              <li key={`${child.child_id ?? 'child'}-${index}`}>
                <code>{translate(child.stable_name || child.child_id || 'child')} · {translate(child.role || 'role')}</code>
                <span>{translate(child.lifecycle || 'unknown')} · rev {translate(child.revision ?? 0)} · pending {translate(child.pending_count ?? 0)}{translate(child.last_delivery_outcome ? ` · ${child.last_delivery_outcome}` : '')}{translate(child.invalidation_reason ? ` · ${child.invalidation_reason}` : '')}</span>
                {child.lifecycle !== 'deleted' && child.child_id && child.registry_version !== undefined ? <button type="button" onClick={() => void deleteRetainedChild(child)}>{translate("Удалить контекст")}</button> : null}
              </li>
            ))}
          </ol>
        ) : null}
      </section>
  )

  if (diagnosticMode) {
    return (
      <section className="operations-panel operations-panel--settings" aria-label={translate("Технические сведения Евы")}>
        <div className="operations-section">
          <h3>{translate("Технические сведения Евы")}</h3>
          <p>{translate("Дополнительные сведения, журнал ошибок и инструменты обслуживания.")}</p>
        </div>
        {message ? <p className="empty-state" role="status">{translate(message)}</p> : null}
          {repairPanel()}
          {repair ? <RepairDiagnostics status={repair} /> : null}
          {metricsPanel()}
          {knowledgePanel()}
          {refinementPanel()}
          {pending.length > 0 || conflicts.length > 0 || refinementList.length > 0 ? (
            <section className="operations-section" aria-label={translate("Подробности запросов")}>
              <h3>{translate("Подробности запросов")}</h3>
              <ol className="operations-timeline">
                {pending.map((record) => (
                  <li key={record.id}>
                    <code>{translate(record.canonical_subject ?? "без темы")}</code>
                    <span>{translate("· проверка")} {translate(record.validation_status)} · {translate(record.authority ?? 'user_asserted')} · {translate(record.durability ?? 'durable')} · governance {translate((record.confidence ?? 1).toFixed(2))} {translate("· уверенность")} {translate((record.model_confidence ?? 0).toFixed(2))}</span>
                  </li>
                ))}
                {conflicts.map((conflict) => (
                  <li key={`conflict-${conflict.pending.id}`}>
                    <code>{translate(conflict.conflict_key)}</code>
                    <span>{translate("активная")} {translate(conflict.active.id)} {translate("· цепочка")} {translate(conflict.supersession_chain.join(' → '))}</span>
                  </li>
                ))}
                {refinementList.map((candidate) => (
                  <li key={`${candidate.candidateId}-${candidate.revision}`}>
                    <code>{translate(candidate.kind)} · {translate(candidate.ownerScope)}</code>
                    <span>{candidate.title}</span>
                    <small>hash {translate(candidate.contentHash.slice(0, 12))} · policy {translate(candidate.policySnapshotHash.slice(0, 12))}</small>
                  </li>
                ))}
              </ol>
            </section>
          ) : null}
          {childPanel()}
          <AnalysisKernelPanel connection={connection} events={events} />
      </section>
    )
  }

  return (
    <section className="panel operations-panel" aria-label={translate("Состояние Евы")}>
      <div className="panel__header operations-panel__header">
        <div>
          <h2>{translate("Состояние Евы")}</h2>
          <p>{translate("Здесь собраны запросы, по которым Еве нужно ваше решение, и важные сведения о работе.")}</p>
        </div>
        <span className={`status-pill status-pill--${connection}`}>{translate(HIVE_CONNECTION_LABELS[connection])}</span>
      </div>
      <section className="operations-section operations-status" aria-label={translate("Сейчас")}>
        <h3>{translate("Сейчас")}</h3>
        <div className="operations-status__row">
          <strong>{translate(!projectionReady ? "Состояние уточняется" : (hasVisibleRequests || hasDiagnosticsWarning) ? "Требуется внимание" : "Нет полученных запросов")}</strong>
          <p>{translate(!projectionReady
            ? "Дождитесь подключения и обновления данных. Состояние ещё не подтверждено."
            : hasVisibleRequests
              ? "Проверьте карточки ниже."
              : hasDiagnosticsWarning
                ? "Ева сообщила о проблеме; подробности в настройках."
                : "Если Еве понадобится ваше решение, здесь появится новый запрос.")}</p>
          {projectionReady && memoryAttention ? (
            <p>{translate("Записи для подтверждения:")} {formatNumber(counts['pending_confirmation'] ?? pending.length)} · {translate("Конфликты памяти:")} {formatNumber(conflicts.length)}</p>
          ) : null}
          {workspacePath === null ? <p>{translate("Выберите проект, чтобы проверить его память и знания.")}</p> : null}
        </div>
        {hasDiagnosticsWarning ? (
          <div className="operations-status__warning" role="status">
            <strong>{translate("Есть технические замечания")}</strong>
            <ul>
              {pulseFailed > 0 ? <li>{translate("В журнале есть ошибки расписаний.")}</li> : null}
              {deadLetters > 0 ? <li>{translate("В журнале есть необработанные ошибки подзадач.")}</li> : null}
              {extractionNeedsAttention ? <li>{translate("Обработка памяти требует проверки.")}</li> : null}
              {childNeedsAttention ? <li>{translate("В журнале есть запросы на расширение возможностей подзадач.")}</li> : null}
              {indexStatus?.dirty ? <li>{translate("Знания проекта требуют обновления.")}</li> : null}
            </ul>
            <p>{translate("Подробности: Настройки → Расширенные настройки → Диагностика.")}</p>
          </div>
        ) : null}
        {repairAttention && repair ? (
          <div className="operations-status__warning" role="status">
            <strong>{translate("Исправление ошибок")}</strong>
            <p>{translate(REPAIR_PHASE_LABELS[repair.phase] ?? "Состояние уточняется")} · {formatNumber(repair.errorCount)} {translate("ошибок для анализа")}</p>
          </div>
        ) : null}
        {(hasDiagnosticsWarning || repairAttention) && onOpenDiagnostics ? (
          <div className="operations-actions">
            <button type="button" onClick={onOpenDiagnostics}>{translate("Открыть диагностику")}</button>
          </div>
        ) : null}
      </section>

      {message ? <p className="empty-state" role="status">{translate(message)}</p> : null}
      {memoryAttention ? memoryPanel() : null}
      {openProposals.length > 0 ? proposalPanel() : null}
      {refinementAttention ? refinementPanel() : null}
    </section>
  )
}
