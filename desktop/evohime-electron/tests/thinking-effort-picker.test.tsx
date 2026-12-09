// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { ThinkingEffortPicker } from '../src/renderer/src/ThinkingEffortPicker'

afterEach(() => cleanup())

describe('thinking effort picker', () => {
  it('changes reasoning effort independently of model selection', async () => {
    const onChange = vi.fn()
    render(<ThinkingEffortPicker value="auto" onChange={onChange} />)

    await userEvent.click(screen.getByRole('button', { name: 'Усилие размышления' }))
    await userEvent.click(screen.getByRole('option', { name: 'Высокий' }))

    expect(onChange).toHaveBeenCalledTimes(1)
    expect(onChange).toHaveBeenCalledWith('high')
  })
})
