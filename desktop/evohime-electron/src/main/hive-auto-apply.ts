type JsonRecord = Record<string, unknown>

function record(value: unknown): JsonRecord | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as JsonRecord : null
}

function count(value: unknown): number | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : null
}

const HIVE_STATE_SCHEMA_VERSION = 9

/** Fixed reasons only; never project names, paths, user prompts or raw state. */
export type HiveAutoApplyBlocker = 'hive_daemon_unavailable' | 'hive_schema_mismatch'
  | 'hive_snapshot_invalid' | 'hive_queen_not_idle' | 'hive_task_or_agent_active'
  | 'hive_autonomy_unknown' | 'hive_autonomy_enabled' | 'hive_admission_paused'
  | 'hive_project_activity_unknown' | 'hive_project_agent_active'

/** Projects a reason without relaxing any existing root/child/admission gate. */
export function hiveAutoApplyBlocker(snapshot: unknown): HiveAutoApplyBlocker | null {
  const root = record(snapshot)
  if (count(root?.['schema_version']) !== HIVE_STATE_SCHEMA_VERSION) return 'hive_schema_mismatch'
  const queen = record(root?.['queen'])
  const metrics = record(root?.['metrics'])
  const flow = record(root?.['task_flow'])
  const activeAgents = root?.['active_agents']
  const rawProjects = root?.['projects']
  const projects = rawProjects === undefined ? [] : rawProjects
  if (!root || !queen || !metrics || !flow || !Array.isArray(activeAgents) || !Array.isArray(projects)) return 'hive_snapshot_invalid'
  if (queen['status'] !== 'idle') return 'hive_queen_not_idle'
  if (count(metrics['active_tasks']) !== 0 || count(flow['processing']) !== 0 || activeAgents.length !== 0) return 'hive_task_or_agent_active'

  const proactiveEnabled = root['proactive_evolution_enabled']
  const admissionPaused = root['autonomous_admission_paused']
  if (typeof proactiveEnabled !== 'boolean' || typeof admissionPaused !== 'boolean') return 'hive_autonomy_unknown'
  if (proactiveEnabled) return 'hive_autonomy_enabled'
  if (admissionPaused) return 'hive_admission_paused'

  for (const value of projects) {
    const project = record(value)
    if (!project || count(project['active_agents_count']) === null) return 'hive_project_activity_unknown'
    if ((project['active_agents_count'] as number) > 0) return 'hive_project_agent_active'
  }
  return null
}

/** Validates current root/child activity only; Core task and approval gates own delivery safety. */
export function hiveSnapshotHasNoActiveWork(snapshot: unknown): boolean {
  return hiveAutoApplyBlocker(snapshot) === null
}
