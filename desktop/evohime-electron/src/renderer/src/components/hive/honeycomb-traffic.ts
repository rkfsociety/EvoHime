import type {
  HoneycombAgentRole,
  HoneycombCargoType,
  HoneycombVehicleDispatch,
  HoneycombWorldState
} from '@shared/hive-city-map'
import { findRoadPath, type RoadGraph } from './honeycomb-geometry'

const TRAFFIC_LIGHT_CYCLE_SEC = 10.0
export const VEHICLE_SPEED_PX_PER_SEC = 105
export const VEHICLE_SAFE_HEADWAY_PX = 24
export const VEHICLE_STOP_LINE_PX = 18

export type TrafficLightPhase =
  | 'ring_green'
  | 'ring_green_blink'
  | 'amber_to_radial'
  | 'radial_green'
  | 'radial_green_blink'
  | 'amber_to_ring'

/** Детерминированный локальный сдвиг фазы (в секундах) для конкретного перекрёстка. */
export function getIntersectionPhaseOffsetSec(nodeId: string): number {
  let hash = 0x811c9dc5
  for (let i = 0; i < nodeId.length; i += 1) {
    hash ^= nodeId.charCodeAt(i)
    hash = Math.imul(hash, 0x01000193) >>> 0
  }
  return ((hash % 100) / 100) * TRAFFIC_LIGHT_CYCLE_SEC
}

export function getTrafficLightPhase(timeSec: number, nodeId?: string): TrafficLightPhase {
  const localTime = nodeId ? timeSec + getIntersectionPhaseOffsetSec(nodeId) : timeSec
  const phase = ((localTime % TRAFFIC_LIGHT_CYCLE_SEC) + TRAFFIC_LIGHT_CYCLE_SEC) % TRAFFIC_LIGHT_CYCLE_SEC
  if (phase < 3.2) return 'ring_green'
  if (phase < 4.2) return 'ring_green_blink'
  if (phase < 5.0) return 'amber_to_radial'
  if (phase < 8.2) return 'radial_green'
  if (phase < 9.2) return 'radial_green_blink'
  return 'amber_to_ring'
}

export function isTrafficGreenForEdgeKind(
  timeSec: number,
  edgeKind: 'radial' | 'ring' | 'driveway' | 'intercity',
  nodeId?: string
): boolean {
  if (edgeKind === 'driveway' || edgeKind === 'intercity') return true
  const phase = getTrafficLightPhase(timeSec, nodeId)
  if (edgeKind === 'ring') {
    return phase === 'ring_green' || phase === 'ring_green_blink'
  }
  return phase === 'radial_green' || phase === 'radial_green_blink'
}

/** Явно различимые цвета ролей и грузов для 2D-вида сверху. */
export const ROLE_COLORS: Record<HoneycombAgentRole, string> = {
  executor: '#38bdf8',
  analyst: '#a78bfa',
  strategist: '#f59e0b',
  decision_coordinator: '#34d399'
}

export const CARGO_COLORS: Record<HoneycombCargoType, string> = {
  task: '#38bdf8',
  report: '#818cf8',
  analysis: '#f59e0b',
  decision: '#10b981',
  comms_request: '#f43f5e',
  comms_approved: '#ec4899',
  file_access: '#a3e635'
}

export interface ActiveVehicle {
  readonly id: string
  readonly dispatchId: string
  readonly agentId: string
  readonly role: HoneycombAgentRole
  readonly cargo: HoneycombCargoType
  /** true, когда личная машина агента едет к файлу с «пустым кузовом». */
  readonly isFileAccess: boolean
  /** true на обратной ноге файловой поездки: груз (содержимое файла) получен и везётся домой. */
  carryingFileCargo: boolean
  waypoints: readonly string[]
  segmentIndex: number
  segmentProgressPx: number
  x: number
  y: number
  angleRad: number
  cornerOffsetX: number
  cornerOffsetY: number
  opacity: number
  waitingAtSignal: boolean
  waitingForCarAhead: boolean
}

