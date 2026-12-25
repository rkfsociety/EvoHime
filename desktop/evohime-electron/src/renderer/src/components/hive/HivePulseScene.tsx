import { UiIcon } from '../../UiIcon'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

import type { CityIsland, CityIslandUnavailableReason, HoneycombAgent, HoneycombModuleNode, HoneycombPulseDispatch, HoneycombWorldState } from '@shared/hive-city-map'
import { applyCityIslandToHoneycombCity } from '@shared/hive-city-map'
import { ACTIVITY_LABELS, activityColor, activityFor, drawActivity, drawPacket, drawWave, heatOpacity, moduleTouches, pulseColor } from './pulse-effects'
import { translate } from '../../i18n'
import { DEFAULT_PULSE_PALETTE, readPulsePalette, type PulsePalette } from '@shared/hive-pulse-palette'
import { placePulseLabel, placePulseModuleLabel, wrapPulseLabel, type LabelBox } from './pulse-label-layout'
import {
  buildPulseLayout,
  clusterModuleOffset,
  rotatePulseCity,
  PULSE_MODULE_RADIUS,
  ROLE_COLORS,
  type PulseCityLayout,
  type PulseLayout
} from './pulse-layout'
import {
  buildClusterAccessRoutes,
  chooseOrbitAlignment,
  createPulseJourneyState,
  journeyActiveLine,
  journeyPulsePose,
  journeyTrail,
  stepPulseJourneys,
  type ClusterAccessRoutes,
  type PulseJourneyState
} from './pulse-journeys'

export const MIN_CAMERA_ZOOM = 0.05
export const MAX_CAMERA_ZOOM = 2.6

export interface PulseCamera {
  readonly x: number
  readonly y: number
  readonly zoom: number
}

/** Fits every city and its visible nodes into the current canvas viewport. */
export function fitPulseLayoutCamera(
  layout: PulseLayout,
  viewportWidth: number,
  viewportHeight: number,
  padding = 64,
  center?: { readonly x: number; readonly y: number; readonly minimumRadius: number },
  viewportLabels = false,
  stableOrbit = false
): PulseCamera {
  let minX = Number.POSITIVE_INFINITY
  let minY = Number.POSITIVE_INFINITY
  let maxX = Number.NEGATIVE_INFINITY
  let maxY = Number.NEGATIVE_INFINITY

  const includeCircle = (x: number, y: number, radius: number): void => {
    minX = Math.min(minX, x - radius)
    minY = Math.min(minY, y - radius)
    maxX = Math.max(maxX, x + radius)
    maxY = Math.max(maxY, y + radius)
  }

  for (const city of [layout.primary, ...layout.secondary]) {
    includeCircle(city.centerX, city.centerY, city.queenRadius + 18)
    for (const agent of city.agents) includeCircle(agent.x, agent.y, viewportLabels ? 32 : 72)
    for (const cluster of city.clusters) {
      // Overview labels are placed in screen space; reserve the actual platform and its shallow bevel.
      const extent = viewportLabels ? cluster.radius * 1.03 + 16 : cluster.radius + 42
      if (stableOrbit && city === layout.primary && city.cityBlocks && city.orbitStretch) {
        // Reserve the entire ellipse, not just the current angular position.
        const { x: sx, y: sy } = city.orbitStretch
        const radial = Math.hypot((cluster.x - city.centerX) / sx, (cluster.y - city.centerY) / sy)
        minX = Math.min(minX, city.centerX - radial * sx - extent)
        maxX = Math.max(maxX, city.centerX + radial * sx + extent)
        minY = Math.min(minY, city.centerY - radial * sy - extent)
        maxY = Math.max(maxY, city.centerY + radial * sy + extent)
      } else includeCircle(cluster.x, cluster.y, extent)
    }
  }

  const x = center?.x ?? (minX + maxX) / 2
  const y = center?.y ?? (minY + maxY) / 2
  const boundsWidth = Math.max(1, 2 * Math.max(x - minX, maxX - x, center?.minimumRadius ?? 0))
  const boundsHeight = Math.max(1, 2 * Math.max(y - minY, maxY - y, center?.minimumRadius ?? 0))
  const width = Number.isFinite(viewportWidth) && viewportWidth > 0 ? viewportWidth : 800
  const height = Number.isFinite(viewportHeight) && viewportHeight > 0 ? viewportHeight : 600
  const availableWidth = Math.max(1, width - padding * 2)
  const availableHeight = Math.max(1, height - padding * 2)
  const zoom = Math.max(
    MIN_CAMERA_ZOOM,
    Math.min(MAX_CAMERA_ZOOM, availableWidth / boundsWidth, availableHeight / boundsHeight)
  )

  return {
    x,
    y,
    zoom: stableOrbit ? Math.max(MIN_CAMERA_ZOOM, Math.floor(zoom * 100) / 100) : Number(zoom.toFixed(2))
  }
}

/** Keeps real curved routes inside an automatic viewport without moving its center. */
export function limitPulseCameraToPaths(
  camera: PulseCamera, viewportWidth: number, viewportHeight: number,
  paths: Iterable<readonly { x: number; y: number }[]>, padding = 28
): number {
  let halfWidth = 0, halfHeight = 0
  for (const path of paths) for (const point of path) {
    if (!Number.isFinite(point.x) || !Number.isFinite(point.y)) continue
    halfWidth = Math.max(halfWidth, Math.abs(point.x - camera.x))
    halfHeight = Math.max(halfHeight, Math.abs(point.y - camera.y))
  }
  return Math.max(MIN_CAMERA_ZOOM, Math.min(camera.zoom,
    Math.max(1, viewportWidth / 2 - padding) / Math.max(1, halfWidth),
    Math.max(1, viewportHeight / 2 - padding) / Math.max(1, halfHeight)))
}

/** Duration of route transition in milliseconds. */
const ACCESS_LINE_TRANSITION_MS = 600

/** Dense traffic is shown by moving packets, not by painting a full web of overlapping paths. */
export function pulsePathPresentation(overview: boolean, selected: boolean, reduceMotion: boolean, activeCount: number): 'full' | 'guide' | 'trail' {
  if (!overview || selected || reduceMotion) return 'full'
  return activeCount >= 6 ? 'trail' : 'guide'
}

/**
 * Плавно переводит старую линию в новую: обе выборки по длине дуги,
 * интерполяция по точкам. Нужно при перестройке маршрутов (смена числа
 * агентов/поездок), чтобы линии не «моргали», а перетекали.
 */
function lerpPolylines(
  from: readonly { x: number; y: number }[],
  to: readonly { x: number; y: number }[],
  t: number
): { x: number; y: number }[] {
  // Prepare arc lengths once, rather than recalculating the entire path
  // for every one of the 41 samples on every animation frame.
  const sampler = (path: readonly { x: number; y: number }[]) => {
    const cumulative = [0]
    for (let i = 1; i < path.length; i += 1) {
      cumulative.push(cumulative[i - 1]! + Math.hypot(path[i]!.x - path[i - 1]!.x, path[i]!.y - path[i - 1]!.y))
    }
    const total = cumulative[cumulative.length - 1]!
    let segment = 1
    return (fraction: number): { x: number; y: number } => {
      if (path.length === 1 || total < 1e-9) return path[0]!
      const distance = fraction * total
      while (segment < path.length - 1 && cumulative[segment]! < distance) segment++
      const length = cumulative[segment]! - cumulative[segment - 1]!
      const local = length < 1e-9 ? 0 : Math.min(1, (distance - cumulative[segment - 1]!) / length)
      const a = path[segment - 1]!, b = path[segment]!
      return { x: a.x + (b.x - a.x) * local, y: a.y + (b.y - a.y) * local }
    }
  }
  const sampleFrom = sampler(from), sampleTo = sampler(to)
  const steps = 40
  const points: { x: number; y: number }[] = []
  for (let i = 0; i <= steps; i += 1) {
    const fraction = i / steps
    const a = sampleFrom(fraction)
    const b = sampleTo(fraction)
    points.push({ x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t })
  }
  return points
}

/** Only interpolate the same real dispatch. A new task must never appear to
 * start on the path of a different task merely because they share an agent. */
export function interpolateAccessRoutes(
  previous: ClusterAccessRoutes, current: ClusterAccessRoutes, t: number
): ClusterAccessRoutes {
  if (t >= 1) return current
  const byDispatch = new Map<string, readonly { x: number; y: number }[]>()
  const byPath = new Map<readonly { x: number; y: number }[], readonly { x: number; y: number }[]>()
  for (const [id, path] of current.byDispatch) {
    const prior = previous.byDispatch.get(id)
    const unchanged = prior !== undefined && prior.length === path.length && prior.every((point, index) =>
      point.x === path[index]!.x && point.y === path[index]!.y)
    const interpolated = prior?.length && path.length && !unchanged ? lerpPolylines(prior, path, Math.max(0, t)) : path
    byDispatch.set(id, interpolated)
    byPath.set(path, interpolated)
  }
  const byAgent = new Map([...current.byAgent].map(([id, path]) => [id, byPath.get(path) ?? path] as const))
  return { byDispatch, byAgent }
}

/**
 * Quiet static guides are only needed while a real file dispatch has no
 * rendered journey (e.g. paused). Never redraw a journey's route or resurrect
 * a one-shot dispatch already completed by the visual clock.
 */
export function pendingFileGuides(
  dispatches: readonly HoneycombPulseDispatch[], routes: ClusterAccessRoutes,
  journeys: ReadonlyMap<string, unknown>, completed: ReadonlySet<string>
): readonly { dispatch: HoneycombPulseDispatch; path: readonly { x: number; y: number }[] }[] {
  const seen = new Set<string>()
  return dispatches.flatMap(dispatch => {
    if (dispatch.pulseKind !== 'file_access' || journeys.has(dispatch.id) || completed.has(dispatch.id) || seen.has(dispatch.id)) return []
    seen.add(dispatch.id)
    const path = routes.byDispatch.get(dispatch.id)
    return path && path.length >= 2 ? [{ dispatch, path }] : []
  })
}

export interface HiveCityAgentHint {
  readonly id: string
  readonly displayName?: string
  readonly role: string
  readonly currentAction: string
}

export type HiveCityMapPayload =
  | { readonly available: true; readonly snapshot: import('@shared/hive-city-map').HiveCityMapSnapshot }
  | { readonly available: false; readonly snapshot: null }

export type HiveMapAvailability = 'loading' | 'unavailable' | 'available' | 'project-not-found'

export interface HiveCitySceneProps {
  readonly status: string
  readonly world?: HoneycombWorldState | undefined
  readonly projectMap?: CityIsland | null | undefined
  readonly projectName?: string | undefined
  readonly mapUnavailableReason?: CityIslandUnavailableReason | null | undefined
  readonly mapAvailability?: HiveMapAvailability | undefined
  readonly queenWorking?: boolean | undefined
  readonly approvalIds?: ReadonlySet<string> | undefined
  readonly outcomes?: readonly { taskId: string; eventType: string; id: string }[] | undefined
  readonly queenOverlay?: React.ReactNode | undefined
  readonly timeScale?: number | undefined
  readonly activeAgents?: readonly HiveCityAgentHint[] | undefined
  readonly projectActiveAgentsCount?: number | undefined
  readonly onDispatchArrived?: ((dispatchId: string) => void) | undefined
  readonly oneShotDispatches?: boolean | undefined
  readonly activeAgentsOnly?: boolean | undefined
  readonly overview?: boolean | undefined
  readonly selectedAgentId?: string | null | undefined
  readonly onAgentSelectionChange?: ((id: string | null) => void) | undefined
}

type SelectedTarget =
  | { readonly kind: 'queen'; readonly cityId: string }
  | { readonly kind: 'agent'; readonly id: string }
  | { readonly kind: 'cluster'; readonly id: string }
  | { readonly kind: 'module'; readonly id: string }

interface AnimatedPose {
  x: number
  y: number
  scale: number
}

function buildFallbackWorld(projectName = 'Проект', activeAgents: readonly HiveCityAgentHint[] = []): HoneycombWorldState {
  const active = activeAgents.filter((agent) => agent.currentAction.trim().toLowerCase() !== 'completed')
  const roles = [...new Set(active.map((agent) => agent.role))]
  const ringCoords = [
    { q: 1, r: 0 }, { q: 1, r: -1 }, { q: 0, r: -1 },
    { q: -1, r: 0 }, { q: -1, r: 1 }, { q: 0, r: 1 }
  ]
  return {
    schemaVersion: 3,
    paused: false,
    queenWorking: false,
    primaryCityId: 'city-eva',
    cities: [
      {
        id: 'city-eva',
        projectName,
        isPrimary: true,
        hasQueenCitadel: true,
        citadelExitsCount: 1,
        worldCenterX: 0,
        worldCenterY: 0,
        maxRing: 0,
        sectors: roles.map((role, index) => ({
          id: `fallback-sector-${index}`,
          cityId: 'city-eva',
          coord: ringCoords[index % ringCoords.length]!,
          ring: 1 as const,
          label: role,
          role,
          capacity: 3,
          agents: active.filter((agent) => agent.role === role).map((agent) => ({
            id: agent.id,
            name: agent.displayName?.trim() || role,
            role,
            sectorId: `fallback-sector-${index}`,
            topic: '',
            busy: true,
            activeTripId: null
          }))
        })),
        modules: [],
        edges: []
      }
    ],
    intercityLinks: [],
    activeDispatches: [],
    revision: 1
  }
}

function normalizeHintText(value: string | undefined): string {
  return (value ?? '').trim().toLowerCase()
}

function relayRoleKey(role: string): string {
  return normalizeHintText(role) || 'agent'
}

/**
 * Matches a live Hive agent to a city node the same way `syncLiveHiveWorld`
 * does: by id, then by display name/topic, and by role only when the hint has
 * no display name. Without this, a live agent whose task id differs from the
 * backend node id is drawn twice — as the highlighted node and an extra
 * snapshot node with the same name.
 */
