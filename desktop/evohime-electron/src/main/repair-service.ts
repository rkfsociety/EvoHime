import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { createHash, randomUUID } from 'node:crypto'

import type { ChatProviderMode, CoreEvent } from '@shared/api'
import type { RepairEvidenceEntry, RepairFailureGroup, RepairFailureRecord, RepairPhase, RepairStatus, RepairTestResult } from '@shared/api'

import type { ShellLog } from './diagnostics/logger'
import { isExternalOrUserFailure } from './diagnostics/support-bundle'
import { githubApiBase, readCommitState } from './update/commit-status'
import { resolveGithubToken } from './update/github-token'
import type { UpdateConfig } from './update/config'
import { readRemoteHead, syncCheckout } from './update/source-checkout'
import { describeFailure, runCommand } from './update/run-command'

const ERROR_THRESHOLD = 3
const MAX_SUMMARY_CHARS = 240
const MAX_FAILURE_KEYS = 4096
const MAX_FAILURE_PATTERNS = 64
const MAX_FAILURE_RECORDS = 256
const MAX_FAILURE_ARCHIVES = 8

type StoredRepairStatus = RepairStatus & {
  readonly failureKeys?: readonly string[]
  readonly failurePatterns?: readonly (readonly [string, number])[]
  readonly interruptedDiagnosisTaskId?: string | null
}

export interface RepairServiceOptions {
  readonly filePath: string
  readonly repairRoot: string
  readonly config: UpdateConfig
  readonly startTask: (taskId: string, workspacePath: string, prompt: string, selection: RepairModelSelection) => boolean
  readonly stopTask: (taskId: string) => boolean
  readonly emit: (status: RepairStatus) => void
  readonly log: ShellLog
  readonly coreVersion?: () => string | null
  readonly fetch?: typeof globalThis.fetch
  readonly readRemoteHead?: typeof readRemoteHead
  readonly syncCheckout?: typeof syncCheckout
  readonly runCommand?: typeof runCommand
}

export interface RepairModelSelection {
  readonly provider: ChatProviderMode
  readonly model: string
}

type RepairOperation = 'diagnose' | 'commit' | 'push'

export class RepairService {
  private current: RepairStatus
  private currentStatusKnown: boolean
  private operation: RepairOperation | null = null
  private interruptedDiagnosisTaskId: string | null = null
  private inspectingTaskId: string | null = null
  private readonly errorPatterns = new Map<string, number>()
  private readonly failureKeys = new Set<string>()

