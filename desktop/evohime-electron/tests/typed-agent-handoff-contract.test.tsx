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
