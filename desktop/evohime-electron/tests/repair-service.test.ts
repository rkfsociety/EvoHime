import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'

import { describe, expect, it } from 'vitest'

import { RepairService, type RepairServiceOptions } from '../src/main/repair-service'

let eventSequence = 0
function event(error: string) {
  const sequenceId = ++eventSequence
  return {
    sequenceId,
    taskId: `task-${sequenceId}`,
    eventType: 'task.failed',
    payload: JSON.stringify({ error }),
    executionEvent: null
  }
}

function makeService(
  directory: string,
  overrides: Partial<Pick<RepairServiceOptions, 'startTask' | 'readRemoteHead' | 'syncCheckout' | 'runCommand'>> = {}
): RepairService {
  return new RepairService({
    filePath: join(directory, 'repair.json'),
    repairRoot: join(directory, 'repair'),
    config: {
      enabled: true,
      repositoryUrl: 'https://github.com/rkfsociety/EvoHime.git',
      branch: 'main',
      launchPolicy: 'installer',
      checkIntervalMs: 1_800_000,
      requireGreenCommit: true,
      greenCommitDepth: 10,
      githubToken: null,
      sourceDirectory: join(directory, 'source'),
      stagingDirectory: join(directory, 'staging'),
      stateDirectory: join(directory, 'state'),
      installDirectory: join(directory, 'install')
    },
    startTask: overrides.startTask ?? (() => true),
    stopTask: () => true,
    emit: () => undefined,
    log: () => undefined,
    ...(overrides.readRemoteHead ? { readRemoteHead: overrides.readRemoteHead } : {}),
    ...(overrides.syncCheckout ? { syncCheckout: overrides.syncCheckout } : {}),
    ...(overrides.runCommand ? { runCommand: overrides.runCommand } : {})
  })
}

