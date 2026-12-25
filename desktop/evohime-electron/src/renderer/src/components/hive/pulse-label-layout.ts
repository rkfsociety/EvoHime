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