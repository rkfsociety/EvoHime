import { lstat, open, realpath } from 'node:fs/promises'
import { join, resolve, dirname } from 'node:path'

export type DiagnosticHours = 1 | 24 | 168 | 336

const DAY = 86_400_000
const MAX_SEGMENT_BYTES = 512 * 1024
const MAX_TOTAL_BYTES = 16 * 1024 * 1024
const MAX_ROWS = 4_000
const PROVIDERS = new Set(['literouter', 'openai_compatible', 'openai_responses', 'ollama', 'local', 'mock', 'codex_cli'])
const ERROR_CODES = new Set([
  'provider_configuration', 'image_preflight_rejected', 'image_capability_stale',
  'all_models_exhausted', 'provider_timeout', 'provider_unreachable', 'provider_quota_exhausted',
  'provider_rate_limited', 'provider_model_not_found', 'provider_auth_rejected',
  'provider_unavailable', 'provider_request_rejected', 'provider_stream', 'provider_transport', 'provider_api', 'provider_context_length_exceeded'
])
const KNOWN_TOOLS = new Set(['read','read_many','glob','grep','list_dir','file_stat','write','edit','file_delete','file_move','file_copy','bash','shell','git_status','git_diff','git_log','git_show','git_blame','git_commit','git_push','git_list_changed_files','tool_search','tool_describe','hive_delegate_agent','hive_register_role','goal_create','goal_verify','github_fetch','github_search','archive_list','archive_create','sqlite_inspect','sqlite_schema','sqlite_query'])
// Only exact known public catalog slugs are shared across reports. User-named
// models and nonstandard tools/routes remain per-archive pseudonyms.
const KNOWN_MODELS = new Set(['qwen/qwen4-35b','deepseek-flash','deepseek-flash-cheap:free','gpt-6.3-astra','glm-5.3-flash:free'])
const KNOWN_ROUTES = new Set(['hive','hive_fallback','codex_cli','local','cloud'])
const EFFORTS = new Set(['none','minimal','low','medium','high','xhigh','max','ultra'])
const TOOL_FAILURES = new Set(['not_found','invalid_input','denied_policy','denied_workspace_boundary','denied_user','denied_escalation','denied_project_rule','insufficient_rights','timeout','non_zero_exit','execution'])
const TERMINAL = new Set(['started', 'completed', 'partial', 'budget_exhausted', 'failed', 'stopped', 'unknown'])
const USAGE_FIELDS = ['prompt_tokens', 'completion_tokens', 'total_tokens', 'cache_read_input_tokens',
  'cache_creation_input_tokens', 'thinking_tokens', 'billed_cost_nano_usd'] as const
type UsageField = typeof USAGE_FIELDS[number]
type Row = {
  timestamp_ms: number
  kind: 'model_request_finished' | 'tool_started' | 'tool_metric' | 'lifecycle' | 'route_observed' | 'codex_turn_started' | 'model_step_observed'
  request?: string | null
  model?: string | null
  route?: string | null
  provider?: string | null
  tool?: string | null
  duration_ms?: number | null
  ttft_ms?: number | null
  error_code?: string | null
  outcome?: 'success' | 'failure' | 'unknown'
  usage?: Record<UsageField, number | null>
  state?: string
  iteration?: number | null
  reasoning_effort?: string | null
  failure_kind?: string | null
  logical_turn?: true
}
type Run = { run: string; observed_start_ms: number; observed_end_ms: number; terminal_state: string | null; rows: Row[] }
type RunSummary = {
  provider_requests_observed: number
  codex_logical_turns_observed: number
  provider_successes: number
  provider_failures: number
  tool_starts_observed: number
  tool_results_observed: number
  tool_successes: number
  tool_failures: number
  usage: Record<UsageField, { observed_requests: number; sum: number | null }>
}
function summarize(rows: Row[]): RunSummary {
  const requests = rows.filter(row => row.kind === 'model_request_finished')
  const tools = rows.filter(row => row.kind === 'tool_metric')
  const usage = Object.fromEntries(USAGE_FIELDS.map(field => {
    const values = requests.flatMap(row => { const value = row.usage?.[field]; return typeof value === 'number' ? [value] : [] })
    const sum = values.reduce((total, value) => total + value, 0)
    return [field, { observed_requests: values.length, sum: values.length && Number.isSafeInteger(sum) ? sum : null }]
  })) as RunSummary['usage']
  return {
    provider_requests_observed: requests.length,
    codex_logical_turns_observed: rows.filter(row => row.kind === 'codex_turn_started').length,
    provider_successes: requests.filter(row => row.outcome === 'success').length,
    provider_failures: requests.filter(row => row.outcome === 'failure').length,
    tool_starts_observed: rows.filter(row => row.kind === 'tool_started').length,
    tool_results_observed: tools.length,
    tool_successes: tools.filter(row => row.outcome === 'success').length,
    tool_failures: tools.filter(row => row.outcome === 'failure').length,
    usage
  }
}
type Coverage = { files_read: number; bytes_read: number; truncated_segments: number; unreadable_segments: number; malformed_lines: number; missing_days: number; row_limit_reached: boolean; byte_limit_reached: boolean }

