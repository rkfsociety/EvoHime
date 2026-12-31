import { createHmac } from 'node:crypto'
import { createServer, type Server, type Socket } from 'node:net'

import { afterEach, describe, expect, it } from 'vitest'

import type { CoreEvent, ShellState } from '../src/shared/api'
import { encodeFrame } from '../src/main/ipc/frame-codec'
import { FrameReader } from '../src/main/ipc/frame-reader'
import { evohime } from '../src/main/ipc/generated/protocol.js'
import type { LaunchContext } from '../src/main/ipc/launch-context'
import { CorePipeClient, MAX_REPLAY_GAP_RECOVERIES } from '../src/main/ipc/pipe-client'
import { coreConnectRetryDelayMs, DEFAULT_BACKOFF } from '../src/main/ipc/backoff'

/**
 * Contract tests for the named-pipe adapter against a stub Core that speaks the
 * real generated protobuf envelopes. They cover the spike matrix from plan 0,
 * gate 0: handshake, streaming, oversized frames, sequence gaps, disconnect and
 * reconnect.
 */

const { CommandEnvelope, EventEnvelope } = evohime.desktop.v1

describe('initial Core connection retry', () => {
  it('caps missing-pipe backoff during initial startup only', () => {
    const error = { code: 'ENOENT' }
    expect(coreConnectRetryDelayMs(0, DEFAULT_BACKOFF, true, error, () => 0)).toBe(250)
    expect(coreConnectRetryDelayMs(8, DEFAULT_BACKOFF, true, error, () => 0)).toBe(500)
    expect(coreConnectRetryDelayMs(8, DEFAULT_BACKOFF, false, error, () => 0)).toBe(10_000)
  })

  it('preserves ordinary backoff for other errors and does not increase custom delays', () => {
    expect(coreConnectRetryDelayMs(8, DEFAULT_BACKOFF, true, { code: 'EACCES' }, () => 0)).toBe(10_000)
    expect(coreConnectRetryDelayMs(8, DEFAULT_BACKOFF, true, null, () => 0)).toBe(10_000)
    expect(coreConnectRetryDelayMs(8, { baseMs: 20, maxMs: 60, jitterRatio: 0 }, true, { code: 'ECONNREFUSED' }, () => 0)).toBe(60)
  })
})

describe('private owner effect replies', () => {
  it('delivers only connected session replies to isolated main listeners', async () => {
    const pipeName = uniquePipeName()
    const payload = JSON.stringify({ request_id: 'owner-request', accepted: true, result: { state: 'owner_attested', path: 'src/note.txt' } })
    server = await startStubCore(pipeName, {
      onCommand: (command) => command.handshake
        ? [readyFrame(0, CORE_INSTANCE, SESSION_EPOCH, false, ['ordinary_chat_selected_seed']), eventFrame(0, 'local_assistant_owner_effect.result', payload)]
        : []
    })

    const target = createClient(pipeName)
    let reachedGeneralEventStream = false
    target.on('core-event', (event) => {
      if (event.eventType === 'local_assistant_owner_effect.result') reachedGeneralEventStream = true
    })
    const privateReply = new Promise<string>((resolve) => target.once('owner-effect-result', resolve))
    target.start()

    expect(await privateReply).toBe(payload)
    expect(reachedGeneralEventStream).toBe(false)
  })
})

const CORE_INSTANCE = 'core-instance-1'
const SESSION_EPOCH = 7

let server: Server | null = null
let client: CorePipeClient | null = null
let pipeIndex = 0

afterEach(async () => {
  client?.stop()
  client = null
  if (server) {
    const closing = server
    server = null
    await new Promise<void>((resolve) => closing.close(() => resolve()))
  }
})

interface StubOptions {
  /** Called for every decoded command; returns frames to write back. */
  readonly onCommand: (
    command: evohime.desktop.v1.CommandEnvelope,
    socket: Socket
  ) => Uint8Array[] | void
  readonly onConnection?: (socket: Socket) => void
  /** Set to false to simulate a Core that never issues a nonce. */
  readonly issueChallenge?: boolean
}

function uniquePipeName(): string {
  pipeIndex += 1
  return `\\\\.\\pipe\\evohime-test-${process.pid}-${pipeIndex}`
}

