// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, it, vi } from 'vitest'
import { ActivityObservationPanel, ActivityIndicator } from '../src/renderer/src/ActivityObservationPanel'

const invoke = vi.hoisted(() => vi.fn(async () => ({ ok: true, value: { accepted: true } })))
vi.mock('../src/renderer/src/shell-api', () => ({ useShellApi: () => ({ invoke }) }))
afterEach(() => { cleanup(); invoke.mockClear() })

const event = {
  sequenceId: 0, taskId: '', eventType: 'local.activity',
  payload: JSON.stringify({ active: true, paused: false, status: 'watching',
    entries: [{ start: 1800000000000, end: 1800000000000, app: 'CAD', kind: 'Показано окно сохранения', evidence: 'observed', count: 1 }] })
}

it('shows evidence and pauses or stops the session', async () => {
  render(<ActivityObservationPanel connected events={[event]} />)
  expect(screen.getByText(/Показано окно сохранения/)).toBeTruthy()
  await userEvent.click(screen.getByRole('button', { name: 'Пауза' }))
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('observation.command', {
    operation: 'activity.pause', settingsJson: ''
  }))
  await userEvent.click(screen.getByRole('button', { name: 'Остановить' }))
  expect(invoke).toHaveBeenCalledWith('observation.command', { operation: 'activity.stop', settingsJson: '' })
})

it('shows an active session outside the scheduled view', () => {
  render(<ActivityIndicator connected events={[event]} open={() => {}} />)
  expect(screen.getByRole('button', { name: /Наблюдение/ })).toBeTruthy()
})
