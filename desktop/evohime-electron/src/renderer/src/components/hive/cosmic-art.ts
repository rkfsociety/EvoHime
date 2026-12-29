/** Детерминированные растровые материалы космической карты.
 * Генерируются только при создании/изменении размера кешированного спрайта.
 * Ни одна частица фона не означает событие или скрытый узел проекта.
 */

type Rgb = readonly [number, number, number]

const clamp = (value: number): number => Math.max(0, Math.min(1, value))
const smooth = (value: number): number => value * value * (3 - 2 * value)
const mix = (a: number, b: number, t: number): number => a + (b - a) * t

function hash2(x: number, y: number, seed: number): number {
  let n = Math.imul(x, 374761393) ^ Math.imul(y, 668265263) ^ seed
  n = Math.imul(n ^ (n >>> 13), 1274126177)
  return ((n ^ (n >>> 16)) >>> 0) / 4294967295
}

function noise(x: number, y: number, seed: number): number {
  const ix = Math.floor(x), iy = Math.floor(y)
  const fx = smooth(x - ix), fy = smooth(y - iy)
  return mix(mix(hash2(ix, iy, seed), hash2(ix + 1, iy, seed), fx),
    mix(hash2(ix, iy + 1, seed), hash2(ix + 1, iy + 1, seed), fx), fy)
}

function fbm(x: number, y: number, seed: number, octaves = 4): number {
  let value = 0, amplitude = .54, total = 0
  for (let i = 0; i < octaves; i++) {
    value += noise(x, y, seed + i * 17389) * amplitude
    total += amplitude
    x = x * 2.03 + 13.7
    y = y * 2.03 - 7.3
    amplitude *= .5
  }
  return value / total
}

function hueRgb(hue: number, saturation: number, light: number): Rgb {
  const h = ((hue % 360) + 360) % 360 / 60
  const c = (1 - Math.abs(2 * light - 1)) * saturation
  const v = c * (1 - Math.abs(h % 2 - 1)), m = light - c / 2
  const rgb: Rgb = h < 1 ? [c, v, 0] : h < 2 ? [v, c, 0] : h < 3 ? [0, c, v] :
    h < 4 ? [0, v, c] : h < 5 ? [v, 0, c] : [c, 0, v]
  return [(rgb[0] + m) * 255, (rgb[1] + m) * 255, (rgb[2] + m) * 255]
}

/** Статичная многослойная туманность: доменная деформация создаёт пылевые нити. */
export function paintNebula(ctx: CanvasRenderingContext2D, width: number, height: number): void {
  const canvas = document.createElement('canvas')
  const w = Math.max(128, Math.min(640, Math.round(width / 2.4)))
  const h = Math.max(96, Math.min(400, Math.round(w * height / Math.max(1, width))))
  canvas.width = w; canvas.height = h
  const material = canvas.getContext('2d')
  if (!material) return
  const image = material.createImageData(w, h)
  const seed = 0x3169bdb
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const u = x / w, v = y / h
    const px = u * 7.2, py = v * 5.2
    const warpX = fbm(px * .71 + 6, py * .71, seed + 3) - .5
    const warpY = fbm(px * .71, py * .71 + 9, seed + 17) - .5
    const dust = fbm(px + warpX * 5.5, py + warpY * 4.5, seed, 5)
    const filament = Math.pow(clamp((dust - .37) * 2.5), 2.4)
    const darkRift = .30 + .70 * smooth(clamp((fbm(px * 2 + warpY * 4, py * 1.4, seed + 29) - .24) * 1.65))
    // Два рукава пылевого облака обрамляют спокойную центральную область.
    // Декор не затемняет объекты и не притворяется нагрузкой Улья.
    const band = Math.exp(-Math.pow((v - (.12 + .72 * u + .12 * Math.sin(u * 7))) / .17, 2))
    const opposite = Math.exp(-Math.pow((v - (.90 - .71 * u + .08 * Math.cos(u * 9))) / .20, 2)) * .54
    const edge = clamp(Math.hypot((u - .5) * 1.5, (v - .5) * 1.25) * 1.55 + .16)
    const glow = filament * darkRift * (band + opposite) * edge
    const cold = clamp(fbm(px * .4 + 19, py * .9, seed + 65) * 1.65 - .28)
    const i = (y * w + x) * 4
    image.data[i] = Math.round(clamp((mix(142, 56, cold) + glow * 102) / 255) * 255)
    image.data[i + 1] = Math.round(clamp((mix(48, 114, cold) + glow * 54) / 255) * 255)
    image.data[i + 2] = Math.round(clamp((mix(196, 212, cold) + glow * 64) / 255) * 255)
    image.data[i + 3] = Math.round(clamp(glow * .92) * 255)
  }
  material.putImageData(image, 0, 0)
  ctx.save()
  ctx.imageSmoothingEnabled = true
  ctx.drawImage(canvas, 0, 0, width, height)
  ctx.restore()
}

