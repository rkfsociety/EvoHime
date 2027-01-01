export interface LabelBox {
  readonly x: number
  readonly y: number
  readonly width: number
  readonly height: number
}

/** Wraps a name to the available width, including words wider than one line. */
export function wrapPulseLabel(text: string, width: number, measure: (text: string) => number): string[] {
  const lines: string[] = []
  let line = ''
  for (const word of text.trim().split(/\s+/)) {
    const joined = line ? `${line} ${word}` : word
    if (measure(joined) <= width) {
      line = joined
      continue
    }
    if (line) lines.push(line)
    if (measure(word) <= width) {
      line = word
      continue
    }
    line = ''
    for (const character of word) {
      if (line && measure(line + character) > width) {
        lines.push(line)
        line = ''
      }
      line += character
    }
  }
  if (line) lines.push(line)
  return lines
}

const SECTOR_DISPLAY_NAMES: Readonly<Record<string, string>> = {
  citadel: 'Цитадель',
  storage: 'Хранилище',
  docs: 'Документация',
  gateway: 'Шлюзы',
  ui: 'Интерфейс',
  service: 'Сервисы',
  worker: 'Воркеры'
}
export const PLANET_LABEL_FONT_PX = 12
export const PLANET_LABEL_LINE_PX = 14
export const PLANET_LABEL_REFERENCE_ZOOM = .46
export const PLANET_MAX_RADIUS = 260
const planetLabelGeometryCache = new Map<string, { readonly lines: readonly string[]; readonly radius: number }>()

export function fullSectorLabelText(label: string): string {
  const clean = label.trim()
  return SECTOR_DISPLAY_NAMES[clean.toLowerCase()] ?? clean
}

/** Full names, word-wrapped once in stable world geometry, not truncated at zoom. */
export function planetLabelGeometry(label: string): { readonly lines: readonly string[]; readonly radius: number } {
  const cached = planetLabelGeometryCache.get(label)
  if (cached) return cached
  const full = fullSectorLabelText(label)
  const measure = (value: string): number => Array.from(value).length * PLANET_LABEL_FONT_PX
  const widestWord = Math.max(0, ...full.split(/\s+/u).map(measure))
  const width = Math.max(14 * PLANET_LABEL_FONT_PX, Math.min(widestWord, 22 * PLANET_LABEL_FONT_PX))
  const lines = wrapPulseLabel(full, width, measure)
  const maxWidth = Math.max(0, ...lines.map(measure))
  // The diagonal covers the complete multiline rectangle within the circular body.
  const screenRadius = Math.hypot(maxWidth / 2 + 8, lines.length * PLANET_LABEL_LINE_PX / 2 + 6)
  const radius = Math.min(PLANET_MAX_RADIUS, Math.max(30,
    Math.ceil(screenRadius / (.96 * PLANET_LABEL_REFERENCE_ZOOM) / 8) * 8))
  const result = { lines, radius }
  if (planetLabelGeometryCache.size >= 256) planetLabelGeometryCache.clear()
  planetLabelGeometryCache.set(label, result)
  return result
}