function lerpShortestAngle(current: number, target: number, alpha: number): number {
  let diff = (target - current) % (Math.PI * 2)
  if (diff > Math.PI) diff -= Math.PI * 2
  if (diff < -Math.PI) diff += Math.PI * 2
  return current + diff * alpha
}

function computeLanePose(
  fromX: number,
  fromY: number,
  toX: number,
  toY: number,
  t: number,
  isSecondary = false
): { readonly x: number; readonly y: number; readonly angle: number } {
  const angle = Math.atan2(toY - fromY, toX - fromX)
  // Центр правой полосы строго внутри полотна (полуширина магистрали 9px, второстепенной 5.5px).
  const laneOffset = isSecondary ? 2.4 : 4.6
  const nx = -Math.sin(angle) * laneOffset
  const ny = Math.cos(angle) * laneOffset
  return {
    x: fromX + (toX - fromX) * t + nx,
    y: fromY + (toY - fromY) * t + ny,
    angle
  }
}

/**
 * Встречная машина на подъезде к перекрёстку: если встречная уже въехала
 * (далека от начала встречного сегмента), уступить, иначе — разъехаться по
 * полосам (правые полосы не пересекаются физически).
 */
function singleLaneConflict(
  peer: ActiveVehicle,
  _vehicle: ActiveVehicle,
  remaining: number,
  stepPx: number
): boolean {
  return peer.segmentProgressPx > Math.max(4, stepPx * 2) || remaining <= 4
}

export interface TrafficSimulationState {
  readonly vehicles: Map<string, ActiveVehicle>
  readonly completedDispatchIds: Set<string>
  lastRevision: number
}

export function createTrafficSimulationState(): TrafficSimulationState {
  return { vehicles: new Map(), completedDispatchIds: new Set(), lastRevision: -1 }
}

function resolveAgentCellNodeId(
  world: HoneycombWorldState,
  graph: RoadGraph,
  nodeId: string,
  agentId: string
): string {
  for (const city of world.cities) {
    const sector = city.sectors.find((s) => s.id === nodeId)
    if (!sector) continue
    const slot = sector.agents.findIndex((a) => a.id === agentId)
    if (slot >= 0) {
      const slotNodeId = `${sector.id}:slot:${slot}`
      if (graph.nodes.has(slotNodeId)) {
        return slotNodeId
      }
    }
    return nodeId
  }
  return nodeId
}

function resolveDispatchWaypoints(
  world: HoneycombWorldState,
  graph: RoadGraph,
  dispatch: HoneycombVehicleDispatch
): readonly string[] {
  const primaryCity = world.cities.find((c) => c.id === world.primaryCityId) ?? world.cities[0]
  const queenHubId = primaryCity
    ? primaryCity.hasQueenCitadel
      ? `${primaryCity.id}:citadel`
      : `${primaryCity.id}:hub`
    : dispatch.toNodeId

  const fromNodeId = resolveAgentCellNodeId(world, graph, dispatch.fromNodeId, dispatch.agentId)
  const toNodeId = resolveAgentCellNodeId(world, graph, dispatch.toNodeId, dispatch.agentId)

  if (dispatch.cargo === 'file_access') {
    // Личная машина агента едет к дому конкретного файла (1 файл = 1 дом) и
    // возвращается: полный реальный маршрут дом -> дом файла -> дом. Машина
    // обязана вернуться в соту агента, только тогда груз «содержимое файла»
    // считается доставленным.
    const filePath = dispatch.filePath
    let targetNodeId = toNodeId
    if (filePath && primaryCity) {
      const ownerModule = primaryCity.modules.find(
        (m) =>
          filePath.startsWith(
            `${m.relativePath.replace(/\/$/, '')}/`
          ) || filePath.startsWith(m.relativePath)
      )
      const houseIdx = ownerModule?.fileHouses?.indexOf(filePath) ?? -1
      if (ownerModule && houseIdx >= 0) {
        const houseId = `${ownerModule.id}:file:${houseIdx}`
        if (graph.nodes.has(houseId)) {
          targetNodeId = houseId
        }
      }
    }
    const outbound = findRoadPath(graph, fromNodeId, targetNodeId)
    if (outbound.length > 1) {
      const back = [...outbound].reverse()
      return [...outbound, ...back.slice(1)]
    }
  }

  if (dispatch.finalTargetNodeId && dispatch.cargo === 'comms_request') {
    // Обязательный заезд к Королеве за разрешением, затем к целевому агенту.
    const leg1 = findRoadPath(graph, fromNodeId, queenHubId)
    const leg2 = findRoadPath(graph, queenHubId, dispatch.finalTargetNodeId)
    if (leg1.length > 0 && leg2.length > 1) {
      return [...leg1, ...leg2.slice(1)]
    }
  }
  return findRoadPath(graph, fromNodeId, toNodeId)
}