  constructor(private readonly options: RepairServiceOptions) {
    const loaded = readStatus(options.filePath)
    const { failureKeys, failurePatterns, interruptedDiagnosisTaskId, statusKnown: _statusKnown, ...status } = loaded
    this.currentStatusKnown = loaded.statusKnown
    this.current = status
    if (status.phase === 'failed' && interruptedDiagnosisTaskId && interruptedDiagnosisTaskId === status.taskId) {
      this.interruptedDiagnosisTaskId = interruptedDiagnosisTaskId
    }
    for (const key of Array.isArray(failureKeys) ? failureKeys.slice(-MAX_FAILURE_KEYS) : []) {
      if (typeof key === 'string' && /^[a-f0-9]{64}$/.test(key)) this.failureKeys.add(key)
    }
    for (const entry of Array.isArray(failurePatterns) ? failurePatterns.slice(-MAX_FAILURE_PATTERNS) : []) {
      if (Array.isArray(entry) && typeof entry[0] === 'string' && Number.isSafeInteger(entry[1]) && entry[1] > 0) {
        this.errorPatterns.set(entry[0].slice(0, 80), entry[1])
      }
    }
    this.current = {
      ...this.current,
      failureGroups: this.groups(),
      failureRecords: (this.current.failureRecords ?? []).slice(-MAX_FAILURE_RECORDS),
      failureArchives: (this.current.failureArchives ?? []).slice(-MAX_FAILURE_ARCHIVES)
    }
    // Older versions persisted an aggregate counter without actionable groups.
    // Preserve that unmatched count as an archive (not as a successful repair).
    // Do not change the queue during an active or reviewable repair run.
    if (['idle', 'available', 'failed', 'cancelled'].includes(this.current.phase)) {
      const groupedCount = [...this.errorPatterns.values()].reduce((sum, count) => sum + count, 0)
      const unclassified = Math.max(0, this.current.errorCount - groupedCount)
      if (unclassified > 0) {
        this.current = {
          ...this.current,
          errorCount: this.current.errorCount - unclassified,
          phase: this.current.phase === 'available' && groupedCount < ERROR_THRESHOLD ? 'idle' : this.current.phase,
          failureArchives: [...(this.current.failureArchives ?? []), {
            atMs: Date.now(), count: unclassified, groups: [], records: []
          }].slice(-MAX_FAILURE_ARCHIVES),
          archivedErrorCount: (this.current.archivedErrorCount ?? 0) + unclassified
        }
        this.persist()
      }
    }
    // An interrupted mutation still needs explicit review; polling CI is read-only.
    if (['preparing', 'diagnosing', 'committing', 'pushing'].includes(this.current.phase)) {
      const previous = this.current
      const atMs = Date.now()
      this.interruptedDiagnosisTaskId = previous.phase === 'diagnosing' ? previous.taskId : null
      this.current = {
        ...previous,
        phase: 'failed',
        error: 'Предыдущий repair-run прерван закрытием Евы; изменения сохранены для проверки. Повторный commit или push не выполняется автоматически.',
        summary: 'Предыдущий repair-run был прерван.',
        updatedAtMs: atMs,
        evidence: [...(previous.evidence ?? []), {
          phase: previous.phase, atMs, result: 'failed' as const,
          commit: previous.commit, ciState: previous.ciState, detail: 'Работа прервана; результат требует проверки.'
        }].slice(-64)
      }
      this.persist()
    }
  }

  get status(): RepairStatus {
    return this.current
  }

  get statusKnown(): boolean {
    return this.currentStatusKnown
  }

  observe(event: CoreEvent, isLive = true, recentEvents?: readonly CoreEvent[]): void {
    const isRepairTask = !!this.current.taskId && event.taskId === this.current.taskId
    const isRepairDescendant = !!this.current.taskId && event.taskId.startsWith(`${this.current.taskId}:role-`)
    if (event.eventType === 'task.failed' && isLive && !isRepairTask && !isRepairDescendant &&
        event.taskId && !isExternalOrUserFailure({ ...event, payload: JSON.stringify(failureBody(event.payload)) }, recentEvents) &&
        !isExternalOrUserFailure(event)) {
      const key = createHash('sha256').update(event.taskId).digest('hex')
      if (!this.failureKeys.has(key)) {
        this.failureKeys.add(key)
        if (this.failureKeys.size > MAX_FAILURE_KEYS) {
          const oldest = this.failureKeys.values().next().value
          if (oldest !== undefined) this.failureKeys.delete(oldest)
        }
        const summary = extractError(event.payload)
        const diagnostic = failureDiagnostic(event.payload)
        const pattern = diagnostic.code === 'unknown'
          ? (summary.split(':').at(0) ?? '').trim().slice(0, 80) || 'unknown'
          : [diagnostic.code, diagnostic.source, diagnostic.operation].join(':').slice(0, 80)
        if (!this.errorPatterns.has(pattern) && this.errorPatterns.size >= MAX_FAILURE_PATTERNS) {
          const oldest = this.errorPatterns.keys().next().value
          if (oldest !== undefined) this.errorPatterns.delete(oldest)
        }
        this.errorPatterns.set(pattern, (this.errorPatterns.get(pattern) ?? 0) + 1)
        const nextCount = this.current.errorCount + 1
        const idle = this.current.phase === 'idle' || this.current.phase === 'available'
        this.set({
          errorCount: nextCount,
          failureGroups: this.groups(),
          failureRecords: [...(this.current.failureRecords ?? []), {
            ...diagnostic, atMs: event.timestampMs ?? Date.now(),
            taskDigest: key.slice(0, 16), sequence: event.sequenceId,
            coreVersion: diagnosticToken(this.options.coreVersion?.()) ?? 'unknown'
          }].slice(-MAX_FAILURE_RECORDS),
          repeatedPatterns: [...this.errorPatterns.values()].filter((count) => count > 1).length,
          ...(idle ? { summary, phase: nextCount >= ERROR_THRESHOLD ? 'available' : 'idle' } : {})
        })
      }
    }

    if (isRepairTask && this.interruptedDiagnosisTaskId === event.taskId &&
        (event.eventType === 'task.completed' || event.eventType === 'task.failed' || event.eventType === 'task.stopped' || event.eventType === 'task.cancelled')) {
      if (event.eventType === 'task.completed') {
        void this.inspectEvidence(extractTests(event.payload))
      } else {
        this.interruptedDiagnosisTaskId = null
        this.set({ phase: 'failed', error: event.eventType === 'task.failed' ? extractError(event.payload) : 'Прерванная диагностика остановлена.' })
      }
      return
    }
    if (!isRepairTask || !this.operation) return
    if (event.eventType === 'task.completed') {
      if (this.operation === 'diagnose') {
        this.interruptedDiagnosisTaskId = event.taskId
        this.persist()
        void this.inspectEvidence(extractTests(event.payload))
      }
      if (this.operation === 'commit') this.set({ phase: 'ready_to_push', summary: 'Commit создан. Push требует отдельного подтверждения.' })
      if (this.operation === 'push') this.set({ phase: 'waiting_ci', summary: 'Push завершён. Ожидаю GitHub Actions.', ciState: 'pending' })
      this.operation = null
    } else if (event.eventType === 'task.failed') {
      this.set({ phase: 'failed', error: extractError(event.payload) })
      this.operation = null
    }
  }