function addActiveAgentHints(
  world: HoneycombWorldState,
  activeAgents: readonly HiveCityAgentHint[] | undefined
): { world: HoneycombWorldState; liveIds: ReadonlyMap<string, string> } {
  const liveIdsByNode = new Map<string, string>()
  if (!activeAgents?.length) return { world, liveIds: liveIdsByNode }
  const cityIndex = world.cities.findIndex((city) => city.id === world.primaryCityId)
  if (cityIndex < 0) return { world, liveIds: liveIdsByNode }
  const city = world.cities[cityIndex]!
  const hints = [...new Map(activeAgents.map((agent, index) => [agent.id || `#${index}`, agent] as const)).values()]
  const idleNodeKeys = new Set<string>()
  for (const [sectorIndex, sector] of city.sectors.entries()) {
    for (const [agentIndex, agent] of sector.agents.entries()) {
      if (hints.some((hint) =>
        normalizeHintText(hint.currentAction) === 'completed' && hint.id === agent.id
      )) {
        idleNodeKeys.add(`${sectorIndex}:${agentIndex}`)
      }
    }
  }
  const matchedHints = new Map<string, HiveCityAgentHint>()
  const findNode = (predicate: (agent: HoneycombAgent) => boolean): string | undefined => {
    for (const [sectorIndex, sector] of city.sectors.entries()) {
      for (const [agentIndex, agent] of sector.agents.entries()) {
        const key = `${sectorIndex}:${agentIndex}`
        if (!matchedHints.has(key) && !idleNodeKeys.has(key) && predicate(agent)) return key
      }
    }
    return undefined
  }
  const missing: HiveCityAgentHint[] = []
  for (const agent of hints) {
    if (normalizeHintText(agent.currentAction) === 'completed') continue
    const label = normalizeHintText(agent.displayName)
    let matched = findNode((candidate) => candidate.id === agent.id)
    if (!matched && label) {
      matched = findNode(
        (candidate) => normalizeHintText(candidate.topic) === label || normalizeHintText(candidate.name) === label
      )
    }
    if (!matched && !label) {
      const role = relayRoleKey(agent.role)
      matched = findNode((candidate) => normalizeHintText(candidate.role) === role)
    }
    if (matched) {
      matchedHints.set(matched, agent)
    } else {
      missing.push(agent)
    }
  }
  const roles = [...new Set(missing.map((agent) => agent.role))]
  const ringCoords = [
    { q: 1, r: 0 }, { q: 1, r: -1 }, { q: 0, r: -1 },
    { q: -1, r: 0 }, { q: -1, r: 1 }, { q: 0, r: 1 }
  ]
  const addedSectors = roles.map((role, index) => ({
    id: `snapshot-sector-${index}`,
    cityId: city.id,
    coord: ringCoords[index % ringCoords.length]!,
    ring: 1 as const,
    label: role,
    role,
    capacity: 3,
    agents: missing.filter((agent) => agent.role === role).map((agent) => ({
      id: agent.id,
      name: agent.displayName?.trim() || role,
      role,
      sectorId: `snapshot-sector-${index}`,
      topic: '',
      busy: true,
      activeTripId: null
    }))
  }))
  for (const agent of missing) liveIdsByNode.set(agent.id, agent.id)
  const sectors = city.sectors.map((sector, sectorIndex) => ({
    ...sector,
    agents: sector.agents.map((agent, agentIndex) => {
      const key = `${sectorIndex}:${agentIndex}`
      const hint = matchedHints.get(key)
      if (hint) {
        liveIdsByNode.set(agent.id, hint.id)
        const name = hint.displayName?.trim() || agent.name
        return agent.busy && agent.name === name ? agent : { ...agent, name, busy: true }
      }
      if (idleNodeKeys.has(key) && (agent.busy || agent.activeTripId !== null)) {
        return { ...agent, busy: false, activeTripId: null }
      }
      return agent
    })
  }))
  const cities = [...world.cities]
  cities[cityIndex] = { ...city, sectors: [...sectors, ...addedSectors] }
  return { world: { ...world, cities }, liveIds: liveIdsByNode }
}

function mapUnavailableText(reason: CityIslandUnavailableReason | null | undefined): string {
  switch (reason) {
    case 'repo_not_found': return 'Папка проекта не найдена'
    case 'repo_unreadable': return 'Не удалось прочитать папку проекта'
    case 'permission_denied': return 'Нет доступа к папке проекта'
    case 'invalid_manifest': return 'Не удалось разобрать структуру проекта'
    case 'scan_timeout': return 'Сканирование проекта превысило лимит времени'
    default: return 'Карта проекта недоступна'
  }
}

/** Converts the theme's CSS color (including oklch) to canvas sRGB. */
function resolvePulseAccent(color: string, context: CanvasRenderingContext2D): string {
  context.clearRect(0, 0, 1, 1)
  context.fillStyle = color
  context.fillRect(0, 0, 1, 1)
  const [red, green, blue] = context.getImageData(0, 0, 1, 1).data
  return '#' + [red, green, blue].map((channel) => (channel ?? 0).toString(16).padStart(2, '0')).join('')
}

function agentColor(role: string): string {
  return ROLE_COLORS[role] ?? '#94a3b8'
}

function drawSectorConnections(
  ctx: CanvasRenderingContext2D,
  cityLayout: PulseCityLayout,
  poses: ReadonlyMap<string, AnimatedPose>,
  hover: SelectedTarget | null,
  palette: PulsePalette
): void {
  const clusterByModuleId = new Map<string, (typeof cityLayout.clusters)[number]>()
  for (const cluster of cityLayout.clusters) {
    for (const module of cluster.modules) clusterByModuleId.set(module.id, cluster)
  }

  const highlighted = hover?.kind === 'cluster' ? hover.id
    : hover?.kind === 'module' ? clusterByModuleId.get(hover.id)?.id : undefined
  const connections = new Map<string, Map<string, number>>()
  for (const edge of cityLayout.city.edges) {
    const from = clusterByModuleId.get(edge.fromId)
    const to = clusterByModuleId.get(edge.toId)
    if (!from || !to || from.id === to.id) continue
    const targets = connections.get(from.id) ?? new Map<string, number>()
    targets.set(to.id, (targets.get(to.id) ?? 0) + 1)
    connections.set(from.id, targets)
  }

  ctx.save()
  const baseAlpha = ctx.globalAlpha
  const centerX = cityLayout.centerX
  const centerY = cityLayout.centerY
  const extentX = Math.max(1, ...cityLayout.clusters.map((cluster) => Math.abs(cluster.x - centerX)))
  const extentY = Math.max(1, ...cityLayout.clusters.map((cluster) => Math.abs(cluster.y - centerY)))
  let laneIndex = 0
  for (const [fromId, targets] of connections) {
    const from = cityLayout.clusters.find((cluster) => cluster.id === fromId)
    const fromPose = poses.get(fromId)
    if (!from || !fromPose) continue
    for (const [toId, count] of targets) {
      const to = cityLayout.clusters.find((cluster) => cluster.id === toId)
      const toPose = poses.get(toId)
      if (!to || !toPose) continue

      const dx = toPose.x - fromPose.x
      const dy = toPose.y - fromPose.y
      const distance = Math.hypot(dx, dy)
      if (distance <= 0) continue
      const unitX = dx / distance
      const unitY = dy / distance
      const fromRadius = from.radius * 0.86 * fromPose.scale
      const toRadius = to.radius * 0.86 * toPose.scale
      if (distance <= fromRadius + toRadius) continue

      let startX = fromPose.x + unitX * fromRadius
      let startY = fromPose.y + unitY * fromRadius
      let endX = toPose.x - unitX * toRadius
      let endY = toPose.y - unitY * toRadius
      let approachX = startX
      let approachY = startY
      ctx.beginPath()
      if (cityLayout.cityBlocks && cityLayout.clusters.length > 2) {
        // Static dependency links use separate concentric cable trays rather
        // than cutting through the Queen and the live agent orbit.
        const fx = fromPose.x - centerX
        const fy = fromPose.y - centerY
        const tx = toPose.x - centerX
        const ty = toPose.y - centerY
        const fr = Math.max(1, Math.hypot(fx, fy))
        const tr = Math.max(1, Math.hypot(tx, ty))
        const a = Math.atan2(fy / extentY, fx / extentX)
        const b = Math.atan2(ty / extentY, tx / extentX)
        const tau = Math.PI * 2
        let delta = (b - a) % tau
        if (delta > Math.PI) delta -= tau
        if (delta < -Math.PI) delta += tau
        const inner = Math.min(Math.hypot(fx / extentX, fy / extentY), Math.hypot(tx / extentX, ty / extentY))
        const lane = Math.max(0.35, inner * (0.66 + (laneIndex % 3) * 0.045))
        laneIndex += 1
        startX = fromPose.x - fx / fr * fromRadius
        startY = fromPose.y - fy / fr * fromRadius
        endX = toPose.x - tx / tr * toRadius
        endY = toPose.y - ty / tr * toRadius
        const ax = centerX + Math.cos(a) * extentX * lane
        const ay = centerY + Math.sin(a) * extentY * lane
        approachX = centerX + Math.cos(a + delta) * extentX * lane
        approachY = centerY + Math.sin(a + delta) * extentY * lane
        ctx.moveTo(startX, startY)
        ctx.lineTo(ax, ay)
        const steps = Math.max(3, Math.ceil(Math.abs(delta) / 0.075))
        for (let i = 1; i <= steps; i += 1) {
          const angle = a + delta * i / steps
          ctx.lineTo(centerX + Math.cos(angle) * extentX * lane, centerY + Math.sin(angle) * extentY * lane)
        }
        ctx.lineTo(endX, endY)
      } else {
        ctx.moveTo(startX, startY)
        ctx.lineTo(endX, endY)
      }
      const related = highlighted === fromId || highlighted === toId
      ctx.globalAlpha = baseAlpha * (related ? 1 : 0.88)
      const gradient = ctx.createLinearGradient(startX, startY, endX, endY)
      gradient.addColorStop(0, districtTint(from.accentHue, 0.35))
      gradient.addColorStop(0.5, districtTint(from.accentHue, 0.13))
      gradient.addColorStop(1, districtTint(to.accentHue, 0.40))
      ctx.strokeStyle = gradient
      ctx.lineWidth = related ? 5 : 3.2
      ctx.stroke()
      ctx.strokeStyle = related ? palette.accent : gradient
      ctx.lineWidth = related ? 2.5 : 1.1 + Math.min(count, 4) * 0.18
      ctx.setLineDash(related ? [] : [2, 6])
      ctx.stroke()
      ctx.setLineDash([])

      const angle = Math.atan2(endY - approachY, endX - approachX)
      const arrowLength = 8
      const arrowHalfWidth = 4
      const baseX = endX - Math.cos(angle) * arrowLength
      const baseY = endY - Math.sin(angle) * arrowLength
      ctx.beginPath()
      ctx.moveTo(endX, endY)
      ctx.lineTo(
        baseX + Math.cos(angle + Math.PI / 2) * arrowHalfWidth,
        baseY + Math.sin(angle + Math.PI / 2) * arrowHalfWidth
      )
      ctx.lineTo(
        baseX + Math.cos(angle - Math.PI / 2) * arrowHalfWidth,
        baseY + Math.sin(angle - Math.PI / 2) * arrowHalfWidth
      )
      ctx.closePath()
      ctx.fillStyle = `hsla(${from.accentHue}, 50%, 76%, 0.48)`
      ctx.fill()
    }
  }
  ctx.restore()
}

function drawLine(
  ctx: CanvasRenderingContext2D,
  x1: number,
  y1: number,
  x2: number,
  y2: number,
  color: string | CanvasGradient,
  width: number,
  dash: readonly number[] = []
): void {
  ctx.beginPath()
  ctx.moveTo(x1, y1)
  ctx.lineTo(x2, y2)
  ctx.strokeStyle = color
  ctx.lineWidth = width
  ctx.setLineDash(dash as number[])
  ctx.stroke()
  ctx.setLineDash([])
}

function roundedRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  width: number,
  height: number,
  radius: number
): void {
  const corner = Math.min(radius, width / 2, height / 2)
  ctx.beginPath()
  ctx.moveTo(x + corner, y)
  ctx.arcTo(x + width, y, x + width, y + height, corner)
  ctx.arcTo(x + width, y + height, x, y + height, corner)
  ctx.arcTo(x, y + height, x, y, corner)
  ctx.arcTo(x, y, x + width, y, corner)
  ctx.closePath()
}

function drawAgentLabel(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  value: string,
  zoom: number,
  color: string,
  kind: 'name' | 'role',
  palette: PulsePalette
): void {
  const scale = Math.max(0.05, zoom)
  const hasRoleDot = kind === 'role'
  const fontSize = hasRoleDot ? 10 : 11
  const height = (hasRoleDot ? 17 : 19) / scale
  const paddingX = 8 / scale
  const dotSpace = hasRoleDot ? 8 / scale : 0
  const maxWidth = 176 / scale
  const maxTextWidth = maxWidth - paddingX * 2 - dotSpace

  ctx.save()
  ctx.font = screenFont(fontSize, scale, kind === 'name' ? 600 : 400)
  let text = value.trim()
  while (ctx.measureText(text).width > maxTextWidth && text.length > 1) {
    text = `${text.slice(0, -2).trimEnd()}…`
  }

  const textWidth = Math.min(ctx.measureText(text).width, maxTextWidth)
  const width = Math.min(maxWidth, textWidth + paddingX * 2 + dotSpace)
  roundedRectPath(ctx, x - width / 2, y - height / 2, width, height, height / 2)
  ctx.fillStyle = palette.label
  ctx.fill()
  ctx.lineWidth = 1 / scale
  ctx.strokeStyle = `${color}${hasRoleDot ? '99' : '66'}`
  ctx.stroke()

  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  ctx.fillStyle = kind === 'name' ? palette.text : palette.muted
  ctx.fillText(text, x + dotSpace / 2, y + 0.5 / scale, maxTextWidth)

  if (hasRoleDot) {
    ctx.beginPath()
    ctx.arc(x - width / 2 + paddingX + 2.5 / scale, y, 2.2 / scale, 0, Math.PI * 2)
    ctx.fillStyle = color
    ctx.fill()
  }
  ctx.restore()
}

function diamond(ctx: CanvasRenderingContext2D, x: number, y: number, radius: number): void {
  ctx.beginPath()
  for (let i = 0; i < 4; i++) {
    const angle = i * Math.PI / 2 - Math.PI / 2
    const px = x + radius * Math.cos(angle)
    const py = y + radius * Math.sin(angle)
    if (i === 0) ctx.moveTo(px, py)
    else ctx.lineTo(px, py)
  }
  ctx.closePath()
}