/**
 * Шаг ПДД-симуляции машин:
 * - При паузе Улья на дорогах 0 машин (все припаркованы в домах/секторах).
 * - Движение строго по полосам (правостороннее смещение), светофоры и дистанция.
 */
export function stepTrafficSimulation(
  state: TrafficSimulationState,
  world: HoneycombWorldState,
  graph: RoadGraph,
  dtSec: number,
  timeSec: number,
  timeScale: number,
  onDispatchArrived?: (dispatchId: string) => void,
  oneShotDispatches = false
): void {
  const isOneShot = oneShotDispatches || Boolean(onDispatchArrived)
  if (world.paused || world.activeDispatches.length === 0) {
    state.vehicles.clear()
    state.completedDispatchIds.clear()
    state.lastRevision = world.revision
    return
  }

  // Машины не телепортируются: при перестройке/расширении города поездка
  // сохраняется, машина перезапускается строго от своего источника (дома
  // агента или Цитадели) и едет тот же маршрут заново по новому графу.
  if (state.lastRevision !== world.revision) {
    state.completedDispatchIds.clear()
    state.lastRevision = world.revision
  }

  const activeIds = new Set(world.activeDispatches.map((d) => d.id))
  for (const existingId of state.vehicles.keys()) {
    if (!activeIds.has(existingId)) {
      state.vehicles.delete(existingId)
    }
  }
  for (const completedId of state.completedDispatchIds) {
    if (!activeIds.has(completedId)) {
      state.completedDispatchIds.delete(completedId)
    }
  }

  let spawnIndex = 0
  for (const dispatch of world.activeDispatches) {
    if (state.vehicles.has(dispatch.id) || state.completedDispatchIds.has(dispatch.id)) {
      spawnIndex += 1
      continue
    }
    const waypoints = resolveDispatchWaypoints(world, graph, dispatch)
    if (waypoints.length < 2) {
      spawnIndex += 1
      continue
    }
    // При одноразовых реальных поездках машина выезжает строго от старта (Цитадели или дома агента);
    // в режиме бесконечной симуляции сдвигаем старт, чтобы машины не скапливались.
    const initialSegment = isOneShot ? 0 : (spawnIndex * 2) % (waypoints.length - 1)
    const startNode = graph.nodes.get(waypoints[initialSegment] ?? '')
    const nextNode = graph.nodes.get(waypoints[initialSegment + 1] ?? '')
    if (!startNode || !nextNode) {
      spawnIndex += 1
      continue
    }
    const initialSegLen = Math.max(1, Math.hypot(nextNode.x - startNode.x, nextNode.y - startNode.y))
    const initialProgress = isOneShot ? 0 : Math.min(initialSegLen * 0.45, ((spawnIndex % 3) + 1) * 18)
    const initEdge = graph.adjacency.get(waypoints[initialSegment] ?? '')?.find((e) => e.toId === waypoints[initialSegment + 1])?.edge
    const initPose = computeLanePose(
      startNode.x,
      startNode.y,
      nextNode.x,
      nextNode.y,
      initialProgress / initialSegLen,
      initEdge?.kind === 'driveway'
    )
    state.vehicles.set(dispatch.id, {
      id: dispatch.id,
      dispatchId: dispatch.id,
      agentId: dispatch.agentId,
      role: dispatch.role,
      cargo: dispatch.cargo,
      isFileAccess: dispatch.cargo === 'file_access',
      // write-поездка: машина выезжает с грузом (изменения файла) и везёт его к дому файла;
      // read-поездка: едет пустой, груз берёт у дома и везёт обратно.
      carryingFileCargo: dispatch.cargo === 'file_access' && dispatch.accessKind === 'write',
      waypoints,
      segmentIndex: initialSegment,
      segmentProgressPx: initialProgress,
      x: initPose.x,
      y: initPose.y,
      angleRad: initPose.angle,
      cornerOffsetX: 0,
      cornerOffsetY: 0,
      opacity: 1,
      waitingAtSignal: false,
      waitingForCarAhead: false
    })
    spawnIndex += 1
  }

  const stepPx = VEHICLE_SPEED_PX_PER_SEC * Math.min(0.1, dtSec) * Math.min(20, Math.max(1, timeScale))
  const arrivedDispatchIds: string[] = []

  for (const vehicle of state.vehicles.values()) {
    const fromId = vehicle.waypoints[vehicle.segmentIndex]
    const toId = vehicle.waypoints[vehicle.segmentIndex + 1]
    if (!fromId || !toId) continue

    const fromNode = graph.nodes.get(fromId)
    const toNode = graph.nodes.get(toId)
    if (!fromNode || !toNode) continue

    const edge = graph.adjacency.get(fromId)?.find((item) => item.toId === toId)?.edge
    const segLen = Math.max(1, edge?.length ?? Math.hypot(toNode.x - fromNode.x, toNode.y - fromNode.y))
    const remaining = segLen - vehicle.segmentProgressPx

    // Проверка локального светофора перед въездом на конкретный перекрёсток `toNode.id`.
    let blockedBySignal = false
    if (
      toNode.kind === 'intersection' &&
      toNode.rayIndex !== undefined &&
      edge &&
      remaining <= VEHICLE_STOP_LINE_PX + stepPx &&
      remaining >= 4
    ) {
      blockedBySignal = !isTrafficGreenForEdgeKind(timeSec, edge.kind, toNode.id)
    }

    // Проверка дистанции до впереди идущей машины:
    // 1) на том же сегменте;
    // 2) на следующем сегменте за узлом `toId` (чтобы не врезаться на стыке сегментов и светофорах);
    // 3) на слияниях/примыканиях (впереди по курсу с тем же направлением).
    // 4) пересечение перекрёстка запрещено, пока он занят другой машиной
    //    (в том числе встречной): машины физически не могут проехать сквозь
    //    друг друга.
    let blockedByAhead = false
    const dirX = Math.cos(vehicle.angleRad)
    const dirY = Math.sin(vehicle.angleRad)
    for (const peer of state.vehicles.values()) {
      if (peer.id === vehicle.id) continue
      const peerFrom = peer.waypoints[peer.segmentIndex]
      const peerTo = peer.waypoints[peer.segmentIndex + 1]
      if (peerFrom === fromId && peerTo === toId) {
        if (
          peer.segmentProgressPx > vehicle.segmentProgressPx &&
          peer.segmentProgressPx - vehicle.segmentProgressPx < VEHICLE_SAFE_HEADWAY_PX
        ) {
          blockedByAhead = true
          break
        }
        continue
      }
      if (peerFrom === toId && peerTo !== fromId) {
        const gapAcrossNode = remaining + peer.segmentProgressPx
        if (gapAcrossNode < VEHICLE_SAFE_HEADWAY_PX) {
          blockedByAhead = true
          break
        }
        continue
      }
      // Узкая подъездная дорога (driveway): встречный разъезд невозможен,
      // ждём, пока встречная машина её покинет.
      if (
        edge?.kind === 'driveway' &&
        peerFrom === toId &&
        peerTo === fromId
      ) {
        blockedByAhead = true
        break
      }
      // Перекрёсток `toId` занят встречной/поперечной машиной: ждать.
      if (
        toNode.kind === 'intersection' &&
        peerFrom === toId &&
        peerTo === fromId &&
        remaining <= VEHICLE_STOP_LINE_PX + stepPx
      ) {
        blockedByAhead = singleLaneConflict(peer, vehicle, remaining, stepPx)
        break
      }
      const relX = peer.x - vehicle.x
      const relY = peer.y - vehicle.y
      const forwardDist = relX * dirX + relY * dirY
      if (forwardDist > 0 && forwardDist < VEHICLE_SAFE_HEADWAY_PX * 0.9) {
        const lateralDist = Math.abs(-relX * dirY + relY * dirX)
        const sameHeading = Math.cos(peer.angleRad - vehicle.angleRad) > 0.45
        if (lateralDist < 8 && sameHeading) {
          blockedByAhead = true
          break
        }
      }
    }

    vehicle.waitingAtSignal = blockedBySignal
    vehicle.waitingForCarAhead = blockedByAhead

    if (!blockedBySignal && !blockedByAhead) {
      let crossedSegment = false
      let curSegLen = segLen
      // Для read-поездки: прибав к дому файла, машина «забирает груз» —
      // содержимое файла — и везёт его обратно агенту.
      if (vehicle.isFileAccess && !vehicle.carryingFileCargo) {
        const midIdx = Math.floor((vehicle.waypoints.length - 1) / 2)
        if (vehicle.segmentIndex + 1 === midIdx && remaining <= Math.max(4, stepPx * 2)) {
          vehicle.carryingFileCargo = true
        }
      }
      vehicle.segmentProgressPx += stepPx
      while (vehicle.segmentProgressPx >= curSegLen) {
        vehicle.segmentProgressPx -= curSegLen
        vehicle.segmentIndex += 1
        crossedSegment = true
        if (vehicle.segmentIndex >= vehicle.waypoints.length - 1) {
          if (isOneShot) {
            arrivedDispatchIds.push(vehicle.dispatchId)
            break
          }
          // Вместо телепорта на старт машина плавно разворачивается и едет обратно по маршруту.
          vehicle.waypoints = [...vehicle.waypoints].reverse()
          vehicle.segmentIndex = 0
          vehicle.segmentProgressPx = 0
          break
        }
        const nFromId = vehicle.waypoints[vehicle.segmentIndex] ?? ''
        const nToId = vehicle.waypoints[vehicle.segmentIndex + 1] ?? ''
        const nFrom = graph.nodes.get(nFromId)
        const nTo = graph.nodes.get(nToId)
        if (!nFrom || !nTo) break
        const nEdge = graph.adjacency.get(nFromId)?.find((item) => item.toId === nToId)?.edge
        curSegLen = Math.max(1, nEdge?.length ?? Math.hypot(nTo.x - nFrom.x, nTo.y - nFrom.y))
      }

      if (crossedSegment) {
        const nextFrom = graph.nodes.get(vehicle.waypoints[vehicle.segmentIndex] ?? '')
        const nextTo = graph.nodes.get(vehicle.waypoints[vehicle.segmentIndex + 1] ?? '')
        if (nextFrom && nextTo) {
          const nextEdge = graph.adjacency.get(nextFrom.id)?.find((item) => item.toId === nextTo.id)?.edge
          const nextLen = Math.max(1, Math.hypot(nextTo.x - nextFrom.x, nextTo.y - nextFrom.y))
          const nextT = Math.max(0, Math.min(1, vehicle.segmentProgressPx / nextLen))
          const nextPose = computeLanePose(
            nextFrom.x,
            nextFrom.y,
            nextTo.x,
            nextTo.y,
            nextT,
            nextEdge?.kind === 'driveway'
          )
          // Запоминаем разницу между текущей позицией и новой полосой, чтобы плавно свести её к 0 без скачка.
          vehicle.cornerOffsetX = vehicle.x - nextPose.x
          vehicle.cornerOffsetY = vehicle.y - nextPose.y
        }
      }
    }

    const curFrom = graph.nodes.get(vehicle.waypoints[vehicle.segmentIndex] ?? '')
    const curTo = graph.nodes.get(vehicle.waypoints[vehicle.segmentIndex + 1] ?? '')
    if (curFrom && curTo) {
      const curEdge = graph.adjacency.get(curFrom.id)?.find((item) => item.toId === curTo.id)?.edge
      const curLen = Math.max(1, Math.hypot(curTo.x - curFrom.x, curTo.y - curFrom.y))
      const t = Math.max(0, Math.min(1, vehicle.segmentProgressPx / curLen))
      const targetPose = computeLanePose(
        curFrom.x,
        curFrom.y,
        curTo.x,
        curTo.y,
        t,
        curEdge?.kind === 'driveway'
      )

      // Непрерывное smoothstep-затухание углового смещения: к концу зоны поворота смещение уже равно 0,
      // поэтому нет резкого переключения режимов и дёрганий на стыках сегментов.
      const blendDist = Math.min(18, curLen * 0.55)
      const u = blendDist > 1e-3 ? Math.max(0, Math.min(1, vehicle.segmentProgressPx / blendDist)) : 1
      const smooth = u * u * (3 - 2 * u)
      const residualWeight = 1 - smooth
      vehicle.x = targetPose.x + vehicle.cornerOffsetX * residualWeight
      vehicle.y = targetPose.y + vehicle.cornerOffsetY * residualWeight
      if (u >= 1) {
        vehicle.cornerOffsetX = 0
        vehicle.cornerOffsetY = 0
      }

      const effectiveDt = Math.min(0.1, dtSec) * Math.min(20, Math.max(1, timeScale))
      const angleAlpha = 1 - Math.exp(-effectiveDt * 12)
      vehicle.angleRad = lerpShortestAngle(vehicle.angleRad, targetPose.angle, angleAlpha)

      // Внутри Цитадели (между центром и воротами) машина скрыта полностью;
      // за гранью любых ворот/зданий плавно появляется и исчезает.
      if (curFrom.kind === 'citadel_hub' || curTo.kind === 'citadel_hub') {
        vehicle.opacity = 0
      } else {
        const fadeDistPx = Math.min(16, curLen * 0.45)
        let opacity = 1
        if (curFrom.kind === 'cell_entry' || curFrom.kind === 'exit_gate') {
          opacity = Math.min(opacity, Math.max(0, Math.min(1, vehicle.segmentProgressPx / Math.max(1, fadeDistPx))))
        }
        if (curTo.kind === 'cell_entry' || curTo.kind === 'exit_gate') {
          const distToEdge = Math.max(0, curLen - vehicle.segmentProgressPx)
          opacity = Math.min(opacity, Math.max(0, Math.min(1, distToEdge / Math.max(1, fadeDistPx))))
        }
        vehicle.opacity = opacity
      }
    }
  }

  if (isOneShot && arrivedDispatchIds.length > 0) {
    for (const dispatchId of arrivedDispatchIds) {
      state.completedDispatchIds.add(dispatchId)
      state.vehicles.delete(dispatchId)
      onDispatchArrived?.(dispatchId)
    }
  }
}