/** Overscan in CSS pixels. Every decorative layer stays inside this margin. */
export const COSMIC_OVERSCAN = 96

type CosmicLayer = 'nebula' | 'far' | 'near'
type CosmicAxis = 'x' | 'y'

/** One bounded texture per layer; no allocation or noise generation per frame. */
export function cosmicTextureSize(width: number, height: number, dpr: number, pixelBudget: number): {
  width: number; height: number
} {
  const w = Number.isFinite(width) ? Math.max(1, width) : 1
  const h = Number.isFinite(height) ? Math.max(1, height) : 1
  const density = Number.isFinite(dpr) ? Math.max(0.1, dpr) : 1
  const budget = Number.isFinite(pixelBudget) ? Math.max(1, pixelBudget) : 1
  const scale = Math.min(density, Math.sqrt(budget / (w * h)), 4096 / w, 4096 / h)
  let pixelWidth = Math.max(1, Math.floor(w * scale))
  let pixelHeight = Math.max(1, Math.floor(h * scale))
  if (pixelWidth * pixelHeight > budget) {
    if (pixelWidth >= pixelHeight) pixelWidth = Math.max(1, Math.floor(budget / pixelHeight))
    else pixelHeight = Math.max(1, Math.floor(budget / pixelWidth))
  }
  return { width: pixelWidth, height: pixelHeight }
}

/** Ambient motion is independent of task events and the simulation speed. */
export function advanceCosmicTime(timeMs: number, dtSec: number, motionEnabled: boolean): number {
  return motionEnabled && Number.isFinite(dtSec) ? timeMs + Math.max(0, Math.min(0.12, dtSec)) * 1000 : timeMs
}

/** Gentle differential drift. Positions, not opacity, change over time;
 * the bounded pan component creates depth when the user moves the camera.
 * The same time/pan is always the same image, including a frozen scene.
 */
export function cosmicLayerShift(layer: CosmicLayer, axis: CosmicAxis, timeMs: number, pan: number): number {
  const phase = timeMs / 1000
  const camera = Number.isFinite(pan) ? Math.max(-1, Math.min(1, pan)) : 0
  const span = layer === 'nebula' ? 18 : layer === 'far' ? 36 : 64
  const period = layer === 'nebula' ? 180 : layer === 'far' ? 142 : 118
  const depth = layer === 'nebula' ? 3 : layer === 'far' ? 7 : 12
  const isX = axis === 'x'
  const angle = phase * Math.PI * 2 / period * (isX ? 1 : .73)
  const shift = Math.sin(angle) * span * (isX ? 1 : -.66) - camera * depth
  return shift === 0 ? 0 : shift
}

/** Two stable seeded star layers. Their positions move together as a raster,
 * neither individual stars nor their brightness are tied to agent activity.
 */
export function paintCosmicStars(ctx: CanvasRenderingContext2D, width: number, height: number, depth: 'far' | 'near'): void {
  let seed = depth === 'far' ? 0x695a8f17 : 0x3e81c42d
  const random = (): number => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
    return seed / 4294967296
  }
  const near = depth === 'near'
  const density = Math.round(Math.min(1400, width * height / 1180) * (near ? .22 : .78))
  ctx.save()
  for (let i = 0; i < density; i += 1) {
    const x = random() * width, y = random() * height, magnitude = random()
    const color = i % 11 === 0 ? '#f5cb91' : i % 5 === 0 ? '#a9c5ff' : '#e4e9ff'
    ctx.globalAlpha = (near ? .19 : .12) + magnitude ** 2 * (near ? .64 : .55)
    ctx.fillStyle = color
    const size = near ? (magnitude > .96 ? 1.65 : magnitude > .72 ? 1.1 : .75)
      : (magnitude > .91 ? 1.15 : .65)
    ctx.fillRect(x, y, size, size)
    if (near && magnitude > .986) {
      const sparkle = ctx.createRadialGradient(x, y, 0, x, y, 5)
      sparkle.addColorStop(0, color + 'b0')
      sparkle.addColorStop(1, 'transparent')
      ctx.fillStyle = sparkle
      ctx.fillRect(x - 5, y - 5, 10, 10)
      ctx.fillStyle = color
      ctx.fillRect(x - 2, y + .3, 5, .5)
      ctx.fillRect(x + .3, y - 2, .5, 5)
    }
  }
  ctx.restore()
}