/** Screen-space silhouettes use the existing node bounds, not a second map geometry. */
function polygonPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  radius: number,
  sides: number
): void {
  ctx.beginPath()
  for (let i = 0; i < sides; i += 1) {
    const angle = -Math.PI / 2 + i * Math.PI * 2 / sides
    const px = x + radius * Math.cos(angle)
    const py = y + radius * Math.sin(angle)
    if (i === 0) ctx.moveTo(px, py)
    else ctx.lineTo(px, py)
  }
  ctx.closePath()
}

function districtTint(hue: number, opacity: number): string {
  return `hsla(${hue}, 92%, 67%, ${opacity})`
}

function districtInk(hue: number, palette: PulsePalette): string {
  const dark = Number.parseInt(palette.background.slice(1, 3), 16) < 100
  return `hsl(${hue}, ${dark ? 92 : 72}%, ${dark ? 70 : 30}%)`
}

/** A geometric holographic platform, viewed from above with a shallow bevel.
 * The decorative facets do not represent extra modules or activity. */
function drawDistrictPlatform(
  ctx: CanvasRenderingContext2D,
  radius: number,
  hue: number,
  anchored: boolean,
  palette: PulsePalette
): void {
  const tint = (alpha: number): string => districtTint(hue, alpha)
  const depth = Math.max(8, Math.min(20, radius * 0.13))
  const halo = ctx.createRadialGradient(0, 0, radius * 0.25, 0, 0, radius * 1.16)
  halo.addColorStop(0, tint(anchored ? 0.34 : 0.19))
  halo.addColorStop(0.8, tint(anchored ? 0.21 : 0.12))
  halo.addColorStop(1, tint(0))
  ctx.fillStyle = halo
  ctx.fillRect(-radius * 1.2, -radius * 1.2, radius * 2.4, radius * 2.4)
  // Layered translucent hexagonal chassis.
  polygonPath(ctx, 0, depth, radius, 6)
  ctx.fillStyle = palette.edge
  ctx.fill()
  ctx.strokeStyle = tint(0.48)
  ctx.lineWidth = 2
  ctx.stroke()
  polygonPath(ctx, 0, depth * 0.5, radius, 6)
  ctx.fillStyle = tint(0.14)
  ctx.fill()
  ctx.strokeStyle = tint(0.50)
  ctx.stroke()
  const surface = ctx.createLinearGradient(-radius, -radius, radius, radius)
  surface.addColorStop(0, tint(0.28))
  surface.addColorStop(0.6, palette.roof)
  surface.addColorStop(1, tint(0.13))
  polygonPath(ctx, 0, 0, radius, 6)
  ctx.fillStyle = palette.background
  ctx.fill()
  ctx.fillStyle = surface
  ctx.fill()
  ctx.save()
  ctx.shadowColor = tint(0.9)
  ctx.shadowBlur = anchored ? 16 : 9
  ctx.strokeStyle = tint(anchored ? 1 : 0.94)
  ctx.lineWidth = 2.2
  ctx.stroke()
  ctx.restore()
  polygonPath(ctx, 0, 0, radius * 0.94, 6)
  ctx.lineWidth = 0.8
  ctx.strokeStyle = tint(0.64)
  ctx.stroke()
  polygonPath(ctx, 0, 0, radius * 0.86, 6)
  ctx.strokeStyle = tint(0.56)
  ctx.stroke()
  // Surface engraving: six short edge traces, a purely decorative frame.
  ctx.save()
  ctx.lineWidth = 0.85
  for (let i = 0; i < 6; i += 1) {
    ctx.save()
    ctx.rotate(i * Math.PI / 3)
    const y = -radius * 0.79
    ctx.beginPath()
    ctx.moveTo(-radius * 0.22, y)
    ctx.lineTo(-radius * 0.10, y)
    ctx.lineTo(-radius * 0.06, y + radius * 0.055)
    ctx.lineTo(radius * 0.12, y + radius * 0.055)
    ctx.lineTo(radius * 0.16, y)
    ctx.lineTo(radius * 0.23, y)
    ctx.strokeStyle = tint(0.59)
    ctx.stroke()
    ctx.restore()
  }
  ctx.restore()
  // Six corner emitters decorate the platform; they are static, not pulses.
  for (let i = 0; i < 6; i += 1) {
    const a = i * Math.PI / 3 - Math.PI / 2
    const x = Math.cos(a) * radius * 0.96
    const y = Math.sin(a) * radius * 0.96
    ctx.beginPath()
    ctx.arc(x, y, Math.max(1.3, Math.min(3.2, radius / 37)), 0, Math.PI * 2)
    ctx.fillStyle = tint(0.92)
    ctx.fill()
  }
}

/** Small module glyphs describe the existing module kind, not its activity. */
function drawModuleGlyph(ctx: CanvasRenderingContext2D, x: number, y: number, kind: string, color: string): void {
  ctx.save()
  ctx.translate(x, y)
  ctx.strokeStyle = color
  ctx.lineWidth = 1.35
  ctx.lineCap = 'round'
  ctx.lineJoin = 'round'
  ctx.beginPath()
  if (kind === 'docs') {
    ctx.rect(-5, -7, 10, 14)
    ctx.moveTo(-2, -3); ctx.lineTo(3, -3)
    ctx.moveTo(-2, 0); ctx.lineTo(3, 0)
    ctx.moveTo(-2, 3); ctx.lineTo(1, 3)
  } else if (kind === 'storage') {
    ctx.ellipse(0, -4, 6, 3, 0, 0, Math.PI * 2)
    ctx.moveTo(-6, -4); ctx.lineTo(-6, 4)
    ctx.moveTo(6, -4); ctx.lineTo(6, 4)
    ctx.ellipse(0, 4, 6, 3, 0, 0, Math.PI)
  } else if (kind === 'ui') {
    ctx.rect(-7, -5, 14, 10)
    ctx.moveTo(-2, 7); ctx.lineTo(2, 7)
    ctx.moveTo(0, 5); ctx.lineTo(0, 7)
  } else if (kind === 'gateway') {
    ctx.moveTo(-7, -3); ctx.lineTo(6, -3); ctx.lineTo(3, -6)
    ctx.moveTo(7, 3); ctx.lineTo(-6, 3); ctx.lineTo(-3, 6)
  } else {
    ctx.moveTo(-2, -5); ctx.lineTo(-7, 0); ctx.lineTo(-2, 5)
    ctx.moveTo(2, -5); ctx.lineTo(7, 0); ctx.lineTo(2, 5)
  }
  ctx.stroke()
  ctx.restore()
}

/** Queen headquarters, viewed directly from above. */
function drawQueen(ctx: CanvasRenderingContext2D, radius: number, working: boolean, now: number, load: number, palette: PulsePalette): void {
  const root = document.documentElement
  const motion = root.dataset['reduceMotion'] !== 'true' && root.dataset['lotus'] !== 'still'
  const color = palette.working
  const glow = ctx.createRadialGradient(0, 0, 0, 0, 0, radius * 2.5)
  const strength = working && motion ? 0.43 + 0.05 * Math.sin(now / 940) : 0.30
  glow.addColorStop(0, color)
  glow.addColorStop(1, 'transparent')
  ctx.save()
  ctx.globalAlpha *= strength + Math.min(load, 8) * 0.014
  ctx.fillStyle = glow
  ctx.fillRect(-radius * 2.5, -radius * 2.5, radius * 5, radius * 5)
  ctx.restore()
  // Instrument-like concentric rings; no synthetic signals or health readings.
  // Gold distinguishes the queen even when no work is active.
  for (const [factor, weight, opacity] of [[1.94, 0.8, '36'], [1.73, 1, '56'], [1.47, 1.4, '83']] as const) {
    ctx.beginPath()
    ctx.arc(0, 0, radius * factor, 0, Math.PI * 2)
    ctx.strokeStyle = color + opacity
    ctx.lineWidth = weight
    ctx.stroke()
  }
  ctx.beginPath()
  for (let tick = 0; tick < 36; tick += 1) {
    const a = tick * Math.PI / 18
    const inside = radius * (tick % 3 === 0 ? 1.78 : 1.86)
    ctx.moveTo(Math.cos(a) * inside, Math.sin(a) * inside)
    ctx.lineTo(Math.cos(a) * radius * 1.94, Math.sin(a) * radius * 1.94)
  }
  ctx.strokeStyle = color + '80'
  ctx.lineWidth = 0.85
  ctx.stroke()
  // Layered gold citadel, with a bright engraved core and three-dimensional rim.
  polygonPath(ctx, 0, radius * 0.16, radius * 1.33, 6)
  ctx.fillStyle = palette.edge
  ctx.fill()
  ctx.strokeStyle = color + 'ad'
  ctx.lineWidth = 2.4
  ctx.stroke()
  polygonPath(ctx, 0, radius * 0.08, radius * 1.33, 6)
  ctx.fillStyle = color + '28'
  ctx.fill()
  ctx.strokeStyle = color + 'cb'
  ctx.stroke()
  // A distinct hexagonal citadel with a stylized EvoHime lotus at its center.
  const surface = ctx.createLinearGradient(-radius, -radius, radius, radius)
  surface.addColorStop(0, palette.queenMid)
  surface.addColorStop(1, palette.queenOuter)
  polygonPath(ctx, 0, 0, radius * 1.24, 6)
  ctx.fillStyle = surface
  ctx.fill()
  ctx.save()
  ctx.shadowColor = color
  ctx.shadowBlur = 18
  ctx.strokeStyle = color
  ctx.lineWidth = 2.4
  ctx.stroke()
  ctx.restore()
  polygonPath(ctx, 0, 0, radius * 1.31, 6)
  ctx.strokeStyle = color + '58'
  ctx.lineWidth = 1
  ctx.stroke()
  polygonPath(ctx, 0, 0, radius * 0.97, 6)
  ctx.strokeStyle = color + '52'
  ctx.lineWidth = 1.3
  ctx.stroke()
  ctx.beginPath()
  ctx.arc(0, 0, radius * 0.66, 0, Math.PI * 2)
  const core = ctx.createRadialGradient(0, 0, 0, 0, 0, radius * 0.68)
  core.addColorStop(0, color)
  core.addColorStop(0.35, color + 'dd')
  core.addColorStop(1, palette.queenCore)
  ctx.fillStyle = core
  ctx.fill()
  ctx.strokeStyle = color
  ctx.stroke()
  // Interlocked geometric triangles surrounding the lotus.
  ctx.save()
  ctx.strokeStyle = color + 'f0'
  ctx.lineWidth = 1.0
  for (let i = 0; i < 3; i += 1) {
    ctx.save()
    ctx.rotate(i * Math.PI / 6)
    polygonPath(ctx, 0, 0, radius * 0.89, 3)
    ctx.stroke()
    ctx.restore()
  }
  ctx.restore()
  ctx.save()
  ctx.translate(0, radius * 0.27)
  const petal = radius * 0.63
  for (const angle of [-0.88, 0.88, 0]) {
    ctx.save()
    ctx.rotate(angle)
    ctx.beginPath()
    ctx.moveTo(0, 0)
    ctx.quadraticCurveTo(-petal * 0.47, -petal * 0.42, 0, -petal)
    ctx.quadraticCurveTo(petal * 0.47, -petal * 0.42, 0, 0)
    ctx.closePath()
    ctx.fillStyle = angle === 0 ? palette.text : color
    ctx.fill()
    ctx.restore()
  }
  ctx.restore()
}

function drawPulseDot(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  color: string,
  radius: number
): void {
  const glow = ctx.createRadialGradient(x, y, 0, x, y, radius * 4)
  glow.addColorStop(0, color)
  glow.addColorStop(0.35, `${color}66`)
  glow.addColorStop(1, 'transparent')
  ctx.fillStyle = glow
  ctx.beginPath()
  ctx.arc(x, y, radius * 4, 0, Math.PI * 2)
  ctx.fill()

  ctx.fillStyle = '#ffffff'
  ctx.beginPath()
  ctx.arc(x, y, radius * 0.55, 0, Math.PI * 2)
  ctx.fill()
}

