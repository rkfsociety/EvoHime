import { UiIcon } from '../../UiIcon'
import { projectStudioStationTarget, type StudioSceneProfile, type StudioSceneTargets } from './pulse-studio-diagnostics'
import { advanceCosmicTime, COSMIC_OVERSCAN, cosmicLayerShift, cosmicTextureSize, createTwinkleStars, paintAgentStation, paintCosmicStars, paintNebula, paintNebulaVeil, paintPlanetIllumination, paintPlanetTerrain, createModuleMoonMaterial, paintStellarCorona, paintStellarSurface, planetBodyRadius, stellarBodyRadius, PLANET_RING_OUTER_FACTOR, getCosmicSprite, rememberCosmicSprite, selectPlanetDetail, rememberBoundedPlanetSprite, planPlanetWarmup, getGlowSprite, getStarFlareSprite, type PlanetDetailCandidate } from './cosmic-art'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'

import type { CityIsland, CityIslandUnavailableReason, HoneycombAgent, HoneycombModuleNode, HoneycombPulseDispatch, HoneycombWorldState } from '@shared/hive-city-map'
import { activeHoneycombDispatches, applyCityIslandToHoneycombCity, cityWorkspaceKey } from '@shared/hive-city-map'
import { ACTIVITY_LABELS, activityColor, activityFor, drawActivity, drawPacket, drawWave, heatOpacity, moduleTouches, pulseColor } from './pulse-effects'
import { hiveAgentDisplayName, translate } from '../../i18n'
import { DEFAULT_PULSE_PALETTE, readPulsePalette, type PulsePalette } from '@shared/hive-pulse-palette'
import { admitOrbitLabels, cachedOrbitLabelVariant, compactOrbitLabel, planetLabelPriority, wrapPulseLabel, type LabelBox, type OrbitLabelCandidate, type OrbitLabelSlot } from './pulse-label-layout'
import {
  buildPulseLayout,
  planetAgentEnvelopes,
  pulseOverviewFitKey,
  agentOrbitRole,
  easeCosmicAgentPosition,
  clusterModuleOffset,
  cosmicPlanetRadius,
  fileSatelliteOffset,
  resolveDispatchCluster,
  dispatchTargetModule,
  rotateCosmicSectors,
  rotatePulseAgents,
  PULSE_MODULE_RADIUS,
  ROLE_COLORS,
  type PulseCityLayout,
  type PulseLayout
} from './pulse-layout'
import {
  buildCosmicFlightRoutes,
  createPulseJourneyState,
  journeyActiveLine,
  journeyPulsePose,
  roundRouteCorners,
  stepPulseJourneys,
  spaceFlightObstacles,
  spaceFlightReachedLeg,
  smoothSpaceFlight,
  type SpaceFlightPose,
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

export interface PulseCameraInsets {
  readonly x: number
  readonly y: number
}

/** Fits every city and its visible nodes into the current canvas viewport. */
export function fitPulseLayoutCamera(
  layout: PulseLayout,
  viewportWidth: number,
  viewportHeight: number,
  padding: number | PulseCameraInsets = 64,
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
    for (const agent of city.agents) {
      const extent = viewportLabels ? 46 : 72
      if (stableOrbit && city.cityBlocks && city.orbitStretch) {
        const { x: sx, y: sy } = city.orbitStretch
        const radial = Math.hypot((agent.x - city.centerX) / sx, (agent.y - city.centerY) / sy)
        minX = Math.min(minX, city.centerX - radial * sx - extent)
        maxX = Math.max(maxX, city.centerX + radial * sx + extent)
        minY = Math.min(minY, city.centerY - radial * sy - extent)
        maxY = Math.max(maxY, city.centerY + radial * sy + extent)
      } else includeCircle(agent.x, agent.y, extent)
    }
    const safePlanetLimit = viewportLabels ? (stableOrbit ? pulseCityFitRadiusUpperBound(city) : pulseCitySafePlanetRadius(city)) : 0
    for (const cluster of city.clusters) {
      // Overview labels are placed in screen space; reserve the actual platform and its shallow bevel.
      // Include module/file satellites, the fixed planet name, and any active
      // planet halo in the actual fit envelope.
      const extent = viewportLabels ? pulseClusterFitExtent(cluster, safePlanetLimit) : cluster.radius + 42
      if (stableOrbit && city.cityBlocks && city.orbitStretch) {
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
  const y = center?.y ?? ((minY + maxY) / 2 + (viewportLabels && !stableOrbit ? 14 : 0))
  const boundsWidth = Math.max(1, 2 * Math.max(x - minX, maxX - x, center?.minimumRadius ?? 0))
  const boundsHeight = Math.max(1, 2 * Math.max(y - minY, maxY - y, center?.minimumRadius ?? 0))
  const width = Number.isFinite(viewportWidth) && viewportWidth > 0 ? viewportWidth : 800
  const height = Number.isFinite(viewportHeight) && viewportHeight > 0 ? viewportHeight : 600
  const paddingX = typeof padding === 'number' ? padding : padding.x
  const paddingY = typeof padding === 'number' ? padding : padding.y
  const availableWidth = Math.max(1, width - paddingX * 2)
  const availableHeight = Math.max(1, height - paddingY * 2)
  const zoom = Math.max(
    stableOrbit ? Number.MIN_VALUE : MIN_CAMERA_ZOOM,
    Math.min(MAX_CAMERA_ZOOM, availableWidth / boundsWidth, availableHeight / boundsHeight)
  )

  return {
    x,
    y,
    zoom: stableOrbit ? zoom : Number(zoom.toFixed(2))
  }
}

/** Подписи помещаются внутри viewport, без большой пустой рамки. */
export function overviewScenePadding(width: number, height: number): number {
  const edge = Math.min(width, height)
  return Number.isFinite(edge) && edge > 0 ? Math.max(10, Math.min(20, Math.round(edge * .028))) : 18
}

/** Reserve the same visible edge ratio on both axes, including wide canvases. */
export function overviewSceneInsets(width: number, height: number): PulseCameraInsets {
  if (!Number.isFinite(width) || width <= 0 || !Number.isFinite(height) || height <= 0) {
    return { x: 18, y: 18 }
  }
  return { x: Math.round(width * .11), y: Math.round(height * .11) }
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
  return Math.max(Math.min(MIN_CAMERA_ZOOM, camera.zoom), Math.min(camera.zoom,
    Math.max(1, viewportWidth / 2 - padding) / Math.max(1, halfWidth),
    Math.max(1, viewportHeight / 2 - padding) / Math.max(1, halfHeight)))
}

/** Duration of route transition in milliseconds. */

/** Dense traffic is shown by moving packets, not by painting a full web of overlapping paths. */
export function pulsePathPresentation(overview: boolean, selected: boolean, reduceMotion: boolean, activeCount: number): 'full' | 'guide' | 'trail' {
  if (!overview || selected || reduceMotion) return 'full'
  return activeCount >= 6 ? 'trail' : 'guide'
}

/** Home links are context cues, not dispatches. Keep the wide view free of idle spokes. */
export function agentHomeLinkVisible(overview: boolean, selected: boolean, busy: boolean): boolean {
  return selected || (!overview && busy)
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
  /** Selected configured workspace, stable through fallback/Survey polling. */
  readonly projectPath?: string | undefined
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
  /** Только явная синтетическая сессия Hive Studio. */
  readonly studioProfile?: StudioSceneProfile | undefined
  readonly studioCapture?: ((targets: StudioSceneTargets) => void) | undefined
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
export function addActiveAgentHints(
  world: HoneycombWorldState,
  activeAgents: readonly HiveCityAgentHint[] | undefined
): { world: HoneycombWorldState; liveIds: ReadonlyMap<string, string> } {
  const liveIdsByNode = new Map<string, string>()
  if (!activeAgents?.length) return { world, liveIds: liveIdsByNode }
  const cityIndex = world.cities.findIndex((city) => city.id === world.primaryCityId)
  if (cityIndex < 0) return { world, liveIds: liveIdsByNode }
  const city = world.cities[cityIndex]!
  const hints = [...new Map(activeAgents.map((agent, index) => [agent.id || `#${index}`, agent] as const)).values()]
  // The shared filter with no working agents admits only current authoritative
  // backend returns. A task may already be completed while its return is en route.
  const returnKeys = new Set(activeHoneycombDispatches(world, []).map((dispatch) =>
    JSON.stringify([dispatch.cityId, dispatch.agentId, dispatch.role, dispatch.id])
  ))
  const idleNodeKeys = new Set<string>()
  const returningHints = new Map<string, HiveCityAgentHint>()
  for (const [sectorIndex, sector] of city.sectors.entries()) {
    for (const [agentIndex, agent] of sector.agents.entries()) {
      const completed = hints.find((hint) =>
        normalizeHintText(hint.currentAction) === 'completed' && hint.id === agent.id
      )
      if (completed) {
        const key = `${sectorIndex}:${agentIndex}`
        // Reserve the node against unrelated live hints even during its return.
        idleNodeKeys.add(key)
        if (relayRoleKey(completed.role) === agent.role &&
            returnKeys.has(JSON.stringify([city.id, agent.id, agent.role, agent.activeTripId]))) {
          returningHints.set(key, completed)
        }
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
      const returning = returningHints.get(key)
      if (returning) {
        liveIdsByNode.set(agent.id, returning.id)
        const name = returning.displayName?.trim() || agent.name
        return agent.name === name ? agent : { ...agent, name }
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

/** Presentation only: a dashboard with an explicit live roster must not retain
 * old busy nodes or outbound journeys. Current authoritative returns still finish. */
export function currentDashboardActivity(
  world: HoneycombWorldState,
  liveIds: ReadonlyMap<string, string>,
  hints: readonly HiveCityAgentHint[] | undefined
): HoneycombWorldState {
  if (!world.paused && hints === undefined) return world
  const working = new Set((hints ?? []).filter(hint => normalizeHintText(hint.currentAction) !== 'completed').map(hint => hint.id))
  const returns = new Set(activeHoneycombDispatches(world, []).map(dispatch =>
    JSON.stringify([dispatch.cityId, dispatch.agentId, dispatch.role, dispatch.id])))
  const visible = new Set<string>()
  const cities = world.cities.map(city => ({ ...city,
    queenWorking: !world.paused && city.queenWorking,
    sectors: city.sectors.map(sector => ({ ...sector, agents: sector.agents.map(agent => {
      const returning = returns.has(JSON.stringify([city.id, agent.id, agent.role, agent.activeTripId]))
      const busy = !world.paused && agent.busy && (returning || working.has(liveIds.get(agent.id) ?? agent.id))
      if (busy) visible.add(JSON.stringify([city.id, agent.id, agent.role, agent.activeTripId]))
      return busy ? agent : { ...agent, busy: false, activeTripId: null }
    }) }))
  }))
  const projected = { ...world, cities, queenWorking: !world.paused && world.queenWorking,
    activeDispatches: world.activeDispatches.filter(dispatch =>
      visible.has(JSON.stringify([dispatch.cityId, dispatch.agentId, dispatch.role, dispatch.id]))) }
  return { ...projected, activeDispatches: activeHoneycombDispatches(projected, (hints ?? []).filter(hint => working.has(hint.id))) }
}

function mapUnavailableText(reason: CityIslandUnavailableReason | null | undefined): string {
  switch (reason) {
    case 'repo_not_found': return 'Папка проекта не найдена'
    case 'repo_unreadable': return 'Не удалось прочитать папку проекта'
    case 'permission_denied': return 'Нет доступа к папке проекта'
    case 'invalid_manifest': return 'Не удалось разобрать структуру проекта'
    case 'scan_timeout': return 'Сканирование проекта превысило лимит времени'
    case 'scan_limit': return 'Достигнут предел объёма сканирования проекта'
    default: return 'Карта проекта недоступна'
  }
}

function mapUnavailableShortText(reason: CityIslandUnavailableReason | null | undefined): string {
  switch (reason) {
    case 'repo_not_found': return 'Папка не найдена'
    case 'repo_unreadable': return 'Папка недоступна'
    case 'permission_denied': return 'Нет доступа к папке'
    case 'invalid_manifest': return 'Ошибка структуры проекта'
    case 'scan_timeout': return 'Сканирование: тайм-аут'
    case 'scan_limit': return 'Лимит сканирования'
    default: return 'Карта недоступна'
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
  const key = agentOrbitRole(role)
  return Object.prototype.hasOwnProperty.call(ROLE_COLORS, key) ? ROLE_COLORS[key]! : '#94a3b8'
}

/** Static dependencies are topology, not traffic. Show only the inspected
 * department's relationships, merging reciprocal links into one connection. */
export function focusedSectorConnections(
  clusters: readonly { readonly id: string; readonly modules: readonly { readonly id: string }[] }[],
  edges: readonly { readonly fromId: string; readonly toId: string }[],
  focus: string | null
): readonly { readonly fromId: string; readonly toId: string; readonly forward: number; readonly reverse: number }[] {
  if (!focus) return []
  const byModule = new Map<string, string>()
  for (const cluster of clusters) for (const module of cluster.modules) byModule.set(module.id, cluster.id)
  const pairs = new Map<string, { fromId: string; toId: string; forward: number; reverse: number }>()
  for (const edge of edges) {
    const source = byModule.get(edge.fromId)
    const target = byModule.get(edge.toId)
    if (!source || !target || source === target || (source !== focus && target !== focus)) continue
    const [fromId, toId] = source < target ? [source, target] : [target, source]
    const key = JSON.stringify([fromId, toId])
    const pair = pairs.get(key) ?? { fromId, toId, forward: 0, reverse: 0 }
    if (source === fromId) pair.forward += 1
    else pair.reverse += 1
    pairs.set(key, pair)
  }
  return [...pairs.values()].sort((a, b) => a.fromId.localeCompare(b.fromId) || a.toId.localeCompare(b.toId))
}

/** Exact shared orbital segments are one guide, regardless of which real
 * dispatch uses them or in which direction. Pulses keep their own journeys. */
export function uniqueGuideSegments(
  paths: readonly (readonly { x: number; y: number }[])[]
): readonly { from: { x: number; y: number }; to: { x: number; y: number } }[] {
  const segments: { from: { x: number; y: number }; to: { x: number; y: number } }[] = []
  const seen = new Set<string>()
  for (const path of paths) {
    for (let i = 1; i < path.length; i += 1) {
      const from = path[i - 1]!, to = path[i]!
      if (![from.x, from.y, to.x, to.y].every(Number.isFinite)) continue
      const first = `${from.x},${from.y}`, second = `${to.x},${to.y}`
      if (first === second) continue
      const key = first < second ? `${first};${second}` : `${second};${first}`
      if (seen.has(key)) continue
      seen.add(key)
      segments.push({ from, to })
    }
  }
  return segments
}

function drawSectorConnections(
  ctx: CanvasRenderingContext2D,
  cityLayout: PulseCityLayout,
  poses: ReadonlyMap<string, AnimatedPose>,
  hover: SelectedTarget | null,
  selected: SelectedTarget | null,
  palette: PulsePalette
): void {
  const clusterFor = (target: SelectedTarget | null): string | null => {
    if (target?.kind === 'cluster') return cityLayout.clusters.find(cluster => cluster.id === target.id)?.id ?? null
    if (target?.kind === 'module') return cityLayout.clusters.find(cluster => cluster.modules.some(module => module.id === target.id))?.id ?? null
    return null
  }
  const highlighted = clusterFor(hover) ?? clusterFor(selected)
  if (!highlighted) return
  const connections = focusedSectorConnections(cityLayout.clusters, cityLayout.city.edges, highlighted)
  if (!connections.length) return
  const { centerX, centerY } = cityLayout
  const extentX = Math.max(1, ...cityLayout.clusters.map(cluster => Math.abs(cluster.x - centerX)))
  const extentY = Math.max(1, ...cityLayout.clusters.map(cluster => Math.abs(cluster.y - centerY)))
  const arrows: { point: { x: number; y: number }; from: { x: number; y: number } }[] = []
  ctx.save()
  ctx.beginPath()
  for (const { fromId, toId, forward, reverse } of connections) {
    const from = cityLayout.clusters.find(cluster => cluster.id === fromId)
    const to = cityLayout.clusters.find(cluster => cluster.id === toId)
    const fromPose = poses.get(fromId), toPose = poses.get(toId)
    if (!from || !to || !fromPose || !toPose) continue
    const dx = toPose.x - fromPose.x, dy = toPose.y - fromPose.y
    const distance = Math.hypot(dx, dy)
    const fromRadius = from.radius * fromPose.scale + 2
    const toRadius = to.radius * toPose.scale + 2
    if (distance <= fromRadius + toRadius) continue
    let points = [
      { x: fromPose.x + dx / distance * fromRadius, y: fromPose.y + dy / distance * fromRadius },
      { x: toPose.x - dx / distance * toRadius, y: toPose.y - dy / distance * toRadius }
    ]
    if (cityLayout.cityBlocks && cityLayout.clusters.length > 2) {
      // A single, quiet contextual orbital lane, not three artificial
      // parallel motorways. It never substitutes for the live dispatch path.
      const fx = fromPose.x - centerX, fy = fromPose.y - centerY
      const tx = toPose.x - centerX, ty = toPose.y - centerY
      const fr = Math.max(1, Math.hypot(fx, fy)), tr = Math.max(1, Math.hypot(tx, ty))
      const a = Math.atan2(fy / extentY, fx / extentX)
      const b = Math.atan2(ty / extentY, tx / extentX)
      const tau = Math.PI * 2
      let delta = (b - a) % tau
      if (delta > Math.PI) delta -= tau
      if (delta < -Math.PI) delta += tau
      const inner = Math.min(Math.hypot(fx / extentX, fy / extentY), Math.hypot(tx / extentX, ty / extentY))
      const lane = Math.max(0.35, inner * 0.70)
      points = [{ x: fromPose.x - fx / fr * fromRadius, y: fromPose.y - fy / fr * fromRadius }]
      const steps = Math.max(3, Math.ceil(Math.abs(delta) / 0.075))
      for (let i = 0; i <= steps; i += 1) {
        const angle = a + delta * i / steps
        points.push({ x: centerX + Math.cos(angle) * extentX * lane, y: centerY + Math.sin(angle) * extentY * lane })
      }
      points.push({ x: toPose.x - tx / tr * toRadius, y: toPose.y - ty / tr * toRadius })
      points = roundRouteCorners(points)
    }
    ctx.moveTo(points[0]!.x, points[0]!.y)
    for (const point of points.slice(1)) ctx.lineTo(point.x, point.y)
    if (forward) arrows.push({ point: points.at(-1)!, from: points.at(-2)! })
    if (reverse) arrows.push({ point: points[0]!, from: points[1]! })
  }
  ctx.strokeStyle = palette.muted + '65'
  ctx.lineWidth = 1.15
  ctx.lineCap = 'round'
  ctx.lineJoin = 'round'
  ctx.setLineDash([3, 5])
  ctx.stroke()
  ctx.setLineDash([])
  ctx.fillStyle = palette.muted + '85'
  for (const { point, from } of arrows) {
    const angle = Math.atan2(point.y - from.y, point.x - from.x)
    const baseX = point.x - Math.cos(angle) * 6, baseY = point.y - Math.sin(angle) * 6
    ctx.beginPath()
    ctx.moveTo(point.x, point.y)
    ctx.lineTo(baseX + Math.cos(angle + Math.PI / 2) * 2.8, baseY + Math.sin(angle + Math.PI / 2) * 2.8)
    ctx.lineTo(baseX + Math.cos(angle - Math.PI / 2) * 2.8, baseY + Math.sin(angle - Math.PI / 2) * 2.8)
    ctx.closePath()
    ctx.fill()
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

function districtTint(hue: number, opacity: number): string {
  return `hsla(${hue}, 72%, 69%, ${opacity})`
}

function districtInk(hue: number, palette: PulsePalette): string {
  const dark = Number.parseInt(palette.background.slice(1, 3), 16) < 100
  return `hsl(${hue}, ${dark ? 92 : 72}%, ${dark ? 70 : 30}%)`
}

/** Геометрия остаётся общей с layout/маршрутами; это только материал планеты. */
function drawDistrictPlatform(
  ctx: CanvasRenderingContext2D,
  radius: number,
  hue: number,
  palette: PulsePalette,
  identity: string,
  layer: 'base' | 'surface' | 'shade' | 'front'
): void {
  const dark = Number.parseInt(palette.background.slice(1, 3), 16) < 100
  const planet = planetBodyRadius(radius)
  let hash = 2166136261
  for (const char of identity) hash = Math.imul(hash ^ char.charCodeAt(0), 16777619) >>> 0
  const terrain = hash % 3
  const ringed = terrain === 0 || radius > 75
  const tint = (alpha: number): string => districtTint(hue, alpha)
  const tilt = -0.37 + Math.sin(hue * 0.017) * 0.34
  const paintRings = (front: boolean): void => {
    if (!ringed) return
    ctx.save()
    ctx.rotate(tilt)
    // Декоративные кольца: выразительные многослойные дуги с щелью Кассини.
    for (const [factor, width, opacity] of [
      [1.018, 2.0, .24], [1.042, 1.0, .38], [1.064, 1.85, .52], [1.092, .75, .28], [PLANET_RING_OUTER_FACTOR, .85, .30]
    ] as const) {
      ctx.beginPath()
      ctx.ellipse(0, 0, planet * factor, planet * factor * .33, 0, front ? 0 : Math.PI, front ? Math.PI : Math.PI * 2)
      ctx.strokeStyle = tint(front ? opacity : opacity * .62)
      ctx.lineWidth = width
      ctx.stroke()
    }
    if (front) {
      ctx.save()
      ctx.globalCompositeOperation = 'lighter'
      ctx.beginPath()
      ctx.ellipse(0, 0, planet * 1.064, planet * 1.064 * .33, 0, 0.25, Math.PI - 0.25)
      ctx.strokeStyle = tint(.22)
      ctx.lineWidth = 2.6
      ctx.stroke()
      ctx.restore()
    }
    ctx.restore()
  }

  if (layer === 'base') {
    paintRings(false)
    // Тихий атмосферный ореол вокруг всех планет, а не датчик активности.
    const halo = ctx.createRadialGradient(0, 0, planet * .80, 0, 0, radius * 1.12)
    halo.addColorStop(0, tint(0))
    halo.addColorStop(.26, tint(dark ? .26 : .11))
    halo.addColorStop(.60, tint(dark ? .08 : .03))
    halo.addColorStop(1, tint(0))
    ctx.fillStyle = halo
    ctx.fillRect(-radius * 1.12, -radius * 1.12, radius * 2.24, radius * 2.24)
  }

  ctx.save()
  ctx.beginPath()
  ctx.arc(0, 0, planet, 0, Math.PI * 2)
  ctx.clip()
  if (layer === 'base') {
    // Нейтральная основа; направление настоящего света задаёт отдельная тень.
    ctx.fillStyle = `hsl(${hue}, 48%, ${dark ? 32 : 46}%)`
    ctx.fillRect(-planet, -planet, planet * 2, planet * 2)
  }
  if (layer === 'surface') {
    ctx.rotate(tilt)
    paintPlanetTerrain(ctx, planet, hue, hash, terrain)
    ctx.rotate(-tilt)
  }
  if (layer === 'shade') paintPlanetIllumination(ctx, planet, hue, dark)
  ctx.restore()
  if (layer !== 'front') return

  // Светящийся кант расположен в слое тени и поворачивается к Еве.
  // Здесь тонкий нейтральный контур и передняя часть кольца.
  ctx.beginPath()
  ctx.arc(0, 0, planet, 0, Math.PI * 2)
  ctx.strokeStyle = tint(dark ? .26 : .40)
  ctx.lineWidth = .8
  ctx.stroke()
  paintRings(true)
}

/** Реальная привязка агента: pre-baked additive glow вместо per-frame gradient. */
function drawPlanetAccessHalo(ctx: CanvasRenderingContext2D, radius: number, hue: number): void {
  const sprite = getGlowSprite(`hsl(${hue}, 82%, 68%)`)
  const outer = radius * 1.52
  if (sprite) {
    ctx.save()
    ctx.globalCompositeOperation = 'lighter'
    ctx.globalAlpha *= 0.42
    ctx.drawImage(sprite, -outer, -outer, outer * 2, outer * 2)
    ctx.restore()
    return
  }
  const planet = planetBodyRadius(radius)
  const fallbackOuter = radius * 1.24
  const glow = ctx.createRadialGradient(0, 0, planet * .86, 0, 0, fallbackOuter)
  glow.addColorStop(0, districtTint(hue, 0))
  glow.addColorStop(.22, districtTint(hue, .36))
  glow.addColorStop(.62, districtTint(hue, .12))
  glow.addColorStop(1, districtTint(hue, 0))
  ctx.fillStyle = glow
  ctx.fillRect(-fallbackOuter, -fallbackOuter, fallbackOuter * 2, fallbackOuter * 2)
}

/** Дешёвая сфера того же физического радиуса; без создания растров. */
function drawCompactPlanet(
  ctx: CanvasRenderingContext2D,
  radius: number,
  hue: number,
  identity: string,
  dark: boolean,
  sunAngle: number
): void {
  const planet = planetBodyRadius(radius)
  let hash = 2166136261
  for (const char of identity) hash = Math.imul(hash ^ char.charCodeAt(0), 16777619) >>> 0
  const ringed = hash % 3 === 0 || radius > 75
  const tilt = -.37 + Math.sin(hue * .017) * .34
  const ring = (front: boolean): void => {
    if (!ringed) return
    ctx.beginPath()
    ctx.ellipse(0, 0, planet * 1.18, planet * 1.18 * .32, tilt, front ? 0 : Math.PI, front ? Math.PI : Math.PI * 2)
    ctx.strokeStyle = districtTint(hue, front ? .38 : .22)
    ctx.lineWidth = 1.4
    ctx.stroke()
    // Второе кольцо с просветом (щель Кассини).
    ctx.beginPath()
    ctx.ellipse(0, 0, planet * 1.05, planet * 1.05 * .32, tilt, front ? 0 : Math.PI, front ? Math.PI : Math.PI * 2)
    ctx.strokeStyle = districtTint(hue + 14, front ? .24 : .12)
    ctx.lineWidth = .85
    ctx.stroke()
  }
  ctx.save()
  ring(false)
  ctx.rotate(sunAngle)
  const light = ctx.createRadialGradient(planet * .47, 0, planet * .04, 0, 0, planet * 1.23)
  light.addColorStop(0, `hsl(${hue + 9}, 52%, ${dark ? 78 : 71}%)`)
  light.addColorStop(.43, `hsl(${hue}, 54%, ${dark ? 44 : 53}%)`)
  light.addColorStop(.78, `hsl(${hue + 14}, 42%, ${dark ? 16 : 30}%)`)
  light.addColorStop(1, dark ? '#050814' : '#28304a')
  ctx.beginPath(); ctx.arc(0, 0, planet, 0, Math.PI * 2)
  ctx.fillStyle = light; ctx.fill()
  ctx.strokeStyle = districtTint(hue, dark ? .34 : .42)
  ctx.lineWidth = .9; ctx.stroke()
  // Огни ночной стороны планеты (со стороны тени от Евы).
  if (dark && planet > 14) {
    ctx.fillStyle = '#ffd58a99'
    for (let k = 0; k < 4; k += 1) {
      const a = 2.15 + ((hash >> (k * 4)) % 100) * 0.019
      const r = planet * (0.45 + ((hash >> (k * 3 + 1)) % 40) * 0.01)
      ctx.fillRect(Math.cos(a) * r, Math.sin(a) * r, 1.3, 1.3)
    }
  }
  // Яркий атмосферный френель-обод в сторону Евы.
  ctx.save()
  ctx.globalCompositeOperation = 'lighter'
  ctx.beginPath(); ctx.arc(0, 0, planet * .986, -1.05, 1.05)
  ctx.strokeStyle = districtTint(hue + 18, .65)
  ctx.lineWidth = 1.65; ctx.stroke()
  ctx.restore()
  ctx.rotate(-sunAngle)
  ring(true)
  ctx.restore()
}

/** Stable opaque nebula texture; star layers are cached separately for depth. */
function paintCosmicBackdrop(ctx: CanvasRenderingContext2D, width: number, height: number, palette: PulsePalette): void {
  const dark = Number.parseInt(palette.background.slice(1, 3), 16) < 100
  const span = Math.max(width, height)
  const bg = ctx.createRadialGradient(width * .48, height * .46, 0, width * .50, height * .50, span * .82)
  bg.addColorStop(0, dark ? '#181130' : palette.background)
  bg.addColorStop(.45, dark ? '#0c0922' : palette.background)
  bg.addColorStop(.82, dark ? '#050514' : palette.edge)
  bg.addColorStop(1, dark ? '#020208' : palette.edge)
  ctx.fillStyle = bg
  ctx.fillRect(0, 0, width, height)
  if (!dark) return
  let seed = 0x695a8f17
  const random = (): number => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0
    return seed / 4294967296
  }
  ctx.save()
  // Широкое галактическое свечение вдоль диагонали.
  const coreA = ctx.createRadialGradient(width * .18, height * .22, 0, width * .18, height * .22, span * .52)
  coreA.addColorStop(0, 'rgba(138, 66, 198, 0.20)')
  coreA.addColorStop(0.45, 'rgba(42, 92, 186, 0.10)')
  coreA.addColorStop(1, 'transparent')
  ctx.fillStyle = coreA
  ctx.fillRect(0, 0, width, height)

  const coreB = ctx.createRadialGradient(width * .84, height * .76, 0, width * .84, height * .76, span * .56)
  coreB.addColorStop(0, 'rgba(56, 128, 224, 0.22)')
  coreB.addColorStop(0.45, 'rgba(128, 62, 168, 0.11)')
  coreB.addColorStop(1, 'transparent')
  ctx.fillStyle = coreB
  ctx.fillRect(0, 0, width, height)

  const coreWarm = ctx.createRadialGradient(width * .78, height * .20, 0, width * .78, height * .20, span * .36)
  coreWarm.addColorStop(0, 'rgba(224, 122, 108, 0.14)')
  coreWarm.addColorStop(0.5, 'rgba(168, 72, 138, 0.06)')
  coreWarm.addColorStop(1, 'transparent')
  ctx.fillStyle = coreWarm
  ctx.fillRect(0, 0, width, height)

  // Diffuse, diagonal dust lane, made of overlapping soft clouds.
  for (let i = 0; i < 48; i += 1) {
    const along = random()
    const x = width * (along * 1.18 - .09)
    const y = height * (.77 - along * .53 + (random() - .5) * .38)
    const extent = span * (.08 + random() * .17)
    const tint = i % 5 === 0 ? '#c86896' : i % 4 === 0 ? '#934cbb' : i % 3 === 0 ? '#2b70b8' : '#55327a'
    const cloud = ctx.createRadialGradient(x, y, 0, x, y, extent)
    cloud.addColorStop(0, tint + (i % 3 === 0 ? '28' : '1a'))
    cloud.addColorStop(.42, tint + '0d')
    cloud.addColorStop(1, 'transparent')
    ctx.fillStyle = cloud
    ctx.fillRect(x - extent, y - extent, extent * 2, extent * 2)
  }
  paintNebula(ctx, width, height)

  // Мягкая кинематографическая виньетка для глубины и контраста.
  const vignette = ctx.createRadialGradient(width * .5, height * .5, Math.min(width, height) * .34, width * .5, height * .5, span * .72)
  vignette.addColorStop(0, 'transparent')
  vignette.addColorStop(1, 'rgba(2, 2, 10, 0.48)')
  ctx.fillStyle = vignette
  ctx.fillRect(0, 0, width, height)
  ctx.restore()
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

/** Eva at the center: a warm stellar photosphere with the existing lotus identity. */
function drawQueen(ctx: CanvasRenderingContext2D, radius: number, palette: PulsePalette): void {
  const color = palette.working
  const starRadius = stellarBodyRadius(radius)
  const strength = .92
  const corona = ctx.createRadialGradient(0, 0, starRadius * .72, 0, 0, radius * 2.75)
  corona.addColorStop(0, '#fff7d4f2')
  corona.addColorStop(.14, '#ffc55cb8')
  corona.addColorStop(.38, '#f08a3a52')
  corona.addColorStop(.68, '#a84f2418')
  corona.addColorStop(1, 'transparent')
  ctx.save()
  ctx.globalAlpha *= strength
  ctx.fillStyle = corona
  ctx.fillRect(-radius * 2.75, -radius * 2.75, radius * 5.5, radius * 5.5)
  ctx.restore()

  // Неподвижные тонкие нити и дуги короны. В отличие от пульсов,
  // не означают, что Ева работает или отправляет данные.
  paintStellarCorona(ctx, starRadius)
  const photosphere = ctx.createRadialGradient(-radius * 0.20, -radius * 0.24, 0, 0, 0, starRadius)
  photosphere.addColorStop(0, '#fff8cf')
  photosphere.addColorStop(.34, '#ffc964')
  photosphere.addColorStop(.72, color)
  photosphere.addColorStop(1, '#9c3e14')
  ctx.beginPath()
  ctx.arc(0, 0, starRadius, 0, Math.PI * 2)
  ctx.fillStyle = photosphere
  ctx.fill()
  paintStellarSurface(ctx, starRadius)
  ctx.beginPath()
  ctx.arc(0, 0, starRadius, 0, Math.PI * 2)
  ctx.strokeStyle = 'rgba(255, 214, 138, 0.52)'
  ctx.lineWidth = Math.max(.6, radius * .018)
  ctx.stroke()

  // Сияющая эмблема лотоса в центре звезды — без грубой тёмной обводки.
  ctx.save()
  ctx.translate(0, radius * 0.36)
  const petal = radius * 0.88
  ctx.shadowColor = 'rgba(255, 240, 196, 0.85)'
  ctx.shadowBlur = Math.max(8, radius * 0.22)
  for (const angle of [-0.84, 0.84, 0]) {
    ctx.save()
    ctx.rotate(angle)
    ctx.beginPath()
    ctx.moveTo(0, 0)
    ctx.quadraticCurveTo(-petal * 0.38, -petal * 0.44, 0, -petal)
    ctx.quadraticCurveTo(petal * 0.38, -petal * 0.44, 0, 0)
    ctx.closePath()
    const petalGrad = ctx.createLinearGradient(0, 0, 0, -petal)
    petalGrad.addColorStop(0, angle === 0 ? 'rgba(255, 232, 178, 0.90)' : 'rgba(248, 214, 152, 0.78)')
    petalGrad.addColorStop(0.55, angle === 0 ? 'rgba(255, 248, 224, 0.96)' : 'rgba(255, 238, 198, 0.86)')
    petalGrad.addColorStop(1, '#fffdf5')
    ctx.fillStyle = petalGrad
    ctx.fill()
    ctx.strokeStyle = 'rgba(255, 224, 162, 0.55)'
    ctx.lineWidth = Math.max(0.8, radius * 0.012)
    ctx.stroke()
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
  const sprite = getGlowSprite(color)
  if (sprite) {
    const r = radius * 4.8
    ctx.save()
    ctx.globalCompositeOperation = 'lighter'
    ctx.drawImage(sprite, x - r, y - r, r * 2, r * 2)
    ctx.restore()
    return
  }
  const glow = ctx.createRadialGradient(x, y, 0, x, y, radius * 5.2)
  glow.addColorStop(0, color)
  glow.addColorStop(0.28, `${color}88`)
  glow.addColorStop(0.62, `${color}22`)
  glow.addColorStop(1, 'transparent')
  ctx.fillStyle = glow
  ctx.beginPath()
  ctx.arc(x, y, radius * 5.2, 0, Math.PI * 2)
  ctx.fill()

  ctx.fillStyle = '#ffffff'
  ctx.beginPath()
  ctx.arc(x, y, Math.max(1.1, radius * 0.62), 0, Math.PI * 2)
  ctx.fill()
}

/** Compact agent names keep the map legible; focus always reveals the full name. */
/** Map names are contextual, not a persistent label wall. */
export function agentNameVisible(hovered: boolean, selected: boolean): boolean {
  return hovered || selected
}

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

interface SceneLabelVariant {
  readonly lines: readonly string[]
  readonly detail: string
  readonly fontSize: number
  readonly lineHeight: number
  readonly width: number
  readonly height: number
}
interface SceneLabel {
  readonly candidate: OrbitLabelCandidate
  readonly variants: readonly SceneLabelVariant[]
  readonly color: string
  readonly active: boolean
  readonly opacity: number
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

const PLANET_LABEL_FONT_PX = 12
const PLANET_LABEL_PADDING_PX = 22
const planetLabelWidthCache = new Map<string, number>()

const MAX_PLANET_WORD_LENGTH = 13

function fullSectorLabelText(label: string): string {
  const clean = label.trim()
  return SECTOR_DISPLAY_NAMES[clean.toLowerCase()] ?? clean
}

/** Название для самой планеты: всегда ровно 1 короткое слово (≤ 13 символов),
 * чтобы планета не раздувалась до колоссальных размеров на любом проекте.
 */
function sectorLabelText(label: string): string {
  const mapped = fullSectorLabelText(label)
  const firstToken = mapped
    .split(/[\s,:;/|\\()]+/u)
    .map((part) => part.trim())
    .find((part) => part.length > 0) ?? mapped
  const cleaned = firstToken.replace(/^[-–—]+|[-–—]+$/gu, '') || mapped
  const chars = Array.from(cleaned)
  if (chars.length <= MAX_PLANET_WORD_LENGTH) return cleaned
  return `${chars.slice(0, MAX_PLANET_WORD_LENGTH - 1).join('')}…`
}

function measurePlanetLabelWidth(ctx: CanvasRenderingContext2D, text: string): number {
  const cached = planetLabelWidthCache.get(text)
  if (cached !== undefined) return cached
  ctx.save()
  ctx.font = `600 ${PLANET_LABEL_FONT_PX}px "Segoe UI", sans-serif`
  const width = ctx.measureText(text).width
  ctx.restore()
  if (planetLabelWidthCache.size > 128) planetLabelWidthCache.clear()
  planetLabelWidthCache.set(text, width)
  return width
}

/** Максимальный безопасный мировой радиус планеты для данного города.
 * Считается в нерастянутых круговых координатах орбиты и масштабируется на min(sx, sy),
 * поэтому абсолютно НЕ зависит от фазы вращения (планеты не меняют размер туда-сюда)
 * и гарантирует зазор между соседями и звездой в любой точке эллипса.
 * Планеты на одной полосе сохраняют общий угловой ход; разные полосы могут
 * встретиться по фазе, поэтому для них учитывается именно разница радиусов.
 */
export function pulseCitySafePlanetRadius(
  city: {
    readonly centerX: number
    readonly centerY: number
    readonly orbitStretch?: { readonly x: number; readonly y: number } | undefined
    readonly clusters: readonly { readonly id: string; readonly x: number; readonly y: number }[]
  }
): number {
  const pts = city.clusters
  if (pts.length === 0) return Number.POSITIVE_INFINITY
  const sx = city.orbitStretch?.x ?? 1
  const sy = city.orbitStretch?.y ?? 1
  const minScale = Math.min(sx, sy)
  const unstretched = pts.map(p => ({
    x: (p.x - city.centerX) / sx,
    y: (p.y - city.centerY) / sy
  }))
  const radii = unstretched.map(point => Math.hypot(point.x, point.y))
  let minPair = Number.POSITIVE_INFINITY
  for (let i = 0; i < unstretched.length; i += 1) {
    for (let j = i + 1; j < unstretched.length; j += 1) {
      const radialGap = Math.abs(radii[i]! - radii[j]!)
      // Same-radius planets keep their initial angular separation because
      // their orbital rates match. Different lanes can align, so their
      // guaranteed minimum is the radial gap, regardless of current phase.
      const normalizedGap = radialGap < 1e-5
        ? Math.hypot(unstretched[i]!.x - unstretched[j]!.x, unstretched[i]!.y - unstretched[j]!.y)
        : radialGap
      const d = normalizedGap * minScale
      if (d < minPair) minPair = d
    }
  }
  let minSun = Number.POSITIVE_INFINITY
  for (const p of unstretched) {
    const d = Math.hypot(p.x, p.y) * minScale
    if (d < minSun) minSun = d
  }
  // Leave room for the planet's outer bevel/halo and its fixed sector label.
  // Their conservative bound is 1.52 platform radii plus a small edge.
  const byPair = Number.isFinite(minPair) ? minPair * 0.30 : Number.POSITIVE_INFINITY
  const bySun = Number.isFinite(minSun) ? minSun * 0.42 : Number.POSITIVE_INFINITY
  return Math.max(22, Math.min(byPair, bySun))
}

/** Мировой радиус планеты: постоянный физический размер в системе,
 * подобранный под фиксированное имя внутри сферы (при опорном обзоре 0.46)
 * и ограниченный реальным зазором между орбитами в неподвижном baseLayout.
 * НЕ зависит от текущего зума и НЕ зависит от фазы вращения —
 * планеты не меняют размер туда-сюда и не моргают.
 */
const PLANET_REFERENCE_ZOOM = 0.46

function sectorPlanetDrawRadius(
  ctx: CanvasRenderingContext2D,
  cluster: { readonly label: string; readonly radius: number; readonly modules: readonly unknown[] },
  _zoom: number,
  maxSafeRadius = 260
): number {
  const base = cosmicPlanetRadius(cluster as Parameters<typeof cosmicPlanetRadius>[0])
  const text = sectorLabelText(cluster.label)
  const textWidth = measurePlanetLabelWidth(ctx, text)
  const neededScreenPx = Math.max(30, textWidth / 2 + PLANET_LABEL_PADDING_PX)
  const neededWorld = neededScreenPx / (0.96 * PLANET_REFERENCE_ZOOM)
  const quantized = Math.ceil(neededWorld / 8) * 8
  const limit = Number.isFinite(maxSafeRadius) ? Math.max(22, Math.min(260, Math.floor(maxSafeRadius / 4) * 4)) : 260
  return Math.max(Math.min(base, limit), Math.min(limit, quantized))
}

/** Different rings rotate at different speeds, so pair spacing at a single
 * phase is not an upper bound. The minimum normalized sun distance is phase
 * invariant and bounds the renderer's safe radius for the whole revolution. */
function pulseCityFitRadiusUpperBound(city: PulseCityLayout): number {
  const sx = city.orbitStretch?.x ?? 1
  const sy = city.orbitStretch?.y ?? 1
  const minSun = Math.min(...city.clusters.map(cluster =>
    Math.hypot((cluster.x - city.centerX) / sx, (cluster.y - city.centerY) / sy) * Math.min(sx, sy)))
  return Math.max(22, minSun * .42)
}

/** Conservative world-space bounds for a planet, its label, and visible moons. */
export function pulseClusterFitExtent(
  cluster: Parameters<typeof cosmicPlanetRadius>[0],
  maxSafeRadius: number
): number {
  const labelWidthUpperBound = Array.from(sectorLabelText(cluster.label)).length * 12
  const neededScreenPx = Math.max(30, labelWidthUpperBound / 2 + PLANET_LABEL_PADDING_PX)
  const neededWorld = Math.ceil(neededScreenPx / (0.96 * PLANET_REFERENCE_ZOOM) / 8) * 8
  const limit = Number.isFinite(maxSafeRadius)
    ? Math.max(22, Math.min(260, Math.floor(maxSafeRadius / 4) * 4)) : 260
  const platformRadius = Math.max(
    Math.min(cosmicPlanetRadius(cluster), limit),
    Math.min(limit, neededWorld)
  )
  const outerPlanet = platformRadius * 1.52 // Reserve the largest possible current-access halo without camera jumps.
  // Use the painter's real orbital offsets and its outward displacement when
  // the planet grows. Include the moon body and its active-file beacon.
  const radii = cluster.modules.map((_, index) => {
    const offset = clusterModuleOffset({ ...cluster, modulePattern: 'orbital' }, index)
    return Math.hypot(offset.x, offset.y)
  })
  const closest = radii.length ? Math.min(...radii) : 0
  const push = closest > 0 ? Math.max(0, platformRadius * 1.04 + 18 - closest) : 0
  const outerMoon = radii.length ? Math.max(...radii) + Math.max(push + 24, 28) : 0
  return Math.max(cluster.radius + 24, outerPlanet + 4, outerMoon)
}

/** Все надписи проходят единый collision admission в экранном пространстве. */
function drawOrbitLabels(
  ctx: CanvasRenderingContext2D, cities: readonly PulseCityLayout[], poses: ReadonlyMap<string, AnimatedPose>,
  staticCityById: ReadonlyMap<string, PulseCityLayout>, camera: PulseCamera, canvas: { readonly width: number; readonly height: number },
  selected: SelectedTarget | null, hovered: SelectedTarget | null, palette: PulsePalette,
  previous: ReadonlyMap<string, OrbitLabelSlot>, variantCache: Map<string, SceneLabelVariant | null>
): Map<string, OrbitLabelSlot> {
  const { width, height } = canvas
  const viewport = { x: 8, y: 8, width: width - 16, height: Math.max(80, height - 52) }
  const maxTextWidth = Math.min(208, viewport.width - 22)
  if (maxTextWidth < 32 || viewport.height < 26) return new Map()
  const dense = cities.reduce((sum, city) => sum + city.clusters.length, 0) > 18 || camera.zoom < .26
  const point = (x: number, y: number) => ({
    x: width / 2 + (x - camera.x) * camera.zoom, y: height / 2 + (y - camera.y) * camera.zoom
  })
  const visible = (x: number, y: number, r: number): boolean =>
    x + r >= 0 && x - r <= width && y + r >= 0 && y - r <= height
  const reserved: LabelBox[] = [], labels: SceneLabel[] = []
  const pinnedLabels: { readonly box: LabelBox; readonly variant: SceneLabelVariant; readonly color: string; readonly active: boolean; readonly opacity: number; readonly emphasized: boolean }[] = []
  const reserve = (x: number, y: number, r: number): void => {
    if (r > 0 && visible(x, y, r)) reserved.push({ x: x - r, y: y - r, width: r * 2, height: r * 2 })
  }
  ctx.textAlign = 'center'; ctx.textBaseline = 'middle'
  function makeVariant(text: string, detail: string, compact: boolean): SceneLabelVariant | null {
    return cachedOrbitLabelVariant(variantCache, text, detail, compact, maxTextWidth, () => {
      const fontSize = compact ? 11 : 12, lineHeight = compact ? 13 : 14
      ctx.font = screenFont(fontSize, 1, 600)
      const measure = (value: string): number => ctx.measureText(value).width
      const limit = Math.min(compact ? 108 : 180, maxTextWidth)
      const lines = compact ? [compactOrbitLabel(text, limit, measure)].filter(Boolean) : wrapPulseLabel(text, limit, measure)
      if (!lines.length) return null
      const nameWidth = Math.max(...lines.map(measure))
      ctx.font = screenFont(10, 1)
      const detailText = !compact && detail ? compactOrbitLabel(detail, maxTextWidth, measure) : ''
      return { lines, detail: detailText, fontSize, lineHeight,
        width: Math.max(nameWidth, detailText ? measure(detailText) : 0) + 22,
        height: lines.length * lineHeight + (detailText ? 12 : 0) + 6 }
    })
  }
  function add(id: string, anchor: { x: number; y: number; radius: number }, outward: { x: number; y: number },
    text: string, detail: string, priority: number, color: string, active: boolean, opacity: number): void {
    const compact = makeVariant(text, '', true)
    const variants = (dense && priority < 4 ? [compact] : [makeVariant(text, detail, false), compact])
      .filter((variant): variant is SceneLabelVariant => variant !== null)
    if (variants.length) labels.push({ candidate: { id, anchor, outward, priority, variants }, variants, color, active, opacity })
  }
  for (const city of cities) {
    const center = point(city.centerX, city.centerY)
    const radius = (city.city.hasQueenCitadel ? stellarBodyRadius(city.queenRadius) : city.queenRadius) * camera.zoom
    reserve(center.x, center.y, Math.max(3, radius))
    if (visible(center.x, center.y, radius)) {
      const queenSelected = selected?.kind === 'queen' && selected.cityId === city.city.id
      const queenHovered = hovered?.kind === 'queen' && hovered.cityId === city.city.id
      const isSingleEva = city.city.hasQueenCitadel && cities.length === 1
      if (!isSingleEva || queenSelected || queenHovered) {
        const queenLabel = isSingleEva ? translate('Ева') : city.city.projectName
        add(`queen:${city.city.id}`, { ...center, radius: Math.max(5, radius) }, { x: 0, y: -1 }, queenLabel, '',
          queenSelected ? 7 : queenHovered ? 6 : 4, palette.working, false, 1)
      }
    }
    for (const agent of city.agents) {
      const position = point(agent.x, agent.y), radius = Math.max(5, 24 * camera.zoom)
      reserve(position.x, position.y, radius)
      const isSelected = selected?.kind === 'agent' && selected.id === agent.id
      const isHovered = hovered?.kind === 'agent' && hovered.id === agent.id
      if (!agentNameVisible(isHovered, isSelected) || !visible(position.x, position.y, radius)) continue
      const agentDetail = agent.topic && agent.topic.trim() !== agent.name.trim() ? agent.topic.trim() : ''
      add(`agent:${agent.id}`, { ...position, radius: Math.max(9, radius) },
        { x: agent.x - city.centerX, y: agent.y - city.centerY }, hiveAgentDisplayName(agent.name), agentDetail,
        isSelected ? 7 : 6, agentColor(agent.role), agent.busy,
        selected?.kind === 'agent' && selected.id !== agent.id ? .36 : 1)
    }
    const safePlanetLimit = pulseCitySafePlanetRadius(staticCityById.get(city.city.id) ?? city)
    for (const cluster of city.clusters) {
      const pose = poses.get(cluster.id)
      if (!pose) continue
      const drawRadius = sectorPlanetDrawRadius(ctx, cluster, camera.zoom, safePlanetLimit)
      const position = point(pose.x, pose.y), radius = Math.max(4, drawRadius * 1.03 * pose.scale * camera.zoom)
      reserve(position.x, position.y, radius)
      if (!visible(position.x, position.y, radius)) continue
      const owns = (target: SelectedTarget | null): boolean =>
        (target?.kind === 'cluster' && target.id === cluster.id) ||
        (target?.kind === 'module' && cluster.modules.some(module => module.id === target.id))
      const isSelected = owns(selected), isHovered = owns(hovered), active = cluster.accessAgentIds.length > 0
      const sectorDisplay = sectorLabelText(cluster.label)
      const innerDiameter = Math.max(0, radius * 1.84)
      const rawWidth = measurePlanetLabelWidth(ctx, sectorDisplay)
      // На рабочем и увеличенном масштабе показываем полное имя фиксированным 12px.
      // При экстремальном отдалении, когда сфера ограничена зазором между орбитами,
      // аккуратно скрываем переполняющий текст, чтобы не наползать на соседние планеты.
      if (innerDiameter < 24) continue
      const displayText = rawWidth <= innerDiameter
        ? sectorDisplay
        : compactOrbitLabel(sectorDisplay, Math.max(12, innerDiameter), (v) => measurePlanetLabelWidth(ctx, v))
      if (!displayText) continue
      const width = measurePlanetLabelWidth(ctx, displayText)
      const box: LabelBox = {
        x: position.x - width / 2 - 4,
        y: position.y - PLANET_LABEL_FONT_PX / 2 - 2,
        width: width + 8,
        height: PLANET_LABEL_FONT_PX + 4
      }
      const textVariant: SceneLabelVariant = {
        lines: [displayText],
        detail: '',
        fontSize: PLANET_LABEL_FONT_PX,
        lineHeight: PLANET_LABEL_FONT_PX,
        width: width + 8,
        height: PLANET_LABEL_FONT_PX + 4
      }
      pinnedLabels.push({
        box,
        variant: textVariant,
        color: districtTint(cluster.accentHue, 1),
        active,
        opacity: selected?.kind === 'agent' && !cluster.accessAgentIds.includes(selected.id) ? .36 : 1,
        emphasized: planetLabelPriority(isSelected, isHovered) >= 6
      })
    }
  }
  const paintLabelPill = (box: LabelBox, variant: SceneLabelVariant, color: string, active: boolean, opacity: number, emphasized: boolean): void => {
    ctx.globalAlpha = opacity
    ctx.save()
    ctx.shadowColor = 'rgba(4, 6, 16, 0.72)'
    ctx.shadowBlur = 8
    ctx.shadowOffsetY = 2
    roundedRectPath(ctx, box.x, box.y, box.width, box.height, 7)
    ctx.fillStyle = palette.label; ctx.fill()
    ctx.restore()
    roundedRectPath(ctx, box.x, box.y, box.width, box.height, 7)
    ctx.strokeStyle = emphasized ? color : active ? `${color}55` : 'rgba(148, 163, 184, 0.24)'
    ctx.lineWidth = emphasized ? 1.2 : .8
    ctx.stroke()
    ctx.beginPath(); ctx.arc(box.x + 7, box.y + 3 + variant.lineHeight / 2, active ? 2.8 : 2.2, 0, Math.PI * 2)
    ctx.fillStyle = color; ctx.fill()
    ctx.font = screenFont(variant.fontSize, 1, 600); ctx.fillStyle = palette.text
    variant.lines.forEach((line, index) =>
      ctx.fillText(line, box.x + box.width / 2 + 5, box.y + 3 + variant.lineHeight * (index + .5)))
    if (variant.detail) {
      ctx.font = screenFont(10, 1); ctx.fillStyle = palette.muted
      ctx.fillText(variant.detail, box.x + box.width / 2 + 5, box.y + 3 + variant.lines.length * variant.lineHeight + 6)
    }
  }
  // Имена планет-секторов рисуются строго по центру своей планеты
  // фиксированным шрифтом, без плашки и без смещения.
  for (const pinned of pinnedLabels) {
    const cx = pinned.box.x + pinned.box.width / 2
    const cy = pinned.box.y + pinned.box.height / 2
    ctx.save()
    ctx.globalAlpha = pinned.opacity
    ctx.font = `600 ${pinned.variant.fontSize}px "Segoe UI", sans-serif`
    ctx.textAlign = 'center'
    ctx.textBaseline = 'middle'
    ctx.lineJoin = 'round'
    ctx.lineWidth = pinned.emphasized ? 4 : 3.4
    ctx.strokeStyle = 'rgba(4, 6, 16, 0.88)'
    ctx.shadowColor = 'rgba(2, 4, 14, 0.9)'
    ctx.shadowBlur = 6
    ctx.strokeText(pinned.variant.lines[0] ?? '', cx, cy)
    ctx.fillStyle = pinned.emphasized ? '#ffffff' : '#f1f5f9'
    ctx.fillText(pinned.variant.lines[0] ?? '', cx, cy)
    ctx.restore()
  }
  const budget = dense ? Math.max(8, Math.min(24, Math.floor(viewport.width * viewport.height / 18_000))) : 32
  const placed = admitOrbitLabels(labels.map(label => label.candidate), viewport, reserved, previous, budget)
  const byId = new Map(labels.map(label => [label.candidate.id, label] as const))
  const next = new Map<string, OrbitLabelSlot>()
  // Лидеры под карточками агентов/Евы, короткие и только по реальному якорю.
  for (const item of placed) {
    const label = byId.get(item.id)
    if (!label) continue
    const { anchor } = label.candidate
    const x = Math.max(item.box.x, Math.min(item.box.x + item.box.width, anchor.x))
    const y = Math.max(item.box.y, Math.min(item.box.y + item.box.height, anchor.y))
    const distance = Math.hypot(x - anchor.x, y - anchor.y)
    ctx.globalAlpha = label.opacity * .78
    if (distance > anchor.radius + 6) {
      const start = anchor.radius / distance
      drawLine(ctx, anchor.x + (x - anchor.x) * start, anchor.y + (y - anchor.y) * start, x, y, palette.line, .9)
    }
  }
  for (const item of placed) {
    const label = byId.get(item.id), variant = label?.variants[item.variant]
    if (!label || !variant) continue
    next.set(item.id, { variant: item.variant, slot: item.slot, priority: label.candidate.priority })
    paintLabelPill(item.box, variant, label.color, label.active, label.opacity, label.candidate.priority >= 6)
  }
  ctx.globalAlpha = 1
  return next
}

/** Keep at most one frame pending; hidden documents never enqueue a frame. */
export function createPulseFrameScheduler(
  render: (now: number) => boolean,
  request: (callback: FrameRequestCallback) => number = callback => requestAnimationFrame(callback),
  cancel: (id: number) => void = id => cancelAnimationFrame(id),
  visible: () => boolean = () => !document.hidden
): { invalidate: () => void; visibilityChanged: () => void; dispose: () => void } {
  let pending: number | null = null
  let disposed = false
  const stop = (): void => {
    if (pending !== null) cancel(pending)
    pending = null
  }
  const invalidate = (): void => {
    if (disposed || pending !== null || !visible()) return
    pending = request(now => {
      pending = null
      if (disposed || !visible()) return
      if (render(now)) invalidate()
    })
  }
  return {
    invalidate,
    visibilityChanged: () => { if (visible()) invalidate(); else stop() },
    dispose: () => { disposed = true; stop() }
  }
}

/** Cosmic motion is independent of task state; reduced motion still advances real journeys. */
export function pulseNeedsContinuousFrames(paused: boolean, reduced: boolean, journeyCount: number): boolean {
  return !reduced || (!paused && journeyCount > 0)
}

/** Project-local presentation identity, never an identity for agents or files.
 * The legacy fallback reuses city-eva across workspaces; prefer the exact
 * workspace path/key over that placeholder or a mutable project display name. */
export function pulseSceneProjectIdentity(
  world: HoneycombWorldState, projectMap: CityIsland | null | undefined, projectName: string | undefined,
  projectPath?: string
): string {
  const city = world.cities.find(item => item.id === world.primaryCityId)
  const path = projectPath?.trim() || city?.projectPath?.trim()
  if (path) return `workspace:${cityWorkspaceKey(path)}`
  const key = projectMap?.workspace_key?.trim()
  if (key) return `workspace:${key}`
  const name = projectName?.trim() || projectMap?.name.trim() || city?.projectName.trim() || ''
  return JSON.stringify(['legacy-project', city?.id ?? world.primaryCityId, name])
}

export function HivePulseScene({
  status,
  world: worldProp,
  projectMap,
  projectName,
  projectPath,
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
  onAgentSelectionChange,
  studioProfile,
  studioCapture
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
    if (projectMap && projectMap.status !== 'unavailable') {
      const cityIndex = next.cities.findIndex((city) => city.id === next.primaryCityId)
      if (cityIndex >= 0 && (projectMap.status === 'ready' || next.cities[cityIndex]!.modules.length === 0)) {
        const cities = [...next.cities]
        cities[cityIndex] = applyCityIslandToHoneycombCity(projectMap, cities[cityIndex]!)
        next = { ...next, cities }
      }
    }
    const projected = addActiveAgentHints(next, activeAgents)
    return activeAgentsOnly ? { ...projected, world: currentDashboardActivity(projected.world, projected.liveIds, activeAgents) } : projected
  }, [worldProp, projectMap, projectName, activeAgents, activeAgentsOnly])

  const sceneIdentity = pulseSceneProjectIdentity(world, projectMap, projectName, projectPath)
  const canRetainEnvelope = hasAvailableWorld && (worldProp !== undefined ||
    (projectMap != null && projectMap.status !== 'unavailable'))
  const [viewportAspect, setViewportAspect] = useState(1)
  const planetEnvelope = useRef<{ identity: string; values: ReadonlyMap<string, number> }>({ identity: '', values: new Map() })
  const layout = useMemo<PulseLayout>(() => buildPulseLayout(world, activeAgentsOnly, overview, true, viewportAspect, true,
    canRetainEnvelope && planetEnvelope.current.identity === sceneIdentity ? planetEnvelope.current.values : undefined
  ), [world, activeAgentsOnly, overview, viewportAspect, canRetainEnvelope, sceneIdentity])
  useEffect(() => {
    // A loading/unavailable pseudo-world neither contributes a floor nor
    // consumes the last confirmed one for the same actual workspace.
    if (canRetainEnvelope) planetEnvelope.current = { identity: sceneIdentity, values: planetAgentEnvelopes(layout) }
  }, [layout, canRetainEnvelope, sceneIdentity])
  const autoFitLayout = overview ? pulseOverviewFitKey(layout) : layout
  const visuals = useMemo(() => ({
    liveIds, approvalIds, outcomes,
    actions: new Map(activeAgents?.map((agent) => [agent.id, agent.currentAction] as const)),
    dispatches: new Map(world.activeDispatches.map((item) => [item.id, item] as const)),
    byAgent: new Map(world.activeDispatches.map((item) => [item.agentId, item] as const)),
    targets: moduleTouches(layout.primary, world.activeDispatches)
  }), [activeAgents, liveIds, world, layout, approvalIds, outcomes])
  const visualRef = useRef(visuals)
  visualRef.current = visuals

  const invalidateFrameRef = useRef<() => void>(() => {})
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
      invalidateFrameRef.current()
    }
    sync()
    const observer = new MutationObserver(sync)
    observer.observe(root, { attributes: true, attributeFilter: ['data-theme', 'data-accent', 'data-reduce-motion', 'style', 'class'] })
    const systemTheme = window.matchMedia?.('(prefers-color-scheme: light)')
    systemTheme?.addEventListener?.('change', sync)
    return () => {
      observer.disconnect()
      systemTheme?.removeEventListener?.('change', sync)
      probe.remove()
    }
  }, [])

  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const cameraRef = useRef({ x: 0, y: 0, zoom: 0.5 })
  const cameraUserAdjustedRef = useRef(false)
  const cameraTarget = useRef<PulseCamera | null>(null)
  const fitted = useRef(false)
  const cameraProjectIdentityRef = useRef(sceneIdentity)
  const sceneIdentityRef = useRef(sceneIdentity)
  const panDragRef = useRef({ active: false, lastX: 0, lastY: 0 })
  const clusterPosesRef = useRef<Map<string, AnimatedPose>>(new Map())
  const agentPosesRef = useRef<Map<string, AnimatedPose>>(new Map())
  const journeysRef = useRef<PulseJourneyState>(createPulseJourneyState())
  const travellingAgentsRef = useRef(new Map<string, { x: number; y: number }>())
  const worldRef = useRef(world)
  const effectiveRef = useRef<PulseLayout | null>(null)
  const layoutRef = useRef(layout)
  const timeScaleRef = useRef(timeScale)
  const onDispatchArrivedRef = useRef(onDispatchArrived)
  const oneShotRef = useRef(oneShotDispatches)
  const hoveredRef = useRef<SelectedTarget | null>(null)
  const selectedRef = useRef<SelectedTarget | null>(null)

  worldRef.current = world
  sceneIdentityRef.current = sceneIdentity
  layoutRef.current = layout
  timeScaleRef.current = timeScale
  onDispatchArrivedRef.current = onDispatchArrived
  oneShotRef.current = oneShotDispatches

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
    return Math.max(Math.min(MIN_CAMERA_ZOOM, cameraRef.current.zoom), Math.min(MAX_CAMERA_ZOOM, value))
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
    const next = fitPulseLayoutCamera(current, width, height, overview ? overviewSceneInsets(width, height) : 64, undefined, overview, overview)
    if (!force && fitted.current && overview && next.zoom >= cameraRef.current.zoom &&
        document.documentElement.dataset['reduceMotion'] !== 'true') {
      cameraTarget.current = next
    } else {
      cameraTarget.current = null
      cameraRef.current = next
    }
    fitted.current = true
    setZoomUi(next.zoom)
    invalidateFrameRef.current()
  }, [overview])

  useEffect(() => {
    if (!canRetainEnvelope || cameraProjectIdentityRef.current === sceneIdentity) return
    cameraProjectIdentityRef.current = sceneIdentity
    cameraUserAdjustedRef.current = false
    setMapSelection(null)
    fitCamera(!overview)
  }, [fitCamera, overview, canRetainEnvelope, sceneIdentity])

  useEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const fitWhenPristine = (): void => {
      if (!cameraUserAdjustedRef.current && canvas.clientWidth > 0 && canvas.clientHeight > 0) {
        const measured = Math.round(Math.max(0.45, Math.min(2.4, canvas.clientWidth / canvas.clientHeight)) * 10) / 10
        setViewportAspect((current) => current === measured ? current : measured)
      }
      // Keep the last camera while a known project's map is temporarily
      // unavailable; the initial fallback may still fit its real visible agents.
      if (canRetainEnvelope || !fitted.current) fitCamera(false)
      invalidateFrameRef.current()
    }
    fitWhenPristine()
    const resizeObserver = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(fitWhenPristine)
    resizeObserver?.observe(canvas)
    window.addEventListener('resize', fitWhenPristine)
    return () => {
      resizeObserver?.disconnect()
      window.removeEventListener('resize', fitWhenPristine)
    }
  }, [fitCamera, autoFitLayout, hasAvailableWorld, canRetainEnvelope, layout.primary.clusters.length])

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
      invalidateFrameRef.current()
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
          if (Math.hypot(worldX - cluster.x, worldY - cluster.y) <= cluster.radius * scale) {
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

    // Bounded rasters, reused for the entire scene lifetime. Only
    // CSS size, device scale or the background theme can invalidate them.
    const cosmicBackdrop = document.createElement('canvas')
    const nebulaVeil = document.createElement('canvas')
    const farStars = document.createElement('canvas')
    const nearStars = document.createElement('canvas')
    const backdropContext = cosmicBackdrop.getContext('2d')
    const nebulaVeilContext = nebulaVeil.getContext('2d')
    const farStarContext = farStars.getContext('2d')
    const nearStarContext = nearStars.getContext('2d')
    const twinkleStars = createTwinkleStars(14)
    let meteorNextAt = 4.5
    let meteor: { x: number; y: number; vx: number; vy: number; age: number; life: number; length: number; color: string } | null = null
    let meteorSeed = 0x91c3e7a5
    const meteorRand = (): number => {
      meteorSeed = (Math.imul(meteorSeed, 1664525) + 1013904223) >>> 0
      return meteorSeed / 4294967296
    }
    let backdropWidth = 0, backdropHeight = 0, backdropDpr = 0
    let backdropBackground = '', backdropEdge = '', cosmicDark = false
    let ambientTime = 0, ambientPanX = 0, ambientPanY = 0
    const planetSprites = new Map<string, readonly HTMLCanvasElement[]>()
    let previousPlanetDetail = new Set<string>()
    const planetRasterFailures = new Set<string>()
    const stellarSprites = new Map<string, HTMLCanvasElement>()
    const stationSprites = new Map<string, HTMLCanvasElement>()
    let moduleMoonMaterial: HTMLCanvasElement | null | undefined
    let previousLabelSlots = new Map<string, OrbitLabelSlot>()
    const labelVariantCache = new Map<string, SceneLabelVariant | null>()
    let previousFlightRoutes: ClusterAccessRoutes | undefined
    const shipVisuals = new Map<string, { pose: SpaceFlightPose; trail: { x: number; y: number; at: number }[]; visible: boolean }>()
    let lastTs: number | null = null
    const heat = new Map<string, { at: number; color: string }>()
    const births = new Map<string, number>()
    const waves = new Map<string, { at: number; point: { x: number; y: number }; color: string; radius: number; durationMs?: number }>()
    let previousLayout: PulseLayout | undefined
    const lastAgents = new Map<string, { x: number; y: number; at: number }>()
    let observed = new Set<string>()
    let previousOutcomes: HiveCitySceneProps['outcomes']
    let previousCity = ''
    let time = 0
    let orbitTime = 0
    const renderFrame = (now: number): boolean => {
      const measure = studioProfile?.active() === true
      const frameStart = measure ? performance.now() : 0
      // A stopped or hidden canvas resumes without replaying unseen time.
      const dtSec = lastTs === null ? 0.001 : Math.min(0.12, Math.max(0.001, (now - lastTs) / 1000))
      lastTs = now
      const currentWorld = worldRef.current
      const baseLayout = layoutRef.current
      const currentScale = timeScaleRef.current
      const paused = currentWorld.paused
      const reduceMotion = document.documentElement.dataset['reduceMotion'] === 'true'
      const animateActivity = !paused && !reduceMotion
      const settleImmediately = reduceMotion
      time += dtSec * 1000
      // Celestial motion has its own clock. Task pauses and provider limits do
      // not freeze the map; reduced motion freezes this clock at its current phase.
      orbitTime = advanceCosmicTime(orbitTime, dtSec, !reduceMotion)
      const visual = visualRef.current
      const focus = selectedRef.current?.kind === 'agent' ? selectedRef.current.id : null
      const alphaFor = (id: string): number => focus && id !== focus ? 0.22 : 1
      const renderedCityIdentity = JSON.stringify([sceneIdentityRef.current, currentWorld.primaryCityId])
      if (previousCity !== renderedCityIdentity) {
        previousCity = renderedCityIdentity
        clusterPosesRef.current.clear()
        agentPosesRef.current.clear()
        previousPlanetDetail.clear()
        planetRasterFailures.clear()
        lastAgents.clear()
        previousLabelSlots.clear()
        labelVariantCache.clear()
        previousFlightRoutes = undefined
        shipVisuals.clear()
        travellingAgentsRef.current.clear()
        observed = new Set(visual.outcomes?.map((event) => event.id))
        births.clear()
        heat.clear()
        waves.clear()
        previousLayout = undefined
      }
      // The whole stable constellation follows a slow orbit around the sun.
      // Moon motion is independent of task events; reduced motion freezes both.
      const orbitPhase = (orbitTime / 60000) * Math.PI * 2
      const agentPhase = (orbitTime / 48000) * Math.PI * 2
      const turnCity = (city: PulseCityLayout): PulseCityLayout =>
        rotatePulseAgents(rotateCosmicSectors(city, orbitPhase), agentPhase)
      const currentLayout = { ...baseLayout, primary: turnCity(baseLayout.primary), secondary: baseLayout.secondary.map(turnCity) }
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
      if (baseLayout !== previousLayout) {
        const ids = new Set(currentLayout.primary.city.modules.map((m) => m.id))
        for (const id of births.keys()) if (!ids.has(id)) births.delete(id)
        for (const id of ids) if (!births.has(id)) births.set(id, previousLayout && animateActivity ? time : -1000)
        previousLayout = baseLayout
      }

      // Плавная анимация: миграция кластеров и перестановка агентов.
      const poses = clusterPosesRef.current
      const agentPoses = agentPosesRef.current
      const allBase = [currentLayout.primary, ...currentLayout.secondary]
      const currentClusterIds = new Set<string>(), currentAgentIds = new Set<string>()
      for (const cityLayout of allBase) {
        for (const cluster of cityLayout.clusters) {
          currentClusterIds.add(cluster.id)
          const existing = poses.get(cluster.id)
          if (!existing) {
            poses.set(cluster.id, { x: cluster.x, y: cluster.y, scale: 1 })
          } else {
            const lerp = settleImmediately ? 1 : 1 - Math.exp(-dtSec * 3.2)
            existing.x += (cluster.x - existing.x) * lerp
            existing.y += (cluster.y - existing.y) * lerp
            existing.scale += (1 - existing.scale) * lerp
          }
        }
        for (const agent of cityLayout.agents) {
          currentAgentIds.add(agent.id)
          const existing = agentPoses.get(agent.id)
          if (!existing) {
            agentPoses.set(agent.id, { x: agent.x, y: agent.y, scale: 1 })
          } else {
            const lerp = settleImmediately ? 1 : 1 - Math.exp(-dtSec * 3.2)
            const stretch = cityLayout.orbitStretch
            if (cityLayout.agentOrbits && stretch) {
              const next = easeCosmicAgentPosition(existing, agent, cityLayout.centerX, cityLayout.centerY, stretch.x, stretch.y, lerp)
              existing.x = next.x
              existing.y = next.y
            } else {
              existing.x += (agent.x - existing.x) * lerp
              existing.y += (agent.y - existing.y) * lerp
            }
          }
        }
      }
      for (const id of poses.keys()) {
        if (!currentClusterIds.has(id)) poses.delete(id)
      }
      for (const id of agentPoses.keys()) {
        if (!currentAgentIds.has(id)) agentPoses.delete(id)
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
          const moonPhase = orbitTime / 5600
          return { ...cluster, x: pose?.x ?? cluster.x, y: pose?.y ?? cluster.y,
            modulePattern: 'orbital' as const, moduleRotation: cluster.moduleRotation + moonPhase }
        })
      })

      const effectivePrimary = withPoses(currentLayout.primary)
      const effectiveSecondary = currentLayout.secondary.map(withPoses)
      effectiveRef.current = { primary: effectivePrimary, secondary: effectiveSecondary }
      const poseEnd = measure ? performance.now() : 0

      // Direct visual beams follow the current animated endpoints. No orbital
      // alignment, obstacle search, or delayed start is necessary for information.
      const allEffectiveCities = [effectivePrimary, ...effectiveSecondary]
      const byDispatch = new Map<string, readonly { x: number; y: number }[]>()
      const byAgent = new Map<string, readonly { x: number; y: number }[]>()
      for (const cityLayout of currentWorld.activeDispatches.length === 0 || paused ? [] : allEffectiveCities) {
        const bundle = buildCosmicFlightRoutes(currentWorld, cityLayout, previousFlightRoutes)
        for (const [id, path] of bundle.byDispatch) byDispatch.set(id, path)
        for (const [id, path] of bundle.byAgent) byAgent.set(id, path)
      }
      const activeRoutes: ClusterAccessRoutes = { byDispatch, byAgent, spaceSpeed: 360 }
      previousFlightRoutes = activeRoutes
      const routeEnd = measure ? performance.now() : 0
      const journeyState = journeysRef.current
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
          canAdvanceLeg: (journey) => {
            const ship = shipVisuals.get(journey.dispatchId)
            return spaceFlightReachedLeg(journey, ship?.visible ? ship.pose : undefined)
          }
        }
      )
      if (!animateActivity || (overview && currentWorld.activeDispatches.length === 0)) waves.clear()
      if (paused || (overview && currentWorld.activeDispatches.length === 0)) {
        heat.clear()
        shipVisuals.clear()
        travellingAgentsRef.current.clear()
      }
      for (const id of arrivals) {
        const item = visual.dispatches.get(id)
        const dock = shipVisuals.get(id)?.pose
        if (animateActivity && item && dock) {
          waves.set(id, { at: time, color: pulseColor(item, agentColor(item.role)), point: dock, radius: 8, durationMs: 380 })
        }
        // Новый показ того же dispatch на стенде начинается у отправителя:
        // не тянем старый корабль и его хвост через пустое пространство назад.
        shipVisuals.delete(id)
      }
      for (const [id, moduleId] of visual.targets) {
        if (journeyState.journeys.has(id) || arrivals.includes(id)) {
          heat.set(moduleId, { at: time, color: pulseColor(visual.dispatches.get(id), '#ac9bff') })
        }
      }
      const activeModules = overview ? new Set(visual.targets.values()) : null
      for (const [id, touch] of heat) if ((activeModules && !activeModules.has(id)) || !heatOpacity(time - touch.at)) heat.delete(id)
      if (reduceMotion && journeyState.journeys.size === 0) heat.clear()
      const journeyEnd = measure ? performance.now() : 0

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
      if (width !== backdropWidth || height !== backdropHeight || dpr !== backdropDpr ||
          palette.background !== backdropBackground || palette.edge !== backdropEdge) {
        backdropWidth = width; backdropHeight = height; backdropDpr = dpr
        backdropBackground = palette.background; backdropEdge = palette.edge
        planetRasterFailures.clear()
        cosmicDark = Number.parseInt(palette.background.slice(1, 3), 16) < 100
        const margin = cosmicDark ? COSMIC_OVERSCAN : 0
        const textureWidth = width + margin * 2, textureHeight = height + margin * 2
        // At most 3.8M cached pixels total, including on high-DPI displays.
        const rasterize = (layer: HTMLCanvasElement, material: CanvasRenderingContext2D | null,
          budget: number, paint: (context: CanvasRenderingContext2D) => void): void => {
          if (!material) return
          const size = cosmicTextureSize(textureWidth, textureHeight, dpr, budget)
          layer.width = size.width
          layer.height = size.height
          material.scale(size.width / textureWidth, size.height / textureHeight)
          paint(material)
        }
        rasterize(cosmicBackdrop, backdropContext, 1000000,
          material => paintCosmicBackdrop(material, textureWidth, textureHeight, palette))
        if (cosmicDark) {
          rasterize(nebulaVeil, nebulaVeilContext, 360000,
            material => paintNebulaVeil(material, textureWidth, textureHeight))
          rasterize(farStars, farStarContext, 1400000,
            material => paintCosmicStars(material, textureWidth, textureHeight, 'far'))
          rasterize(nearStars, nearStarContext, 1400000,
            material => paintCosmicStars(material, textureWidth, textureHeight, 'near'))
        } else {
          // Light theme keeps its original quiet background and releases star textures.
          nebulaVeil.width = nebulaVeil.height = farStars.width = farStars.height = nearStars.width = nearStars.height = 1
        }
      }

      ctx.clearRect(0, 0, width, height)
      // Screen-space decoration only: the camera/world transform, hit tests,
      // orbital geometry, labels and real dispatch timing below are untouched.
      ambientTime = advanceCosmicTime(ambientTime, dtSec, !reduceMotion)
      if (animateActivity) {
        const camera = cameraRef.current
        const ease = 1 - Math.exp(-dtSec * 2)
        ambientPanX += (Math.tanh(camera.x / 480) - ambientPanX) * ease
        ambientPanY += (Math.tanh(camera.y / 480) - ambientPanY) * ease
      }
      const margin = cosmicDark ? COSMIC_OVERSCAN : 0
      const textureWidth = width + margin * 2, textureHeight = height + margin * 2
      if (backdropContext) {
        ctx.drawImage(cosmicBackdrop,
          -margin + (cosmicDark ? cosmicLayerShift('nebula', 'x', ambientTime, ambientPanX) : 0),
          -margin + (cosmicDark ? cosmicLayerShift('nebula', 'y', ambientTime, ambientPanY) : 0),
          textureWidth, textureHeight)
      } else {
        ctx.fillStyle = palette.background
        ctx.fillRect(0, 0, width, height)
      }
      if (cosmicDark && nebulaVeilContext) {
        // Живая неповторяющаяся интерференция: второй слой туманности медленно
        // дрейфует и дышит по несоизмеримым частотам (Лиссажу), 1 drawImage на кадр.
        const tSec = ambientTime / 1000
        const driftX = Math.sin(tSec * 0.043) * 44 + Math.cos(tSec * 0.019) * 26
        const driftY = Math.cos(tSec * 0.037) * 32 + Math.sin(tSec * 0.013) * 22
        const breath = 0.24 + 0.10 * Math.sin(tSec * 0.17) + 0.06 * Math.cos(tSec * 0.29)
        const rot = Math.sin(tSec * 0.023) * 0.065 + Math.cos(tSec * 0.011) * 0.04
        const scale = 1.12 + 0.05 * Math.sin(tSec * 0.051)
        ctx.save()
        ctx.globalCompositeOperation = 'lighter'
        ctx.globalAlpha = breath
        ctx.translate(width / 2 + driftX, height / 2 + driftY)
        ctx.rotate(rot)
        ctx.scale(scale, scale)
        ctx.drawImage(nebulaVeil, -textureWidth / 2, -textureHeight / 2, textureWidth, textureHeight)
        ctx.restore()

        // Два огромных мягких световых очага, медленно перетекающих за туманностью.
        const haloBlue = getGlowSprite('#4e9eff')
        const haloWarm = getGlowSprite('#d475ff')
        if (haloBlue || haloWarm) {
          const span = Math.max(width, height)
          ctx.save()
          ctx.globalCompositeOperation = 'lighter'
          if (haloBlue) {
            const bx = width * (0.5 + 0.34 * Math.sin(tSec * 0.047 + 0.8))
            const by = height * (0.5 + 0.28 * Math.cos(tSec * 0.031))
            const br = span * (0.38 + 0.06 * Math.sin(tSec * 0.089))
            ctx.globalAlpha = 0.08 + 0.03 * Math.sin(tSec * 0.13)
            ctx.drawImage(haloBlue, bx - br, by - br, br * 2, br * 2)
          }
          if (haloWarm) {
            const wx = width * (0.5 + 0.32 * Math.cos(tSec * 0.041 + 2.1))
            const wy = height * (0.5 + 0.26 * Math.sin(tSec * 0.029 + 1.4))
            const wr = span * (0.34 + 0.05 * Math.cos(tSec * 0.073))
            ctx.globalAlpha = 0.07 + 0.03 * Math.cos(tSec * 0.11)
            ctx.drawImage(haloWarm, wx - wr, wy - wr, wr * 2, wr * 2)
          }
          ctx.restore()
        }
      }
      if (cosmicDark && farStarContext) {
        ctx.drawImage(farStars, -margin + cosmicLayerShift('far', 'x', ambientTime, ambientPanX),
          -margin + cosmicLayerShift('far', 'y', ambientTime, ambientPanY), textureWidth, textureHeight)
      }
      if (cosmicDark && nearStarContext) {
        ctx.drawImage(nearStars, -margin + cosmicLayerShift('near', 'x', ambientTime, ambientPanX),
          -margin + cosmicLayerShift('near', 'y', ambientTime, ambientPanY), textureWidth, textureHeight)
      }
      if (cosmicDark && animateActivity) {
        const tSec = ambientTime / 1000
        // Мягкое живое мерцание ярких неподвижных звёзд (без летающих частиц).
        const farShiftX = cosmicLayerShift('far', 'x', ambientTime, ambientPanX)
        const farShiftY = cosmicLayerShift('far', 'y', ambientTime, ambientPanY)
        ctx.save()
        ctx.globalCompositeOperation = 'lighter'
        for (const star of twinkleStars) {
          const pulse = Math.pow(Math.max(0, 0.5 + 0.35 * Math.sin(tSec * star.freqA + star.phaseA) + 0.25 * Math.sin(tSec * star.freqB + star.phaseB)), 1.6)
          if (pulse < 0.06) continue
          const sprite = getGlowSprite(star.color)
          if (!sprite) continue
          const sx = star.u * width + farShiftX * 0.6
          const sy = star.v * height + farShiftY * 0.6
          const r = star.radius * (0.7 + pulse * 0.65)
          ctx.globalAlpha = pulse * 0.52
          ctx.drawImage(sprite, sx - r, sy - r, r * 2, r * 2)
        }
        ctx.restore()

        // Редкий одиночный световой росчерк (метеор) через глубокий фон.
        if (!meteor && tSec >= meteorNextAt) {
          const angle = 0.28 + meteorRand() * 0.72
          const speed = 420 + meteorRand() * 260
          const fromRight = meteorRand() > 0.55
          const startX = fromRight ? width * (0.35 + meteorRand() * 0.62) : width * (0.04 + meteorRand() * 0.62)
          const startY = height * (0.02 + meteorRand() * 0.48)
          const dirX = (fromRight ? -1 : 1) * Math.cos(angle)
          const dirY = Math.sin(angle)
          meteor = {
            x: startX, y: startY, vx: dirX * speed, vy: dirY * speed,
            age: 0, life: 0.72 + meteorRand() * 0.55,
            length: 78 + meteorRand() * 72,
            color: meteorRand() > 0.4 ? '#cfe4ff' : '#ffe6bd'
          }
          meteorNextAt = tSec + 5.5 + meteorRand() * 6.5
        }
        if (meteor) {
          meteor.age += dtSec
          if (meteor.age >= meteor.life) {
            meteor = null
          } else {
            const p = meteor.age / meteor.life
            const headX = meteor.x + meteor.vx * meteor.age
            const headY = meteor.y + meteor.vy * meteor.age
            const norm = Math.hypot(meteor.vx, meteor.vy) || 1
            const tailX = headX - (meteor.vx / norm) * meteor.length * (0.6 + p * 0.4)
            const tailY = headY - (meteor.vy / norm) * meteor.length * (0.6 + p * 0.4)
            const fade = Math.sin(p * Math.PI)
            ctx.save()
            ctx.globalCompositeOperation = 'lighter'
            ctx.globalAlpha = fade * 0.68
            const grad = ctx.createLinearGradient(tailX, tailY, headX, headY)
            grad.addColorStop(0, 'transparent')
            grad.addColorStop(0.75, meteor.color)
            grad.addColorStop(1, '#ffffff')
            ctx.strokeStyle = grad
            ctx.lineWidth = 1.6
            ctx.lineCap = 'round'
            ctx.beginPath()
            ctx.moveTo(tailX, tailY)
            ctx.lineTo(headX, headY)
            ctx.stroke()
            const tip = getGlowSprite(meteor.color)
            if (tip) {
              ctx.globalAlpha = fade * 0.55
              ctx.drawImage(tip, headX - 8, headY - 8, 16, 16)
            }
            ctx.restore()
          }
        }
      }
      const cam = cameraRef.current
      if (cameraUserAdjustedRef.current) cameraTarget.current = null
      const target = cameraTarget.current
      if (target) {
        const factor = settleImmediately ? 1 : 1 - Math.exp(-dtSec * 6)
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
        const safeZoom = limitPulseCameraToPaths(cam, width, height, paths, overviewScenePadding(width, height))
        if (safeZoom < cam.zoom - .002) {
          cam.zoom = Math.min(cam.zoom, safeZoom)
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

      // Ключ кеша не зависит от радиуса/зума: планета растрируется один раз
      // в стабильном высоком разрешении и плавно масштабируется drawImage (0 морганий).
      const planetKeyFor = (id: string, _radius: number, hue: number): string =>
        `${id}:${hue}:${palette.background}:${dpr}`
      const candidates: PlanetDetailCandidate[] = []
      const planetMaterials = new Map<string, { id: string; radius: number; hue: number; pixels: number; visible: boolean }>()
      const selectedDetail = selectedRef.current
      const hoveredDetail = hoveredRef.current
      const staticCityById = new Map([baseLayout.primary, ...baseLayout.secondary].map(c => [c.city.id, c] as const))
      for (const cityLayout of allCities) {
        const staticCity = staticCityById.get(cityLayout.city.id) ?? cityLayout
        const safePlanetLimit = pulseCitySafePlanetRadius(staticCity)
        for (const cluster of cityLayout.clusters) {
          const pose = poses.get(cluster.id)
          if (!pose) continue
          const radius = sectorPlanetDrawRadius(ctx, cluster, cam.zoom, safePlanetLimit)
          const key = planetKeyFor(cluster.id, radius, cluster.accentHue)
          const extent = radius * 1.12
          const pixels = Math.min(512, Math.max(256, Math.ceil(280 * dpr)))
          const includes = (target: SelectedTarget | null): boolean =>
            (target?.kind === 'cluster' && target.id === cluster.id) ||
            (target?.kind === 'module' && cluster.modules.some(module => module.id === target.id))
          const x = (pose.x - cam.x) * cam.zoom + width / 2
          const y = (pose.y - cam.y) * cam.zoom + height / 2
          const projectedRadius = planetBodyRadius(radius) * pose.scale * cam.zoom
          const projectedExtent = extent * pose.scale * cam.zoom
          const visible = x + projectedExtent >= 0 && x - projectedExtent <= width &&
            y + projectedExtent >= 0 && y - projectedExtent <= height
          candidates.push({ key, x, y, projectedRadius, spritePixels: pixels * pixels * 4,
            priority: includes(selectedDetail) ? 2 : includes(hoveredDetail) ? 1 : 0 })
          planetMaterials.set(key, { id: cluster.id, radius, hue: cluster.accentHue, pixels, visible })
        }
      }
      const rankedDetails = selectPlanetDetail(candidates, previousPlanetDetail, width, height)
      const activeDetails = new Set(rankedDetails)
      previousPlanetDetail = activeDetails
      for (const key of planetRasterFailures) if (!activeDetails.has(key)) planetRasterFailures.delete(key)
      // Не более двух новых многослойных спрайтов на кадр. Прогреваем именно
      // приоритетный набор; никакой асинхронной фоновой очереди не создаём.
      const warmup = planPlanetWarmup(rankedDetails, key => planetSprites.has(key) || !planetMaterials.get(key)?.visible, planetRasterFailures)
      const layers = ['base', 'surface', 'shade', 'front'] as const
      for (const key of warmup.keys) {
        const item = planetMaterials.get(key)
        if (!item) continue
        const sprites: HTMLCanvasElement[] = []
        const extent = item.radius * 1.12
        for (const layer of layers) {
          const sprite = document.createElement('canvas')
          sprite.width = sprite.height = item.pixels
          const spriteCtx = sprite.getContext('2d')
          if (!spriteCtx) break
          spriteCtx.translate(item.pixels / 2, item.pixels / 2)
          spriteCtx.scale(item.pixels / (extent * 2), item.pixels / (extent * 2))
          drawDistrictPlatform(spriteCtx, item.radius, item.hue, palette, item.id, layer)
          sprites.push(sprite)
        }
        if (sprites.length !== layers.length || !rememberBoundedPlanetSprite(
          planetSprites, key, sprites, activeDetails, surfaces => surfaces.reduce((sum, surface) => sum + surface.width * surface.height, 0)
        )) planetRasterFailures.add(key)
      }

      // The guide geometry is derived from the invariant orbit radii, never
      // from the changing extrema of the moving planets and agent ships.
      for (const cityLayout of allCities) {
        if (!cityLayout.cityBlocks || !cityLayout.orbitStretch) continue
        ctx.save()
        const { x: sx, y: sy } = cityLayout.orbitStretch
        ctx.translate(cityLayout.centerX, cityLayout.centerY)
        const orbitRadii = (nodes: readonly { x: number; y: number }[]): number[] => {
          const radii = nodes.map(node => Math.hypot((node.x - cityLayout.centerX) / sx, (node.y - cityLayout.centerY) / sy))
          // Small easing differences must not create additional fictitious orbital rings.
          return radii.sort((a, b) => a - b).filter((value, index, list) => index === 0 || value - list[index - 1]! > 9)
        }
        // Use the stable, non-animated layout as the authoritative radius source.
        const initial = [baseLayout.primary, ...baseLayout.secondary].find(city => city.city.id === cityLayout.city.id) ?? cityLayout
        const strokeOrbit = (radial: number, color: string, dashed = false): void => {
          ctx.beginPath()
          ctx.ellipse(0, 0, radial * sx, radial * sy, 0, 0, Math.PI * 2)
          ctx.strokeStyle = color
          ctx.lineWidth = 1.35
          ctx.stroke()
          if (dashed) {
            ctx.save()
            ctx.setLineDash([3, 16])
            ctx.lineDashOffset = animateActivity ? -(ambientTime / 1000) * 14 : 0
            ctx.strokeStyle = color
            ctx.globalAlpha *= 0.55
            ctx.lineWidth = 1.8
            ctx.stroke()
            ctx.restore()
          }
        }
        const clusterOrbits = orbitRadii(initial.clusters)
        const maxOrbit = clusterOrbits[clusterOrbits.length - 1] ?? 0
        if (maxOrbit > 0) {
          ctx.save()
          for (let axis = 0; axis < 4; axis += 1) {
            const angle = (axis * Math.PI) / 4
            const rx = Math.cos(angle) * maxOrbit * sx * 1.06
            const ry = Math.sin(angle) * maxOrbit * sy * 1.06
            const axisGrad = ctx.createLinearGradient(-rx, -ry, rx, ry)
            axisGrad.addColorStop(0, 'transparent')
            axisGrad.addColorStop(0.25, palette.accent + '18')
            axisGrad.addColorStop(0.5, palette.accent + '28')
            axisGrad.addColorStop(0.75, palette.accent + '18')
            axisGrad.addColorStop(1, 'transparent')
            ctx.beginPath()
            ctx.moveTo(-rx, -ry)
            ctx.lineTo(rx, ry)
            ctx.strokeStyle = axisGrad
            ctx.lineWidth = 0.85
            ctx.stroke()
          }
          ctx.restore()
        }
        if (initial.agentOrbits) {
          for (const orbit of initial.agentOrbits) strokeOrbit(orbit.radius, agentColor(orbit.role) + '66')
        } else {
          for (const radial of orbitRadii(initial.agents)) strokeOrbit(radial, palette.accent + '4a')
        }
        for (const radial of clusterOrbits) strokeOrbit(radial, palette.accent + '88', true)

        // Астрометрические засечки на внешней орбите (ощущение высокоточной звёздной карты).
        if (maxOrbit > 0) {
          ctx.save()
          ctx.strokeStyle = palette.accent + '42'
          for (let tick = 0; tick < 24; tick += 1) {
            const angle = (tick * Math.PI * 2) / 24
            const major = tick % 6 === 0
            const inner = maxOrbit * (major ? 0.96 : 0.98)
            const outer = maxOrbit * (major ? 1.04 : 1.02)
            ctx.lineWidth = major ? 1.4 : 0.85
            ctx.beginPath()
            ctx.moveTo(Math.cos(angle) * inner * sx, Math.sin(angle) * inner * sy)
            ctx.lineTo(Math.cos(angle) * outer * sx, Math.sin(angle) * outer * sy)
            ctx.stroke()
          }
          ctx.restore()
        }

        // Мягкий орбитальный световой шлейф (wake) позади каждой планеты вдоль её орбиты.
        if (cosmicDark) {
          ctx.save()
          ctx.globalCompositeOperation = 'lighter'
          ctx.lineCap = 'round'
          for (const cluster of cityLayout.clusters) {
            const pose = poses.get(cluster.id)
            if (!pose) continue
            const dx = (pose.x - cityLayout.centerX) / sx
            const dy = (pose.y - cityLayout.centerY) / sy
            const radial = Math.hypot(dx, dy)
            if (radial < 12) continue
            const headAngle = Math.atan2(dy, dx)
            for (let seg = 0; seg < 4; seg += 1) {
              const a0 = headAngle - (seg + 1) * 0.085
              const a1 = headAngle - seg * 0.085
              ctx.beginPath()
              ctx.ellipse(0, 0, radial * sx, radial * sy, 0, a0, a1)
              ctx.strokeStyle = districtTint(cluster.accentHue, 0.24 * (1 - seg / 4))
              ctx.lineWidth = 2.6 - seg * 0.45
              ctx.stroke()
            }
          }
          ctx.restore()
        }
        ctx.restore()
      }
      for (const cityLayout of allCities) drawSectorConnections(ctx, cityLayout, poses, hoveredRef.current, selectedRef.current, palette)
      const activeTraffic = currentWorld.activeDispatches.length
      // Линии «королева ↔ агент».
      for (const cityLayout of allCities) {
        for (const agent of cityLayout.agents) {
          const busy = agent.busy
          ctx.globalAlpha = dim * alphaFor(agent.id)
          const base = agentColor(agent.role)
          const selected = selectedRef.current?.kind === 'agent' && selectedRef.current.id === agent.id
          if (selected) {
            drawLine(ctx, cityLayout.centerX, cityLayout.centerY, agent.x, agent.y, base + '26', 5)
          }
          // The orbit itself conveys membership; only focused or working links
          // need a visible spoke. Real dispatches are drawn below.
          if (agentHomeLinkVisible(overview, selected, busy)) {
            if (!selected) {
              drawLine(ctx, cityLayout.centerX, cityLayout.centerY, agent.x, agent.y, base + '26', 3.5)
            }
            drawLine(ctx, cityLayout.centerX, cityLayout.centerY, agent.x, agent.y,
              selected ? palette.accent : base + '8a', selected ? 2.3 : 1.4)
          }
        }

      }

      // Quiet overview guides from real pending and rendered dispatches share
      // one stroke layer. A shared segment must not turn into a neon highway.
      const quietGuides: (readonly { x: number; y: number }[])[] = []
      // No by-agent fallback: parallel requests can target different modules.
      for (const { dispatch, path } of pendingFileGuides(
        paused ? [] : currentWorld.activeDispatches, activeRoutes, journeyState.journeys, journeyState.completed
      )) {
        const agent = allCities.find(city => city.city.id === dispatch.cityId)?.agents.find(a => a.id === dispatch.agentId)
        if (!agent) continue
        const presentation = pulsePathPresentation(overview, focus === agent.id, reduceMotion, activeTraffic)
        if (presentation === 'trail') continue
        if (presentation === 'guide') { quietGuides.push(path); continue }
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
      const journeyColor = (journey: { dispatchId: string; role: string }): string =>
        pulseColor(visual.dispatches.get(journey.dispatchId), agentColor(journey.role))
      // Separate visible spacecraft at crossings/docks, without altering backend events.
      const guideEnd = measure ? performance.now() : 0
      const flightObstacles = allCities.flatMap(spaceFlightObstacles)
      const occupiedShips: { x: number; y: number }[] = []
      const visibleShips = new Map<string, SpaceFlightPose>()
      const shipRadius = Math.max(5, Math.min(8, 4 / cam.zoom))
      for (const id of shipVisuals.keys()) if (!journeys.has(id)) shipVisuals.delete(id)
      for (const journey of [...journeys.values()].sort((a, b) => a.dispatchId.localeCompare(b.dispatchId))) {
        const previous = shipVisuals.get(journey.dispatchId)
        const blocked = !activeRoutes.byDispatch.get(journey.dispatchId)?.length
        // Первый кадр корабля всегда у реального отправителя, даже если
        // порт был занят или прошёл длинный кадр при ускорении стенда.
        if (!previous && !blocked) {
          journey.legIndex = 0
          journey.legElapsedSec = 0
        }
        const desired = blocked ? previous?.pose : journeyPulsePose(journey)
        if (!desired) continue
        const leg = journey.legs[journey.legIndex]
        const docking = !previous || (!!leg && journey.legElapsedSec >= leg.durationSec - .001)
        const point = smoothSpaceFlight(desired, reduceMotion ? undefined : previous?.pose, dtSec, shipRadius,
          flightObstacles, occupiedShips, currentScale, docking)
        // Если движущееся тело затеняет корабль, удерживаем его прежнее
        // положение вместо телепортации на произвольную часть нового пути.
        if (!point) {
          if (previous) { previous.visible = false; previous.trail.length = 0 }
          continue
        }
        const trail = previous?.trail ?? []
        const last = trail[trail.length - 1]
        if (!last || Math.hypot(point.x - last.x, point.y - last.y) >= 1.5) trail.push({ x: point.x, y: point.y, at: time })
        while (trail.length > 32 || (trail.length > 1 && time - trail[0]!.at > 200)) trail.shift()
        shipVisuals.set(journey.dispatchId, { pose: point, trail, visible: true })
        visibleShips.set(journey.dispatchId, point)
        occupiedShips.push(point)
        if (journey.pulseKind === 'file_access' && !travelling.has(journey.agentId)) travelling.set(journey.agentId, point)
      }
      const placementEnd = measure ? performance.now() : 0
      for (const journey of journeys.values()) {
        if (!activeRoutes.byDispatch.get(journey.dispatchId)?.length) continue
        if (pulsePathPresentation(overview, focus === journey.agentId, reduceMotion, activeTraffic) === 'guide') {
          quietGuides.push(journey.path)
        }
      }
      if (quietGuides.length) {
        ctx.save()
        ctx.globalAlpha = dim * (focus ? 0.22 : 1)
        ctx.beginPath()
        for (const { from, to } of uniqueGuideSegments(quietGuides)) {
          ctx.moveTo(from.x, from.y)
          ctx.lineTo(to.x, to.y)
        }
        ctx.strokeStyle = palette.accent + '52'
        ctx.lineWidth = 1.45
        ctx.lineCap = 'round'
        ctx.lineJoin = 'round'
        ctx.stroke()
        ctx.restore()
      }
      for (const journey of journeys.values()) {
        ctx.globalAlpha = dim * alphaFor(journey.agentId)
        // Статичная линия соединения: весь путь направления «туда».
        const presentation = pulsePathPresentation(overview, focus === journey.agentId, reduceMotion, activeTraffic)
        if (journey.path.length >= 2 && presentation === 'full') {
          ctx.beginPath()
          ctx.moveTo(journey.path[0]!.x, journey.path[0]!.y)
          for (let i = 1; i < journey.path.length; i += 1) {
            ctx.lineTo(journey.path[i]!.x, journey.path[i]!.y)
          }
          ctx.save()
          const color = journeyColor(journey)
          const emphasize = focus === journey.agentId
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
          ctx.strokeStyle = color + (emphasize ? 'e0' : '66')
          ctx.lineWidth = emphasize ? 1.5 : 1.25
          ctx.stroke()
          ctx.restore()
        }
        const line = journeyActiveLine(journey)
        if (line && presentation === 'full') {
          drawLine(ctx, line.x1, line.y1, line.x2, line.y2, `${journeyColor(journey)}${focus === journey.agentId ? 'ac' : '65'}`, focus === journey.agentId ? 2.4 : 1.6)
        }
      }
      ctx.globalAlpha = dim
      for (const [key, wave] of waves) {
        const t = (time - wave.at) / (wave.durationMs ?? 950)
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
          // The station matches its role orbit; activity is a separate halo/status.
          const roleColor = agentColor(agent.role)
          const color = activityColor(state, roleColor)
          const opacity = dim * alphaFor(agent.id)
          ctx.globalAlpha = opacity * (state === 'idle' ? 0.45 : state === 'wait' ? 0.72 : 1)
          if (agent.busy && state !== 'wait') {
            const glowSprite = getGlowSprite(color)
            if (glowSprite) {
              ctx.save()
              ctx.globalCompositeOperation = 'lighter'
              ctx.globalAlpha = opacity * 0.36
              ctx.drawImage(glowSprite, agent.x - 42, agent.y - 42, 84, 84)
              ctx.restore()
            }
          }
          // Кешированный механический корпус вращается отдельно от читаемого индикатора.
          const materialKey = `${agent.role}:${roleColor}`
          let station = getCosmicSprite(stationSprites, materialKey)
          if (!station) {
            const sprite = document.createElement('canvas')
            sprite.width = sprite.height = 192
            const material = sprite.getContext('2d')
            if (material) {
              material.translate(96, 96); material.scale(4, 4)
              paintAgentStation(material, roleColor, agent.role)
              rememberCosmicSprite(stationSprites, materialKey, sprite, 48)
              station = sprite
            }
          }
          ctx.save(); ctx.translate(agent.x, agent.y)
          ctx.rotate(orbitTime / 11000 + agent.angle)
          if (station) ctx.drawImage(station, -24, -24, 48, 48)
          else paintAgentStation(ctx, roleColor, agent.role)
          ctx.restore()
          if (state === 'work' || state === 'idle') {
            ctx.beginPath(); ctx.arc(agent.x, agent.y, 3.2, 0, Math.PI * 2)
            ctx.fillStyle = state === 'work' ? color : palette.text
            ctx.fill()
          } else {
            drawActivity(ctx, agent, state, color, animateActivity ? time : 0)
          }

          if (agent.busy && state !== 'idle' && state !== 'wait' && state !== 'done' && state !== 'error') {
            const angle = animateActivity ? time * Math.PI / 2400 : 0
            const ring = Math.max(20, Math.min(30, 10 / cam.zoom))
            ctx.strokeStyle = color + 'b8'
            ctx.lineWidth = 1.2
            if (animateActivity) {
              const t = (time % 3600) / 3600
              ctx.beginPath()
              ctx.arc(agent.x, agent.y, ring * (1 + t * 0.35), 0, Math.PI * 2)
              ctx.globalAlpha = opacity * (1 - t) ** 2 * 0.34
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
            ctx.strokeStyle = color + (state === 'wait' ? '86' : 'ce')
            ctx.stroke()
            if (animateActivity && state !== 'wait') drawWave(ctx, agent, 21, time % 1600 / 1600, color)
          }
          ctx.globalAlpha = dim
        }

        // Королева (Солнце) в центре своей песочницы — крупнее самой большой планеты,
        // но всегда оставляет зазор до ближайшей планеты. Считается от неподвижного baseLayout.
        const staticCityForSizes = staticCityById.get(cityLayout.city.id) ?? cityLayout
        const citySafePlanetLimit = pulseCitySafePlanetRadius(staticCityForSizes)
        if (cityLayout.city.hasQueenCitadel) {
          const q = { x: cityLayout.centerX, y: cityLayout.centerY }
          const starSec = ambientTime / 1000
          const maxPlanetRadius = staticCityForSizes.clusters.reduce(
            (max, cluster) => Math.max(max, sectorPlanetDrawRadius(ctx, cluster, cam.zoom, citySafePlanetLimit)),
            0
          )
          const sx = staticCityForSizes.orbitStretch?.x ?? 1
          const sy = staticCityForSizes.orbitStretch?.y ?? 1
          const minScale = Math.min(sx, sy)
          const minSunClearance = staticCityForSizes.clusters.reduce(
            (min, cluster) => {
              const orbitDist = Math.hypot((cluster.x - staticCityForSizes.centerX) / sx, (cluster.y - staticCityForSizes.centerY) / sy) * minScale
              return Math.min(min, orbitDist - sectorPlanetDrawRadius(ctx, cluster, cam.zoom, citySafePlanetLimit))
            },
            Number.POSITIVE_INFINITY
          )
          const starClearCap = Number.isFinite(minSunClearance) ? Math.max(cityLayout.queenRadius, minSunClearance * 0.80) : 280
          const rawStarRadius = Math.max(cityLayout.queenRadius, Math.min(maxPlanetRadius * 1.12, starClearCap))
          const queenDrawRadius = Math.min(280, Math.ceil(rawStarRadius / 8) * 8)
          ctx.save()
          ctx.translate(q.x, q.y)

          // Мягкое объёмное дыхание солнечного гало (pre-baked sprites, плавные секунды).
          const outerGlow = getGlowSprite('#ff9c38')
          const innerGlow = getGlowSprite('#ffe6a6')
          if (outerGlow) {
            const breathe = animateActivity ? 0.5 + 0.5 * Math.sin(starSec * 0.55) : 0.5
            const r = queenDrawRadius * (2.65 + breathe * 0.18)
            ctx.save()
            ctx.globalCompositeOperation = 'lighter'
            ctx.globalAlpha = dim * (paused ? 0.18 : 0.28 + breathe * 0.10)
            ctx.drawImage(outerGlow, -r, -r, r * 2, r * 2)
            ctx.restore()
          }
          if (innerGlow) {
            const shimmer = animateActivity ? 0.5 + 0.5 * Math.sin(starSec * 0.85 + 1.2) : 0.5
            const r = queenDrawRadius * (1.72 + shimmer * 0.08)
            ctx.save()
            ctx.globalCompositeOperation = 'lighter'
            ctx.globalAlpha = dim * (paused ? 0.12 : 0.22 + shimmer * 0.08)
            ctx.drawImage(innerGlow, -r, -r, r * 2, r * 2)
            ctx.restore()
          }

          const starKey = `${palette.working}:${dpr}`
          let star = getCosmicSprite(stellarSprites, starKey)
          const extent = queenDrawRadius * 2.85
          if (!star) {
            const sprite = document.createElement('canvas')
            const pixels = Math.min(768, Math.max(384, Math.ceil(512 * dpr)))
            sprite.width = sprite.height = pixels
            const spriteCtx = sprite.getContext('2d')
            if (spriteCtx) {
              const refRadius = 140
              const refExtent = refRadius * 2.85
              spriteCtx.translate(pixels / 2, pixels / 2)
              spriteCtx.scale(pixels / (refExtent * 2), pixels / (refExtent * 2))
              drawQueen(spriteCtx, refRadius, palette)
              rememberCosmicSprite(stellarSprites, starKey, sprite, 12)
              star = sprite
            }
          }
          if (star) ctx.drawImage(star, -extent, -extent, extent * 2, extent * 2)
          else drawQueen(ctx, queenDrawRadius, palette)

          // Благородный анаморфный блик звезды — фиксированный размер, мягкое дыхание яркости.
          const flare = cosmicDark ? getStarFlareSprite() : null
          if (flare) {
            const flareAlpha = animateActivity ? 0.62 + 0.14 * Math.sin(starSec * 0.72) : 0.66
            const fw = queenDrawRadius * 4.2
            const fh = queenDrawRadius * 1.28
            ctx.save()
            ctx.globalCompositeOperation = 'lighter'
            ctx.globalAlpha = dim * (paused ? 0.25 : flareAlpha)
            ctx.drawImage(flare, -fw / 2, -fh / 2, fw, fh)
            ctx.restore()
          }

          if (paused) {
            ctx.beginPath()
            ctx.arc(0, 0, queenDrawRadius * 1.18, 0, Math.PI * 2)
            ctx.strokeStyle = palette.muted
            ctx.globalAlpha = dim * 0.45
            ctx.lineWidth = 1.4
            ctx.setLineDash([6, 6])
            ctx.stroke()
            ctx.setLineDash([])
          } else if (animateActivity && (cityLayout.city.queenWorking || currentWorld.queenWorking)) {
            // Едва заметная, очень плавная тепловая волна раз в 5 секунд.
            const waveT = (starSec * 0.2) % 1
            ctx.beginPath()
            ctx.arc(0, 0, queenDrawRadius * (1.16 + waveT * 0.85), 0, Math.PI * 2)
            ctx.strokeStyle = '#ffd080'
            ctx.globalAlpha = dim * Math.sin(waveT * Math.PI) * 0.20
            ctx.lineWidth = 1.3
            ctx.stroke()
          }
          ctx.restore()
        } else {
          ctx.beginPath()
          ctx.arc(cityLayout.centerX, cityLayout.centerY, cityLayout.queenRadius, 0, Math.PI * 2)
          ctx.fillStyle = palette.label
          ctx.fill()
          ctx.lineWidth = 2.5
          ctx.strokeStyle = palette.line
          ctx.stroke()
        }

        // Кластеры.
        // Individual file satellites are based only on indexed paths or real file-access events.
        const activeFilesByModule = new Map<string, Set<string>>()
        for (const dispatch of currentWorld.activeDispatches) {
          if (dispatch.cityId !== cityLayout.city.id || dispatch.pulseKind !== 'file_access' || !dispatch.filePath) continue
          const owner = resolveDispatchCluster(cityLayout, dispatch)
          const module = owner && dispatchTargetModule(owner, dispatch)
          if (!module) continue
          const files = activeFilesByModule.get(module.id) ?? new Set<string>()
          files.add(dispatch.filePath)
          activeFilesByModule.set(module.id, files)
        }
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
          const hue = cluster.accentHue
          const tint = (alpha: number): string => districtTint(hue, alpha)
          // An orbital group of actual module satellites, not a sector box.
          // Routing still uses the conservative bounds from the layout.
          const platformRadius = sectorPlanetDrawRadius(ctx, cluster, cam.zoom, citySafePlanetLimit)
          const planetKey = planetKeyFor(cluster.id, platformRadius, hue)
          // За пределами холста culling касается только материала;
          // спутники, маршруты, выбор и подписи остаются в общей проекции.
          const sunAngle = Math.atan2(cityLayout.centerY - cy, cityLayout.centerX - cx)
          if (planetMaterials.get(planetKey)?.visible !== false) {
            const planetSprite = activeDetails.has(planetKey) ? getCosmicSprite(planetSprites, planetKey) : undefined
            if (anchored) drawPlanetAccessHalo(ctx, platformRadius, hue)
            if (planetSprite) {
              const extent = platformRadius * 1.12
              // Вращается только поверхность, освещение по-прежнему смотрит на Еву.
              const spin = (orbitTime / (3700 + hue * 12)) % (Math.PI * 2)
              for (const [index, layer] of layers.entries()) {
                ctx.save()
                if (layer === 'surface') ctx.rotate(spin)
                if (layer === 'shade') ctx.rotate(sunAngle)
                const sprite = planetSprite[index]
                if (sprite) ctx.drawImage(sprite, -extent, -extent, extent * 2, extent * 2)
                ctx.restore()
              }
            } else {
              drawCompactPlanet(ctx, platformRadius, hue, cluster.id, cosmicDark, sunAngle)
            }
            // Отдельный контур показывает подтверждённую привязку агента,
            // не меняя световой терминатор или художественный материал.
            if (anchored) {
              ctx.beginPath()
              ctx.arc(0, 0, planetBodyRadius(platformRadius), 0, Math.PI * 2)
              ctx.strokeStyle = tint(.67)
              ctx.lineWidth = 1
              ctx.stroke()
            }
          }
          const selectedCluster = selectedRef.current?.kind === 'cluster' && selectedRef.current.id === cluster.id
          const hoveredCluster = hoveredRef.current?.kind === 'cluster' && hoveredRef.current.id === cluster.id
          if (selectedCluster || hoveredCluster) {
            ctx.beginPath()
            ctx.arc(0, 0, platformRadius * 1.07, 0, Math.PI * 2)
            ctx.strokeStyle = tint(0.95)
            ctx.lineWidth = 2.5
            ctx.stroke()
          }

          // Satellites occupy the same module cells used by hit tests and routes,
          // pushed outward if the planet sphere grew to fit its fixed-size label.
          const modules = cluster.modules
          const rawOffsets = modules.map((module, index) => [module.id, clusterModuleOffset(cluster, index)] as const)
          const minMoonDist = rawOffsets.length
            ? Math.min(...rawOffsets.map(([, p]) => Math.hypot(p.x, p.y)))
            : 0
          const requiredMoonDist = platformRadius * 1.04 + 18
          const moonPush = minMoonDist > 0 && minMoonDist < requiredMoonDist ? requiredMoonDist - minMoonDist : 0
          // Draw only actual intra-district dependencies, never invented links.
          const localOffsets = new Map(rawOffsets.map(([id, p]) => {
            if (moonPush <= 0) return [id, p] as const
            const dist = Math.hypot(p.x, p.y) || 1
            const nextDist = dist + moonPush
            return [id, { x: (p.x / dist) * nextDist, y: (p.y / dist) * nextDist }] as const
          }))
          const orbitRadii = [...new Set([...localOffsets.values()].map(point => Math.round(Math.hypot(point.x, point.y))))]
          for (const orbitRadius of orbitRadii) {
            ctx.beginPath()
            ctx.arc(0, 0, orbitRadius, 0, Math.PI * 2)
            ctx.strokeStyle = tint(.22)
            ctx.lineWidth = .9
            ctx.stroke()
          }
          if ((selectedCluster || hoveredCluster) && cam.zoom * scale > 0.32) {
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
            const satelliteRadius = 13
            ctx.beginPath()
            ctx.arc(mx, my, satelliteRadius, 0, Math.PI * 2)
            ctx.fillStyle = palette.background + 'e8'
            ctx.fill()
            // At inspection zoom give modules a material, not more data.
            // Overview and dense-map glyphs retain the inexpensive original path.
            if (cam.zoom * scale > 1.15 && moduleMoonMaterial === undefined) {
              moduleMoonMaterial = createModuleMoonMaterial()
            }
            const moon = cam.zoom * scale > 1.15 ? moduleMoonMaterial : null
            if (moon) {
              ctx.save()
              ctx.translate(mx, my)
              ctx.rotate(sunAngle)
              ctx.drawImage(moon, -satelliteRadius, -satelliteRadius, satelliteRadius * 2, satelliteRadius * 2)
              ctx.restore()
            }
            ctx.strokeStyle = tint(related ? .98 : .69)
            ctx.lineWidth = related ? 2 : 1.2
            ctx.stroke()
            if (cam.zoom * scale > 1.15) {
              const text = String(module.fileCount)
              ctx.font = screenFont(text.length > 2 ? 9 : 11, cam.zoom * scale, 600)
              ctx.textAlign = 'center'
              ctx.textBaseline = 'middle'
              ctx.fillStyle = moon ? '#f8f6ff' : palette.text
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
              ctx.beginPath()
              ctx.arc(mx, my, satelliteRadius + 1, 0, Math.PI * 2)
              ctx.fillStyle = touch.color + '38'
              ctx.fill()
              ctx.strokeStyle = touch.color
              ctx.lineWidth = 2
              ctx.stroke()
              ctx.restore()
            }
            const activeFiles = activeFilesByModule.get(module.id) ?? new Set<string>()
            if (activeFiles.size > 0) {
              const beaconPulse = animateActivity ? 0.5 + 0.5 * Math.sin((ambientTime / 1000) * 3.4 + index) : 0.65
              ctx.save()
              ctx.globalCompositeOperation = 'lighter'
              // Энергетический луч от ядра планеты к активной луне-модулю.
              ctx.beginPath()
              ctx.moveTo(0, 0)
              ctx.lineTo(mx, my)
              ctx.strokeStyle = districtInk(hue, palette)
              ctx.globalAlpha *= 0.32 + beaconPulse * 0.28
              ctx.lineWidth = 2.4
              ctx.stroke()
              ctx.beginPath()
              ctx.arc(mx, my, satelliteRadius + 4 + beaconPulse * 3.5, 0, Math.PI * 2)
              ctx.strokeStyle = districtInk(hue, palette)
              ctx.globalAlpha *= 0.5 + beaconPulse * 0.38
              ctx.lineWidth = 1.7
              ctx.stroke()
              ctx.restore()
            }
            const inspecting = (selectedRef.current?.kind === 'module' && selectedRef.current.id === module.id) ||
              (hoveredRef.current?.kind === 'module' && hoveredRef.current.id === module.id)
            // Indexed individual files are shown on inspection, rather than inventing thousands of dots.
            const visibleFiles = new Set(activeFiles)
            if (inspecting && cam.zoom * scale > .7) {
              for (const file of module.fileHouses?.slice(0, 24) ?? []) visibleFiles.add(file)
            }
            for (const file of visibleFiles) {
              const point = fileSatelliteOffset(cluster, index, file)
              const active = activeFiles.has(file)
              ctx.beginPath()
              ctx.arc(point.x, point.y, active ? 4.2 : 2.4, 0, Math.PI * 2)
              ctx.fillStyle = active ? districtInk(hue, palette) : tint(.57)
              ctx.fill()
              if (active) {
                ctx.strokeStyle = palette.text
                ctx.lineWidth = .9
                ctx.stroke()
                // Файловый адресат заметен даже в общем виде системы.
                ctx.beginPath()
                ctx.arc(point.x, point.y, 7.5, 0, Math.PI * 2)
                ctx.strokeStyle = tint(.85)
                ctx.lineWidth = 1.25
                ctx.stroke()
              }
            }
            if (growth < 1) ctx.restore()
          })

          if (modules.length === 1 && cam.zoom * scale > 0.58) {
            ctx.font = screenFont(10, cam.zoom * scale, 600)
            ctx.textAlign = 'center'
            ctx.textBaseline = 'alphabetic'
            ctx.fillStyle = districtInk(hue, palette)
            ctx.fillText(String(cluster.fileCount), 0, 0)
          }
          ctx.restore()
        }
      }

      for (const journey of journeys.values()) {
        ctx.globalAlpha = dim * alphaFor(journey.agentId)
        const pose = visibleShips.get(journey.dispatchId)
        if (!pose) continue
        const color = journeyColor(journey)
        // Подсвечиваем реальный порт текущего направления, а не случайную
        // точку интерполяции: даже в масштабе обзора видно, куда летит корабль.
        const currentLeg = journey.legs[journey.legIndex]
        if (currentLeg && activeRoutes.byDispatch.get(journey.dispatchId)?.length) {
          let finalIndex = journey.legIndex
          while (journey.legs[finalIndex + 1]?.kind === currentLeg.kind) finalIndex++
          const port = journey.legs[finalIndex]!.to
          ctx.save()
          ctx.strokeStyle = color + 'b0'
          ctx.lineWidth = Math.max(.9, .8 / cam.zoom)
          ctx.beginPath()
          ctx.arc(port.x, port.y, Math.max(3, 2.4 / cam.zoom), 0, Math.PI * 2)
          ctx.stroke()
          // Тихий пунктир повторяет только ещё не пройденную часть
          // маршрута. Сам корабль и его хвост остаются ярким акцентом.
          const routePose = journeyPulsePose(journey)
          if (routePose) {
            ctx.beginPath()
            ctx.moveTo(routePose.x, routePose.y)
            for (let index = journey.legIndex; index <= finalIndex; index++) {
              const end = journey.legs[index]!.to
              ctx.lineTo(end.x, end.y)
            }
            ctx.setLineDash([2 / cam.zoom, 5 / cam.zoom])
            ctx.strokeStyle = color + '36'
            ctx.stroke()
          }
          ctx.restore()
        }
        const history = shipVisuals.get(journey.dispatchId)?.trail ?? []
        const points = reduceMotion ? [] : [pose, ...[...history].reverse()].map((point, index) => ({
          x: point.x, y: point.y,
          opacity: index === 0 ? 1 : Math.max(0, 1 - (time - ('at' in point ? point.at : time)) / 200)
        }))
        ctx.save()
        ctx.globalCompositeOperation = 'lighter'
        ctx.lineCap = 'round'
        for (let i = 1; i < points.length; i += 1) {
          const a = points[i - 1]!
          const b = points[i]!
          const haloTrail = ctx.createLinearGradient(a.x, a.y, b.x, b.y)
          haloTrail.addColorStop(0, color + Math.round(a.opacity * 86).toString(16).padStart(2, '0'))
          haloTrail.addColorStop(1, color + Math.round(b.opacity * 86).toString(16).padStart(2, '0'))
          drawLine(ctx, a.x, a.y, b.x, b.y, haloTrail, 7.2)
          const trail = ctx.createLinearGradient(a.x, a.y, b.x, b.y)
          trail.addColorStop(0, color + Math.round(a.opacity * 255).toString(16).padStart(2, '0'))
          trail.addColorStop(1, color + Math.round(b.opacity * 255).toString(16).padStart(2, '0'))
          drawLine(ctx, a.x, a.y, b.x, b.y, trail, 2.8)
          if (animateActivity) {
            for (const tail of [0.68, 0.36, 0.12]) {
              if (tail >= a.opacity || tail < b.opacity) continue
              const t = (a.opacity - tail) / (a.opacity - b.opacity)
              drawPulseDot(ctx, a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t, color, 1 + tail * 2)
            }
          }
        }
        ctx.restore()
        const radius = shipRadius
        drawPulseDot(ctx, pose.x, pose.y, color, radius * .66)
        const dx = pose.to.x - pose.from.x
        const dy = pose.to.y - pose.from.y
        if (dx || dy) drawPacket(ctx, pose, { x: dx, y: dy }, journey.pulseKind, radius, color)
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
              ctx.beginPath()
              ctx.arc(cx, cy, cluster.radius * scale * 1.03, 0, Math.PI * 2)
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
      const paintEnd = measure ? performance.now() : 0

      ctx.save()
      ctx.scale(dpr, dpr)
      previousLabelSlots = drawOrbitLabels(ctx, allCities, poses, staticCityById, cam, { width, height },
        selectedRef.current, hoveredRef.current, palette, previousLabelSlots, labelVariantCache)
      ctx.restore()

      if (measure && studioProfile) {
        const labelEnd = performance.now()
        studioProfile.record({ phases: {
          layoutPose: poseEnd - frameStart, routeBuild: routeEnd - poseEnd,
          journeyStep: journeyEnd - routeEnd, backdropAndGuides: guideEnd - journeyEnd,
          shipPlacement: placementEnd - guideEnd, scenePaint: paintEnd - placementEnd,
          labelPaint: labelEnd - paintEnd, total: labelEnd - frameStart
        }, activity: {
          agents: allCities.reduce((count, city) => count + city.agents.length, 0),
          dispatches: currentWorld.activeDispatches.length, journeys: journeyState.journeys.size
        } })
      }
      if (studioCapture) {
        const project = (x: number, y: number, radius: number) => ({
          x: width / 2 + (x - cam.x) * cam.zoom,
          y: height / 2 + (y - cam.y) * cam.zoom, radius: radius * cam.zoom
        })
        studioCapture({ width, height, zoom: cam.zoom, targets: allCities.flatMap(city => [
          ...(city.city.hasQueenCitadel ? [{ kind: 'queen' as const, id: city.city.id,
            ...project(city.centerX, city.centerY, stellarBodyRadius(city.queenRadius)) }] : []),
          ...city.clusters.map(cluster => ({ kind: 'cluster' as const, id: cluster.id,
            ...project(cluster.x, cluster.y, planetBodyRadius(cosmicPlanetRadius(cluster)) * (poses.get(cluster.id)?.scale ?? 1)) })),
          ...city.agents.map(agent => projectStudioStationTarget(agent, cam, width, height))
        ]) })
      }

      const continuous = pulseNeedsContinuousFrames(paused, reduceMotion, journeyState.journeys.size)
      if (!continuous) lastTs = null
      // Даже в статичной сцене завершаем конечный прогрев выбранных растров.
      // Неуспешная попытка остаётся в fallback до смены области/размера.
      return continuous || warmup.pending
    }

    const scheduler = createPulseFrameScheduler(renderFrame)
    invalidateFrameRef.current = scheduler.invalidate
    const onVisibilityChange = (): void => {
      lastTs = null
      scheduler.visibilityChanged()
    }
    const fontsChanged = (): void => {
      labelVariantCache.clear()
      scheduler.invalidate()
    }
    const fonts = document.fonts
    fonts?.addEventListener('loadingdone', fontsChanged)
    fonts?.addEventListener('loadingerror', fontsChanged)
    document.addEventListener('visibilitychange', onVisibilityChange)
    scheduler.invalidate()
    return () => {
      scheduler.dispose()
      fonts?.removeEventListener('loadingdone', fontsChanged)
      fonts?.removeEventListener('loadingerror', fontsChanged)
      document.removeEventListener('visibilitychange', onVisibilityChange)
      invalidateFrameRef.current = () => {}
    }
  }, [overview, studioProfile, studioCapture])

  // A static canvas is repainted when its inputs change, not on a timer.
  useEffect(() => {
    invalidateFrameRef.current()
  }, [world, layout, visuals, selected, timeScale, oneShotDispatches])

  // Пауза: прятать пульсы — journeys очищаются в stepPulseJourneys при paused.

  const handleWheel = useCallback(
    (event: React.WheelEvent<HTMLCanvasElement>): void => {
      event.preventDefault()
      const factor = event.deltaY < 0 ? 1.12 : 1 / 1.12
      applyZoom(cameraRef.current.zoom * factor, event.clientX, event.clientY)
    },
    [applyZoom]
  )

  // Клавиатурный выбор тех же узлов: скрытие тесной надписи не
  // делает имя, детали или идентичность недоступными.
  const keyboardTargets = useMemo<SelectedTarget[]>(() =>
    [layout.primary, ...layout.secondary].flatMap(city => [
      ...(hasAvailableWorld && city.city.hasQueenCitadel ? [{ kind: 'queen', cityId: city.city.id } as const] : []),
      ...city.agents.map(agent => ({ kind: 'agent', id: agent.id } as const)),
      ...city.clusters.flatMap(cluster => [
        { kind: 'cluster', id: cluster.id } as const,
        ...cluster.modules.map(module => ({ kind: 'module', id: module.id } as const))
      ])
    ]), [layout, hasAvailableWorld])
  const handleMapKey = (event: React.KeyboardEvent<HTMLCanvasElement>): void => {
    const key = event.key
    if (!['ArrowRight', 'ArrowDown', 'ArrowLeft', 'ArrowUp', 'Home', 'End', 'Escape'].includes(key)) return
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return
    event.preventDefault()
    if (key === 'Escape') {
      setMapSelection(null); onAgentSelectionChange?.(null); return
    }
    const count = keyboardTargets.length
    if (!count) return
    const index = keyboardTargets.findIndex(target => selected &&
      (target.kind === 'queen' && selected.kind === 'queen' ? target.cityId === selected.cityId :
        target.kind !== 'queen' && selected.kind !== 'queen' && target.kind === selected.kind && target.id === selected.id))
    const backward = key === 'ArrowLeft' || key === 'ArrowUp'
    const next = key === 'Home' ? 0 : key === 'End' ? count - 1 :
      index < 0 ? (backward ? count - 1 : 0) : (index + (backward ? count - 1 : 1)) % count
    const target = keyboardTargets[next]
    if (!target) return
    setMapSelection(target)
    onAgentSelectionChange?.(target.kind === 'agent' ? liveIds.get(target.id) ?? null : null)
  }

  const selectedDetails = useMemo((): SceneDetailsData | null => {
    if (!selected) return null
    if (selected.kind === 'queen') {
      const targetLayout =
        [layout.primary, ...layout.secondary].find((c) => c.city.id === selected.cityId) ??
        layout.primary
      const cityQueenWorking = targetLayout.city.queenWorking ?? world.queenWorking
      return {
        badge: 'Цитадель',
        accent: '#f5b557',
        title: `Королева · ${targetLayout.city.projectName}`,
        subtitle: cityQueenWorking ? 'Работает: делегирует задачи агентам' : 'Ожидание',
        metrics: [
          { label: 'Агенты', value: formatCompactNumber(targetLayout.agents.length) },
          { label: 'Секторы', value: formatCompactNumber(targetLayout.clusters.length) }
        ],
        lines: []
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
            badge: 'Агент',
            accent: agentColor(agent.role),
            title: hiveAgentDisplayName(agent.name),
            subtitle: translate(ACTIVITY_LABELS[state]),
            metrics: [],
            lines: [
              ...(agent.topic && agent.topic.trim() !== agent.name.trim() ? [{ label: 'Задача', value: agent.topic.trim() }] : []),
              ...(dispatch?.filePath ? [{ label: 'Файл', value: dispatch.filePath }] : [])
            ]
          }
        }
      }
    }
    if (selected.kind === 'cluster' || selected.kind === 'module') {
      for (const cityLayout of [layout.primary, ...layout.secondary]) {
        for (const cluster of cityLayout.clusters) {
          const sectorName = fullSectorLabelText(cluster.label)
          const accent = districtTint(cluster.accentHue, 1)
          if (selected.kind === 'cluster' && cluster.id === selected.id) {
            const activeCount = cluster.accessAgentIds.length
            return {
              badge: 'Сектор',
              accent,
              title: sectorName,
              subtitle: activeCount > 0 ? `Активных агентов: ${activeCount}` : 'Без активных задач',
              metrics: [
                { label: 'Модули', value: formatCompactNumber(cluster.modules.length) },
                { label: 'Файлы', value: formatCompactNumber(cluster.fileCount) }
              ],
              lines: []
            }
          }
          if (selected.kind === 'module') {
            const module = cluster.modules.find((m) => m.id === selected.id)
            if (module) return moduleDetails(module, sectorName, accent)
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
      data-focused-agent={selectedNodeId}
      data-status={normalizedStatus}
      data-visible-active-agents={layout.primary.agents.filter((agent) => agent.busy).length}
      data-map-availability={mapAvailability}
      data-map-style="project-network"
      data-project-building-count={layout.primary.city.modules.length}
      data-city-id={hasAvailableWorld ? world.primaryCityId : undefined}
      data-paused={world.paused}
    >
      <canvas
        ref={canvasRef}
        data-testid="hive-city-canvas"
        className="hive-city-scene__canvas"
        tabIndex={0}
        aria-label={translate('Карта проекта')}
        aria-keyshortcuts="ArrowRight ArrowDown ArrowLeft ArrowUp Home End Escape"
        onKeyDown={handleMapKey}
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
            invalidateFrameRef.current()
            return
          }
          const worldPoint = toWorldCoords(event.clientX, event.clientY)
          const hovered = hitTest(worldPoint.x, worldPoint.y)
          hoveredRef.current = hovered
          invalidateFrameRef.current()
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
          invalidateFrameRef.current()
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
            <button type="button" className="hive-city-scene__zoom-btn" onClick={() => applyZoom(cameraRef.current.zoom / 1.25)} aria-label={translate('Уменьшить масштаб')}>
              <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
                <path d="M2.25 6h7.5" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
              </svg>
            </button>
            <button type="button" className="hive-city-scene__zoom-btn" onClick={() => applyZoom(cameraRef.current.zoom * 1.25)} aria-label={translate('Увеличить масштаб')}>
              <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true">
                <path d="M6 2.25v7.5M2.25 6h7.5" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
              </svg>
            </button>
          </>
        ) : null}
        <button type="button" className="hive-city-scene__fit-btn" onClick={() => fitCamera(true)} aria-label={translate('Вписать карту')}>
          {translate('Вписать')}
        </button>
        <span className="hive-city-scene__zoom-value" data-testid="hive-camera-zoom">{Math.round(zoomUi * 100)}%</span>
      </div>

      {mapAvailability !== 'available' || projectMap?.status === 'partial' || projectMap?.status === 'stale' || (!overview && visibleActiveAgentCount > 0) || normalizedStatus === 'waiting_for_limits' ? (
        <div className="hive-city-scene__status-badges" aria-live="polite">
          {mapAvailability === 'loading' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--loading" data-testid="hive-map-loading" tabIndex={0} title={translate('Сканирование карты проекта…')} aria-label={translate('Сканирование карты проекта…')}>
              {translate('Сканирование карты…')}
            </span>
          ) : null}
          {mapAvailability === 'unavailable' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--unavailable" data-testid="hive-map-unavailable" tabIndex={0} title={translate(mapUnavailableText(mapUnavailableReason))} aria-label={translate(mapUnavailableText(mapUnavailableReason))}>
              {translate(mapUnavailableShortText(mapUnavailableReason))}
            </span>
          ) : null}
          {mapAvailability === 'available' && (projectMap?.status === 'partial' || projectMap?.status === 'stale') ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--loading" data-testid="hive-map-partial" tabIndex={0} title={translate(projectMap.status === 'stale' ? 'Показана последняя доступная карта; данные могли измениться' : 'Сканирование неполное; счётчики могут быть неполными')}
              aria-label={translate(projectMap.status === 'stale' ? 'Показана последняя доступная карта; данные могли измениться' : 'Сканирование неполное; счётчики могут быть неполными')}>
              {translate(projectMap.status === 'stale' ? 'Карта устарела' : 'Неполная карта')}
            </span>
          ) : null}
          {mapAvailability === 'project-not-found' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--unavailable" data-testid="hive-project-map-missing" tabIndex={0} title={translate('Карта выбранного проекта не найдена')} aria-label={translate('Карта выбранного проекта не найдена')}>
              {translate('Карта не найдена')}
            </span>
          ) : null}
          {!overview && visibleActiveAgentCount > 0 ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--active" data-testid="hive-active-work-status" tabIndex={0} title={translate('Агенты выполняют задачи')}>
              {translate('Агенты выполняют задачи')} · {visibleActiveAgentCount}
            </span>
          ) : null}
          {normalizedStatus === 'waiting_for_limits' ? (
            <span className="hive-city-scene__status-badge hive-city-scene__status-badge--observation" data-testid="hive-observation-waiting-status" tabIndex={0} title={translate('Фоновое наблюдение ждёт лимита')} aria-label={translate('Фоновое наблюдение ждёт лимита')}>
              {translate('Ожидание лимита')}
            </span>
          ) : null}
        </div>
      ) : null}
      </div>

      {selectedDetails ? (
        <aside
          className="hive-city-scene__details"
          data-testid="hive-scene-details"
          style={{ '--details-accent': selectedDetails.accent } as React.CSSProperties}
        >
          <header>
            <div className="hive-city-scene__details-heading">
              <span className="hive-city-scene__details-badge">{selectedDetails.badge}</span>
              <h3 aria-live="polite">{selectedDetails.title}</h3>
            </div>
            <button type="button" className="hive-city-scene__details-close" aria-label="Закрыть" onClick={() => {
              setMapSelection(null)
              if (selected?.kind === 'agent') onAgentSelectionChange?.(null)
            }}>
              <UiIcon name="x" size={14} />
            </button>
          </header>
          {selectedDetails.subtitle ? (
            <p className="hive-city-scene__details-subtitle">{selectedDetails.subtitle}</p>
          ) : null}
          {selectedDetails.metrics.length > 0 ? (
            <div className="hive-city-scene__details-metrics">
              {selectedDetails.metrics.map((metric) => (
                <div key={metric.label} className="hive-city-scene__details-metric">
                  <span>{metric.label}</span>
                  <strong>{metric.value}</strong>
                </div>
              ))}
            </div>
          ) : null}
          {selectedDetails.lines.length > 0 ? (
            <ul className="hive-city-scene__details-list">
              {selectedDetails.lines.map((line) => (
                <li key={`${line.label}:${line.value}`}>
                  <span>{line.label}</span>
                  <strong>{line.value}</strong>
                </li>
              ))}
            </ul>
          ) : null}
        </aside>
      ) : null}
    </div>
  )
}

