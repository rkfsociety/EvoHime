/**
 * Public issue projection of an exported trace. This is intentionally a
 * metadata allowlist, not a redacted copy of arbitrary conversation text.
 * Raw prompts, paths, output, arguments, identifiers and screenshots never
 * enter the issue body. The shell repeats this projection before publishing.
 */
export const TASK_ISSUE_REPOSITORY = 'rkfsociety/EvoHime'
export const MAX_TASK_ISSUE_TRACE_CHARS = 8 * 1024 * 1024
const MAX_ROWS = 12000
const MAX_TIMELINE = 100
type Outcome = 'failed' | 'partial' | 'budget_exhausted'
type RecordValue = Record<string, unknown>

export interface TaskIssueInput {
  readonly content: string
  readonly coreVersion?: string
  readonly uiVersion?: string
  readonly taskId?: string
}
export interface TaskIssueDraft {
  readonly title: string
  readonly body: string
}

const KNOWN_TOOLS = new Set([
  'read','read_many','grep','glob','list_dir','edit','write','bash','shell','run_script',
  'file_stat','mkdir','file_copy','file_move','file_delete','git_status','git_diff','git_log',
  'git_show','git_commit','git_push','git_list_changed_files','git_tag_list','git_remote_list',
  'tool_search','app_list','app_open','app_inspect','app_snapshot','app_control','local_observation',
  'memory_search','run_agent','goal_create','goal_update','browser_open','browser_search'
])
const KNOWN_ERRORS = new Set([
  'permission_denied','project_rule_denied','tool_iteration_limit','budget_exhausted',
  'context_limit_exceeded','timeout','cancelled','provider_rate_limited','provider_unavailable',
  'provider_error','policy_violation','invalid_input','not_found','task_failed','run_deadline_exceeded',
  'fallback_limit_reached','budget_unavailable','no_routes_configured','both_routes_unavailable'
])
function rec(value: unknown): RecordValue {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as RecordValue : {}
}
function safeNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) && value >= 0 && value <= 1e12 ? Math.round(value) : null
}
function asOutcome(value: unknown): Outcome | null {
  return value === 'failed' || value === 'partial' || value === 'budget_exhausted' ? value : null
}
function version(value: unknown): string {
  return typeof value === 'string' && /^\d{1,5}\.\d{1,5}\.\d{1,8}$/.test(value) ? value : 'unknown'
}
function modelLabel(value: unknown): string {
  if (typeof value !== 'string' || value.length > 80 || !/^[a-z0-9._:/@-]+$/i.test(value)) return 'unknown'
  if (/(?:sk[-_]|ghp_|gho_|github_pat_|authorization|password|token|secret)/i.test(value)) return 'unknown'
  // Custom names can carry user information; retain only known model families.
  if (!/^(?:gpt|openai[/.]|claude|anthropic[/.]|gemini|google[/.]|qwen|deepseek|kimi|moonshotai[/.]|glm|zai[/.]|mistral|llama|grok|xai[/.]|meta[/.])/i.test(value)) return 'custom/unknown'
  const base = value.split('@')[0] ?? 'unknown'
  if (/[A-Za-z0-9_-]{32,}/.test(base)) return 'custom/unknown'
  return base
}
function routeLabel(value: unknown): string {
  return typeof value === 'string' && ['literouter','rout','rout.my','default','ollama','openai','openai_compatible','local','cloud','codex_cli','hive'].includes(value) ? value : 'unknown'
}
function eventKind(value: unknown): string {
  return typeof value === 'string' ? value.replace(/\./g, '_') : ''
}
function safeTool(value: unknown): string {
  return typeof value === 'string' && KNOWN_TOOLS.has(value) ? value : 'other'
}
function safeError(value: unknown): string {
  return typeof value === 'string' && KNOWN_ERRORS.has(value) ? value : 'other'
}
function payloadOf(row: RecordValue): RecordValue {
  const payload = rec(row.payload)
  const keys = Object.keys(payload)
  // Core legacy envelopes have a single typed wrapper.
  return keys.length === 1 && keys[0] !== undefined && typeof payload[keys[0]] === 'object'
    ? rec(payload[keys[0]]) : payload
}

