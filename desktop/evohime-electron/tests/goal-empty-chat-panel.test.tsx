// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'

import type { CoreEvent } from '../src/shared/api'
import { TaskTimeline } from '../src/renderer/src/TaskTimeline'

const activeGoal = {
  schemaVersion: 1,
  goalId: 'goal-empty-chat',
  version: 1,
  workspaceId: 'workspace-1',
  chatId: 'chat-empty',
  objective: 'Проверить отображение цели',
  successCriteria: [],
  status: 'active',
  progressSummary: '0 из 0 критериев подтверждено',
  completedCriteria: [],
  remainingCriteria: [],
  blockers: [],
  nextAction: '',
  workflowRunIds: [],
  childRunIds: [],
  checkpointId: '',
  tokenBudget: 0,
  costBudgetMicros: 0,
  continuationBudget: 4,
  createdAtMs: 1,
  updatedAtMs: 1,
  contentHash: 'goal-hash',
  recoveryWarning: '',
  errorCode: ''
} as const

afterEach(() => {
  cleanup()
  delete (window as unknown as { evohime?: unknown }).evohime
})

describe('pinned goal in an empty chat', () => {
  it('keeps the goal panel attached above the composer until Core marks it completed', async () => {
    ;(window as unknown as { evohime: unknown }).evohime = {
      v1: {
        apiVersion: 1,
        invoke: async (command: string) => command === 'chat.open'
          ? { ok: true, value: { id: 'chat-empty', workspacePath: 'D:/repo', title: '', createdMs: 1, updatedMs: 1, taskIds: [], messages: [] } }
          : command === 'chat.list'
            ? { ok: true, value: [] }
          : ({ ok: true, value: { accepted: true } }),
        subscribe: () => () => {},
        writeClipboardText: async () => true
      }
    }
    const event = {
      sequenceId: 1,
      taskId: '',
      eventType: 'goal.list',
      payload: '',
      executionEvent: null,
      goalList: { schemaVersion: 1, workspaceId: 'workspace-1', goals: [activeGoal], errorCode: '' }
    } as unknown as CoreEvent

    const view = render(
      <TaskTimeline
        connection="connected"
        events={[event]}
        workspace="D:/repo"
        chatId="chat-empty"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )

    const goalBar = await waitFor(() => {
      const element = screen.getByTestId('pinned-goal-bar')
      expect(element.closest('.composer')).not.toBeNull()
      return element
    })
    expect(screen.getByText('Проверить отображение цели')).toBeTruthy()
    expect(goalBar.closest('.composer')?.firstElementChild).toBe(goalBar)

    const completedGoal = { ...activeGoal, status: 'completed' }
    view.rerender(
      <TaskTimeline
        connection="connected"
        events={[{
          sequenceId: 2,
          taskId: '',
          eventType: 'goal.list',
          payload: '',
          executionEvent: null,
          goalList: { schemaVersion: 1, workspaceId: 'workspace-1', goals: [completedGoal], errorCode: '' }
        } as unknown as CoreEvent]}
        workspace="D:/repo"
        chatId="chat-empty"
        onChatTouched={() => {}}
        onChatOpened={() => {}}
        identityName={null}
        chatRevision={0}
      />
    )
    await waitFor(() => expect(screen.queryByTestId('pinned-goal-bar')).toBeNull())
  })
})
