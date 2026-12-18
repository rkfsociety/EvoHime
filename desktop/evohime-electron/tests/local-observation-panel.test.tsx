// @vitest-environment jsdom
import { cleanup, render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, it, vi } from 'vitest'
import { LocalObservationPanel } from '../src/renderer/src/LocalObservationPanel'

const invoke = vi.hoisted(() => vi.fn(async () => ({ ok: true, value: { accepted: true } })))
vi.mock('../src/renderer/src/shell-api', () => ({ useShellApi: () => ({ invoke }) }))
afterEach(() => { cleanup(); invoke.mockClear() })

it('resumes a paused local observation', async () => {
  render(<LocalObservationPanel connected events={[{
    sequenceId: 0, taskId: '', eventType: 'local.observation',
    payload: JSON.stringify({ active: true, paused: true, status: 'paused', last_success: null })
  }]} />)
  expect(screen.getByText('На паузе')).toBeTruthy()
  await userEvent.click(screen.getByRole('button', { name: 'Продолжить' }))
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('observation.command', {
    operation: 'resume', settingsJson: ''
  }))
})
