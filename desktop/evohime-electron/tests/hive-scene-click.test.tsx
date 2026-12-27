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
  it('не показывает лишнее полноэкранное управление, сохраняет масштабирование и вписывание карты', () => {
    render(<StudioApp />)
    expect(screen.queryByRole('button', { name: 'На весь экран' })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Свернуть карту' })).toBeNull()
    expect(screen.getByRole('button', { name: 'Вписать карту' })).toBeTruthy()
    expect(screen.getByTestId('hive-camera-zoom')).toBeTruthy()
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


it('клавиатура открывает точные детали узлов без видимой подписи', () => {
  render(<StudioApp />)
  const canvas = screen.getByTestId('hive-city-canvas')
  expect(canvas.getAttribute('tabindex')).toBe('0')
  fireEvent.keyDown(canvas, { key: 'Home' })
  expect(screen.getByTestId('hive-scene-details').querySelector('h3')?.textContent).toContain('Королева')
  fireEvent.keyDown(canvas, { key: 'End' })
  expect(screen.getByTestId('hive-scene-details').querySelector('h3')?.textContent).not.toContain('Королева')
  fireEvent.keyDown(canvas, { key: 'Escape' })
  expect(screen.queryByTestId('hive-scene-details')).toBeNull()
})


it('при недоступной карте клавиатура выбирает реальных агентов, а не техническую Королеву', () => {
  render(<HivePulseScene status="active" mapAvailability="loading"
    activeAgents={[{ id: 'real-agent', displayName: 'Проверенный агент', role: 'executor', currentAction: 'executing' }]} />)
  fireEvent.keyDown(screen.getByTestId('hive-city-canvas'), { key: 'Home' })
  expect(screen.getByTestId('hive-scene-details').querySelector('h3')?.textContent).toContain('Проверенный агент')
})

it('не добавляет Королеву клавиатурным выбором в город без цитадели', () => {
  const original = buildHoneycombStudioWorld({
    stage: 'pipeline', paused: false, primaryProjectConfigured: true, projectCount: 1, agentCount: 1, remodelSeed: 0
  })
  const world = { ...original, cities: original.cities.map(city => ({ ...city, hasQueenCitadel: false })) }
  render(<HivePulseScene status="active" world={world} />)
  fireEvent.keyDown(screen.getByTestId('hive-city-canvas'), { key: 'Home' })
  expect(screen.getByTestId('hive-scene-details').querySelector('h3')?.textContent).not.toContain('Королева')
})