/** Тело остаётся внутри исходного физического радиуса маршрутов. */
export const PLANET_BODY_SCALE = .96
export const PLANET_RING_OUTER_FACTOR = 1.11
export function planetBodyRadius(platformRadius: number): number { return platformRadius * PLANET_BODY_SCALE }
/** Тело звезды не выходит за исходный hit radius + 10. */
export function stellarBodyRadius(queenRadius: number): number { return Math.min(queenRadius * 1.26, queenRadius + 9) }

const MAX_PLANET_TERRAIN_TEXTURES = 64

function rasterizePlanetTerrain(hue: number, seed: number, terrain: number): HTMLCanvasElement | null {
  const size = 224
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = size
  const material = canvas.getContext('2d')
  if (!material) return null
  const image = material.createImageData(size, size)
  // Собственная цветовая гамма каждой планеты остаётся привязана к
  // стабильному seed сектора; яркость, материал и география условны.
  const base = hueRgb(hue, .52, terrain === 0 ? .50 : .43)
  const ice = hueRgb(hue + 18, .19, .87)
  const rock = hueRgb(hue - 24, .38, .20)
  const summit = hueRgb(hue + 9, .40, .65)
  const basin = hueRgb(hue + 28, .58, .24)
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const nx = (x + .5 - size / 2) / (size / 2), ny = (y + .5 - size / 2) / (size / 2)
    const rr = nx * nx + ny * ny
    if (rr >= 1) continue
    const z = Math.sqrt(1 - rr)
    const lon = Math.atan2(nx, z) / Math.PI
    const lat = Math.asin(ny) / Math.PI
    const px = lon * 10, py = lat * 12
    const warp = fbm(px * .6 + 4, py * .7, seed + 83) - .5
    const fractal = fbm(px + warp * 1.5, py + warp * 1.8, seed, 5)
    const ridged = 1 - Math.abs(2 * fbm(px * 2.7 + 7, py * 2.7 - 3, seed + 7, 3) - 1)
    const cloud = Math.pow(clamp((fbm(px * 1.9 + warp * 4, py * 1.4 - warp * 2, seed + 145) - .52) * 3.5), 1.65)
    const band = .5 + .5 * Math.sin(lat * 50 + warp * 3 + fractal * 1.4)
    const land = terrain === 0 ? clamp(band * .74 + ridged * .26) : smooth(clamp((fractal - .37) * 3.2))
    const height = smooth(clamp((fractal - .53) * 3.6))
    const grain = .97 + hash2(x, y, seed + 609) * .06
    const clouds = clamp(cloud * (terrain === 2 ? .25 : .60) + (terrain === 1 ? Math.abs(ny) ** 5 * .55 : 0))
    const i = (y * size + x) * 4
    for (let channel = 0; channel < 3; channel++) {
      const low = terrain === 1 ? basin[channel]! : rock[channel]!
      const ground = mix(low, base[channel]!, land)
      const relief = mix(ground, summit[channel]!, height * (terrain === 0 ? .12 : .52))
      image.data[i + channel] = Math.round(mix(relief, ice[channel]!, clouds) * grain * (.86 + ridged * .22))
    }
    image.data[i + 3] = Math.round(clamp((1 - rr) * 64) * 244)
  }
  material.putImageData(image, 0, 0)
  return canvas
}

type PlanetTerrainPainter = (
  ctx: CanvasRenderingContext2D, radius: number, hue: number, seed: number, terrain: number
) => void

/**
 * Cache the original material, not the scaled planet sprite. Its pixels depend
 * only on hue, seed and terrain; changes to radius, DPR or activity cannot
 * invalidate this texture. At most 64 × 224 × 224 × 4 bytes of nominal RGBA
 * backing (~12.25 MiB), even across scene remounts or project switches.
 */
