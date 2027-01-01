import { describe, expect, it } from 'vitest'

import { hiveAutoApplyBlocker, hiveSnapshotHasNoActiveWork } from '../src/main/hive-auto-apply'

function idleDaemonSnapshot(): Record<string, unknown> {
  return {
    schema_version: 9,
    queen: { status: 'idle', name: 'EvoHime', reason: '', wake_at_ms: null },
    metrics: { total_agents_online: 0, active_tasks: 0, tasks_today: 0, average_task_time_sec: 0, efficiency_percent: 0 },
    task_flow: { processing: 0, analyzing: 0, generating_plan: 0 },
    active_agents: [],
    projects: [],
    proactive_evolution_enabled: false,
    autonomous_admission_paused: false
  }
}

describe('fresh Hive daemon update gate', () => {
  it('accepts an actual empty idle snapshot with autonomous admission disabled', () => {
    expect(hiveSnapshotHasNoActiveWork(idleDaemonSnapshot())).toBe(true)
  })

  it.each([
    ['a live Queen root', (s: Record<string, unknown>) => { s.queen = { status: 'active' } }],
    ['a live child agent', (s: Record<string, unknown>) => { s.active_agents = [{ id: 'child', depth: 1, current_action: 'running' }] }],
    ['an in-flight task counter', (s: Record<string, unknown>) => { s.metrics = { active_tasks: 1 } }],
    ['a project with an active agent', (s: Record<string, unknown>) => { s.projects = [{ active_agents_count: 1, attention_count: 0 }] }],
    ['open autonomous admission', (s: Record<string, unknown>) => { s.proactive_evolution_enabled = true }]
  ])('blocks when the snapshot reports %s', (_label, change) => {
    const snapshot = idleDaemonSnapshot()
    change(snapshot)
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(false)
  })

  it('allows only safely stopped autonomy; a drain is not delivery proof', () => {
    const snapshot = idleDaemonSnapshot()
    snapshot.proactive_evolution_enabled = true
    snapshot.autonomous_admission_paused = true
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(false)
    snapshot.proactive_evolution_enabled = false
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(false)
    snapshot.autonomous_admission_paused = false
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(true)
  })

  it('accepts projects omitted by schema 9 only as the valid empty project set', () => {
    const snapshot = idleDaemonSnapshot()
    delete snapshot.projects
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(true)
    snapshot.schema_version = 8
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(false)
    snapshot.schema_version = 9
    snapshot.projects = null
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(false)
    expect(hiveSnapshotHasNoActiveWork(null)).toBe(false)
  })

  it('identifies the exact Hive blocker without exposing private projection data', () => {
    const cases: Array<[Record<string, unknown>, string]> = [
      [{ schema_version: 8 }, 'hive_schema_mismatch'],
      [{ projects: null }, 'hive_snapshot_invalid'],
      [{ queen: { status: 'active', name: 'PRIVATE-PROJECT' } }, 'hive_queen_not_idle'],
      [{ metrics: { active_tasks: 1 } }, 'hive_task_or_agent_active'],
      [{ proactive_evolution_enabled: null }, 'hive_autonomy_unknown'],
      [{ proactive_evolution_enabled: true }, 'hive_autonomy_enabled'],
      [{ autonomous_admission_paused: true }, 'hive_admission_paused'],
      [{ projects: [{ name: 'PRIVATE-PROJECT' }] }, 'hive_project_activity_unknown'],
      [{ projects: [{ active_agents_count: 2, name: 'PRIVATE-PROJECT' }] }, 'hive_project_agent_active']
    ]
    for (const [overrides, expected] of cases) {
      const snapshot = { ...idleDaemonSnapshot(), ...overrides }
      expect(hiveAutoApplyBlocker(snapshot)).toBe(expected)
      expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(false)
    }
    expect(hiveAutoApplyBlocker(idleDaemonSnapshot())).toBeNull()
  })

  it('does not mistake accumulated terminal attention history for an in-flight delivery', () => {
    const snapshot = idleDaemonSnapshot()
    snapshot.projects = [{ active_agents_count: 0, attention_count: 14 }]
    expect(hiveSnapshotHasNoActiveWork(snapshot)).toBe(true)
  })
})
