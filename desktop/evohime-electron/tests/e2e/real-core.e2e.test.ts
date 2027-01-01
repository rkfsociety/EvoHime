import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import {
  closeSync,
  existsSync,
  fstatSync,
  mkdtempSync,
  openSync,
  readdirSync,
  readSync,
  rmSync,
  writeFileSync
} from 'node:fs'
import { randomBytes } from 'node:crypto'
import { connect } from 'node:net'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'

import { afterEach, describe, expect, it } from 'vitest'

import type { CoreEvent, ShellState } from '../../src/shared/api'
import { readLaunchContext, type LaunchContext } from '../../src/main/ipc/launch-context'
import { CorePipeClient } from '../../src/main/ipc/pipe-client'

/**
 * End-to-end IPC checks against a real, built `evohime-core.exe`.
 *
 * Skipped when no Core binary is present, so a checkout without a Rust build
 * still runs the rest of the suite. Build one with:
 *   cargo build -p evohime-core --release
 */

const repoRoot = resolve(__dirname, '..', '..', '..', '..')

function findCoreExecutable(): string | null {
  const explicit = process.env['EVOHIME_CORE_EXE']?.trim()
  const candidates = [
    ...(explicit ? [explicit] : []),
    join(repoRoot, 'target', 'release', 'evohime-core.exe'),
    join(repoRoot, 'target', 'debug', 'evohime-core.exe')
  ]
  return candidates.find((candidate) => existsSync(candidate)) ?? null
}

const coreExecutable = findCoreExecutable()
const requireRealCoreE2E = process.env['EVOHIME_REQUIRE_REAL_CORE_E2E'] === '1'
if (requireRealCoreE2E && (process.platform !== 'win32' || coreExecutable === null)) {
  throw new Error(
    'real-Core E2E is required, but the Windows Core executable was not found ' +
      '(platform=' + process.platform + ', path=' + (coreExecutable ?? 'missing') + ')'
  )
}
const CORE_STARTUP_TIMEOUT_MS = 60_000

const MAX_STREAM_CAPTURE_BYTES = 8 * 1024
const STARTUP_LOG_TAIL_BYTES = 16 * 1024
const MAX_STARTUP_LOG_SEGMENTS = 8
const STARTUP_PHASES = new Set([
  'storage_total', 'receipt_keys', 'receipt_rotation', 'receipt_recovery', 'task_effects',
  'research', 'agents', 'execution_profiles', 'model_provenance', 'continuations',
  'retained_children', 'analysis_kernels', 'durable_background', 'local_model_adaptation',
  'durable_recovery', 'tools_and_assets', 'model_gateway', 'coordinator', 'image_recovery',
  'workflow_recovery', 'provider_catalogs', 'free_access_evidence', 'ledger_reconciliation',
  'ipc_bridge', 'supervisor_probe'
])
const STARTUP_FAILURE_MARKERS: ReadonlyArray<readonly [string, string]> = [
  ['launch context failed:', 'launch-context'],
  ['EVOHIME_LAUNCH_CONTEXT is required outside explicit developer mode', 'launch-context-required'],
  ['authenticated launch context is required unless EVOHIME_DEV_MODE=1', 'dev-mode-auth'],
  ['storage failed:', 'storage'],
  ['receipt key lifecycle failed:', 'receipt-keys'],
  ['receipt recovery failed:', 'receipt-recovery'],
  ['VCRUNTIME140.dll', 'missing-vcruntime'],
  ['api-ms-win-crt-', 'missing-ucrt'],
  ['The specified module could not be found', 'missing-module'],
  ['evohime-core terminated after fatal error:', 'fatal'],
  ['failed to create Core runtime thread:', 'runtime-thread'],
  ['evohime-core runtime thread panicked', 'runtime-panic']
]

