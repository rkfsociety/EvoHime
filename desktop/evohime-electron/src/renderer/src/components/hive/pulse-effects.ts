import type { HoneycombPulseDispatch } from '@shared/hive-city-map'
import { dispatchTargetModule, resolveDispatchCluster, type PulseCityLayout } from './pulse-layout'

export type Activity = 'idle' | 'work' | 'think' | 'read' | 'write' | 'verify' | 'wait' | 'done' | 'error'

export const ACTIVITY_LABELS: Record<Activity, string> = {
  idle: 'Ожидание', work: 'Работает', think: 'Обдумывает задачу', read: 'Читает файл',
  write: 'Записывает файл', verify: 'Проверяет отчёт', wait: 'Ожидает подтверждения',
  done: 'Задача завершена', error: 'Ошибка'
}

export function activityFor(action: string, busy: boolean, dispatch?: HoneycombPulseDispatch): Activity {
  const normalized = action.trim().toLowerCase()
  switch (normalized) {
    case 'queued': case 'aborted': case 'cancelled': return 'idle'
    case 'rejected': case 'failed': case 'timed out': return 'error'
    case 'completed': return 'done'
    case 'waiting for parent': case 'waiting for approval': case 'waiting_approval': return 'wait'
    case 'validating report': case 'verifying': return 'verify'
  }
  if (!busy) return 'idle'
  if (dispatch?.pulseKind === 'file_access') {
    if (dispatch.accessKind === 'write' || dispatch.accessKind === 'read') return dispatch.accessKind
  }
  switch (normalized) {
    case 'thinking': case 'reasoning': case 'revising plan': return 'think'
    case 'reading': case 'read': return 'read'
    case 'write': case 'edit': case 'writing': return 'write'
    default: return 'work'
  }
}

/** Display palette shared by the map, travelling markers and its visible legend. */
export const HIVE_PULSE_COLORS = {
  read: '#58caff',
  write: '#ffac47',
  report: '#62efb0',
  decision: '#ffc577',
  analysis: '#c4a0ff'
} as const

const colors: Partial<Record<Activity, string>> = {
  read: HIVE_PULSE_COLORS.read, write: HIVE_PULSE_COLORS.write, wait: '#ffe066',
  verify: '#65efcf', done: '#56efa2', error: '#ff647c'
}

export function activityColor(activity: Activity, fallback: string): string {
  return colors[activity] ?? fallback
}

export function pulseColor(dispatch: HoneycombPulseDispatch | undefined, fallback: string): string {
  if (dispatch?.pulseKind === 'report') return HIVE_PULSE_COLORS.report
  if (dispatch?.pulseKind === 'decision') return HIVE_PULSE_COLORS.decision
  if (dispatch?.pulseKind === 'analysis') return HIVE_PULSE_COLORS.analysis
  return activityColor(activityFor('', true, dispatch), fallback)
}

export function moduleTouches(layout: PulseCityLayout, dispatches: readonly HoneycombPulseDispatch[]) {
  const targets = new Map<string, string>()
  for (const dispatch of dispatches) {
    if (dispatch.pulseKind !== 'file_access') continue
    const cluster = resolveDispatchCluster(layout, dispatch)
    const target = cluster && dispatchTargetModule(cluster, dispatch)
    if (target) targets.set(dispatch.id, target.id)
  }
  return targets
}

export function heatOpacity(ageMs: number): number {
  return Math.max(0, 1 - Math.max(0, ageMs) / 12000) ** 2
}

type Point = { x: number; y: number }

export function drawWave(ctx: CanvasRenderingContext2D, point: Point, radius: number, t: number, color: string): void {
  if (t < 0 || t >= 1) return
  ctx.save()
  ctx.globalAlpha *= (1 - t) ** 2
  ctx.beginPath()
  ctx.arc(point.x, point.y, radius * (1 + t * 1.65), 0, Math.PI * 2)
  ctx.strokeStyle = color
  ctx.lineWidth = 3
  ctx.stroke()
  ctx.restore()
}