export function createPlanetTerrainPainter(
  rasterize: (hue: number, seed: number, terrain: number) => HTMLCanvasElement | null = rasterizePlanetTerrain,
  maxEntries = MAX_PLANET_TERRAIN_TEXTURES
): PlanetTerrainPainter {
  const capacity = Number.isFinite(maxEntries)
    ? Math.max(1, Math.min(MAX_PLANET_TERRAIN_TEXTURES, Math.floor(maxEntries)))
    : MAX_PLANET_TERRAIN_TEXTURES
  const cache = new Map<string, HTMLCanvasElement>()
  return (ctx, radius, hue, seed, terrain) => {
    const key = `${hue}:${seed}:${terrain}`
    let texture = cache.get(key)
    if (texture) {
      cache.delete(key)
    } else {
      const generated = rasterize(hue, seed, terrain)
      if (!generated) return
      texture = generated
      if (cache.size >= capacity) {
        const oldest = cache.keys().next()
        if (!oldest.done) cache.delete(oldest.value)
      }
    }
    cache.set(key, texture)
    ctx.drawImage(texture, -radius, -radius, radius * 2, radius * 2)
  }
}

const paintCachedPlanetTerrain = createPlanetTerrainPainter()

/** Проекция процедурного материала на сферу, а не набор однотонных кругов. */
export function paintPlanetTerrain(ctx: CanvasRenderingContext2D, radius: number, hue: number, seed: number, terrain: number): void {
  paintCachedPlanetTerrain(ctx, radius, hue, seed, terrain)
}

/**
 * Светотень в локальных координатах сферы: звезда направлена вправо,
 * камера смотрит по +z. Renderer поворачивает только этот растр к Еве.
 * Не зависит от активности, цвета состояния, вращения рельефа или времени.
 */
export function planetLightAt(nx: number, ny: number, dark: boolean): {
  shadow: number; sunlight: number; atmosphere: number
} {
  const rr = nx * nx + ny * ny
  if (rr >= 1) return { shadow: 0, sunlight: 0, atmosphere: 0 }
  const z = Math.sqrt(1 - rr)
  const normalLight = nx * .88 + z * .475
  const day = smooth(clamp((normalLight + .12) / .48))
  const limb = (1 - z) ** 2
  return {
    shadow: clamp((1 - day) * (dark ? .86 : .74) + limb * .11 * (1 - day * .65)),
    sunlight: clamp(normalLight) ** 2 * .18,
    atmosphere: limb * smooth(clamp((normalLight + .22) / .85)) * .72
  }
}

/** Растр терминатора не зависит от масштаба, направления света или активности. */
function rasterizePlanetIllumination(hue: number, dark: boolean): HTMLCanvasElement | null {
  const size = 160
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = size
  const material = canvas.getContext('2d')
  if (!material) return null
  const image = material.createImageData(size, size)
  const atmosphere = hueRgb(hue + 12, .43, .81)
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const nx = (x + .5 - size / 2) / (size / 2), ny = (y + .5 - size / 2) / (size / 2)
    const rr = nx * nx + ny * ny
    if (rr >= 1) continue
    const light = planetLightAt(nx, ny, dark)
    // Композиция shadow → sunlight → atmosphere с обычным alpha blending.
    const wShadow = light.shadow * (1 - light.sunlight) * (1 - light.atmosphere)
    const wSun = light.sunlight * (1 - light.atmosphere)
    const wRim = light.atmosphere
    const alpha = wShadow + wSun + wRim
    if (alpha <= 0) continue
    const i = (y * size + x) * 4
    image.data[i] = Math.round((5 * wShadow + 255 * wSun + atmosphere[0] * wRim) / alpha)
    image.data[i + 1] = Math.round((7 * wShadow + 228 * wSun + atmosphere[1] * wRim) / alpha)
    image.data[i + 2] = Math.round((21 * wShadow + 180 * wSun + atmosphere[2] * wRim) / alpha)
    image.data[i + 3] = Math.round(alpha * clamp((1 - rr) * 64) * 255)
  }
  material.putImageData(image, 0, 0)
  return canvas
}

/** Точное LRU для растрированных спрайтов вместо очистки целого кеша. */
export function getCosmicSprite<T>(cache: Map<string, T>, key: string): T | undefined {
  const value = cache.get(key)
  if (value !== undefined) {
    cache.delete(key)
    cache.set(key, value)
  }
  return value
}

export function rememberCosmicSprite<T>(cache: Map<string, T>, key: string, value: T, capacity: number): void {
  if (!Number.isFinite(capacity) || capacity < 1) return
  cache.delete(key)
  while (cache.size >= Math.floor(capacity)) {
    const oldest = cache.keys().next()
    if (oldest.done) break
    cache.delete(oldest.value)
  }
  cache.set(key, value)
}

/**
 * 32 × 160 × 160 × 4 bytes, около 3.13 MiB номинального RGBA,
 * переиспользуются при DPR/resize/возврате предыдущего проекта.
 */
const planetIlluminationCache = new Map<string, HTMLCanvasElement>()

