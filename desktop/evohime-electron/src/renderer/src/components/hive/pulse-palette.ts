/** Colors used by the canvas, resolved from the application's theme. */
export interface PulsePalette {
  background: string
  edge: string
  grid: string
  city: string
  street: string
  line: string
  cluster: string
  roof: string
  roofInner: string
  detail: string
  label: string
  text: string
  muted: string
  queenOuter: string
  queenMid: string
  queenInner: string
  queenCore: string
  working: string
  accent: string
}

export const DEFAULT_PULSE_PALETTE: PulsePalette = {
  background: '#1c1926', edge: '#15131e', grid: '#302b3e', city: '#272233',
  street: '#1d1928', line: '#50475f', cluster: '#302a3d', roof: '#3b334a',
  roofInner: '#332c42', detail: '#574b68', label: '#211c2c', text: '#e8e8ef',
  muted: '#aaa3bb', queenOuter: '#30283e', queenMid: '#3b3150',
  queenInner: '#493b61', queenCore: '#5b4978', working: '#e0b341', accent: '#8d82e8'
}

/** Canvas colors must be concrete hex values so opacity can be appended safely. */
export function readPulsePalette(style: Pick<CSSStyleDeclaration, 'getPropertyValue'>, resolvedAccent?: string): PulsePalette {
  const read = (name: string, fallback: string): string => {
    const value = style.getPropertyValue(name).trim()
    return /^#[\da-f]{6}$/i.test(value) ? value : fallback
  }
  const map = (name: string, fallback: string): string => read(`--hive-map-${name}`, fallback)
  const defaults = DEFAULT_PULSE_PALETTE
  return {
    background: map('background', defaults.background), edge: map('edge', defaults.edge),
    grid: map('grid', defaults.grid), city: map('city', defaults.city),
    street: map('street', defaults.street), line: map('line', defaults.line),
    cluster: map('cluster', defaults.cluster), roof: map('roof', defaults.roof),
    roofInner: map('roof-inner', defaults.roofInner), detail: map('detail', defaults.detail),
    label: map('label', defaults.label), text: map('text', defaults.text), muted: map('muted', defaults.muted),
    queenOuter: map('queen-outer', defaults.queenOuter), queenMid: map('queen-mid', defaults.queenMid),
    queenInner: map('queen-inner', defaults.queenInner), queenCore: map('queen-core', defaults.queenCore),
    working: map('working', defaults.working),
    accent: resolvedAccent && /^#[\da-f]{6}$/i.test(resolvedAccent)
      ? resolvedAccent : read('--accent', read('--chosen-color', defaults.accent))
  }
}

/** Converts the theme's CSS color (including oklch) to canvas sRGB. */
export function resolvePulseAccent(color: string, context: CanvasRenderingContext2D): string {
  context.clearRect(0, 0, 1, 1)
  context.fillStyle = color
  context.fillRect(0, 0, 1, 1)
  const [red, green, blue] = context.getImageData(0, 0, 1, 1).data
  return '#' + [red, green, blue].map((channel) => (channel ?? 0).toString(16).padStart(2, '0')).join('')
}