function object(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? value as Record<string, unknown> : null
}
function integer(value: unknown): number | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : null
}
function id(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 && value.length <= 256 ? value : null
}
function aliaser(prefix: string): (value: unknown) => string | null {
  const aliases = new Map<string, string>()
  return (value) => {
    const key = id(value)
    if (!key) return null
    if (!aliases.has(key)) aliases.set(key, `${prefix}-${aliases.size + 1}`)
    return aliases.get(key) ?? null
  }
}

/** Positive projection of actual Core trace records. No arbitrary strings or arrays are copied; only known public names
 * are retained, otherwise model/tool/route names are archive aliases. */
class Projection {
  private readonly runs = new Map<string, Run>()
  private readonly modelAlias = aliaser('model')
  private readonly model = (value: unknown) => typeof value === 'string' && KNOWN_MODELS.has(value) ? value : this.modelAlias(value)
  private readonly routeAlias = aliaser('route')
  private readonly route = (value: unknown) => typeof value === 'string' && KNOWN_ROUTES.has(value) ? value : this.routeAlias(value)
  private readonly toolAlias = aliaser('tool')
  private readonly tool = (value: unknown) => typeof value === 'string' && KNOWN_TOOLS.has(value) ? value : this.toolAlias(value)
  private readonly request = aliaser('request')
  private count = 0

  constructor(private readonly from: number, private readonly until: number) {}

  add(line: string): 'ignored' | 'malformed' | 'limit' | 'added' {
    let source: Record<string, unknown> | null
    try { source = object(JSON.parse(line)) } catch { return 'malformed' }
    const timestamp = integer(source?.timestamp_ms)
    if (timestamp === null || timestamp < this.from || timestamp > this.until) return 'ignored'
    const fields = object(source?.fields)
    const task = id(fields?.task_id)
    if (!fields || !task || !/^[A-Za-z0-9_.:-]{1,256}$/.test(task) || /redacted/i.test(task)) return 'ignored'
    const event = source?.event
    if (!['model.request.finished', 'tool.started', 'diagnostic.tool_metric', 'diagnostic.run.lifecycle', 'routing.attempt_trace', 'hive_codex.turn.started', 'model.request'].includes(String(event))) return 'ignored'
    if (this.count >= MAX_ROWS) return 'limit'
    let row: Row
    if (event === 'model.request.finished') {
      const usage = object(fields.usage)
      const error = fields.error_code
      row = {
        timestamp_ms: timestamp, kind: 'model_request_finished', request: this.request(fields.request_id),
        model: this.model(fields.requested_model), route: this.route(fields.selected_route),
        duration_ms: integer(fields.duration_ms), ttft_ms: integer(fields.ttft_ms),
        reasoning_effort: typeof fields.reasoning_effort === 'string' && EFFORTS.has(fields.reasoning_effort) ? fields.reasoning_effort : null,
        outcome: error === null ? 'success' : typeof error === 'string' && error.length > 0 ? 'failure' : 'unknown',
        error_code: typeof error === 'string' && ERROR_CODES.has(error) ? error : null,
        usage: Object.fromEntries(USAGE_FIELDS.map(key => [key, integer(usage?.[key])])) as Record<UsageField, number | null>
      }
    } else if (event === 'model.request') {
      // Core's planned model step is not a physical provider request; record
      // it independently instead of guessing that it matches a retry.
      row = { timestamp_ms: timestamp, kind: 'model_step_observed', model: this.model(fields.model) }
    } else if (event === 'tool.started') {
      row = { timestamp_ms: timestamp, kind: 'tool_started', tool: this.tool(fields.tool_name) }
    } else if (event === 'diagnostic.tool_metric') {
      row = { timestamp_ms: timestamp, kind: 'tool_metric', tool: this.tool(fields.tool_name),
        iteration: integer(fields.iteration), failure_kind: typeof fields.failure_kind === 'string' && TOOL_FAILURES.has(fields.failure_kind) ? fields.failure_kind : null, outcome: fields.ok === true ? 'success' : fields.ok === false ? 'failure' : 'unknown' }
    } else if (event === 'diagnostic.run.lifecycle') {
      if (typeof fields.state !== 'string' || !TERMINAL.has(fields.state)) return 'ignored'
      row = { timestamp_ms: timestamp, kind: 'lifecycle', state: fields.state }
    } else if (event === 'hive_codex.turn.started') {
      if (fields.logical_turn !== true) return 'ignored'
      row = { timestamp_ms: timestamp, kind: 'codex_turn_started', model: this.model(fields.model), provider: 'codex_cli', route: 'codex_cli', logical_turn: true }
    } else {
      row = { timestamp_ms: timestamp, kind: 'route_observed', route: this.route(fields.selected_route),
        provider: typeof fields.provider === 'string' && PROVIDERS.has(fields.provider) ? fields.provider : null }
    }
    let run = this.runs.get(task)
    if (!run) {
      run = { run: `run-${this.runs.size + 1}`, observed_start_ms: timestamp, observed_end_ms: timestamp, terminal_state: null, rows: [] }
      this.runs.set(task, run)
    }
    run.rows.push(row)
    run.observed_start_ms = Math.min(run.observed_start_ms, timestamp)
    run.observed_end_ms = Math.max(run.observed_end_ms, timestamp)
    this.count++
    return 'added'
  }