type CoreRun = {
  child: ChildProcess
  dataDir: string
  stdoutBytes: number
  stderrBytes: number
  stdoutSample: Buffer[]
  stderrSample: Buffer[]
  stdoutCapturedBytes: number
  stderrCapturedBytes: number
  intentionalStop: boolean
  closedOut: boolean
  exitCode: number | null
  signalCode: NodeJS.Signals | null
  processErrorCategory: string | null
  closed: Promise<void>
}

let client: CorePipeClient | null = null
const coreRuns: CoreRun[] = []
const dataDirs: string[] = []

afterEach(async () => {
  client?.stop()
  client = null
  for (const run of coreRuns.splice(0, coreRuns.length)) {
    await stopCore(run)
  }
  for (const directory of dataDirs.splice(0, dataDirs.length)) {
    try {
      rmSync(directory, { recursive: true, force: true })
    } catch {
      // Core may still be releasing its SQLite handle; the OS temp directory
      // is cleaned up by the platform, and a leftover file is not a failure.
    }
  }
})

function retainStreamBytes(run: CoreRun, stream: 'stdout' | 'stderr', chunk: Buffer): void {
  const sample = stream === 'stdout' ? run.stdoutSample : run.stderrSample
  const capturedKey = stream === 'stdout' ? 'stdoutCapturedBytes' : 'stderrCapturedBytes'
  const totalKey = stream === 'stdout' ? 'stdoutBytes' : 'stderrBytes'
  run[totalKey] += chunk.byteLength
  const remaining = MAX_STREAM_CAPTURE_BYTES - run[capturedKey]
  if (remaining <= 0) return
  const retained = Buffer.from(chunk.subarray(0, remaining))
  sample.push(retained)
  run[capturedKey] += retained.byteLength
}