export function buildTaskIssueDraft(input: TaskIssueInput): TaskIssueDraft | null {
  if (typeof input.content !== 'string' || input.content.length === 0 || input.content.length > MAX_TASK_ISSUE_TRACE_CHARS) return null
  const lines = input.content.split('\n').filter(Boolean)
  if (lines.length < 2 || lines.length > MAX_ROWS) return null
  let parsed: RecordValue[]
  try { parsed = lines.map(line => rec(JSON.parse(line))) } catch { return null }
  const header = parsed[0]
  if (!header || header.kind !== 'export_summary') return null
  const states = rec(header.taskStates)
  const candidates = Object.keys(states).filter(id => asOutcome(states[id]) !== null)
  if (candidates.length === 0) return null
  const candidateSet = new Set(candidates)
  // Select the most recent failed/incomplete task by observed chronological row.
  let task = typeof input.taskId === 'string' && candidateSet.has(input.taskId) ? input.taskId : null
  if (input.taskId !== undefined && task === null) return null
  if (task === null) {
    const order = parsed.filter(row => typeof row.taskId === 'string' && candidateSet.has(row.taskId))
      .filter(row => row.source === 'conversation')
    const last = order.at(-1)
    task = typeof last?.taskId === 'string' ? last.taskId : candidates.at(-1) ?? null
  }
  if (task === null) return null
  const outcome = asOutcome(states[task])
  if (outcome === null) return null
  const scoped = parsed.filter(row => row.taskId === task)
  const durable = scoped.filter(row => row.source === 'conversation')
  const rows = durable.length > 0 ? durable : scoped.filter(row => row.source === 'runtime')
  if (rows.length === 0) return null
  const normalized = [...rows].sort((a,b) => (safeNumber(a.sequence) ?? 0) - (safeNumber(b.sequence) ?? 0))
  const timeline: string[] = []
  const counts = new Map<string,number>()
  let model = 'unknown', route = 'unknown', requests = 0, responses = 0, toolCalls = 0
  let inputTokens = 0, outputTokens = 0, measuredResponses = 0, cachedTokens = 0, measuredCache = 0
  let first: number | null = null, last: number | null = null
  const increment = (key: string) => counts.set(key, (counts.get(key) ?? 0) + 1)
  for (const row of normalized) {
    const kind = eventKind(row.kind)
    const p = payloadOf(row)
    const time = typeof row.timestampMs === 'number' && Number.isFinite(row.timestampMs) && row.timestampMs >= 0 && row.timestampMs <= 1e15 ? row.timestampMs : null
    if (time !== null) { first = first === null ? time : Math.min(first,time); last = last === null ? time : Math.max(last,time) }
    const seconds = time === null || first === null ? '' : `+${Math.round((time-first)/1000)}s `
    if (kind === 'model_trace') {
      if (p.phase === 'request') { requests += 1; model = modelLabel(p.model); route = routeLabel(p.route); timeline.push(`${seconds}model request`) }
      if (p.phase === 'response') {
        responses += 1
        const i = safeNumber(p.input_tokens), o = safeNumber(p.output_tokens)
        if (i !== null && o !== null) { inputTokens += i; outputTokens += o; measuredResponses += 1 }
        timeline.push(`${seconds}model response${i !== null && o !== null ? ` (${i} in / ${o} out)` : ''}`)
      }
    } else if (kind === 'usage_snapshot' && p.purpose === 'primary_reasoning') {
      const cache = safeNumber(p.cached_input_tokens)
      if (cache !== null) { cachedTokens += cache; measuredCache += 1 }
    } else if (kind === 'tool_started') {
      const tool = safeTool(p.tool_name)
      toolCalls += 1
      increment(`tool:${tool}`)
      timeline.push(`${seconds}tool started: ${tool}`)
    } else if (kind === 'tool_output') {
      const tool = safeTool(p.tool_name)
      // Classify known failure envelopes, but never serialize the output.
      const content = typeof p.output === 'string' ? p.output : ''
      const result = content.startsWith('Этот диапазон файла') ? 'repeat-read pointer'
        : content.startsWith('project rule denied') ? 'project rule denied'
        : content.startsWith('tool execution failed') ? 'tool execution failed'
        : content.startsWith('resource not found') ? 'resource not found' : 'output'
      if (result !== 'output') increment(result)
      timeline.push(`${seconds}tool result: ${tool} (${result})`)
    } else if (kind === 'task_failed') {
      timeline.push(`${seconds}task failed: ${safeError(p.error_code)}`)
    } else if (kind === 'task_completed') {
      timeline.push(`${seconds}task completed: ${outcome}`)
    } else if (kind === 'task_started') {
      timeline.push(`${seconds}task started`)
    }
  }
  const title = `[trace] EvoHime task ${outcome} — Core ${version(input.coreVersion)}`
  const body = [
    '<!-- evohime-public-task-trace-v1 -->',
    '## Task failure / Незавершённая задача',
    '',
    `- Outcome: **${outcome}**`,
    `- Core: ${version(input.coreVersion)}; UI: ${version(input.uiVersion)}`,
    `- Model: ${model}; route: ${route}`,
    `- Evidence: ${durable.length > 0 ? 'durable conversation projection' : 'runtime event projection'}; ${rows.length} scoped events`,
    `- Duration: ${first !== null && last !== null ? Math.round((last - first) / 1000) + ' s' : 'unknown'}`,
    `- Requests: ${requests}; responses: ${responses}; tool calls: ${toolCalls}`,
    `- Measured model tokens: ${measuredResponses ? `${inputTokens} input + ${outputTokens} output (${measuredResponses}/${responses} responses)` : 'unknown'}`,
    `- Cache: ${measuredCache ? `${cachedTokens} input (${measuredCache} reported responses)` : 'unknown'}`,
    '',
    '### Tool counts and observed failures',
    '',
    ...([...counts].sort((a,b) => b[1]-a[1]).map(([key,value]) => `- ${key}: ${value}`)),
    '',
    `<details><summary>Sanitized trace timeline (last ${Math.min(MAX_TIMELINE,timeline.length)} of ${timeline.length})</summary>`,
    '', '~~~text', ...timeline.slice(-MAX_TIMELINE), '~~~', '', '</details>', '',
    'Metadata only; raw messages, tool arguments/results, files, paths, credentials, IDs and screenshots are excluded. Outcome and counts are observations, not proof of task success.'
  ].join('\n')
  return { title, body }
}