export function paintPlanetIllumination(ctx: CanvasRenderingContext2D, radius: number, hue: number, dark: boolean): void {
  const key = `${hue}:${dark}`
  let texture = getCosmicSprite(planetIlluminationCache, key)
  if (!texture) {
    const generated = rasterizePlanetIllumination(hue, dark)
    if (generated) {
      rememberCosmicSprite(planetIlluminationCache, key, generated, 32)
      texture = generated
    }
  }
  if (texture) {
    ctx.drawImage(texture, -radius, -radius, radius * 2, radius * 2)
    return
  }
  // Неподдерживаемый offscreen context: дешёвая тень прежнего типа,
  // не пропадает сам узел, его подпись или идентичность.
  const shade = ctx.createLinearGradient(-radius, 0, radius, 0)
  shade.addColorStop(0, dark ? '#030611d9' : '#030611b3')
  shade.addColorStop(.58, 'transparent')
  shade.addColorStop(1, '#ffe2b72e')
  ctx.fillStyle = shade
  ctx.fillRect(-radius, -radius, radius * 2, radius * 2)
}

// Пиксели, не измеренная память GPU: общий лимит 16M RGBA backing pixels.
export const MAX_DETAILED_PLANETS = 24
export const MAX_PLANET_CACHE_PIXELS = 16_000_000
export const MAX_PLANET_SPRITES = 32
export const MAX_PLANET_WARMUPS_PER_FRAME = 2

export interface PlanetDetailCandidate {
  readonly key: string
  readonly x: number
  readonly y: number
  readonly projectedRadius: number
  readonly spritePixels: number
  readonly priority: number
}

/**
 * Важность выбирается по реальному видимому размеру/выбору; запас
 * предыдущего набора предотвращает дребезг при медленной орбите.
 * Стоимость каждого спрайта включает все четыре растровых слоя.
 */
export function selectPlanetDetail(
  candidates: readonly PlanetDetailCandidate[],
  previous: ReadonlySet<string>,
  width: number,
  height: number
): string[] {
  const ranked = candidates.flatMap(item => {
    if (![item.x, item.y, item.projectedRadius, item.spritePixels, item.priority].every(Number.isFinite) ||
        item.projectedRadius <= 0 || item.spritePixels <= 0) return []
    const retained = previous.has(item.key)
    const margin = retained ? 24 : 0
    const radius = item.projectedRadius * (1.12 / PLANET_BODY_SCALE)
    if (item.priority <= 0 && item.projectedRadius < (retained ? 6 : 8)) return []
    if (item.x + radius < -margin || item.x - radius > width + margin ||
        item.y + radius < -margin || item.y - radius > height + margin) return []
    const visible = item.x + radius >= 0 && item.x - radius <= width &&
      item.y + radius >= 0 && item.y - radius <= height
    return [{ item, visible, score: item.projectedRadius * (retained ? 1.15 : 1) }]
  })
  // Запасной материал за границей окна сохраняется только при свободном
  // бюджете; он не вытесняет реально видимый выбранный сектор.
  ranked.sort((a, b) => Number(b.visible) - Number(a.visible) || b.item.priority - a.item.priority || b.score - a.score ||
    (a.item.key < b.item.key ? -1 : a.item.key > b.item.key ? 1 : 0))
  const selected: string[] = []
  const seen = new Set<string>()
  let cost = 0
  for (const { item } of ranked) {
    if (selected.length >= MAX_DETAILED_PLANETS) break
    if (seen.has(item.key) || cost + item.spritePixels > MAX_PLANET_CACHE_PIXELS) continue
    seen.add(item.key)
    selected.push(item.key)
    cost += item.spritePixels
  }
  return selected
}

/** Конечный приоритетный прогрев существующим RAF, без дополнительного таймера. */
export function planPlanetWarmup(
  ranked: readonly string[], ready: (key: string) => boolean, failed: ReadonlySet<string>
): { keys: string[]; pending: boolean } {
  const remaining = ranked.filter(key => !ready(key) && !failed.has(key))
  return { keys: remaining.slice(0, MAX_PLANET_WARMUPS_PER_FRAME), pending: remaining.length > MAX_PLANET_WARMUPS_PER_FRAME }
}