/** Places a label next to its node, using the nearest free space when the adjacent positions are busy. */
export function placePulseLabel(
  anchor: { readonly x: number; readonly y: number; readonly radius: number },
  size: { readonly width: number; readonly height: number },
  viewport: LabelBox,
  occupied: readonly LabelBox[],
  outward?: { readonly x: number; readonly y: number },
  previousOffset?: { readonly x: number; readonly y: number }
): LabelBox | null {
  const gap = 5
  const { width, height } = size
  if (width > viewport.width || height > viewport.height) return null
  const maxX = viewport.x + viewport.width - width
  const maxY = viewport.y + viewport.height - height
  const clampX = (x: number): number => Math.max(viewport.x, Math.min(maxX, x))
  const clampY = (y: number): number => Math.max(viewport.y, Math.min(maxY, y))
  const put = (x: number, y: number): LabelBox => ({ x: clampX(x), y: clampY(y), width, height })
  let preferredX = anchor.x - width / 2
  let preferredY = anchor.y - anchor.radius - gap - height
  const centerY = anchor.y - height / 2
  const candidates = [
    put(preferredX, preferredY),
    put(preferredX, anchor.y + anchor.radius + gap),
    put(anchor.x + anchor.radius + gap, centerY),
    put(anchor.x - anchor.radius - gap - width, centerY)
  ]
  const outwardLength = outward ? Math.hypot(outward.x, outward.y) : 0
  if (outward && outwardLength > 1e-6) {
    const dx = outward.x / outwardLength, dy = outward.y / outwardLength
    const extent = Math.abs(dx) * width / 2 + Math.abs(dy) * height / 2
    const distance = anchor.radius + gap + extent
    preferredX = anchor.x + dx * distance - width / 2
    preferredY = anchor.y + dy * distance - height / 2
    candidates.sort((a, b) => {
      const score = (box: LabelBox): number =>
        (box.x + width / 2 - anchor.x) * dx + (box.y + height / 2 - anchor.y) * dy
      return score(b) - score(a)
    })
    candidates.unshift(put(preferredX, preferredY))
  }
  const overlapsX = (x: number, box: LabelBox): boolean =>
    x < box.x + box.width + gap && x + width + gap > box.x
  const fits = (x: number, y: number): boolean => !occupied.some((box) =>
    overlapsX(x, box) && y < box.y + box.height + gap && y + height + gap > box.y
  )
  // Подпись движется вместе со своим узлом; меняем сторону только при конфликте.
  if (previousOffset && Number.isFinite(previousOffset.x) && Number.isFinite(previousOffset.y)) {
    const previous = put(anchor.x + previousOffset.x, anchor.y + previousOffset.y)
    if (fits(previous.x, previous.y)) return previous
  }
  const adjacent = candidates.find(({ x, y }) => fits(x, y))
  if (adjacent) return adjacent

  const ordered = [...occupied].sort((a, b) => a.y - b.y)
  const columns = new Set([viewport.x, maxX, clampX(preferredX)])
  for (const box of occupied) {
    columns.add(clampX(box.x - width - gap))
    columns.add(clampX(box.x + box.width + gap))
  }
  let best: LabelBox | null = null
  let distance = Number.POSITIVE_INFINITY
  for (const x of columns) {
    let top = viewport.y
    for (const box of ordered) {
      if (!overlapsX(x, box)) continue
      const before = box.y - gap - height
      if (top <= before) {
        const y = Math.max(top, Math.min(maxY, before, preferredY))
        const score = Math.hypot(x - preferredX, y - preferredY)
        if (score < distance) {
          best = { x, y, width, height }
          distance = score
        }
      }
      top = Math.max(top, box.y + box.height + gap)
      if (top > maxY) break
    }
    if (top <= maxY) {
      const y = Math.max(top, clampY(preferredY))
      const score = Math.hypot(x - preferredX, y - preferredY)
      if (score < distance) {
        best = { x, y, width, height }
        distance = score
      }
    }
  }
  return best
}

export interface PulseModuleLabelPlacement {
  readonly box: LabelBox
  readonly lines: readonly string[]
  readonly detail: string
}

/** Places a module name and optional count inside the visible canvas, preserving full text. */
export function placePulseModuleLabel(
  anchor: { readonly x: number; readonly y: number; readonly radius: number },
  label: string,
  detail: string,
  viewport: LabelBox,
  occupied: readonly LabelBox[],
  measureName: (text: string) => number,
  measureDetail: (text: string) => number,
  outward?: { readonly x: number; readonly y: number }
): PulseModuleLabelPlacement | null {
  const maxWidth = Math.min(224, viewport.width - 16)
  if (maxWidth < 32) return null
  const widths = maxWidth > 160 ? [maxWidth, 160] : [maxWidth]
  for (const width of widths) {
    const lines = wrapPulseLabel(label, width, measureName)
    if (lines.length === 0) return null
    const detailWidth = detail ? measureDetail(detail) : 0
    if (detailWidth > width) continue
    const size = {
      width: Math.max(detailWidth, ...lines.map(measureName)) + 12,
      height: lines.length * 14 + (detail ? 12 : 0) + 6
    }
    const box = placePulseLabel(anchor, size, viewport, occupied, outward)
    if (box) return { box, lines, detail }
  }
  return null
}

/** Фиксированный якорь подписи движущегося объекта, без выбора случайной стороны. */
export function anchorOrbitLabel(
  anchor: { readonly x: number; readonly y: number; readonly radius: number },
  size: { readonly width: number; readonly height: number },
  viewport: LabelBox,
  direction: { readonly x: number; readonly y: number }
): LabelBox {
  const magnitude = Math.hypot(direction.x, direction.y) || 1
  const dx = direction.x / magnitude, dy = direction.y / magnitude
  const extent = Math.abs(dx) * size.width / 2 + Math.abs(dy) * size.height / 2
  const distance = anchor.radius + 6 + extent
  return {
    x: Math.max(viewport.x, Math.min(viewport.x + viewport.width - size.width, anchor.x + dx * distance - size.width / 2)),
    y: Math.max(viewport.y, Math.min(viewport.y + viewport.height - size.height, anchor.y + dy * distance - size.height / 2)),
    ...size
  }
}

export interface OrbitLabelCandidate {
  readonly id: string
  readonly anchor: { readonly x: number; readonly y: number; readonly radius: number }
  readonly outward: { readonly x: number; readonly y: number }
  readonly priority: number
  readonly variants: readonly { readonly width: number; readonly height: number }[]
}
export interface OrbitLabelSlot { readonly variant: number; readonly slot: number; readonly priority?: number }
export interface OrbitLabelPlacement extends OrbitLabelSlot { readonly id: string; readonly box: LabelBox }

export function orbitLabelOverlaps(a: LabelBox, b: LabelBox, gap = 3): boolean {
  return a.x < b.x + b.width + gap && a.x + a.width + gap > b.x &&
    a.y < b.y + b.height + gap && a.y + a.height + gap > b.y
}

