// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it } from 'vitest'

import { ActivityLine } from '../src/renderer/src/ActivityLine'

/**
 * The activity line is what the user watches while the agent works, so it must
 * read as Russian prose and must not push the answer off screen: many calls
 * collapse into one line whose details are opened on demand.
 */

afterEach(() => cleanup())

describe('activity line', () => {
  it('keeps the summary line stable without a flickering subline while a call is running', () => {
    render(<ActivityLine calls={[{ tool: 'read', output: null, running: true }]} running active />)

    const summaryButton = screen.getByRole('button', { name: /1 действие · читаю файл/ })
    expect(summaryButton).toBeTruthy()
    expect(summaryButton.textContent).not.toContain('Выполняю:')
    expect(screen.queryByText(/Выполняю:/)).toBeNull()
    expect(screen.queryByText(/Последнее:/)).toBeNull()
    expect(screen.queryByText('read')).toBeNull()
  })

  it('hides any subline between consecutive calls when nothing is currently running', () => {
    render(
      <ActivityLine
        running={false}
        active
        calls={[
          { tool: 'git_status', output: 'clean', running: false },
          { tool: 'git_list_changed_files', output: 'src/app.ts', running: false }
        ]}
      />
    )

    expect(
      screen.getByRole('button', { name: /2 действия · проверяю состояние репозитория, смотрю изменённые файлы/ })
    ).toBeTruthy()
    expect(screen.queryByText(/Последнее:/)).toBeNull()
    expect(screen.queryByText(/Выполняю:/)).toBeNull()
    expect(screen.queryByText('Смотрю изменённые файлы')).toBeNull()
  })

  it('shows running status only after expanding the full call list', async () => {
    render(
      <ActivityLine
        running
        active
        calls={[{ tool: 'git_log', output: null, running: true }]}
      />
    )

    expect(screen.queryByText(/Выполняю:/)).toBeNull()
    expect(screen.queryByText('выполняется…')).toBeNull()
    await userEvent.click(screen.getByRole('button', { name: /1 действие · смотрю историю коммитов/ }))
    expect(screen.getByRole('button', { name: /Смотрю историю коммитов/ })).toBeTruthy()
    expect(screen.getByText('выполняется…')).toBeTruthy()
  })

  it('hides the call list initially, then expands the list and individual call outputs on demand', async () => {
    render(
      <ActivityLine
        running={false}
        calls={[
          { tool: 'list_dir', output: 'src-list-output', running: false },
          { tool: 'read', output: '# EvoHime', running: false }
        ]}
      />
    )

    const summaryButton = screen.getByRole('button', {
      name: /2 действия · смотрю содержимое папки, читаю файл/
    })
    expect(summaryButton).toBeTruthy()
    expect(summaryButton.getAttribute('aria-expanded')).toBe('false')

    // Neither the list of calls nor their outputs are visible until expanded.
    expect(screen.queryByText('Смотрю содержимое папки')).toBeNull()
    expect(screen.queryByText('Читаю файл')).toBeNull()
    expect(screen.queryByText('src-list-output')).toBeNull()
    expect(screen.queryByText('# EvoHime')).toBeNull()

    await userEvent.click(summaryButton)

    expect(summaryButton.getAttribute('aria-expanded')).toBe('true')
    const listStep = screen.getByRole('button', { name: /Смотрю содержимое папки/ })
    const readStep = screen.getByRole('button', { name: /Читаю файл/ })
    expect(listStep.getAttribute('aria-expanded')).toBe('false')
    expect(readStep.getAttribute('aria-expanded')).toBe('false')
    expect(screen.queryByText('src-list-output')).toBeNull()
    expect(screen.queryByText('# EvoHime')).toBeNull()

    await userEvent.click(readStep)

    expect(readStep.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getByText('# EvoHime')).toBeTruthy()
    expect(screen.queryByText('src-list-output')).toBeNull()
  })

  it('keeps task state above a chronologically ordered open journal', () => {
    const { container } = render(<ActivityLine running active journal open executionDetails={<div>В работе</div>}
      calls={[{tool:'read',output:'готово',running:false},{tool:'grep',output:null,running:true}]} />)
    const journal = container.querySelector('.activity__journal-content')
    expect(journal?.firstElementChild?.textContent).toBe('В работе')
    expect(journal?.querySelector('li:last-child')?.textContent).toContain('выполняется…')
    expect(journal?.querySelectorAll('li')).toHaveLength(2)
  })

  it('follows new journal events, respects scrolling away, and resumes at the bottom', () => {
    const call = { tool: 'read', output: 'source', running: false } as const
    const { container, rerender } = render(<ActivityLine active running journal open calls={[call]} />)
    const scroll = container.querySelector<HTMLDivElement>('.activity__journal-content')!
    let height = 600
    let top = 0
    Object.defineProperties(scroll, {
      scrollHeight: { configurable: true, get: () => height },
      clientHeight: { configurable: true, get: () => 100 },
      scrollTop: { configurable: true, get: () => top, set: (value: number) => { top = Math.min(value, height - 100) } }
    })
    rerender(<ActivityLine active running journal open calls={[call, call]} />)
    expect(top).toBe(500)
    scroll.scrollTop = 100
    fireEvent.scroll(scroll)
    height = 800
    rerender(<ActivityLine active running journal open calls={[call, call, call]} />)
    expect(top).toBe(100)
    scroll.scrollTop = 700
    fireEvent.scroll(scroll)
    height = 1000
    rerender(<ActivityLine active running journal open calls={[call, call, call, call]} />)
    expect(top).toBe(900)
  })

  it('falls back to the identifier of a tool it does not know when expanded', async () => {
    render(<ActivityLine calls={[{ tool: 'custom.tool', output: null, running: true }]} running />)

    await userEvent.click(screen.getByRole('button', { name: /1 действие · custom.tool/ }))
    expect(screen.getByText('custom.tool')).toBeTruthy()
  })

  it('counts with the right Russian plural', () => {
    const call = { tool: 'read', output: 'x', running: false } as const
    const { rerender } = render(<ActivityLine calls={[call]} running={false} />)
    expect(screen.getByText(/^1 действие/)).toBeTruthy()

    rerender(<ActivityLine calls={[call, call, call, call, call]} running={false} />)
    expect(screen.getByText(/^5 действий/)).toBeTruthy()
  })
})