/** Не позволяем eviction новой планетой вытеснять другой текущий материал. */
export function rememberBoundedPlanetSprite<T>(
  cache: Map<string, T>, key: string, value: T, active: ReadonlySet<string>, pixels: (value: T) => number
): boolean {
  const cost = pixels(value)
  if (!Number.isFinite(cost) || cost <= 0 || cost > MAX_PLANET_CACHE_PIXELS) return false
  let used = 0
  let count = 0
  for (const [otherKey, item] of cache) if (otherKey !== key) {
    used += pixels(item)
    count++
  }
  // Сначала проверяем, помещается ли защищённый набор, не удаляя
  // уже готовые спрайты при входных данных вне ограничения.
  let protectedCost = 0, protectedCount = 0
  for (const [otherKey, item] of cache) if (otherKey !== key && active.has(otherKey)) {
    protectedCost += pixels(item)
    protectedCount++
  }
  if (protectedCost + cost > MAX_PLANET_CACHE_PIXELS || protectedCount + 1 > MAX_PLANET_SPRITES) return false
  for (const [otherKey, item] of cache) {
    if (used + cost <= MAX_PLANET_CACHE_PIXELS && count + 1 <= MAX_PLANET_SPRITES) break
    if (otherKey === key || active.has(otherKey)) continue
    used -= pixels(item)
    count--
    cache.delete(otherKey)
  }
  cache.delete(key)
  cache.set(key, value)
  return true
}

/** Статичная неоднородная корона и тонкие протуберанцы, а не датчик активности. */
export function paintStellarCorona(ctx: CanvasRenderingContext2D, radius: number): void {
  ctx.save()
  const count = 48
  for (let index = 0; index < count; index++) {
    const a = index * Math.PI * 2 / count + (hash2(index, 6, 481) - .5) * .07
    const lance = hash2(index, 7, 481)
    const end = radius * (1.025 + lance ** 3 * .53)
    const sx = Math.cos(a) * radius * .97, sy = Math.sin(a) * radius * .97
    const ex = Math.cos(a + .035) * end, ey = Math.sin(a + .035) * end
    const strand = ctx.createLinearGradient(sx, sy, ex, ey)
    strand.addColorStop(0, '#fff0bd91')
    strand.addColorStop(.24, '#ffb4495c')
    strand.addColorStop(1, '#f17b2300')
    ctx.beginPath(); ctx.moveTo(sx, sy); ctx.lineTo(ex, ey)
    ctx.strokeStyle = strand
    ctx.lineWidth = Math.max(.45, radius * (.009 + lance * .012))
    ctx.stroke()
  }
  // Небольшие дуги магнитной короны остаются в пределах декоративного halo.
  for (let index = 0; index < 7; index++) {
    const a = index * 2.399963 + .4
    const width = .12 + hash2(index, 11, 718) * .18
    const peak = radius * (1.09 + hash2(index, 12, 718) * .25)
    ctx.beginPath()
    ctx.moveTo(Math.cos(a - width) * radius * .99, Math.sin(a - width) * radius * .99)
    ctx.quadraticCurveTo(Math.cos(a) * peak * 1.38, Math.sin(a) * peak * 1.38,
      Math.cos(a + width) * radius * .99, Math.sin(a + width) * radius * .99)
    ctx.lineWidth = Math.max(.45, radius * .014)
    ctx.strokeStyle = '#ffc66a4d'
    ctx.stroke()
  }
  ctx.restore()
}

/** Тонкая грануляция звезды без мерцания и ложных вспышек активности. */
export function paintStellarSurface(ctx: CanvasRenderingContext2D, radius: number): void {
  const size = 224
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = size
  const material = canvas.getContext('2d')
  if (!material) return
  const image = material.createImageData(size, size)
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const nx = (x + .5 - size / 2) / (size / 2), ny = (y + .5 - size / 2) / (size / 2)
    const rr = nx * nx + ny * ny
    if (rr >= 1) continue
    const z = Math.sqrt(1 - rr)
    // Project the convection pattern onto a sphere. Granules compress at
    // the limb rather than remaining uniform screen-space speckle.
    const lon = Math.atan2(nx, z) / Math.PI
    const lat = Math.asin(ny) / Math.PI
    const px = lon * 19, py = lat * 21
    const convection = fbm(px * .38, py * .38, 43, 3)
    const granular = fbm(px + convection * 3.2, py - convection * 2.8, 816, 4)
    const filament = smooth(clamp((granular - .30) / .48))
    const brightCell = smooth(clamp((convection - .32) / .38))
    const heat = clamp(.31 + brightCell * .43 + filament * .26)
    // Limb darkening gives the self-luminous star a spherical volume.
    // Keep broad convection visible; tiny detail only modulates the color.
    const limb = .48 + .52 * Math.pow(z, .56)
    const i = (y * size + x) * 4
    image.data[i] = Math.round((212 + heat * 43) * (.76 + limb * .24))
    image.data[i + 1] = Math.round((82 + heat * 151) * limb)
    image.data[i + 2] = Math.round((21 + heat * 126) * limb)
    image.data[i + 3] = Math.round(clamp((1 - rr) * 48) * 248)
  }
  material.putImageData(image, 0, 0)
  ctx.drawImage(canvas, -radius, -radius, radius * 2, radius * 2)
}
/**
 * One neutral 48 px moon material for close-up module markers.
 * A moon represents the existing module, not an individual file or activity.
 * Its illumination faces +x and the scene turns it toward Eva.
 */