  /** Archives pending candidates without marking them fixed or forgetting replay digests. */
  archive(): RepairStatus {
    if (this.inspectingTaskId !== null || !['idle', 'available', 'failed', 'cancelled', 'ready_to_update'].includes(this.current.phase) || this.current.errorCount === 0) return this.current
    const count = this.current.errorCount
    const batch = { atMs: Date.now(), count, groups: this.groups(), records: this.current.failureRecords ?? [] }
    this.errorPatterns.clear()
    this.interruptedDiagnosisTaskId = null
    return this.set({
      phase: 'idle', errorCount: 0, repeatedPatterns: 0, failureGroups: [], failureRecords: [],
      failureArchives: [...(this.current.failureArchives ?? []), batch].slice(-MAX_FAILURE_ARCHIVES),
      archivedErrorCount: (this.current.archivedErrorCount ?? 0) + count,
      summary: 'Очередь перенесена в архив. Новые ошибки будут учитываться отдельно.',
      error: null, taskId: null
    })
  }

  private groups(): RepairFailureGroup[] {
    return [...this.errorPatterns.entries()].map(([pattern, count]) => ({
      fingerprint: createHash('sha256').update(pattern).digest('hex').slice(0, 16),
      code: diagnosticToken(pattern.split(':')[0]) ?? 'legacy_unknown',
      count
    })).sort((a, b) => b.count - a.count)
  }

