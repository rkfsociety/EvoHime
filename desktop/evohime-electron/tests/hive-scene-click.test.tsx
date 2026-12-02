// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'

import { StudioApp } from '../src/renderer/src/hive-studio-app'
import { HivePulseScene, buildPulseLayout } from '../src/renderer/src/components/hive'
import { buildHoneycombStudioWorld } from '../src/renderer/src/hive-studio-simulation'

afterEach(() => {
  cleanup()
})

describe('клики по сцене', () => {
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
    const layout = buildPulseLayout(world)
    const agent = layout.primary.agents[0]!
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
  })
})
