type JsonRecord = Record<string, unknown>

function record(value: unknown): JsonRecord | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? value as JsonRecord : null
}

function count(value: unknown): number | null {
  return typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 ? value : null
}

const HIVE_STATE_SCHEMA_VERSION = 9

/** Validates current root/child activity only; Core task and approval gates own delivery safety. */
export function hiveSnapshotHasNoActiveWork(snapshot: unknown): boolean {
  const root = record(snapshot)
  if (count(root?.['schema_version']) !== HIVE_STATE_SCHEMA_VERSION) return false
  const queen = record(root?.['queen'])
  const metrics = record(root?.['metrics'])
  const flow = record(root?.['task_flow'])
  const activeAgents = root?.['active_agents']
  const rawProjects = root?.['projects']
  const projects = rawProjects === undefined ? [] : rawProjects
  if (!root || !queen || !metrics || !flow || !Array.isArray(activeAgents) || !Array.isArray(projects)) return false
  if (queen['status'] !== 'idle') return false
  if (count(metrics['active_tasks']) !== 0 || count(flow['processing']) !== 0 || activeAgents.length !== 0) return false

  const proactiveEnabled = root['proactive_evolution_enabled']
  const admissionPaused = root['autonomous_admission_paused']
  if (typeof proactiveEnabled !== 'boolean' || typeof admissionPaused !== 'boolean') return false
  if (proactiveEnabled || admissionPaused) return false

  for (const value of projects) {
    const project = record(value)
    if (!project || count(project['active_agents_count']) === null) return false
    if ((project['active_agents_count'] as number) > 0) return false
  }
  return true
}