async function startStubCore(pipeName: string, options: StubOptions): Promise<Server> {
  const stub = createServer((socket) => {
    const reader = new FrameReader()
    options.onConnection?.(socket)
    if (options.issueChallenge !== false) {
      // Core speaks first on every connection.
      socket.write(challengeFrame())
    }
    socket.on('data', (chunk) => {
      const bytes = typeof chunk === 'string' ? Buffer.from(chunk) : chunk
      for (const frame of reader.push(bytes)) {
        const command = CommandEnvelope.decode(frame)
        const responses = options.onCommand(command, socket) ?? []
        for (const response of responses) {
          socket.write(response)
        }
      }
    })
    socket.on('error', () => {})
  })
  await new Promise<void>((resolve) => stub.listen(pipeName, resolve))
  return stub
}

const TEST_NONCE = 'cd'.repeat(32)

function challengeFrame(nonce = TEST_NONCE, expiresAtMs = 0): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      eventType: 'ipc.challenge',
      authChallenge: { nonce, expiresAtMs }
    }).finish()
  )
}

function rejectedFrame(): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      eventType: 'ipc.rejected'
    }).finish()
  )
}

function readyFrame(minor = 0, instance = CORE_INSTANCE, epoch = SESSION_EPOCH, taskActivity = false, capabilities?: string[]): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor },
      sequenceId: 0,
      eventType: 'core.ready',
      coreInstanceId: instance,
      sessionEpoch: epoch,
      ready: {
        protocol: { major: 1, minor },
        coreVersion: '0.1.0-test',
        ...(taskActivity || capabilities ? { coreInfo: {
          capabilities: capabilities ?? ['resync', 'task_activity'],
          maxFrameBytes: 4 * 1024 * 1024,
          maxReplayEvents: 512,
          maxSnapshotBytes: 4 * 1024 * 1024 - 1024
        } } : {})
      }
    }).finish()
  )
}

function eventFrame(sequenceId: number, eventType: string, payload = ''): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      taskId: 'task-1',
      eventType,
      payload: new TextEncoder().encode(payload),
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH
    }).finish()
  )
}

function resyncEndFrame(sequenceId: number, moreAvailable: boolean): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      eventType: 'resync.end',
      payload: new TextEncoder().encode(
        JSON.stringify({ more_available: moreAvailable, latest_sequence: sequenceId })
      ),
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH
    }).finish()
  )
}

function replayGapFrame(
  sequenceId: number,
  earliest: number,
  latest: number,
  reason: string
): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      eventType: 'replay.gap',
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH,
      replayGap: {
        requestedAfterSequence: Math.max(0, earliest - 1),
        earliestAvailableSequence: earliest,
        latestAvailableSequence: latest,
        reason
      }
    }).finish()
  )
}

function fullSnapshotFrame(sequenceId: number): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      eventType: 'replay.full_snapshot',
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH,
      fullSnapshot: {
        sequenceId,
        snapshotJson: new TextEncoder().encode('{"schema_version":1}')
      }
    }).finish()
  )
}

function ledgerEventFrame(
  sequenceId: number,
  eventId: string,
  coreInstanceId = CORE_INSTANCE,
  sessionEpoch = SESSION_EPOCH
): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      taskId: 'task-1',
      eventType: 'ledger.tool_call',
      payload: new TextEncoder().encode('{}'),
      coreInstanceId,
      sessionEpoch,
      executionEvent: {
        schemaVersion: 1,
        eventId,
        runScope: 'standalone',
        runId: 'run-1',
        sessionId: 'session-1',
        createdAtMs: 1_700_000_000_000,
        stateAfter: 'running',
        bodyJson: new TextEncoder().encode(
          JSON.stringify({ kind: 'tool_call', tool_name: 'shell' })
        )
      }
    }).finish()
  )
}

function taskCheckpointFrame(sequenceId: number): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      taskId: 'task-1',
      eventType: 'task.checkpoint',
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH,
      taskCheckpoint: {
        schemaVersion: 1,
        checkpointId: 'checkpoint-1',
        taskId: 'task-1',
        status: 'blocked',
        recoveryDisposition: 'blocked',
        recoveryWarning: 'explicit reconciliation',
        blockers: ['unknown outcome'],
        refs: [{ kind: 'policy_snapshot', id: 'policy-v1', sensitivity: 'public' }]
      }
    }).finish()
  )
}