  async start(_workspacePath: string, selection: RepairModelSelection): Promise<RepairStatus> {
    if (this.isActive()) return this.current
    if (this.current.errorCount < ERROR_THRESHOLD) {
      return this.fail('Пока недостаточно повторяющихся ошибок для repair-run.')
    }
    if (selection.provider !== 'codex_cli') {
      return this.fail('Самоисправление доступно только через Codex CLI.')
    }
    if (selection.model.trim().length === 0) {
      return this.fail('Перед repair-run выбери модель для анализа.')
    }
    const failureSummary = [...this.errorPatterns.entries()]
      .sort((a, b) => b[1] - a[1]).slice(0, 8)
      .map(([pattern, count]) => `${pattern} (${count})`).join('; ') || this.current.summary
    this.interruptedDiagnosisTaskId = null
    const repairId = randomUUID()
    // The checkout is isolated, so the only branch that can be published by a
    // separately approved push is the configured product branch.
    const branch = this.options.config.branch
    const directory = join(this.options.repairRoot, repairId)
    const taskId = randomUUID()
    this.set({
      phase: 'preparing', repairId, workspacePath: directory, baseCommit: null, branch,
      taskId, commit: null, ciState: 'unknown', diffStat: '', tests: [], error: null,
      provider: selection.provider, model: selection.model,
      summary: 'Готовлю изолированную копию репозитория…'
    })

    try {
      const remote = githubApiBase(this.options.config.repositoryUrl)
      if (!remote || this.options.config.repositoryUrl !== 'https://github.com/rkfsociety/EvoHime.git') {
        throw new Error('Repair разрешён только для канонического репозитория EvoHime.')
      }
      const readHead = this.options.readRemoteHead ?? readRemoteHead
      const sync = this.options.syncCheckout ?? syncCheckout
      const run = this.options.runCommand ?? runCommand
      const baseCommit = await readHead(
        { directory, repositoryUrl: this.options.config.repositoryUrl, branch: this.options.config.branch },
        { git: 'git' }
      )
      await sync(
        { directory, repositoryUrl: this.options.config.repositoryUrl, branch: this.options.config.branch },
        baseCommit,
        { git: 'git' }
      )
      const branchResult = await run({
        file: 'git', args: ['checkout', '-B', branch, baseCommit], cwd: directory,
        timeoutMs: 60_000, capture: true
      })
      if (branchResult.code !== 0) throw new Error(describeFailure('Создание repair-ветки', branchResult))
      this.set({ phase: 'diagnosing', baseCommit, summary: 'Ева анализирует ошибки и готовит исправление.' })
      this.operation = 'diagnose'
      const queued = this.options.startTask(taskId, directory, repairPrompt(failureSummary, baseCommit), selection)
      if (!queued) throw new Error('Core не принял repair-задачу.')
    } catch (error) {
      this.operation = null
      this.set({ phase: 'failed', error: safeError(error), summary: 'Repair-run не запустился.' })
    }
    return this.current
  }

  cancel(): RepairStatus {
    if (this.current.taskId) this.options.stopTask(this.current.taskId)
    this.interruptedDiagnosisTaskId = null
    this.operation = null
    this.set({ phase: 'cancelled', summary: 'Repair-run отменён пользователем.' })
    return this.current
  }

  commit(): RepairStatus {
    if (this.current.phase !== 'ready_to_commit' || !this.current.workspacePath || !this.current.taskId) return this.current
    const selection = this.selection()
    if (!selection) return this.fail('Для commit repair-run не зафиксированы провайдер и модель.')
    this.operation = 'commit'
    const taskId = randomUUID()
    this.set({ phase: 'committing', taskId, summary: 'Ева проверяет diff и готовит commit.' })
    const queued = this.options.startTask(taskId, this.current.workspacePath, commitPrompt(this.current.branch ?? ''), selection)
    if (!queued) {
      this.operation = null
      return this.fail('Core не принял commit-задачу.')
    }
    return this.current
  }

  push(): RepairStatus {
    if (this.current.phase !== 'ready_to_push' || !this.current.workspacePath || !this.current.taskId) return this.current
    const selection = this.selection()
    if (!selection) return this.fail('Для push repair-run не зафиксированы провайдер и модель.')
    this.operation = 'push'
    const taskId = randomUUID()
    this.set({ phase: 'pushing', taskId, summary: 'Ожидаю approval и отправляю repair commit в GitHub.' })
    const queued = this.options.startTask(taskId, this.current.workspacePath, pushPrompt(), selection)
    if (!queued) {
      this.operation = null
      return this.fail('Core не принял push-задачу.')
    }
    return this.current
  }