interface SceneDetailsData {
  readonly badge: string
  readonly accent: string
  readonly title: string
  readonly subtitle: string
  readonly metrics: readonly { readonly label: string; readonly value: string }[]
  readonly lines: readonly { readonly label: string; readonly value: string }[]
}

const LANGUAGE_LABELS: Readonly<Record<string, string>> = {
  rust: 'Rust',
  ts: 'TypeScript',
  typescript: 'TypeScript',
  tsx: 'TSX',
  js: 'JavaScript',
  javascript: 'JavaScript',
  css: 'CSS',
  html: 'HTML',
  json: 'JSON',
  md: 'Markdown',
  markdown: 'Markdown',
  python: 'Python',
  cs: 'C#',
  csharp: 'C#',
  kotlin: 'Kotlin',
  java: 'Java',
  yaml: 'YAML',
  toml: 'TOML',
  powershell: 'PowerShell',
  shell: 'Shell'
}

function formatCompactNumber(value: number): string {
  return value.toLocaleString('ru-RU')
}

function formatLanguageLabel(language: string): string {
  const clean = language.trim()
  if (!clean) return '—'
  return LANGUAGE_LABELS[clean.toLowerCase()] ?? clean
}

function moduleDetails(module: HoneycombModuleNode, sectorName: string, accent: string): SceneDetailsData {
  return {
    badge: sectorName,
    accent,
    title: module.name,
    subtitle: module.relativePath,
    metrics: [
      { label: 'Файлы', value: formatCompactNumber(module.fileCount) },
      { label: 'Строки', value: formatCompactNumber(module.lineCount) },
      { label: 'Язык', value: formatLanguageLabel(module.language) }
    ],
    lines: []
  }
}