function conversationEventFrame(
  sequenceId: number,
  eventIds: readonly string[] = ['conversation-event-1']
): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      taskId: 'task-1',
      eventType: 'conversation.event',
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH,
      conversationEventLog: {
        schemaVersion: 1,
        operation: 'live',
        conversationId: 'conversation-1',
        events: eventIds.map((eventId, index) => ({
          schemaVersion: 1,
          conversationId: 'conversation-1',
          eventId,
          sequence: index + 1,
          timestampMs: 1_700_000_000_000,
          kind: 'user_message_accepted',
          category: 'message',
          taskId: 'task-1',
          clientMessageId: 'client-message-1',
          persistenceClass: 'durable',
          sensitivity: 'redacted',
          payloadJson: new TextEncoder().encode(JSON.stringify({ content: '[REDACTED]' }))
        })),
        newestSequence: eventIds.length
      }
    }).finish()
  )
}

function skillCatalogFrame(sequenceId: number): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      eventType: 'skills.catalog',
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH,
      skillCatalog: {
        schemaVersion: 1,
        skills: [{
          schemaVersion: 1,
          skillId: 'reviewer',
          name: 'Reviewer',
          description: 'Bounded review instructions',
          version: '1.0.0',
          scope: 'project',
          sourceKind: 'project_native',
          sourceRef: '.agents/skills/reviewer/SKILL.md',
          contentHash: 'hash-reviewer',
          allowedTools: ['workspace.read'],
          requiredCapabilities: ['workspace.read'],
          disableModelInvocation: true,
          referenceCount: 1,
          validationStatus: 'valid',
          trustDecision: 'trusted',
          riskClass: 'low',
          findingsCount: 0,
          validationErrorCode: '',
          warnings: []
        }],
        diagnostics: []
      }
    }).finish()
  )
}

function goalListFrame(sequenceId: number): Uint8Array {
  return encodeFrame(
    EventEnvelope.encode({
      protocol: { major: 1, minor: 0 },
      sequenceId,
      eventType: 'goal.list',
      coreInstanceId: CORE_INSTANCE,
      sessionEpoch: SESSION_EPOCH,
      goalList: {
        schemaVersion: 1,
        truncated: false,
        errorCode: '',
        goals: [{
          schemaVersion: 1,
          goalId: 'goal-1',
          version: 3,
          workspaceId: 'workspace-hash',
          objective: 'Долгая проверка',
          successCriteria: [{
            id: 'criterion-1',
            kind: 'manual',
            statement: 'Core подтверждает результат',
            status: 'pending',
            evidenceRef: '',
            verifierId: '',
            verifierVersion: '',
            verifiedAtMs: 0,
            provenance: 'user'
          }],
          status: 'active',
          progressSummary: '0 из 1',
          completedCriteria: [],
          remainingCriteria: ['criterion-1'],
          blockers: ['нужна проверка'],
          nextAction: 'Подтвердить',
          workflowRunIds: ['workflow-1'],
          childRunIds: ['child-1'],
          checkpointId: 'checkpoint-1',
          tokenBudget: 100,
          costBudgetMicros: 200,
          continuationBudget: 1,
          createdAtMs: 1,
          updatedAtMs: 2,
          contentHash: 'hash-1',
          recoveryWarning: '',
          errorCode: ''
        }]
      }
    }).finish()
  )
}

const TEST_SECRET = 'ab'.repeat(32)

function launchContext(pipeName: string, secret = ''): LaunchContext {
  return {
    pipeName,
    clientId: 'test-shell',
    sessionId: 'test-session',
    clientRole: 'shell',
    secret,
    livenessEvent: '',
    developerLaunch: secret.length === 0
  }
}

function createClient(pipeName: string, secret = ''): CorePipeClient {
  const created = new CorePipeClient({
    launch: launchContext(pipeName, secret),
    connectTimeoutMs: 2_000,
    handshakeTimeoutMs: 2_000,
    backoff: { baseMs: 20, maxMs: 60, jitterRatio: 0 }
  })
  client = created
  return created
}

function waitForState(
  target: CorePipeClient,
  predicate: (state: ShellState) => boolean
): Promise<ShellState> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('timed out waiting for state')), 5_000)
    const listener = (state: ShellState): void => {
      if (predicate(state)) {
        clearTimeout(timer)
        target.off('state', listener)
        resolve(state)
      }
    }
    target.on('state', listener)
  })
}

function waitForEvent(
  target: CorePipeClient,
  predicate: (event: CoreEvent) => boolean
): Promise<CoreEvent> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('timed out waiting for event')), 5_000)
    const listener = (event: CoreEvent): void => {
      if (predicate(event)) {
        clearTimeout(timer)
        target.off('core-event', listener)
        resolve(event)
      }
    }
    target.on('core-event', listener)
  })
}

