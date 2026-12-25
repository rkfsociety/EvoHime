// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest'

import { createPlanetTerrainPainter } from '../src/renderer/src/components/hive/cosmic-art'

function fakeContext(): { ctx: CanvasRenderingContext2D; drawImage: ReturnType<typeof vi.fn> } {
  const drawImage = vi.fn()
  return { ctx: { drawImage } as unknown as CanvasRenderingContext2D, drawImage }
}

describe('planet terrain material cache', () => {
  it('reuses the exact texture for a resized or activity-rebuilt planet sprite', () => {
    const texture = document.createElement('canvas')
    texture.width = texture.height = 224
    const rasterize = vi.fn((_hue: number, _seed: number, _terrain: number) => texture)
    const paint = createPlanetTerrainPainter(rasterize)
    const first = fakeContext()
    const resized = fakeContext()
    const active = fakeContext()

    paint(first.ctx, 23.5, 120.25, 641, 1)
    paint(resized.ctx, 71, 120.25, 641, 1)
    // The outer sprite can be rebuilt for an activity/anchor change;
    // the terrain inputs and original resolution remain unchanged.
    paint(active.ctx, 71, 120.25, 641, 1)

    expect(rasterize).toHaveBeenCalledTimes(1)
    expect(rasterize).toHaveBeenCalledWith(120.25, 641, 1)
    expect(first.drawImage).toHaveBeenCalledWith(texture, -23.5, -23.5, 47, 47)
    expect(resized.drawImage).toHaveBeenCalledWith(texture, -71, -71, 142, 142)
    expect(active.drawImage).toHaveBeenCalledWith(texture, -71, -71, 142, 142)
    expect(texture.width).toBe(224)
    expect(texture.height).toBe(224)
  })

  it('does not merge nearby hues, distinct seeds or terrain types', () => {
    const rasterize = vi.fn((_hue: number, _seed: number, _terrain: number) => document.createElement('canvas'))
    const paint = createPlanetTerrainPainter(rasterize)
    const { ctx } = fakeContext()
    paint(ctx, 40, 120.0001, 641, 1)
    paint(ctx, 40, 120.0002, 641, 1)
    paint(ctx, 40, 120.0001, 642, 1)
    paint(ctx, 40, 120.0001, 641, 2)
    paint(ctx, 80, 120.0001, 641, 1)

    expect(rasterize.mock.calls).toEqual([
      [120.0001, 641, 1],
      [120.0002, 641, 1],
      [120.0001, 642, 1],
      [120.0001, 641, 2]
    ])
  })

  it('evicts the least recently used texture and keeps the remaining material', () => {
    const rasterize = vi.fn((_hue: number, _seed: number, _terrain: number) => document.createElement('canvas'))
    const paint = createPlanetTerrainPainter(rasterize, 2)
    const { ctx, drawImage } = fakeContext()
    paint(ctx, 40, 100, 641, 1)
    const firstTexture = drawImage.mock.calls[0]![0]
    paint(ctx, 40, 200, 641, 1)
    paint(ctx, 40, 100, 641, 1)
    paint(ctx, 40, 300, 641, 1)
    paint(ctx, 80, 100, 641, 1)
    expect(drawImage.mock.calls[4]![0]).toBe(firstTexture)
    paint(ctx, 40, 200, 641, 1)
    expect(rasterize.mock.calls).toEqual([
      [100, 641, 1],
      [200, 641, 1],
      [300, 641, 1],
      [200, 641, 1]
    ])
  })

  it('bounds cache capacity even if given a larger entry limit', () => {
    const rasterize = vi.fn((_hue: number, _seed: number, _terrain: number) => document.createElement('canvas'))
    const paint = createPlanetTerrainPainter(rasterize, 1_000)
    const { ctx } = fakeContext()
    for (let seed = 0; seed <= 64; seed++) paint(ctx, 40, 120, seed, 1)
    paint(ctx, 40, 120, 0, 1)
    expect(rasterize).toHaveBeenCalledTimes(66)
    paint(ctx, 40, 120, 64, 1)
    expect(rasterize).toHaveBeenCalledTimes(66)
  })

  it('does not cache a failed rasterization when a canvas context was unavailable', () => {
    const texture = document.createElement('canvas')
    let attempts = 0
    const rasterize = vi.fn((_hue: number, _seed: number, _terrain: number) => {
      attempts++
      return attempts === 1 ? null : texture
    })
    const paint = createPlanetTerrainPainter(rasterize)
    const { ctx, drawImage } = fakeContext()
    paint(ctx, 40, 120, 641, 1)
    expect(drawImage).not.toHaveBeenCalled()
    paint(ctx, 40, 120, 641, 1)
    paint(ctx, 80, 120, 641, 1)
    expect(rasterize).toHaveBeenCalledTimes(2)
    expect(drawImage).toHaveBeenCalledTimes(2)
  })
})