  async refreshCi(): Promise<RepairStatus> {
    if (!this.current.workspacePath || this.current.phase !== 'waiting_ci') return this.current
    try {
      const result = await runCommand({ file: 'git', args: ['rev-parse', 'HEAD'], cwd: this.current.workspacePath, capture: true, timeoutMs: 20_000 })
      const commit = result.code === 0 ? result.raw.at(-1)?.trim() ?? null : null
      const apiBase = githubApiBase(this.options.config.repositoryUrl)
      if (!commit || !apiBase) return this.set({ ciState: 'unknown', error: 'GitHub Actions пока недоступны.' })
      const token = await resolveGithubToken({ configured: this.options.config.githubToken })
      const ciDeps = token?.token ? { token: token.token } : {}
      const deps = this.options.fetch ? { ...ciDeps, fetch: this.options.fetch } : ciDeps
      const ciState = await readCommitState(apiBase, commit, deps)
      const phase: RepairPhase = ciState === 'success' ? 'ready_to_update' : 'waiting_ci'
      return this.set({ commit, ciState, phase, error: ciState === 'failure' ? 'GitHub Actions завершились с ошибкой.' : null, summary: ciState === 'success' ? 'Commit зелёный. Можно проверять и применять обновление.' : 'Ожидаю завершения GitHub Actions.' })
    } catch (error) {
      return this.set({ ciState: 'unknown', error: `Проверка CI отложена: ${safeError(error)}` })
    }
  }

  private async inspectEvidence(tests: RepairTestResult[]): Promise<void> {
    const workspacePath = this.current.workspacePath
    const taskId = this.current.taskId
    if (!workspacePath || !taskId || this.inspectingTaskId === taskId) return
    this.inspectingTaskId = taskId
    const run = this.options.runCommand ?? runCommand
    const isCurrent = () => this.current.workspacePath === workspacePath && this.current.taskId === taskId &&
      this.interruptedDiagnosisTaskId === taskId && this.current.phase !== 'cancelled'
    try {
      const [statResult, filesResult] = await Promise.all([
        run({
          file: 'git', args: ['diff', '--stat'], cwd: workspacePath,
          capture: true, timeoutMs: 20_000
        }),
        run({
          file: 'git', args: ['diff', '--name-only'], cwd: workspacePath,
          capture: true, timeoutMs: 20_000
        })
      ])
      if (!isCurrent()) return
      if (statResult.code !== 0 || filesResult.code !== 0 || statResult.timedOut || filesResult.timedOut) {
        this.set({ phase: 'failed', tests, diffStat: 'Не удалось прочитать diff.', error: 'Не удалось проверить изменения перед commit.' })
        return
      }
      const diffStat = statResult.tail.join(' ').slice(0, 16_384)
      const changedFiles = filesResult.raw.map((file) => file.trim()).filter(Boolean)
      const protectedFile = changedFiles.find(isProtectedRepairPath)
      if (protectedFile) {
        this.interruptedDiagnosisTaskId = null
        this.set({ phase: 'failed', tests, diffStat, error: `Изменён защищённый файл: ${protectedFile}. Нужен ручной review.` , summary: 'Repair-run остановлен на защищённом контуре.' })
        this.operation = null
        return
      }
      this.interruptedDiagnosisTaskId = null
      this.set({ phase: 'ready_to_commit', tests, diffStat, error: null, summary: 'Диагностика и исправление завершены. Проверь diff и тесты.' })
    } catch {
      if (!isCurrent()) return
      this.set({ phase: 'failed', tests, diffStat: 'Не удалось прочитать diff.', error: 'Не удалось получить bounded diff для review.' })
      this.operation = null
    } finally {
      if (this.inspectingTaskId === taskId) this.inspectingTaskId = null
    }
  }

  private isActive(): boolean {
    return this.inspectingTaskId !== null || ['preparing', 'diagnosing', 'committing', 'pushing', 'waiting_ci'].includes(this.current.phase)
  }

  private selection(): RepairModelSelection | null {
    const provider = this.current.provider
    const model = this.current.model?.trim() ?? ''
    return provider && model.length > 0 ? { provider, model } : null
  }

