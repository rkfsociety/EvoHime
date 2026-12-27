// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest'

import { createModuleMoonMaterial, createPlanetTerrainPainter, getCosmicSprite, planetLightAt, rememberCosmicSprite, selectPlanetDetail, rememberBoundedPlanetSprite, planPlanetWarmup, MAX_DETAILED_PLANETS, MAX_PLANET_CACHE_PIXELS, MAX_PLANET_SPRITES, MAX_PLANET_WARMUPS_PER_FRAME, type PlanetDetailCandidate, planetBodyRadius, stellarBodyRadius, PLANET_RING_OUTER_FACTOR } from '../src/renderer/src/components/hive/cosmic-art'

function fakeContext(): { ctx: CanvasRenderingContext2D; drawImage: ReturnType<typeof vi.fn> } {
  const drawImage = vi.fn()
  return { ctx: { drawImage } as unknown as CanvasRenderingContext2D, drawImage }
}

describe('planet terrain material cache', () => {
  it('reuses the exact texture for resized sprites and unchanged material inputs', () => {
    const texture = document.createElement('canvas')
    texture.width = texture.height = 224
    const rasterize = vi.fn((_hue: number, _seed: number, _terrain: number) => texture)
    const paint = createPlanetTerrainPainter(rasterize)
    const first = fakeContext()
    const resized = fakeContext()
    const active = fakeContext()

    paint(first.ctx, 23.5, 120.25, 641, 1)
    paint(resized.ctx, 71, 120.25, 641, 1)
    // Scene presentation state does not affect the original texture.
    // The terrain inputs and original resolution remain unchanged.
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

describe('cinematic planet illumination', () => {
  it('illuminates the side towards the sun and leaves the far hemisphere in shadow', () => {
    const sunny = planetLightAt(.78, 0, true)
    const night = planetLightAt(-.78, 0, true)
    expect(sunny.sunlight).toBeGreaterThan(night.sunlight)
    expect(night.shadow).toBeGreaterThan(.70)
    expect(sunny.shadow).toBeLessThan(.20)
    expect(sunny.atmosphere).toBeGreaterThan(night.atmosphere)
  })

  it('keeps a directional atmosphere thinner in the middle and does not paint outside the sphere', () => {
    expect(planetLightAt(.95, 0, true).atmosphere).toBeGreaterThan(planetLightAt(.2, 0, true).atmosphere)
    expect(planetLightAt(1, 0, true)).toEqual({ shadow: 0, sunlight: 0, atmosphere: 0 })
    expect(planetLightAt(0, -.99, true)).toEqual(planetLightAt(0, .99, true))
    expect(planetLightAt(-.9, 0, false).shadow).toBeLessThan(planetLightAt(-.9, 0, true).shadow)
  })

  it('all finite sphere samples are bounded and deterministic', () => {
    for (const dark of [true, false]) for (let x = -8; x <= 8; x++) for (let y = -8; y <= 8; y++) {
      const first = planetLightAt(x / 8, y / 8, dark)
      expect(Object.values(first).every(v => Number.isFinite(v) && v >= 0 && v <= 1)).toBe(true)
      expect(planetLightAt(x / 8, y / 8, dark)).toEqual(first)
    }
  })
})

describe('bounded cinematic sprite cache', () => {
  it('touching a sprite retains it and evicts only the oldest entry', () => {
    const cache = new Map<string, object>()
    const one = {}, two = {}, three = {}
    rememberCosmicSprite(cache, 'one', one, 2)
    rememberCosmicSprite(cache, 'two', two, 2)
    expect(getCosmicSprite(cache, 'one')).toBe(one)
    rememberCosmicSprite(cache, 'three', three, 2)
    expect(getCosmicSprite(cache, 'two')).toBeUndefined()
    expect(getCosmicSprite(cache, 'one')).toBe(one)
    expect(getCosmicSprite(cache, 'three')).toBe(three)
    expect(cache.size).toBe(2)
  })

  it('replaces an existing entry without clearing other sprites and refuses invalid capacity', () => {
    const cache = new Map<string, object>()
    const first = {}, other = {}, newer = {}
    rememberCosmicSprite(cache, 'a', first, 2)
    rememberCosmicSprite(cache, 'b', other, 2)
    rememberCosmicSprite(cache, 'a', newer, 2)
    expect(cache.get('a')).toBe(newer)
    expect(cache.get('b')).toBe(other)
    rememberCosmicSprite(cache, 'invalid', {}, 0)
    expect(cache.has('invalid')).toBe(false)
    expect(cache.size).toBe(2)
  })
})

describe('dense constellation material budget', () => {
  function candidates(count = 40, spritePixels = 360_000): PlanetDetailCandidate[] {
    return Array.from({ length: count }, (_, n) => ({
      key: `sector-${String(n).padStart(2, '0')}`,
      x: 100 + (n % 8) * 90, y: 80 + Math.floor(n / 8) * 90,
      projectedRadius: 22, spritePixels, priority: 0
    }))
  }

  it('selects a stable subset of forty visible sectors independent of iteration order', () => {
    const all = candidates()
    const first = selectPlanetDetail(all, new Set(), 1000, 700)
    expect(first).toHaveLength(MAX_DETAILED_PLANETS)
    expect(first).toEqual(all.slice(0, MAX_DETAILED_PLANETS).map(item => item.key))
    const jittered = all.map((item, index) => ({ ...item, projectedRadius: index < MAX_DETAILED_PLANETS ? 21 : 22 }))
    const second = selectPlanetDetail(jittered.reverse(), new Set(first), 1000, 700)
    expect(second).toEqual(first)
    expect(selectPlanetDetail([...all].reverse(), new Set(), 1000, 700)).toEqual(first)
  })

  it('prioritizes the selected small visible sector and excludes offscreen or subpixel material', () => {
    const all = candidates().map(item => item.key === 'sector-39' ? { ...item, projectedRadius: 3, priority: 2 } : item)
    const previous = new Set(selectPlanetDetail(candidates(), new Set(), 1000, 700))
    const moved = all.map(item => item.key === 'sector-00' ? { ...item, x: -300 } :
      item.key === 'sector-01' ? { ...item, projectedRadius: 2 } : item)
    const result = selectPlanetDetail(moved, previous, 1000, 700)
    expect(result[0]).toBe('sector-39')
    expect(result).not.toContain('sector-00')
    expect(result).not.toContain('sector-01')
    expect(result).toHaveLength(MAX_DETAILED_PLANETS)
  })

  it('caps forty-eight huge detail candidates by total backing pixels and keeps the selected one', () => {
    const all = candidates(48, 768 * 768 * 4).map(item => item.key === 'sector-47' ? { ...item, priority: 2 } : item)
    const result = selectPlanetDetail(all, new Set(), 1000, 700)
    expect(result[0]).toBe('sector-47')
    expect(result.length).toBe(Math.floor(MAX_PLANET_CACHE_PIXELS / (768 * 768 * 4)))
    expect(result.length * 768 * 768 * 4).toBeLessThanOrEqual(MAX_PLANET_CACHE_PIXELS)
  })

  it('warms at most two of the admitted sectors per frame and finishes even with failed contexts', () => {
    const ranked = selectPlanetDetail(candidates(), new Set(), 1000, 700)
    const ready = new Set<string>()
    const failed = new Set<string>()
    let frames = 0
    while (true) {
      const plan = planPlanetWarmup(ranked, key => ready.has(key), failed)
      expect(plan.keys.length).toBeLessThanOrEqual(MAX_PLANET_WARMUPS_PER_FRAME)
      for (const key of plan.keys) {
        if (key === ranked[0]) failed.add(key)
        else ready.add(key)
      }
      frames++
      if (!plan.pending) break
      expect(frames).toBeLessThanOrEqual(MAX_DETAILED_PLANETS)
    }
    expect(frames).toBe(Math.ceil(ranked.length / MAX_PLANET_WARMUPS_PER_FRAME))
    expect(ready.size + failed.size).toBe(ranked.length)
    expect(planPlanetWarmup(ranked, key => ready.has(key), failed)).toEqual({ keys: [], pending: false })
  })

  it('evicts only spare sprites across pixel and count caps, not the current material set', () => {
    const cache = new Map<string, number>()
    for (let n = 0; n < 20; n++) expect(rememberBoundedPlanetSprite(cache, `old-${n}`, 800_000, new Set(), n => n)).toBe(true)
    const active = new Set(['old-0', 'old-1', 'new'])
    expect(rememberBoundedPlanetSprite(cache, 'new', 2_400_000, active, n => n)).toBe(true)
    expect(cache.has('old-0')).toBe(true)
    expect(cache.has('old-1')).toBe(true)
    expect(cache.has('old-2')).toBe(false)
    expect([...cache.values()].reduce((sum, n) => sum + n, 0)).toBeLessThanOrEqual(MAX_PLANET_CACHE_PIXELS)
    const countCache = new Map<string, number>()
    for (let n = 0; n < MAX_PLANET_SPRITES; n++) rememberBoundedPlanetSprite(countCache, String(n), 1, new Set(), n => n)
    rememberBoundedPlanetSprite(countCache, 'new', 1, new Set(['0', 'new']), n => n)
    expect(countCache.has('0')).toBe(true)
    expect(countCache.has('1')).toBe(false)
    expect(countCache.size).toBe(MAX_PLANET_SPRITES)
  })

  it('refuses impossible selected combinations without dropping their existing materials', () => {
    const cache = new Map([['a', MAX_PLANET_CACHE_PIXELS - 1]])
    expect(rememberBoundedPlanetSprite(cache, 'b', 2, new Set(['a', 'b']), n => n)).toBe(false)
    expect([...cache.entries()]).toEqual([['a', MAX_PLANET_CACHE_PIXELS - 1]])
  })
})


describe('видимые габариты внутри существующих препятствий', () => {
  it('увеличивает поверхность планеты, но не кольцо за старый габарит и не физический радиус', () => {
    for (const r of [12, 38, 90, 180]) {
      expect(planetBodyRadius(r)).toBeGreaterThan(r * .80)
      expect(planetBodyRadius(r)).toBeLessThanOrEqual(r)
      expect(planetBodyRadius(r) * PLANET_RING_OUTER_FACTOR).toBeLessThanOrEqual(r * .80 * 1.34)
    }
    for (const r of [30, 37.5]) {
      expect(stellarBodyRadius(r)).toBeGreaterThan(r * 1.22)
      expect(stellarBodyRadius(r)).toBeLessThan(r + 10)
      expect(stellarBodyRadius(r)).toBeLessThan(r * 1.22 + 10)
    }
  })
})

describe('close-up module moon material', () => {
  it('keeps the fixed-size raster transparent outside its sphere and brighter towards the sun', () => {
    const pixels = new Uint8ClampedArray(48 * 48 * 4)
    const putImageData = vi.fn()
    const getContext = vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
      createImageData: vi.fn(() => ({ data: pixels })),
      putImageData
    } as never)
    try {
      const moon = createModuleMoonMaterial()
      expect(moon?.width).toBe(48)
      expect(moon?.height).toBe(48)
      expect(putImageData).toHaveBeenCalledTimes(1)
      const pixel = (x: number, y: number, channel: number): number => pixels[(y * 48 + x) * 4 + channel]!
      expect(pixel(0, 0, 3)).toBe(0)
      expect(pixel(24, 24, 3)).toBe(255)
      expect(pixel(40, 24, 0)).toBeGreaterThan(pixel(7, 24, 0))
    } finally {
      getContext.mockRestore()
    }
  })
})
