import { createHash } from 'node:crypto'
import { closeSync, fstatSync, openSync, readSync } from 'node:fs'
import { deflateRawSync } from 'node:zlib'

import { REDACTED, type RedactedValue } from './redact'
import type { collectRunHistory } from './run-history'

export interface SupportBundleFiles {
  readonly manifest: Record<string, unknown>
  readonly health: RedactedValue
  readonly runtime: RedactedValue
  readonly errors: string
  readonly events: string
  readonly logs: string
  readonly issueDraft: string
  readonly redactionReport: Record<string, unknown>
  readonly runHistory?: Awaited<ReturnType<typeof collectRunHistory>>
}

const FORBIDDEN = /(?:bearer\s+|sk-|ghp_|gho_|github_pat_|xoxb-)[A-Za-z0-9._+\-/=]+|(?:[A-Za-z]:\\|\\\\\.\\pipe\\)[^\s"'<>|]+/i
const MAX_LOG_LINES_PER_SOURCE = 40
const MAX_LOG_FILES = 8
const MAX_LOG_BYTES = 64 * 1024

const EXTERNAL_OR_USER_ERROR_CODES = new Set([
  'permission_denied',
  'hive_project_busy',
  'cancelled',
  'timeout',
  'client_blocked',
  'sensitive_data_blocked',
  'egress_payload_too_large',
  'tool_iteration_limit',
  'no_routes_configured',
  'both_routes_unavailable',
  'budget_unavailable',
  'context_limit_exceeded',
  'reroute_approval_declined',
  'policy_violation',
  'run_deadline_exceeded',
  'fallback_limit_reached'
])

const EXTERNAL_OR_USER_ROUTING_STATUSES = new Set([
  'cancelled',
  'no_routes_configured',
  'both_routes_unavailable',
  'budget_unavailable',
  'context_limit_exceeded',
  'reroute_approval_declined',
  'policy_violation',
  'run_deadline_exceeded',
  'fallback_limit_reached'
])

function isExternalOrUserCode(token: unknown): boolean {
  if (typeof token !== 'string') return false
  const normalized = token.trim().toLowerCase()
  return normalized.startsWith('provider_') || EXTERNAL_OR_USER_ERROR_CODES.has(normalized)
}

function isExternalOrUserText(text: unknown): boolean {
  if (typeof text !== 'string') return false
  const lower = text.toLowerCase()
  if (/\bprovider_[a-z0-9_]+\b/.test(lower)) return true
  if (/\b(permission_denied|permission denied|access denied|both_routes_unavailable|no_routes_configured|budget_unavailable|context_limit_exceeded|reroute_approval_declined|policy_violation|sensitive_data_blocked|egress_payload_too_large|tool_iteration_limit)\b/.test(lower)) {
    return true
  }
  return false
}

function parseRecord(payload: string | undefined): Record<string, unknown> | null {
  if (!payload) return null
  try {
    const parsed = JSON.parse(payload) as unknown
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? (parsed as Record<string, unknown>) : null
  } catch {
    return null
  }
}

/** Classifies expected external/provider and user failures without exposing raw payloads. */
export function isExternalOrUserFailure(
  event: { readonly taskId: string; readonly payload?: string },
  recentEvents?: readonly { readonly eventType: string; readonly taskId: string; readonly payload?: string }[]
): boolean {
  const record = parseRecord(event.payload)
  if (record) {
    if (
      isExternalOrUserCode(record.error_code)
      || isExternalOrUserCode(record.reason_code)
      || isExternalOrUserCode(record.terminal_status)
      || isExternalOrUserText(record.error)
      || isExternalOrUserText(record.message)
      || isExternalOrUserText(record.reason)
    ) {
      return true
    }
  } else if (isExternalOrUserText(event.payload)) {
    return true
  }

  if (!recentEvents) return false
  for (const candidate of recentEvents) {
    if (candidate.taskId !== event.taskId || candidate.eventType !== 'routing.terminal') continue
    const routing = parseRecord(candidate.payload)
    if (!routing) continue
    const status = typeof routing.terminal_status === 'string' ? routing.terminal_status.trim().toLowerCase() : ''
    if (EXTERNAL_OR_USER_ROUTING_STATUSES.has(status) || isExternalOrUserCode(routing.reason_code)) {
      return true
    }
  }
  return false
}

/** Claims one live internal task failure for the automatic support report path. */
export function claimAutomaticSupportReport(
  event: { readonly eventType: string; readonly taskId: string; readonly payload?: string },
  isLive: boolean,
  claimedTaskIds: Set<string>,
  recentEvents?: readonly { readonly eventType: string; readonly taskId: string; readonly payload?: string }[]
): boolean {
  if (!isLive || event.eventType !== 'task.failed' || event.taskId.length === 0 || claimedTaskIds.has(event.taskId)) {
    return false
  }
  if (isExternalOrUserFailure(event, recentEvents)) {
    return false
  }
  if (claimedTaskIds.size >= 64) {
    const oldest = claimedTaskIds.values().next().value
    if (typeof oldest === 'string') claimedTaskIds.delete(oldest)
  }
  claimedTaskIds.add(event.taskId)
  return true
}

// Public support bundles retain within-bundle correlation without exposing
// persistent identifiers in structured fields or recognizable IDs inside text.
// Internal journals and failure bookkeeping remain unchanged.
function bundleIdentifiers(): (value: RedactedValue) => RedactedValue {
  const aliases = new Map<string, string>()
  const alias = (id: string): string => {
    if (!id || id === REDACTED || id === '[PATH]' || id === '[URL]') return id
    const existing = aliases.get(id)
    if (existing) return existing
    const result = `[ID:${aliases.size + 1}]`
    aliases.set(id, result)
    return result
  }
  const idKey = /^(?:device|task|run|repair|session|conversation|request|agent|chat|project|response|event|correlation|causation|turn|toolcall|clientmessage)(?:id|ids|digest)$|^activeTaskIds$|^fingerprint$/i
  const visit = (value: RedactedValue, key = ''): RedactedValue => {
    if (typeof value === 'string') {
      if (idKey.test(key.replace(/[_-]/g, ''))) return alias(value)
      return value.replace(/\b(?:pc-[a-f0-9]{32}|[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12})\b/gi, alias)
    }
    if (Array.isArray(value)) return value.map((item) => visit(item, key))
    if (value !== null && typeof value === 'object') {
      return Object.fromEntries(Object.entries(value).map(([name, item]) => [name, visit(item, name)]))
    }
    return value
  }
  return (value) => visit(value)
}

// A public report is a positive metadata projection, not a redacted transcript.
// Unknown fields, byte arrays, arbitrary text and nested tool payloads are omitted.
const META_NUMBERS = new Set([
  'sequenceId','sequence','timestamp_ms','now_ms','iteration','duration_ms','latency_ms',
  'message_count','tool_count','tool_call_count','estimated_input_tokens','input_tokens','output_tokens',
  'cache_tokens','prompt_tokens','completion_tokens','total_tokens','cache_read_input_tokens',
  'cache_creation_input_tokens','estimated_tokens','context_limit_tokens','target_tokens','soft_limit_tokens',
  'hard_limit_tokens','mandatory_tokens','selected_optional_tokens','reserves_tokens','content_bytes',
  'output_bytes','schema_version','fallback_count','reconnectAttempts','lastSequence','line',
  'max_event_count','max_log_bytes','events_included','checkedAtMs','downloadedBytes','totalBytes',
  'downloadSpeedBytesPerSec','requests','tool_calls','attempts','elapsed_ms','count','size','value'
])
const META_FLAGS = new Set(['ok','redacted','terminal','selected','truncated','logs_included','blocking','restartRequired','snapshotAvailable','raw_payloads_included'])
const META_NAMES = new Set([
  'event','eventType','event_type','kind','category','schema','status','phase','source','operation',
  'operation_name','model','route','selected_route','provider','reason_code','error_code','failure_kind',
  'terminal_status','tool_name','appVersion','coreVersion','platform','architecture','connection','protocol',
  'scope','run_status','context_status','classification','privacy_label','policy_version','catalog_version',
  'persistence_class','sensitivity','level','id','health_status','circuit_state','health_state'
])
const META_IDS = /^(?:device|task|run|repair|session|conversation|request|agent|chat|project|response|event|correlation|causation|turn|tool_call|client_message)(?:_?id|_?ids)$/i
const META_OBJECTS = new Set([
  'health','bounds','redaction','selected_run','selectedRun','state','update','repair','shellDiagnostics','fields','trace',
  'context','ModelTrace','RoutingTrace','ToolOutput','ToolStarted','ModelContext','ModelUsage','usage',
  'candidates','attempts','activeTaskIds','installedModules','availableModuleVersions','modules','tools'
])
const MODULES = new Set(['updater','core','supervisor','cli','analysis-worker','listener','transaction','verifier','hive','evals','media-voice','research','remote-a2a','ambient','computer-use','workflow-engine','rag-memory','tools-workspace','tools-exec','model-adapters','model-router','shell-host','ui-bundle','core-assets'])
function projectDiagnostic(value: unknown, depth = 0): RedactedValue {
  if (!value || typeof value !== 'object' || Array.isArray(value) || depth >= 7) return REDACTED
  const out: Record<string, RedactedValue> = {}
  for (const [key, item] of Object.entries(value as Record<string, unknown>).slice(0, 100)) {
    if (META_NUMBERS.has(key) && typeof item === 'number' && Number.isFinite(item)) out[key] = item
    else if (META_FLAGS.has(key) && typeof item === 'boolean') out[key] = item
    else if (META_IDS.test(key) && typeof item === 'string') {
      // Only a bounded ASCII identifier reaches the bundle-local pseudonymizer.
      out[key] = /^[A-Za-z0-9_.:-]{1,256}$/.test(item) ? item : REDACTED
    } else if (key === 'model' && typeof item === 'string' && /^[A-Za-z0-9_.:-]+(?:\/[A-Za-z0-9_.:-]+)?$/.test(item) && item.length <= 128 && !/secret|password|bearer|sk-|ghp_|github_pat_/i.test(item)) out[key] = item
    else if (META_NAMES.has(key) && typeof item === 'string') {
      const token = safeDiagnosticToken(item)
      if (token) out[key] = token
    } else if (key === 'activeTaskIds' && Array.isArray(item)) {
      out[key] = item.filter((id): id is string => typeof id === 'string' && /^[A-Za-z0-9_.:-]{1,256}$/.test(id)).slice(0, 64)
    } else if ((key === 'installedModules' || key === 'availableModuleVersions') && item && typeof item === 'object' && !Array.isArray(item)) {
      out[key] = Object.fromEntries(Object.entries(item).filter(([name, version]) => MODULES.has(name) && typeof version === 'string' && /^\d+(?:\.\d+){1,4}$/.test(version))) as Record<string, string>
    } else if (META_OBJECTS.has(key) && Array.isArray(item)) {
      // Keep structural rows only; do not pass through arbitrary scalar arrays.
      out[key] = item.filter(row => row && typeof row === 'object' && !Array.isArray(row)).slice(0, 64).map(row => projectDiagnostic(row, depth + 1))
    } else if (META_OBJECTS.has(key) && item && typeof item === 'object') {
      out[key] = projectDiagnostic(item, depth + 1)
    }
  }
  return out
}

export function buildSupportBundleFiles(input: {
  readonly snapshot: unknown
  readonly runtime: unknown
  readonly events: readonly { readonly sequenceId: number; readonly eventType: string; readonly payload: string }[]
  readonly logs: readonly string[]
  readonly runHistory?: Awaited<ReturnType<typeof collectRunHistory>>
}): SupportBundleFiles {
  const anonymize = bundleIdentifiers()
  const health = anonymize(projectDiagnostic(input.snapshot))
  const runtime = anonymize(projectDiagnostic(input.runtime))
  const events = input.events.slice(0, 200).map((event) => JSON.stringify(anonymize({ sequenceId: event.sequenceId, eventType: safeDiagnosticToken(event.eventType) ?? "unknown", payload: redactEventPayload(event.eventType, event.payload) }))).join('\n')
  const errors = input.events.filter((event) => /fail|error|refus/i.test(event.eventType)).slice(0, 32).map((event) => JSON.stringify(anonymize({ eventType: safeDiagnosticToken(event.eventType) ?? "unknown", payload: redactEventPayload(event.eventType, event.payload) }))).join('\n')
  const rawLogLines = input.logs
    .slice(0, MAX_LOG_FILES)
    .flatMap((source) => readLogSource(source).slice(-MAX_LOG_LINES_PER_SOURCE))
  const logs = rawLogLines
    .map((line) => redactLogLine(line, anonymize))
    .join('\n')
  const observedMarkers = {
    shell_ollama_download_fallback: rawLogLines.some((line) => hasStructuredEvent(line, 'shell.ollama_download_fallback'))
  }
  const issueDraft = [
    '### Problem',
    'EvoHime diagnostic support bundle generated locally.',
    '',
    '### Environment',
    'See runtime.json and health.json; credentials, absolute paths and known persistent identifiers are excluded.',
    '',
    '### Reproduction context',
    'Only bounded event metadata is included.',
    '',
    '### Error classes',
    'See errors.jsonl for normalized event types.',
    '',
    '### Diagnostics',
    'See manifest.json and redaction-report.json.',
    `Ollama fallback event observed: ${observedMarkers.shell_ollama_download_fallback ? 'yes' : 'no'}.`
  ].join('\n')
  const redactionReport = {
    rules_version: 'support-metadata-allowlist-v2',
    total_matches: 0,
    blocked_sections: ['credentials', 'raw_prompts', 'workspace_files', 'tool_payloads', 'persistent_identifiers'],
    truncated_sections: input.events.length > 200 ? ['events.jsonl'] : [],
    observed_markers: observedMarkers,
    raw_values_included: false
  }
  const filesWithoutManifest = { 'health.json': health, 'runtime.json': runtime, 'errors.jsonl': errors, 'events.jsonl': events, 'logs.txt': logs, 'issue-draft.md': issueDraft, 'redaction-report.json': redactionReport, ...(input.runHistory ? { 'run-history.json': input.runHistory } : {}) }
  const manifest = {
    schema: 'evohime-support-bundle-v2',
    included_sections: Object.keys(filesWithoutManifest),
    omissions: ['credentials', 'raw_prompts', 'workspace_files', 'tool_payloads', 'persistent_identifiers'],
    truncation: redactionReport.truncated_sections,
    file_hashes: Object.fromEntries(Object.entries(filesWithoutManifest).map(([name, value]) => [name, sha256(entryBytes(value))]))
  }
  return { manifest, health, runtime, errors, events, logs, issueDraft, redactionReport, ...(input.runHistory ? { runHistory: input.runHistory } : {}) }
}

function redactEventPayload(eventType: string, payload: string): RedactedValue {
  try {
    const value = JSON.parse(payload) as unknown
    if (eventType === 'task.failed' && value && typeof value === 'object' && !Array.isArray(value)) {
      const record = value as Record<string, unknown>
      return {
        redacted: true,
        conversation_projection: true,
        terminal: true,
        error_code: safeDiagnosticToken(record.error_code) ?? 'task_failed',
        source: safeDiagnosticToken(record.source ?? record.error_source) ?? 'core',
        operation: safeDiagnosticToken(record.operation ?? record.operation_name ?? record.tool_name) ?? 'task.execute'
      }
    }
    return projectDiagnostic(value)
  } catch {
    return REDACTED
  }
}

function safeDiagnosticToken(value: unknown): string | null {
  if (typeof value !== 'string') return null
  const token = value.trim()
  if (!token || [...token].length > 128 || !/^[A-Za-z0-9_.:-]+$/.test(token)) return null
  if (/secret|token|password|bearer|sk-/i.test(token)) return null
  return token
}

function readLogSource(source: string): string[] {
  const pathLike = /[\\/]/.test(source) || /\.jsonl$/i.test(source)
  if (!pathLike) return [source]
  let descriptor: number | undefined
  try {
    descriptor = openSync(source, 'r')
    const size = fstatSync(descriptor).size
    const offset = Math.max(0, size - MAX_LOG_BYTES)
    const buffer = Buffer.alloc(size - offset)
    let read = 0
    while (read < buffer.length) {
      const count = readSync(descriptor, buffer, read, buffer.length - read, offset + read)
      if (count === 0) break
      read += count
    }
    const lines = buffer.subarray(0, read).toString('utf8').split(/\r?\n/).filter(Boolean)
    if (offset > 0) lines.shift()
    return lines
  } catch {
    return []
  } finally {
    if (descriptor !== undefined) closeSync(descriptor)
  }
}

function redactLogLine(line: string, anonymize: (value: RedactedValue) => RedactedValue): string {
  try {
    return JSON.stringify(anonymize(projectDiagnostic(JSON.parse(line))))
  } catch {
    return REDACTED
  }
}

function hasStructuredEvent(line: string, eventType: string): boolean {
  try {
    const value = JSON.parse(line) as unknown
    if (!value || typeof value !== 'object' || Array.isArray(value)) return false
    const record = value as Record<string, unknown>
    return record.event === eventType || record.eventType === eventType || record.event_type === eventType
  } catch {
    return false
  }
}

export function serializeSupportBundle(files: SupportBundleFiles): Buffer {
  const entries = {
    'manifest.json': files.manifest,
    'health.json': files.health,
    'runtime.json': files.runtime,
    'errors.jsonl': files.errors,
    'events.jsonl': files.events,
    'logs.txt': files.logs,
    'issue-draft.md': files.issueDraft,
    'redaction-report.json': files.redactionReport,
    ...(files.runHistory ? { 'run-history.json': files.runHistory } : {})
  }
  const contents = Object.entries(entries).map(([name, value]) => [name, entryBytes(value)] as const)
  const allText = contents.map(([, content]) => content.toString('utf8')).join('\n')
  if (FORBIDDEN.test(allText) || /"(?:payload_json|raw_payload|output|arguments|content|system_prompt|user_prompt|prompt|answer)"\s*:/i.test(allText)) throw new Error('support bundle final redaction scan failed')
  return zipArchive(contents)
}

function entryBytes(value: unknown): Buffer {
  return Buffer.from(typeof value === 'string' ? value : JSON.stringify(value), 'utf8')
}

function sha256(value: Buffer): string { return createHash('sha256').update(value).digest('hex') }

function crc32(bytes: Buffer): number {
  let crc = 0xffffffff
  for (const byte of bytes) {
    crc ^= byte
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (0xedb88320 & -(crc & 1))
  }
  return (crc ^ 0xffffffff) >>> 0
}

function zipArchive(entries: readonly (readonly [string, Buffer])[]): Buffer {
  const local: Buffer[] = []
  const central: Buffer[] = []
  let offset = 0
  for (const [name, data] of entries) {
    const nameBytes = Buffer.from(name, 'utf8')
    const compressed = deflateRawSync(data)
    const method = compressed.length < data.length ? 8 : 0
    const stored = method === 8 ? compressed : data
    const header = Buffer.alloc(30)
    header.writeUInt32LE(0x04034b50, 0); header.writeUInt16LE(20, 4); header.writeUInt16LE(0x800, 6); header.writeUInt16LE(method, 8); header.writeUInt32LE(crc32(data), 14); header.writeUInt32LE(stored.length, 18); header.writeUInt32LE(data.length, 22); header.writeUInt16LE(nameBytes.length, 26)
    local.push(header, nameBytes, stored)
    const directory = Buffer.alloc(46)
    directory.writeUInt32LE(0x02014b50, 0); directory.writeUInt16LE(20, 4); directory.writeUInt16LE(20, 6); directory.writeUInt16LE(0x800, 8); directory.writeUInt16LE(method, 10); directory.writeUInt32LE(crc32(data), 16); directory.writeUInt32LE(stored.length, 20); directory.writeUInt32LE(data.length, 24); directory.writeUInt16LE(nameBytes.length, 28); directory.writeUInt32LE(offset, 42)
    central.push(directory, nameBytes)
    offset += header.length + nameBytes.length + stored.length
  }
  const centralBytes = Buffer.concat(central)
  const end = Buffer.alloc(22)
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(entries.length, 8); end.writeUInt16LE(entries.length, 10); end.writeUInt32LE(centralBytes.length, 12); end.writeUInt32LE(offset, 16)
  return Buffer.concat([...local, centralBytes, end])
}
