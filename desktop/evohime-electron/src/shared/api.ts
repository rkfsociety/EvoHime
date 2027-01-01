import type { SpecialistRequest, SpecialistReply } from './hive-project-specialists'
import type { AntigravityProbeStatus } from './antigravity-probe'
/**
 * Contract shared by preload and renderer.
 *
 * This file must stay free of Electron and Node imports: it is compiled into
 * the sandboxed renderer bundle, where neither is available.
 */

import type { ListenerRuntimeStatus } from './listener-runtime'
import type { OllamaRuntimeStatus } from './ollama-runtime'
import type { UpdateStatus } from './update'
import type {
  HiveCityMapOutcome,
  HoneycombWorldDeltaOutcome,
  HoneycombWorldOutcome
} from './hive-city-map'

export type {
  CityBuilding,
  CityBuildingKind,
  CityDistrict,
  CityDistrictKind,
  CityEdge,
  CityEdgeKind,
  CityEcosystem,
  CityIsland,
  CityIslandRole,
  CityIslandSource,
  CityIslandStatus,
  CityIslandUnavailableReason,
  HiveCityMapOutcome,
  HiveCityMapSnapshot
} from './hive-city-map'

export const API_NAMESPACE = 'evohime'
export const API_VERSION = 1 as const
export const HIVE_SYSTEM_CHAT_ID = 'hive-system-chat'
export const HIVE_SYSTEM_WORKSPACE_ID = 'hive'

/** Locale selected for user-facing desktop shell surfaces. */
export type AppLocale = 'ru' | 'en'

/** Theme mode selected for the desktop shell window. */
export type AppTheme = 'system' | 'dark' | 'light'

/** Renderer-visible lifecycle of the Core connection owned by the main process. */
export type ConnectionState =
  | 'starting'
  | 'connecting'
  | 'connected'
  | 'reconnecting'
  | 'replaying'
  | 'resyncing'
  | 'state-gap'
  | 'version-mismatch'
  | 'degraded'
  | 'fatal'

export type CoreAvailabilityCode = 'unavailable' | 'unsupported' | 'unknown' | 'stale_session'

export interface ProtocolVersion {
  readonly major: number
  readonly minor: number
}

export interface ProviderLimits {
  readonly rpm: number
  readonly rph: number
  readonly rp4h?: number
  readonly rpd: number
}

export interface LimitResetSchedule {
  readonly enabled: boolean
  readonly time_minutes: number
  readonly utc_offset_hours: number
}

export interface ShellState {
  readonly connection: ConnectionState
  /** Negotiated protocol, present only once a handshake succeeded. */
  readonly protocol: ProtocolVersion | null
  readonly capabilities: readonly string[]
  readonly coreVersion: string | null
  readonly lastSequence: number
  /** Live Core update blockers; null means awaiting a fresh projection, absent on older Core. */
  readonly activeTaskIds?: readonly string[] | null
  /** Bounded, already redacted reason for the current state. */
  readonly reason: string | null
  readonly availability: CoreAvailabilityCode | null
  readonly reconnectAttempts: number
}

/**
 * Bounded typed execution-ledger projection (plan 08-1/08-2/08-3), decoded
 * from `EventEnvelope.executionEvent` when Core emitted a typed `ledger.*`
 * row. `body` is already-parsed JSON of the ExecutionEventV1 variant named
 * by `CoreEvent.eventType` (e.g. `ledger.tool_call`); it carries no raw
 * prompt/secret content — Core never puts that there either.
 */
export interface TypedExecutionEvent {
  readonly schemaVersion: number
  readonly eventId: string
  readonly runScope: string
  readonly runId: string
  readonly sessionId: string
  readonly createdAtMs: number
  readonly stateAfter: string
  readonly actionId: string
  readonly toolCallId: string
  readonly observationId: string
  readonly receiptId: string
  readonly failureId: string
  readonly workflowRunId: string
  readonly nodeId: string
  readonly attemptId: string
  readonly effectId: string
  readonly modelRequestId: string
  readonly body: unknown
  readonly secretsPresent: boolean
  readonly redactionDigest: string
}

/** Bounded Core-owned projection of a TaskCheckpoint, without raw task data. */
export interface TaskCheckpointRef {
  readonly kind: string
  readonly id: string
  readonly contentHash: string
  readonly sensitivity: string
}

export interface SkillMetadata {
  readonly schemaVersion: number
  readonly skillId: string
  readonly name: string
  readonly description: string
  readonly version: string
  readonly scope: string
  readonly sourceKind: string
  readonly sourceRef: string
  readonly contentHash: string
  readonly allowedTools: readonly string[]
  readonly requiredCapabilities: readonly string[]
  readonly disableModelInvocation: boolean
  readonly referenceCount: number
  readonly validationStatus: string
  readonly validationErrorCode: string
  readonly warnings: readonly string[]
  readonly trustDecision?: string
  readonly riskClass?: string
  readonly findingsCount?: number
}

export interface SkillDiagnostic {
  readonly code: string
  readonly skillId: string
  readonly sourceKind: string
  readonly sourceRef: string
  readonly message: string
}

export interface SkillCatalog {
  readonly schemaVersion: number
  readonly skills: readonly SkillMetadata[]
  readonly diagnostics: readonly SkillDiagnostic[]
}

export interface SkillContentResult {
  readonly schemaVersion: number
  readonly skillId: string
  readonly version: string
  readonly content: string
  readonly contentHash: string
  readonly sourceRef: string
  readonly errorCode: string
  readonly errorMessage: string
  readonly cacheHit: boolean
}

export interface SkillReferenceResult {
  readonly schemaVersion: number
  readonly skillId: string
  readonly reference: string
  readonly content: string
  readonly contentHash: string
  readonly sourceRef: string
  readonly errorCode: string
  readonly errorMessage: string
}

export type TaskCheckpointRecoveryDisposition =
  | 'no_checkpoint'
  | 'replayable'
  | 'terminal'
  | 'blocked'

export interface TaskCheckpointProjection {
  readonly schemaVersion: number
  readonly checkpointId: string
  readonly taskId: string
  readonly workspaceId: string
  readonly parentCheckpointId: string
  readonly status: string
  readonly sourceEventSeq: number
  readonly createdAt: number
  readonly completedCount: number
  readonly remainingCount: number
  readonly blockerCount: number
  readonly blockers: readonly string[]
  readonly refs: readonly TaskCheckpointRef[]
  readonly recoveryDisposition: TaskCheckpointRecoveryDisposition | string
  readonly recoveryWarning: string
  readonly replayedEventTypes: readonly string[]
  readonly canRequestResume: boolean
  readonly replayedEventCount: number
  readonly policyId: string
  readonly errorCode: string
}

export interface TaskCheckpointActionResult {
  readonly taskId: string
  readonly checkpointId: string
  readonly action: 'acknowledge_recovery' | 'request_resume' | string
  readonly applied: boolean
  readonly deduplicated: boolean
  readonly errorCode: string
  readonly errorMessage: string
}

export interface AnalysisKernelProjection {
  readonly schemaVersion: number
  readonly kernelId: string
  readonly taskId: string
  readonly workspaceId: string
  readonly runtimeVersion: string
  readonly packageManifestHash: string
  readonly policyHash: string
  readonly status: string
  readonly revision: number
  readonly limitsJson: string
  readonly objectCount: number
  readonly truncated: boolean
  readonly errorCode: string
}

export interface AnalysisKernelResult {
  readonly schemaVersion: number
  readonly requestId: string
  readonly status: string
  readonly inlineResult: string
  readonly sensitivity: string
  readonly provenance: string
  readonly errorClass: string
}

export interface GoalCriterion {
  readonly id: string
  readonly kind: string
  readonly statement: string
  readonly status: string
  readonly evidenceRef: string
  readonly verifierId: string
  readonly verifierVersion: string
  readonly verifiedAtMs: number
  readonly provenance: string
}

export interface GoalProjection {
  readonly schemaVersion: number
  readonly goalId: string
  readonly version: number
  readonly workspaceId: string
  readonly chatId: string
  readonly objective: string
  readonly successCriteria: readonly GoalCriterion[]
  readonly status: string
  readonly progressSummary: string
  readonly completedCriteria: readonly string[]
  readonly remainingCriteria: readonly string[]
  readonly blockers: readonly string[]
  readonly nextAction: string
  readonly workflowRunIds: readonly string[]
  readonly childRunIds: readonly string[]
  readonly checkpointId: string
  readonly tokenBudget: number
  readonly costBudgetMicros: number
  readonly continuationBudget: number
  readonly createdAtMs: number
  readonly updatedAtMs: number
  readonly contentHash: string
  readonly recoveryWarning: string
  readonly errorCode: string
}

export interface GoalListProjection {
  readonly schemaVersion: number
  readonly goals: readonly GoalProjection[]
  readonly errorCode: string
  readonly truncated: boolean
}

export interface GoalActionResult {
  readonly schemaVersion: number
  readonly goalId: string
  readonly action: string
  readonly applied: boolean
  readonly deduplicated: boolean
  readonly goalVersion: number
  readonly errorCode: string
  readonly errorMessage: string
  readonly sequenceId: number
  readonly goal: GoalProjection | null
}

export interface ContinuationProjection {
  readonly schemaVersion: number
  readonly runId: string
  readonly ownerScope: string
  readonly policyId: string
  readonly policyRevision: number
  readonly policyHash: string
  readonly state: string
  readonly continuationIndex: number
  readonly maxContinuations: number
  readonly modelTurns: number
  readonly maxModelTurns: number
  readonly tokenUsed: number
  readonly costUsedMicros: number
  readonly stopReason: string
  readonly errorCode: string
  readonly gates: readonly ContinuationGateProjection[]
}

export interface ContinuationGateProjection {
  readonly gateId: string
  readonly kind: string
  readonly capabilityRef: string
  readonly status: string
  readonly evidenceRef: string
  readonly errorCode: string
}

export interface RefinementProjection {
  readonly schemaVersion: number
  readonly candidateId: string
  readonly revision: number
  readonly ownerScope: string
  readonly kind: string
  readonly target: string
  readonly status: string
  readonly patternKey: string
  readonly title: string
  readonly evidenceCount: number
  readonly conflictCount: number
  readonly confidence: number
  readonly contentHash: string
  readonly policySnapshotHash: string
  readonly version: number
  readonly errorCode: string
  readonly updatedAtMs: number
}

export interface RefinementActionResult {
  readonly schemaVersion: number
  readonly candidateId: string
  readonly revision: number
  readonly action: string
  readonly applied: boolean
  readonly deduplicated: boolean
  readonly version: number
  readonly status: string
  readonly errorCode: string
}

export interface ContinuationActionResult {
  readonly schemaVersion: number
  readonly runId: string
  readonly action: string
  readonly applied: boolean
  readonly deduplicated: boolean
  readonly errorCode: string
}

export interface WorkspaceStateCheckpointProjection {
  readonly schemaVersion: number
  readonly operation: string
  readonly projectId: string
  readonly taskId: string
  readonly checkpointId: string
  readonly state: string
  readonly conflictCount: number
  readonly fileCount: number
  readonly snapshotHash: string
  readonly errorCode: string
  readonly errorMessage?: string
}

export interface CoreEvent {
  readonly sequenceId: number
  /** Original time for events projected from the durable conversation log. */
  readonly timestampMs?: number
  readonly coreInstanceId?: string
  readonly sessionEpoch?: number
  readonly taskId: string
  readonly eventType: string
  /** Redacted UTF-8 payload as produced by Core; never a secret value. */
  readonly payload: string
  /** Metadata-only typed Core image-generation response projection, encoded as bounded JSON text. */
  readonly imageGeneration?: string
  /** Present only for typed `ledger.*` rows (plan 08-3); null otherwise. */
  readonly executionEvent: TypedExecutionEvent | null
  /** Present only for the typed TaskCheckpoint projection response. */
  readonly taskCheckpoint?: TaskCheckpointProjection | null
  /** Present only for the typed TaskCheckpoint action response. */
  readonly taskCheckpointAction?: TaskCheckpointActionResult | null
  readonly analysisKernel?: AnalysisKernelProjection | null
  readonly analysisKernelResult?: AnalysisKernelResult | null
  /** Present only for the typed Core skill catalog response. */
  readonly skillCatalog?: SkillCatalog | null
  /** Present only for explicit skill progressive-disclosure responses. */
  readonly skillContent?: SkillContentResult | null
  readonly skillReference?: SkillReferenceResult | null
  /** Present only for the typed Core Goal projection response. */
  readonly goal?: GoalProjection | null
  readonly goalList?: GoalListProjection | null
  readonly goalAction?: GoalActionResult | null
  readonly continuation?: ContinuationProjection | null
  readonly continuationAction?: ContinuationActionResult | null
  readonly workspaceStateCheckpoint?: WorkspaceStateCheckpointProjection | null
  readonly refinement?: RefinementProjection | null
  readonly refinementList?: { readonly candidates: readonly RefinementProjection[]; readonly truncated: boolean; readonly errorCode: string } | null
  readonly refinementAction?: RefinementActionResult | null
  /** Typed page/live projection from the Core-owned conversation log. */
  readonly conversationEventLog?: ConversationEventLogPage | null
  /** Typed metadata-only Workbench projection. */
  readonly conversationWorkbench?: ConversationWorkbenchProjection | null
  readonly capabilityWorkbench?: CapabilityWorkbenchProjection | null
  readonly teamCoordinator?: TeamCoordinatorProjection | null
  readonly projectInstructionStack?: ProjectInstructionStackProjection | null
  readonly workspaceSets?: WorkspaceSetsProjection | null
  readonly knowledgeSourceRegistry?: KnowledgeSourceRegistryProjection | null
  readonly durableRemoteTaskBridge?: DurableRemoteTaskBridgeProjection | null
  readonly messageInterventionPolicies?: MessageInterventionPoliciesProjection | null
  readonly batchInvocationRuntime?: BatchInvocationRuntimeProjection | null
  readonly policyAwareToolResultCache?: PolicyAwareToolResultCacheProjection | null
  readonly codeAnchoredIntentMarkers?: CodeAnchoredIntentMarkersProjection | null
  readonly modelPurposeRouting?: ModelPurposeRoutingProjection | null
  readonly localModelRuntimeManager?: LocalModelRuntimeManagerProjection | null
  readonly architectureSnapshot?: ArchitectureSnapshotProjection | null
  readonly persistentAgentOrganizationRegistry?: PersistentAgentOrganizationRegistryProjection | null
  readonly executionEnvironmentProfile?: ExecutionEnvironmentProfileProjection | null
  readonly contextNamespace?: ContextNamespaceProjection | null
  readonly backgroundExecution?: BackgroundExecutionProjection | null
  readonly agentGitChangeSets?: AgentGitChangeSetsProjection | null
  readonly architectEditorPipeline?: ArchitectEditorPipelineProjection | null
  readonly eventVisualizerRegistry?: EventVisualizerRegistryProjection | null
  readonly reasoningOperatorLibrary?: ReasoningOperatorLibraryProjection | null
  readonly outputGuardrailPipeline?: OutputGuardrailPipelineProjection | null
}

/** Safe main-process marker shown in the trace; raw shell log fields stay local. */
export interface ShellDiagnostic {
  readonly event: 'shell.ollama_download_fallback'
  readonly errorCode: 'client_blocked'
  readonly source: 'electron_transport'
  readonly operation: 'ollama.download'
}

export interface CapabilityWorkbenchProjection {
  readonly schemaVersion: number
  readonly instanceId: string
  readonly operation: string
  readonly revision: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}

export interface TeamCoordinatorProjection {
  readonly schemaVersion: number
  readonly workItemId: string
  readonly operation: string
  readonly revision: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}

export interface ProjectInstructionStackProjection {
  readonly schemaVersion: number
  readonly workspaceRoot: string
  readonly operation: string
  readonly revision: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}

export interface WorkspaceSetsProjection {
  readonly schemaVersion: number
  readonly setId: string
  readonly operation: string
  readonly version: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}

export interface KnowledgeSourceRegistryProjection {
  readonly schemaVersion: number
  readonly sourceId: string
  readonly operation: string
  readonly version: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}

export interface DurableRemoteTaskBridgeProjection {
  readonly schemaVersion: number
  readonly remoteTaskId: string
  readonly operation: string
  readonly version: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}

export interface MessageInterventionPoliciesProjection {
  readonly schemaVersion: number
  readonly operation: string
  readonly version: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}