/** Compact agent names keep the map legible; focus always reveals the full name. */
export function overviewAgentLabel(name: string, compact: boolean, focused: boolean): string {
  if (!compact || focused) return name
  const numbered = name.match(/^(.*?)\s*[\u00b7#]\s*(\d+)$/u)
  const base = (numbered?.[1] ?? name).trim()
  const initials = base.split(/\s+/u).filter(Boolean).slice(0, 2)
    .map(word => Array.from(word)[0]?.toUpperCase() ?? '').join('')
  if (!initials) return name
  return numbered ? `${initials} \u00b7 ${numbered[2]}` : initials
}

function screenFont(sizePx: number, worldScale: number, weight: 400 | 600 = 400): string {
  const scale = Math.max(0.05, worldScale)
  return `${weight} ${sizePx / scale}px "Segoe UI", sans-serif`
}

function drawOverviewLabels(
  ctx: CanvasRenderingContext2D,
  cities: readonly PulseCityLayout[],
  poses: ReadonlyMap<string, AnimatedPose>,
  camera: PulseCamera,
  canvas: { readonly width: number; readonly height: number },
  selected: SelectedTarget | null,
  hovered: SelectedTarget | null,
  palette: PulsePalette
): void {
  const { width, height } = canvas
  const viewport = { x: 8, y: 12, width: width - 16, height: height - 24 }
  const maxTextWidth = Math.min(264, viewport.width - 16)
  if (maxTextWidth < 32 || viewport.height < 26) return

  const point = (x: number, y: number): { x: number; y: number } => ({
    x: width / 2 + (x - camera.x) * camera.zoom,
    y: height / 2 + (y - camera.y) * camera.zoom
  })
  const occupied: LabelBox[] = []
  const reserveNode = (x: number, y: number, radius: number): void => {
    occupied.push({ x: x - radius, y: y - radius, width: radius * 2, height: radius * 2 })
  }
  const reserveText = (text: string, x: number, baseline: number, size: number, weight: 400 | 600): void => {
    ctx.font = screenFont(size, 1, weight)
    const textWidth = ctx.measureText(text).width
    occupied.push({ x: x - textWidth / 2, y: baseline - size, width: textWidth, height: size + 3 })
  }

  const agents = cities.flatMap((city) => city.agents.map((agent) => {
    const isSelected = selected?.kind === 'agent' && selected.id === agent.id
    const isHovered = hovered?.kind === 'agent' && hovered.id === agent.id
    // Stable label clearance is independent of pulse animation and busy state.
    const radius = Math.max(12, 21 * camera.zoom)
    return { agent, ...point(agent.x, agent.y), radius,
      outward: { x: agent.x - city.centerX, y: agent.y - city.centerY },
      priority: isSelected ? 2 : isHovered ? 1 : 0 }
  })).filter(({ x, y }) => x >= 0 && x <= width && y >= 0 && y <= height)
  for (const agent of agents) reserveNode(agent.x, agent.y, agent.radius)
  const moduleAnchors: Array<{
    readonly x: number; readonly y: number; readonly radius: number; readonly id: string;
    readonly label: string; readonly fileCount: number; readonly moduleCount: number;
    readonly accentHue: number; readonly active: boolean;
    readonly accessAgentIds: readonly string[]; readonly priority: number;
    readonly outward: { x: number; y: number }
  }> = []

  for (const city of cities) {
    const center = point(city.centerX, city.centerY)
    const radius = city.queenRadius * camera.zoom
    const compactQueen = camera.zoom < 0.5 && (width < 1000 || height < 450)
    const queenLabel = cities.length > 1
      ? compactQueen ? city.city.projectName : `Королева · ${city.city.projectName}`
      : compactQueen ? translate('Ева') : 'ЕВА · УПРАВЛЕНИЕ'
    reserveNode(center.x, center.y, radius)
    reserveText(city.city.hasQueenCitadel ? queenLabel : city.city.projectName, center.x, center.y - radius * 1.24 - 10, 13, 600)
    for (const cluster of city.clusters) {
      const pose = poses.get(cluster.id)
      if (!pose) continue
      const center = point(pose.x, pose.y)
      const radius = cluster.radius * 1.03 * pose.scale * camera.zoom
      if (center.x + radius < 0 || center.x - radius > width || center.y + radius < 0 || center.y - radius - 34 > height) continue
      reserveNode(center.x, center.y, radius)
      moduleAnchors.push({ ...center, radius, id: cluster.id, label: cluster.label, fileCount: cluster.fileCount, moduleCount: cluster.modules.length,
        accentHue: cluster.accentHue, active: cluster.accessAgentIds.length > 0, accessAgentIds: cluster.accessAgentIds,
        outward: { x: pose.x - city.centerX, y: pose.y - city.centerY },
        priority: selected?.kind === 'cluster' && selected.id === cluster.id ? 2 : hovered?.kind === 'cluster' && hovered.id === cluster.id ? 1 : 0 })
    }
  }

  const lineHeight = 15
  ctx.font = screenFont(12, 1, 600)
  ctx.textAlign = 'center'
  ctx.textBaseline = 'middle'
  const widths = maxTextWidth > 160 ? [maxTextWidth, 160] : [maxTextWidth]
  const measure = (text: string): number => ctx.measureText(text).width
  const compact = agents.length >= 9 && camera.zoom < 0.5 && (width < 1000 || height < 450)
  const labels = agents.sort((a, b) => b.priority - a.priority).flatMap((anchor) => {
    const name = overviewAgentLabel(anchor.agent.name, compact, anchor.priority > 0)
    for (const width of widths) {
      const lines = wrapPulseLabel(name, width, measure)
      if (lines.length === 0) return []
      const size = { width: Math.max(...lines.map(measure)) + 16, height: lines.length * lineHeight + 6 }
      const box = placePulseLabel(anchor, size, viewport, occupied, anchor.outward)
      if (box) {
        occupied.push(box)
        return [{ anchor, box, lines, color: agentColor(anchor.agent.role) }]
      }
    }
    return []
  })

  // Reuse the same collision-aware screen-space label placement for districts.
  // Reserve actual nodes and agent labels first; do not draw clipped labels when space is genuinely exhausted.
  const moduleLabels = moduleAnchors.sort((a, b) => b.priority - a.priority).flatMap((anchor) => {
    const measureName = (text: string): number => {
      ctx.font = screenFont(12, 1, 600)
      return ctx.measureText(text).width
    }
    const measureDetail = (text: string): number => {
      ctx.font = screenFont(10, 1)
      return ctx.measureText(text).width
    }
    const placement = placePulseModuleLabel(anchor, anchor.label,
      camera.zoom > 0.32 ? `${anchor.moduleCount} ${translate('мод.')} · ${anchor.fileCount} ${translate('файлов')}` : '', viewport, occupied, measureName, measureDetail, anchor.outward)
    if (!placement) return []
    occupied.push(placement.box)
    return [{ anchor, ...placement }]
  })
  for (const { anchor, box, lines, detail } of moduleLabels) {
    ctx.globalAlpha = selected?.kind === 'agent' && !anchor.accessAgentIds.includes(selected.id) ? 0.36 : 1
    const x = Math.max(box.x, Math.min(box.x + box.width, anchor.x))
    const y = Math.max(box.y, Math.min(box.y + box.height, anchor.y))
    const distance = Math.hypot(x - anchor.x, y - anchor.y)
    if (distance > anchor.radius + 7) {
      const start = anchor.radius / distance
      drawLine(ctx, anchor.x + (x - anchor.x) * start, anchor.y + (y - anchor.y) * start, x, y, palette.line, 1)
    }
    roundedRectPath(ctx, box.x, box.y, box.width, box.height, 3)
    ctx.fillStyle = palette.label
    ctx.fill()
    ctx.beginPath()
    ctx.moveTo(box.x, box.y + 1)
    ctx.lineTo(box.x, box.y + box.height - 1)
    ctx.moveTo(box.x + box.width, box.y + 1)
    ctx.lineTo(box.x + box.width, box.y + box.height - 1)
    ctx.strokeStyle = districtTint(anchor.accentHue, anchor.active ? 0.95 : 0.72)
    ctx.lineWidth = 1.4
    ctx.stroke()
    ctx.font = screenFont(12, 1, 600)
    ctx.fillStyle = districtInk(anchor.accentHue, palette)
    lines.forEach((line, index) => ctx.fillText(line, box.x + box.width / 2, box.y + 3 + 14 * (index + 0.5)))
    if (detail) {
      ctx.font = screenFont(10, 1)
      ctx.fillStyle = palette.muted
      ctx.fillText(detail, box.x + box.width / 2, box.y + 3 + lines.length * 14 + 6)
    }
  }

  ctx.font = screenFont(12, 1, 600)
  for (const { anchor, box, color } of labels) {
    ctx.globalAlpha = selected?.kind === 'agent' && selected.id !== anchor.agent.id ? 0.36 : 1
    const x = Math.max(box.x, Math.min(box.x + box.width, anchor.x))
    const y = Math.max(box.y, Math.min(box.y + box.height, anchor.y))
    const distance = Math.hypot(x - anchor.x, y - anchor.y)
    if (distance > anchor.radius + 7) {
      const start = anchor.radius / distance
      drawLine(ctx, anchor.x + (x - anchor.x) * start, anchor.y + (y - anchor.y) * start, x, y, `${color}99`, 1)
    }
  }
  for (const { anchor, box, lines, color } of labels) {
    ctx.globalAlpha = selected?.kind === 'agent' && selected.id !== anchor.agent.id ? 0.36 : 1
    roundedRectPath(ctx, box.x, box.y, box.width, box.height, 8)
    ctx.fillStyle = palette.label
    ctx.fill()
    ctx.lineWidth = 1
    ctx.strokeStyle = `${color}${anchor.priority > 0 ? 'c0' : '48'}`
    ctx.stroke()
    ctx.fillStyle = palette.text
    lines.forEach((line, index) => {
      ctx.fillText(line, box.x + box.width / 2, box.y + 3 + lineHeight * (index + 0.5))
    })
  }
}

export function HivePulseScene({
  status,
  world: worldProp,
  projectMap,
  projectName,
  mapUnavailableReason,
  mapAvailability: mapAvailabilityProp,
  queenOverlay,
  approvalIds,
  outcomes,
  timeScale = 1,
  activeAgents,
  projectActiveAgentsCount,
  onDispatchArrived,
  oneShotDispatches = false,
  activeAgentsOnly = false,
  overview = false,
  selectedAgentId,
  onAgentSelectionChange
}: HiveCitySceneProps): React.JSX.Element {
  const normalizedStatus = status.trim() || 'idle'
  const requestedMapAvailability = mapAvailabilityProp ?? (worldProp ? 'available' : 'loading')
  const mapAvailability = requestedMapAvailability
  const hasAvailableWorld = mapAvailability === 'available' && (worldProp !== undefined || projectMap != null)
  const activeAgentCount = activeAgents?.filter(
    (agent) => agent.currentAction.trim().toLowerCase() !== 'completed'
  ).length ?? 0
  const visibleActiveAgentCount = projectActiveAgentsCount ?? activeAgentCount
  const { world, liveIds } = useMemo(() => {
    let next = worldProp ?? buildFallbackWorld(projectName, activeAgents ?? [])
    if (projectMap?.status === 'ready') {
      const cityIndex = next.cities.findIndex((city) => city.id === next.primaryCityId)
      if (cityIndex >= 0) {
        const cities = [...next.cities]
        cities[cityIndex] = applyCityIslandToHoneycombCity(projectMap, cities[cityIndex]!)
        next = { ...next, cities }
      }
    }
    return addActiveAgentHints(next, activeAgents)
  }, [worldProp, projectMap, projectName, activeAgents])

  const [viewportAspect, setViewportAspect] = useState(1)
  const layout = useMemo<PulseLayout>(() => buildPulseLayout(world, activeAgentsOnly, overview, true, viewportAspect), [world, activeAgentsOnly, overview, viewportAspect])
  const autoFitLayout = overview
    ? [...layout.primary.clusters.map((c) => `${Math.round(c.x)},${Math.round(c.y)},${c.radius}`),
      ...layout.primary.agents.map((a) => `${Math.round(a.x)},${Math.round(a.y)}`)].join(';')
    : layout
  const visuals = useMemo(() => ({
    liveIds, approvalIds, outcomes,
    actions: new Map(activeAgents?.map((agent) => [agent.id, agent.currentAction] as const)),
    dispatches: new Map(world.activeDispatches.map((item) => [item.id, item] as const)),
    byAgent: new Map(world.activeDispatches.map((item) => [item.agentId, item] as const)),
    targets: moduleTouches(layout.primary, world.activeDispatches)
  }), [activeAgents, liveIds, world, layout, approvalIds, outcomes])
  const visualRef = useRef(visuals)
  visualRef.current = visuals

  const paletteRef = useRef(DEFAULT_PULSE_PALETTE)
  useEffect(() => {
    const root = document.documentElement
    const probe = document.createElement('span')
    probe.style.cssText = 'position:fixed;visibility:hidden;pointer-events:none;color:var(--accent)'
    document.body.appendChild(probe)
    let colorContext: CanvasRenderingContext2D | null = null
    const sync = (): void => {
      const color = getComputedStyle(probe).color
      let accent: string | undefined
      if (color && !color.includes('var(')) {
        colorContext ??= document.createElement('canvas').getContext('2d')
        if (colorContext) accent = resolvePulseAccent(color, colorContext)
      }
      paletteRef.current = readPulsePalette(getComputedStyle(root), accent)
    }
    sync()
    const observer = new MutationObserver(sync)
    observer.observe(root, { attributes: true, attributeFilter: ['data-theme', 'data-accent', 'style', 'class'] })
    const systemTheme = window.matchMedia?.('(prefers-color-scheme: light)')
    systemTheme?.addEventListener?.('change', sync)
    return () => {
      observer.disconnect()
      systemTheme?.removeEventListener?.('change', sync)
      probe.remove()
    }
  }, [])

  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const containerRef = useRef<HTMLDivElement | null>(null)
  const cameraRef = useRef({ x: 0, y: 0, zoom: 0.5 })
  const cameraUserAdjustedRef = useRef(false)
  const cameraTarget = useRef<PulseCamera | null>(null)
  const fitted = useRef(false)
  const cameraCityIdRef = useRef(world.primaryCityId)
  const panDragRef = useRef({ active: false, lastX: 0, lastY: 0 })
  const clusterPosesRef = useRef<Map<string, AnimatedPose>>(new Map())
  const agentPosesRef = useRef<Map<string, AnimatedPose>>(new Map())
  const journeysRef = useRef<PulseJourneyState>(createPulseJourneyState())
  const travellingAgentsRef = useRef(new Map<string, { x: number; y: number }>())
  const accessRoutesRef = useRef<{
    world: HoneycombWorldState
    layout: PulseCityLayout
    bundle: ClusterAccessRoutes
    prevBundle: ClusterAccessRoutes | null
    transitionUntil: number
  } | null>(null)
  const worldRef = useRef(world)
  const effectiveRef = useRef<PulseLayout | null>(null)
  const layoutRef = useRef(layout)
  const timeScaleRef = useRef(timeScale)
  const onDispatchArrivedRef = useRef(onDispatchArrived)
  const oneShotRef = useRef(oneShotDispatches)
  const hoveredRef = useRef<SelectedTarget | null>(null)
  const selectedRef = useRef<SelectedTarget | null>(null)

  worldRef.current = world
  layoutRef.current = layout
  timeScaleRef.current = timeScale
  onDispatchArrivedRef.current = onDispatchArrived
  oneShotRef.current = oneShotDispatches

  const [expanded, setExpanded] = useState(false)
  const [overlay, setOverlay] = useState(false)
  useEffect(() => {
    const sync = (): void => setExpanded(document.fullscreenElement === containerRef.current)
    const escape = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') setOverlay(false)
    }
    document.addEventListener('fullscreenchange', sync)
    document.addEventListener('keydown', escape)
    return () => {
      document.removeEventListener('fullscreenchange', sync)
      document.removeEventListener('keydown', escape)
    }
  }, [])
  const toggleView = async (): Promise<void> => {
    if (overlay) return setOverlay(false)
    if (expanded) return document.exitFullscreen()
    const container = containerRef.current
    if (!container) return
    if (!container.requestFullscreen) return setOverlay(true)
    try {
      await container.requestFullscreen()
    } catch {
      // Electron может запретить HTML fullscreen. Разворачиваем в пределах окна.
      setOverlay(true)
    }
  }
  const [zoomUi, setZoomUi] = useState(0.5)
  const [mapSelection, setMapSelection] = useState<SelectedTarget | null>(null)
  const [mmbPanning, setMmbPanning] = useState(false)
  const selectedNodeId = selectedAgentId
    ? layout.primary.agents.find((agent) => liveIds.get(agent.id) === selectedAgentId)?.id
    : undefined
  const selected: SelectedTarget | null = selectedNodeId
    ? { kind: 'agent', id: selectedNodeId }
    : selectedAgentId !== undefined && mapSelection?.kind === 'agent' && liveIds.has(mapSelection.id)
      ? null
      : mapSelection
  selectedRef.current = selected

  const clampZoom = useCallback((value: number): number => {
    return Math.max(MIN_CAMERA_ZOOM, Math.min(MAX_CAMERA_ZOOM, value))
  }, [])

  const fitCamera = useCallback((force: boolean): void => {
    if (!force && cameraUserAdjustedRef.current) return
    if (force) cameraUserAdjustedRef.current = false
    const canvas = canvasRef.current
    if (!canvas) return
    const width = canvas.clientWidth
    const height = canvas.clientHeight
    if (width <= 0 || height <= 0) return
    const rendered = effectiveRef.current
    // The full orbit envelope is invariant to rotation. Use final layout geometry
    // (not in-progress animated poses) so a larger project never inherits a smaller fit.
    const current = overview ? layoutRef.current :
      rendered?.primary.city.id === worldRef.current.primaryCityId &&
      rendered.primary.city.modules === layoutRef.current.primary.city.modules ? rendered : layoutRef.current
    const next = fitPulseLayoutCamera(current, width, height, overview ? 38 : 64, undefined, overview, overview)
    if (!force && fitted.current && overview && next.zoom >= cameraRef.current.zoom &&
        document.documentElement.dataset['reduceMotion'] !== 'true') {
      cameraTarget.current = next
    } else {
      cameraTarget.current = null
      cameraRef.current = next
    }
    fitted.current = true
    setZoomUi(next.zoom)
  }, [overview])

  useEffect(() => {
    if (cameraCityIdRef.current === world.primaryCityId) return
    cameraCityIdRef.current = world.primaryCityId
    cameraUserAdjustedRef.current = false
    setMapSelection(null)
    fitCamera(!overview)
  }, [fitCamera, overview, world.primaryCityId])

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const fitWhenPristine = (): void => {
      if (!cameraUserAdjustedRef.current && canvas.clientWidth > 0 && canvas.clientHeight > 0) {
        const measured = Math.round(Math.max(0.45, Math.min(2.4, canvas.clientWidth / canvas.clientHeight)) * 10) / 10
        setViewportAspect((current) => current === measured ? current : measured)
      }
      fitCamera(false)
    }
    fitWhenPristine()
    const resizeObserver = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(fitWhenPristine)
    resizeObserver?.observe(canvas)
    window.addEventListener('resize', fitWhenPristine)
    return () => {
      resizeObserver?.disconnect()
      window.removeEventListener('resize', fitWhenPristine)
    }
  }, [fitCamera, autoFitLayout, hasAvailableWorld, layout.primary.clusters.length])

  const applyZoom = useCallback(
    (nextZoom: number, anchorScreenX?: number, anchorScreenY?: number): void => {
      const clamped = clampZoom(nextZoom)
      const cam = cameraRef.current
      const canvas = canvasRef.current
      if (canvas && anchorScreenX !== undefined && anchorScreenY !== undefined) {
        const rect = canvas.getBoundingClientRect()
        const cx = anchorScreenX - rect.left - rect.width / 2
        const cy = anchorScreenY - rect.top - rect.height / 2
        const worldX = cam.x + cx / cam.zoom
        const worldY = cam.y + cy / cam.zoom
        cam.zoom = clamped
        cam.x = worldX - cx / clamped
        cam.y = worldY - cy / clamped
      } else {
        cam.zoom = clamped
      }
      cameraUserAdjustedRef.current = true
      setZoomUi(Number(clamped.toFixed(2)))
    },
    [clampZoom]
  )

  // Наведение и выбор узлов.
  const hitTest = useCallback(
    (worldX: number, worldY: number): SelectedTarget | null => {
      const currentLayout = effectiveRef.current ?? layoutRef.current
      const check = (x: number, y: number, radius: number): boolean =>
        Math.hypot(worldX - x, worldY - y) <= radius
      for (const [id, point] of travellingAgentsRef.current) {
        if (check(point.x, point.y, 24)) return { kind: 'agent', id }
      }
      for (const cityLayout of [currentLayout.primary, ...currentLayout.secondary]) {
        for (const cluster of cityLayout.clusters) {
          const scale = clusterPosesRef.current.get(cluster.id)?.scale ?? 1
          if (Math.max(Math.abs(worldX - cluster.x), Math.abs(worldY - cluster.y)) <= cluster.radius * scale / Math.SQRT2) {
            let nearest: string | null = null
            let distance = 22
            for (const [index, module] of cluster.modules.entries()) {
              const offset = clusterModuleOffset(cluster, index)
              const delta = Math.hypot((worldX - cluster.x) / scale - offset.x, (worldY - cluster.y) / scale - offset.y)
              if (delta < distance) {
                nearest = module.id
                distance = delta
              }
            }
            if (nearest) return { kind: 'module', id: nearest }
            return { kind: 'cluster', id: cluster.id }
          }
        }
        for (const agent of cityLayout.agents) {
          if (check(agent.x, agent.y, 24)) return { kind: 'agent', id: agent.id }
        }
        if (check(cityLayout.centerX, cityLayout.centerY, cityLayout.queenRadius + 10)) {
          return { kind: 'queen', cityId: cityLayout.city.id }
        }
      }
      return null
    },
    []
  )

  const toWorldCoords = useCallback((screenX: number, screenY: number): { x: number; y: number } => {
    const canvas = canvasRef.current
    if (!canvas) return { x: 0, y: 0 }
    const rect = canvas.getBoundingClientRect()
    const cam = cameraRef.current
    return {
      x: cam.x + (screenX - rect.left - rect.width / 2) / cam.zoom,
      y: cam.y + (screenY - rect.top - rect.height / 2) / cam.zoom
    }
  }, [])

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const ctx = canvas.getContext('2d')
    if (!ctx) return

    let rafId = 0
    let lastTs = performance.now()
    const heat = new Map<string, { at: number; color: string }>()
    const births = new Map<string, number>()
    const waves = new Map<string, { at: number; point: { x: number; y: number }; color: string; radius: number }>()
    let previousLayout: PulseLayout | undefined
    const lastAgents = new Map<string, { x: number; y: number; at: number }>()
    let observed = new Set<string>()
    let previousOutcomes: HiveCitySceneProps['outcomes']
    let previousCity = ''
    let time = 0
    let orbitPhase = 0
    let lastAlignmentBatch = ''
    let orientation: { from: number; delta: number; target: number; start: number } | null = null
    let rotatedCache: { base: PulseLayout; phase: number; value: PulseLayout } | null = null
    const emptyRoutes: ClusterAccessRoutes = { byDispatch: new Map(), byAgent: new Map() }

    const renderFrame = (now: number): void => {
      const dtSec = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000))
      lastTs = now
      const currentWorld = worldRef.current
      const baseLayout = layoutRef.current
      const currentScale = timeScaleRef.current
      const paused = currentWorld.paused
      const reduceMotion = document.documentElement.dataset['reduceMotion'] === 'true'
      const animateActivity = !paused && !reduceMotion
      if (!paused) time += dtSec * 1000
      const visual = visualRef.current
      const focus = selectedRef.current?.kind === 'agent' ? selectedRef.current.id : null
      const alphaFor = (id: string): number => focus && id !== focus ? 0.22 : 1
      if (previousCity !== currentWorld.primaryCityId) {
        previousCity = currentWorld.primaryCityId
        lastAgents.clear()
        travellingAgentsRef.current.clear()
        observed = new Set(visual.outcomes?.map((event) => event.id))
        births.clear()
        heat.clear()
        waves.clear()
        previousLayout = undefined
        orbitPhase = 0
        orientation = null
        lastAlignmentBatch = ''
        rotatedCache = null
      }
      // The visual ring can align before a new batch, never during an existing
      // file pulse. This does not change any actual task or event timestamp.
      const activeIds = new Set(currentWorld.activeDispatches.map((dispatch) => dispatch.id))
      const inFlightFile = [...journeysRef.current.journeys.values()].some((journey) =>
        journey.pulseKind === 'file_access' && !journey.done && activeIds.has(journey.dispatchId))
      const pendingFiles = currentWorld.activeDispatches.filter((dispatch) =>
        dispatch.pulseKind === 'file_access' && dispatch.cityId === currentWorld.primaryCityId &&
        !journeysRef.current.completed.has(dispatch.id))
      const batch = pendingFiles.map((dispatch) => dispatch.id).sort().join('|')
      let snapOrbit = false
      if (!paused && !orientation && !inFlightFile && batch && batch !== lastAlignmentBatch) {
        lastAlignmentBatch = batch
        const decision = chooseOrbitAlignment(baseLayout.primary, { ...currentWorld, activeDispatches: pendingFiles }, orbitPhase)
        if (decision) {
          const tau = Math.PI * 2
          let delta = (decision.phase - orbitPhase) % tau
          if (delta > Math.PI) delta -= tau
          if (delta < -Math.PI) delta += tau
          if (reduceMotion) { orbitPhase = decision.phase; snapOrbit = true }
          else orientation = { from: orbitPhase, delta, target: decision.phase, start: time }
          // The overview already includes the whole orbit; rotating modules must not move its camera.
          if (!overview && !cameraUserAdjustedRef.current && canvas.clientWidth > 0 && canvas.clientHeight > 0) {
            const finalLayout = { ...baseLayout, primary: rotatePulseCity(baseLayout.primary, decision.phase) }
            cameraTarget.current = fitPulseLayoutCamera(finalLayout, canvas.clientWidth, canvas.clientHeight, 64)
            setZoomUi(cameraTarget.current.zoom)
          }
        }
      } else if (!batch && !orientation) lastAlignmentBatch = ''
      if (orientation) {
        const t = reduceMotion ? 1 : Math.min(1, (time - orientation.start) / 720)
        const eased = t * t * (3 - 2 * t)
        orbitPhase = orientation.from + orientation.delta * eased
        if (t >= 1) { orbitPhase = orientation.target; orientation = null; snapOrbit = true }
      }
      const aligningOrbit = orientation !== null
      if (orbitPhase === 0) rotatedCache = null
      else if (!rotatedCache || rotatedCache.base !== baseLayout || rotatedCache.phase !== orbitPhase) {
        rotatedCache = { base: baseLayout, phase: orbitPhase, value: { ...baseLayout, primary: rotatePulseCity(baseLayout.primary, orbitPhase) } }
      }
      const currentLayout = rotatedCache?.value ?? baseLayout
      for (const [id, point] of lastAgents) {
        if (time - point.at > 5000) lastAgents.delete(id)
      }
      if (visual.outcomes && previousOutcomes !== visual.outcomes) {
        previousOutcomes = visual.outcomes
        for (const event of visual.outcomes) {
          if (observed.has(event.id) || !animateActivity) continue
          const point = lastAgents.get(event.taskId)
          if (point) waves.set(event.taskId, { at: time, point, radius: 22,
            color: event.eventType === 'task.failed' ? '#ff647c' : '#56efa2' })
        }
        observed = new Set(visual.outcomes.map((item) => item.id))
      }
      if (currentLayout !== previousLayout) {
        const ids = new Set(currentLayout.primary.city.modules.map((m) => m.id))
        for (const id of births.keys()) if (!ids.has(id)) births.delete(id)
        for (const id of ids) if (!births.has(id)) births.set(id, previousLayout && animateActivity ? time : -1000)
        previousLayout = currentLayout
      }

      // Плавная анимация: миграция кластеров и перестановка агентов.
      const poses = clusterPosesRef.current
      const agentPoses = agentPosesRef.current
      const allBase = [currentLayout.primary, ...currentLayout.secondary]
      for (const cityLayout of allBase) {
        for (const cluster of cityLayout.clusters) {
          const existing = poses.get(cluster.id)
          if (!existing) {
            poses.set(cluster.id, { x: cluster.x, y: cluster.y, scale: reduceMotion ? 1 : 0.05 })
          } else {
            const lerp = reduceMotion ? 1 : 1 - Math.exp(-dtSec * 3.2)
            if (cityLayout.city.id === currentWorld.primaryCityId && (aligningOrbit || snapOrbit)) {
              // Exact orbital motion, rather than a chord through the core.
              existing.x = cluster.x
              existing.y = cluster.y
            } else {
              existing.x += (cluster.x - existing.x) * lerp
              existing.y += (cluster.y - existing.y) * lerp
            }
            existing.scale += (1 - existing.scale) * lerp
          }
        }
        for (const agent of cityLayout.agents) {
          const existing = agentPoses.get(agent.id)
          if (!existing) {
            agentPoses.set(agent.id, { x: agent.x, y: agent.y, scale: 1 })
          } else {
            const lerp = reduceMotion ? 1 : 1 - Math.exp(-dtSec * 3.2)
            existing.x += (agent.x - existing.x) * lerp
            existing.y += (agent.y - existing.y) * lerp
          }
        }
      }
      for (const id of poses.keys()) {
        const stillExists = allBase.some((c) => c.clusters.some((cluster) => cluster.id === id))
        if (!stillExists) poses.delete(id)
      }
      for (const id of agentPoses.keys()) {
        const stillExists = allBase.some((c) => c.agents.some((agent) => agent.id === id))
        if (!stillExists) agentPoses.delete(id)
      }

      // Эффективная раскладка кадра: узлы в анимированных позициях.
      const withPoses = (cityLayout: PulseCityLayout): PulseCityLayout => ({
        ...cityLayout,
        agents: cityLayout.agents.map((agent) => {
          const pose = agentPoses.get(agent.id)
          return pose ? { ...agent, x: pose.x, y: pose.y } : agent
        }),
        clusters: cityLayout.clusters.map((cluster) => {
          const pose = poses.get(cluster.id)
          return pose ? { ...cluster, x: pose.x, y: pose.y } : cluster
        })
      })
      const effectivePrimary = withPoses(currentLayout.primary)
      const effectiveSecondary = currentLayout.secondary.map(withPoses)
      effectiveRef.current = { primary: effectivePrimary, secondary: effectiveSecondary }

      // Пульсы.
      // Маршруты «агент → модуль»: строятся один раз на смену мира по
      // статической раскладке всех городов-песочниц;
      // при перестройке линии плавно перетекают из старых в новые.
      const allStaticCities = [currentLayout.primary, ...currentLayout.secondary]
      const allEffectiveCities = [effectivePrimary, ...effectiveSecondary]
      let access = accessRoutesRef.current
      if (aligningOrbit) {
        // Static dependency geometry follows the turning platforms; new active
        // file lines wait until alignment finishes, avoiding a stale route.
        access = { world: currentWorld, layout: currentLayout.primary, bundle: emptyRoutes, prevBundle: null, transitionUntil: now }
        accessRoutesRef.current = null
      } else if (!access || access.world !== currentWorld || access.layout !== currentLayout.primary) {
        const byDispatch = new Map<string, readonly { x: number; y: number }[]>()
        const byAgent = new Map<string, readonly { x: number; y: number }[]>()
        for (const cityLayout of allStaticCities) {
          const bundle = buildClusterAccessRoutes(currentWorld, cityLayout)
          for (const [k, v] of bundle.byDispatch) byDispatch.set(k, v)
          for (const [k, v] of bundle.byAgent) byAgent.set(k, v)
        }
        access = {
          world: currentWorld,
          layout: currentLayout.primary,
          bundle: { byDispatch, byAgent },
          prevBundle: access?.bundle ?? null,
          transitionUntil: now + ACCESS_LINE_TRANSITION_MS
        }
        accessRoutesRef.current = access
      }
      const transitioning = access.prevBundle !== null && now < access.transitionUntil
      const transitionT = transitioning
        ? Math.min(1, Math.max(0, 1 - (access.transitionUntil - now) / ACCESS_LINE_TRANSITION_MS))
        : 1
      const activeRoutes: ClusterAccessRoutes = transitioning && access.prevBundle
        ? interpolateAccessRoutes(access.prevBundle, access.bundle, transitionT)
        : access.bundle
      const journeyState = journeysRef.current
      const sending = animateActivity && currentWorld.activeDispatches.find((item) =>
        item.pulseKind === 'task' && !journeyState.journeys.has(item.id) && !journeyState.completed.has(item.id))
      const arrivals = stepPulseJourneys(
        journeysRef.current,
        currentWorld,
        allEffectiveCities,
        dtSec,
        currentScale,
        {
          oneShot: oneShotRef.current,
          onArrived: (id) => onDispatchArrivedRef.current?.(id),
          routes: activeRoutes,
          deferFileAccessCityId: aligningOrbit ? currentWorld.primaryCityId : undefined
        }
      )
      if (!animateActivity) waves.clear()
      if (animateActivity) {
        if (sending && journeyState.journeys.has(sending.id)) {
          waves.set('queen', { at: time, point: { x: effectivePrimary.centerX, y: effectivePrimary.centerY },
            radius: effectivePrimary.queenRadius, color: '#ffd88a' })
        }
        for (const id of arrivals) {
          const item = visual.dispatches.get(id)
          if (!item) continue
          const agent = effectivePrimary.agents.find((entry) => entry.id === item.agentId)
          if (!agent) continue
          const toQueen = item.pulseKind !== 'task' && item.pulseKind !== 'file_access'
          waves.set(id, { at: time, color: pulseColor(item, agentColor(item.role)),
            point: toQueen ? { x: effectivePrimary.centerX, y: effectivePrimary.centerY } : agent,
            radius: toQueen ? effectivePrimary.queenRadius : 15 })
        }
      }
      for (const [id, moduleId] of visual.targets) {
        if (journeyState.journeys.has(id) || arrivals.includes(id)) {
          heat.set(moduleId, { at: time, color: pulseColor(visual.dispatches.get(id), '#ac9bff') })
        }
      }
      for (const [id, touch] of heat) if (!heatOpacity(time - touch.at)) heat.delete(id)

      const dpr = window.devicePixelRatio || 1
      const width = canvas.clientWidth || 800
      const height = canvas.clientHeight || 600
      if (canvas.width !== Math.round(width * dpr) || canvas.height !== Math.round(height * dpr)) {
        canvas.width = Math.round(width * dpr)
        canvas.height = Math.round(height * dpr)
      }

      ctx.save()
      ctx.scale(dpr, dpr)

      const palette = paletteRef.current
      // Фон карты следует теме приложения.
      ctx.clearRect(0, 0, width, height)
      const bgGrad = ctx.createRadialGradient(
        width / 2,
        height / 2,
        40,
        width / 2,
        height / 2,
        Math.max(width, height) * 0.75
      )
      bgGrad.addColorStop(0, palette.background)
      bgGrad.addColorStop(1, palette.edge)
      ctx.fillStyle = bgGrad
      ctx.fillRect(0, 0, width, height)
      const darkMap = Number.parseInt(palette.background.slice(1, 3), 16) < 100
      if (darkMap) {
        ctx.save()
        // Repeatable, low-contrast technical backdrop; never animated or data-driven.
        const density = Math.min(520, Math.round(width * height / 4200))
        for (let i = 0; i < density; i += 1) {
          const x = ((i * 179.32 + 47) % width)
          const y = ((i * i * 19.73 + i * 83.3 + 17) % height)
          ctx.globalAlpha = i % 13 === 0 ? 0.38 : 0.10
          ctx.fillStyle = i % 7 === 0 ? palette.accent : palette.muted
          ctx.fillRect(x, y, i % 13 === 0 ? 1.6 : 1, i % 13 === 0 ? 1.6 : 1)
        }
        ctx.restore()
      }

      const cam = cameraRef.current
      if (cameraUserAdjustedRef.current) cameraTarget.current = null
      const target = cameraTarget.current
      if (target) {
        const factor = reduceMotion ? 1 : 1 - Math.exp(-dtSec * 6)
        cam.x += (target.x - cam.x) * factor
        cam.y += (target.y - cam.y) * factor
        cam.zoom += (target.zoom - cam.zoom) * factor
        if (Math.abs(cam.zoom - target.zoom) < 0.0001 && Math.hypot(cam.x - target.x, cam.y - target.y) < 0.05) {
          cameraTarget.current = null
        }
      }
      if (overview && !cameraUserAdjustedRef.current) {
        // Genuine routes may extend past the ring when detouring. Widen immediately,
        // never recenter or zoom back in after every pulse, and honor manual zoom.
        const paths = [...activeRoutes.byDispatch.values(), ...Array.from(journeyState.journeys.values(), (j) => j.path)]
        const safeZoom = limitPulseCameraToPaths(cam, width, height, paths)
        if (safeZoom < cam.zoom - .002) {
          cam.zoom = Math.max(MIN_CAMERA_ZOOM, Math.floor(safeZoom * 1000) / 1000)
          if (cameraTarget.current && cameraTarget.current.zoom > cam.zoom) {
            cameraTarget.current = { ...cameraTarget.current, zoom: cam.zoom }
          }
          setZoomUi(cam.zoom)
        }
      }
      ctx.translate(width / 2, height / 2)
      ctx.scale(cam.zoom, cam.zoom)
      ctx.translate(-cam.x, -cam.y)

      const dim = paused ? 0.45 : 1
      ctx.globalAlpha = dim

      const allCities = [effectivePrimary, ...effectiveSecondary]

      // Quiet reference grid. Static orbit guides express layout, never activity.
      ctx.save()
      ctx.globalAlpha *= 0.28
      ctx.strokeStyle = palette.grid
      ctx.lineWidth = (overview ? 0.35 : 0.6) / cam.zoom
      const step = Math.max(24, Math.ceil((overview ? 25 : 16) / cam.zoom / 24) * 24)
      const minX = cam.x - width / (2 * cam.zoom)
      const maxX = cam.x + width / (2 * cam.zoom)
      const minY = cam.y - height / (2 * cam.zoom)
      const maxY = cam.y + height / (2 * cam.zoom)
      ctx.beginPath()
      for (let x = Math.floor(minX / step) * step; x <= maxX; x += step) {
        ctx.moveTo(x, minY)
        ctx.lineTo(x, maxY)
      }
      for (let y = Math.floor(minY / step) * step; y <= maxY; y += step) {
        ctx.moveTo(minX, y)
        ctx.lineTo(maxX, y)
      }
      ctx.stroke()
      ctx.restore()

      // A restrained orbital instrument grid behind the real topology.
      // Ellipse is derived from the stable homes, rather than animated pulses.
      for (const cityLayout of allCities) {
        if (!cityLayout.cityBlocks || !cityLayout.agents.length) continue
        ctx.save()
        const minHome = cityLayout.agents.reduce((minimum, a) =>
          Math.min(minimum, Math.hypot(a.x - cityLayout.centerX, a.y - cityLayout.centerY)), Infinity)
        const maxX = Math.max(minHome, ...cityLayout.agents.map((a) => Math.abs(a.x - cityLayout.centerX)))
        const maxY = Math.max(minHome, ...cityLayout.agents.map((a) => Math.abs(a.y - cityLayout.centerY)))
        ctx.translate(cityLayout.centerX, cityLayout.centerY)
        for (const [factor, opacity] of [[0.69, '13'], [0.89, '48'], [0.98, '88'], [1.04, 'ad'], [1.10, '36'], [1.18, '23']] as const) {
          ctx.beginPath()
          ctx.ellipse(0, 0, maxX * factor, maxY * factor, 0, 0, Math.PI * 2)
          ctx.strokeStyle = palette.accent + opacity
          ctx.lineWidth = factor === 1.04 ? 1.6 : 0.85
          ctx.stroke()
        }
        ctx.beginPath()
        for (let i = 0; i < 72; i += 1) {
          const a = i * Math.PI / 36
          const inner = i % 6 === 0 ? 1.10 : 1.145
          ctx.moveTo(Math.cos(a) * maxX * inner, Math.sin(a) * maxY * inner)
          ctx.lineTo(Math.cos(a) * maxX * 1.18, Math.sin(a) * maxY * 1.18)
        }
        ctx.strokeStyle = palette.accent + '72'
        ctx.lineWidth = 0.85
        ctx.stroke()
        if (cityLayout.clusters.length > 2) {
          const outer = cityLayout.clusters.reduce((largest, cluster) =>
            Math.max(largest, Math.hypot((cluster.x - cityLayout.centerX) / maxX,
              (cluster.y - cityLayout.centerY) / maxY)), 0)
          for (const [factor, opacity] of [[0.92, '22'], [1, '38'], [1.035, '18']] as const) {
            ctx.beginPath()
            ctx.ellipse(0, 0, maxX * outer * factor, maxY * outer * factor, 0, 0, Math.PI * 2)
            ctx.strokeStyle = palette.accent + opacity
            ctx.lineWidth = factor === 1 ? 1.1 : 0.7
            ctx.stroke()
          }
        }
        ctx.restore()
      }
      for (const cityLayout of allCities) drawSectorConnections(ctx, cityLayout, poses, hoveredRef.current, palette)
      const activeTraffic = currentWorld.activeDispatches.length
      // Линии «королева ↔ агент».
      for (const cityLayout of allCities) {
        for (const agent of cityLayout.agents) {
          const busy = agent.busy
          ctx.globalAlpha = dim * alphaFor(agent.id)
          const base = agentColor(agent.role)
          const selected = selectedRef.current?.kind === 'agent' && selectedRef.current.id === agent.id
          if ((!overview && busy) || selected) {
            drawLine(ctx, cityLayout.centerX, cityLayout.centerY, agent.x, agent.y,
              base + '17', 10)
            drawLine(ctx, cityLayout.centerX, cityLayout.centerY, agent.x, agent.y,
              base + '35', 5)
          }
          drawLine(
            ctx,
            cityLayout.centerX,
            cityLayout.centerY,
            agent.x,
            agent.y,
            selected ? palette.accent : overview ? `${base}${busy ? '42' : '22'}` : busy ? `${base}b0` : `${base}48`,
            selected ? 3 : overview ? 1.1 : busy ? 2.4 : 1.3
          )
        }

      }

      // Draw a quiet guide only for a real dispatch without its own journey.
      // No by-agent fallback: parallel requests can target different modules.
      if (!aligningOrbit) for (const { dispatch, path } of pendingFileGuides(
        currentWorld.activeDispatches, activeRoutes, journeyState.journeys, journeyState.completed
      )) {
        const agent = allCities.find(city => city.city.id === dispatch.cityId)?.agents.find(a => a.id === dispatch.agentId)
        if (!agent || pulsePathPresentation(overview, focus === agent.id, reduceMotion, activeTraffic) === 'trail') continue
        ctx.globalAlpha = dim * alphaFor(agent.id)
        ctx.beginPath()
        ctx.moveTo(path[0]!.x, path[0]!.y)
        for (let i = 1; i < path.length; i++) ctx.lineTo(path[i]!.x, path[i]!.y)
        ctx.strokeStyle = focus === agent.id ? palette.accent : `${agentColor(agent.role)}${overview ? '26' : '38'}`
        ctx.lineWidth = overview && focus !== agent.id ? 1 : 1.6
        ctx.save(); ctx.lineCap = 'round'; ctx.lineJoin = 'round'; ctx.stroke(); ctx.restore()
      }

      // Активные линии пульсов и сами пульсы (цвет — роль агента-отправителя).
      const journeys = journeysRef.current.journeys
      const travelling = travellingAgentsRef.current
      travelling.clear()
      const travellingColors = new Map<string, string>()
      const journeyColor = (journey: { dispatchId: string; role: string }): string =>
        pulseColor(visual.dispatches.get(journey.dispatchId), agentColor(journey.role))
      for (const journey of journeys.values()) {
        if (journey.pulseKind !== 'file_access' || travelling.has(journey.agentId)) continue
        const pose = journeyPulsePose(journey)
        if (pose) {
          travelling.set(journey.agentId, pose)
          travellingColors.set(journey.agentId, journeyColor(journey))
        }
      }
      for (const journey of journeys.values()) {
        ctx.globalAlpha = dim * alphaFor(journey.agentId)
        // Статичная линия соединения: весь путь направления «туда».
        const presentation = pulsePathPresentation(overview, focus === journey.agentId, reduceMotion, activeTraffic)
        if (journey.path.length >= 2 && presentation !== 'trail') {
          ctx.beginPath()
          ctx.moveTo(journey.path[0]!.x, journey.path[0]!.y)
          for (let i = 1; i < journey.path.length; i += 1) {
            ctx.lineTo(journey.path[i]!.x, journey.path[i]!.y)
          }
          ctx.save()
          const color = journeyColor(journey)
          const emphasize = presentation === 'full'
          ctx.lineCap = 'round'
          ctx.lineJoin = 'round'
          if (emphasize) {
            ctx.strokeStyle = color + '20'
            ctx.lineWidth = 9
            ctx.stroke()
            ctx.strokeStyle = color + '65'
            ctx.lineWidth = 3.6
            ctx.stroke()
          }
          // Quiet guide across the complete route. The moving packet and its local
          // trail convey activity; full-length neon strokes compete at intersections.
          ctx.strokeStyle = color + (emphasize ? 'e0' : '48')
          ctx.lineWidth = emphasize ? 1.5 : 1.25
          ctx.stroke()
          ctx.restore()
        }
        const line = journeyActiveLine(journey)
        if (line && presentation === 'full') {
          drawLine(ctx, line.x1, line.y1, line.x2, line.y2, `${journeyColor(journey)}ac`, 2.4)
        }
      }
      for (const journey of journeys.values()) {
        ctx.globalAlpha = dim * alphaFor(journey.agentId)
        const pose = journeyPulsePose(journey)
        if (!pose) continue
        const color = journeyColor(journey)
        const points = reduceMotion ? [] : journeyTrail(journey, pose, 48)
        for (let i = 1; i < points.length; i += 1) {
          const a = points[i - 1]!
          const b = points[i]!
          const trail = ctx.createLinearGradient(a.x, a.y, b.x, b.y)
          trail.addColorStop(0, color + Math.round(a.opacity * 255).toString(16).padStart(2, '0'))
          trail.addColorStop(1, color + Math.round(b.opacity * 255).toString(16).padStart(2, '0'))
          drawLine(ctx, a.x, a.y, b.x, b.y, trail, 4)
          if (animateActivity) {
            for (const tail of [0.68, 0.36, 0.12]) {
              if (tail >= a.opacity || tail < b.opacity) continue
              const t = (a.opacity - tail) / (a.opacity - b.opacity)
              drawPulseDot(ctx, a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t, color, 1 + tail * 2)
            }
          }
        }
        if (journey.pulseKind === 'file_access') continue
        const radius = Math.max(5, Math.min(14, 4 / cam.zoom))
        drawPulseDot(ctx, pose.x, pose.y, color, radius)
        const dx = pose.to.x - pose.from.x
        const dy = pose.to.y - pose.from.y
        if (dx || dy) drawPacket(ctx, pose, { x: dx, y: dy }, journey.pulseKind, radius)
      }
      ctx.globalAlpha = dim
      for (const [key, wave] of waves) {
        const t = (time - wave.at) / 950
        if (t >= 1) waves.delete(key)
        else {
          drawWave(ctx, wave.point, wave.radius, t, wave.color)
          if (t < 0.45) {
            ctx.save()
            ctx.globalAlpha *= (1 - t / 0.45) * 0.8
            drawPulseDot(ctx, wave.point.x, wave.point.y, wave.color, wave.radius * 0.9)
            ctx.restore()
          }
        }
      }

      for (const cityLayout of allCities) {
        // Узлы агентов.
        for (const agent of cityLayout.agents) {
          const taskId = visual.liveIds.get(agent.id) ?? agent.id
          // Agent identity stays at its home node; only dispatch markers travel.
          lastAgents.set(taskId, { x: agent.x, y: agent.y, at: time })
          const action = visual.approvalIds?.has(taskId) ? 'waiting for approval' : visual.actions.get(taskId) ?? ''
          const dispatch = visual.byAgent.get(agent.id)
          const visibleDispatch = dispatch && !journeyState.completed.has(dispatch.id) ? dispatch : undefined
          const state = activityFor(action, agent.busy, visibleDispatch)
          const color = activityColor(state, agentColor(agent.role))
          const opacity = dim * alphaFor(agent.id)
          ctx.globalAlpha = opacity * (state === 'idle' ? 0.45 : 1)
          if (agent.busy) {
            const glow = ctx.createRadialGradient(agent.x, agent.y, 0, agent.x, agent.y, 34)
            glow.addColorStop(0, `${color}44`)
            glow.addColorStop(1, 'transparent')
            ctx.fillStyle = glow
            ctx.beginPath()
            ctx.arc(agent.x, agent.y, 34, 0, Math.PI * 2)
            ctx.fill()
          }
          ctx.beginPath()
          ctx.arc(agent.x, agent.y, 23, 0, Math.PI * 2)
          ctx.strokeStyle = color + '72'
          ctx.lineWidth = 1
          ctx.stroke()
          ctx.beginPath()
          for (let i = 0; i < 6; i += 1) {
            const a = i * Math.PI / 3
            ctx.moveTo(agent.x + Math.cos(a) * 20.5, agent.y + Math.sin(a) * 20.5)
            ctx.lineTo(agent.x + Math.cos(a) * 23, agent.y + Math.sin(a) * 23)
          }
          ctx.stroke()
          polygonPath(ctx, agent.x, agent.y + 3, 17, 6)
          ctx.fillStyle = palette.edge
          ctx.fill()
          ctx.strokeStyle = color + '8a'
          ctx.lineWidth = 1.6
          ctx.stroke()
          polygonPath(ctx, agent.x, agent.y, 16, 6)
          ctx.fillStyle = palette.label
          ctx.fill()
          ctx.lineWidth = 2
          ctx.strokeStyle = color
          ctx.stroke()
          polygonPath(ctx, agent.x, agent.y, 12, 6)
          ctx.fillStyle = color + '25'
          ctx.fill()
          if (state === 'work' || state === 'idle') {
            // Stylized holographic person, distinct from a moving data packet.
            ctx.save()
            ctx.translate(agent.x, agent.y)
            ctx.shadowColor = color
            ctx.shadowBlur = 7
            ctx.fillStyle = color
            ctx.beginPath()
            ctx.arc(0, -4.4, 3.2, 0, Math.PI * 2)
            ctx.fill()
            ctx.beginPath()
            ctx.moveTo(-7, 7)
            ctx.quadraticCurveTo(-6, 0, 0, 0)
            ctx.quadraticCurveTo(6, 0, 7, 7)
            ctx.closePath()
            ctx.fill()
            ctx.restore()
          } else {
            drawActivity(ctx, agent, state, color, animateActivity ? time : 0)
          }

          if (agent.busy && state !== 'idle' && state !== 'wait' && state !== 'done' && state !== 'error') {
            const angle = animateActivity ? now * Math.PI / 1400 : 0
            const ring = Math.max(20, Math.min(30, 10 / cam.zoom))
            if (animateActivity) {
              const t = (now % 2400) / 2400
              ctx.beginPath()
              ctx.arc(agent.x, agent.y, ring * (1 + t * 0.85), 0, Math.PI * 2)
              ctx.globalAlpha = opacity * (1 - t) ** 2 * 0.65
              ctx.stroke()
              ctx.globalAlpha = opacity
            }
            ctx.lineWidth = Math.max(2, Math.min(4, 1.6 / cam.zoom))
            for (let i = 0; i < 2; i += 1) {
              const start = angle + i * Math.PI
              ctx.beginPath()
              ctx.arc(agent.x, agent.y, ring, start, start + Math.PI * 0.72)
              ctx.stroke()
            }
          }

          if (state === 'wait' || state === 'error' || state === 'done') {
            ctx.beginPath()
            ctx.arc(agent.x, agent.y, 20, 0, Math.PI * 2)
            ctx.stroke()
            if (animateActivity && state !== 'wait') drawWave(ctx, agent, 21, time % 1600 / 1600, color)
          }
          const showLabels =
            cityLayout.agents.length <= 8 ||
            agent.busy ||
            (hoveredRef.current?.kind === 'agent' && hoveredRef.current.id === agent.id) ||
            (selectedRef.current?.kind === 'agent' && selectedRef.current.id === agent.id)
          if (!overview && showLabels) {
            drawAgentLabel(ctx, agent.x, agent.y - Math.max(25 / cam.zoom, 23 + 12 / cam.zoom), agent.name, cam.zoom, color, 'name', palette)
          }
          ctx.globalAlpha = dim
        }

        // Королева в центре своей песочницы.
        if (cityLayout.city.hasQueenCitadel) {
          const q = { x: cityLayout.centerX, y: cityLayout.centerY }
          const cityQueenWorking = cityLayout.city.queenWorking ?? currentWorld.queenWorking
          ctx.save()
          ctx.translate(q.x, q.y)
          drawQueen(ctx, cityLayout.queenRadius, cityQueenWorking && !paused, time,
            cityLayout.agents.filter((agent) => agent.busy).length, palette)
          ctx.restore()
          ctx.font = screenFont(13, cam.zoom, 600)
          ctx.textAlign = 'center'
          ctx.fillStyle = palette.text
          const compactQueen = overview && cam.zoom < 0.5 && (width < 1000 || height < 450)
          const label = allCities.length > 1
            ? compactQueen ? cityLayout.city.projectName : `Королева · ${cityLayout.city.projectName}`
            : compactQueen ? translate('Ева') : 'ЕВА · УПРАВЛЕНИЕ'
          ctx.fillText(label, q.x, q.y - cityLayout.queenRadius * 1.24 - 10 / cam.zoom)
        } else {
          ctx.beginPath()
          ctx.arc(cityLayout.centerX, cityLayout.centerY, cityLayout.queenRadius, 0, Math.PI * 2)
          ctx.fillStyle = palette.label
          ctx.fill()
          ctx.lineWidth = 2.5
          ctx.strokeStyle = palette.line
          ctx.stroke()
          ctx.font = screenFont(12, cam.zoom, 600)
          ctx.textAlign = 'center'
          ctx.fillStyle = palette.text
          ctx.fillText(
            cityLayout.city.projectName,
            cityLayout.centerX,
            cityLayout.centerY - cityLayout.queenRadius - 10 / cam.zoom
          )
        }

        // Кластеры.
        // Index actual module dependencies once per city for the district renderer.
        const edgesFrom = new Map<string, string[]>()
        for (const edge of cityLayout.city.edges) {
          const targets = edgesFrom.get(edge.fromId) ?? []
          targets.push(edge.toId)
          edgesFrom.set(edge.fromId, targets)
        }
        for (const cluster of cityLayout.clusters) {
          const pose = poses.get(cluster.id)
          if (!pose) continue
          const cx = pose.x
          const cy = pose.y
          const scale = pose.scale
          const anchored = cluster.accessAgentIds.length > 0

          ctx.save()
          if (focus && !cluster.accessAgentIds.includes(focus)) ctx.globalAlpha *= 0.32
          ctx.translate(cx, cy)
          ctx.scale(scale, scale)
          const half = cluster.radius / Math.SQRT2
          const hue = cluster.accentHue
          const tint = (alpha: number): string => districtTint(hue, alpha)
          // An island of actual honeycomb module cells, not a sector box.
          // Routing still uses the conservative bounds from the layout.
          const platformRadius = cluster.radius * 0.94
          drawDistrictPlatform(ctx, platformRadius, hue, anchored, palette)
          const selectedCluster = selectedRef.current?.kind === 'cluster' && selectedRef.current.id === cluster.id
          const hoveredCluster = hoveredRef.current?.kind === 'cluster' && hoveredRef.current.id === cluster.id
          if (selectedCluster || hoveredCluster) {
            polygonPath(ctx, 0, 0, platformRadius * 1.07, 6)
            ctx.strokeStyle = tint(0.95)
            ctx.lineWidth = 2.5
            ctx.stroke()
          }

          // Buildings occupy the same module cells used by hit tests and routes.
          const modules = cluster.modules
          // Draw only actual intra-district dependencies, never invented links.
          const localOffsets = new Map(modules.map((module, index) =>
            [module.id, clusterModuleOffset(cluster, index)] as const))
          if (cam.zoom * scale > 0.32) {
            ctx.beginPath()
            for (const [moduleId, from] of localOffsets) {
              for (const target of edgesFrom.get(moduleId) ?? []) {
                const to = localOffsets.get(target)
                if (!to) continue
                ctx.moveTo(from.x, from.y)
                ctx.lineTo(to.x, to.y)
              }
            }
            ctx.strokeStyle = tint(0.50)
            ctx.lineWidth = 1.2
            ctx.stroke()
          }
          modules.forEach((module, index) => {
            const offset = localOffsets.get(module.id) ?? clusterModuleOffset(cluster, index)
            const hover = hoveredRef.current
            const related = hover?.kind === 'module' && (module.id === hover.id || cityLayout.city.edges.some((edge) =>
              (edge.fromId === hover.id && edge.toId === module.id) || (edge.toId === hover.id && edge.fromId === module.id)))
            const age = time - (births.get(module.id) ?? -1000)
            const growth = animateActivity ? Math.min(1, 0.1 + age / 500) : 1
            const mx = offset.x
            const my = offset.y
            if (growth < 1) {
              ctx.save()
              ctx.translate(mx, my)
              ctx.scale(growth, growth)
              ctx.translate(-mx, -my)
            }
            const halfRoof = 13
            polygonPath(ctx, mx, my + 2.5, halfRoof + 1, 6)
            ctx.fillStyle = palette.edge
            ctx.fill()
            ctx.strokeStyle = tint(0.56)
            ctx.lineWidth = 1
            ctx.stroke()
            polygonPath(ctx, mx, my, halfRoof + 1, 6)
            ctx.fillStyle = palette.background
            ctx.fill()
            ctx.fillStyle = tint(related ? 0.42 : 0.27)
            ctx.fill()
            ctx.strokeStyle = related ? palette.text : tint(0.99)
            ctx.lineWidth = related ? 2.2 : 1.25
            ctx.stroke()
            if (cam.zoom * scale > 1.15) {
              const text = String(module.fileCount)
              ctx.font = screenFont(text.length > 2 ? 9 : 11, cam.zoom * scale, 600)
              ctx.textAlign = 'center'
              ctx.textBaseline = 'middle'
              ctx.fillStyle = palette.text
              ctx.fillText(text, mx, my)
              ctx.textBaseline = 'alphabetic'
            } else if (cam.zoom * scale > 0.38) {
              drawModuleGlyph(ctx, mx, my, module.kind, districtInk(hue, palette))
            } else {
              ctx.beginPath()
              ctx.arc(mx, my, 3, 0, Math.PI * 2)
              ctx.fillStyle = tint(0.75)
              ctx.fill()
            }
            const touch = heat.get(module.id)
            if (touch) {
              ctx.save()
              ctx.globalAlpha *= heatOpacity(time - touch.at)
              polygonPath(ctx, mx, my, halfRoof + 1, 6)
              ctx.fillStyle = touch.color + '38'
              ctx.fill()
              ctx.strokeStyle = touch.color
              ctx.lineWidth = 2
              ctx.stroke()
              ctx.restore()
            }
            if (growth < 1) ctx.restore()
          })

          if (modules.length === 1 && cam.zoom * scale > 0.58) {
            ctx.font = screenFont(10, cam.zoom * scale, 600)
            ctx.textAlign = 'center'
            ctx.textBaseline = 'alphabetic'
            ctx.fillStyle = districtInk(hue, palette)
            ctx.fillText(String(cluster.fileCount), 0, platformRadius * 0.56)
          }
          if (!overview) {
            const labelZoom = cam.zoom * scale
            ctx.font = screenFont(12, labelZoom, 600)
            ctx.textAlign = 'center'
            ctx.fillStyle = anchored ? palette.text : palette.muted
            ctx.fillText(cluster.label, 0, -half - 8 / labelZoom)
            if (cam.zoom > 0.32) {
              ctx.font = screenFont(10, labelZoom)
              ctx.fillStyle = palette.muted
              ctx.fillText(`${cluster.fileCount} файлов`, 0, -half - 22 / labelZoom)
            }
          }
          ctx.restore()
        }
      }

      // Travelling markers sit above roofs and follow the real dispatch.
      for (const cityLayout of allCities) {
        for (const agent of cityLayout.agents) {
          const point = travelling.get(agent.id)
          if (!point) continue
          // The moving marker uses the actual dispatch's read/write color, like its trail.
          const color = travellingColors.get(agent.id) ?? agentColor(agent.role)
          const radius = Math.max(8, Math.min(17, 6 / cam.zoom))
          ctx.globalAlpha = dim * alphaFor(agent.id)
          drawPulseDot(ctx, point.x, point.y, color, radius)
          diamond(ctx, point.x, point.y, radius)
          ctx.fillStyle = color
          ctx.fill()
          ctx.strokeStyle = palette.text
          ctx.lineWidth = 1.2
          ctx.stroke()
          // The travelling pulse has no agent name; labels remain attached to home nodes.
        }
      }
      ctx.globalAlpha = dim

      // Selection feedback follows the same world coordinates as rendering.
      const selectedTarget = selectedRef.current
      if (selectedTarget) {
        const drawRing = (x: number, y: number, radius: number, color: string): void => {
          ctx.beginPath()
          ctx.arc(x, y, radius, 0, Math.PI * 2)
          ctx.strokeStyle = color
          ctx.lineWidth = 2.5
          ctx.setLineDash([6, 4])
          ctx.stroke()
          ctx.setLineDash([])
        }
        const allEffective = [effectivePrimary, ...effectiveSecondary]
        if (selectedTarget.kind === 'queen') {
          const queenCity =
            allEffective.find((c) => c.city.id === selectedTarget.cityId) ?? effectivePrimary
          drawRing(queenCity.centerX, queenCity.centerY, queenCity.queenRadius + 9, palette.accent)
        }
        for (const cityLayout of allEffective) {
          if (selectedTarget.kind === 'agent') {
            const agent = cityLayout.agents.find((a) => a.id === selectedTarget.id)
            if (agent) {
              drawRing(agent.x, agent.y, 18, palette.accent)
              continue
            }
          }
          for (const cluster of cityLayout.clusters) {
            const pose = poses.get(cluster.id)
            const cx = pose?.x ?? cluster.x
            const cy = pose?.y ?? cluster.y
            const scale = pose?.scale ?? 1
            if (selectedTarget.kind === 'cluster' && cluster.id === selectedTarget.id) {
              ctx.strokeStyle = palette.accent
              ctx.lineWidth = 2.5
              polygonPath(ctx, cx, cy, cluster.radius * scale * 1.03, 6)
              ctx.stroke()

            }
            if (selectedTarget.kind === 'module') {
              const moduleIndex = cluster.modules.findIndex((m) => m.id === selectedTarget.id)
              if (moduleIndex >= 0) {
                const offset = clusterModuleOffset(cluster, moduleIndex)
                drawRing(
                  cx + offset.x * scale,
                  cy + offset.y * scale,
                  PULSE_MODULE_RADIUS + 6,
                  palette.accent
                )
              }
            }
          }
        }
      }

      ctx.globalAlpha = 1
      ctx.restore()

      if (overview) {
        ctx.save()
        ctx.scale(dpr, dpr)
        drawOverviewLabels(ctx, allCities, poses, cam, { width, height }, selectedRef.current, hoveredRef.current, palette)
        ctx.restore()
      }

      rafId = requestAnimationFrame(renderFrame)
    }

    rafId = requestAnimationFrame(renderFrame)
    return () => cancelAnimationFrame(rafId)
  }, [overview])

  // Пауза: прятать пульсы — journeys очищаются в stepPulseJourneys при paused.

  const handleWheel = useCallback(
    (event: React.WheelEvent<HTMLCanvasElement>): void => {
      event.preventDefault()
      const factor = event.deltaY < 0 ? 1.12 : 1 / 1.12
      applyZoom(cameraRef.current.zoom * factor, event.clientX, event.clientY)
    },
    [applyZoom]
  )

  const selectedDetails = useMemo(() => {
    if (!selected) return null
    if (selected.kind === 'queen') {
      const targetLayout =
        [layout.primary, ...layout.secondary].find((c) => c.city.id === selected.cityId) ??
        layout.primary
      const cityQueenWorking = targetLayout.city.queenWorking ?? world.queenWorking
      return {
        title: `Королева · ${targetLayout.city.projectName}`,
        subtitle: 'Песочница проекта',
        lines: [
          cityQueenWorking ? 'Работает: делегирует задачи агентам' : 'Ожидание',
          `Агентов: ${targetLayout.agents.length}`,
          `Кластеров: ${targetLayout.clusters.length}`
        ]
      }
    }
    if (selected.kind === 'agent') {
      for (const cityLayout of [layout.primary, ...layout.secondary]) {
        const agent = cityLayout.agents.find((a) => a.id === selected.id)
        if (agent) {
          const busy = agent.busy
          const dispatch = visuals.byAgent.get(agent.id)
          const taskId = visuals.liveIds.get(agent.id) ?? agent.id
          const action = approvalIds?.has(taskId) ? 'waiting for approval' : visuals.actions.get(taskId) ?? ''
          const state = activityFor(action, busy, dispatch)
          return {
            title: agent.name,
            subtitle: agent.sectorLabel,
            lines: [
              translate(ACTIVITY_LABELS[state]),
              `Тема: ${agent.topic}`,
              ...(dispatch?.filePath ? [`Файл: ${dispatch.filePath}`] : []),
              ...(dispatch ? [dispatch.pulseKind === 'file_access'
                ? 'Пульс: агент ⇄ модуль'
                : dispatch.pulseKind === 'task' ? 'Пульс: королева → агент' : 'Пульс: агент → королева'] : [])
            ]
          }
        }
      }
    }
    if (selected.kind === 'cluster' || selected.kind === 'module') {
      for (const cityLayout of [layout.primary, ...layout.secondary]) {
        for (const cluster of cityLayout.clusters) {
          if (selected.kind === 'cluster' && cluster.id === selected.id) {
            return {
              title: cluster.label,
              subtitle: `Район проекта · ${cluster.modules.length} модулей`,
              lines: [
                `Файлов: ${cluster.fileCount}`,
                `Цвет сектора: ${cluster.accentHue}°`,
                cluster.accessAgentIds.length > 0
                  ? 'Соединён с агентом пульсом'
                  : 'Нет активных запросов'
              ]
            }
          }
          if (selected.kind === 'module') {
            const module = cluster.modules.find((m) => m.id === selected.id)
            if (module) return moduleDetails(module)
          }
        }
      }
    }
    return null
  }, [selected, world, layout, visuals, approvalIds])

  return (
    <div
      className={`hive-city-scene${mmbPanning ? ' hive-city-scene--panning' : ''}`}
      data-testid="hive-city-scene"
      data-mode="2d-canvas"
      data-expanded={overlay || expanded}
      data-overlay={overlay}
      data-focused-agent={selectedNodeId}
      data-status={normalizedStatus}
      data-visible-active-agents={layout.primary.agents.filter((agent) => agent.busy).length}
      data-map-availability={mapAvailability}
      data-map-style="project-network"
      data-project-building-count={layout.primary.city.modules.length}
      data-city-id={hasAvailableWorld ? world.primaryCityId : undefined}
      data-paused={world.paused}
      ref={containerRef}
    >
      <canvas
        ref={canvasRef}
        data-testid="hive-city-canvas"
        className="hive-city-scene__canvas"
        onWheel={handleWheel}
        onPointerDown={(event) => {
          if (event.button === 1) {
            cameraUserAdjustedRef.current = true
            panDragRef.current = { active: true, lastX: event.clientX, lastY: event.clientY }
            setMmbPanning(true)
            event.preventDefault()
            return
          }
          if (event.button === 0) {
            const worldPoint = toWorldCoords(event.clientX, event.clientY)
            const target = hitTest(worldPoint.x, worldPoint.y)
            setMapSelection(target)
            onAgentSelectionChange?.(target?.kind === 'agent' ? liveIds.get(target.id) ?? null : null)
          }
        }}
        onPointerMove={(event) => {
          if (panDragRef.current.active) {
            const cam = cameraRef.current
            cam.x -= (event.clientX - panDragRef.current.lastX) / cam.zoom
            cam.y -= (event.clientY - panDragRef.current.lastY) / cam.zoom
            panDragRef.current.lastX = event.clientX
            panDragRef.current.lastY = event.clientY
            return
          }
          const worldPoint = toWorldCoords(event.clientX, event.clientY)
          const hovered = hitTest(worldPoint.x, worldPoint.y)
          hoveredRef.current = hovered
          event.currentTarget.style.cursor = hovered ? 'pointer' : 'grab'
        }}
        onPointerUp={() => {
          panDragRef.current.active = false
          setMmbPanning(false)
        }}
        onPointerLeave={(event) => {
          panDragRef.current.active = false
          setMmbPanning(false)
          hoveredRef.current = null
          event.currentTarget.style.cursor = 'grab'
        }}
        onContextMenu={(event) => event.preventDefault()}
      />

      {queenOverlay ? (
        <div className="hive-city-scene__queen-overlay" aria-label="Королева">
          {queenOverlay}
        </div>
      ) : null}

      <div className="hive-city-scene__footer">
      <div className="hive-city-scene__camera-hud">
        {overview ? (
          <>
            <button type="button" onClick={() => applyZoom(cameraRef.current.zoom / 1.25)} aria-label={translate('Уменьшить масштаб')}>−</button>
            <button type="button" onClick={() => applyZoom(cameraRef.current.zoom * 1.25)} aria-label={translate('Увеличить масштаб')}>+</button>
          </>
        ) : null}
        <button type="button" onClick={() => fitCamera(true)} aria-label={translate('Вписать карту')}>
          {translate('Вписать')}
        </button>
        <button type="button" aria-pressed={expanded || overlay} onClick={() => void toggleView()}>
          {translate(expanded || overlay ? 'Свернуть карту' : 'На весь экран')}
        </button>
        <span data-testid="hive-camera-zoom">{Math.round(zoomUi * 100)}%</span>
      </div>

      {mapAvailability !== 'available' || (world.paused && hasAvailableWorld) || (!overview && visibleActiveAgentCount > 0) || normalizedStatus === 'waiting_for_limits' ? (
        <div className="hive-city-scene__status-badges" aria-live="polite">
          {mapAvailability === 'loading' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--loading" data-testid="hive-map-loading">
              {translate('Сканирование карты проекта…')}
            </span>
          ) : null}
          {mapAvailability === 'unavailable' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--unavailable" data-testid="hive-map-unavailable">
              {translate(mapUnavailableText(mapUnavailableReason))}
            </span>
          ) : null}
          {mapAvailability === 'project-not-found' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--unavailable" data-testid="hive-project-map-missing">
              {translate('Город выбранного проекта не найден')}
            </span>
          ) : null}
          {hasAvailableWorld && world.paused ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--paused" data-testid="hive-pulse-paused">
              {translate('Пульсы остановлены')}
            </span>
          ) : null}
          {!overview && visibleActiveAgentCount > 0 ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--active" data-testid="hive-active-work-status">
              {translate('Агенты выполняют задачи')} · {visibleActiveAgentCount}
            </span>
          ) : null}
          {normalizedStatus === 'waiting_for_limits' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--observation" data-testid="hive-observation-waiting-status">
              {translate('Фоновое наблюдение ждёт лимита')}
            </span>
          ) : null}
        </div>
      ) : null}
      </div>

      {selectedDetails ? (
        <aside className="hive-city-scene__details" data-testid="hive-scene-details">
          <header>
            <h3>{selectedDetails.title}</h3>
            <button type="button" aria-label="Закрыть" onClick={() => {
              setMapSelection(null)
              if (selected?.kind === 'agent') onAgentSelectionChange?.(null)
            }}>
              <UiIcon name="x" size={16} />
            </button>
          </header>
          <p className="hive-city-scene__details-subtitle">{selectedDetails.subtitle}</p>
          <ul>
            {selectedDetails.lines.map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
        </aside>
      ) : null}
    </div>
  )
}

function moduleDetails(module: HoneycombModuleNode): {
  title: string
  subtitle: string
  lines: string[]
} {
  return {
    title: module.name,
    subtitle: module.relativePath,
    lines: [
      `Файлов: ${module.fileCount}`,
      `Строк: ${module.lineCount}`,
      `Язык: ${module.language}`,
      `Тип: ${module.kind}`,
      `Район: ${module.sectorLabel}`,
      `Кольцо: ${module.ring}`
    ]
  }
}