  private set(patch: Partial<RepairStatus>): RepairStatus {
    this.currentStatusKnown = true
    const updatedAtMs = Date.now()
    const next = { ...this.current, ...patch, updatedAtMs }
    const phaseChanged = patch.phase !== undefined && patch.phase !== this.current.phase
    const outcomeChanged = patch.error !== undefined || patch.ciState !== undefined
    if (phaseChanged || outcomeChanged) {
      const result: RepairEvidenceEntry['result'] = next.error
        ? 'failed'
        : next.phase === 'cancelled'
          ? 'cancelled'
          : ['ready_to_commit', 'ready_to_push', 'ready_to_update'].includes(next.phase)
            ? 'passed'
            : 'pending'
      const entry: RepairEvidenceEntry = {
        phase: next.phase,
        atMs: updatedAtMs,
        result,
        commit: next.commit,
        ciState: next.ciState,
        detail: next.summary.replace(/[\r\n]/g, ' ').slice(0, MAX_SUMMARY_CHARS)
      }
      next.evidence = [...(this.current.evidence ?? []), entry].slice(-64)
    }
    this.current = next
    this.persist()
    this.options.emit(this.current)
    return this.current
  }

  private persist(): void {
    writeStatus(this.options.filePath, { ...this.current, failureKeys: [...this.failureKeys], failurePatterns: [...this.errorPatterns], interruptedDiagnosisTaskId: this.interruptedDiagnosisTaskId })
  }

  private fail(error: string): RepairStatus {
    this.options.log('warn', 'shell.repair_failed', { reason: error.slice(0, 160) })
    return this.set({ phase: 'failed', error: error.slice(0, 240), summary: 'Repair-run остановлен.' })
  }
}

function emptyStatus(): RepairStatus {
  return { phase: 'idle', repairId: null, workspacePath: null, baseCommit: null, branch: null, taskId: null, errorCount: 0, repeatedPatterns: 0, summary: 'Ошибок для repair-run пока нет.', diffStat: '', tests: [], commit: null, ciState: 'unknown', error: null, updatedAtMs: 0, provider: null, model: null, evidence: [] }
}

type ReadRepairStatus = StoredRepairStatus & { readonly statusKnown: boolean }

function readStatus(filePath: string): ReadRepairStatus {
  if (!existsSync(filePath)) return { ...emptyStatus(), statusKnown: true }
  try {
    const raw = JSON.parse(readFileSync(filePath, 'utf8')) as unknown
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return { ...emptyStatus(), statusKnown: false }
    const value = raw as Partial<StoredRepairStatus>
    const phases: readonly RepairPhase[] = ['idle', 'available', 'preparing', 'diagnosing', 'ready_to_commit', 'committing', 'ready_to_push', 'pushing', 'waiting_ci', 'ready_to_update', 'failed', 'cancelled']
    const statusKnown = typeof value.phase === 'string' && phases.includes(value.phase as RepairPhase)
      && typeof value.updatedAtMs === 'number' && Number.isFinite(value.updatedAtMs)
      && typeof value.errorCount === 'number' && Number.isSafeInteger(value.errorCount) && value.errorCount >= 0
      && value.repairId !== undefined && value.taskId !== undefined
    return { ...emptyStatus(), ...value, statusKnown }
  } catch {
    return { ...emptyStatus(), statusKnown: false }
  }
}

function writeStatus(filePath: string, value: StoredRepairStatus): void {
  mkdirSync(dirname(filePath), { recursive: true })
  const temporary = `${filePath}.tmp`
  writeFileSync(temporary, JSON.stringify(value), { encoding: 'utf8', mode: 0o600 })
  renameSync(temporary, filePath)
}

function failureBody(payload: string): Record<string, unknown> {
  try {
    const value = JSON.parse(payload) as unknown
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
    const record = value as Record<string, unknown>
    const nested = record.TaskFailed
    return nested && typeof nested === 'object' && !Array.isArray(nested)
      ? nested as Record<string, unknown> : record
  } catch {
    return {}
  }
}

function failureDiagnostic(payload: string): Pick<RepairFailureRecord, 'code' | 'source' | 'operation'> {
  const value = failureBody(payload)
  return {
    code: diagnosticToken(value.error_code) ?? 'unknown',
    source: diagnosticToken(value.source ?? value.error_source) ?? 'unknown',
    operation: diagnosticToken(value.operation ?? value.operation_name) ?? 'unknown'
  }
}

