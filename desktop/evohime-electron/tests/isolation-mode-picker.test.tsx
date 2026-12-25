// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { IsolationModePicker } from '../src/renderer/src/IsolationModePicker'

afterEach(() => { cleanup(); vi.restoreAllMocks() })

describe('IsolationModePicker', () => {
  it('switches isolation mode from the icon dropdown menu', async () => {
    const onChange = vi.fn()
    render(<IsolationModePicker value="shared_workspace" onChange={onChange} />)

    const trigger = screen.getByRole('button', { name: 'Изоляция файлов' })
    expect(trigger.getAttribute('title')).toContain('Общая папка')

    await userEvent.click(trigger)
    const menu = screen.getByRole('menu', { name: 'Изоляция файлов' })
    expect(menu.parentElement).toBe(document.body)
    expect(menu.style.visibility).toBe('visible')
    expect(document.activeElement).toBe(screen.getByRole('menuitemradio', { name: /Общая папка/ }))

    await userEvent.click(screen.getByRole('menuitemradio', { name: /Изолированный worktree/ }))
    expect(onChange).toHaveBeenCalledWith('isolated_worktree')
    expect(screen.queryByRole('menu', { name: 'Изоляция файлов' })).toBeNull()
    expect(document.activeElement).toBe(trigger)
  })

  it('keeps the fixed portal inside the actual chat pane when it narrows', async () => {
    const viewportWidth = document.documentElement.clientWidth || window.innerWidth
    const viewportHeight = document.documentElement.clientHeight || window.innerHeight
    const top = viewportHeight - 80
    const right = viewportWidth - 16
    let paneLeft = viewportWidth - 330
    const rect = (left: number, top: number, right: number, bottom: number) => ({
      left, top, right, bottom, width: right - left, height: bottom - top, x: left, y: top, toJSON: () => ({})
    })
    vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
      return this.classList.contains('chat') ? rect(paneLeft, 0, right, viewportHeight)
        : rect(right - 150, top, right, top + 38)
    })
    render(<section className="chat"><IsolationModePicker value="shared_workspace" onChange={vi.fn()} /></section>)
    const trigger = screen.getByRole('button', { name: 'Изоляция файлов' })
    await userEvent.click(trigger)
    const menu = screen.getByRole('menu')
    expect(menu.parentElement).toBe(document.body)
    expect(menu.style.left).toBe(`${paneLeft + 8}px`)
    expect(menu.style.width).toBe(`${right - paneLeft - 16}px`)
    expect(parseFloat(menu.style.top)).toBeLessThan(top)

    paneLeft += 80
    fireEvent.resize(window)
    expect(menu.style.left).toBe(`${paneLeft + 8}px`)
    expect(menu.style.width).toBe(`${right - paneLeft - 16}px`)
    await userEvent.keyboard('{ArrowDown}{Escape}')
    expect(screen.queryByRole('menu')).toBeNull()
    expect(document.activeElement).toBe(trigger)
  })
})