export function createModuleMoonMaterial(): HTMLCanvasElement | null {
  const size = 48
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = size
  const material = canvas.getContext('2d')
  if (!material) return null
  const image = material.createImageData(size, size)
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) {
    const nx = (x + .5 - size / 2) / (size / 2), ny = (y + .5 - size / 2) / (size / 2)
    const rr = nx * nx + ny * ny
    if (rr >= 1) continue
    const z = Math.sqrt(1 - rr)
    const illumination = .16 + .84 * smooth(clamp((nx * .83 + z * .56 + .09) / .86))
    const rock = fbm(nx * 5.2, ny * 5.2, 2937, 3)
    const relief = .70 + .30 * rock
    const i = (y * size + x) * 4
    image.data[i] = Math.round(14 + 108 * illumination * relief)
    image.data[i + 1] = Math.round(17 + 106 * illumination * relief)
    image.data[i + 2] = Math.round(27 + 113 * illumination * relief)
    image.data[i + 3] = Math.round(clamp((1 - rr) * 22) * 255)
  }
  material.putImageData(image, 0, 0)
  return canvas
}

/** Стабильная геометрия станции роли; не зависит от задачи или кадров. */
export function stationArmAngles(role: string): readonly number[] {
  const count = role === 'analyst' ? 3 : role === 'strategist' ? 4 : role === 'decision_coordinator' ? 5 : 2
  const offset = role === 'decision_coordinator' ? Math.PI / 4 : role === 'analyst' ? -Math.PI / 2 : 0
  return Array.from({ length: count }, (_, index) => offset + index * 2 * Math.PI / count)
}

/** Stable hull outline inside the existing 24-unit station radius.
 * Executor (and unknown) uses an elongated capsule, analyst a triangle,
 * strategist a diamond, and decision coordinator a pentagon.
 */
export function stationHullVertices(role: string): readonly (readonly [number, number])[] {
  const arms = stationArmAngles(role)
  if (arms.length === 2) return [
    [-16.5, 0], [-10.5, -10.5], [10.5, -10.5],
    [16.5, 0], [10.5, 10.5], [-10.5, 10.5]
  ]
  return arms.map(angle => [Math.cos(angle) * 17.2, Math.sin(angle) * 17.2] as const)
}

/** Металлический корпус, солнечные панели и огни одной существующей станции агента.
 * Неподвижный материал рисуется один раз в спрайт; орбита и статус отдельно.
 * Геометрия укладывается в прежнюю зону выбора радиусом 24 мировых единицы.
 */