/** SID of the account running the tests, as Core will observe it. */
function currentUserSid(): string {
  const whoami = join(process.env['SystemRoot'] ?? 'C:\\Windows', 'System32', 'whoami.exe')
  const output = execFileSync(whoami, ['/user', '/fo', 'csv', '/nh'], { encoding: 'utf8' })
  return output.split(',').pop()?.trim().replace(/"/g, '') ?? ''
}

/** Each Core has private capture state and a private data directory. */
function startCore(pipeName: string): CoreRun & { launchContextPath: string } {
  const dataDir = mkdtempSync(join(tmpdir(), 'evohime-e2e-'))
  dataDirs.push(dataDir)
  const secret = randomBytes(32).toString('hex')
  const launchContextPath = join(dataDir, 'session.json')
  writeFileSync(
    launchContextPath,
    JSON.stringify({
      pipe_name: pipeName,
      secret,
      expected_user_sid: currentUserSid(),
      expected_logon_session: '',
      issued_at_ms: Date.now()
    }),
    'utf8'
  )
  const coreEnv: NodeJS.ProcessEnv = {
    ...process.env,
    EVOHIME_LAUNCH_CONTEXT: launchContextPath,
    EVOHIME_DATA_DIR: dataDir
  }
  delete coreEnv.EVOHIME_DEV_MODE
  delete coreEnv.EVOHIME_CORE_PIPE
  delete coreEnv.EVOHIME_SUPERVISOR_LIVENESS_EVENT
  const child = spawn(coreExecutable as string, {
    env: coreEnv,
    stdio: ['ignore', 'pipe', 'pipe'],
    windowsHide: true
  })
  let resolveClosed: () => void = () => {}
  const run: CoreRun & { launchContextPath: string } = {
    child, dataDir, launchContextPath, stdoutBytes: 0, stderrBytes: 0, stdoutSample: [], stderrSample: [],
    stdoutCapturedBytes: 0, stderrCapturedBytes: 0, intentionalStop: false,
    closedOut: false, exitCode: null, signalCode: null, processErrorCategory: null,
    closed: new Promise<void>((resolvePromise) => { resolveClosed = resolvePromise })
  }
  child.stdout?.on('data', (chunk: Buffer) => retainStreamBytes(run, 'stdout', chunk))
  child.stderr?.on('data', (chunk: Buffer) => retainStreamBytes(run, 'stderr', chunk))
  child.once('error', (error: NodeJS.ErrnoException) => {
    const code = error.code
    run.processErrorCategory = code === 'ENOENT'
      ? 'spawn-not-found'
      : code === 'EACCES'
        ? 'spawn-access-denied'
        : code === 'EINVAL'
          ? 'spawn-invalid-argument'
          : 'spawn-error'
  })
  child.once('close', (code, signal) => {
    run.closedOut = true
    run.exitCode = code
    run.signalCode = signal
    resolveClosed()
  })
  coreRuns.push(run)
  return run
}

function requestCoreStop(run: CoreRun): void {
  if (run.closedOut || run.child.exitCode !== null || run.child.signalCode !== null) return
  run.intentionalStop = true
  run.child.kill()
}

async function stopCore(run: CoreRun): Promise<void> {
  requestCoreStop(run)
  await run.closed
}

function readBoundedTail(path: string): Buffer | null {
  let descriptor: number | null = null
  try {
    descriptor = openSync(path, 'r')
    const size = fstatSync(descriptor).size
    const length = Math.min(size, STARTUP_LOG_TAIL_BYTES)
    const bytes = Buffer.alloc(length)
    const read = readSync(descriptor, bytes, 0, length, Math.max(0, size - length))
    return bytes.subarray(0, read)
  } catch {
    return null
  } finally {
    if (descriptor !== null) {
      try { closeSync(descriptor) } catch { /* diagnostic read is best-effort */ }
    }
  }
}

function startupLogSnapshot(dataDir: string): {
  stage: string
  elapsedMs: number | null
  totalMs: number | null
  pipeListener: boolean
} {
  const logsDir = join(dataDir, 'logs')
  try {
    const dayDirs = readdirSync(logsDir, { withFileTypes: true })
      .filter((entry) => entry.isDirectory() && /^\d{4}-\d{2}-\d{2}$/.test(entry.name))
      .map((entry) => entry.name)
      .sort()
      .reverse()
    if (dayDirs.length === 0) {
      return { stage: 'unavailable', elapsedMs: null, totalMs: null, pipeListener: false }
    }
    const records: Record<string, unknown>[] = []
    for (const day of dayDirs.slice(0, 2)) {
      const segmentNames = readdirSync(join(logsDir, day))
        .filter((name) => /^core(?:\.\d+)?\.jsonl$/.test(name))
        .sort((left, right) => {
          const segment = (name: string): number => Number(name.match(/^core\.(\d+)\.jsonl$/)?.[1] ?? 0)
          return segment(right) - segment(left)
        })
        .slice(0, MAX_STARTUP_LOG_SEGMENTS)
      for (const name of segmentNames) {
        const bytes = readBoundedTail(join(logsDir, day, name))
        if (!bytes) continue
        for (const line of bytes.toString('utf8').split(/\r?\n/)) {
          try {
            const value: unknown = JSON.parse(line)
            if (typeof value === 'object' && value !== null && !Array.isArray(value)) {
              records.push(value as Record<string, unknown>)
            }
          } catch {
            // A bounded tail may begin in the middle of a JSONL record.
          }
        }
      }
    }
    records.sort((left, right) => Number(left['timestamp_ms'] ?? 0) - Number(right['timestamp_ms'] ?? 0))
    let stage = 'unavailable'
    let elapsedMs: number | null = null
    let totalMs: number | null = null
    let pipeListener = false
    for (const record of records) {
      const event = record['event']
      const fields = typeof record['fields'] === 'object' && record['fields'] !== null
        ? record['fields'] as Record<string, unknown> : {}
      if (event === 'core.startup.begin') stage = 'startup.begin'
      if (event === 'core.startup.phase') {
        const phase = fields['phase']
        if (typeof phase === 'string' && STARTUP_PHASES.has(phase)) {
          stage = phase
          elapsedMs = Number.isSafeInteger(fields['elapsed_ms']) ? fields['elapsed_ms'] as number : null
          totalMs = Number.isSafeInteger(fields['total_ms']) ? fields['total_ms'] as number : null
        }
      }
      if (event === 'ipc.listening') pipeListener = true
    }
    return { stage, elapsedMs, totalMs, pipeListener }
  } catch {
    return { stage: 'unavailable', elapsedMs: null, totalMs: null, pipeListener: false }
  }
}

function startupErrorCategory(run: CoreRun): string {
  if (run.processErrorCategory) return run.processErrorCategory
  const output = Buffer.concat([...run.stdoutSample, ...run.stderrSample]).toString('utf8')
  const category = STARTUP_FAILURE_MARKERS.find(([marker]) => output.includes(marker))?.[1]
  return category ?? (run.stdoutBytes + run.stderrBytes > 0 ? 'unclassified-output' : 'none')
}

const TRACE_PHASES = [
  ['core storage opened', 'storage_total'],
  ['core durable recovery completed', 'durable_recovery'],
  ['core tool and asset setup completed', 'tools_and_assets'],
  ['core model gateway setup completed', 'model_gateway'],
  ['core coordinator setup completed', 'coordinator'],
  ['image generation recovery completed before IPC startup', 'image_recovery'],
  ['workflow recovery completed before IPC startup', 'workflow_recovery'],
  ['provider catalog recovery completed before IPC startup', 'provider_catalogs'],
  ['free access evidence recovery completed before IPC startup', 'free_access_evidence'],
  ['core IPC bridge recovery completed', 'ipc_bridge'],
  ['core initialization completed before IPC startup', 'initialized']
] as const

function stdoutStage(sample: Buffer[]): string {
  const output = Buffer.concat(sample).toString('utf8')
  let stage = 'unavailable'
  let latest = -1
  for (const [marker, phase] of TRACE_PHASES) {
    const index = output.lastIndexOf(marker)
    if (index > latest) {
      stage = phase
      latest = index
    }
  }
  return stage
}

const PIPE_REASONS = new Set([
  'connect-failed', 'socket-error', 'socket-closed', 'handshake-timeout',
  'challenge-expired', 'auth-rejected', 'frame-error', 'Ожидание запуска Core'
])
const PIPE_CODES = new Set([
  'ENOENT', 'EACCES', 'EPERM', 'EBUSY', 'ECONNREFUSED', 'ECONNRESET',
  'EPIPE', 'ETIMEDOUT', 'EINVAL', 'ENOTFOUND', 'ENOTCONN', 'UNKNOWN'
])
const PIPE_EVENTS = new Set([
  'ipc.connect_timeout', 'ipc.handshake_timeout', 'ipc.challenge_expired',
  'ipc.auth_rejected', 'ipc.frame_rejected', 'ipc.event_decode_failed',
  'ipc.version_mismatch', 'ipc.command_encode_failed', 'ipc.command_exceeds_peer_limit'
])

function safeLabel(value: unknown, allowed: ReadonlySet<string>): string {
  if (value == null) return 'none'
  return typeof value === 'string' && allowed.has(value) ? value : 'other'
}

class PipeProgress {
  phase = 'pipe-connect'
  lastFailure = 'none'
  lastEvent = 'none'
  lastCode = 'none'

  record(event: string, fields?: Record<string, unknown>): void {
    if (PIPE_EVENTS.has(event)) this.lastEvent = event
    if (event !== 'ipc.reconnect_scheduled') return
    const error = fields?.['error']
    const code = error && typeof error === 'object' && 'code' in error ? error.code : null
    if (code != null) this.lastCode = safeLabel(code, PIPE_CODES)
    this.lastFailure = this.phase + '/' + safeLabel(fields?.['reason'], PIPE_REASONS)
  }

  summary(state: Pick<ShellState, 'reason' | 'reconnectAttempts'>): string {
    return [
      'pipePhase=' + this.phase,
      'stateReason=' + safeLabel(state.reason, PIPE_REASONS),
      'reconnectAttempts=' + state.reconnectAttempts,
      'lastFailure=' + this.lastFailure,
      'lastEvent=' + this.lastEvent,
      'lastSocketCode=' + this.lastCode
    ].join(';')
  }
}

class ObservedClient extends CorePipeClient {
  progress = new PipeProgress()

  override send(command: Parameters<CorePipeClient['send']>[0]): ReturnType<CorePipeClient['send']> {
    const result = super.send(command)
    if (command.handshake) {
      this.progress.phase = result === 'queued' ? 'handshake-reply' : 'handshake-send-failed'
    }
    return result
  }
}

describe('real Core failure diagnostics', () => {
  it('recognizes split startup markers without exposing output', () => {
    expect(stdoutStage([Buffer.from('secret core storage opened\ncore initialization '),
      Buffer.from('completed before IPC startup secret')])).toBe('initialized')
    expect(stdoutStage([Buffer.from('secret')])).toBe('unavailable')
  })

  it('keeps transport errors and distinguishes both sides of the challenge across retries', () => {
    const progress = new PipeProgress()
    const state = { reason: 'secret', reconnectAttempts: 3 }
    progress.record('ipc.reconnect_scheduled', { reason: 'socket-error', error: { code: 'ENOENT' } })
    expect(progress.summary(state)).toContain('lastFailure=pipe-connect/socket-error')
    for (const phase of ['challenge', 'handshake-reply']) {
      progress.phase = phase
      progress.record('ipc.handshake_timeout')
      progress.record('ipc.reconnect_scheduled', { reason: 'handshake-timeout', error: null })
      progress.phase = 'pipe-connect'
      expect(progress.summary(state)).toContain(
        'stateReason=other;reconnectAttempts=3;lastFailure=' + phase +
        '/handshake-timeout;lastEvent=ipc.handshake_timeout;lastSocketCode=ENOENT'
      )
    }
    progress.record('ipc.reconnect_scheduled', { reason: 'secret', error: { code: 'secret' } })
    expect(progress.summary(state)).not.toContain('secret')
  })
})

function safeCoreDiagnostics(run: CoreRun, target: ObservedClient): string {
  const startup = startupLogSnapshot(run.dataDir)
  const processState = run.closedOut ? 'closed' : 'running'
  const exit = run.closedOut
    ? `exitCode=${String(run.exitCode)},signal=${String(run.signalCode)}`
    : 'exitCode=pending,signal=pending'
  return [
    `process=${processState},${exit}`,
    `pipeClient=${target.state.connection}`,
    target.progress.summary(target.state),
    `stdoutStage=${stdoutStage(run.stdoutSample)}`,
    `pipeServerEvent=${startup.pipeListener ? 'ipc.listening-recorded' : 'not-recorded'}`,
    `startupStage=${startup.stage}`,
    `elapsedMs=${startup.elapsedMs ?? 'unknown'}`,
    `totalMs=${startup.totalMs ?? 'unknown'}`,
    `startupError=${startupErrorCategory(run)}`,
    `stdoutBytes=${run.stdoutBytes},captured=${run.stdoutCapturedBytes},truncated=${run.stdoutBytes > MAX_STREAM_CAPTURE_BYTES}`,
    `stderrBytes=${run.stderrBytes},captured=${run.stderrCapturedBytes},truncated=${run.stderrBytes > MAX_STREAM_CAPTURE_BYTES}`
  ].join(';')
}

function createClient(pipeName: string, launchContextPath: () => string): ObservedClient {
  const refreshLaunch = (): LaunchContext => {
    const context = readLaunchContext({
      ...process.env,
      EVOHIME_LAUNCH_CONTEXT: launchContextPath(),
      EVOHIME_CLIENT_ID: 'e2e-shell',
      EVOHIME_SESSION_ID: 'e2e-session'
    })
    if (context.developerLaunch || context.secret.length !== 64 || context.pipeName !== pipeName) {
      throw new Error('Authenticated Core launch context is invalid or does not match the requested pipe')
    }
    return context
  }
  const created: ObservedClient = new ObservedClient({
    log: (_level, event, fields) => created.progress.record(event, fields),
    createSocket: (path) => {
      const progress = created.progress
      progress.phase = 'pipe-connect'
      const socket = connect({ path, allowHalfOpen: false })
      socket.once('connect', () => { progress.phase = 'challenge' })
      return socket
    },
    launch: refreshLaunch(),
    refreshLaunch,
    connectTimeoutMs: 2_000,
    handshakeTimeoutMs: 5_000,
    backoff: { baseMs: 100, maxMs: 500, jitterRatio: 0 }
  })
  created.on('state', (state: ShellState) => {
    if (state.connection === 'connected') created.progress.phase = 'connected'
  })
  client = created
  return created
}

function waitForState(
  target: ObservedClient,
  run: CoreRun,
  label: string,
  predicate: (state: ShellState) => boolean,
  timeoutMs = CORE_STARTUP_TIMEOUT_MS
): Promise<ShellState> {
  return new Promise((resolvePromise, reject) => {
    if (predicate(target.state)) {
      resolvePromise(target.state)
      return
    }
    const cleanup = (): void => {
      clearTimeout(timer)
      target.off('state', listener)
      run.child.off('exit', onExit)
      run.child.off('error', onProcessError)
    }
    const fail = (reason: string): void => {
      cleanup()
      reject(new Error(`${reason}; ${safeCoreDiagnostics(run, target)}`))
    }
    const timer = setTimeout(
      () => fail(`timed out waiting for ${label}, last=${target.state.connection}`),
      timeoutMs
    )
    const listener = (state: ShellState): void => {
      if (predicate(state)) {
        cleanup()
        resolvePromise(state)
      }
    }
    const onExit = (): void => {
      if (run.intentionalStop) return
      void run.closed.then(() => fail(`Core exited before ${label}`))
    }
    const onProcessError = (): void => {
      void run.closed.then(() => fail(`Core process failed before ${label}`))
    }
    target.on('state', listener)
    run.child.once('exit', onExit)
    run.child.once('error', onProcessError)
    if (run.closedOut || run.child.exitCode !== null || run.child.signalCode !== null) onExit()
  })
}

describe.runIf(coreExecutable !== null && process.platform === 'win32')('real Core IPC', () => {
  it('handshakes with a freshly started Core', async () => {
    const pipeName = `\\\\.\\pipe\\evohime-e2e-${process.pid}-handshake`
    const run = startCore(pipeName)

    const target = createClient(pipeName, () => run.launchContextPath)
    const connected = waitForState(target, run, 'connected', (state) => state.connection === 'connected')
    target.start()
    const state = await connected

    expect(state.protocol).toEqual({ major: 1, minor: 0 })
    expect(state.coreVersion).toBeTruthy()
  }, 90_000)

  it('reconnects after Core is killed and restarted', async () => {
    const pipeName = `\\\\.\\pipe\\evohime-e2e-${process.pid}-restart`
    const firstRun = startCore(pipeName)

    let launchContextPath = firstRun.launchContextPath
    const target = createClient(pipeName, () => launchContextPath)
    target.start()
    await waitForState(target, firstRun, 'first connect', (state) => state.connection === 'connected')

    requestCoreStop(firstRun)
    await waitForState(target, firstRun, 'reconnecting', (state) => state.connection === 'reconnecting')

    target.progress = new PipeProgress()
    const restartedRun = startCore(pipeName)
    launchContextPath = restartedRun.launchContextPath
    const recovered = await waitForState(target, restartedRun, 'reconnected', (state) => state.connection === 'connected')
    expect(recovered.protocol).toEqual({ major: 1, minor: 0 })
  }, 90_000)

  /**
   * Один шаблон, запущенный против настоящего Core (план 06.3).
   *
   * Проверяется весь путь: каталог шаблонов, запуск с bounded входом,
   * durable-проекция запуска и его события. Никакого внешнего web runtime при
   * этом не поднимается — работает только уже собранный `evohime-core.exe`.
   */
  it('runs one Core-owned workflow template end to end', async () => {
    const pipeName = `\\\\.\\pipe\\evohime-e2e-${process.pid}-workflow`
    const run = startCore(pipeName)

    const target = createClient(pipeName, () => run.launchContextPath)
    const events: CoreEvent[] = []
    target.on('core-event', (event) => events.push(event))
    target.start()
    await waitForState(target, run, 'connected', (state) => state.connection === 'connected')
    const awaitEvent = async (eventType: string, retry?: () => void): Promise<CoreEvent> => {
      const deadline = Date.now() + 30_000
      let nextRetryAt = Date.now() + 1_000
      for (;;) {
        const found = events.filter((event) => event.eventType === eventType).at(-1)
        if (found) return found
        if (run.closedOut) throw new Error(`Core exited while waiting for ${eventType}; ${safeCoreDiagnostics(run, target)}`)
        if (Date.now() > deadline) throw new Error(`timed out waiting for ${eventType}; ${safeCoreDiagnostics(run, target)}`)
        if (retry && Date.now() >= nextRetryAt) {
          retry()
          nextRetryAt = Date.now() + 1_000
        }
        await new Promise((resolvePromise) => setTimeout(resolvePromise, 100))
      }
    }

    const listTemplates = (): void => {
      target.send({ listWorkflowTemplates: {} })
    }
    listTemplates()
    const catalog = JSON.parse((await awaitEvent('workflow.templates', listTemplates)).payload) as {
      templates: { template_id: string }[]
    }
    expect(catalog.templates.map((item) => item.template_id)).toContain('parallel-security-review')

    target.send({
      startWorkflow: {
        templateId: 'parallel-security-review',
        taskId: 'e2e-task',
        workspacePath: repoRoot,
        inputs: [{ name: 'scope', value: 'crates' }],
        idempotencyKey: `e2e-${process.pid}`
      }
    })
    const started = JSON.parse((await awaitEvent('workflow.started')).payload) as {
      run_id: string
      error_code: string
    }
    expect(started.error_code).toBe('')
    expect(started.run_id).toBeTruthy()

    // Запуск идёт в ядре: оболочка только спрашивает состояние.
    let projection: { state: string; nodes: { node_id: string }[] } | null = null
    const deadline = Date.now() + 60_000
    while (Date.now() < deadline) {
      target.send({ getWorkflowRun: { runId: started.run_id } })
      const payload = JSON.parse((await awaitEvent('workflow.run')).payload) as {
        run_id: string
        state: string
        nodes: { node_id: string }[]
      }
      if (payload.run_id === started.run_id) {
        projection = payload
        if (['completed', 'failed', 'degraded', 'cancelled'].includes(payload.state)) break
      }
      await new Promise((resolvePromise) => setTimeout(resolvePromise, 300))
    }
    if (projection === null) throw new Error(`timed out waiting for terminal workflow state; ${safeCoreDiagnostics(run, target)}`)
    expect(projection?.nodes.map((node) => node.node_id).sort()).toEqual([
      'merge',
      'permissions',
      'scope',
      'secrets'
    ])

    target.send({
      listWorkflowEvents: { runId: started.run_id, afterSequence: -1, limit: 100 }
    })
    const eventList = JSON.parse((await awaitEvent('workflow.events')).payload) as {
      events: { sequence: number; event_type: string }[]
    }
    expect(eventList.events[0]?.event_type).toBe('workflow.run_started')
    const sequences = eventList.events.map((item) => item.sequence)
    expect(sequences).toEqual([...sequences].sort((left, right) => left - right))
  }, 120_000)
})
