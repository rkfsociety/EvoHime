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
  occupied: readonly LabelBox[]
): LabelBox | null {
  const gap = 5
  const { width, height } = size
  if (width > viewport.width || height > viewport.height) return null
  const maxX = viewport.x + viewport.width - width
  const maxY = viewport.y + viewport.height - height
  const clampX = (x: number): number => Math.max(viewport.x, Math.min(maxX, x))
  const clampY = (y: number): number => Math.max(viewport.y, Math.min(maxY, y))
  const put = (x: number, y: number): LabelBox => ({ x: clampX(x), y: clampY(y), width, height })
  const preferredX = anchor.x - width / 2
  const preferredY = anchor.y - anchor.radius - gap - height
  const centerY = anchor.y - height / 2
  const candidates = [
    put(preferredX, preferredY),
    put(preferredX, anchor.y + anchor.radius + gap),
    put(anchor.x + anchor.radius + gap, centerY),
    put(anchor.x - anchor.radius - gap - width, centerY)
  ]
  const overlapsX = (x: number, box: LabelBox): boolean =>
    x < box.x + box.width + gap && x + width + gap > box.x
  const fits = (x: number, y: number): boolean => !occupied.some((box) =>
    overlapsX(x, box) && y < box.y + box.height + gap && y + height + gap > box.y
  )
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