  finish(): Array<Run & { summary: RunSummary }> {
    return [...this.runs.values()].map(run => {
      run.rows.sort((a, b) => a.timestamp_ms - b.timestamp_ms)
      const lifecycle = run.rows.filter(row => row.kind === 'lifecycle')
      const latestLifecycle = lifecycle.at(-1)
      // Ambiguous same-millisecond lifecycle order is not guessed.
      const states = new Set(lifecycle.filter(row => row.timestamp_ms === latestLifecycle?.timestamp_ms).map(row => row.state))
      run.terminal_state = states.size === 1 && latestLifecycle?.state && !['started', 'unknown'].includes(latestLifecycle.state) ? latestLifecycle.state : null
      return { ...run, summary: summarize(run.rows) }
    }).sort((a, b) => b.observed_end_ms - a.observed_end_ms)
  }
}

/** Reuses Core's dated logs, even without a chat or a Core connection.
 * The reader is bounded and returns only a derived projection. */
export async function collectRunHistory(logsDirectory: string, hours: DiagnosticHours, now = Date.now()) {
  const from = now - hours * 3_600_000
  const coverage: Coverage = { files_read: 0, bytes_read: 0, truncated_segments: 0, unreadable_segments: 0,
    malformed_lines: 0, missing_days: 0, row_limit_reached: false, byte_limit_reached: false }
  const projection = new Projection(from, now)
  let root: string | null = null
  try { root = await realpath(logsDirectory) } catch { /* missing logs are reported */ }
  for (let day = Math.floor(now / DAY) * DAY; day >= Math.floor(from / DAY) * DAY; day -= DAY) {
    if (coverage.byte_limit_reached || coverage.row_limit_reached) break
    const relative = new Date(day).toISOString().slice(0, 10)
    if (!root) { coverage.missing_days++; continue }
    const folder = join(root, relative)
    try {
      if (!(await lstat(folder)).isDirectory() || resolve(await realpath(folder)) !== resolve(folder)) {
        coverage.unreadable_segments++; continue
      }
    } catch { coverage.missing_days++; continue }
    let found = false
    // Actual Core rotation is stem + suffixes 1..8 (newest first).
    for (let segment = 8; segment >= 0; segment--) {
      const file = join(folder, segment === 0 ? 'model-trace.jsonl' : `model-trace.${segment}.jsonl`)
      try {
        const metadata = await lstat(file)
        found = true
        if (!metadata.isFile() || dirname(await realpath(file)) !== folder || resolve(await realpath(file)) !== resolve(file)) {
          coverage.unreadable_segments++; continue
        }
        const budget = MAX_TOTAL_BYTES - coverage.bytes_read
        if (budget <= 0) { coverage.byte_limit_reached = true; break }
        const handle = await open(file, 'r')
        try {
          const info = await handle.stat()
          if (!info.isFile()) { coverage.unreadable_segments++; continue }
          const length = Math.min(info.size, MAX_SEGMENT_BYTES, budget)
          const offset = info.size - length
          if (offset > 0) coverage.truncated_segments++
          const buffer = Buffer.alloc(length)
          let read = 0
          while (read < length) {
            const result = await handle.read(buffer, read, length - read, offset + read)
            if (result.bytesRead === 0) break
            read += result.bytesRead
          }
          coverage.files_read++
          coverage.bytes_read += read
          const lines = buffer.subarray(0, read).toString('utf8').split(/\r?\n/)
          if (offset > 0) lines.shift()
          // Concurrent final append may be incomplete; never infer a complete event.
          if (lines.at(-1) !== '') { lines.pop(); coverage.malformed_lines++ }
          for (const line of lines.reverse()) {
            if (!line) continue
            const result = projection.add(line)
            if (result === 'malformed') coverage.malformed_lines++
            if (result === 'limit') { coverage.row_limit_reached = true; break }
          }
        } finally { await handle.close() }
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== 'ENOENT') coverage.unreadable_segments++
      }
      if (coverage.row_limit_reached) break
    }
    if (!found) coverage.missing_days++
  }
  return {
    schema: 'evohime-run-history-v1', from_ms: from, until_ms: now, hours,
    retention_days: 14, coverage, scope: 'observed_local_core_trace_only',
    raw_values_included: false, runs: projection.finish()
  }
}
