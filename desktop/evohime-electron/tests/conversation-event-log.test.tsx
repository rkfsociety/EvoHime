import { describe, expect, it } from 'vitest'

import {
  addOptimisticMessage,
  applyInitialConversationHistory,
  applyConversationEvents,
  batchAssistantDeltas,
  conversationEvents,
  conversationEventsToCoreEvents,
  createConversationProjection,
  prependConversationEvents,
  projectUsage,
  resumeAtRetainedBoundary
} from '../src/renderer/src/conversation-projection'
import type { ConversationEventProjection } from '../src/shared/api'

function event(sequence: number, eventId: string, kind: string, payload: unknown = {}, clientMessageId = ''): ConversationEventProjection {
  return {
    schemaVersion: 1,
    conversationId: 'conversation-1',
    eventId,
    sequence,
    timestampMs: sequence,
    kind,
    category: kind === 'usage_snapshot' ? 'usage' : 'message',
    payload,
    correlationId: '',
    causationId: '',
    taskId: 'task-1',
    runId: 'task-1',
    turnId: 'task-1',
    clientMessageId,
    persistenceClass: kind === 'assistant_message_delta' ? 'transient_stream' : 'durable',
    sensitivity: 'internal'
  }
}

describe('conversation projection', () => {
  it('ignores exact duplicates and reports gaps and sequence conflicts', () => {
    let state = createConversationProjection('conversation-1')
    state = applyConversationEvents(state, [event(1, 'event-1', 'task_started')])
    expect(applyConversationEvents(state, [event(1, 'event-1', 'task_started')])).toEqual(state)
    expect(applyConversationEvents(state, [event(1, 'event-1', 'task_started', { changed: true })]).sync.state).toBe('conflict')
    expect(applyConversationEvents(state, [event(3, 'event-3', 'task_completed')]).sync).toEqual({
      state: 'gap', expectedSequence: 2, receivedSequence: 3
    })
    expect(applyConversationEvents(state, [event(1, 'corrupt', 'task_started')]).sync.state).toBe('conflict')
  })

  it('indexes events within a page before checking duplicate IDs and sequences', () => {
    const projected = applyConversationEvents(createConversationProjection('conversation-1'), [
      event(1, 'event-1', 'task_started'),
      event(2, 'event-2', 'task_progress'),
      event(2, 'corrupt-event-2', 'task_progress')
    ])
    expect(projected.liveEvents.map((item) => item.sequence)).toEqual([1, 2])
    expect(projected.sync).toEqual({ state: 'conflict', sequence: 2 })
  })

  it('keeps startup gaps quiet until initial history arrives, then clears a recovered gap', () => {
    const starting = applyConversationEvents(
      createConversationProjection('conversation-1'),
      [event(2, 'event-2', 'task_started')]
    )
    expect(starting.sync.state).toBe('gap')
    expect(starting.historyReady).toBe(false)

    const recovered = applyInitialConversationHistory(starting, [
      event(1, 'event-1', 'user_message_accepted'),
      event(2, 'event-2', 'task_started')
    ])
    expect(recovered.historyReady).toBe(true)
    expect(recovered.lastSequence).toBe(2)
    expect(recovered.sync.state).toBe('complete')
  })

  it('preserves a startup gap when initial history does not contain the missing event', () => {
    const starting = applyConversationEvents(
      createConversationProjection('conversation-1'),
      [event(2, 'event-2', 'task_started')]
    )
    const incomplete = applyInitialConversationHistory(starting, [event(1, 'event-1', 'user_message_accepted')])
    expect(incomplete.historyReady).toBe(true)
    expect(incomplete.sync).toEqual({ state: 'gap', expectedSequence: 1, receivedSequence: 2 })
  })

  it('reconciles optimistic messages only by stable client id', () => {
    let state = addOptimisticMessage(
      createConversationProjection('conversation-1'),
      { clientMessageId: 'client-1', taskId: 'task-1', content: 'одинаково', status: 'sending' }
    )
    state = addOptimisticMessage(
      state,
      { clientMessageId: 'client-2', taskId: 'task-2', content: 'одинаково', status: 'sending' }
    )
    state = applyConversationEvents(state, [event(1, 'event-1', 'user_message_accepted', { content: 'одинаково' }, 'client-1')])
    expect(state.optimistic.map((message) => message.clientMessageId)).toEqual(['client-2'])
  })

  it('batches deltas in order, flushes on finalize and aggregates usage purposes', () => {
    const events = [
      event(1, 'd1', 'assistant_message_delta', { content: 'a' }),
      event(2, 'd2', 'assistant_message_delta', { content: 'b' }),
      event(3, 'f1', 'assistant_message_finalized', { content: 'ab' }),
      event(4, 'u1', 'usage_snapshot', { source: 'main_model', input_tokens: 4, output_tokens: 2 }),
      event(5, 'u2', 'usage_snapshot', { source: 'reviewer', input_tokens: 3, output_tokens: 1 })
    ]
    expect(batchAssistantDeltas(events).map((item) => item.content)).toEqual(['ab', 'ab'])
    expect(projectUsage(events)).toEqual({ inputTokens: 7, outputTokens: 3, bySource: { main_model: 6, reviewer: 4 } })
  })

  it('shows the safe failure code from the durable conversation projection', () => {
    const events = [
      event(1, 'failure-1', 'assistant_message_failed', {
        error_code: 'client_blocked',
        source: 'electron_transport',
        operation: 'network.request'
      })
    ]
    expect(batchAssistantDeltas(events)).toMatchObject([
      { kind: 'failed', content: 'client_blocked' }
    ])
  })

  it('projects task terminal events for lifecycle tracking', () => {
    const events = conversationEventsToCoreEvents([
      event(1, 'start', 'assistant_message_started', { prompt: 'start' }),
      event(2, 'final', 'assistant_message_finalized', { content: 'done' }),
      event(3, 'failure', 'task_failed', { error_code: 'timeout' })
    ])
    expect(events.map((item) => item.eventType)).toEqual(['task.started', 'task.completed', 'task.failed'])
    expect(JSON.parse(events[0]?.payload ?? '{}')).toEqual({ prompt: 'start' })
    expect(JSON.parse(events[1]?.payload ?? '{}')).toEqual({ final_message: 'done' })
  })

  it('preserves typed terminal status in durable completion projections', () => {
    const events = conversationEventsToCoreEvents([
      event(1, 'final', 'assistant_message_finalized', { content: 'Неполный ответ.' }),
      event(2, 'status', 'task_completed', { terminal_status: 'partial' })
    ])
    expect(events.map((item) => item.eventType)).toEqual(['task.completed', 'task.completed'])
    expect(JSON.parse(events[0]?.payload ?? '{}')).toEqual({ final_message: 'Неполный ответ.' })
    expect(JSON.parse(events[1]?.payload ?? '{}')).toMatchObject({ terminal_status: 'partial' })
  })

  it('never applies events from another conversation', () => {
    const other = { ...event(1, 'foreign', 'task_started'), conversationId: 'conversation-2' }
    const state = applyConversationEvents(createConversationProjection('conversation-1'), [other])
    expect(state.historyEvents).toEqual([])
    expect(state.liveEvents).toEqual([])
  })

  it('resumes from the earliest retained sequence after cursor expiry', () => {
    const expired = {
      ...createConversationProjection('conversation-1'),
      sync: { state: 'cursor-expired' as const, earliestAvailableSequence: 5 }
    }
    const resumed = applyConversationEvents(resumeAtRetainedBoundary(expired, 5), [event(5, 'event-5', 'task_started')])
    expect(resumed.lastSequence).toBe(5)
    expect(resumed.sync.state).toBe('complete')
  })

  it('prepends an older page without moving the live cursor', () => {
    const current = applyConversationEvents(createConversationProjection('conversation-1'), [event(1, 'event-1', 'task_started')])
    const projected = prependConversationEvents(current, [event(0, 'event-0', 'task_started')])
    expect(projected.historyEvents.map((item) => item.sequence)).toEqual([0])
    expect(projected.liveEvents.map((item) => item.sequence)).toEqual([1])
    expect(projected.lastSequence).toBe(1)
  })

  it('merges paged history and live events in sequence order', () => {
    let state = applyInitialConversationHistory(createConversationProjection('conversation-1'), [
      event(3, 'event-3', 'task_progress'),
      event(4, 'event-4', 'task_progress')
    ])
    state = applyConversationEvents(state, [event(5, 'event-5', 'task_progress')])
    state = prependConversationEvents(state, [
      event(1, 'event-1', 'task_started'),
      event(2, 'event-2', 'task_progress')
    ])
    const events = conversationEvents(state)
    expect(events.map((item) => item.sequence)).toEqual([1, 2, 3, 4, 5])
    expect(conversationEvents(state)).toBe(events)
    expect(state.lastSequence).toBe(5)
  })

  it('keeps loaded history when live events arrive and isolates Core generations in the cache key', () => {
    const first = createConversationProjection('conversation-1', 'core-a:1:1')
    const events = Array.from({ length: 600 }, (_, index) => event(index + 1, `event-${index + 1}`, 'task_progress'))
    const loaded = applyInitialConversationHistory(first, events)
    const projected = applyConversationEvents(loaded, [event(601, 'event-601', 'task_progress')])
    expect(projected.historyEvents).toHaveLength(600)
    expect(projected.liveEvents.map((item) => item.sequence)).toEqual([601])
    expect(projected.historyEvents[0]?.sequence).toBe(1)
    expect(projected.lastSequence).toBe(601)
    expect(projected.cacheKey).toBe('core-a:1:1')
    const fresh = createConversationProjection('conversation-1', 'core-b:2:1')
    expect(fresh.historyEvents).toEqual([])
    expect(fresh.liveEvents).toEqual([])

    const liveOnly = applyConversationEvents(
      createConversationProjection('conversation-1'),
      events
    )
    expect(liveOnly.liveEvents).toHaveLength(600)
    expect(liveOnly.liveEvents[0]?.sequence).toBe(1)
  })

  it('advances the cursor over known duplicates so a catch-up page bridges the gap', () => {
    let state = applyConversationEvents(createConversationProjection('conversation-1'), [
      event(1, 'event-1', 'task_started')
    ])
    state = prependConversationEvents(state, [event(2, 'event-2', 'task_progress')])
    state = applyConversationEvents(state, [
      event(2, 'event-2', 'task_progress'),
      event(3, 'event-3', 'task_completed')
    ])
    expect(state.sync.state).toBe('complete')
    expect(state.lastSequence).toBe(3)
    expect(conversationEvents(state).map((item) => item.sequence)).toEqual([1, 2, 3])
  })

  it('backfills unknown events below the cursor instead of dropping them', () => {
    let state = applyInitialConversationHistory(createConversationProjection('conversation-1'), [
      event(3, 'event-3', 'task_progress'),
      event(4, 'event-4', 'task_completed')
    ])
    expect(state.lastSequence).toBe(4)
    state = applyConversationEvents(state, [
      event(1, 'event-1', 'user_message_accepted'),
      event(2, 'event-2', 'task_started'),
      event(3, 'event-3', 'task_progress'),
      event(4, 'event-4', 'task_completed')
    ])
    expect(state.lastSequence).toBe(4)
    expect(state.historyReady).toBe(true)
    expect(state.sync.state).toBe('complete')
    expect(conversationEvents(state).map((item) => item.sequence)).toEqual([1, 2, 3, 4])
  })

  it('retains the complete live event history, including tool traffic', () => {
    const events = [
      event(1, 'user-1', 'user_message_accepted', { content: 'вопрос' }),
      ...Array.from({ length: 399 }, (_, index) => event(index + 2, `progress-${index + 2}`, 'task_progress')),
      event(401, 'done-1', 'task_completed', {})
    ]
    const projected = conversationEvents(applyConversationEvents(createConversationProjection('conversation-1'), events))
    expect(projected).toHaveLength(401)
    expect(projected[0]?.eventId).toBe('user-1')
    expect(projected[projected.length - 1]?.kind).toBe('task_completed')
    expect(projected.some((item) => item.sequence === 2)).toBe(true)
  })

  it('heals a covered gap once history supplies the missing events', () => {
    let state = applyConversationEvents(createConversationProjection('conversation-1'), [
      event(1, 'event-1', 'task_started')
    ])
    state = applyConversationEvents(state, [event(3, 'event-3', 'task_completed')])
    expect(state.sync).toEqual({ state: 'gap', expectedSequence: 2, receivedSequence: 3 })
    state = prependConversationEvents(state, [
      event(2, 'event-2', 'task_progress'),
      event(3, 'event-3', 'task_completed')
    ])
    state = applyConversationEvents(state, [])
    expect(state.sync.state).toBe('complete')
    expect(state.lastSequence).toBe(3)
    expect(conversationEvents(state).map((item) => item.sequence)).toEqual([1, 2, 3])
  })
})
