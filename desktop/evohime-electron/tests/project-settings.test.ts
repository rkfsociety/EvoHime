import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { readProjectInstructions, saveProjectInstructions } from '../src/main/project-settings'
import { WorkspaceStore } from '../src/main/workspace-store'

describe('project settings', () => {
  it('creates a separate discoverable rule, protects stale edits and leaves AGENTS.md unchanged', () => {
    const root = mkdtempSync(join(tmpdir(), 'eva-project-'))
    try {
      writeFileSync(join(root, 'AGENTS.md'), 'Original rules')
      const before = readProjectInstructions(root)
      expect(before).toEqual({ instructions: '', revision: 'absent' })
      saveProjectInstructions(root, 'Use existing tests.', before.revision)
      const after = readProjectInstructions(root)
      expect(after.instructions).toBe('Use existing tests.')
      expect(readFileSync(join(root, '.evohime', 'rules', 'eva-ui-project-settings.md'), 'utf8')).toContain('activation: always')
      expect(() => saveProjectInstructions(root, 'Lost update', before.revision)).toThrow('rule_changed')
      expect(readFileSync(join(root, 'AGENTS.md'), 'utf8')).toBe('Original rules')
      saveProjectInstructions(root, '', after.revision)
      expect(readProjectInstructions(root).instructions).toBe('')
    } finally { rmSync(root, { recursive: true, force: true }) }
  })

  it('does not open or replace an unrelated file at the managed rule name', () => {
    const root = mkdtempSync(join(tmpdir(), 'eva-project-'))
    try {
      const dir = join(root, '.evohime', 'rules')
      mkdirSync(dir, { recursive: true })
      const target = join(dir, 'eva-ui-project-settings.md')
      writeFileSync(target, '# Existing rule')
      expect(() => readProjectInstructions(root)).toThrow('unmanaged_rule_file')
      expect(() => saveProjectInstructions(root, 'Replace', 'absent')).toThrow('unmanaged_rule_file')
      expect(readFileSync(target, 'utf8')).toBe('# Existing rule')
    } finally { rmSync(root, { recursive: true, force: true }) }
  })

  it('keeps name, project identity and permission mode after restarting and selecting', () => {
    const root = mkdtempSync(join(tmpdir(), 'eva-project-'))
    try {
      const project = 'C:\\work\\repo'
      const storePath = join(root, 'workspaces.json')
      const store = new WorkspaceStore(storePath)
      store.select(project)
      store.setPermissionMode(project, 'read_only')
      store.setName(project, 'Custom')
      const restarted = new WorkspaceStore(storePath)
      const state = restarted.select(project)
      expect(state.selected).toBe(project)
      expect(state.recent[0]).toMatchObject({ name: 'Custom', path: project, permissionMode: 'read_only' })
    } finally { rmSync(root, { recursive: true, force: true }) }
  })
})