export function paintAgentStation(ctx: CanvasRenderingContext2D, color: string, role: string): void {
  ctx.save()
  const metal = ctx.createLinearGradient(-14, -17, 15, 17)
  metal.addColorStop(0, '#e8f1ff')
  metal.addColorStop(.24, '#748da7')
  metal.addColorStop(.48, '#26374c')
  metal.addColorStop(.68, '#a0b6cb')
  metal.addColorStop(1, '#283747')
  for (const angle of stationArmAngles(role)) {
    ctx.save(); ctx.rotate(angle)
    // Соединительный ферменный узел и тонкий край двухслойной батареи.
    ctx.fillStyle = '#12233a'; ctx.fillRect(10, -3.5, 11, 7)
    ctx.fillStyle = metal; ctx.fillRect(10, -1.8, 9.5, 3.6)
    const panel = ctx.createLinearGradient(13, -6, 22, 6)
    panel.addColorStop(0, '#385f86'); panel.addColorStop(.5, '#183754'); panel.addColorStop(1, '#09192b')
    ctx.fillStyle = panel
    ctx.beginPath(); ctx.moveTo(14.5, -6.2); ctx.lineTo(22, -4.8); ctx.lineTo(22, 4.8); ctx.lineTo(14.5, 6.2); ctx.closePath(); ctx.fill()
    ctx.lineWidth = .9; ctx.strokeStyle = '#bcd2e5'; ctx.stroke()
    ctx.strokeStyle = '#6084a0'; ctx.beginPath(); ctx.moveTo(18.5, -5); ctx.lineTo(18.5, 5); ctx.moveTo(15, 0); ctx.lineTo(21.5, 0); ctx.stroke()
    ctx.fillStyle = color; ctx.fillRect(20, -1.35, 1.6, 2.7)
    ctx.restore()
  }
  // Different hull silhouettes remain legible even without color or a label.
  const hull = stationHullVertices(role)
  const traceHull = (scale: number): void => {
    ctx.beginPath()
    hull.forEach(([x, y], index) => {
      if (index === 0) ctx.moveTo(x * scale, y * scale)
      else ctx.lineTo(x * scale, y * scale)
    })
    ctx.closePath()
  }
  traceHull(1)
  ctx.fillStyle = metal; ctx.fill(); ctx.strokeStyle = '#101b2c'; ctx.lineWidth = .8; ctx.stroke()
  traceHull(.82)
  ctx.fillStyle = '#26374c'; ctx.fill(); ctx.strokeStyle = color + 'e0'; ctx.lineWidth = 1.25; ctx.stroke()
  // The compact central well stays dark for the independent activity glyph.
  const glass = ctx.createRadialGradient(-2.2, -2.7, 0, 0, 0, 6.5)
  glass.addColorStop(0, color + '49'); glass.addColorStop(.55, '#172638'); glass.addColorStop(1, '#070f1c')
  ctx.beginPath(); ctx.arc(0, 0, 6.5, 0, Math.PI * 2); ctx.fillStyle = glass; ctx.fill()
  ctx.strokeStyle = '#b6c8dc'; ctx.lineWidth = .75; ctx.stroke()
  ctx.restore()
}

const glowSpriteCache = new Map<string, HTMLCanvasElement>()

/** Pre-baked 64x64 HDR glow sprite for fast additive pulse/particle rendering (0 per-frame gradient allocations). */
export function getGlowSprite(color: string): HTMLCanvasElement | null {
  const cached = glowSpriteCache.get(color)
  if (cached) return cached
  const size = 64
  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = size
  const gctx = canvas.getContext('2d')
  if (!gctx) return null
  const half = size / 2
  const grad = gctx.createRadialGradient(half, half, 0, half, half, half)
  grad.addColorStop(0, '#ffffff')
  grad.addColorStop(0.14, color)
  grad.addColorStop(0.38, color + '88')
  grad.addColorStop(0.68, color + '22')
  grad.addColorStop(1, 'transparent')
  gctx.fillStyle = grad
  gctx.fillRect(0, 0, size, size)
  if (glowSpriteCache.size >= 48) {
    const oldest = glowSpriteCache.keys().next().value
    if (oldest !== undefined) glowSpriteCache.delete(oldest)
  }
  glowSpriteCache.set(color, canvas)
  return canvas
}

let cachedStarFlare: HTMLCanvasElement | null | undefined

/** Pre-baked anamorphic lens flare sprite for the central star Eva. */
export function getStarFlareSprite(): HTMLCanvasElement | null {
  if (cachedStarFlare !== undefined) return cachedStarFlare
  const width = 280
  const height = 84
  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = height
  const fctx = canvas.getContext('2d')
  if (!fctx) {
    cachedStarFlare = null
    return null
  }
  const cx = width / 2
  const cy = height / 2
  // Horizontal anamorphic streak.
  fctx.save()
  fctx.translate(cx, cy)
  fctx.scale(1, 0.085)
  const streak = fctx.createRadialGradient(0, 0, 0, 0, 0, cx)
  streak.addColorStop(0, 'rgba(255, 246, 214, 0.92)')
  streak.addColorStop(0.18, 'rgba(255, 198, 102, 0.55)')
  streak.addColorStop(0.55, 'rgba(138, 196, 255, 0.16)')
  streak.addColorStop(1, 'transparent')
  fctx.fillStyle = streak
  fctx.beginPath()
  fctx.arc(0, 0, cx, 0, Math.PI * 2)
  fctx.fill()
  fctx.restore()

  // Soft warm central core halo.
  const halo = fctx.createRadialGradient(cx, cy, 0, cx, cy, height * 0.48)
  halo.addColorStop(0, 'rgba(255, 250, 232, 0.85)')
  halo.addColorStop(0.32, 'rgba(255, 192, 92, 0.36)')
  halo.addColorStop(1, 'transparent')
  fctx.fillStyle = halo
  fctx.fillRect(0, 0, width, height)

  cachedStarFlare = canvas
  return canvas
}