describe.runIf(process.platform === 'win32')('core pipe client', () => {
  it('sends the handshake before commands queued while disconnected', async () => {
    const pipeName = uniquePipeName()
    const order: string[] = []
    let received!: () => void
    const resynced = new Promise<void>((resolve) => { received = resolve })
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          order.push('handshake')
          return [readyFrame()]
        }
        if (command.resyncRequest) {
          order.push('resync')
          received()
          return [resyncEndFrame(0, false)]
        }
        return []
      }
    })
    const target = createClient(pipeName)
    target.requestResync()
    const connected = waitForState(target, (state) => state.connection === 'connected')
    target.start()
    await connected
    await resynced
    expect(order[0]).toBe('handshake')
    expect(order).toContain('resync')
  })

  it('handshakes and reports the negotiated protocol', async () => {
    const pipeName = uniquePipeName()
    let requestedResync = false
    let offeredCapabilities: readonly string[] = []
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          offeredCapabilities = command.handshake.capabilities ?? []
          return [readyFrame()]
        }
        if (command.resyncRequest) {
          requestedResync = true
          return [resyncEndFrame(0, false)]
        }
        return []
      }
    })

    const target = createClient(pipeName)
    const connected = waitForState(target, (state) => state.connection === 'connected')
    target.start()
    const state = await connected

    expect(offeredCapabilities).toEqual(expect.arrayContaining(['local_assistant_ui_snapshot', 'local_assistant_chat_lifecycle', 'ordinary_chat_turn_queue', 'ordinary_chat_selected_seed', 'ordinary_project_create_owner_root_v1', 'antigravity_metadata_probe_v1', 'antigravity_login_status_v1']))
    expect(state.protocol).toEqual({ major: 1, minor: 0 })
    expect(state.coreVersion).toBe('0.1.0-test')
    expect(state.capabilities).toEqual(['conversation_event_log', 'conversation_workbench', 'goals', 'replay', 'resync', 'skills', 'task_checkpoint', 'workflow_builder'])
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(requestedResync).toBe(true)
  })

  it('negotiates trusted-root project creation only when Core advertises it', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) return [readyFrame(0, CORE_INSTANCE, SESSION_EPOCH, false, ['resync', 'ordinary_project_create_queue', 'ordinary_project_create_owner_root_v1'])]
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        return []
      }
    })
    const target = createClient(pipeName)
    const connected = waitForState(target, (state) => state.connection === 'connected')
    target.start()
    const state = await connected
    expect(state.capabilities).toEqual(['ordinary_project_create_owner_root_v1', 'ordinary_project_create_queue', 'resync'])
  })

  it('enables Antigravity metadata only when Core advertises it', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) return [readyFrame(0, CORE_INSTANCE, SESSION_EPOCH, false, ['resync', 'antigravity_metadata_probe_v1', 'antigravity_login_status_v1'])]
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        return []
      }
    })
    const target = createClient(pipeName)
    const connected = waitForState(target, (state) => state.connection === 'connected')
    target.start()
    const state = await connected
    expect(state.capabilities).toEqual(['antigravity_login_status_v1', 'antigravity_metadata_probe_v1', 'resync'])
  })

  it('reconciles stale replay with live Core activity without adding history events', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) return [readyFrame(0, CORE_INSTANCE, SESSION_EPOCH, true)]
        if (command.resyncRequest) return [
          eventFrame(1, 'task.started'),
          resyncEndFrame(1, false),
          eventFrame(0, 'core.task_activity', '["task-1"]'),
          eventFrame(0, 'core.task_activity', '[]')
        ]
        return []
      }
    })
    const target = createClient(pipeName)
    const states: ShellState[] = []
    const events: CoreEvent[] = []
    target.on('state', (state) => states.push(state))
    target.on('core-event', (event) => events.push(event))
    const idle = waitForState(target, (state) => state.connection === 'connected' && state.activeTaskIds?.length === 0)
    target.start()
    const state = await idle
    expect(states.some((item) => item.activeTaskIds?.includes('task-1'))).toBe(true)
    expect(states.some((item) => item.activeTaskIds === null)).toBe(true)
    expect(state.lastSequence).toBe(1)
    expect(events.some((event) => event.eventType === 'task.started')).toBe(true)
    expect(events.some((event) => event.eventType === 'core.task_activity')).toBe(false)
  })

  it('streams events and tracks the last sequence', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) =>
        command.handshake
          ? [readyFrame(), eventFrame(1, 'task.started'), eventFrame(2, 'task.completed')]
          : []
    })

    const target = createClient(pipeName)
    const states: ShellState[] = []
    target.on('state', (state) => states.push(state))
    const completed = waitForEvent(target, (event) => event.eventType === 'task.completed')
    target.start()
    const event = await completed

    expect(event.sequenceId).toBe(2)
    expect(target.state.lastSequence).toBe(2)
    expect(states.at(-1)?.lastSequence).toBe(2)
    expect(event.executionEvent).toBeNull()
  })

  it('projects a typed ledger event into executionEvent', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) =>
        command.handshake ? [readyFrame(), ledgerEventFrame(1, 'evt-single-1')] : []
    })

    const target = createClient(pipeName)
    const received = waitForEvent(target, (event) => event.executionEvent?.eventId === 'evt-single-1')
    target.start()
    const event = await received

    expect(event.eventType).toBe('ledger.tool_call')
    expect(event.executionEvent?.runScope).toBe('standalone')
    expect(event.executionEvent?.stateAfter).toBe('running')
    expect(event.executionEvent?.body).toEqual({ kind: 'tool_call', tool_name: 'shell' })
  })

  it('projects a typed TaskCheckpoint response without generic payload parsing', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => (command.handshake ? [readyFrame(), taskCheckpointFrame(1)] : [])
    })

    const target = createClient(pipeName)
    const received = waitForEvent(target, (event) => event.taskCheckpoint?.checkpointId === 'checkpoint-1')
    target.start()
    const event = await received

    expect(event.payload).toBe('')
    expect(event.taskCheckpoint?.recoveryDisposition).toBe('blocked')
    expect(event.taskCheckpoint?.refs[0]).toMatchObject({ kind: 'policy_snapshot', id: 'policy-v1' })
    expect(event.taskCheckpointAction).toBeNull()
  })

  it('preserves unseen events when conversation history pages overlap', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          return [
            readyFrame(),
            conversationEventFrame(1),
            conversationEventFrame(2, ['conversation-event-1', 'conversation-event-2'])
          ]
        }
        if (command.resyncRequest) return [resyncEndFrame(2, false)]
        return []
      }
    })

    const target = createClient(pipeName)
    const received: CoreEvent[] = []
    target.on('core-event', (event) => {
      if (event.conversationEventLog?.events[0]?.eventId === 'conversation-event-1') received.push(event)
    })
    target.start()
    await waitForState(target, (state) => state.connection === 'connected')
    await new Promise((resolve) => setTimeout(resolve, 50))

    expect(received).toHaveLength(2)
    expect(received[0]?.payload).toBe('')
    expect(received[0]?.conversationEventLog?.events[0]).toMatchObject({
      conversationId: 'conversation-1',
      clientMessageId: 'client-message-1',
      payload: { content: '[REDACTED]' }
    })
    expect(received[1]?.conversationEventLog?.events.map((event) => event.eventId)).toEqual([
      'conversation-event-1',
      'conversation-event-2'
    ])
  })

  it('projects typed Agent Skills metadata and keeps the generic payload empty', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => (command.handshake ? [readyFrame(), skillCatalogFrame(1)] : [])
    })

    const target = createClient(pipeName)
    const received = waitForEvent(target, (event) => event.skillCatalog?.skills[0]?.skillId === 'reviewer')
    target.start()
    const event = await received

    expect(event.payload).toBe('')
    expect(event.skillCatalog?.skills[0]).toMatchObject({
      skillId: 'reviewer',
      sourceKind: 'project_native',
      contentHash: 'hash-reviewer'
    })
  })

  it('projects a typed Goal list with refs and bounded truncation state', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => (command.handshake ? [readyFrame(), goalListFrame(1)] : [])
    })

    const target = createClient(pipeName)
    const received = waitForEvent(target, (event) => event.goalList?.goals[0]?.goalId === 'goal-1')
    target.start()
    const event = await received

    expect(event.payload).toBe('')
    expect(event.goalList?.truncated).toBe(false)
    expect(event.goalList?.goals[0]).toMatchObject({
      objective: 'Долгая проверка',
      workflowRunIds: ['workflow-1'],
      childRunIds: ['child-1'],
      checkpointId: 'checkpoint-1'
    })
  })

  it('suppresses a repeat delivery of the same typed ledger event_id', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          return [readyFrame(), ledgerEventFrame(1, 'evt-dup-1'), ledgerEventFrame(2, 'evt-dup-1')]
        }
        if (command.resyncRequest) return [resyncEndFrame(2, false)]
        return []
      }
    })

    const target = createClient(pipeName)
    const received: CoreEvent[] = []
    target.on('core-event', (event) => {
      if (event.executionEvent?.eventId === 'evt-dup-1') {
        received.push(event)
      }
    })
    target.start()
    await waitForState(target, (state) => state.connection === 'connected')
    await new Promise((resolve) => setTimeout(resolve, 50))

    expect(received).toHaveLength(1)
  })

  it('keeps suppressing a repeat ledger event_id after a Core generation change', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) =>
        command.handshake
          ? [
              readyFrame(),
              ledgerEventFrame(1, 'evt-epoch-1'),
              // Same durable event_id re-delivered under a new Core instance/epoch.
              ledgerEventFrame(1, 'evt-epoch-1', 'core-instance-2', SESSION_EPOCH + 1)
            ]
          : []
    })

    const target = createClient(pipeName)
    const received: CoreEvent[] = []
    target.on('core-event', (event) => {
      if (event.executionEvent?.eventId === 'evt-epoch-1') {
        received.push(event)
      }
    })
    target.start()
    await waitForState(target, (state) => state.connection === 'resyncing')
    await new Promise((resolve) => setTimeout(resolve, 50))

    expect(received).toHaveLength(1)
  })

  it('refuses an incompatible major version instead of falling back', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) =>
        command.handshake
          ? [
              encodeFrame(
                EventEnvelope.encode({
                  protocol: { major: 2, minor: 0 },
                  eventType: 'core.ready',
                  ready: { protocol: { major: 2, minor: 0 }, coreVersion: '9.9.9' }
                }).finish()
              )
            ]
          : []
    })

    const target = createClient(pipeName)
    const mismatch = waitForState(target, (state) => state.connection === 'version-mismatch')
    target.start()

    expect((await mismatch).protocol).toBeNull()
  })

  it('treats an oversized frame as a protocol error and reconnects', async () => {
    const pipeName = uniquePipeName()
    let connections = 0
    server = await startStubCore(pipeName, {
      onConnection: () => {
        connections += 1
      },
      onCommand: (command, socket) => {
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        if (!command.handshake) {
          return []
        }
        if (connections === 1) {
          // Announce a length above the bounded frame limit.
          const header = Buffer.alloc(4)
          header.writeUInt32LE(8 * 1024 * 1024, 0)
          socket.write(header)
          return []
        }
        return [readyFrame()]
      }
    })

    const target = createClient(pipeName)
    const recovered = waitForState(
      target,
      (state) => state.connection === 'connected' && state.reconnectAttempts === 0
    )
    target.start()
    await recovered

    expect(connections).toBeGreaterThanOrEqual(2)
  })

  it('treats a hole in the sequence numbering as normal and keeps streaming', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          // Retention deletes expired ambient rows, so 2..4 never come back.
          // That is a numbering hole, not lost state: it must not park the
          // client in `state-gap` and drop everything that follows.
          return [readyFrame(), eventFrame(1, 'task.started'), eventFrame(5, 'task.progress')]
        }
        return []
      }
    })

    const target = createClient(pipeName)
    const progress = waitForEvent(target, (event) => event.eventType === 'task.progress')
    target.start()
    await progress

    expect(target.state.lastSequence).toBe(5)
    expect(target.state.connection).not.toBe('state-gap')
  })

  it('aligns the cursor with the retained journal and applies events after a replay gap', async () => {
    const pipeName = uniquePipeName()
    const resyncRequests: Array<{ after: number; snapshot: boolean }> = []
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          return [readyFrame()]
        }
        if (command.resyncRequest) {
          const after = Number(command.resyncRequest.afterSequence ?? 0)
          resyncRequests.push({
            after,
            snapshot: Boolean(command.resyncRequest.includeFullSnapshot)
          })
          if (after === 0) {
            // Core ships the gap first, then the retained page.
            return [
              replayGapFrame(11, 10, 11, 'sequence_retention_exceeded'),
              eventFrame(10, 'task.progress'),
              eventFrame(11, 'task.completed'),
              resyncEndFrame(11, false)
            ]
          }
          // Without the cursor move this follow-up never happens, because the
          // gap leaves `lastSequence` untouched and the guard drops it.
          return [fullSnapshotFrame(11)]
        }
        return []
      }
    })

    const target = createClient(pipeName)
    const completed = waitForEvent(target, (event) => event.eventType === 'task.completed')
    const connected = waitForState(
      target,
      (state) => state.connection === 'connected' && state.lastSequence === 11
    )
    target.start()
    await Promise.all([completed, connected])

    expect(target.state.lastSequence).toBe(11)
    expect(resyncRequests).toEqual([
      { after: 0, snapshot: false },
      { after: 9, snapshot: true }
    ])
  })

  it('stops asking after repeated replay gaps instead of looping forever', async () => {
    const pipeName = uniquePipeName()
    let gapAnswers = 0
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          return [readyFrame()]
        }
        if (command.resyncRequest) {
          gapAnswers += 1
          return [replayGapFrame(40, 10, 40, 'sequence_retention_exceeded')]
        }
        return []
      }
    })

    const target = createClient(pipeName)
    const unrecoverable = waitForState(target, (state) => state.reason === 'replay-gap-unrecoverable')
    target.start()
    const state = await unrecoverable

    expect(state.connection).toBe('state-gap')
    await new Promise((resolve) => setTimeout(resolve, 50))
    expect(gapAnswers).toBe(MAX_REPLAY_GAP_RECOVERIES + 1)
  })

  it('chains resync pages while Core reports more history, then settles once caught up', async () => {
    const pipeName = uniquePipeName()
    const resyncRequests: number[] = []
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) {
          return [readyFrame()]
        }
        if (command.resyncRequest) {
          const after = Number(command.resyncRequest.afterSequence ?? 0)
          resyncRequests.push(after)
          if (after === 0) {
            return [eventFrame(1, 'task.a'), eventFrame(2, 'task.b'), resyncEndFrame(2, true)]
          }
          return [eventFrame(3, 'task.c'), resyncEndFrame(3, false)]
        }
        return []
      }
    })

    const target = createClient(pipeName)
    const connected = waitForState(target, (state) => state.connection === 'connected' && state.lastSequence === 3)
    target.start()
    const state = await connected

    expect(resyncRequests).toEqual([0, 2])
    expect(state.lastSequence).toBe(3)
  })

  it('reconnects with bounded backoff after Core disconnects', async () => {
    const pipeName = uniquePipeName()
    let connections = 0
    server = await startStubCore(pipeName, {
      onConnection: () => {
        connections += 1
      },
      onCommand: (command, socket) => {
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        if (!command.handshake) {
          return []
        }
        if (connections === 1) {
          socket.destroy()
          return []
        }
        return [readyFrame()]
      }
    })

    const target = createClient(pipeName)
    const reconnecting = waitForState(target, (state) => state.connection === 'reconnecting')
    target.start()
    await reconnecting
    await waitForState(target, (state) => state.connection === 'connected')

    expect(connections).toBeGreaterThanOrEqual(2)
  })

  it('resets the replay cursor when a new generation sends ready after reconnect', async () => {
    const pipeName = uniquePipeName()
    const cursors: number[] = []
    let connections = 0
    server = await startStubCore(pipeName, {
      onConnection: () => { connections += 1 },
      onCommand: (command, socket) => {
        if (command.handshake) {
          return connections === 1 ? [readyFrame()] : [readyFrame(0, 'core-instance-2', SESSION_EPOCH + 1)]
        }
        if (command.resyncRequest) {
          cursors.push(Number(command.resyncRequest.afterSequence ?? 0))
          if (connections === 1) {
            setTimeout(() => socket.destroy(), 20)
            return [eventFrame(42, 'task.progress'), resyncEndFrame(42, false)]
          }
          return [encodeFrame(EventEnvelope.encode({
            protocol: { major: 1, minor: 0 },
            sequenceId: 2,
            eventType: 'resync.end',
            payload: new TextEncoder().encode(JSON.stringify({ more_available: false, latest_sequence: 2 })),
            coreInstanceId: 'core-instance-2',
            sessionEpoch: SESSION_EPOCH + 1
          }).finish())]
        }
        return []
      }
    })
    const target = createClient(pipeName)
    const connected = waitForState(target, (state) => state.connection === 'connected' && state.lastSequence === 2)
    target.start()
    await connected
    expect(cursors).toEqual([0, 0])
  })

  it('answers the nonce with an HMAC proof bound to role and client id', async () => {
    const pipeName = uniquePipeName()
    let proof = ''
    let role = ''
    let nonce = ''
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        if (!command.handshake) {
          return []
        }
        proof = command.handshake.proof ?? ''
        role = command.handshake.clientRole ?? ''
        nonce = command.handshake.nonce ?? ''
        return [readyFrame()]
      }
    })

    const target = createClient(pipeName, TEST_SECRET)
    const connected = waitForState(target, (state) => state.connection === 'connected')
    target.start()
    await connected

    expect(nonce).toBe(TEST_NONCE)
    expect(role).toBe('shell')
    expect(proof).toBe(
      createHmac('sha256', Buffer.from(TEST_SECRET, 'utf8'))
        .update(`shell
test-shell
${TEST_NONCE}`, 'utf8')
        .digest('hex')
    )
  })

  it('sends nothing before Core issues a nonce', async () => {
    const pipeName = uniquePipeName()
    let commands = 0
    server = await startStubCore(pipeName, {
      issueChallenge: false,
      onCommand: () => {
        commands += 1
        return []
      }
    })

    const target = createClient(pipeName, TEST_SECRET)
    target.start()
    await new Promise((resolve) => setTimeout(resolve, 200))

    expect(commands).toBe(0)
    expect(target.state.connection).not.toBe('connected')
  })

  it('stops retrying after Core keeps rejecting the handshake', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => (command.handshake ? [rejectedFrame()] : [])
    })

    const target = createClient(pipeName, TEST_SECRET)
    const fatal = waitForState(target, (state) => state.connection === 'fatal')
    target.start()

    expect((await fatal).reason).toBe('auth-rejected')
  })

  it('rejects commands with a controlled failure once the queue is full', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, { onCommand: () => [] })

    const target = createClient(pipeName)
    // Never started: the socket is absent, so everything stays queued and the
    // bounded queue must reject rather than grow without limit.
    const results = new Set<string>()
    for (let index = 0; index < 400; index += 1) {
      results.add(target.send({ stopTask: { taskId: `task-${index}` } }))
    }
    expect(results.has('queued')).toBe(true)
    expect(results.has('queue-full')).toBe(true)
  })

  it('suppresses transient disconnect and socket-error states during a planned restart', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) return [readyFrame()]
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        return []
      }
    })

    const target = new CorePipeClient({
      launch: launchContext(pipeName),
      connectTimeoutMs: 2_000,
      handshakeTimeoutMs: 2_000,
      plannedRestartGraceMs: 2_000,
      plannedRestartRetryMs: 30,
      backoff: { baseMs: 20, maxMs: 60, jitterRatio: 0 }
    })
    client = target

    const initialConnected = waitForState(target, (state) => state.connection === 'connected')
    target.start()
    await initialConnected

    const observed: ShellState[] = []
    target.on('state', (state) => observed.push(state))

    const closing = server
    server = null
    target.beginPlannedRestart()
    await new Promise<void>((resolve) => closing.close(() => resolve()))

    const readyPromise = target.waitForConnected()
    target.start()

    await new Promise((resolve) => setTimeout(resolve, 90))
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) return [readyFrame()]
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        return []
      }
    })

    expect(await readyPromise).toBe(true)
    expect(observed.some((s) => s.connection === 'starting' || s.connection === 'connecting' || s.connection === 'reconnecting')).toBe(false)
    expect(observed.some((s) => s.reason === 'socket-error')).toBe(false)
    expect(observed.every((s) => s.reconnectAttempts === 0)).toBe(true)
  })

  it('surfaces the suppressed reconnect state if a planned restart exceeds its grace window', async () => {
    const pipeName = uniquePipeName()
    server = await startStubCore(pipeName, {
      onCommand: (command) => {
        if (command.handshake) return [readyFrame()]
        if (command.resyncRequest) return [resyncEndFrame(0, false)]
        return []
      }
    })

    const target = new CorePipeClient({
      launch: launchContext(pipeName),
      connectTimeoutMs: 2_000,
      handshakeTimeoutMs: 2_000,
      plannedRestartGraceMs: 120,
      plannedRestartRetryMs: 30,
      backoff: { baseMs: 20, maxMs: 60, jitterRatio: 0 }
    })
    client = target

    const initialConnected = waitForState(target, (state) => state.connection === 'connected')
    target.start()
    await initialConnected

    const closing = server
    server = null
    const reconnecting = waitForState(target, (state) => state.connection === 'reconnecting')
    target.beginPlannedRestart()
    await new Promise<void>((resolve) => closing.close(() => resolve()))

    const readyPromise = target.waitForConnected(500)
    target.start()

    expect(await readyPromise).toBe(false)
    expect(['socket-error', 'Ожидание запуска Core']).toContain((await reconnecting).reason)
  })
})