describe('RepairService', () => {
  it('distinguishes a missing idle snapshot from a malformed persisted snapshot', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const missing = makeService(directory)
      expect(missing.statusKnown).toBe(true)
      writeFileSync(join(directory, 'repair.json'), '{"phase":"idle"}')
      const malformed = makeService(directory)
      expect(malformed.statusKnown).toBe(false)
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('только после порога ошибок показывает кнопку repair', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      service.observe(event('tool failed: first'))
      service.observe(event('tool failed: second'))
      expect(service.status.phase).toBe('idle')
      service.observe(event('tool failed: third'))
      expect(service.status.phase).toBe('available')
      expect(service.status.errorCount).toBe(3)
      expect(service.status.repeatedPatterns).toBe(1)
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('сохраняет error digest между запусками main', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      service.observe(event('same failure'))
      service.observe(event('same failure'))
      service.observe(event('same failure'))
      expect(service.status.phase).toBe('available')
      expect(service.status.evidence?.at(-1)).toMatchObject({ phase: 'available', result: 'pending' })
      const reopened = makeService(directory)
      expect(reopened.status.errorCount).toBe(3)
      expect(reopened.status.phase).toBe('available')
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('не считает повторную доставку, replay и ошибки провайдера новыми сбоями', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      const failed = { ...event('ignored'), payload: JSON.stringify({ error_code: 'task_failed', source: 'core', operation: 'task.execute' }) }
      service.observe(failed)
      service.observe({ ...failed, sequenceId: failed.sequenceId + 100 })
      service.observe(event('historical'), false)
      service.observe({ ...event('provider'), payload: JSON.stringify({ error_code: 'provider_unavailable' }) })
      expect(service.status.errorCount).toBe(1)
      expect(service.status.summary).toBe('task_failed: core/task.execute')
      const reopened = makeService(directory)
      reopened.observe(failed)
      expect(reopened.status.errorCount).toBe(1)
      reopened.observe({ ...event('second'), payload: failed.payload })
      expect(reopened.status.repeatedPatterns).toBe(1)
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('сохраняет ожидание CI после перезапуска без повторного push', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      service.observe(event('failure'))
      const file = join(directory, 'repair.json')
      const state = JSON.parse(readFileSync(file, 'utf8'))
      state.phase = 'waiting_ci'
      state.ciState = 'pending'
      writeFileSync(file, JSON.stringify(state))
      const reopened = makeService(directory)
      expect(reopened.status.phase).toBe('waiting_ci')
      expect(reopened.status.ciState).toBe('pending')
      reopened.observe(event('unrelated failure'))
      expect(reopened.status.phase).toBe('waiting_ci')
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('переводит незавершённый run в recoverable failure после перезапуска main', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      service.observe(event('same failure'))
      service.observe(event('same failure'))
      service.observe(event('same failure'))
      const file = join(directory, 'repair.json')
      const state = JSON.parse(readFileSync(file, 'utf8'))
      state.phase = 'diagnosing'
      state.taskId = 'interrupted'
      writeFileSync(file, JSON.stringify(state))
      const reopened = makeService(directory)
      expect(reopened.status.phase).toBe('failed')
      expect(reopened.status.taskId).toBe('interrupted')
      expect(reopened.status.error).toContain('прерван')
      expect(reopened.status.evidence?.at(-1)).toMatchObject({ phase: 'diagnosing', result: 'failed' })
      const before = reopened.status.errorCount
      reopened.observe({ ...event('interrupted failure'), taskId: 'interrupted' })
      expect(reopened.status.errorCount).toBe(before)
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('recovers a completed interrupted diagnosis from journal without replaying mutations', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      service.observe(event('same failure'))
      const file = join(directory, 'repair.json')
      const state = JSON.parse(readFileSync(file, 'utf8'))
      state.phase = 'diagnosing'
      state.taskId = 'interrupted-diagnosis'
      state.workspacePath = directory
      writeFileSync(file, JSON.stringify(state))
      makeService(directory)
      let starts = 0
      const reopened = makeService(directory, {
        startTask: () => { starts += 1; return true },
        runCommand: async () => ({ code: 0, tail: [], raw: [], timedOut: false })
      })
      reopened.observe({ ...event(''), taskId: 'interrupted-diagnosis', eventType: 'task.completed', payload: '{}' }, false)
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      expect(reopened.status.phase).toBe('ready_to_commit')
      expect(reopened.status.error).toBeNull()
      expect(starts).toBe(0)
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('keeps recovery marker until interrupted diagnosis evidence is saved', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      makeService(directory).observe(event('same failure'))
      const file = join(directory, 'repair.json')
      const state = JSON.parse(readFileSync(file, 'utf8'))
      state.phase = 'diagnosing'
      state.taskId = 'interrupted-review'
      state.workspacePath = directory
      writeFileSync(file, JSON.stringify(state))
      let commands = 0
      const first = makeService(directory, {
        runCommand: async () => {
          commands += 1
          return { code: 1, tail: [], raw: [], timedOut: false }
        }
      })
      const completed = { ...event(''), taskId: 'interrupted-review', eventType: 'task.completed', payload: '{}' }
      first.observe(completed, false)
      first.observe(completed, false)
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      expect(commands).toBe(2)
      expect(first.status.phase).toBe('failed')
      expect(JSON.parse(readFileSync(file, 'utf8')).interruptedDiagnosisTaskId).toBe('interrupted-review')
      const reopened = makeService(directory, {
        runCommand: async () => ({ code: 0, tail: [], raw: [], timedOut: false })
      })
      reopened.observe(completed, false)
      await new Promise<void>((resolve) => setTimeout(resolve, 0))
      expect(reopened.status.phase).toBe('ready_to_commit')
      expect(JSON.parse(readFileSync(file, 'utf8')).interruptedDiagnosisTaskId).toBeNull()
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('не требует, чтобы выбранный workspace был репозиторием EvoHime', async () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      let startedWorkspace = ''
      let startedSelection: { provider: string; model: string } | null = null
      const service = makeService(directory, {
        startTask: (_taskId, workspacePath, _prompt, selection) => {
          startedWorkspace = workspacePath
          startedSelection = selection
          return true
        },
        readRemoteHead: async () => '0123456789abcdef0123456789abcdef01234567',
        syncCheckout: async () => '0123456789abcdef0123456789abcdef01234567',
        runCommand: async () => ({ code: 0, tail: [], raw: [], timedOut: false })
      })
      service.observe(event('same failure'))
      service.observe(event('same failure'))
      service.observe(event('same failure'))

      await service.start('C:\\Users\\roman\\Documents\\ordinary-project', {
        provider: 'codex_cli',
        model: 'gpt-5.6-sol'
      })

      expect(service.status.phase).toBe('diagnosing')
      expect(startedWorkspace).toContain('repair')
      expect(startedSelection).toEqual({ provider: 'codex_cli', model: 'gpt-5.6-sol' })
      expect(service.status.provider).toBe('codex_cli')
      expect(service.status.model).toBe('gpt-5.6-sol')
      expect(service.status.error).toBeNull()
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })
})

describe('Repair queue archive', () => {
  it('archives unmatched legacy counts without losing active diagnostics or replay keys', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      const failed = { ...event('private text'), payload: JSON.stringify({ error_code: 'internal_failure', source: 'core', operation: 'task.execute' }) }
      service.observe(failed)
      const file = join(directory, 'repair.json')
      const state = JSON.parse(readFileSync(file, 'utf8'))
      state.errorCount = 278
      state.phase = 'available'
      writeFileSync(file, JSON.stringify(state))
      const reopened = makeService(directory)
      expect(reopened.status.errorCount).toBe(1)
      expect(reopened.status.archivedErrorCount).toBe(277)
      expect(reopened.status.phase).toBe('idle')
      expect(reopened.status.failureRecords?.[0]?.code).toBe('internal_failure')
      reopened.observe(failed)
      expect(reopened.status.errorCount).toBe(1)
      expect(makeService(directory).status.archivedErrorCount).toBe(277)
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })

  it('keeps archive counts and dedupe across restart, captures new failures separately', () => {
    const directory = mkdtempSync(join(tmpdir(), 'evohime-repair-'))
    try {
      const service = makeService(directory)
      const failed = { ...event('private text'), payload: JSON.stringify({ error_code: 'internal_failure', source: 'core', operation: 'task.execute', error: 'PRIVATE' }) }
      service.observe({ ...event('external'), payload: JSON.stringify({ TaskFailed: { error_code: 'provider_rate_limited' } }) })
      expect(service.status.errorCount).toBe(0)
      service.observe(failed)
      expect(service.status.failureRecords?.[0]).toMatchObject({ code: 'internal_failure', source: 'core', operation: 'task.execute' })
      expect(JSON.stringify(service.status.failureRecords)).not.toContain('PRIVATE')
      service.archive()
      expect(service.status.errorCount).toBe(0)
      expect(service.status.archivedErrorCount).toBe(1)
      const reopened = makeService(directory)
      expect(reopened.status.failureArchives?.[0]?.count).toBe(1)
      reopened.observe(failed)
      expect(reopened.status.errorCount).toBe(0)
      reopened.observe({ ...event('new'), payload: failed.payload })
      expect(reopened.status.errorCount).toBe(1)
      expect(reopened.status.archivedErrorCount).toBe(1)
    } finally {
      rmSync(directory, { recursive: true, force: true })
    }
  })
})
