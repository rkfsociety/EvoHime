// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { StudioApp } from '../src/renderer/src/hive-studio-app'
import { HivePulseScene, buildPulseLayout } from '../src/renderer/src/components/hive'
import { buildHoneycombStudioWorld } from '../src/renderer/src/hive-studio-simulation'

afterEach(() => {
  cleanup()
})

describe('клики по сцене', () => {
  it('разворачивает карту в окне без API полноэкранного режима и закрывает по Escape', () => {
    render(<StudioApp />)
    const scene = screen.getByTestId('hive-city-scene')
    Object.defineProperty(scene, 'requestFullscreen', { value: undefined })
    fireEvent.click(screen.getByRole('button', { name: 'На весь экран' }))
    expect(scene.getAttribute('data-overlay')).toBe('true')
    fireEvent.keyDown(document, { key: 'Escape' })
    expect(scene.getAttribute('data-expanded')).toBe('false')
  })

  it('клик по центру открывает панель Королевы на стенде', () => {
    render(<StudioApp />)
    const canvas = screen.getByTestId('hive-city-canvas')
    // Камера по умолчанию: x=0, y=0, zoom=0.5; центр канваса — мир (0,0).
    fireEvent.pointerDown(canvas, { button: 0, clientX: 0, clientY: 0 })
    expect(screen.getByTestId('hive-scene-details')).toBeTruthy()
  })

  it('клик по агенту открывает его карточку', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 3,
      remodelSeed: 0
    })
    const layout = buildPulseLayout(world, false, false, true, 1, true)
    const agent = layout.primary.agents[0]!
    // Используем ту же геометрию космических орбит, что и сцена до первого кадра.
    // Камера: (0,0), zoom 0.5 → экранные = мировые * 0.5 относительно центра.
    // jsdom: rect.left=0, rect.width=0 → screen = world*0.5.
    render(
      <HivePulseScene status="active" world={world} queenWorking={false} timeScale={1} />
    )
    const canvas = screen.getByTestId('hive-city-canvas')
    fireEvent.pointerDown(canvas, {
      button: 0,
      clientX: agent.x * 0.5,
      clientY: agent.y * 0.5
    })
    expect(screen.getByTestId('hive-scene-details')).toBeTruthy()
    expect(screen.getByTestId('hive-scene-details').querySelector('h3')?.textContent).toContain(agent.name)
  })

  it('связывает выбранный узел с задачей агента по её идентификатору', () => {
    const world = buildHoneycombStudioWorld({
      stage: 'pipeline',
      paused: false,
      primaryProjectConfigured: true,
      projectCount: 1,
      agentCount: 3,
      remodelSeed: 0
    })
    const agent = buildPulseLayout(world, false, true, true, 1, true).primary.agents[0]!
    const activeAgents = [{ id: 'live-task', displayName: agent.name, role: agent.role, currentAction: 'executing' }]
    const onAgentSelectionChange = vi.fn()
    const scene = (selectedAgentId: string | null) => (
      <HivePulseScene status="active" world={world} overview activeAgents={activeAgents}
        selectedAgentId={selectedAgentId} onAgentSelectionChange={onAgentSelectionChange} />
    )
    const { rerender } = render(scene(null))
    fireEvent.pointerDown(screen.getByTestId('hive-city-canvas'), {
      button: 0,
      clientX: agent.x * 0.5,
      clientY: agent.y * 0.5
    })
    expect(onAgentSelectionChange).toHaveBeenLastCalledWith('live-task')
    rerender(scene('live-task'))
    expect(screen.getByTestId('hive-city-scene').getAttribute('data-focused-agent')).toBe(agent.id)
    expect(screen.getByTestId('hive-scene-details')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Закрыть' }))
    expect(onAgentSelectionChange).toHaveBeenLastCalledWith(null)
    rerender(scene(null))
    expect(screen.getByTestId('hive-city-scene').hasAttribute('data-focused-agent')).toBe(false)
    expect(screen.queryByTestId('hive-scene-details')).toBeNull()
  })
})
