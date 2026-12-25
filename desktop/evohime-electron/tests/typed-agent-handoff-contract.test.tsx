/** @vitest-environment jsdom */
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, test, vi } from 'vitest'
import { TypedAgentHandoffContractPanel } from '../src/renderer/src/TypedAgentHandoffContractPanel'

const invoke = vi.hoisted(() => vi.fn(async (_command: string, _payload: unknown) => ({ ok: true, value: { accepted: true } })))
vi.mock('../src/renderer/src/shell-api', () => ({ useShellApi: () => ({ invoke }) }))
afterEach(() => { cleanup(); invoke.mockClear() })

test('handoff panel displays lifecycle without authority fields', () => {
  render(<TypedAgentHandoffContractPanel connection="disconnected" events={[]} />)
  expect(screen.getByText(/Lifecycle ownership transfer/)).toBeTruthy()
  expect(screen.queryByText(/capabilities не наследуются/)).toBeTruthy()
  expect(screen.queryByLabelText('Actor')).toBeNull()
})

test('get does not require actor or packet, transition uses observed revision and exact retry key', async () => {
  const view = render(<TypedAgentHandoffContractPanel connection="connected" events={[]} />)
  fireEvent.change(screen.getByLabelText('Handoff ID'), { target: { value: 'handoff-test' } })
  fireEvent.click(screen.getAllByRole('button')[2]!)
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('core.typedAgentHandoffContract', expect.objectContaining({
    operation: 'get', handoffId: 'handoff-test', packetJson: '', actor: '', reason: '', expectedVersion: 0
  })))
  invoke.mockClear()
  fireEvent.change(screen.getByLabelText('Reason'), { target: { value: 'operator revoke' } })
  fireEvent.change(screen.getByLabelText('Packet JSON / next state JSON'), { target: { value: '"revoked"' } })
  fireEvent.click(screen.getAllByRole('button')[1]!)
  expect(invoke).not.toHaveBeenCalled()
  view.rerender(<TypedAgentHandoffContractPanel connection="connected" events={[
    { eventType: 'typed_agent_handoff_contract.result', payload: JSON.stringify({ handoff_id: 'other', version: 99 }) },
    { eventType: 'typed_agent_handoff_contract.result', payload: JSON.stringify({ handoff_id: 'handoff-test', version: 4 }) }
  ]} />)
  fireEvent.click(screen.getAllByRole('button')[1]!)
  fireEvent.click(screen.getAllByRole('button')[1]!)
  await waitFor(() => expect(invoke).toHaveBeenCalledTimes(2))
  const first = invoke.mock.calls[0]?.[1]
  expect(first).toMatchObject({ operation: 'transition', handoffId: 'handoff-test', expectedVersion: 4, actor: 'local-controller' })
  expect(invoke.mock.calls[1]?.[1]).toEqual(first)
})

test('project proposal requires a resolved target and explicit read-only confirmation', async () => {
  const view = render(<TypedAgentHandoffContractPanel connection="connected" events={[]} />)
  fireEvent.change(screen.getByLabelText('Handoff ID'), { target: { value: 'handoff-test' } })
  view.rerender(<TypedAgentHandoffContractPanel connection="connected" events={[
    { eventType: 'typed_agent_handoff_contract.result', payload: JSON.stringify({ handoff_id: 'handoff-test', version: 1, state: 'proposed' }) }
  ]} />)
  fireEvent.change(screen.getByLabelText('Project ID'), { target: { value: 'project-a' } })
  fireEvent.change(screen.getByLabelText('Personal task ID'), { target: { value: 'personal-task' } })
  fireEvent.click(screen.getByRole('button', { name: 'Prepare project target' }))
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('core.typedAgentHandoffContract', expect.objectContaining({
    operation: 'prepare_project', expectedVersion: 1, packetJson: JSON.stringify({ project_id: 'project-a', source_task_id: 'personal-task' })
  })))
  invoke.mockClear()
  const digest = 'a'.repeat(64)
  view.rerender(<TypedAgentHandoffContractPanel connection="connected" events={[
    { eventType: 'typed_agent_handoff_contract.result', payload: JSON.stringify({ handoff_id: 'handoff-test', version: 2, state: 'proposed' }) },
    { eventType: 'typed_agent_handoff_contract.result', payload: JSON.stringify({ handoff_id: 'handoff-test', version: 2, state: 'proposed', target: {
      project: { project_id: 'project-a', project_title: 'Project A', canonical_workspace: 'C:/registered/project-a' },
      source: { task_id: 'personal-task' }, permission_mode: 'read_only', objective: 'Review project', proposal_digest: digest
    } }) }
  ]} />)
  expect(screen.getByText('C:/registered/project-a')).toBeTruthy()
  const confirm = screen.getByRole('button', { name: 'Confirm project proposal' }) as HTMLButtonElement
  expect(confirm.disabled).toBe(true)
  fireEvent.click(confirm)
  expect(invoke).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('checkbox'))
  expect(confirm.disabled).toBe(false)
  fireEvent.click(confirm)
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('core.typedAgentHandoffContract', expect.objectContaining({
    operation: 'confirm_project', expectedVersion: 2, packetJson: JSON.stringify({ proposal_digest: digest })
  })))
})

test('metadata consent does not dispatch until a separate exact read-only launch is acknowledged', async () => {
  const view = render(<TypedAgentHandoffContractPanel connection="connected" events={[]} />)
  fireEvent.change(screen.getByLabelText('Handoff ID'), { target: { value: 'handoff-test' } })
  const digest = 'b'.repeat(64)
  view.rerender(<TypedAgentHandoffContractPanel connection="connected" events={[
    { eventType: 'typed_agent_handoff_contract.result', payload: JSON.stringify({ handoff_id: 'handoff-test', version: 3, state: 'accepted', target: {
      project: { project_id: 'project-a', project_title: 'Project A', canonical_workspace: 'C:/registered/project-a' },
      source: { task_id: 'personal-task' }, permission_mode: 'read_only', objective: 'Review project', proposal_digest: digest
    } }) }
  ]} />)
  const launch = screen.getByRole('button', { name: 'Запустить рабочий чат' }) as HTMLButtonElement
  expect(launch.disabled).toBe(true)
  fireEvent.click(launch)
  expect(invoke).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('checkbox'))
  expect(launch.disabled).toBe(false)
  fireEvent.click(launch)
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('core.typedAgentHandoffContract', expect.objectContaining({
    operation: 'launch_project', expectedVersion: 3,
    packetJson: JSON.stringify({ proposal_digest: digest, confirm_read_only_execution: true })
  })))
  view.rerender(<TypedAgentHandoffContractPanel connection="connected" events={[
    { eventType: 'typed_agent_handoff_contract.result', payload: JSON.stringify({ handoff_id: 'handoff-test', version: 5, state: 'active', dispatch_state: 'dispatched', local_chat_materialized: true, local_chat_id: 'delegated-chat-id' }) }
  ]} />)
  expect(screen.getByText('Рабочий чат создан: delegated-chat-id')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Запустить рабочий чат' })).toBeNull()
})