export interface BatchInvocationRuntimeProjection {
  readonly schemaVersion: number; readonly batchId: string; readonly operation: string
  readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown
}
export interface PolicyAwareToolResultCacheProjection {
  readonly schemaVersion: number; readonly operation: string; readonly cacheKey: string
  readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown
}
export interface CodeAnchoredIntentMarkersProjection { readonly schemaVersion: number; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface ModelPurposeRoutingProjection { readonly schemaVersion: number; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface LocalModelRuntimeManagerProjection { readonly schemaVersion: number; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface ArchitectureSnapshotProjection { readonly schemaVersion: number; readonly snapshotId: string; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface PersistentAgentOrganizationRegistryProjection {
  readonly schemaVersion: number
  readonly requestId: string
  readonly agentId: string
  readonly operation: string
  readonly revision: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}
export interface ExecutionEnvironmentProfileProjection { readonly schemaVersion: number; readonly requestId: string; readonly profileId: string; readonly operation: string; readonly revision: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface ContextNamespaceProjection { readonly schemaVersion: number; readonly requestId: string; readonly operation: string; readonly revision: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface BackgroundExecutionProjection { readonly schemaVersion: number; readonly requestId: string; readonly runId: string; readonly operation: string; readonly revision: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }

export interface AgentGitChangeSetsProjection {
  readonly schemaVersion: number
  readonly changeSetId: string
  readonly operation: string
  readonly version: number
  readonly status: string
  readonly errorCode: string
  readonly projection: unknown
}

export interface ArchitectEditorPipelineProjection { readonly schemaVersion: number; readonly pipelineId: string; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface EventVisualizerRegistryProjection { readonly schemaVersion: number; readonly visualizerId: string; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface ReasoningOperatorLibraryProjection { readonly schemaVersion: number; readonly operatorId: string; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }
export interface OutputGuardrailPipelineProjection { readonly schemaVersion: number; readonly pipelineId: string; readonly operation: string; readonly version: number; readonly status: string; readonly errorCode: string; readonly projection: unknown }

export interface ConversationEventProjection {
  readonly schemaVersion: number
  readonly conversationId: string
  readonly eventId: string
  readonly sequence: number
  readonly timestampMs: number
  readonly kind: string
  readonly category: string
  readonly payload: unknown
  readonly correlationId: string
  readonly causationId: string
  readonly taskId: string
  readonly runId: string
  readonly turnId: string
  readonly clientMessageId: string
  readonly persistenceClass: string
  readonly sensitivity: string
}

export interface ConversationEventLogPage {
  readonly schemaVersion: number
  readonly operation: 'history' | 'subscribed' | 'live' | string
  readonly conversationId: string
  readonly events: readonly ConversationEventProjection[]
  readonly oldestSequence: number
  readonly newestSequence: number
  readonly hasOlder: boolean
  readonly hasNewer: boolean
  readonly earliestAvailableSequence: number
  readonly errorCode: string
}

export interface ConversationWorkbenchTab {
  readonly id: string
  readonly label: string
  readonly availability: 'available' | 'unavailable' | string
  readonly reason: string
  readonly badgeSource: string
  readonly persistence: 'presentation_only' | string
}

export interface ConversationWorkbenchProjection {
  readonly schemaVersion: number
  readonly conversationId: string
  readonly workspaceId: string
  readonly runId: string
  readonly backendSnapshotHash: string
  readonly capabilitySnapshotHash: string
  readonly eventCursor: number
  readonly eventCount: number
  readonly taskCount: number
  readonly usageInputTokens: number
  readonly usageOutputTokens: number
  readonly tabs: readonly ConversationWorkbenchTab[]
  readonly redaction: string
}

/** Owner-Shell-only finite presentation command. No executable arguments or secrets. */
export type UiViewTarget =
  | { readonly view: 'scheduled' | 'operations' | 'listening' | 'hive' | 'settings'; readonly chatId?: never }
  | { readonly view: 'chat' | 'chat_context' | 'chat_summary'; readonly chatId: string }

export interface UiViewRequest {
  readonly operationId: string
  readonly viewGeneration: string
  readonly expiresAtMs: number
  readonly target: UiViewTarget
}

/** Private appearance-only attestation, correlated to a live owner request. */
export type UiSnapshotAttestationRequest = {
  readonly region?: 'appearance_theme_cards'
  readonly operationId: string
  readonly navigationOperationId: string
  readonly viewGeneration: string
  readonly attestationId: string
  readonly expiresAtMs: number
} | {
  readonly region: 'app_window'
  readonly operationId: string
  readonly navigationOperationId: null
  readonly viewGeneration: null
  readonly attestationId: string
  readonly expiresAtMs: number
}

export type UiSnapshotRegion = {
  readonly kind: 'appearance_theme_cards'
  readonly navigationOperationId: string
  readonly viewGeneration: string
  readonly presentationEpoch: string
  readonly rect: Readonly<{ x: number; y: number; width: number; height: number }>
} | {
  readonly kind: 'app_window'
  readonly navigationOperationId: null
  readonly viewGeneration: null
  readonly presentationEpoch: string
  readonly rect: null
}

export interface UiSnapshotAttestation {
  readonly operationId: string
  readonly navigationOperationId: string | null
  readonly viewGeneration: string | null
  readonly attestationId: string
  readonly region: UiSnapshotRegion | null
}

export interface UiViewAck {
  readonly operationId: string
  readonly viewGeneration: string
  readonly target: UiViewTarget
  readonly outcome: 'applied' | 'blocked' | 'stale'
}

/** Private Main-to-renderer owner lifecycle readiness fence. */
export interface ChatLifecycleReadinessRequest {
  readonly operationId: string
  readonly generation: string
  readonly expiresAtMs: number
  readonly chatId: string
  readonly action: 'inspect' | 'archive' | 'unarchive' | 'delete'
  readonly phase: 'reserve' | 'commit' | 'release'
}
export interface ChatLifecycleReadinessAck {
  readonly operationId: string
  readonly generation: string
  readonly chatId: string
  readonly action: 'inspect' | 'archive' | 'unarchive' | 'delete'
  readonly phase: 'reserve' | 'commit'
  readonly outcome: 'ready' | 'blocked' | 'stale'
}

export type ShellEvent =
  | { readonly kind: 'state'; readonly state: ShellState }
  | { readonly kind: 'core-event'; readonly event: CoreEvent }
  /** Live owner-Shell admission notification, never part of Core event replay. */
  | { readonly kind: 'ordinary-chat-admitted'; readonly chatId: string }
  /** Owner-only refresh hint after a durable project create receipt. */
  | { readonly kind: 'ordinary-project-created' }
  | { readonly kind: 'ui-view-request'; readonly request: UiViewRequest }
  | { readonly kind: 'ui-snapshot-attest'; readonly request: UiSnapshotAttestationRequest }
  | { readonly kind: 'ui-snapshot-dispose'; readonly operationId: string; readonly viewGeneration: string | null }
  | { readonly kind: 'chat-lifecycle-readiness'; readonly request: ChatLifecycleReadinessRequest }
  | { readonly kind: 'diagnostic'; readonly diagnostic: ShellDiagnostic }
  | { readonly kind: 'update'; readonly status: UpdateStatus }
  | { readonly kind: 'listener-runtime'; readonly status: ListenerRuntimeStatus }
  | { readonly kind: 'ollama-runtime'; readonly status: OllamaRuntimeStatus }
  | { readonly kind: 'repair'; readonly status: RepairStatus }

export type RepairPhase =
  | 'idle'
  | 'available'
  | 'preparing'
  | 'diagnosing'
  | 'ready_to_commit'
  | 'committing'
  | 'ready_to_push'
  | 'pushing'
  | 'waiting_ci'
  | 'ready_to_update'
  | 'failed'
  | 'cancelled'

export type RepairCheckState = 'unknown' | 'pending' | 'success' | 'failure'

export interface RepairTestResult {
  readonly name: string
  readonly state: 'pending' | 'passed' | 'failed' | 'skipped'
  readonly detail: string
}

export interface RepairEvidenceEntry {
  readonly phase: RepairPhase
  readonly atMs: number
  readonly result: 'pending' | 'passed' | 'failed' | 'cancelled'
  readonly commit: string | null
  readonly ciState: RepairCheckState
  readonly detail: string
}

/** Redacted metadata for one observed repair candidate; legacy counters lack these details. */
export interface RepairFailureRecord {
  readonly atMs: number
  readonly taskDigest: string
  readonly sequence: number
  readonly code: string
  readonly source: string
  readonly operation: string
  readonly coreVersion: string
}

export interface RepairFailureGroup {
  readonly fingerprint: string
  readonly code: string
  readonly count: number
}

export interface RepairFailureArchive {
  readonly atMs: number
  readonly count: number
  readonly groups: readonly RepairFailureGroup[]
  readonly records: readonly RepairFailureRecord[]
}

export interface RepairStatus {
  readonly phase: RepairPhase
  readonly repairId: string | null
  readonly workspacePath: string | null
  readonly baseCommit: string | null
  readonly branch: string | null
  readonly taskId: string | null
  readonly errorCount: number
  readonly repeatedPatterns: number
  readonly summary: string
  readonly diffStat: string
  readonly tests: readonly RepairTestResult[]
  readonly commit: string | null
  readonly ciState: RepairCheckState
  readonly error: string | null
  readonly updatedAtMs: number
  /** Provider/model selected for the current or last repair run. */
  readonly provider?: ChatProviderMode | null
  readonly model?: string | null
  /** Bounded, redacted stage evidence for repair/update review. */
  readonly evidence?: readonly RepairEvidenceEntry[]
  readonly failureGroups?: readonly RepairFailureGroup[]
  readonly failureRecords?: readonly RepairFailureRecord[]
  readonly failureArchives?: readonly RepairFailureArchive[]
  /** All archived candidates, including archive batches outside the retained detail limit. */
  readonly archivedErrorCount?: number
}

/** Model providers the shell can configure. */
export const PROVIDER_KINDS = ['literouter', 'openai_compatible', 'openai_responses', 'ollama'] as const
export const OLLAMA_DEFAULT_BASE_URL = 'http://127.0.0.1:11434/v1'

/** Vendor identities available through the OpenAI-compatible transport. */
export const PROVIDER_PROFILE_IDS = [
  'openai', 'openrouter', 'groq', 'gemini', 'mistral', 'cloudflare_workers_ai',
  'nvidia_nim', 'cerebras', 'hugging_face',
  'deepseek', 'xai', 'together_ai', 'fireworks_ai', 'moonshot', 'zai', 'sambanova', 'nebius', 'rout', 'anymodel', 'unorouter',
  'custom'
] as const

/** Default base URLs for fixed-endpoint vendor profiles. */
export const PROVIDER_PROFILE_ENDPOINTS: Readonly<Partial<Record<ProviderProfileId, string>>> = {
  openai: 'https://api.openai.com/v1',
  openrouter: 'https://openrouter.ai/api/v1',
  groq: 'https://api.groq.com/openai/v1',
  gemini: 'https://generativelanguage.googleapis.com/v1beta/openai',
  mistral: 'https://api.mistral.ai/v1',
  nvidia_nim: 'https://integrate.api.nvidia.com/v1',
  cerebras: 'https://api.cerebras.ai/v1',
  hugging_face: 'https://router.huggingface.co/v1',
  deepseek: 'https://api.deepseek.com/v1',
  xai: 'https://api.x.ai/v1',
  together_ai: 'https://api.together.ai/v1',
  fireworks_ai: 'https://api.fireworks.ai/inference/v1',
  moonshot: 'https://api.moonshot.ai/v1',
  zai: 'https://api.z.ai/api/paas/v4',
  sambanova: 'https://api.sambanova.ai/v1',
  nebius: 'https://api.tokenfactory.nebius.com/v1',
  rout: 'https://api.rout.my/v1',
  anymodel: 'https://anymodel.org/v1',
  unorouter: 'https://api.unorouter.com/v1'
}

export type ProviderKind = (typeof PROVIDER_KINDS)[number]
export type ProviderProfileId = (typeof PROVIDER_PROFILE_IDS)[number]

export type FreeAccessProbePolicy = 'disabled' | 'passive_only' | 'on_first_use' | 'periodic_bounded' | 'manual_only'
export type FreeAccessRoutingMode = 'any' | 'prefer_free' | 'free_only'

/**
 * Per-provider minimum spacing between model request starts.
 *
 * It is a local pacing guard, not a retry: LiteRouter limits how often its
 * tier accepts messages, while other providers need no such delay.
 */
export interface RequestPacingSettings {
  readonly enabled: boolean
  readonly intervalMs: number
  readonly freeIntervalMs: number
}

/** Per-model token pricing in USD per 1M tokens. */
export interface ModelPricingSettings {
  readonly inputUsdPer1M: number
  readonly cachedInputUsdPer1M: number
  readonly outputUsdPer1M: number
  readonly peakInputUsdPer1M?: number
  readonly peakCachedInputUsdPer1M?: number
  readonly peakOutputUsdPer1M?: number
}

/** Optional per-model capability flags configured by the user. */
export interface ModelCapabilitiesSettings {
  readonly jsonOutput?: boolean
  readonly toolCalls?: boolean
  readonly responsesApi?: boolean
  readonly anthropicApi?: boolean
  readonly chatPrefixCompletion?: boolean
  readonly fimCompletion?: boolean
  readonly vision?: boolean
}

/** Per-model rolling request limits and optional token pricing. Disabled and empty by default. */
export interface ModelRateLimitSettings {
  readonly enabled: boolean
  readonly rpm: number
  readonly rph: number
  readonly rp4h?: number
  readonly tpm?: number
  readonly rpd: number
  readonly concurrencyLimit?: number
  readonly contextLengthTokens?: number
  readonly contextCompressionTokens?: number
  readonly maxOutputTokens?: number
  readonly capabilities?: ModelCapabilitiesSettings
  readonly dailyTokenQuota?: number | null
  readonly quotaResetUtcMidnight?: boolean
  readonly resetScheduleEnabled?: boolean
  readonly resetTimeMinutes?: number
  readonly resetUtcOffsetHours?: number
  readonly pricing?: ModelPricingSettings
  readonly tokenMultiplier?: number | null
  readonly cacheTokenMultiplier?: number | null
}

export type ProviderModelRateLimits = Readonly<Record<string, ModelRateLimitSettings>>

/** Largest interval the shell and Core accept for one request pause. */
export const REQUEST_PACING_MAX_INTERVAL_MS = 3_600_000
/** Legacy intervals are retained for settings migration; no provider cap is assumed. */
export const REQUEST_PACING_DEFAULT_INTERVAL_MS = 0
export const REQUEST_PACING_DEFAULT_FREE_INTERVAL_MS = 0

/** Pacing is disabled by default for every provider. */
export function defaultRequestPacing(_provider: ProviderKind): RequestPacingSettings {
  return {
    enabled: false,
    intervalMs: REQUEST_PACING_DEFAULT_INTERVAL_MS,
    freeIntervalMs: REQUEST_PACING_DEFAULT_FREE_INTERVAL_MS
  }
}

/** Единственный источник модели для одной задачи в чате. */
export type ChatProviderMode = ProviderKind | 'codex_cli'

/** Which half of the provider catalogue the user works with. */
export type ModelTier = 'free' | 'paid'

export interface ProviderProfileSummary {
  readonly model: string
  readonly baseUrl: string
  readonly tier: ModelTier
  readonly configured: boolean
  readonly profileId?: ProviderProfileId
  readonly accountId?: string
  readonly freeAccessProbePolicy?: FreeAccessProbePolicy
  readonly requestPacing?: RequestPacingSettings
  readonly modelRateLimits?: ProviderModelRateLimits
  /**
   * Model ids whose convenience limit cards the user explicitly removed.
   * Absent ids are re-shown as auto-added cards only for the active model;
   * ids listed here stay hidden until the model is saved with limits again.
   */
  readonly removedModelLimitCards?: readonly string[]
}


/** Credential-backed provider; local Ollama is intentionally keyless. */
export type CredentialProviderKind = Exclude<ProviderKind, 'ollama'>

/** Secret-free identity of one named credential in an exact provider/profile family. */
export interface ProviderCredentialKeySummary {
  readonly id: string
  readonly name: string
  readonly selected: boolean
  readonly configured: boolean
  /** Opaque randomly generated binding, never a secret or a digest of a secret. */
  readonly credentialBinding?: string
}

/** Chat credential family. Hive's isolated primary/fallback keys remain separate. */
export interface ProviderCredentialFamilySummary {
  readonly provider: CredentialProviderKind
  /** Required for openai_compatible, absent for other providers. */
  readonly profileId?: ProviderProfileId
  readonly revision: number
  readonly selectedKeyId: string | null
  readonly keys: readonly ProviderCredentialKeySummary[]
}

/** Exact named credential mutation scope; expected revision prevents stale writes. */
export interface ProviderCredentialMutation {
  readonly provider: CredentialProviderKind
  readonly profileId?: ProviderProfileId
  readonly expectedRevision: number
}

/** Secret-free identity of one saved named LiteRouter API key. */
export interface LiteRouterKeySummary {
  readonly id: string
  readonly name: string
  readonly selected: boolean
  /** Opaque randomly generated revision, never an API key or key digest. */
  readonly credentialBinding?: string
}

/**
 * Secret-free view of the stored provider settings. The key itself never
 * crosses into the renderer — only whether one is stored.
 */
export interface ProviderSummary {
  readonly provider: ProviderKind
  readonly model: string
  readonly baseUrl: string
  readonly tier: ModelTier
  readonly configured: boolean
  readonly profileId?: ProviderProfileId
  readonly accountId?: string
  readonly profiles: Readonly<Record<ProviderKind, ProviderProfileSummary>>
  /** Saved settings for each vendor sharing the OpenAI-compatible transport. */
  readonly compatibleProfiles?: Readonly<Partial<Record<ProviderProfileId, ProviderProfileSummary>>>
  /** Authoritative named chat credential families, including saved empty families. */
  readonly credentialFamilies?: readonly ProviderCredentialFamilySummary[]
  /** Legacy LiteRouter projection for older renderers. */
  readonly liteRouterKeys?: readonly LiteRouterKeySummary[]
  readonly freeAccessRoutingMode?: FreeAccessRoutingMode
  readonly allowPaidFallback?: boolean
  /** Whether the isolated primary Hive API key is stored in provider.json. */
  readonly hiveApiKeyConfigured: boolean
  /** Whether the isolated fallback Hive API key is stored in provider.json. */
  readonly hiveFallbackApiKeyConfigured: boolean
  /** Per-provider configured status for the isolated primary Hive API keys. */
  readonly hiveApiKeysConfigured?: Readonly<Partial<Record<string, boolean>>>
  /** Per-provider configured status for the isolated fallback Hive API keys. */
  readonly hiveFallbackApiKeysConfigured?: Readonly<Partial<Record<string, boolean>>>
  readonly requestPacing?: RequestPacingSettings
  readonly modelRateLimits?: ProviderModelRateLimits
  /** Convenience limit cards the user removed for the active profile. */
  readonly removedModelLimitCards?: readonly string[]
}

/** Модель, опубликованная локальным Codex app-server. */
export interface CodexModel {
  readonly id: string
  readonly model: string
  readonly displayName: string
  readonly description: string
  readonly defaultReasoningEffort: string
  readonly supportedReasoningEfforts: readonly string[]
  readonly isDefault: boolean
}

export interface CodexRateLimitWindow {
  readonly usedPercent: number
  readonly remainingPercent: number
  readonly resetsAt: number | null
  readonly windowDurationMins: number | null
}

export interface CodexRateLimit {
  readonly limitId: string
  readonly planType: string | null
  readonly primary: CodexRateLimitWindow | null
  readonly secondary: CodexRateLimitWindow | null
  readonly individualRemainingPercent: number | null
  readonly individualResetsAt: number | null
  readonly reached: boolean
}

export interface CodexStatus {
  readonly installed: boolean
  readonly installing: boolean
  readonly loggingIn: boolean
  readonly available: boolean
  readonly loggedIn: boolean
  readonly selectedModel: string
  readonly models: readonly CodexModel[]
  readonly rateLimits: readonly CodexRateLimit[]
  readonly lastUpdatedMs: number | null
  readonly error: string | null
}

/** Where the shell learned the user's name. */
export type IdentitySource = 'github' | 'git' | 'os'

export interface UserIdentity {
  readonly name: string
  readonly source: IdentitySource
}

/** Git state of the open project, shown above the composer. */
export interface RepositorySummary {
  readonly branch: string
  readonly added: number
  readonly removed: number
}

/** One prompt the user sent from a chat, and the task it started. */
export interface ChatMessage {
  readonly taskId: string
  /** Main-owned immutable one-shot native route marker; never an authority grant. */
  readonly nativeExecution?: 'antigravity_native_v1'
  readonly clientMessageId?: string
  readonly prompt: string
  readonly atMs: number
  /** Terminal replay arrived before the authoritative start label. */
  readonly automationPromptPending?: boolean
  readonly automationOutcome?: {
    readonly outcome: 'succeeded' | 'failed' | 'cancelled' | 'blocked'
    readonly errorCode?: string
  }
}

export type AutomationChatMode = 'new_per_run' | 'shared'

/** Filesystem isolation mode for a chat session. */
export type ChatIsolationMode = 'shared_workspace' | 'isolated_worktree'

/** Thinking / reasoning effort level selected in the composer. */
export type ChatThinkingLevel = 'auto' | 'off' | 'low' | 'medium' | 'high' | 'xhigh' | 'max'

/** Per-chat session settings persisted additively in `chats.json`. */
export interface ChatSessionSettings {
  readonly provider?: ChatProviderMode
  readonly profileId?: ProviderProfileId
  readonly model?: string
  readonly permissionMode?: PermissionMode
  readonly isolationMode?: ChatIsolationMode
  readonly reasoningEffort?: ChatThinkingLevel
}

/** A conversation of the shell, optionally scoped to one workspace. */
export interface ChatRecord {
  readonly id: string
  readonly workspacePath: string | null
  readonly title: string
  readonly createdMs: number
  readonly updatedMs: number
  /** Tasks started from this chat; the transcript is filtered by them. */
  readonly taskIds: readonly string[]
  readonly messages: readonly ChatMessage[]
  readonly workbenchPresentation: WorkbenchPresentation
  readonly archived?: boolean
  readonly session?: ChatSessionSettings
  readonly automationScheduleId?: string
  readonly automationRunId?: string
  readonly automationChatMode?: AutomationChatMode
}

export interface WorkbenchPresentation {
  readonly activeTab: string
  readonly splitRatio: number
  readonly collapsed: boolean
}

/** Row of the chat list: enough to render it without loading transcripts. */
export interface ChatSummary {
  readonly id: string
  readonly workspacePath: string | null
  readonly title: string
  readonly updatedMs: number
  readonly messageCount: number
  readonly archived?: boolean
  readonly session?: ChatSessionSettings
  readonly automationScheduleId?: string
  readonly automationRunId?: string
  readonly automationChatMode?: AutomationChatMode
}

/**
 * Один выбранный Markdown-план. Ревью запускается по одному документу, поэтому
 * несколько файлов оболочка склеивает перед отправкой в ядро — здесь они ещё
 * лежат раздельно, чтобы список в панели можно было править по одному файлу.
 */
export interface PlanFile {
  readonly fileName: string
  readonly sourceMarkdown: string
  /**
   * Абсолютный путь файла. Пустая строка означает «путь неизвестен»: так
   * бывает при перетаскивании из источника без файловой системы. Тогда
   * исправленный план можно только сохранить через диалог, но не записать
   * поверх оригинала.
   */
  readonly path: string
}

/**
 * Лимиты модели, как их сообщил провайдер. `null` означает «провайдер не
 * сказал» — это не «без ограничений», поэтому проверки при неизвестном окне
 * молчат, а не разрешают запуск как заведомо безопасный.
 */
export interface ModelLimits {
  readonly context: number | null
  readonly maxOutput: number | null
}

export interface PlanReviewReviewer {
  readonly model: string
  readonly status: string
  readonly content: string
  readonly error: string | null
}

export interface PlanReviewResult {
  readonly reviewId: string
  readonly fileName: string
  readonly fileNames: readonly string[]
  readonly synthesisModel: string
  readonly reviewers: readonly PlanReviewReviewer[]
  readonly finalMarkdown: string
}

/**
 * Исправленный по ревью план. Живёт в памяти ядра до явного сохранения:
 * показать правку и записать её — намеренно два разных действия.
 */
export interface PlanRevisionResult {
  readonly revisionId: string
  readonly reviewId: string
  readonly fileName: string
  readonly model: string
  readonly revisedMarkdown: string
  /**
   * Соседние планы, с которыми ядро сверяло правку. Пустой список означает, что
   * редактор работал по одному файлу и мог разойтись с соседним этапом, — это
   * видно в карточке до сохранения.
   */
  readonly contextFiles: readonly string[]
}

/**
 * Состояние постоянного слушания, как его называет контракт 04.1.
 *
 * Значения совпадают со снимком, который отдаёт Core: оболочка ничего не
 * переименовывает, чтобы строка в интерфейсе соответствовала строке в
 * журнале.
 */
export type ListeningState =
  | 'stopped'
  | 'starting'
  | 'listening'
  | 'paused_by_user'
  | 'paused_by_policy'
  | 'device_conflict'
  | 'device_disconnected'
  | 'engine_unavailable'
  | 'denied'

export type ListeningReason =
  | 'user_request'
  | 'quiet_hours'
  | 'blocklist'
  | 'stop_word'
  | 'permission_denied'
  | 'device_conflict'
  | 'device_disconnected'
  | 'engine_unavailable'
  | 'engine_degraded'
  | 'system_sleep'
  | 'storage_failed'
  | 'unknown'

export type AmbientExtractionState = 'disabled' | 'pending' | 'done' | 'failed'

/** Закрытый набор кодов ошибок ambient-команд. */
export type AmbientErrorCode =
  | 'LISTENER_UNAVAILABLE'
  | 'DEVICE_CONFLICT'
  | 'DEVICE_DISCONNECTED'
  | 'PERMISSION_DENIED'
  | 'POLICY_INVALID'
  | 'ENGINE_NOT_READY'
  | 'STORAGE_FAILED'
  | 'CONFIRMATION_REQUIRED'
  | 'INVALID_ARGUMENT'

export interface AmbientDevice {
  readonly device_id: string
  readonly display_name: string
  readonly is_default: boolean
  readonly is_active: boolean
}

/** Полезная нагрузка события `ambient.status`. */
export interface AmbientStatus {
  readonly state: ListeningState
  readonly reason: ListeningReason
  readonly active_device_id: string
  readonly engine_version: string
  readonly engine_ready: boolean
  readonly devices: readonly AmbientDevice[]
  /**
   * Живёт ли подписка на смену устройств. `false` означает, что список —
   * снимок, который сам не обновится: панель обязана это сказать, а не
   * показывать устаревший список как живой.
   */
  readonly watching_devices: boolean
}

/** Строка списка эпизодов. Текста здесь нет по построению. */
export interface AmbientEpisodeSummary {
  readonly episode_id: string
  readonly started_at_ms: number
  readonly speech_duration_ms: number
  readonly utterance_count: number
  readonly extraction_state: AmbientExtractionState
}

export interface AmbientUtterance {
  readonly utterance_id: string
  readonly started_at_ms: number
  readonly duration_ms: number
  readonly text: string
  readonly language: string
  readonly redacted: boolean
}

export interface AmbientQuietHours {
  readonly start_minute: number
  readonly end_minute: number
}

export interface AmbientPolicy {
  readonly quiet_hours: readonly AmbientQuietHours[]
  /** Шаблоны имён процессов. */
  readonly blocklist_patterns: readonly string[]
  readonly window_title_blocklist: readonly string[]
  readonly retention_days: number
  /** Распознавать ли обращения «Ева, открой …». */
  readonly voice_commands: boolean
  /** Открывать услышанное без подтверждения. */
  readonly voice_commands_autorun: boolean
}

/** Что услышанная команда просит сделать. */
export type VoiceCommandKind = 'open_app'

export type VoiceCommandState = 'pending' | 'launched' | 'declined' | 'expired' | 'failed'

/**
 * Одна услышанная команда, ждущая решения.
 *
 * `title` приходит только командой `ambient.listVoiceCommands`: durable-событие
 * `ambient.voice_command` несёт лишь `app_id`, потому что журнал не пересказывает
 * сказанное — он перечисляет опознанные ключи каталога.
 */
export interface VoiceCommand {
  readonly command_id: string
  readonly kind: VoiceCommandKind
  readonly app_id: string
  readonly title: string
  readonly created_at_ms: number
  readonly expires_at_ms: number
}

export interface VoiceCommandList {
  readonly commands: readonly VoiceCommand[]
  /** `false` — пользователь разрешил автозапуск, очередь в норме пуста. */
  readonly requires_confirmation: boolean
  readonly error_code: string
}

export interface VoiceCommandResolved {
  readonly launched: boolean
  readonly state: VoiceCommandState
  readonly app_id: string
  readonly error_code: string
}

/** Что предложение сделает, если его принять. */
export type AmbientProposalKind = 'suggestion' | 'reminder'

export type AmbientProposalState = 'proposed' | 'accepted' | 'declined' | 'muted' | 'expired'

/**
 * Одна карточка ограниченного предложения (этап 04.7).
 *
 * Человекочитаемый `title` приходит только командой `ambient.listProposals`:
 * durable-событие `ambient.proposal` его не несёт — по той же причине, по
 * которой `memory.pending` не несёт `statement`.
 */
export interface AmbientProposal {
  readonly proposal_id: string
  readonly kind: AmbientProposalKind
  readonly subject: string
  readonly title: string
  readonly source_episode_id: string
  readonly created_at_ms: number
  readonly expires_at_ms: number
  /** Сколько раз это предложили. Повтор поднимает счётчик, а не плодит карточки. */
  readonly occurrences: number
  readonly state: AmbientProposalState
}

/**
 * Список карточек и потолок проактивности.
 *
 * Потолок неизменяем: оболочка его показывает, но поднять не может — это
 * снимок контракта 04.1, а не настройка.
 */
export interface AmbientProposalList {
  readonly proposals: readonly AmbientProposal[]
  readonly max_per_hour: number
  readonly max_per_day: number
  readonly min_interval_ms: number
  readonly error_code: string
}

/** Ответ на решение по карточке. */
export interface AmbientProposalResolution {
  readonly applied: boolean
  readonly state: AmbientProposalState | ''
  readonly task_id: string
  readonly error_code: string
}

/**
 * Полезная нагрузка durable-события `ambient.proposal`.
 *
 * Ни текста карточки, ни темы человеческими словами здесь нет: тема сведена к
 * bounded-токену `subject_key`.
 */
export interface AmbientProposalEvent {
  readonly proposal_id: string
  readonly episode_id: string | null
  readonly kind: AmbientProposalKind
  readonly subject_key: string
  readonly proposal_state: AmbientProposalState
}

/** Доступен ли глобальный хоткей паузы, и почему нет. */
export interface AmbientHotkeyStatus {
  readonly combination: string
  readonly registered: boolean
}

/**
 * Workflow orchestration (план 06.3).
 *
 * Всё, что renderer знает о запуске, — это проекция Core: идентификаторы,
 * состояния, роли и коды ошибок. Ни prompt, ни цель child-узла, ни сырой
 * вывод инструмента в эти типы не входят по построению, потому что их нет в
 * ответе ядра.
 */
export type WorkflowScheduleEligibility = 'interval_only' | 'unavailable'

export interface WorkflowTemplateInput {
  readonly name: string
  readonly title: string
  readonly required: boolean
  readonly max_chars: number
}

export interface WorkflowTemplateSummary {
  readonly template_id: string
  readonly version: number
  readonly display_name: string
  readonly description: string
  readonly inputs: readonly WorkflowTemplateInput[]
  readonly required_capabilities: readonly string[]
  readonly schedule_eligibility: WorkflowScheduleEligibility
  readonly preview: readonly string[]
  readonly node_count: number
}

export interface WorkflowTemplateList {
  readonly templates: readonly WorkflowTemplateSummary[]
  readonly error_code: string
}

export interface WorkflowDefinitionNode {
  readonly node_id: string
  readonly action_kind: string
  readonly approval_required: boolean
  readonly block_id: string
  readonly block_version: number
}

export interface WorkflowDefinitionEdge {
  readonly from_node: string
  readonly to_node: string
  readonly channel: 'data' | 'failure'
}

export interface WorkflowDefinition {
  readonly template_id: string
  readonly version: number
  readonly display_name: string
  readonly graph_id: string
  readonly graph_version: number
  readonly graph_hash: string
  readonly schedule_eligibility: WorkflowScheduleEligibility
  readonly preview: readonly string[]
  readonly nodes: readonly WorkflowDefinitionNode[]
  readonly edges: readonly WorkflowDefinitionEdge[]
  readonly error_code: string
}

export interface WorkflowStartResult {
  readonly run_id: string
  readonly state: string
  readonly graph_hash: string
  readonly deduplicated: boolean
  readonly error_code: string
}

export interface WorkflowNodeProjection {
  readonly node_id: string
  readonly action_kind: string
  readonly role: string
  readonly state: string
  readonly attempts: number
  readonly error_code: string
  readonly message: string
  readonly approval_id: string
  readonly dependencies: readonly string[]
}

export interface WorkflowRunProjection {
  readonly run_id: string
  readonly task_id: string
  readonly template_id: string
  readonly template_version: number
  readonly graph_id: string
  readonly graph_version: number
  readonly graph_hash: string
  /** `unknown_state`, когда Core не знает такого запуска. */
  readonly state: string
  readonly terminal_reason: string
  readonly created_at_ms: number
  readonly updated_at_ms: number
  readonly nodes: readonly WorkflowNodeProjection[]
  readonly error_code: string
}

export interface WorkflowEventEntry {
  readonly sequence: number
  readonly node_id: string
  readonly event_type: string
  readonly payload: string
  readonly created_at_ms: number
}

export interface WorkflowEventList {
  readonly run_id: string
  readonly events: readonly WorkflowEventEntry[]
  readonly error_code: string
}

export interface WorkflowCancelResult {
  readonly run_id: string
  readonly cancelled: boolean
  readonly error_code: string
}

/** Fixed Core-owned recipe entry; it never contains instantiated input values. */
export interface CapabilityRecipeDescriptor {
  readonly id: string
  readonly version: number
  readonly category: 'model_comparison' | 'prompt_variants' | 'structured_output' | 'tool_use' | 'knowledge_grounding' | 'multi_agent_review' | 'local_model_fit' | 'trust_boundaries'
  readonly difficulty: 'introductory' | 'intermediate' | 'advanced'
  readonly title: string
  readonly description: string
  readonly inputs: readonly WorkflowTemplateInput[]
  readonly required_capabilities: readonly string[]
  readonly optional_capabilities: readonly string[]
  readonly workflow_binding: {
    readonly template_id: string
    readonly template_version: number
    readonly template_graph_hash: string
  } | null
  readonly preview: readonly string[]
  readonly availability:
    | { readonly status: 'ready' }
    | { readonly status: 'unsupported'; readonly reason_code: string }
  readonly content_hash: string
}

export interface CapabilityRecipeCatalog {
  readonly catalog_version: number
  readonly recipes: readonly CapabilityRecipeDescriptor[]
  readonly error_code: string
}

export interface CapabilityRecipePreflight {
  readonly catalog_version: number
  readonly recipe_id: string
  readonly recipe_version: number
  readonly recipe_hash: string
  readonly state: 'ready' | 'ready_with_warnings' | 'blocked' | 'unsupported' | 'invalid_definition'
  readonly reason_codes: readonly string[]
  readonly workflow_binding: CapabilityRecipeDescriptor['workflow_binding']
  readonly input_hash: string
  readonly workspace_hash: string
  readonly run_graph_hash: string
  readonly preview: readonly string[]
  readonly required_capabilities: readonly string[]
  readonly optional_capabilities: readonly string[]
  readonly revisions: readonly CapabilityRecipeRevision[]
  readonly workflow_budget: {
    readonly max_parallel_nodes: number
    readonly max_tokens: number
    readonly max_tool_calls: number
    readonly max_wall_clock_ms: number
  } | null
  readonly approval_points: readonly string[]
  readonly degraded_paths: readonly string[]
  readonly preflight_hash: string
  readonly error_code: string
}

export interface CapabilityRecipeRevision {
  readonly owner_kind: string
  readonly owner_id: string
  readonly revision: string | null
  readonly content_hash: string | null
  readonly state: 'pinned' | 'not_pinned'
  readonly reason_code: string
}

export interface CapabilityRecipeReplayOption {
  readonly availability: 'available' | 'unavailable'
  readonly reason_code: string
}

export interface CapabilityRecipeStartResult {
  readonly run_id: string
  readonly state: string
  readonly graph_hash: string
  readonly deduplicated: boolean
  readonly error_code: string
}

export interface CapabilityRecipeRunResult {
  readonly recipe_run: {
    readonly run_id: string
    readonly recipe_id: string
    readonly recipe_version: number
    readonly recipe_hash: string
    readonly template_id: string
    readonly template_version: number
    readonly template_graph_hash: string
    readonly run_graph_hash: string
    readonly input_hash: string
    readonly workspace_hash: string
    readonly created_at_ms: number
  } | null
  readonly run: WorkflowRunProjection
  readonly replay_options?: {
    readonly reproduce_exact: CapabilityRecipeReplayOption
    readonly rerun_current_compatible: CapabilityRecipeReplayOption
  }
  readonly error_code: string
}

export interface CapabilityRecipeForkResult {
  readonly status: 'draft_created' | 'refused'
  readonly source_run_id: string
  readonly draft_id: string
  readonly revision: number
  readonly execution_hash: string
  readonly layout_hash: string
  readonly deduplicated: boolean
  readonly error_code: string
}

export type PermissionMode = 'ask' | 'read_only' | 'full'

/**
 * Commands the renderer may ask the main process to forward to Core. The main
 * process only forwards; Core re-validates capability, policy and approval for
 * every one of them.
 */
/** Owner-only root authorization; native path selection happens in main. */
export interface ProjectCreateRootTarget {
  readonly connectionId:string
  readonly grantRevision:number
  readonly fingerprint:string
}
export interface ProjectCreateRootReceipt {
  readonly schema_version:1
  readonly root_id:string
  readonly root_revision:number
  readonly connection_id:string
  readonly grant_revision:number
  readonly fingerprint:string
  readonly canonical_root_path:string
  readonly directory_identity:string
  readonly enabled:true
}
export interface ProjectCreateRootStatus {
  readonly supported:boolean
  readonly rootRevision:number
  readonly root:ProjectCreateRootReceipt|null
}
export const RENDERER_COMMANDS = [
  'shell.getState',
  'uiView.ack',
  'uiSnapshot.attest',
  'chatLifecycle.ready',
  'shell.requestResync',
  'shell.exportDiagnostics',
  'shell.submitDiagnostics',
  'trace.export',
  'trace.submitIssue',
  'shell.pickHiveProjectFolder',
  'workspace.list',
  'workspace.pick',
  'workspace.projectCreateRootStatus',
  'workspace.projectCreateRootPick',
  'workspace.projectCreateRootRevoke',
  'workspace.projectDraft',
  'workspace.addProjectReference',
  'workspace.removeProjectReference',
  'workspace.saveProject',
  'workspace.personalDelegation',
  'workspace.select',
  'workspace.forget',
  'workspace.openFolder',
  'workspace.stageAttachments',
  'chat.previewSourceReference',
  'workspace.readAttachmentPreview',
  'chat.resumeQueuedTurn',
  'core.startTask',
  'core.getConversationEvents',
  'core.subscribeConversationEvents',
  'core.getConversationWorkbench',
  'core.getTaskCheckpoint',
  'core.resolveTaskCheckpoint',
  'core.workspaceStateCheckpoint',
  'core.incrementalChangeProtocol',
  'core.revisionSafeWorkspaceFiles',
  'core.taskWorktreeIsolation',
  'core.teamResourceBudget',
  'core.composableTerminationConditions',
  'core.workspaceBootstrapManifest',
  'core.teamCoordinationPolicies',
  'core.memoryViewsAndAdaptiveRecall',
  'core.modelEditProtocolRegistry',
  'core.remoteConversationChannels',
  'core.promptCachePlanner',
  'core.declarativeRuntimeComponents',
  'core.guidedCalibrationSessions',
  'core.extensionConformanceKit',
  'core.typedAgentHandoffContract',
  'core.schemaDrivenAgentConfiguration',
  'core.experienceReplayLibrary',
  'core.runtimeInterventionPipeline',
  'core.codeDiagnosticsFeedbackLoop',
  'core.codeReviewLane',
  'core.multiReviewerEnsemble',
  'core.languageIntelligence',
  'core.staticAnalysisPacks',
  'core.contextLoadouts',
  'core.skillSourceLifecycle',
  'core.kernelCapabilityFacade',
  'core.authorizedSecurityAssessment',
  'core.runtimeServiceGraph',
  'core.agentProgramOptimizer',
  'core.projectKnowledgeNotebook',
  'core.gitRemotePublicationProtocol',
  'core.voiceInputDictation',
  'core.offlineExperienceConsolidation',
  'core.workflowOptimizationLab',
  'core.coreTopicSubscriptionEventBus',
  'core.dependencyAwareTaskGraph',
  'core.declarativeAgentComponentRegistry',
  'core.typedContextReferences',
  'core.safeUiExtensionFramework',
  'core.capabilityWorkbench',
  'core.teamCoordinator',
  'core.projectInstructionStack',
  'core.workspaceSets',
  'core.knowledgeSourceRegistry',
  'core.durableRemoteTaskBridge',
  'core.messageInterventionPolicies',
  'core.batchInvocationRuntime',
  'core.policyAwareToolResultCache',
  'core.codeAnchoredIntentMarkers',
  'core.modelPurposeRouting',
  'core.localModelRuntimeManager',
  'core.architectureSnapshot',
  'core.persistentAgentOrganizationRegistry',
  'core.executionEnvironmentProfile',
  'core.contextNamespace',
  'core.backgroundExecution',
  'core.agentGitChangeSets',
  'core.architectEditorPipeline',
  'core.eventVisualizerRegistry',
  'core.reasoningOperatorLibrary',
  'core.outputGuardrailPipeline',
  'core.customizationInventory',
  'core.standingApprovalProfiles',
  'core.approvalPolicyProfiles',
  'core.checkpointForking',
  'core.privacyTelemetryGovernance',
  'core.conversationBridgeAdapters',
  'core.createAnalysisKernel',
  'core.getAnalysisKernel',
  'core.listAnalysisKernels',
  'core.executeAnalysisKernel',
  'core.resetAnalysisKernel',
  'core.listRefinementCandidates',
  'core.getRefinementCandidate',
  'core.refinementAction',
  'core.listSkills',
  'core.loadSkill',
  'core.loadSkillReference',
  'core.createGoal',
  'core.getGoal',
  'core.listGoals',
  'core.pauseGoal',
  'core.resumeGoal',
  'core.cancelGoal',
  'core.updateGoal',
  'core.verifyGoalCriterion',
  'core.linkGoalReference',
  'core.saveContinuationPolicy',
  'core.startContinuationRun',
  'core.getContinuationRun',
  'core.stopContinuation',
  'core.pauseContinuation',
  'core.resumeContinuation',
  'core.listRetainedChildren',
  'core.getRetainedChild',
  'core.retainChild',
  'core.sendChildFollowUp',
  'core.deleteRetainedChild',
  'core.getHiveState',
  'core.getHiveObservationStatus',
  'core.setHiveSetting',
  'core.hiveProjectInstruction',
  'core.hiveProjectSpecialists',
  'core.antigravityProbe',
  'core.hiveProjectLifecycle',
  'core.hiveProjectDetail',
  'core.stopTask',
  'core.resolveApproval',
  'core.resolveRoutingDecision',
  'core.listWorkspace',
  'core.readWorkspaceFile',
  'core.gitStatus',
  'core.gitDiff',
  'core.setPermissionMode',
  'core.runDoctor',
  'core.createDiagnosticsSnapshot',
  'core.exportDoctorLogs',
  'core.createDatabaseBackup',
  'core.prepareDatabaseRestore',
  'core.restoreDatabase',
  'core.cancelDatabaseOperation',
  'core.getModelConfig',
  'core.listModelCatalog',
  'core.selectModel',
  'core.getReceiptKeyStatus',
  'core.trustReceiptGenesis',
  'core.rotateReceiptKey',
  'core.createNewReceiptGenesis',
  'core.listMemoryPending',
  'core.getMemoryConflicts',
  'core.getMemory',
  'core.confirmMemory',
  'core.rejectMemory',
  'core.supersedeMemory',
  'core.reviseMemoryCandidate',
  'core.getContextLedger',
  'core.listTaskScratchpad',
  'core.clearTaskScratchpad',
  'core.summarizeContextNow',
  'core.pinContextItem',
  'core.readContextArtifact',
  'core.indexWorkspace',
  'core.rebuildIndex',
  'core.searchWorkspaceKnowledge',
  'core.getIndexStatus',
  'core.cancelWorkspaceIndex',
  'core.listReceipts',
  'core.verifyReceipts',
  'core.exportReceipts',
  'identity.get',
  'repository.get',
  'chat.list',
  'chat.listAll',
  'chat.create',
  'chat.open',
  'chat.appendPrompt',
  'chat.getWorkbenchPresentation',
  'chat.saveWorkbenchPresentation',
  'chat.saveSessionSettings',
  'chat.rename',
  'chat.archive',
  'chat.remove',
  'review.pickPlan',
  'review.start',
  'review.stop',
  'review.list',
  'review.get',
  'review.export',
  'review.clearHistory',
  'review.revise',
  'review.stopRevision',
  'review.saveRevision',
  'provider.get',
  'provider.save',
  'provider.select',
  'provider.clearKey',
  'provider.saveLiteRouterKey',
  'provider.selectLiteRouterKey',
  'provider.removeLiteRouterKey',
  'provider.credentials.save',
  'provider.credentials.select',
  'provider.credentials.remove',
  'provider.verifyFreeAccess',
  'provider.verifyCatalogFreeAccess',
  'codex.getStatus',
  'codex.refresh',
  'codex.install',
  'codex.login',
  'codex.selectModel',
  'repair.getStatus',
  'repair.archive',
  'repair.start',
  'repair.cancel',
  'repair.commit',
  'repair.push',
  'repair.refreshCI',
  'core.createProject',
  'core.prepareBuild',
  'core.applyApprovedBuild',
  'core.terminalExecute',
  'update.getStatus',
  'update.check',
  'update.prepare',
  'update.prepareComponents',
  'update.restart',
  'update.skip',
  'listener.getRuntimeStatus',
  'listener.checkRuntime',
  'listener.downloadRuntime',
  'ollama.getRuntimeStatus',
  'ollama.checkRuntime',
  'ollama.installRuntime',
  'ambient.setListening',
  'observation.command',
  'shell.pickFolder',
  'ambient.getStatus',
  'ambient.listEpisodes',
  'ambient.getEpisode',
  'ambient.deleteTranscripts',
  'ambient.forgetWindow',
  'ambient.getPolicy',
  'ambient.savePolicy',
  'ambient.resolveProposal',
  'ambient.listProposals',
  'ambient.listVoiceCommands',
  'ambient.resolveVoiceCommand',
  // Не команда ядра: доступность глобального хоткея знает только main, и
  // спросить её больше негде. Без этого ответа панель молча изображала бы
  // работающую третью точку входа.
  'ambient.hotkeyStatus',
  // Workflow orchestration (план 06.3): renderer только просит и показывает.
  // Подтверждение узла решается уже существующей 'core.resolveApproval'.
  'workflow.listTemplates',
  'workflow.getDefinition',
  'workflow.start',
  'workflow.getRun',
  'workflow.cancel',
  'workflow.listEvents',
  'capabilityRecipe.list',
  'capabilityRecipe.preflight',
  'capabilityRecipe.start',
  'capabilityRecipe.getRun',
  'capabilityRecipe.forkRun',
  'imageGeneration.capability',
  'imageGeneration.catalog',
  'imageGeneration.settings.get',
  'imageGeneration.settings.save',
  'imageGeneration.read',
  'imageGeneration.start',
  'imageGeneration.get',
  'imageGeneration.cancel',
  'workflowPackage.preview',
  'workflowPackage.export',
  'workflowPackage.commit',
  'workflowPackage.rebind',
  'workflowBuilder.command',
  'workflowComposer.command',
  'integrationProvider.listCatalog',
  'integrationProvider.command',
  'eventTriggerRuntime.list',
  'eventTriggerRuntime.command',
  'invocationPreset.list',
  'invocationPreset.command',
  'benchmarkMatrix.list',
  'benchmarkMatrix.start',
  'benchmarkMatrix.cancel',
  'benchmarkMatrix.approveBaseline',
  'benchmarkMatrix.strategyList',
  'benchmarkMatrix.strategyGet',
  'benchmarkMatrix.strategyEvidence',
  'benchmarkMatrix.strategyCompatibility',
  'benchmarkMatrix.strategyCompare',
  'benchmarkMatrix.strategyRegister',
  'benchmarkMatrix.strategyBind',
  'benchmarkMatrix.strategyExampleSet',
  'benchmarkMatrix.strategyOutputContract',
  'benchmarkMatrix.strategyTransition',
  'benchmarkMatrix.strategyPromote',
  'benchmarkMatrix.strategySelections',
  'agentMiddleware.list',
  'agentMiddleware.start',
  'agentMiddleware.cancel',
  'structuredResponse.list',
  'structuredResponse.cancel',
  'sensitiveDataGuardrails.status',
  'sensitiveDataGuardrails.evaluate',
  'executionPolicyProfiles.status',
  'modelResiliencePolicy.status',
  'executionBackendRegistry.list',
  'executionBackendRegistry.register',
  'executionBackendRegistry.handshake',
  'executionBackendRegistry.remove',
  'executionBackendRegistry.setDefault',
  'executionBackendRegistry.disable',
  'executionBackendRegistry.snapshot',
  'toolSimulationRuntime.status',
  'externalCodingAgentAdapter.list',
  'externalCodingAgentAdapter.status',
  'externalCodingAgentAdapter.start',
  'externalCodingAgentAdapter.cancel',
  'externalCodingAgentAdapter.a2aStatus',
  'externalCodingAgentAdapter.a2aProfileUpsert',
  'externalCodingAgentAdapter.a2aRefreshCard',
  'externalCodingAgentAdapter.a2aRegisterTask',
  'externalCodingAgentAdapter.a2aTransition',
  'externalCodingAgentAdapter.a2aReconcile',
  'agentClientProtocolBridge.list',
  'agentClientProtocolBridge.status',
  'agentClientProtocolBridge.handshake',
  'agentClientProtocolBridge.start',
  'agentClientProtocolBridge.cancel',
  'agentClientProtocolBridge.frameValidate',
  'agentRoleProfiles.list',
  'agentRoleProfiles.get',
  'agentRoleProfiles.create',
  'agentRoleProfiles.revise',
  'agentRoleProfiles.start',
  'agentRoleProfiles.cancel',
  'teamSopProtocols.list',
  'teamSopProtocols.create',
  'teamSopProtocols.revise',
  'teamSopProtocols.start',
  'teamSopProtocols.advance',
  'teamSopProtocols.reviewSession',
  'teamSopProtocols.reviseSession',
  'teamSopProtocols.cancel',
  'hardwareFitEvidence.list',
  'hardwareFitEvidence.get',
  'hardwareFitEvidence.import',
  'artifactHandoffRegistry.list',
  'artifactHandoffRegistry.get',
  'artifactHandoffRegistry.publish',
  'artifactHandoffRegistry.handoff',
  'artifactHandoffRegistry.accept',
  'artifactHandoffRegistry.revise',
  'artifactHandoffRegistry.markStale',
  'causalCollaborationBus.list',
  'causalCollaborationBus.publish',
  'causalCollaborationBus.subscribe',
  'humanWorkItems.list',
  'humanWorkItems.get',
  'humanWorkItems.create',
  'humanWorkItems.start',
  'humanWorkItems.submit',
  'humanWorkItems.accept',
  'humanWorkItems.revise',
  'humanWorkItems.cancel',
  'agenticBrowserSession.status',
  'agenticBrowserSession.create',
  'agenticBrowserSession.navigate',
  'agenticBrowserSession.snapshot',
  'agenticBrowserSession.click',
  'agenticBrowserSession.fill',
  'agenticBrowserSession.select',
  'agenticBrowserSession.press',
  'agenticBrowserSession.scroll',
  'agenticBrowserSession.wait',
  'agenticBrowserSession.back',
  'agenticBrowserSession.forward',
  'agenticBrowserSession.reload',
  'agenticBrowserSession.download',
  'agenticBrowserSession.upload',
  'agenticBrowserSession.takeControl',
  'agenticBrowserSession.returnControl',
  'agenticBrowserSession.adopt',
  'agenticBrowserSession.close',
  'automation.listSchedules',
  'automation.saveSchedule',
  'automation.trigger',
  'automation.listRuns',
  'automation.getRun',
  'automation.listEvents',
  'automation.cancel',
  'automation.setScheduleEnabled',
  'automation.deleteSchedule',
  'hive.getCityMap',
  'hive.getHoneycombWorld',
  'hive.getHoneycombDelta',
  'hive.getState',
  'hive.getObservationStatus'
] as const

export type RendererCommand = (typeof RENDERER_COMMANDS)[number]

/** One remembered workspace and whether it is still usable on this machine. */
export interface ProjectReferenceFolder { readonly rootId: string; readonly path: string }
export interface ProjectSettingsDraft { token: string; path: string; name: string; instructions: string; revision: string; references: readonly ProjectReferenceFolder[] }

/** Contextual, explicitly read-only handoff receipt (no Core chat seed). */
export interface PersonalDelegationProposal {
  readonly handoffId: string
  readonly version: number
  readonly projectId: string
  readonly projectTitle: string
  readonly canonicalWorkspace: string
  readonly identityDigest: string
  readonly sourceTaskId: string
  readonly objective: string
  readonly proposalDigest: string
  readonly phase: 'proposed' | 'accepted'
}
/** Read-only projection of an exact source-bound delegated task, not a grant. */
export interface PersonalDelegationHistoryItem {
  readonly handoffId: string
  readonly projectTitle: string
  readonly objective: string
  readonly recordState: string
  readonly dispatchState: 'claimed' | 'dispatched' | 'failed' | null
  readonly executionState: 'unknown' | 'started' | 'completed' | 'partial' | 'budget_exhausted' | 'failed' | 'stopped'
  readonly updatedAtMs: number
  readonly observedAtMs?: number
  readonly excerpt?: string
  readonly excerptTruncated?: boolean
}
export type PersonalDelegationRequest =
  | { operation: 'prepare'; projectId: string; sourceTaskId: string; objective: string }
  | { operation: 'confirm'; receipt: PersonalDelegationProposal }
  | { operation: 'launch'; receipt: PersonalDelegationProposal; confirmReadOnlyExecution: true }
  | { operation: 'status'; handoffId: string }
  | { operation: 'history'; sourceTaskId: string }
export type PersonalDelegationResult =
  | { kind: 'proposal'; proposal: PersonalDelegationProposal }
  | { kind: 'history'; sourceTaskId: string; rows: readonly PersonalDelegationHistoryItem[]; hasMore: boolean }
  | { kind: 'outcome'; handoffId: string; state: 'dispatched' | 'claimed' | 'failed' | 'unknown' | 'not_launched'; localChatId?: string }

/** Private per-project instruction editor, never a permission grant. */
export type HiveProjectInstructionRequest =
  | { operation: 'get'; projectId: string }
  | { operation: 'save'; projectId: string; text: string; expectedRevision: number; expectedBindingDigest: string }
export interface HiveProjectInstructionResult {
  readonly projectId: string
  readonly text: string
  readonly revision: number
  readonly bindingDigest: string
}

export interface WorkspaceOption {
  readonly name?: string
  /** A verified registration pointer, not a permission grant. */
  readonly delegationProjectId?: string
  readonly path: string
  /** False when the directory is gone or unreadable; the UI says so. */
  readonly available: boolean
  readonly lastUsedMs: number
  /** Permission mode restored when this workspace is selected. */
  readonly permissionMode?: PermissionMode
}

export interface WorkspaceSelection {
  readonly selected: string | null
  readonly options: readonly WorkspaceOption[]
  /** Mode belonging to the selected workspace, or the safe default. */
  readonly permissionMode?: PermissionMode
}

/** One file the shell copied into a workspace so Core tools can read it. */
export interface StagedComposerAttachment {
  readonly name: string
  /** Workspace-relative logical path in the `uploads/` namespace. */
  readonly relativePath: string
  readonly sizeBytes: number
}

/** One attachment the shell refused to stage, with a UI-safe reason. */
export interface RejectedComposerAttachment {
  readonly name: string
  readonly reason: string
}

/** Result of staging composer files under `.evohime/uploads` of a workspace. */
export interface StagedComposerAttachments {
  readonly attachments: readonly StagedComposerAttachment[]
  readonly rejected: readonly RejectedComposerAttachment[]
}

/** Small approved image preview rendered for a persisted attachment path. */
export interface ComposerAttachmentPreview {
  readonly dataUrl: string
}

/** Raw file bytes the renderer read from a picker, paste or drag-and-drop. */
export interface ComposerAttachmentUpload {
  readonly name: string
  readonly data: Uint8Array
}

export interface CommandPayloads {
  'shell.getState': Record<string, never>
  'uiView.ack': UiViewAck
  'uiSnapshot.attest': UiSnapshotAttestation
  'chatLifecycle.ready': ChatLifecycleReadinessAck
  'shell.requestResync': Record<string, never>
  'shell.exportDiagnostics': { hours?: 1 | 24 | 168 | 336 }
  'shell.submitDiagnostics': Record<string, never>
  'trace.export': { content: string; kind?: 'repair' | 'jsonl' }
  'trace.submitIssue': import('./task-issue-report').TaskIssueInput
  'shell.pickHiveProjectFolder': Record<string, never>
  'workspace.list': Record<string, never>
  'workspace.pick': Record<string, never>
  'workspace.projectCreateRootStatus': ProjectCreateRootTarget
  'workspace.projectCreateRootPick': ProjectCreateRootTarget & {expectedRootRevision:number}
  'workspace.projectCreateRootRevoke': ProjectCreateRootTarget & {expectedRootRevision:number}
  'workspace.projectDraft': { path?: string }
  'workspace.addProjectReference': { token: string }
  'workspace.removeProjectReference': { token: string; rootId: string }
  'workspace.saveProject': { token: string; name: string; instructions: string; revision: string }
  'workspace.personalDelegation': PersonalDelegationRequest
  'workspace.select': { path: string | null }
  'workspace.forget': { path: string }
  'workspace.openFolder': { path: string }
  'workspace.stageAttachments': { workspacePath: string; files: readonly ComposerAttachmentUpload[] }
  'chat.previewSourceReference': { chatId: string; reference: string }
  'workspace.readAttachmentPreview': { workspacePath: string; relativePath: string }
  'chat.resumeQueuedTurn': { chatId: string; taskId: string }
  'core.startTask': { taskId: string; prompt: string; workspacePath: string; conversationId?: string; clientMessageId?: string; hiveProjectId?: string; preferredRouteHint?: 'local' | 'cloud' | 'codex_cli' | 'hive' | 'antigravity_native' | null; executionKind?: 'dialogue' | 'coding'; goalId?: string; provider?: ProviderKind; profileId?: ProviderProfileId; model?: string; permissionMode?: PermissionMode; isolationMode?: ChatIsolationMode; reasoningEffort?: ChatThinkingLevel }
  'core.getConversationEvents': { conversationId: string; beforeSequence?: number; afterSequence?: number; limit?: number; kindsFilter?: readonly string[] }
  'core.subscribeConversationEvents': { conversationId: string; afterSequence: number; limit?: number; kindsFilter?: readonly string[] }
  'core.getConversationWorkbench': { conversationId: string; workspaceId: string; runId?: string; backendSnapshotHash?: string; capabilitySnapshotHash?: string; afterSequence?: number; limit?: number }
  'core.getTaskCheckpoint': { taskId: string; workspacePath: string; maxReplayEvents?: number }
  'core.resolveTaskCheckpoint': {
    taskId: string
    workspacePath: string
    checkpointId: string
    expectedSourceEventSeq: number
    action: 'acknowledge_recovery' | 'request_resume'
    idempotencyKey: string
  }
  'core.workspaceStateCheckpoint': { operation: 'list' | 'create' | 'compare' | 'restore' | 'restore_task' | 'restore_both'; projectId: string; taskId?: string; checkpointId?: string; expectedVersion?: number; idempotencyKey: string }
  'core.incrementalChangeProtocol': { operation: 'create' | 'apply' | 'cancel' | 'unknown'; runId: string; payload?: string; expectedVersion?: number; observedFingerprint?: string; idempotencyKey: string }
  'core.revisionSafeWorkspaceFiles': { operation: 'read'; projectId: string; logicalPath: string; content?: string; expectedHash?: string; idempotencyKey: string }
  'core.taskWorktreeIsolation': { operation: 'create' | 'ready' | 'integrating' | 'cleanup_pending'; projectId: string; taskId: string; worktreeId: string; branch: string; baseCommit: string; expectedVersion?: number; idempotencyKey: string }
  'core.teamResourceBudget': { operation: 'validate_policy' | 'save_policy' | 'preflight' | 'save_state' | 'record_usage'; ownerScope: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.composableTerminationConditions': { operation: 'validate_policy' | 'save_policy' | 'evaluate' | 'save_state'; ownerScope: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.workspaceBootstrapManifest': { operation: 'validate' | 'discover' | 'save' | 'approve' | 'run'; projectId: string; workspaceId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.teamCoordinationPolicies': { operation: 'validate_policy' | 'save_policy' | 'select' | 'save_state' | 'select_strategy'; teamId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.memoryViewsAndAdaptiveRecall': { operation: 'save_view' | 'inspect' | 'recall'; viewId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.modelEditProtocolRegistry': { operation: 'register' | 'inspect' | 'preflight' | 'apply' | 'repair_feedback'; protocolId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.remoteConversationChannels': { operation: 'save' | 'inspect' | 'pair' | 'admit' | 'revoke' | 'local_bridge.owner_list' | 'local_bridge.approve' | 'local_bridge.owner_update_scope' | 'local_bridge.revoke' | 'local_bridge.owner_proposals' | 'local_bridge.owner_review_proposal' | 'local_bridge.owner_dismiss_proposal'; connectionId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.promptCachePlanner': { operation: 'plan' | 'inspect' | 'metric'; planId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.declarativeRuntimeComponents': { operation: 'save' | 'inspect' | 'rehydrate' | 'transition'; componentId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.guidedCalibrationSessions': { operation: 'create' | 'inspect' | 'replay' | 'iteration' | 'consolidate' | 'close'; sessionId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.extensionConformanceKit': { operation: 'run' | 'register' | 'inspect'; subjectId: string; payload: string; expectedVersion?: number; idempotencyKey: string }
  'core.typedAgentHandoffContract': { operation: 'propose' | 'transition' | 'get' | 'prepare_project' | 'confirm_project' | 'launch_project'; handoffId: string; packetJson: string; actor: string; reason: string; expectedVersion?: number; idempotencyKey: string }
  'core.schemaDrivenAgentConfiguration': { operation: 'get_schema' | 'get_snapshot' | 'apply'; scope: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.experienceReplayLibrary': { operation: 'write' | 'list' | 'context'; scope: string; scopeId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.runtimeInterventionPipeline': { operation: 'evaluate'; runId: string; payload: string; idempotencyKey: string }
  'core.codeDiagnosticsFeedbackLoop': { operation: 'register_provider' | 'snapshot' | 'delta' | 'gate'; workspaceRootId: string; payload: string; baselineSnapshotId?: string; expectedRevision?: number; idempotencyKey: string }
  'core.codeReviewLane': { operation: 'save' | 'get' | 'reconcile' | 'interrupt'; reviewId: string; targetId?: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.multiReviewerEnsemble': { operation: 'save_profile' | 'start' | 'status' | 'reconcile' | 'adjudicate' | 'complete' | 'cancel'; ensembleId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.languageIntelligence': { operation: 'register_descriptor' | 'get' | 'start' | 'stop' | 'restart' | 'session' | 'query' | 'proposal'; requestId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.staticAnalysisPacks': { operation: 'register' | 'inspect' | 'evaluate'; packId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.contextLoadouts': { operation: 'save' | 'get' | 'resolve'; profileId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.skillSourceLifecycle': { operation: 'save' | 'get' | 'check_update'; installationId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.kernelCapabilityFacade': { operation: 'save_snapshot' | 'get' | 'call'; recordId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.authorizedSecurityAssessment': { operation: 'authorize' | 'start' | 'get' | 'record_finding' | 'cancel'; assessmentId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.runtimeServiceGraph': { operation: 'save' | 'get' | 'pin' | 'activate' | 'supersede'; graphId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.agentProgramOptimizer': { operation: 'save' | 'get' | 'optimize' | 'pin' | 'activate' | 'supersede'; programId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.projectKnowledgeNotebook': { operation: 'save' | 'get' | 'pin' | 'activate' | 'supersede'; notebookId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.gitRemotePublicationProtocol': { operation: 'save' | 'get' | 'publish'; protocolId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.voiceInputDictation': { operation: 'save' | 'get'; profileId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.offlineExperienceConsolidation': { operation: 'save' | 'get' | 'consolidate'; cycleId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.workflowOptimizationLab': { operation: 'evaluate' | 'save_run' | 'get_run' | 'validate_candidate' | 'promote'; runId: string; payload: string; expectedRevision?: number; idempotencyKey: string }
  'core.coreTopicSubscriptionEventBus': { operation: 'publish' | 'subscribe' | 'ack' | 'nack'; capability: string; payload: string; idempotencyKey: string }
  'core.dependencyAwareTaskGraph': { operation: 'create' | 'get' | 'validate' | 'apply_patch'; graphId: string; payload: string; expectedRevision?: number; grants?: readonly string[] }
  'core.declarativeAgentComponentRegistry': { operation: 'create' | 'get' | 'validate' | 'replace' | 'diff'; registryId: string; payload: string; expectedRevision?: number }
  'core.typedContextReferences': { operation: 'resolve' | 'budget' | 'kinds'; refId: string; payload: string }
  'core.safeUiExtensionFramework': { operation: 'install' | 'get' | 'validate' | 'enable' | 'disable' | 'update'; extensionId: string; payload: string; expectedRevision?: number }
  'core.capabilityWorkbench': { operation: 'create' | 'get' | 'start' | 'ready' | 'stop' | 'stopped' | 'reset' | 'degraded' | 'recover' | 'heartbeat' | 'list_tools' | 'call_tool' | 'cancel' | 'resource' | 'snapshot' | 'restore'; instanceId: string; ownerId: string; payload: string; expectedRevision?: number; grants?: readonly string[] }
  'core.teamCoordinator': { operation: 'create' | 'get' | 'list' | 'propose' | 'assign' | 'consult' | 'review' | 'decompose' | 'reassign' | 'cancel'; workItemId: string; payload: string; expectedRevision?: number; idempotencyKey?: string }
  'core.projectInstructionStack': { operation: 'discover' | 'compile' | 'get' | 'toggle'; workspaceRoot: string; payload?: string; relevantPaths?: readonly string[]; expectedRevision?: number; idempotencyKey?: string }
  'core.workspaceSets': { operation: 'create' | 'get' | 'update' | 'bind' | 'search'; setId: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.knowledgeSourceRegistry': { operation: 'register' | 'get' | 'bind' | 'index' | 'retrieve' | 'collection_register' | 'collection_get' | 'collection_view' | 'research_revision' | 'research_evidence_item' | 'research_session' | 'research_session_run' | 'research_artifact' | 'research_artifact_get' | 'research_delta' | 'research_artifact_promote' | 'research_session_transition'; sourceId: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.durableRemoteTaskBridge': { operation: 'submit' | 'status' | 'cancel' | 'poll' | 'result'; remoteTaskId: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.messageInterventionPolicies': { operation: 'evaluate'; payload: string; expectedVersion?: number; idempotencyKey?: string }
  'core.batchInvocationRuntime': { operation: 'create' | 'get' | 'start' | 'resume' | 'result'; batchId: string; payload: string; expectedVersion?: number; idempotencyKey?: string }
  'core.policyAwareToolResultCache': { operation: 'inspect' | 'put' | 'get' | 'invalidate'; cacheKey: string; payload: string; expectedVersion?: number; idempotencyKey?: string }
  'core.codeAnchoredIntentMarkers': { operation: 'scan' | 'propose'; filePath: string; revision: string; payload: string; idempotencyKey?: string }
  'core.modelPurposeRouting': { operation: 'get' | 'put'; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.localModelRuntimeManager': { operation: 'inspect' | 'hardware' | 'fit' | 'download_artifact' | 'save_policy' | 'get_policy' | 'start' | 'stop' | 'probe' | 'verify_artifact' | 'promote_artifact' | 'transition' | 'profile' | 'register_model' | 'register_runtime' | 'register_artifact' | 'register_session' | 'recover' | 'calibration_inspect' | 'calibration_admit' | 'ollama_pull' | 'adapter_status' | 'install_adapter' | 'adaptation_create' | 'adaptation_start' | 'adaptation_poll' | 'adaptation_calibrate' | 'adaptation_benchmark' | 'adaptation_promote' | 'adaptation_get' | 'adaptation_list' | 'adaptation_cancel' | 'adaptation_reject'; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.architectureSnapshot': { operation: 'current' | 'refresh' | 'rebuild' | 'inspect' | 'get' | 'evidence' | 'open_evidence' | 'upstream' | 'downstream' | 'route' | 'compare' | 'review'; snapshotId?: string; workspaceRoot: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.persistentAgentOrganizationRegistry': { operation: 'list' | 'get' | 'history' | 'create' | 'revise' | 'activate' | 'pause' | 'suspend' | 'resume' | 'retire' | 'reporting_set' | 'goal_bind' | 'goal_unbind' | 'assignment_create' | 'assignment_cancel' | 'resolve' | 'availability' | 'activity' | 'recover'; agentId?: string; ownerScope: string; payload?: string; expectedRevision?: number; idempotencyKey?: string }
  'core.executionEnvironmentProfile': { operation: 'list' | 'get' | 'create' | 'revise' | 'preflight' | 'activate' | 'rollback' | 'current' | 'history'; profileId?: string; ownerScope: string; payload?: string; expectedRevision?: number; idempotencyKey?: string }
  'core.contextNamespace': { operation: 'register_node' | 'register_projection' | 'save_view' | 'record_trace' | 'list_children' | 'get_abstract' | 'get_overview' | 'resolve_detail' | 'search_within' | 'find_descendants' | 'explain_selection' | 'retrieve'; namespaceId: string; payload?: string; expectedRevision?: number; idempotencyKey?: string }
  'core.backgroundExecution': { operation: 'create_run' | 'get_run' | 'list_runs' | 'cancel_run' | 'resume_run' | 'wait' | 'create_schedule' | 'revise_schedule' | 'set_schedule_enabled' | 'list_schedules' | 'list_queues' | 'upsert_queue' | 'list_attempts' | 'wake_due' | 'dispatch_once'; runId?: string; ownerScope: string; payload?: string; expectedRevision?: number; idempotencyKey?: string }
  'core.agentGitChangeSets': { operation: 'observe' | 'candidate' | 'get_candidate' | 'reconcile' | 'commit' | 'undo' | 'keep'; changeSetId: string; workspaceRoot: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.architectEditorPipeline': { operation: 'create' | 'get' | 'accept_intent'; pipelineId: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.eventVisualizerRegistry': { operation: 'list' | 'register' | 'resolve'; visualizerId?: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.outputGuardrailPipeline': { operation: 'evaluate'; pipelineId: string; payload: string; expectedVersion?: number; idempotencyKey?: string }
  'core.customizationInventory': { operation: 'list' | 'register' | 'remove'; itemId?: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.standingApprovalProfiles': { operation: 'list' | 'create' | 'update' | 'revoke' | 'match'; profileId?: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.approvalPolicyProfiles': { operation: 'list' | 'create' | 'update' | 'revoke' | 'decide'; profileId?: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.checkpointForking': { operation: 'fork'; forkRunId: string; payload: string; idempotencyKey?: string }
  'core.privacyTelemetryGovernance': { operation: 'consent' | 'enqueue' | 'list' | 'clear'; category?: string; payload?: string; idempotencyKey?: string }
  'core.conversationBridgeAdapters': { operation: 'create' | 'revoke' | 'bind' | 'inbound' | 'remote_command' | 'project' | 'list' | 'clear'; bridgeId: string; payload?: string; expectedRevision?: number; idempotencyKey?: string; correlationId?: string }
  'core.reasoningOperatorLibrary': { operation: 'list' | 'register' | 'execute'; operatorId?: string; payload?: string; expectedVersion?: number; idempotencyKey?: string }
  'core.createAnalysisKernel': { taskId: string; workspaceId: string; runtimeVersion: string; packageManifestHash: string; policyHash: string; limitsJson?: string }
  'core.getAnalysisKernel': { kernelId: string; maxObjects?: number }
  'core.listAnalysisKernels': { taskId: string; maxItems?: number }
  'core.executeAnalysisKernel': { kernelId: string; requestId: string; operation: string; args: string; requestedCapability?: string; contextRefs?: readonly string[]; correlationId: string; idempotencyKey: string }
  'core.resetAnalysisKernel': { kernelId: string; expectedRevision: number; idempotencyKey: string }
  'core.listRefinementCandidates': { ownerScope: string; limit?: number }
  'core.getRefinementCandidate': { candidateId: string; revision: number }
  'core.refinementAction': { candidateId: string; revision: number; expectedVersion: number; action: 'approve' | 'reject' | 'activate' | 'rollback'; approvalToken?: string; idempotencyKey: string }
  'core.listSkills': { workspacePath: string; limit?: number }
  'core.loadSkill': { workspacePath: string; skillId: string; maxBytes?: number }
  'core.loadSkillReference': { workspacePath: string; skillId: string; reference: string; maxBytes?: number }
  'core.createGoal': {
    goalId: string
    workspacePath: string
    chatId: string
    objective: string
    successCriteria: readonly { id: string; kind: 'manual' | 'gate' | 'workflow_evidence' | 'artifact'; statement: string }[]
    tokenBudget?: number
    costBudgetMicros?: number
    continuationBudget?: number
    idempotencyKey: string
  }
  'core.getGoal': { goalId: string }
  'core.listGoals': { workspacePath: string; chatId: string; limit?: number }
  'core.pauseGoal': { goalId: string; expectedVersion: number; idempotencyKey: string }
  'core.resumeGoal': { goalId: string; expectedVersion: number; idempotencyKey: string }
  'core.cancelGoal': { goalId: string; expectedVersion: number; idempotencyKey: string }
  'core.updateGoal': {
    goalId: string
    expectedVersion: number
    objective?: string
    successCriteria?: readonly { id: string; kind: 'manual' | 'gate' | 'workflow_evidence' | 'artifact'; statement: string }[]
    idempotencyKey: string
  }
  'core.verifyGoalCriterion': {
    goalId: string
    expectedVersion: number
    criterionId: string
    idempotencyKey: string
  }
  'core.linkGoalReference': {
    goalId: string
    expectedVersion: number
    kind: 'workflow' | 'child' | 'checkpoint'
    referenceId: string
    idempotencyKey: string
  }
  'core.saveContinuationPolicy': { policyJson: string; ownerScope: string; actor: string; idempotencyKey: string }
  'core.startContinuationRun': { runId: string; policyId: string; policyRevision: number; ownerScope: string; taskId: string; goalId?: string; goalVersion?: number; idempotencyKey: string }
  'core.getContinuationRun': { runId: string }
  'core.stopContinuation': { runId: string; expectedState?: 'running'; idempotencyKey: string }
  'core.pauseContinuation': { runId: string; expectedState?: 'running'; idempotencyKey: string }
  'core.resumeContinuation': { runId: string; expectedState?: 'paused'; idempotencyKey: string }
  'core.listRetainedChildren': { limit?: number }
  'core.getRetainedChild': { childId: string }
  'core.retainChild': {
    childId: string; familyRootId?: string; role: string; stableName?: string; revision?: number
    grantSnapshotHash: string; contextScopeHash: string; workspaceStateRef?: string; lastReportRef?: string
    retainedUntilMs?: number; createdAtMs?: number; lastActiveAtMs?: number; expectedRegistryVersion?: number
  }
  'core.sendChildFollowUp': {
    childId: string; idempotencyKey: string; expectedChildRevision: number; instruction: string
    contextRefs?: readonly string[]; requestedGrants?: readonly string[]; budgetJson?: string
    mode?: 'follow_up' | 'steer' | 'auto'; correlationId: string
  }
  'core.deleteRetainedChild': { childId: string; expectedRegistryVersion?: number }
  'core.getHiveState': Record<string, never>
  'core.getHiveObservationStatus': Record<string, never>
  'core.setHiveSetting': { key: string; value: string; provider?: string }
  'core.hiveProjectInstruction': HiveProjectInstructionRequest
  'core.hiveProjectSpecialists': SpecialistRequest
  'core.antigravityProbe': Record<string, never>
  'core.hiveProjectLifecycle': {
    operation: 'register' | 'update' | 'remove' | 'start' | 'pause' | 'resume'
    projectId?: string
    path?: string
    name?: string
    permissionsJson?: string
  }
  'core.hiveProjectDetail': {
    projectId: string
    includeAgents?: boolean
    includeChat?: boolean
    chatLimit?: number
  }
  'core.stopTask': { taskId: string }
  'core.resolveApproval': { approvalId: string; granted: boolean; idempotencyKey?: string; rejectionReason?: string; cancel?: boolean }
  'core.resolveRoutingDecision': { traceId: string; approve: boolean }
  'core.listWorkspace': { workspacePath: string; relativePath: string; maxEntries?: number }
  'core.readWorkspaceFile': { workspacePath: string; relativePath: string; maxBytes?: number }
  'core.getContextLedger': { taskId: string; limit?: number }
  'core.listTaskScratchpad': {
    taskId: string
    category?: string
    status?: string
    limit?: number
  }
  'core.clearTaskScratchpad': { taskId: string }
  'core.summarizeContextNow': { taskId: string }
  'core.pinContextItem': { taskId: string; itemId: string; pinned: boolean }
  'core.readContextArtifact': { taskId: string; locator: string }
  'core.indexWorkspace': { workspacePath: string; enableEmbeddings?: boolean }
  'core.rebuildIndex': { workspacePath: string; enableEmbeddings?: boolean }
  'core.searchWorkspaceKnowledge': {
    workspacePath: string
    query: string
    pathFilter?: string
    languageFilter?: string
    hybrid?: boolean
  }
  'core.getIndexStatus': { workspacePath: string }
  'core.cancelWorkspaceIndex': { workspacePath: string }
  /** Stage 01.4: bounded, filtered receipt chain listing. */
  'core.listReceipts': {
    taskId?: string
    runId?: string
    actionId?: string
    fromRfc3339?: string
    toRfc3339?: string
    limit?: number
  }
  /** Stage 01.4: synchronous verify-chain over the filtered closure. */
  'core.verifyReceipts': {
    taskId?: string
    runId?: string
    actionId?: string
    fromRfc3339?: string
    toRfc3339?: string
    limit?: number
    trustKeyId?: string
  }
  /** Stage 01.4: atomic JSONL export bundle to a shell-selected directory. */
  'core.exportReceipts': {
    destinationPath: string
    taskId?: string
    runId?: string
    actionId?: string
    fromRfc3339?: string
    toRfc3339?: string
    limit?: number
  }
  'core.gitStatus': { workspacePath: string; maxBytes?: number }
  'core.gitDiff': { workspacePath: string; relativePath?: string; maxBytes?: number }
  'core.setPermissionMode': { mode: PermissionMode }
  'core.runDoctor': { projectId?: string; detailLevel?: 0 | 1 }
  'core.createDiagnosticsSnapshot': { projectId?: string; conversationId?: string; runId?: string; maxEventCount?: number; maxLogBytes?: number }
  'agenticBrowserSession.status': { requestId: string; ownerScope: string; idempotencyKey: string }
  'agenticBrowserSession.create': { requestId: string; ownerScope: string; idempotencyKey: string; conversationId?: string; runId?: string; policyHash?: string }
  'agenticBrowserSession.navigate': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; url: string; expectedRevision: number }
  'agenticBrowserSession.snapshot': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'agenticBrowserSession.click': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; pageRef: string; elementRef: string; expectedRevision: number }
  'agenticBrowserSession.fill': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; pageRef: string; elementRef: string; text: string; expectedRevision: number }
  'agenticBrowserSession.select': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; pageRef: string; elementRef: string; value: string; expectedRevision: number }
  'agenticBrowserSession.press': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; pageRef: string; elementRef: string; key: string; expectedRevision: number }
  'agenticBrowserSession.scroll': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; pageRef: string; delta: number; expectedRevision: number }
  'agenticBrowserSession.wait': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number; timeoutMs?: number }
  'agenticBrowserSession.back': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'agenticBrowserSession.forward': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'agenticBrowserSession.reload': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'agenticBrowserSession.download': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; pageRef: string; elementRef: string; expectedRevision: number }
  'agenticBrowserSession.upload': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; pageRef: string; elementRef: string; artifactRef: string; expectedRevision: number }
  'agenticBrowserSession.takeControl': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'agenticBrowserSession.returnControl': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'agenticBrowserSession.adopt': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'agenticBrowserSession.close': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedRevision: number }
  'core.exportDoctorLogs': { destinationPath: string }
  'core.createDatabaseBackup': { destinationPath: string }
  'core.prepareDatabaseRestore': { backupPath: string }
  'core.restoreDatabase': { backupPath: string; approvalId: string }
  'core.cancelDatabaseOperation': { operationId: string }
  'core.getModelConfig': Record<string, never>
  'core.listModelCatalog': { mode: ModelTier | 'hive_catalog' | 'hive_fallback_catalog' | 'literouter_account' | 'literouter_account_cached' | 'literouter_account_refresh'; profile?: string; provider?: ProviderKind; profileId?: ProviderProfileId }
  'core.selectModel': { model: string }
  'core.getReceiptKeyStatus': Record<string, never>
  'core.trustReceiptGenesis': { genesisKeyId: string; approvalId?: string; source?: string }
  'core.rotateReceiptKey': { reason: 'manual' | 'compromise'; approvalId?: string }
  'core.createNewReceiptGenesis': { approvalId?: string; source?: string }
  /** Pending-confirmation queue and per-state counters; metadata only. */
  'core.listMemoryPending': { scopeKind: string; projectId: string; secondaryId?: string; limit?: number; workspacePath?: string }
  'core.getMemoryConflicts': { scopeKind: string; projectId: string; secondaryId?: string; limit?: number; workspacePath?: string }
  /** The only path that can return a statement, and only when not sensitive. */
  'core.getMemory': { id: string }
  'core.confirmMemory': { ids: readonly string[]; approvalId: string; idempotencyKey: string }
  'core.rejectMemory': { ids: readonly string[]; approvalId: string; idempotencyKey: string }
  'core.supersedeMemory': {
    oldId: string
    newId: string
    reason: 'user_choice' | 'revalidated' | 'expired' | 'corrected'
    approvalId: string
    idempotencyKey: string
  }
  /**
   * Edits a pending candidate ("изменить") or keeps it only for the current
   * session ("только на эту сессию"). Neither confirms the record.
   */
  'core.reviseMemoryCandidate': {
    id: string
    statement: string
    sessionOnly: boolean
    sessionId?: string
    approvalId: string
    idempotencyKey: string
  }
  'identity.get': Record<string, never>
  'repository.get': { workspacePath: string }
  'chat.list': { workspacePath: string | null; includeArchived?: boolean }
  'chat.listAll': { includeArchived?: boolean }
  'chat.create': { workspacePath: string | null }
  'chat.open': { chatId: string }
  'chat.appendPrompt': { chatId: string; taskId: string; clientMessageId?: string; prompt: string }
  'chat.rename': { chatId: string; title: string }
  'chat.archive': { chatId: string; archived?: boolean }
  'chat.remove': { chatId: string }
  'chat.getWorkbenchPresentation': { chatId: string }
  'chat.saveWorkbenchPresentation': { chatId: string; presentation: WorkbenchPresentation }
  'chat.saveSessionSettings': { chatId: string; session: ChatSessionSettings }
  /** `directory` — папка, открытая в диалоге; пустая строка = выбор системы. */
  'review.pickPlan': { directory?: string }
  /** `sourcePaths` — пути проверяемых файлов: по ним ядро читает соседние планы, на которые они ссылаются. */
  'review.start': { reviewId: string; fileName: string; fileNames: readonly string[]; sourceMarkdown: string; reviewerModels: readonly string[]; synthesisModel: string; sourcePaths: readonly string[] }
  'review.stop': { reviewId: string }
  'review.list': { limit?: number }
  'review.get': { reviewId: string }
  'review.export': { reviewId: string; destinationPath: string; includeReviewers?: boolean }
  'review.clearHistory': Record<string, never>
  /** `sourcePath` — путь исходного файла: по нему ядро находит соседние планы. Пустой означает «путь неизвестен». */
  'review.revise': { revisionId: string; reviewId: string; fileName: string; sourceMarkdown: string; model: string; sourcePath: string }
  'review.stopRevision': { revisionId: string }
  /** Пустой `destinationPath` означает «спроси путь диалогом сохранения». */
  'review.saveRevision': { revisionId: string; destinationPath: string; fileName?: string }
  'provider.get': Record<string, never>
  'provider.save': {
    provider: ProviderKind
    apiKey: string
    model: string
    baseUrl: string
    tier: ModelTier
    profileId?: ProviderProfileId
    accountId?: string
    freeAccessProbePolicy?: FreeAccessProbePolicy
    acknowledgeProbePossibleCost?: boolean
    freeAccessRoutingMode?: FreeAccessRoutingMode
    allowPaidFallback?: boolean
    requestPacing?: RequestPacingSettings
    modelRateLimits?: ProviderModelRateLimits
    removedModelLimitCards?: readonly string[]
  }
  'provider.select': { provider: ProviderKind; profileId?: ProviderProfileId }
  'provider.clearKey': { provider?: ProviderKind; profileId?: ProviderProfileId }
  'provider.saveLiteRouterKey': { keyId?: string; name: string; apiKey: string }
  'provider.selectLiteRouterKey': { keyId: string }
  'provider.removeLiteRouterKey': { keyId: string }
  'provider.credentials.save': ProviderCredentialMutation & { keyId?: string; name: string; apiKey: string }
  'provider.credentials.select': ProviderCredentialMutation & { keyId: string }
  'provider.credentials.remove': ProviderCredentialMutation & { keyId: string }
  'provider.verifyFreeAccess': { modelId: string; confirmPossibleCost: true }
  'provider.verifyCatalogFreeAccess': { modelId: string; confirmCatalogCheck: true }
  'codex.getStatus': Record<string, never>
  'codex.refresh': Record<string, never>
  'codex.install': Record<string, never>
  'codex.login': Record<string, never>
  'codex.selectModel': { model: string }
  'repair.getStatus': Record<string, never>
  'repair.archive': Record<string, never>
  'repair.start': { workspacePath: string; provider: ChatProviderMode; model: string }
  'repair.cancel': Record<string, never>
  'repair.commit': Record<string, never>
  'repair.push': Record<string, never>
  'repair.refreshCI': Record<string, never>
  'core.createProject': { projectId: string; title: string; workspacePath: string; sourceRef?: string }
  'core.prepareBuild': { projectId: string; proposalJson: string }
  'core.applyApprovedBuild': { projectId: string; runId: string; taskId: string; approvedBuildJson: string }
  'core.terminalExecute': { taskId: string; workspacePath: string; program: string; args: readonly string[]; cwd?: string; timeoutMs?: number; approvalId?: string }
  'update.getStatus': Record<string, never>
  'update.check': Record<string, never>
  'update.prepare': Record<string, never>
  'update.prepareComponents': { selected: readonly string[] }
  'update.restart': Record<string, never>
  'update.skip': Record<string, never>
  'listener.getRuntimeStatus': Record<string, never>
  'listener.checkRuntime': Record<string, never>
  'listener.downloadRuntime': Record<string, never>
  'ollama.getRuntimeStatus': Record<string, never>
  'ollama.checkRuntime': Record<string, never>
  'ollama.installRuntime': Record<string, never>
  /**
   * `enabled=false` — выключено; `enabled=true, paused=true` — пауза;
   * `enabled=true, paused=false` — запуск или продолжение. Пустой `deviceId`
   * означает «не менять устройство».
   */
  'ambient.setListening': { enabled: boolean; paused: boolean; deviceId?: string }
  'observation.command': { operation: 'start' | 'pause' | 'resume' | 'stop' | 'status' |
    'activity.list' | 'activity.start' | 'activity.pause' | 'activity.resume' | 'activity.stop' |
    'activity.status' | 'activity.delete'; settingsJson: string }
  'shell.pickFolder': Record<string, never>
  'ambient.getStatus': Record<string, never>
  'ambient.listEpisodes': { sinceMs?: number; limit?: number; cursor?: string }
  'ambient.getEpisode': { episodeId: string }
  /** `confirmed` обязателен: ядро отвергает неподтверждённое удаление. */
  'ambient.deleteTranscripts': { episodeIds?: readonly string[]; all?: boolean; confirmed: boolean }
  'ambient.forgetWindow': { windowMs: number; confirmed: boolean }
  'ambient.getPolicy': Record<string, never>
  'ambient.savePolicy': {
    /**
     * Окна тишины в форме команды: поля именуются как в остальном
     * renderer-API, а не как в снимке политики от ядра.
     */
    quietHours: readonly { startMinute: number; endMinute: number }[]
    blocklistPatterns: readonly string[]
    windowTitleBlocklist: readonly string[]
    retentionDays: number
    /**
     * Голосовые поля необязательны: вызов без них сохраняет то, что уже стоит
     * в политике. Явный `false` — это выключение, а отсутствие — «не трогать».
     */
    voiceCommands?: boolean
    voiceCommandsAutorun?: boolean
  }
  /**
   * Решение по карточке. `idempotencyKey` обязателен: принятие создаёт задачу,
   * и без ключа двойной клик породил бы две. `mute` — третий исход помимо
   * «принять» и «отклонить»: больше не предлагать такое.
   */
  'ambient.resolveProposal': {
    proposalId: string
    accepted: boolean
    idempotencyKey: string
    mute?: boolean
  }
  'ambient.listProposals': { limit?: number }
  'ambient.listVoiceCommands': { limit?: number }
  /** Решение по услышанной команде: открыть или отказаться. */
  'ambient.resolveVoiceCommand': { commandId: string; accepted: boolean }
  'ambient.hotkeyStatus': Record<string, never>
  'workflow.listTemplates': Record<string, never>
  'workflow.getDefinition': { templateId: string }
  'workflow.start': {
    templateId: string
    workspacePath: string
    inputs: Record<string, string>
    idempotencyKey: string
    taskId?: string
  }
  'workflow.getRun': { runId: string }
  'workflow.cancel': { runId: string }
  'workflow.listEvents': { runId: string; afterSequence?: number; limit?: number }
  'capabilityRecipe.list': Record<string, never>
  'capabilityRecipe.preflight': {
    recipeId: string
    recipeVersion: number
    recipeHash: string
    workspacePath: string
    inputs: Record<string, string>
  }
  'capabilityRecipe.start': {
    recipeId: string
    recipeVersion: number
    recipeHash: string
    workspacePath: string
    inputs: Record<string, string>
    idempotencyKey: string
    preflightHash: string
  }
  'capabilityRecipe.getRun': { runId: string }
  'capabilityRecipe.forkRun': { runId: string; idempotencyKey: string }
  'imageGeneration.capability': Record<string, never>
  'imageGeneration.catalog': Record<string, never>
  'imageGeneration.settings.get': Record<string, never>
  'imageGeneration.settings.save': { routeId: string; modelId: string }
  'imageGeneration.read': { taskId: string; jobId: string; artifactIndex: number; offset: number }
  'imageGeneration.start': {
    operation: 'generate' | 'edit' | 'mask_edit'
    prompt: string
    width: number
    height: number
    count: number
    mimeType: 'image/png' | 'image/jpeg'
    inputImages?: readonly { locator: string; mimeType: string; artifactKind: string }[]
    maskImage?: { locator: string; mimeType: string; artifactKind: string } | null
    idempotencyKey: string
    jobId: string
  }
  'imageGeneration.get': { jobId: string }
  'imageGeneration.cancel': { jobId: string }
  'workflowPackage.preview': {
    graphJson: string
    name: string
    description?: string
    portableArgumentKeys?: readonly string[]
    credentialSlotsJson?: string
    createdAt: string
  }
  'workflowPackage.export': {
    graphJson: string
    name: string
    description?: string
    portableArgumentKeys?: readonly string[]
    credentialSlotsJson?: string
    createdAt: string
    destinationPath: string
  }
  'workflowPackage.commit': { packageJson: string; sourcePath: string; idempotencyKey: string }
  'workflowPackage.rebind': { packageJson: string; slotId: string; localCredentialReference: string }
  'workflowBuilder.command': {
    requestId: string
    ownerScope: string
    draftId: string
    operation: string
    payload?: string
    expectedRevision?: number
    idempotencyKey: string
  }
  'workflowComposer.command': {
    requestId: string
    ownerScope: string
    draftId: string
    operation: string
    payload?: string
    expectedRevision?: number
    idempotencyKey: string
  }
  'integrationProvider.listCatalog': { requestId: string; ownerScope: string }
  'integrationProvider.command': {
    requestId: string
    ownerScope: string
    operation: string
    payload?: string
    expectedVersion?: number
    idempotencyKey: string
  }
  'eventTriggerRuntime.list': { requestId: string; ownerScope: string }
  'eventTriggerRuntime.command': {
    requestId: string
    ownerScope: string
    operation: string
    payload?: string
    expectedVersion?: number
    idempotencyKey: string
  }
  'invocationPreset.list': { requestId: string; ownerScope: string; limit?: number }
  'invocationPreset.command': {
    requestId: string
    ownerScope: string
    operation: string
    payload?: string
    expectedRevision?: number
    idempotencyKey: string
  }
  'benchmarkMatrix.list': { requestId: string; ownerScope: string; limit?: number }
  'benchmarkMatrix.start': {
    requestId: string
    ownerScope: string
    suiteId: string
    mode?: 'deterministic' | 'real'
    attempts?: number
    idempotencyKey: string
  }
  'benchmarkMatrix.cancel': { requestId: string; ownerScope: string; runId: string; idempotencyKey: string }
  'benchmarkMatrix.approveBaseline': { requestId: string; ownerScope: string; runId: string; challengeId: string; modelProfileId: string; agentProfileId: string; reportSha256: string; expectedVersion: number; idempotencyKey: string }
  'benchmarkMatrix.strategyList': { requestId: string; ownerScope: 'prompt_strategy'; payload?: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyGet': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyEvidence': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyCompatibility': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyCompare': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyRegister': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyBind': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyExampleSet': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyOutputContract': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyTransition': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategyPromote': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'benchmarkMatrix.strategySelections': { requestId: string; ownerScope: 'prompt_strategy'; payload: string; expectedVersion?: number; idempotencyKey: string }
  'agentMiddleware.list': { requestId: string; ownerScope: string }
  'agentMiddleware.start': { requestId: string; ownerScope: string; runId: string; idempotencyKey: string }
  'agentMiddleware.cancel': { requestId: string; ownerScope: string; runId: string; idempotencyKey: string }
  'structuredResponse.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'structuredResponse.cancel': { requestId: string; ownerScope: string; idempotencyKey: string }
  'sensitiveDataGuardrails.status': { requestId: string; ownerScope: string; idempotencyKey: string; destination?: string }
  'sensitiveDataGuardrails.evaluate': { requestId: string; ownerScope: string; idempotencyKey: string; input: string; destination?: string }
  'executionPolicyProfiles.status': { requestId: string; ownerScope: string; idempotencyKey: string; profileId?: string }
  'modelResiliencePolicy.status': { requestId: string; ownerScope: string; idempotencyKey: string }
  'executionBackendRegistry.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'executionBackendRegistry.register': { requestId: string; ownerScope: string; idempotencyKey: string; expectedVersion: number; id: string; kind: 'local' | 'remote'; endpoint?: string; authRef?: string; capabilities: string[] }
  'executionBackendRegistry.handshake': { requestId: string; ownerScope: string; idempotencyKey: string; backendId: string; protocolMajor: number; protocolMinor: number; capabilityHash?: string; capabilities: string[] }
  'executionBackendRegistry.remove': { requestId: string; ownerScope: string; idempotencyKey: string; expectedVersion: number; id: string }
  'executionBackendRegistry.setDefault': { requestId: string; ownerScope: string; idempotencyKey: string; expectedVersion: number; id: string }
  'executionBackendRegistry.disable': { requestId: string; ownerScope: string; idempotencyKey: string; expectedVersion: number; id: string }
  'executionBackendRegistry.snapshot': { requestId: string; ownerScope: string; idempotencyKey: string; backendId?: string }
  'toolSimulationRuntime.status': { requestId: string; ownerScope: string; idempotencyKey: string }
  'externalCodingAgentAdapter.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'externalCodingAgentAdapter.status': { requestId: string; ownerScope: string; idempotencyKey: string }
  'externalCodingAgentAdapter.start': { requestId: string; ownerScope: string; idempotencyKey: string; runId: string; conversationId: string; executableRef: string }
  'externalCodingAgentAdapter.cancel': { requestId: string; ownerScope: string; idempotencyKey: string; runId: string }
  'externalCodingAgentAdapter.a2aStatus': { requestId: string; ownerScope: string; idempotencyKey: string }
  'externalCodingAgentAdapter.a2aProfileUpsert': { requestId: string; ownerScope: string; idempotencyKey: string; profile: Record<string, unknown> }
  'externalCodingAgentAdapter.a2aRefreshCard': { requestId: string; ownerScope: string; idempotencyKey: string; profileId: string; cardJson: string; ttlMs: number }
  'externalCodingAgentAdapter.a2aRegisterTask': { requestId: string; ownerScope: string; idempotencyKey: string; profileId: string; delegationId: string; parentGrantRef: string; capability: string; objective: string; requiredPrivacy: string; taskIdempotencyKey: string; artifactBudget: number; capsuleId: string; contextRefs: string[]; parentGrantHash: string; policyHash: string }
  'externalCodingAgentAdapter.a2aTransition': { requestId: string; ownerScope: string; idempotencyKey: string; bindingId: string; state: string; expectedRevision: number }
  'externalCodingAgentAdapter.a2aReconcile': { requestId: string; ownerScope: string; idempotencyKey: string; bindingId: string; remoteTaskId: string; expectedRevision: number }
  'agentClientProtocolBridge.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'agentClientProtocolBridge.status': { requestId: string; ownerScope: string; idempotencyKey: string }
  'agentClientProtocolBridge.handshake': { requestId: string; ownerScope: string; idempotencyKey: string; protocolVersion: number; agentIdentity: string; capabilities: string[] }
  'agentClientProtocolBridge.start': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; presetId: string; presetRevision: number }
  'agentClientProtocolBridge.cancel': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string }
  'agentClientProtocolBridge.frameValidate': { requestId: string; ownerScope: string; idempotencyKey: string; frame: string }
  'agentRoleProfiles.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'agentRoleProfiles.get': { requestId: string; ownerScope: string; idempotencyKey: string; profileId: string }
  'agentRoleProfiles.create': { requestId: string; ownerScope: string; idempotencyKey: string; profile: Record<string, unknown> }
  'agentRoleProfiles.revise': { requestId: string; ownerScope: string; idempotencyKey: string; expectedRevision: number; profile: Record<string, unknown> }
  'agentRoleProfiles.start': { requestId: string; ownerScope: string; idempotencyKey: string; runId: string; profileId: string; revision: number; requestedGrants: string[] }
  'agentRoleProfiles.cancel': { requestId: string; ownerScope: string; idempotencyKey: string; runId: string }
  'teamSopProtocols.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'teamSopProtocols.create': { requestId: string; ownerScope: string; idempotencyKey: string; protocol: Record<string, unknown> }
  'teamSopProtocols.revise': { requestId: string; ownerScope: string; idempotencyKey: string; expectedVersion: number; protocol: Record<string, unknown> }
  'teamSopProtocols.start': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; protocolId: string; protocolVersion: number; workflowRunId?: string }
  'teamSopProtocols.advance': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedVersion: number }
  'teamSopProtocols.reviewSession': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedVersion: number }
  'teamSopProtocols.reviseSession': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string; expectedVersion: number }
  'teamSopProtocols.cancel': { requestId: string; ownerScope: string; idempotencyKey: string; sessionId: string }
  'hardwareFitEvidence.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'hardwareFitEvidence.get': { requestId: string; ownerScope: string; idempotencyKey: string; observationId: string }
  'hardwareFitEvidence.import': { requestId: string; ownerScope: string; idempotencyKey: string; observationId?: string; observation: Record<string, unknown> }
  'artifactHandoffRegistry.list': { requestId: string; projectId: string; correlationId: string; idempotencyKey: string }
  'artifactHandoffRegistry.get': { requestId: string; projectId: string; correlationId: string; idempotencyKey: string; artifactId: string; revision: number }
  'artifactHandoffRegistry.publish': { requestId: string; projectId: string; correlationId: string; idempotencyKey: string; artifact: Record<string, unknown> }
  'artifactHandoffRegistry.handoff': { requestId: string; projectId: string; correlationId: string; idempotencyKey: string; artifactId: string; revision: number; handoffId: string; producerIdentity: string; consumerIdentity: string }
  'artifactHandoffRegistry.accept': { requestId: string; projectId: string; correlationId: string; idempotencyKey: string; artifactId: string; revision: number }
  'artifactHandoffRegistry.revise': { requestId: string; projectId: string; correlationId: string; idempotencyKey: string; artifactId: string; revision: number }
  'artifactHandoffRegistry.markStale': { requestId: string; projectId: string; correlationId: string; idempotencyKey: string; artifactId: string; revision: number }
  'causalCollaborationBus.list': { requestId: string; ownerScope: string; idempotencyKey: string; correlationId: string }
  'causalCollaborationBus.publish': { requestId: string; ownerScope: string; idempotencyKey: string; correlationId: string; message: Record<string, unknown> }
  'causalCollaborationBus.subscribe': { requestId: string; ownerScope: string; sessionId: string; afterSequence?: number; limit?: number }
  'humanWorkItems.list': { requestId: string; ownerScope: string; idempotencyKey: string }
  'humanWorkItems.get': { requestId: string; ownerScope: string; idempotencyKey: string; itemId: string }
  'humanWorkItems.create': { requestId: string; ownerScope: string; idempotencyKey: string; item: Record<string, unknown> }
  'humanWorkItems.start': { requestId: string; ownerScope: string; idempotencyKey: string; itemId: string; expectedRevision: number }
  'humanWorkItems.submit': { requestId: string; ownerScope: string; idempotencyKey: string; itemId: string; expectedRevision: number; response: string }
  'humanWorkItems.accept': { requestId: string; ownerScope: string; idempotencyKey: string; itemId: string; expectedRevision: number }
  'humanWorkItems.revise': { requestId: string; ownerScope: string; idempotencyKey: string; itemId: string; expectedRevision: number }
  'humanWorkItems.cancel': { requestId: string; ownerScope: string; idempotencyKey: string; itemId: string; expectedRevision: number }
  'automation.listSchedules': { ownerScope: string; limit?: number }
  'automation.saveSchedule': {
    scheduleId: string
    definitionId: string
    revision: number
    ownerScope: string
    hour: number
    minute: number
    timezoneMinutes: number
    missedGraceMs: number
    enabled: boolean
    chatMode?: AutomationChatMode
    presetId?: string
    presetRevision?: number
    presetContentHash?: string
    workspacePath?: string
  }
  'automation.trigger': {
    definitionId: string
    revision: number
    ownerScope: string
    triggerKey: string
    inputJson: string
    correlationId: string
    idempotencyKey: string
  }
  'automation.listRuns': { ownerScope: string; definitionId?: string; limit?: number }
  'automation.getRun': { runId: string }
  'automation.listEvents': { runId: string; afterSequence?: number; limit?: number }
  'automation.cancel': { runId: string }
  'automation.setScheduleEnabled': { scheduleId: string; enabled: boolean }
  'automation.deleteSchedule': { scheduleId: string }
  'hive.getCityMap': Record<string, never>
  'hive.getHoneycombWorld': Record<string, never>
  'hive.getHoneycombDelta': { fromRevision: number }
  'hive.getState': Record<string, never>
  'hive.getObservationStatus': Record<string, never>
}

export interface CommandResults {
  'shell.getState': ShellState
  'uiView.ack': { accepted: boolean }
  'uiSnapshot.attest': { accepted: boolean }
  'chatLifecycle.ready': { accepted: boolean }
  'shell.requestResync': { accepted: boolean }
  'shell.exportDiagnostics': { cancelled: boolean; path: string }
  'shell.submitDiagnostics': { url: string }
  'trace.export': { cancelled: boolean; path: string }
  'trace.submitIssue': { url: string }
  /** Opens a native folder dialog without changing the selected workspace. */
  'shell.pickHiveProjectFolder': { cancelled: boolean; path: string }
  'workspace.list': WorkspaceSelection
  /** `cancelled` when the user closed the native folder dialog. */
  'workspace.pick': { cancelled: boolean; selection: WorkspaceSelection }
  'workspace.projectCreateRootStatus': ProjectCreateRootStatus
  'workspace.projectCreateRootPick': ProjectCreateRootStatus & {cancelled:boolean}
  'workspace.projectCreateRootRevoke': ProjectCreateRootStatus
  'workspace.projectDraft': ProjectSettingsDraft | null
  'workspace.addProjectReference': readonly ProjectReferenceFolder[]
  'workspace.removeProjectReference': readonly ProjectReferenceFolder[]
  'workspace.saveProject': WorkspaceSelection
  'workspace.personalDelegation': PersonalDelegationResult
  'workspace.select': WorkspaceSelection
  'workspace.forget': WorkspaceSelection
  'workspace.openFolder': { opened: boolean }
  'workspace.stageAttachments': StagedComposerAttachments
  'chat.previewSourceReference': { readonly content: string; readonly path: string; readonly truncated: boolean }
  'workspace.readAttachmentPreview': ComposerAttachmentPreview
  'chat.resumeQueuedTurn': { accepted: boolean }
  'core.startTask': { accepted: boolean; queued?: true; queueState?: 'queued' | 'dispatch_unknown' | 'dispatched' | 'settled' }
  'core.getConversationEvents': { accepted: boolean }
  'core.subscribeConversationEvents': { accepted: boolean }
  'core.getConversationWorkbench': { accepted: boolean }
  'core.getTaskCheckpoint': { accepted: boolean }
  'core.resolveTaskCheckpoint': { accepted: boolean }
  'core.workspaceStateCheckpoint': { accepted: boolean }
  'core.incrementalChangeProtocol': { accepted: boolean }
  'core.revisionSafeWorkspaceFiles': { accepted: boolean }
  'core.taskWorktreeIsolation': { accepted: boolean }
  'core.teamResourceBudget': { accepted: boolean }
  'core.composableTerminationConditions': { accepted: boolean }
  'core.workspaceBootstrapManifest': { accepted: boolean }
  'core.teamCoordinationPolicies': { accepted: boolean }
  'core.memoryViewsAndAdaptiveRecall': { accepted: boolean }
  'core.modelEditProtocolRegistry': { accepted: boolean }
  'core.remoteConversationChannels': { accepted: boolean }
  'core.promptCachePlanner': { accepted: boolean }
  'core.declarativeRuntimeComponents': { accepted: boolean }
  'core.guidedCalibrationSessions': { accepted: boolean }
  'core.extensionConformanceKit': { accepted: boolean }
  'core.typedAgentHandoffContract': { accepted: boolean }
  'core.schemaDrivenAgentConfiguration': { accepted: boolean }
  'core.experienceReplayLibrary': { accepted: boolean }
  'core.runtimeInterventionPipeline': { accepted: boolean }
  'core.codeDiagnosticsFeedbackLoop': { accepted: boolean }
  'core.codeReviewLane': { accepted: boolean }
  'core.multiReviewerEnsemble': { accepted: boolean }
  'core.languageIntelligence': { accepted: boolean }
  'core.staticAnalysisPacks': { accepted: boolean }
  'core.contextLoadouts': { accepted: boolean }
  'core.skillSourceLifecycle': { accepted: boolean }
  'core.kernelCapabilityFacade': { accepted: boolean }
  'core.authorizedSecurityAssessment': { accepted: boolean }
  'core.runtimeServiceGraph': { accepted: boolean }
  'core.agentProgramOptimizer': { accepted: boolean }
  'core.projectKnowledgeNotebook': { accepted: boolean }
  'core.gitRemotePublicationProtocol': { accepted: boolean }
  'core.voiceInputDictation': { accepted: boolean }
  'core.offlineExperienceConsolidation': { accepted: boolean }
  'core.workflowOptimizationLab': { accepted: boolean }
  'core.coreTopicSubscriptionEventBus': { accepted: boolean }
  'core.dependencyAwareTaskGraph': { accepted: boolean }
  'core.declarativeAgentComponentRegistry': { accepted: boolean }
  'core.typedContextReferences': { accepted: boolean }
  'core.safeUiExtensionFramework': { accepted: boolean }
  'core.capabilityWorkbench': { accepted: boolean }
  'core.teamCoordinator': { accepted: boolean }
  'core.projectInstructionStack': { accepted: boolean }
  'core.workspaceSets': { accepted: boolean }
  'core.durableRemoteTaskBridge': { accepted: boolean }
  'core.messageInterventionPolicies': { accepted: boolean }
  'core.batchInvocationRuntime': { accepted: boolean }
  'core.policyAwareToolResultCache': { accepted: boolean }
  'core.codeAnchoredIntentMarkers': { accepted: boolean }
  'core.modelPurposeRouting': { accepted: boolean }
  'core.localModelRuntimeManager': { accepted: boolean }
  'core.architectureSnapshot': { accepted: boolean }
  'core.persistentAgentOrganizationRegistry': { accepted: boolean }
  'core.executionEnvironmentProfile': { accepted: boolean }
  'core.contextNamespace': { accepted: boolean }
  'core.backgroundExecution': { accepted: boolean }
  'core.knowledgeSourceRegistry': { accepted: boolean }
  'core.agentGitChangeSets': { accepted: boolean }
  'core.architectEditorPipeline': { accepted: boolean }
  'core.eventVisualizerRegistry': { accepted: boolean }
  'core.outputGuardrailPipeline': { accepted: boolean }
  'core.customizationInventory': { accepted: boolean }
  'core.standingApprovalProfiles': { accepted: boolean }
  'core.approvalPolicyProfiles': { accepted: boolean }
  'core.checkpointForking': { accepted: boolean }
  'core.privacyTelemetryGovernance': { accepted: boolean }
  'core.conversationBridgeAdapters': { accepted: boolean }
  'core.reasoningOperatorLibrary': { accepted: boolean }
  'core.createAnalysisKernel': { accepted: boolean }
  'core.getAnalysisKernel': { accepted: boolean }
  'core.listAnalysisKernels': { accepted: boolean }
  'core.executeAnalysisKernel': { accepted: boolean }
  'core.resetAnalysisKernel': { accepted: boolean }
  'core.listRefinementCandidates': { accepted: boolean }
  'core.getRefinementCandidate': { accepted: boolean }
  'core.refinementAction': { accepted: boolean }
  'core.listSkills': { accepted: boolean }
  'core.loadSkill': { accepted: boolean }
  'core.loadSkillReference': { accepted: boolean }
  'core.createGoal': { accepted: boolean }
  'core.getGoal': { accepted: boolean }
  'core.listGoals': { accepted: boolean }
  'core.pauseGoal': { accepted: boolean }
  'core.resumeGoal': { accepted: boolean }
  'core.cancelGoal': { accepted: boolean }
  'core.updateGoal': { accepted: boolean }
  'core.verifyGoalCriterion': { accepted: boolean }
  'core.linkGoalReference': { accepted: boolean }
  'core.saveContinuationPolicy': { accepted: boolean }
  'core.startContinuationRun': { accepted: boolean }
  'core.getContinuationRun': { accepted: boolean }
  'core.stopContinuation': { accepted: boolean }
  'core.pauseContinuation': { accepted: boolean }
  'core.resumeContinuation': { accepted: boolean }
  'core.listRetainedChildren': { accepted: boolean }
  'core.getRetainedChild': { accepted: boolean }
  'core.retainChild': { accepted: boolean }
  'core.sendChildFollowUp': { accepted: boolean }
  'core.deleteRetainedChild': { accepted: boolean }
  'core.getHiveState': { accepted: boolean }
  'core.getHiveObservationStatus': { accepted: boolean }
  'core.setHiveSetting': { accepted: boolean }
  'core.hiveProjectInstruction': HiveProjectInstructionResult
  'core.hiveProjectSpecialists': SpecialistReply
  'core.antigravityProbe': AntigravityProbeStatus
  'core.hiveProjectLifecycle': { accepted: boolean }
  'core.hiveProjectDetail': { accepted: boolean }
  'core.stopTask': { accepted: boolean }
  'core.resolveApproval': { accepted: boolean }
  'core.resolveRoutingDecision': { accepted: boolean }
  'core.listWorkspace': { accepted: boolean }
  'core.readWorkspaceFile': { accepted: boolean }
  'core.gitStatus': { accepted: boolean }
  'core.gitDiff': { accepted: boolean }
  'core.setPermissionMode': { accepted: boolean }
  'core.runDoctor': { accepted: boolean }
  'core.createDiagnosticsSnapshot': { accepted: boolean }
  'core.exportDoctorLogs': { accepted: boolean }
  'core.createDatabaseBackup': { accepted: boolean }
  'core.prepareDatabaseRestore': { accepted: boolean }
  'core.restoreDatabase': { accepted: boolean }
  'core.cancelDatabaseOperation': { accepted: boolean }
  'core.getModelConfig': { accepted: boolean }
  'core.listModelCatalog': { accepted: boolean }
  'core.selectModel': { accepted: boolean }
  'core.getReceiptKeyStatus': { accepted: boolean }
  'core.trustReceiptGenesis': { accepted: boolean }
  'core.rotateReceiptKey': { accepted: boolean }
  'core.createNewReceiptGenesis': { accepted: boolean }
  'core.listMemoryPending': { accepted: boolean }
  'core.getMemoryConflicts': { accepted: boolean }
  'core.getMemory': { accepted: boolean }
  'core.confirmMemory': { accepted: boolean }
  'core.rejectMemory': { accepted: boolean }
  'core.supersedeMemory': { accepted: boolean }
  'core.reviseMemoryCandidate': { accepted: boolean }
  /**
   * План 01.5: команды контекста отвечают отдельным Core-событием, поэтому
   * здесь возвращается только факт постановки команды в очередь.
   */
  'core.getContextLedger': { accepted: boolean }
  'core.listTaskScratchpad': { accepted: boolean }
  'core.clearTaskScratchpad': { accepted: boolean }
  'core.summarizeContextNow': { accepted: boolean }
  'core.pinContextItem': { accepted: boolean }
  'core.readContextArtifact': { accepted: boolean }
  'core.indexWorkspace': { accepted: boolean }
  'core.rebuildIndex': { accepted: boolean }
  'core.searchWorkspaceKnowledge': { accepted: boolean }
  'core.getIndexStatus': { accepted: boolean }
  'core.cancelWorkspaceIndex': { accepted: boolean }
  /** Responds via the `receipts.listed`/`receipts.verified`/`receipts.exported` core-event; this is only the queue acknowledgement. */
  'core.listReceipts': { accepted: boolean }
  'core.verifyReceipts': { accepted: boolean }
  'core.exportReceipts': { accepted: boolean }
  'identity.get': UserIdentity
  'repository.get': RepositorySummary | null
  'chat.list': readonly ChatSummary[]
  'chat.listAll': readonly ChatSummary[]
  'chat.create': ChatRecord
  'chat.open': ChatRecord | null
  'chat.appendPrompt': ChatRecord | null
  'chat.rename': ChatRecord | null
  'chat.archive': readonly ChatSummary[]
  'chat.remove': readonly ChatSummary[]
  'chat.getWorkbenchPresentation': WorkbenchPresentation
  'chat.saveWorkbenchPresentation': WorkbenchPresentation
  'chat.saveSessionSettings': ChatRecord | null
  /** `directory` — папка выбранного файла, чтобы следующий диалог открылся в ней. */
  'review.pickPlan': { cancelled: boolean; files: readonly PlanFile[]; directory: string }
  'review.start': { accepted: boolean; reviewId: string }
  'review.stop': { accepted: boolean }
  'review.list': { reviews: readonly PlanReviewResult[] }
  'review.get': { review: PlanReviewResult | null }
  'review.export': { reviewId: string; destinationPath: string }
  'review.clearHistory': { cleared: boolean }
  /** Результат приходит событием `task.completed` с `task_id = revisionId`. */
  'review.revise': { accepted: boolean; revisionId: string }
  'review.stopRevision': { accepted: boolean }
  /** `cancelled` приходит вместо `accepted`, когда закрыт диалог сохранения. */
  'review.saveRevision': { accepted?: boolean; cancelled?: boolean }
  'provider.get': ProviderSummary
  /** `appliedLive` is true when running Core accepted the config for new sessions without restarting. */
  'provider.save': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.select': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.clearKey': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.saveLiteRouterKey': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.selectLiteRouterKey': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.removeLiteRouterKey': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.credentials.save': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.credentials.select': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.credentials.remove': { summary: ProviderSummary; restarted: boolean; appliedLive?: boolean }
  'provider.verifyFreeAccess': { accepted: boolean }
  'provider.verifyCatalogFreeAccess': { accepted: boolean }
  'codex.getStatus': CodexStatus
  'codex.refresh': CodexStatus
  'codex.install': CodexStatus
  'codex.login': CodexStatus
  'codex.selectModel': CodexStatus
  'repair.getStatus': RepairStatus
  'repair.archive': RepairStatus
  'repair.start': RepairStatus
  'repair.cancel': RepairStatus
  'repair.commit': RepairStatus
  'repair.push': RepairStatus
  'repair.refreshCI': RepairStatus
  'core.createProject': { accepted: boolean }
  'core.prepareBuild': { accepted: boolean }
  'core.applyApprovedBuild': { accepted: boolean }
  'core.terminalExecute': { accepted: boolean }
  'update.getStatus': UpdateStatus
  'update.check': UpdateStatus
  'update.prepare': UpdateStatus
  'update.prepareComponents': UpdateStatus
  /** `false` when nothing is staged, so the shell keeps running. */
  'update.restart': { accepted: boolean }
  /** Releases the launch gate without applying anything. */
  'update.skip': UpdateStatus
  'listener.getRuntimeStatus': ListenerRuntimeStatus
  'listener.checkRuntime': ListenerRuntimeStatus
  /** Долгая загрузка: статус приходит и событиями по мере прогресса. */
  'listener.downloadRuntime': ListenerRuntimeStatus
  'ollama.getRuntimeStatus': OllamaRuntimeStatus
  'ollama.checkRuntime': OllamaRuntimeStatus
  /** Скачивает официальный installer и ждёт завершения его запуска. */
  'ollama.installRuntime': OllamaRuntimeStatus
  /**
   * Ambient-команды отвечают отдельным Core-событием (`ambient.listening`,
   * `ambient.status`, `ambient.episodes`, `ambient.episode`,
   * `ambient.deleted`, `ambient.forgotten`, `ambient.policy`,
   * `ambient.policy_saved`, `ambient.proposal_resolved`, `ambient.proposals`);
   * здесь — только факт
   * постановки команды в очередь.
   */
  'ambient.setListening': { accepted: boolean }
  'observation.command': { accepted: boolean }
  'shell.pickFolder': { cancelled: boolean; path: string }
  'ambient.getStatus': { accepted: boolean }
  'ambient.listEpisodes': { accepted: boolean }
  'ambient.getEpisode': { accepted: boolean }
  'ambient.deleteTranscripts': { accepted: boolean }
  'ambient.forgetWindow': { accepted: boolean }
  'ambient.getPolicy': { accepted: boolean }
  'ambient.savePolicy': { accepted: boolean }
  'ambient.resolveProposal': { accepted: boolean }
  'ambient.listProposals': { accepted: boolean }
  'ambient.listVoiceCommands': { accepted: boolean }
  'ambient.resolveVoiceCommand': { accepted: boolean }
  'ambient.hotkeyStatus': AmbientHotkeyStatus
  'workflow.listTemplates': { accepted: boolean }
  'workflow.getDefinition': { accepted: boolean }
  'workflow.start': { accepted: boolean }
  'workflow.getRun': { accepted: boolean }
  'workflow.cancel': { accepted: boolean }
  'workflow.listEvents': { accepted: boolean }
  'capabilityRecipe.list': { accepted: boolean }
  'capabilityRecipe.preflight': { accepted: boolean }
  'capabilityRecipe.start': { accepted: boolean }
  'capabilityRecipe.getRun': { accepted: boolean }
  'capabilityRecipe.forkRun': { accepted: boolean }
  'imageGeneration.capability': { accepted: boolean }
  'imageGeneration.catalog': { accepted: boolean }
  'imageGeneration.settings.get': { accepted: boolean }
  'imageGeneration.settings.save': { accepted: boolean }
  'imageGeneration.read': { accepted: boolean }
  'imageGeneration.start': { accepted: boolean }
  'imageGeneration.get': { accepted: boolean }
  'imageGeneration.cancel': { accepted: boolean }
  'workflowPackage.preview': { accepted: boolean }
  'workflowPackage.export': { accepted: boolean }
  'workflowPackage.commit': { accepted: boolean }
  'workflowPackage.rebind': { accepted: boolean }
  'workflowBuilder.command': { accepted: boolean }
  'workflowComposer.command': { accepted: boolean }
  'integrationProvider.listCatalog': { accepted: boolean }
  'integrationProvider.command': { accepted: boolean }
  'eventTriggerRuntime.list': { accepted: boolean }
  'eventTriggerRuntime.command': { accepted: boolean }
  'invocationPreset.list': { accepted: boolean }
  'invocationPreset.command': { accepted: boolean }
  'benchmarkMatrix.list': { accepted: boolean }
  'benchmarkMatrix.start': { accepted: boolean }
  'benchmarkMatrix.cancel': { accepted: boolean }
  'benchmarkMatrix.approveBaseline': { accepted: boolean }
  'benchmarkMatrix.strategyList': { accepted: boolean }
  'benchmarkMatrix.strategyGet': { accepted: boolean }
  'benchmarkMatrix.strategyEvidence': { accepted: boolean }
  'benchmarkMatrix.strategyCompatibility': { accepted: boolean }
  'benchmarkMatrix.strategyCompare': { accepted: boolean }
  'benchmarkMatrix.strategyRegister': { accepted: boolean }
  'benchmarkMatrix.strategyBind': { accepted: boolean }
  'benchmarkMatrix.strategyExampleSet': { accepted: boolean }
  'benchmarkMatrix.strategyOutputContract': { accepted: boolean }
  'benchmarkMatrix.strategyTransition': { accepted: boolean }
  'benchmarkMatrix.strategyPromote': { accepted: boolean }
  'benchmarkMatrix.strategySelections': { accepted: boolean }
  'agentMiddleware.list': { accepted: boolean }
  'agentMiddleware.start': { accepted: boolean }
  'agentMiddleware.cancel': { accepted: boolean }
  'structuredResponse.list': { accepted: boolean }
  'structuredResponse.cancel': { accepted: boolean }
  'sensitiveDataGuardrails.status': { accepted: boolean }
  'sensitiveDataGuardrails.evaluate': { accepted: boolean }
  'executionPolicyProfiles.status': { accepted: boolean }
  'modelResiliencePolicy.status': { accepted: boolean }
  'executionBackendRegistry.list': { accepted: boolean }
  'executionBackendRegistry.register': { accepted: boolean }
  'executionBackendRegistry.handshake': { accepted: boolean }
  'executionBackendRegistry.remove': { accepted: boolean }
  'executionBackendRegistry.setDefault': { accepted: boolean }
  'executionBackendRegistry.disable': { accepted: boolean }
  'executionBackendRegistry.snapshot': { accepted: boolean }
  'toolSimulationRuntime.status': { accepted: boolean }
  'externalCodingAgentAdapter.list': { accepted: boolean }
  'externalCodingAgentAdapter.status': { accepted: boolean }
  'externalCodingAgentAdapter.start': { accepted: boolean }
  'externalCodingAgentAdapter.cancel': { accepted: boolean }
  'externalCodingAgentAdapter.a2aStatus': { accepted: boolean }
  'externalCodingAgentAdapter.a2aProfileUpsert': { accepted: boolean }
  'externalCodingAgentAdapter.a2aRefreshCard': { accepted: boolean }
  'externalCodingAgentAdapter.a2aRegisterTask': { accepted: boolean }
  'externalCodingAgentAdapter.a2aTransition': { accepted: boolean }
  'externalCodingAgentAdapter.a2aReconcile': { accepted: boolean }
  'agentClientProtocolBridge.list': { accepted: boolean }
  'agentClientProtocolBridge.status': { accepted: boolean }
  'agentClientProtocolBridge.handshake': { accepted: boolean }
  'agentClientProtocolBridge.start': { accepted: boolean }
  'agentClientProtocolBridge.cancel': { accepted: boolean }
  'agentClientProtocolBridge.frameValidate': { accepted: boolean }
  'agentRoleProfiles.list': { accepted: boolean }
  'agentRoleProfiles.get': { accepted: boolean }
  'agentRoleProfiles.create': { accepted: boolean }
  'agentRoleProfiles.revise': { accepted: boolean }
  'agentRoleProfiles.start': { accepted: boolean }
  'agentRoleProfiles.cancel': { accepted: boolean }
  'teamSopProtocols.list': { accepted: boolean }
  'teamSopProtocols.create': { accepted: boolean }
  'teamSopProtocols.revise': { accepted: boolean }
  'teamSopProtocols.start': { accepted: boolean }
  'teamSopProtocols.advance': { accepted: boolean }
  'teamSopProtocols.reviewSession': { accepted: boolean }
  'teamSopProtocols.reviseSession': { accepted: boolean }
  'teamSopProtocols.cancel': { accepted: boolean }
  'hardwareFitEvidence.list': { accepted: boolean }
  'hardwareFitEvidence.get': { accepted: boolean }
  'hardwareFitEvidence.import': { accepted: boolean }
  'artifactHandoffRegistry.list': { accepted: boolean }
  'artifactHandoffRegistry.get': { accepted: boolean }
  'artifactHandoffRegistry.publish': { accepted: boolean }
  'artifactHandoffRegistry.handoff': { accepted: boolean }
  'artifactHandoffRegistry.accept': { accepted: boolean }
  'artifactHandoffRegistry.revise': { accepted: boolean }
  'artifactHandoffRegistry.markStale': { accepted: boolean }
  'causalCollaborationBus.list': { accepted: boolean }
  'causalCollaborationBus.publish': { accepted: boolean }
  'causalCollaborationBus.subscribe': { accepted: boolean }
  'humanWorkItems.list': { accepted: boolean }
  'humanWorkItems.get': { accepted: boolean }
  'humanWorkItems.create': { accepted: boolean }
  'humanWorkItems.start': { accepted: boolean }
  'humanWorkItems.submit': { accepted: boolean }
  'humanWorkItems.accept': { accepted: boolean }
  'humanWorkItems.revise': { accepted: boolean }
  'humanWorkItems.cancel': { accepted: boolean }
  'agenticBrowserSession.status': { accepted: boolean }
  'agenticBrowserSession.create': { accepted: boolean }
  'agenticBrowserSession.navigate': { accepted: boolean }
  'agenticBrowserSession.snapshot': { accepted: boolean }
  'agenticBrowserSession.click': { accepted: boolean }
  'agenticBrowserSession.fill': { accepted: boolean }
  'agenticBrowserSession.select': { accepted: boolean }
  'agenticBrowserSession.press': { accepted: boolean }
  'agenticBrowserSession.scroll': { accepted: boolean }
  'agenticBrowserSession.wait': { accepted: boolean }
  'agenticBrowserSession.back': { accepted: boolean }
  'agenticBrowserSession.forward': { accepted: boolean }
  'agenticBrowserSession.reload': { accepted: boolean }
  'agenticBrowserSession.download': { accepted: boolean }
  'agenticBrowserSession.upload': { accepted: boolean }
  'agenticBrowserSession.takeControl': { accepted: boolean }
  'agenticBrowserSession.returnControl': { accepted: boolean }
  'agenticBrowserSession.adopt': { accepted: boolean }
  'agenticBrowserSession.close': { accepted: boolean }
  'automation.listSchedules': { accepted: boolean }
  'automation.saveSchedule': { accepted: boolean }
  'automation.trigger': { accepted: boolean }
  'automation.listRuns': { accepted: boolean }
  'automation.getRun': { accepted: boolean }
  'automation.listEvents': { accepted: boolean }
  'automation.cancel': { accepted: boolean }
  'automation.setScheduleEnabled': { accepted: boolean }
  'automation.deleteSchedule': { accepted: boolean }
  /** Живая карта-архипелаг напрямую от `evohime-hive-daemon`; `available: false`
   * при недоступном демоне, таймауте или старом протоколе. */
  'hive.getCityMap': HiveCityMapOutcome
  'hive.getHoneycombWorld': HoneycombWorldOutcome
  'hive.getHoneycombDelta': HoneycombWorldDeltaOutcome
  'hive.getState': { readonly available: true; readonly snapshot: Record<string, unknown> } | { readonly available: false; readonly snapshot: null }
  'hive.getObservationStatus': { readonly available: true; readonly snapshot: Record<string, unknown> } | { readonly available: false; readonly snapshot: null }
}

export type CommandFailureCode =
  | 'unknown-command'
  | 'invalid-payload'
  | 'workspace-unavailable'
  | 'not-connected'
  | 'queue-full'
  | 'timeout'
  | 'protocol-error'

export interface CommandFailure {
  readonly ok: false
  readonly code: CommandFailureCode
  /** Bounded, redacted message safe to show in the UI. */
  readonly message: string
}

export type CommandOutcome<C extends RendererCommand> =
  | { readonly ok: true; readonly value: CommandResults[C] }
  | CommandFailure

/** The only object exposed on `window`. */
export interface EvoHimeApiV1 {
  readonly apiVersion: typeof API_VERSION
  invoke<C extends RendererCommand>(
    command: C,
    payload: CommandPayloads[C]
  ): Promise<CommandOutcome<C>>
  /** Returns an unsubscribe function. */
  subscribe(listener: (event: ShellEvent) => void): () => void
  /** Copies bounded plain text; never reads the clipboard back. */
  writeClipboardText(text: string): Promise<boolean>
  /** Opens an https URL that passed the main-process allow-list. */
  openExternal(url: string): Promise<boolean>
  /** Updates the native tray language using a validated locale value. */
  setLocale(locale: AppLocale): void
  /** Optional for compatibility with an older installed shell. Only changes the preference. */
  setNotificationSounds?(enabled: boolean): void
  /** Updates the native window theme and titlebar overlay colors. */
  setTheme(theme: AppTheme, palette?: import('./window-theme').WindowPalette): void
  /** Reports bounded main/Hive composer safety state; never sends draft text. */
  setAutoApplyWorkState?(busy: boolean): void
  /**
   * Путь файла, брошенного в окно. Нужен ровно затем, чтобы следующий диалог
   * открылся в той же папке: у объекта `File` в renderer пути нет. Возвращает
   * пустую строку, если файл пришёл не из файловой системы.
   */
  pathForFile(file: File): string
}

declare global {
  interface Window {
    readonly evohime?: { readonly v1: EvoHimeApiV1 }
  }
}