function extractError(payload: string): string {
  try {
    const value = failureBody(payload)
    const code = diagnosticToken(value.error_code)
    if (code) {
      const source = diagnosticToken(value.source) ?? 'core'
      const operation = diagnosticToken(value.operation) ?? 'task.execute'
      return `${code}: ${source}/${operation}`.slice(0, MAX_SUMMARY_CHARS)
    }
    if (typeof value.error === 'string') return value.error.replace(/[\r\n]/g, ' ').slice(0, MAX_SUMMARY_CHARS)
  } catch { /* redacted event may be plain text */ }
  return payload.replace(/[\r\n]/g, ' ').slice(0, MAX_SUMMARY_CHARS) || 'Неизвестная ошибка задачи.'
}

function diagnosticToken(value: unknown): string | null {
  if (typeof value !== 'string' || !/^[a-zA-Z0-9_.-]{1,80}$/.test(value) || /secret|token|password|bearer|sk-/i.test(value)) return null
  return value
}

function safeError(error: unknown): string {
  return (error instanceof Error ? error.message : String(error)).replace(/[\r\n]/g, ' ').slice(0, MAX_SUMMARY_CHARS)
}

function isProtectedRepairPath(path: string): boolean {
  const normalized = path.replaceAll('\\', '/').replace(/^\.\//, '').toLowerCase()
  return normalized === 'agents.md' || normalized.startsWith('.project/') ||
    normalized.startsWith('.github/workflows/') || normalized.startsWith('installer/') ||
    normalized.startsWith('crates/evohime-updater/') || normalized.includes('supervisor') ||
    normalized.includes('receipt') || normalized.includes('security') || normalized.startsWith('.env')
}

function extractTests(payload: string): RepairTestResult[] {
  try {
    const value = JSON.parse(payload) as Record<string, unknown>
    const message = typeof value.final_message === 'string' ? value.final_message : ''
    const lines = message.split(/\r?\n/).map((line) => line.trim()).filter((line) => /\b(test|cargo|npm|vitest|diff --check)\b/i.test(line))
    return lines.slice(0, 12).map((line) => ({
      name: 'Core validation',
      state: /fail|error|panic/i.test(line) ? 'failed' : 'passed',
      detail: line.slice(0, MAX_SUMMARY_CHARS)
    }))
  } catch {
    return []
  }
}

function repairPrompt(summary: string, baseCommit: string): string {
  return `Пользователь запустил repair-run EvoHime для собственного репозитория. Базовый commit: ${baseCommit}. Найди и исправь причину накопившихся ошибок: ${summary}. Работай только в текущем workspace. Сначала изучи фактические файлы и git status/diff, затем внеси минимальный patch через edit или write, следуй AGENTS.md, выполни разрешённые некомпилирующие проверки и git diff --check; сборку и тесты выполняет CI после отдельного подтверждения push. Не выполняй git_commit, git_push, удаление веток, изменение GitHub Actions, policy, updater, supervisor, receipt-кода или секретных файлов: commit и push будут отдельными действиями пользователя. Не объявляй тесты успешными без фактического результата CI.`
}

function commitPrompt(branch: string): string {
  return `Пользователь подтвердил commit repair-run в ветке ${branch}. Проверь git_status и git_diff, убедись, что изменены только относящиеся к ошибке файлы, выполни разрешённые AGENTS.md некомпилирующие проверки и git diff --check. Затем выполни git_commit с task-only сообщением. Не выполняй git_push и не меняй release/security policy.`
}

function pushPrompt(): string {
  return 'Пользователь отдельно подтвердил публикацию repair commit в origin/main. Проверь текущий commit и remote, затем выполни только обычный git_push с remote=origin и branch=main. Force push, no-verify, удаление веток и изменение содержимого запрещены. После push сообщи точный commit SHA и не считай CI успешным без проверки GitHub Actions.'
}