/** Однострочный LOD; полное имя остаётся в детали объекта. */
export function compactOrbitLabel(text: string, width: number, measure: (text: string) => number): string {
  const clean = text.trim()
  if (measure(clean) <= width) return clean
  if (measure('…') > width) return ''
  const chars = Array.from(clean)
  while (chars.length > 0) {
    chars.pop()
    const candidate = `${chars.join('').trimEnd()}…`
    if (measure(candidate) <= width) return candidate
  }
  return '…'
}

/** File access changes the live dot and route, not the label admission order. */
export function planetLabelPriority(selected: boolean, hovered: boolean): number {
  return selected ? 7 : hovered ? 6 : 0
}

/** Единый admission: при конфликте подпись не рисуется, а не просвечивает. */
export function admitOrbitLabels(
  candidates: readonly OrbitLabelCandidate[], viewport: LabelBox, reserved: readonly LabelBox[],
  previous: ReadonlyMap<string, OrbitLabelSlot>, maxLabels: number
): OrbitLabelPlacement[] {
  const occupied = [...reserved], placements: OrbitLabelPlacement[] = []
  if (!Number.isFinite(maxLabels) || maxLabels < 1 || viewport.width <= 0 || viewport.height <= 0) return placements
  const offsets = [0, Math.PI, Math.PI / 2, -Math.PI / 2, -Math.PI / 4, Math.PI / 4, -Math.PI * .75, Math.PI * .75]
  const seen = new Set<string>()
  const ordered = [...candidates].sort((a, b) => b.priority - a.priority ||
    Number(previous.has(b.id)) - Number(previous.has(a.id)) || b.anchor.radius - a.anchor.radius ||
    (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
  for (const candidate of ordered) {
    if (placements.length >= Math.floor(maxLabels)) break
    if (seen.has(candidate.id) || ![candidate.anchor.x, candidate.anchor.y, candidate.anchor.radius,
      candidate.outward.x, candidate.outward.y, candidate.priority].every(Number.isFinite)) continue
    const direction = Math.hypot(candidate.outward.x, candidate.outward.y) > 1e-6
      ? Math.atan2(candidate.outward.y, candidate.outward.x) : -Math.PI / 2
    const maxSlots = candidate.priority >= 3 ? 16 : 8
    let accepted: OrbitLabelPlacement | null = null
    const prior = previous.get(candidate.id)
    const variants = candidate.variants.map((_, index) => index)
    // Keep an admitted compact label until it genuinely conflicts, rather
    // than expanding it into newly free space and displacing neighbors.
    // Explicit selection/hover may upgrade a label to its detailed variant.
    const priorityUpgraded = candidate.priority >= 6 && prior?.priority !== undefined && candidate.priority > prior.priority
    if (prior && !priorityUpgraded && variants.includes(prior.variant)) {
      variants.splice(variants.indexOf(prior.variant), 1); variants.unshift(prior.variant)
    }
    for (const variant of variants) {
      const size = candidate.variants[variant]!
      if (![size.width, size.height].every(Number.isFinite) || size.width <= 0 || size.height <= 0 ||
          size.width > viewport.width || size.height > viewport.height) continue
      const slots = Array.from({ length: maxSlots }, (_, slot) => slot)
      if (prior?.variant === variant && slots.includes(prior.slot)) {
        slots.splice(slots.indexOf(prior.slot), 1); slots.unshift(prior.slot)
      }
      for (const slot of slots) {
        const angle = direction + offsets[slot % offsets.length]!
        const anchor = { ...candidate.anchor, radius: candidate.anchor.radius + (slot >= offsets.length ? 14 : 0) }
        const box = anchorOrbitLabel(anchor, size, viewport, { x: Math.cos(angle), y: Math.sin(angle) })
        if (occupied.some(other => orbitLabelOverlaps(box, other))) continue
        accepted = { id: candidate.id, box, variant, slot }
        break
      }
      if (accepted) break
    }
    if (!accepted) continue
    seen.add(accepted.id); occupied.push(accepted.box); placements.push(accepted)
  }
  return placements
}

/** Только размеры неизменного текста; положение, приоритет и допуск пересчитываются каждый кадр. */
export const ORBIT_LABEL_VARIANT_CACHE_LIMIT = 256

export function cachedOrbitLabelVariant<T>(
  cache: Map<string, T>, text: string, detail: string, compact: boolean, maxWidth: number,
  create: () => T
): T {
  const key = JSON.stringify([text, detail, compact, maxWidth])
  if (cache.has(key)) {
    const value = cache.get(key)!
    cache.delete(key)
    cache.set(key, value)
    return value
  }
  const value = create()
  cache.set(key, value)
  while (cache.size > ORBIT_LABEL_VARIANT_CACHE_LIMIT) {
    const oldest = cache.keys().next()
    if (oldest.done) break
    cache.delete(oldest.value)
  }
  return value
}