export function drawActivity(ctx: CanvasRenderingContext2D, point: Point, state: Activity, color: string, time: number): void {
  ctx.save()
  ctx.translate(point.x, point.y)
  ctx.fillStyle = color
  ctx.strokeStyle = color
  ctx.lineWidth = 2.5
  if (state === 'think') {
    for (let i = 0; i < 3; i++) {
      const angle = time / 420 + i * Math.PI * 2 / 3
      ctx.beginPath()
      ctx.arc(Math.cos(angle) * 8, Math.sin(angle) * 8, 2.6, 0, Math.PI * 2)
      ctx.fill()
    }
  } else if (state === 'verify') {
    const y = Math.sin(time / 300) * 10
    ctx.fillRect(-10, y - 1.5, 20, 3)
  } else if (state === 'read' || state === 'write') {
    const t = (time % 1300) / 1300
    const distance = 6 + 13 * (state === 'read' ? 1 - t : t)
    for (let i = 0; i < 3; i++) {
      ctx.rotate(Math.PI * 2 / 3)
      ctx.fillRect(distance - 2, -2, 4, 4)
    }
  } else if (state === 'wait') {
    ctx.fillRect(-6, -7, 4, 14)
    ctx.fillRect(2, -7, 4, 14)
  } else if (state === 'error') {
    ctx.globalAlpha *= 0.75 + 0.25 * Math.cos(time / 230)
    ctx.fillRect(-2, -9, 4, 11)
    ctx.fillRect(-2, 5, 4, 4)
  } else if (state === 'done') {
    ctx.beginPath()
    ctx.moveTo(-8, 0)
    ctx.lineTo(-2, 6)
    ctx.lineTo(9, -6)
    ctx.stroke()
  }
  ctx.restore()
}

/** Узнаваемый силуэт корабля с корпусом, кабиной и подсветкой двигателя. */
/** Корпус реального dispatch; направление и габариты остаются прежними. */
export function drawPacket(ctx: CanvasRenderingContext2D, point: Point, target: Point, kind: string, radius: number, color = '#bdeaff'): void {
  ctx.save()
  ctx.translate(point.x, point.y)
  ctx.rotate(Math.atan2(target.y, target.x))
  ctx.scale(radius, radius)
  const cargo = kind === 'file_access'
  const wing = cargo ? .86 : 1.04
  // Два узких двигателя, цвет которых соответствует фактическому
  // dispatch. Не расширяем корпус и не добавляем фиктивные маркеры.
  const exhaust = ctx.createLinearGradient(-1.7, 0, -.62, 0)
  exhaust.addColorStop(0, 'transparent')
  exhaust.addColorStop(.55, color + '78')
  exhaust.addColorStop(1, '#fff')
  ctx.fillStyle = exhaust
  for (const y of [-.095, .095]) {
    ctx.beginPath()
    ctx.moveTo(-1.7, y * .5); ctx.lineTo(-.62, y - .11); ctx.lineTo(-.62, y + .11)
    ctx.closePath(); ctx.fill()
  }

  // Темнее нижняя грань, холодный металл на освещённой верхней,
  // тонкий центральный киль и отдельное стекло кабины.
  const hull = ctx.createLinearGradient(0, -wing, 0, wing)
  hull.addColorStop(0, '#f2eaff')
  hull.addColorStop(.28, '#9098b9')
  hull.addColorStop(.48, '#34415c')
  hull.addColorStop(.58, '#cad5e9')
  hull.addColorStop(1, '#34405a')
  ctx.fillStyle = hull
  ctx.beginPath()
  ctx.moveTo(1.38, 0)
  ctx.lineTo(.18, -.35)
  ctx.lineTo(-.53, -wing)
  ctx.lineTo(-.91, -wing * .72)
  ctx.lineTo(-.69, -.24)
  ctx.lineTo(-1.05, -.17)
  ctx.lineTo(-1.05, .17)
  ctx.lineTo(-.69, .24)
  ctx.lineTo(-.91, wing * .72)
  ctx.lineTo(-.53, wing)
  ctx.lineTo(.18, .35)
  ctx.closePath()
  ctx.fill()
  ctx.strokeStyle = '#e8e8f5'
  ctx.lineWidth = .055
  ctx.stroke()

  ctx.fillStyle = '#233049'
  for (const side of [-1, 1]) {
    ctx.beginPath()
    ctx.moveTo(.45, side * .17)
    ctx.lineTo(-.49, side * wing * .78)
    ctx.lineTo(-.70, side * wing * .62)
    ctx.lineTo(-.48, side * .16)
    ctx.closePath(); ctx.fill()
  }
  ctx.beginPath()
  ctx.moveTo(1.17, 0)
  ctx.lineTo(-.65, -.095)
  ctx.lineTo(-.65, .095)
  ctx.closePath()
  ctx.fillStyle = '#e4e6f4'
  ctx.fill()

  const canopy = ctx.createLinearGradient(.2, -.21, .58, .21)
  canopy.addColorStop(0, '#b8cced')
  canopy.addColorStop(.33, '#526381')
  canopy.addColorStop(1, '#0c182b')
  ctx.fillStyle = canopy
  ctx.beginPath()
  ctx.ellipse(.45, 0, .35, .18, 0, 0, Math.PI * 2)
  ctx.fill()
  ctx.fillStyle = color
  ctx.fillRect(-.98, -.13, .32, .26)
  ctx.fillRect(-.62, -wing * .83, .20, .09)
  ctx.fillRect(-.62, wing * .74, .20, .09)
  ctx.restore()
}
