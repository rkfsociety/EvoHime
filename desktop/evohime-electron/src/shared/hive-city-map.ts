/**
 * Typed projection of the Hive city-archipelago map served by
 * `evohime-hive-daemon` over the observation control pipe (plan 199.2/199.3).
 *
 * This module mirrors the serde contract of
 * `crates/evohime-hive/src/city_map.rs` (fields stay snake_case, enums are
 * `rename_all = "snake_case"`) and must stay free of Node and Electron
 * imports: it is compiled into the sandboxed renderer bundle.
 */

export const HIVE_CITY_MAP_SCHEMA_VERSION = 2 as const

/** Ceiling of one incoming daemon frame: strictly above the 256 KiB
 * serialization ceiling and strictly below the 4 MiB Core frame limit. */
export const MAX_CITY_MAP_FRAME_BYTES = 512 * 1024

export type CityIslandRole = 'capital' | 'satellite'

export type CityIslandSource = 'live_workspace' | 'embedded_manifest'

export type CityIslandStatus = 'ready' | 'unavailable' | 'partial' | 'stale'

export type CityIslandUnavailableReason =
  | 'repo_not_found'
  | 'repo_unreadable'
  | 'permission_denied'
  | 'invalid_manifest'
  | 'scan_timeout'
  | 'scan_limit'

export type CityEcosystem =
  | 'rust'
  | 'node'
  | 'python'
  | 'go'
  | 'dotnet'
  | 'mixed'
  | 'generic'

export type CityDistrictKind =
  | 'core'
  | 'shell'
  | 'memory'
  | 'tools'
  | 'voice'
  | 'runtime'
  | 'app'
  | 'packages'
  | 'docs'
  | 'other'

export type CityBuildingKind =
  | 'citadel'
  | 'service'
  | 'library'
  | 'ui'
  | 'storage'
  | 'gateway'
  | 'worker'
  | 'docs'
  | 'module'

export type CityEdgeKind = 'dependency' | 'ipc' | 'runtime'

export interface CityDistrict {
  readonly id: string
  readonly label: string
  readonly kind: CityDistrictKind
}

export interface CityBuilding {
  /** Normalized relative POSIX path of the module (`crates/evohime-hive`). */
  readonly id: string
  readonly name: string
  readonly district_id: string
  readonly kind: CityBuildingKind
  readonly relative_path: string
  readonly file_count: number
  readonly line_count: number
  /** Integer building height in basis points (`150..=1000`). */
  readonly height_weight_bp: number
  readonly language: string
}

export interface CityEdge {
  readonly from_id: string
  readonly to_id: string
  readonly kind: CityEdgeKind
  /** Saturated visual weight (`1..=100`). */
  readonly weight: number
}

export interface CityIsland {
  /** Stable public id (`capital-evohime` or `sat-<16 hex>`). */
  readonly id: string
  readonly name: string
  readonly role: CityIslandRole
  readonly source: CityIslandSource
  readonly workspace_key?: string
  readonly status: CityIslandStatus
  readonly reason: CityIslandUnavailableReason | null
  readonly ecosystem: CityEcosystem
  readonly structure_hash: string
  readonly revision_hash: string
  /** Deterministic accent hue in degrees `0..=359`. */
  readonly accent_hue: number
  readonly districts: readonly CityDistrict[]
  readonly buildings: readonly CityBuilding[]
  readonly edges: readonly CityEdge[]
  readonly total_files: number
  readonly total_lines: number
}

export interface HiveCityMapSnapshot {
  readonly schema_version: number
  readonly generated_at_ms: number
  /** Deterministic snapshot revision hash (32 lowercase hex chars). */
  readonly revision_hash: string
  readonly capital: CityIsland
  readonly satellites: readonly CityIsland[]
}

/**
 * Typed result of one `hive.getCityMap` request. `available: false` covers
 * every degradation: the daemon is not running, the pipe timed out, the frame
 * was malformed, or an older daemon answered the canonical
 * `invalid_request` error frame.
 */
export type HiveCityMapOutcome =
  | { readonly available: true; readonly snapshot: HiveCityMapSnapshot }
  | { readonly available: false; readonly snapshot: null }

const CITY_ISLAND_ROLES: readonly CityIslandRole[] = ['capital', 'satellite']
const CITY_ISLAND_SOURCES: readonly CityIslandSource[] = ['live_workspace', 'embedded_manifest']
const CITY_ISLAND_STATUSES: readonly CityIslandStatus[] = ['ready', 'unavailable', 'partial', 'stale']
const CITY_ISLAND_REASONS: readonly CityIslandUnavailableReason[] = [
  'repo_not_found',
  'repo_unreadable',
  'permission_denied',
  'invalid_manifest',
  'scan_timeout',
  'scan_limit'
]
const CITY_ECOSYSTEMS: readonly CityEcosystem[] = [
  'rust',
  'node',
  'python',
  'go',
  'dotnet',
  'mixed',
  'generic'
]
const CITY_DISTRICT_KINDS: readonly CityDistrictKind[] = [
  'core',
  'shell',
  'memory',
  'tools',
  'voice',
  'runtime',
  'app',
  'packages',
  'docs',
  'other'
]
const CITY_BUILDING_KINDS: readonly CityBuildingKind[] = [
  'citadel',
  'service',
  'library',
  'ui',
  'storage',
  'gateway',
  'worker',
  'docs',
  'module'
]
const CITY_EDGE_KINDS: readonly CityEdgeKind[] = ['dependency', 'ipc', 'runtime']

/** Architectural bounding of untrusted payload parts (plan 199.3). */
const MAX_ISLANDS = 13
const MAX_DISTRICTS_PER_ISLAND = 16
const MAX_BUILDINGS_PER_ISLAND = 192
const MAX_EDGES_PER_ISLAND = 512
const MAX_ID_CHARS = 256
const MAX_LABEL_CHARS = 256
const MAX_HASH_CHARS = 64

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function boundedString(value: unknown, maxChars: number): string | null {
  return typeof value === 'string' && value.length <= maxChars ? value : null
}

function enumValue<T extends string>(value: unknown, allowed: readonly T[]): T | null {
  return typeof value === 'string' && (allowed as readonly string[]).includes(value)
    ? (value as T)
    : null
}

function boundedCount(value: unknown, max: number): number | null {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= max
    ? value
    : null
}

function parseDistrict(value: unknown): CityDistrict | null {
  if (!isRecord(value)) return null
  const id = boundedString(value['id'], MAX_ID_CHARS)
  const label = boundedString(value['label'], MAX_LABEL_CHARS)
  const kind = enumValue(value['kind'], CITY_DISTRICT_KINDS)
  if (id === null || label === null || kind === null) return null
  return { id, label, kind }
}

function parseBuilding(value: unknown): CityBuilding | null {
  if (!isRecord(value)) return null
  const id = boundedString(value['id'], MAX_ID_CHARS)
  const name = boundedString(value['name'], MAX_LABEL_CHARS)
  const districtId = boundedString(value['district_id'], MAX_ID_CHARS)
  const kind = enumValue(value['kind'], CITY_BUILDING_KINDS)
  const relativePath = boundedString(value['relative_path'], MAX_ID_CHARS)
  const fileCount = boundedCount(value['file_count'], 2 ** 32 - 1)
  const lineCount = boundedCount(value['line_count'], 2 ** 53 - 1)
  const heightWeightBp = boundedCount(value['height_weight_bp'], 65_535)
  const language = boundedString(value['language'], 64)
  if (
    id === null ||
    name === null ||
    districtId === null ||
    kind === null ||
    relativePath === null ||
    fileCount === null ||
    lineCount === null ||
    heightWeightBp === null ||
    language === null
  ) {
    return null
  }
  return {
    id,
    name,
    district_id: districtId,
    kind,
    relative_path: relativePath,
    file_count: fileCount,
    line_count: lineCount,
    height_weight_bp: heightWeightBp,
    language
  }
}

function parseEdge(value: unknown): CityEdge | null {
  if (!isRecord(value)) return null
  const fromId = boundedString(value['from_id'], MAX_ID_CHARS)
  const toId = boundedString(value['to_id'], MAX_ID_CHARS)
  const kind = enumValue(value['kind'], CITY_EDGE_KINDS)
  const weight = boundedCount(value['weight'], 100)
  if (fromId === null || toId === null || kind === null || weight === null) return null
  return { from_id: fromId, to_id: toId, kind, weight }
}

function parseIsland(value: unknown): CityIsland | null {
  if (!isRecord(value)) return null
  const id = boundedString(value['id'], MAX_ID_CHARS)
  const name = boundedString(value['name'], MAX_LABEL_CHARS)
  const role = enumValue(value['role'], CITY_ISLAND_ROLES)
  const source = enumValue(value['source'], CITY_ISLAND_SOURCES)
  const status = enumValue(value['status'], CITY_ISLAND_STATUSES)
  const workspaceKey = value['workspace_key']
  if (workspaceKey !== undefined && (typeof workspaceKey !== 'string' || !/^[0-9a-f]{32}$/.test(workspaceKey))) return null
  const reasonValue = value['reason']
  const reason =
    reasonValue === undefined || reasonValue === null
      ? null
      : enumValue(reasonValue, CITY_ISLAND_REASONS)
  const ecosystem = enumValue(value['ecosystem'], CITY_ECOSYSTEMS)
  const structureHash = boundedString(value['structure_hash'], MAX_HASH_CHARS)
  const revisionHash = boundedString(value['revision_hash'], MAX_HASH_CHARS)
  const accentHue = boundedCount(value['accent_hue'], 359)
  const totalFiles = boundedCount(value['total_files'], 2 ** 32 - 1)
  const totalLines = boundedCount(value['total_lines'], 2 ** 53 - 1)
  if (
    id === null ||
    name === null ||
    role === null ||
    source === null ||
    status === null ||
    ecosystem === null ||
    structureHash === null ||
    revisionHash === null ||
    accentHue === null ||
    totalFiles === null ||
    totalLines === null
  ) {
    return null
  }
  if (reasonValue !== undefined && reasonValue !== null && reason === null) {
    return null
  }

  const districtsRaw = value['districts']
  const buildingsRaw = value['buildings']
  const edgesRaw = value['edges']
  if (
    !Array.isArray(districtsRaw) ||
    !Array.isArray(buildingsRaw) ||
    !Array.isArray(edgesRaw) ||
    districtsRaw.length > MAX_DISTRICTS_PER_ISLAND ||
    buildingsRaw.length > MAX_BUILDINGS_PER_ISLAND ||
    edgesRaw.length > MAX_EDGES_PER_ISLAND
  ) {
    return null
  }

  const districtIds = new Set<string>()
  const districts: CityDistrict[] = []
  for (const raw of districtsRaw) {
    const district = parseDistrict(raw)
    if (district === null) return null
    districtIds.add(district.id)
    districts.push(district)
  }

  const buildings: CityBuilding[] = []
  const buildingIds = new Set<string>()
  for (const raw of buildingsRaw) {
    const building = parseBuilding(raw)
    if (building === null || !districtIds.has(building.district_id)) return null
    buildingIds.add(building.id)
    buildings.push(building)
  }

  const edges: CityEdge[] = []
  for (const raw of edgesRaw) {
    const edge = parseEdge(raw)
    if (edge === null || !buildingIds.has(edge.from_id) || !buildingIds.has(edge.to_id)) return null
    edges.push(edge)
  }

  return {
    id,
    name,
    role,
    source,
    ...(typeof workspaceKey === 'string' ? { workspace_key: workspaceKey } : {}),
    status,
    reason,
    ecosystem,
    structure_hash: structureHash,
    revision_hash: revisionHash,
    accent_hue: accentHue,
    districts,
    buildings,
    edges,
    total_files: totalFiles,
    total_lines: totalLines
  }
}

/**
 * Strict structural validation of one decoded daemon frame. Returns `null`
 * for every malformed input: the client maps it to `unavailable`.
 */
export function parseHiveCityMapSnapshot(value: unknown): HiveCityMapSnapshot | null {
  if (!isRecord(value)) return null
  const schemaVersion = value['schema_version']
  if (schemaVersion !== 1 && schemaVersion !== HIVE_CITY_MAP_SCHEMA_VERSION) return null
  const generatedAtMs = value['generated_at_ms']
  const revisionHash = boundedString(value['revision_hash'], MAX_HASH_CHARS)
  if (
    typeof generatedAtMs !== 'number' ||
    !Number.isInteger(generatedAtMs) ||
    Math.abs(generatedAtMs) > 8.64e15 ||
    revisionHash === null
  ) {
    return null
  }
  const capital = parseIsland(value['capital'])
  if (capital === null || capital.role !== 'capital') return null
  if (schemaVersion === 1 && (capital.workspace_key !== undefined || capital.status === 'partial' || capital.status === 'stale' || capital.reason === 'scan_limit')) return null
  if (schemaVersion === 2 && ((capital.status === 'ready') !== (capital.reason === null))) return null
  const satellitesRaw = value['satellites']
  if (!Array.isArray(satellitesRaw) || satellitesRaw.length >= MAX_ISLANDS) return null
  const satellites: CityIsland[] = []
  const islandIds = new Set<string>([capital.id])
  for (const raw of satellitesRaw) {
    const island = parseIsland(raw)
    if (island === null || island.role !== 'satellite' || islandIds.has(island.id)) return null
    if (schemaVersion === 1 && (island.workspace_key !== undefined || island.status === 'partial' || island.status === 'stale' || island.reason === 'scan_limit')) return null
    if (schemaVersion === 2 && ((island.status === 'ready') !== (island.reason === null))) return null
    islandIds.add(island.id)
    satellites.push(island)
  }
  return {
    schema_version: schemaVersion,
    generated_at_ms: generatedAtMs,
    revision_hash: revisionHash,
    capital,
    satellites
  }
}

 /** FNV-1a (32-bit) of a string; mirrors the Rust side for stable layout seeds. */
export function fnv1a32(text: string): number {
  let hash = 0x811c9dc5
  for (let index = 0; index < text.length; index += 1) {
    hash ^= text.charCodeAt(index)
    hash = Math.imul(hash, 0x01000193) >>> 0
  }
  return hash >>> 0
}

/**
 * Curated display hues for island accents (deterministic, client-side only).
 * The raw `accent_hue` from the daemon is a plain hash bucket (0..359) and can
 * land on muddy yellow-greens that clash with the shell palette; here the
 * capital always wears the amber of the EVA CORE accent, and satellites pick
 * from UI-consistent blue/violet/teal hues.
 */
const DISPLAY_HUES: readonly number[] = [218, 262, 162, 200, 288, 172]

/** Display accent hue of an island; deterministic per island id and role. */
export function displayIslandHue(islandId: string, role: string): number {
  if (role === 'capital') return 42
  return DISPLAY_HUES[fnv1a32(islandId) % DISPLAY_HUES.length] ?? 218
}

export interface CityBuildingView {
  readonly building: CityBuilding
  /** Deterministic slot `(x, z)` inside the island, in island units. */
  readonly x: number
  readonly z: number
  /** Deterministic height in island units (`height_weight_bp / 1000`). */
  readonly height: number
  readonly isEdgeTarget: boolean
}

export interface CityIslandView {
  readonly island: CityIsland
  /** Island centre on the archipelago plane (world units, capital at origin). */
  readonly x: number
  readonly z: number
  /** Bounding radius of the laid-out city (world units). */
  readonly radius: number
  readonly buildings: readonly CityBuildingView[]
  readonly phase: IslandLifecyclePhase
}

export type IslandLifecyclePhase = 'entering' | 'active' | 'exiting'


const DISTRICT_ORDER: readonly string[] = [
  'core',
  'runtime',
  'memory',
  'tools',
  'shell',
  'ui',
  'voice',
  'app',
  'packages',
  'docs',
  'other'
]

function districtOrderIndex(kind: string): number {
  const index = DISTRICT_ORDER.indexOf(kind)
  return index === -1 ? DISTRICT_ORDER.length : index
}

/**
 * Радиус кольца домов работников департаментов в столице. Кольцо живёт между
 * башней Королевы (центр) и кварталами модулей проекта, поэтому радиус слегка
 * растёт с числом лотов, но остаётся внутри [`CAPITAL_TOWER_INNER_RADIUS`].
 */
export function capitalHouseRingRadius(total: number): number {
  return Math.max(4.6, (Math.max(1, total) * 1.52) / (Math.PI * 2) * 1.12)
}

/**
 * Динамический радиус Главного кольцевого проспекта столицы: при росте числа домов
 * агентов кольцо проспекта отодвигается наружу, сохраняя зазор под надписи секторов.
 */
export function capitalMainAvenueRadius(totalHouses: number): number {
  return Math.max(7.2, capitalHouseRingRadius(totalHouses) + 2.32)
}

/**
 * Динамический внутренний радиус кварталов столицы: при росте числа домов
 * агентов кольцо модулей автоматически отодвигается наружу, чтобы город
 * масштабировался без наложений.
 */
export function capitalInnerRadius(totalHouses: number): number {
  return Math.max(CAPITAL_TOWER_INNER_RADIUS, capitalMainAvenueRadius(totalHouses) + 0.4)
}

/**
 * Угол дома департамента на кольце столицы. Распределяет дома равномерно по
 * полному кругу `360°` (при виде сверху слепых зон за шпилем больше нет).
 */
export function capitalHouseAngle(slot: number, total: number): number {
  return Math.PI * 0.5 + ((slot + 0.5) / Math.max(1, total)) * Math.PI * 2
}

/**
 * Внутренний радиус столицы, свободный от кварталов проекта: все модульные
 * башни капитального острова выталкиваются за него, уступая центр башне
 * Королевы и кольцу домов работников.
 */
export const CAPITAL_TOWER_INNER_RADIUS = 7.6
export const SATELLITE_MAIN_AVENUE_RADIUS = 2.6

/**
 * Shared deterministic island renderer model: sorted districts, a compact
 * building grid grouped by district, and seeded jitter. Both the SVG 2D
 * renderer and the WebGL renderer consume this layout, so both modes always
 * draw the same city.
 */
export interface CityLayoutOptions {
  readonly optimizeByQueen?: boolean | undefined
  readonly totalHouses?: number | undefined
}

export interface CityLayoutEfficiency {
  readonly avgEdgeDistance: number
  readonly avgGateDistance: number
}

/**
 * Оптимизирует порядок департаментов для сокращения пробега машин Королевы:
 * наиболее загруженные департаменты размещаются ближе к воротам (углы у ±0 от π/2).
 */
export function optimizeDepartmentOrder<
  T extends { readonly key: string; readonly activeCount: number; readonly maxCapacity: number }
>(departments: readonly T[], optimizeByQueen: boolean): readonly T[] {
  if (!optimizeByQueen) {
    return [...departments].sort((left, right) => left.key.localeCompare(right.key))
  }
  const byLoad = [...departments].sort((left, right) => {
    const loadDiff = right.activeCount - left.activeCount
    if (loadDiff !== 0) return loadDiff
    const ratioDiff =
      right.activeCount / Math.max(1, right.maxCapacity) -
      left.activeCount / Math.max(1, left.maxCapacity)
    if (Math.abs(ratioDiff) > 1e-6) return ratioDiff
    return left.key.localeCompare(right.key)
  })
  // Чередуем размещение у начала (справа от ворот) и у конца (слева от ворот),
  // чтобы самые активные секторы были ближе всего к воротам Королевы.
  const head: T[] = []
  const tail: T[] = []
  byLoad.forEach((item, index) => {
    if (index % 2 === 0) head.push(item)
    else tail.unshift(item)
  })
  return [...head, ...tail]
}

/** Измеряет среднюю длину связей между зданиями и взвешенную по трафику дистанцию до ворот Королевы. */
export function computeCityLayoutEfficiency(view: CityIslandView): CityLayoutEfficiency {
  const byId = new Map<string, CityBuildingView>()
  for (const b of view.buildings) {
    byId.set(b.building.id, b)
  }
  const edgeDegree = new Map<string, number>()
  let edgeSum = 0
  let edgeCount = 0
  for (const edge of view.island.edges) {
    edgeDegree.set(edge.from_id, (edgeDegree.get(edge.from_id) ?? 0) + 1)
    edgeDegree.set(edge.to_id, (edgeDegree.get(edge.to_id) ?? 0) + 1)
    const from = byId.get(edge.from_id)
    const to = byId.get(edge.to_id)
    if (!from || !to) continue
    edgeSum += Math.hypot(to.x - from.x, to.z - from.z)
    edgeCount += 1
  }
  const gateAngle =
    view.island.role === 'capital'
      ? Math.PI / 2
      : view.x !== 0 || view.z !== 0
        ? Math.atan2(-view.z, -view.x)
        : Math.PI / 2
  const gateR = view.island.role === 'capital' ? CAPITAL_TOWER_INNER_RADIUS : view.radius * 0.78
  const gateX = Math.cos(gateAngle) * gateR
  const gateZ = Math.sin(gateAngle) * gateR
  let gateWeightedSum = 0
  let weightSum = 0
  for (const b of view.buildings) {
    if (b.building.kind === 'citadel') continue
    const w = (edgeDegree.get(b.building.id) ?? 0) + 1
    gateWeightedSum += Math.hypot(b.x - gateX, b.z - gateZ) * w
    weightSum += w
  }
  return {
    avgEdgeDistance: edgeCount > 0 ? edgeSum / edgeCount : 0,
    avgGateDistance: weightSum > 0 ? gateWeightedSum / weightSum : 0
  }
}

export function buildCityMapView(
  snapshot: HiveCityMapSnapshot,
  phases: ReadonlyMap<string, IslandLifecyclePhase> | null = null,
  options?: CityLayoutOptions
): { readonly capital: CityIslandView; readonly satellites: readonly CityIslandView[] } {
  const phaseOf = (islandId: string): IslandLifecyclePhase =>
    phases?.get(islandId) ?? 'active'

  const capital = buildIslandView(snapshot.capital, 0, 0, phaseOf(snapshot.capital.id), options)

  const visible = snapshot.satellites.filter(
    (island) => phases === null || phases.get(island.id) !== undefined
  )
  // Сотовая (гексагональная) раскладка городов-спутников вокруг столицы:
  // плоские грани соседних шестиугольников обращены строго друг к другу.
  const hexFaceAngles = [
    Math.PI / 6,
    (5 * Math.PI) / 6,
    -Math.PI / 2,
    -Math.PI / 6,
    (-5 * Math.PI) / 6,
    Math.PI / 2
  ] as const
  const prebuiltSatellites = visible.map((island) =>
    buildIslandView(island, 0, 0, phaseOf(island.id), options)
  )
  const firstRingMaxR = prebuiltSatellites
    .slice(0, 6)
    .reduce((max, item) => Math.max(max, item.radius), 4)
  const hexApothem = Math.cos(Math.PI / 6)
  const ring1Distance = (capital.radius + firstRingMaxR) * hexApothem + 3.8

  const satellites: CityIslandView[] = prebuiltSatellites.map((satView, index) => {
    let x = 0
    let z = 0
    if (index < 6) {
      const angle = hexFaceAngles[index] ?? 0
      x = Math.cos(angle) * ring1Distance
      z = Math.sin(angle) * ring1Distance
    } else {
      const outerSlot = index - 6
      const outerCount = Math.max(1, prebuiltSatellites.length - 6)
      const angle = (2 * Math.PI * outerSlot) / outerCount + Math.PI / 6
      const outerDistance = ring1Distance * 1.78 + satView.radius * hexApothem
      x = Math.cos(angle) * outerDistance
      z = Math.sin(angle) * outerDistance
    }
    return buildIslandView(satView.island, x, z, phaseOf(satView.island.id), options)
  })

  return { capital, satellites }
}

function buildIslandView(
  island: CityIsland,
  x: number,
  z: number,
  phase: IslandLifecyclePhase,
  options?: CityLayoutOptions
): CityIslandView {
  const districtRank = new Map<string, number>()
  island.districts.forEach((district, index) => {
    districtRank.set(district.id, districtOrderIndex(district.kind) * 1000 + index)
  })

  const optimizeByQueen = options?.optimizeByQueen === true
  const edgeDegree = new Map<string, number>()
  if (optimizeByQueen) {
    for (const edge of island.edges) {
      edgeDegree.set(edge.from_id, (edgeDegree.get(edge.from_id) ?? 0) + 1)
      edgeDegree.set(edge.to_id, (edgeDegree.get(edge.to_id) ?? 0) + 1)
    }
  }

  const ordered = [...island.buildings].sort((left, right) => {
    if (optimizeByQueen) {
      const leftScore = (edgeDegree.get(left.id) ?? 0) * 500 + left.height_weight_bp
      const rightScore = (edgeDegree.get(right.id) ?? 0) * 500 + right.height_weight_bp
      if (rightScore !== leftScore) return rightScore - leftScore
    }
    const leftRank = districtRank.get(left.district_id) ?? 99_000
    const rightRank = districtRank.get(right.district_id) ?? 99_000
    return leftRank - rightRank || (left.id < right.id ? -1 : left.id > right.id ? 1 : 0)
  })

  // Цитадель(и) Королевы занимают точный центр города, вне сетки кварталов.
  const citadels = ordered.filter((item) => item.kind === 'citadel')
  const quarter = ordered.filter((item) => item.kind !== 'citadel')

  const buildings: CityBuildingView[] = []
  citadels.forEach((building, index) => {
    // Первая цитадель рисуется башней Королевы (QueenTower3D) и обязана стоять
    // в точном центре города, соосно кольцам, воротам и спиц-сетке: все круги
    // города рисуются от центра острова, поэтому и башня должна быть в нём.
    // Данные часто дают две цитадели (evohime-core и evohime-hive): остальные
    // образуют компактный дворец вплотную к центру (сами башни не рисуются).
    const angle = (2 * Math.PI * index) / Math.max(1, citadels.length)
    const offset = index === 0 ? 0 : 0.8
    buildings.push({
      building,
      x: Math.cos(angle) * offset,
      z: Math.sin(angle) * offset,
      height: Math.max(0.15, building.height_weight_bp / 1000),
      isEdgeTarget: false
    })
  })

  const isCapital = island.role === 'capital'
  const innerRadius = isCapital ? capitalInnerRadius(options?.totalHouses ?? 0) : CAPITAL_TOWER_INNER_RADIUS
  /** Радиус самого внешнего кольца радиальной застройки города. */
  let outerRingRadius = isCapital ? innerRadius + 0.8 : SATELLITE_MAIN_AVENUE_RADIUS
  const gateAngle = isCapital
    ? Math.PI * 0.5
    : x !== 0 || z !== 0
      ? Math.atan2(-z, -x)
      : Math.PI * 0.5

  if (quarter.length > 0) {
    // Единая радиально-кольцевая застройка Королевы для всех городов:
    // кольца кварталов вокруг центра города со свободным проездом от главных ворот / магистрали.
    // Углы зданий задаются общей сеткой спиц для всех колец: каждое кольцо
    // занимает спицы с постоянным шагом (stride), поэтому столбцы кварталов
    // сходятся в прямые лучи и город читается выровненным, а не смятой сеткой.
    const ringStart = isCapital ? innerRadius + 1.2 : SATELLITE_MAIN_AVENUE_RADIUS + 1.6
    const ringStep = 3.2
    const spokesTotal = 32
    const spokeArc = (2 * Math.PI) / spokesTotal
    // Ворота: свободный коридор по центру въезда. Сетка сдвинута на полслота
    // от направления ворот, поэтому коридор просто выкалывает по два спица-
    // слота с каждой стороны, а спицы никогда не попадают на кардинальные
    // коннекторы развязок (RING_CONNECTOR_ANGLES кратны четвертям окружности,
    // тогда как спицы сдвинуты на полслота).
    const gateHalfGap = Math.min(
      Math.PI * 0.42,
      Math.max((isCapital ? 1.7 : 1.5) / Math.max(1, ringStart), 2 * spokeArc)
    )
    const freeSpokes: number[] = []
    for (let t = 0; t < spokesTotal; t += 1) {
      // Угол спицы относительно ворот; сетка сдвинута на полслота.
      const spokeOffset = ((t + 0.5) / spokesTotal) * 2 * Math.PI
      const distanceFromGate = Math.min(spokeOffset, 2 * Math.PI - spokeOffset)
      if (distanceFromGate >= gateHalfGap) freeSpokes.push(t)
    }
    let ringRadius = ringStart
    let offset = 0
    while (offset < quarter.length) {
      const stride = Math.max(
        1,
        Math.ceil(((isCapital ? 2.8 : 2.6) * spokesTotal) / (2 * Math.PI * ringRadius))
      )
      let countOnRing = Math.max(
        isCapital ? 8 : 4,
        Math.floor(freeSpokes.length / stride),
        1
      )
      countOnRing = Math.min(countOnRing, quarter.length - offset)
      const slice = quarter.slice(offset, offset + countOnRing)
      // В режиме оптимизации Королевы самые приоритетные здания ставятся симметрично
      // ближе всего к прямому въездному проспекту, оставляя проезд свободным.
      const orderedRingSlice = optimizeByQueen
        ? (() => {
            const arranged: CityBuilding[] = new Array(countOnRing)
            slice.forEach((item, idx) => {
              const targetIdx = idx % 2 === 0 ? idx / 2 : countOnRing - 1 - Math.floor(idx / 2)
              arranged[targetIdx] = item
            })
            return arranged
          })()
        : slice
      // Блок спиц кольца строится с постоянным шагом `stride` и центрируется
      // на дуге напротив ворот — соседние кольца с тем же stride занимают
      // те же спицы, поэтому застройка сходится в лучи.
      const usedSlots = countOnRing * stride
      const startSlot = Math.floor((freeSpokes.length - Math.min(usedSlots, freeSpokes.length)) / 2)
      for (let i = 0; i < countOnRing; i += 1) {
        const building = orderedRingSlice[i]
        if (!building) continue
        const spokeT = freeSpokes[startSlot + i * stride]
        if (spokeT === undefined) continue
        const angle = gateAngle + ((spokeT + 0.5) / spokesTotal) * 2 * Math.PI
        buildings.push({
          building,
          x: Math.cos(angle) * ringRadius,
          z: Math.sin(angle) * ringRadius,
          height: Math.max(0.15, building.height_weight_bp / 1000),
          isEdgeTarget: false
        })
      }
      offset += countOnRing
      if (offset < quarter.length) {
        ringRadius += ringStep
      }
    }
    outerRingRadius = ringRadius
  }

  // Шестиугольная плита вписана в окружность радиуса R, её апофема равна R * cos(30°).
  // Умножаем на 1 / cos(30°), чтобы крайние башни стояли на платформе с запасом.
  const hexApothemFactor = 1 / Math.cos(Math.PI / 6)
  const layoutRadius = Math.max(
    isCapital ? 4.8 : 6.2,
    (outerRingRadius + (isCapital ? 3.0 : 2.4)) * hexApothemFactor
  )
  const radius = layoutRadius

  return { island, x, z, radius, buildings, phase }
}

export const CITY_MAP_MAX_SATELLITES = 12

// ---------------------------------------------------------------------------
// План 200: Сотовая архитектура Улья, конвейер Королевы и 2D-симуляция
// ---------------------------------------------------------------------------

/** Вместимость сектора агента в демонстрационной сцене. */
export const HONEYCOMB_SECTOR_CAPACITY = 3 as const
export const HONEYCOMB_MIN_CITADEL_EXITS = 1 as const
export const HONEYCOMB_MAX_CITADEL_EXITS = 6 as const

export type HoneycombAgentRole =
  string

export type HoneycombPulseKind =
  | 'task'
  | 'report'
  | 'analysis'
  | 'decision'
  | 'file_access'

export interface HoneycombHexCoord {
  readonly q: number
  readonly r: number
}

export interface HoneycombAgent {
  readonly id: string
  readonly name: string
  readonly role: HoneycombAgentRole
  readonly sectorId: string
  /** Тема/направление, в рамках которого агент хранит контекст и переиспользуется. */
  readonly topic: string
  readonly busy: boolean
  readonly activeTripId: string | null
}

export interface HoneycombSector {
  readonly id: string
  readonly cityId: string
  readonly coord: HoneycombHexCoord
  readonly ring: 1
  readonly label: string
  /** Специализация сектора: в одном секторе живут только агенты одинаковой роли. */
  readonly role: HoneycombAgentRole
  readonly capacity: number
  readonly agents: readonly HoneycombAgent[]
}

export interface HoneycombModuleNode {
  readonly id: string
  readonly cityId: string
  readonly coord: HoneycombHexCoord
  /** Кольцо >= 2: структура изучаемого проекта. */
  readonly ring: number
  readonly name: string
  readonly kind: string
  readonly sectorId: string
  readonly sectorLabel: string
  readonly sectorHue: number
  readonly relativePath: string
  readonly fileCount: number
  readonly lineCount: number
  readonly language: string
  /** Относительные пути файлов модуля (1 файл = 1 дом), отсортированы. */
  readonly fileHouses?: readonly string[] | undefined
}

export interface HoneycombEdge {
  readonly id: string
  readonly cityId: string
  readonly fromId: string
  readonly toId: string
  readonly kind: CityEdgeKind
  readonly active: boolean
}

export interface HoneycombIntercityLink {
  readonly id: string
  readonly fromCityId: string
  readonly toCityId: string
  /** Внешние (последние) кольца, через которые соединяются города. */
  readonly fromRing: number
  readonly toRing: number
}

export interface HoneycombPulseDispatch {
  readonly id: string
  readonly cityId: string
  readonly agentId: string
  readonly role: HoneycombAgentRole
  readonly pulseKind: HoneycombPulseKind
  readonly fromNodeId: string
  readonly toNodeId: string
  /** Путь к файлу для импульсов `file_access` (обращение агента к модулю). */
  readonly filePath?: string | undefined
  /** Род файлового обращения (`read`/`write`). */
  readonly accessKind?: string | undefined
  readonly startedAtMs: number
}

/** Minimal live Hive projection used to cap active pulses to active agents. */
export interface ActiveHiveAgentReference {
  readonly id?: string
  readonly displayName?: string
  readonly role: string
  readonly currentAction?: string
}

/** Selects agents for a project without assigning ambiguous legacy agents to it. */
export function activeAgentsForProject<T extends { readonly projectId?: string }>(
  agents: readonly T[], projectId: string | undefined, projectCount: number
): readonly T[] {
  return agents.filter((agent) =>
    (projectId !== undefined && agent.projectId === projectId) ||
    (!agent.projectId && projectCount <= 1)
  )
}

function districtHue(districtId: string, baseHue: number): number {
  let hash = 0
  for (const char of districtId) hash = (hash * 31 + char.charCodeAt(0)) % 360
  return (baseHue + hash) % 360
}

/** Projects the daemon's read-only architecture scan into the live city layout. */
export function applyCityIslandToHoneycombCity(
  island: CityIsland,
  city: HoneycombCity
): HoneycombCity {
  const districtById = new Map(island.districts.map((district) => [district.id, district] as const))
  const liveByPath = new Map(
    city.modules.map((module) => [module.relativePath.replace(/\\/g, '/'), module] as const)
  )
  const scannedModules = island.buildings.map((building, index): HoneycombModuleNode => {
    const district = districtById.get(building.district_id)
    const liveModule = liveByPath.get(building.relative_path.replace(/\\/g, '/'))
    return {
      id: liveModule?.id ?? building.id,
      cityId: city.id,
      coord: { q: index, r: 0 },
      ring: 2,
      name: building.name,
      kind: building.kind,
      sectorId: liveModule?.sectorId ?? building.district_id,
      sectorLabel: liveModule?.sectorLabel ?? district?.label ?? building.district_id,
      sectorHue: liveModule?.sectorHue ?? districtHue(building.district_id, island.accent_hue),
      relativePath: building.relative_path,
      fileCount: building.file_count,
      lineCount: building.line_count,
      language: building.language,
      ...(liveModule?.fileHouses ? { fileHouses: liveModule.fileHouses } : {})
    }
  })
  const moduleIdByScanId = new Map(
    island.buildings.map((building, index) => [building.id, scannedModules[index]!.id] as const)
  )
  const edges = island.edges.map((edge, index) => ({
    id: `city-map-edge-${index}`,
    cityId: city.id,
    fromId: moduleIdByScanId.get(edge.from_id) ?? edge.from_id,
    toId: moduleIdByScanId.get(edge.to_id) ?? edge.to_id,
    kind: edge.kind,
    active: false
  }))

  return { ...city, modules: scannedModules, edges }
}

/** Matches Rust's FNV-1a 128-bit hash of the exact configured workspace reference. */
export function cityWorkspaceKey(path: string): string {
  let hash = 0x6c62272e07bb014262b821756295c58dn
  for (const byte of new TextEncoder().encode(path.trim())) {
    hash = BigInt.asUintN(128, (hash ^ BigInt(byte)) * 0x0000010000000000000000000000013bn)
  }
  return hash.toString(16).padStart(32, '0')
}

/** Selects only the bound workspace when supported by the daemon.
 * Older daemon snapshots are resolved only when the legacy name is unique.
 */
export function findCityIslandForProject(
  snapshot: HiveCityMapSnapshot,
  projectName: string | undefined,
  projectIndex: number,
  projectPath?: string
): CityIsland | null {
  const islands = [snapshot.capital, ...snapshot.satellites]
  if (snapshot.schema_version >= 2) {
    if (!projectPath?.trim()) {
      return projectName === undefined && projectIndex <= 0 &&
        snapshot.capital.source === 'embedded_manifest' && snapshot.capital.workspace_key === undefined
        ? snapshot.capital : null
    }
    const key = cityWorkspaceKey(projectPath)
    const matching = islands.filter((island) => island.workspace_key === key)
    return matching.length === 1 ? matching[0]! : null
  }
  if (projectIndex <= 0) return snapshot.capital
  const normalizedName = projectName?.trim().toLowerCase()
  if (!normalizedName) return null
  const matching = snapshot.satellites.filter((island) => island.name.trim().toLowerCase() === normalizedName)
  return matching.length === 1 ? matching[0]! : null
}

function relayRoleForSlug(role: string): HoneycombAgentRole {
  return role.trim().toLowerCase() || 'agent'
}

/** True only for a backend-issued, same-city return still tied to its agent. */
function isAuthoritativeReturn(dispatch: HoneycombPulseDispatch, cityId: string, agent: HoneycombAgent): boolean {
  return agent.busy && agent.activeTripId === dispatch.id &&
    dispatch.agentId === agent.id && dispatch.role === agent.role &&
    dispatch.cityId === cityId && dispatch.fromNodeId === agent.sectorId &&
    dispatch.toNodeId === `${cityId}:citadel` && dispatch.pulseKind !== 'file_access'
}

/** Keeps at most one current Honeycomb pulse per active Hive agent.
 * An authoritative return can outlive the separate task snapshot's completion.
 */
export function activeHoneycombDispatches(
  world: HoneycombWorldState,
  activeAgents: readonly ActiveHiveAgentReference[]
): readonly HoneycombPulseDispatch[] {
  if (world.paused) return []
  const tripCounts = new Map<string, number>()
  for (const dispatch of world.activeDispatches) {
    tripCounts.set(dispatch.id, (tripCounts.get(dispatch.id) ?? 0) + 1)
  }
  const agentNodes = new Map<string, { cityId: string; agent: HoneycombAgent }[]>()
  for (const city of world.cities) for (const sector of city.sectors) for (const agent of sector.agents) {
    const key = JSON.stringify([city.id, agent.id])
    const nodes = agentNodes.get(key) ?? []
    nodes.push({ cityId: city.id, agent })
    agentNodes.set(key, nodes)
  }
  const newestByAgent = new Map<string, HoneycombPulseDispatch>()
  const returns = new Map<string, HoneycombPulseDispatch>()
  for (const dispatch of world.activeDispatches) {
    if (tripCounts.get(dispatch.id) !== 1) continue
    const matches = agentNodes.get(JSON.stringify([dispatch.cityId, dispatch.agentId]))
    if (matches?.length !== 1) continue
    const node = matches[0]!
    if (!node.agent.busy || node.agent.activeTripId !== dispatch.id || node.agent.role !== dispatch.role) continue
    if (isAuthoritativeReturn(dispatch, node.cityId, node.agent)) {
      returns.set(dispatch.agentId, dispatch)
      continue
    }
    const previous = newestByAgent.get(dispatch.agentId)
    if (!previous || dispatch.startedAtMs > previous.startedAtMs) {
      newestByAgent.set(dispatch.agentId, dispatch)
    }
  }
  const active = [...newestByAgent.values()]
    .sort((left, right) => right.startedAtMs - left.startedAtMs)
    .slice(0, activeAgents.length)
  return [...active, ...returns.values()]
}
/**
 * Synchronizes live Hive activity into Honeycomb agent highlights. Pulse
 * dispatches remain sourced from the backend, so an active agent without an
 * in-flight call stays highlighted without inventing a route.
 */
export function syncLiveHiveWorld(
  world: HoneycombWorldState,
  activeAgents: readonly ActiveHiveAgentReference[],
  options: { readonly paused: boolean; readonly queenWorking: boolean }
): HoneycombWorldState {
  if (options.paused) {
    return {
      ...world,
      paused: true,
      queenWorking: false,
      cities: world.cities.map((city) => ({
        ...city,
        queenWorking: false,
        sectors: city.sectors.map((sector) => ({
          ...sector,
          agents: sector.agents.map((agent) =>
            agent.busy || agent.activeTripId !== null
              ? { ...agent, busy: false, activeTripId: null }
              : agent
          )
        }))
      })),
      activeDispatches: []
    }
  }

  const workingAgents = activeAgents.filter(
    (agent) => (agent.currentAction ?? '').trim().toLowerCase() !== 'completed'
  )

  const returnKeys = new Set(activeHoneycombDispatches(world, []).map((dispatch) =>
    JSON.stringify([dispatch.cityId, dispatch.agentId, dispatch.id])
  ))
  if (workingAgents.length === 0 && !options.queenWorking && returnKeys.size === 0) {
    return {
      ...world,
      paused: false,
      queenWorking: false,
      cities: world.cities.map((city) => ({
        ...city,
        queenWorking: false,
        sectors: city.sectors.map((sector) => ({
          ...sector,
          agents: sector.agents.map((agent) =>
            agent.busy || agent.activeTripId !== null
              ? { ...agent, busy: false, activeTripId: null }
              : agent
          )
        }))
      })),
      activeDispatches: []
    }
  }

  const allNodes: {
    readonly cityId: string
    readonly sectorId: string
    readonly index: number
    readonly agent: HoneycombAgent
  }[] = []
  for (const city of world.cities) {
    for (const sector of city.sectors) {
      for (const [index, agent] of sector.agents.entries()) {
        allNodes.push({ cityId: city.id, sectorId: sector.id, index, agent })
      }
    }
  }

  const matchedNodeKeys = new Set<string>()
  const nodeKey = (cityId: string, sectorId: string, index: number): string =>
    JSON.stringify([cityId, sectorId, index])
  const unmatchedAgents: { agent: ActiveHiveAgentReference; index: number }[] = []
  for (const [index, liveAgent] of workingAgents.entries()) {
    const label = (liveAgent.displayName ?? '').trim().toLowerCase()
    const exact = liveAgent.id ? allNodes.filter(
      ({ agent }) => agent.id === liveAgent.id && agent.role === relayRoleForSlug(liveAgent.role)
    ) : []
    let match = exact.length === 1 && !matchedNodeKeys.has(nodeKey(exact[0]!.cityId, exact[0]!.sectorId, exact[0]!.index))
      ? exact[0] : undefined
    if (!match && label) match = allNodes.find(
          ({ cityId, sectorId, index: agentIndex, agent }) =>
            !matchedNodeKeys.has(nodeKey(cityId, sectorId, agentIndex)) &&
            (agent.topic.trim().toLowerCase() === label ||
              agent.name.trim().toLowerCase() === label)
        )
    // Fallback by role only when liveAgent has no explicit displayName;
    // otherwise we would light up an unrelated idle worker with a different name.
    if (!match && !label) {
      const targetRole = relayRoleForSlug(liveAgent.role)
      match = allNodes.find(
        ({ cityId, sectorId, index: agentIndex, agent }) =>
          !matchedNodeKeys.has(nodeKey(cityId, sectorId, agentIndex)) && agent.role === targetRole
      )
    }
    if (match) {
      matchedNodeKeys.add(nodeKey(match.cityId, match.sectorId, match.index))
    } else {
      unmatchedAgents.push({ agent: liveAgent, index })
    }
  }

  const nextQueenWorking = options.queenWorking || workingAgents.length > 0
  const nextCities = world.cities.map((city) => {
    let cityHasBusyAgent = false
    const nextSectors: HoneycombSector[] = city.sectors.map((sector) => ({
      ...sector,
      agents: sector.agents.map((agent, index) => {
        const busy = matchedNodeKeys.has(nodeKey(city.id, sector.id, index))
          || returnKeys.has(JSON.stringify([city.id, agent.id, agent.activeTripId]))
        const nextActiveTripId = busy ? agent.activeTripId : null
        if (busy) cityHasBusyAgent = true
        return busy === agent.busy && nextActiveTripId === agent.activeTripId
          ? agent
          : { ...agent, busy, activeTripId: nextActiveTripId }
      })
    }))
    if (city.id === world.primaryCityId && unmatchedAgents.length > 0) {
      const byRole = new Map<string, HoneycombAgent[]>()
      for (const { agent, index } of unmatchedAgents) {
        const role = relayRoleForSlug(agent.role)
        const sectorId = `live-agents:${city.id}:${role}`
        const list = byRole.get(role) ?? []
        list.push({
          id: `live-agent:${agent.id || index}`,
          name: agent.displayName?.trim() || agent.role,
          role,
          sectorId,
          topic: agent.displayName?.trim() || agent.role,
          busy: true,
          activeTripId: null
        })
        byRole.set(role, list)
      }
      for (const [role, agents] of byRole) {
        const sectorId = `live-agents:${city.id}:${role}`
        nextSectors.push({
          id: sectorId,
          cityId: city.id,
          coord: { q: nextSectors.length, r: 1 },
          ring: 1,
          label: role.replace(/[_-]/g, ' '),
          role,
          capacity: agents.length,
          agents
        })
      }
      cityHasBusyAgent = true
    }
    const cityQueenWorking =
      nextQueenWorking &&
      city.hasQueenCitadel &&
      (city.isPrimary || city.id === world.primaryCityId || cityHasBusyAgent)
    return {
      ...city,
      queenWorking: cityQueenWorking,
      sectors: nextSectors
    }
  })

  const syncedWorld: HoneycombWorldState = {
    ...world,
    paused: false,
    queenWorking: nextQueenWorking,
    cities: nextCities
  }
  const realDispatches = activeHoneycombDispatches(syncedWorld, workingAgents)
  return {
    ...syncedWorld,
    activeDispatches: realDispatches
  }
}

export type HoneycombMutationEvent =
  | { readonly type: 'sector.create'; readonly cityId: string; readonly sector: HoneycombSector }
  | { readonly type: 'sector.remove'; readonly cityId: string; readonly sectorId: string }
  | { readonly type: 'agent.spawn'; readonly cityId: string; readonly sectorId: string; readonly agent: HoneycombAgent }
  | { readonly type: 'agent.retire'; readonly cityId: string; readonly agentId: string }
  | { readonly type: 'building.construct'; readonly cityId: string; readonly node: HoneycombModuleNode }
  | { readonly type: 'building.remodel'; readonly cityId: string; readonly node: HoneycombModuleNode }
  | { readonly type: 'building.demolish'; readonly cityId: string; readonly nodeId: string }
  | { readonly type: 'edge.link'; readonly cityId: string; readonly edge: HoneycombEdge }
  | { readonly type: 'edge.unlink'; readonly cityId: string; readonly edgeId: string }
  | { readonly type: 'pulse.dispatch'; readonly dispatch: HoneycombPulseDispatch }
  | { readonly type: 'pulse.arrived'; readonly dispatchId: string }

export interface HoneycombCity {
  readonly id: string
  /** Absolute project checkout path when supplied by the current Hive daemon. */
  readonly projectPath?: string | undefined
  readonly projectName: string
  /** Основной город Королевы (первый зарегистрированный проект). */
  readonly isPrimary: boolean
  /** Собственная Цитадель Королевы проекта. */
  readonly hasQueenCitadel: boolean
  /** Работает ли Королева именно этого проекта в текущий момент. */
  readonly queenWorking?: boolean | undefined
  /** От 1 до 6 выходов строго перпендикулярно граням внешней соты Цитадели. */
  readonly citadelExitsCount: number
  /** Координаты центра города на общей 2D-карте (мировые единицы). */
  readonly worldCenterX: number
  readonly worldCenterY: number
  /** Наибольшее внешнее кольцо города (используется для межгородских дорог). */
  readonly maxRing: number
  readonly sectors: readonly HoneycombSector[]
  readonly modules: readonly HoneycombModuleNode[]
  readonly edges: readonly HoneycombEdge[]
}

export interface HoneycombWorldState {
  readonly schemaVersion: 3
  readonly paused: boolean
  readonly queenWorking: boolean
  readonly primaryCityId: string
  readonly cities: readonly HoneycombCity[]
  readonly intercityLinks: readonly HoneycombIntercityLink[]
  readonly activeDispatches: readonly HoneycombPulseDispatch[]
  readonly revision: number
}

export type HoneycombWorldOutcome =
  | { readonly available: true; readonly world: HoneycombWorldState }
  | { readonly available: false; readonly world: null }

export interface HoneycombWorldDelta {
  readonly schemaVersion: 3
  readonly fromRevision: number
  readonly toRevision: number
  readonly events: readonly HoneycombMutationEvent[]
  readonly requiresFullResync: boolean
  readonly paused?: boolean
  readonly queenWorking?: boolean
}

export type HoneycombWorldDeltaOutcome =
  | { readonly available: true; readonly delta: HoneycombWorldDelta }
  | { readonly available: false; readonly delta: null }

export function parseHoneycombWorldState(raw: unknown): HoneycombWorldState | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const obj = raw as Record<string, unknown>
  if (obj['schemaVersion'] !== 3) return null
  if (typeof obj['paused'] !== 'boolean') return null
  if (typeof obj['queenWorking'] !== 'boolean') return null
  if (typeof obj['primaryCityId'] !== 'string') return null
  if (!Array.isArray(obj['cities'])) return null
  if (!Array.isArray(obj['intercityLinks'])) return null
  if (!Array.isArray(obj['activeDispatches'])) return null
  if (typeof obj['revision'] !== 'number' || !Number.isFinite(obj['revision'])) return null
  return raw as HoneycombWorldState
}

function normalizedProjectPath(path: string): string {
  return path.trim().replace(/\//g, '\\').replace(/\\+$/, '').toLowerCase()
}

function projectPathLeaf(path: string): string {
  const normalized = path.trim().replace(/[\\/]+$/, '')
  return normalized.split(/[\\/]/).at(-1) ?? ''
}

/** Resolves the city associated with one registered project without guessing across duplicate names. */
export function findHoneycombProjectCity(
  world: HoneycombWorldState,
  project: { readonly path: string; readonly name: string }
): HoneycombCity | null {
  const projectPath = normalizedProjectPath(project.path)
  if (projectPath.length > 0) {
    const pathMatches = world.cities.filter(
      (city) => city.projectPath !== undefined && normalizedProjectPath(city.projectPath) === projectPath
    )
    if (pathMatches.length === 1) return pathMatches[0] ?? null
    if (pathMatches.length > 1) return null
  }

  const candidateNames = [...new Set([project.name.trim(), projectPathLeaf(project.path).trim()])]
    .filter((name) => name.length > 0)
    .map((name) => name.toLowerCase())
  const nameMatches = world.cities.filter((city) =>
    candidateNames.includes(city.projectName.trim().toLowerCase())
  )
  return nameMatches.length === 1 ? nameMatches[0] ?? null : null
}

/** Projects one city's map into a standalone world for the Hive scene. */
export function selectHoneycombCityWorld(
  world: HoneycombWorldState,
  cityId: string
): HoneycombWorldState | null {
  const city = world.cities.find((candidate) => candidate.id === cityId)
  if (!city) return null
  return {
    ...world,
    queenWorking: city.queenWorking ?? world.queenWorking,
    primaryCityId: city.id,
    cities: [{ ...city, isPrimary: true, worldCenterX: 0, worldCenterY: 0 }],
    intercityLinks: [],
    activeDispatches: world.activeDispatches.filter((dispatch) => dispatch.cityId === city.id)
  }
}

export function parseHoneycombWorldDelta(raw: unknown): HoneycombWorldDelta | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const obj = raw as Record<string, unknown>
  if (obj['schemaVersion'] !== 3) return null
  if (typeof obj['fromRevision'] !== 'number' || !Number.isFinite(obj['fromRevision'])) return null
  if (typeof obj['toRevision'] !== 'number' || !Number.isFinite(obj['toRevision'])) return null
  if (!Array.isArray(obj['events'])) return null
  if (typeof obj['requiresFullResync'] !== 'boolean') return null
  return raw as unknown as HoneycombWorldDelta
}

/** Применяет инкрементальную дельту мутаций Королевы к текущему состоянию 2D-мира. */
export function applyHoneycombDelta(
  world: HoneycombWorldState,
  delta: HoneycombWorldDelta
): HoneycombWorldState {
  if (
    delta.events.length === 0
    && delta.toRevision === world.revision
    && (delta.paused === undefined || delta.paused === world.paused)
    && (delta.queenWorking === undefined || delta.queenWorking === world.queenWorking)
  ) {
    return world
  }

  let cities = world.cities.map((c) => ({
    ...c,
    sectors: [...c.sectors],
    modules: [...c.modules],
    edges: [...c.edges]
  }))
  const activeDispatches = [...world.activeDispatches]
  let sawPulseDispatch = false

  for (const event of delta.events) {
    switch (event.type) {
      case 'sector.create': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city && !city.sectors.some((s) => s.id === event.sector.id)) {
          city.sectors.push(event.sector)
          city.maxRing = Math.max(city.maxRing, 1)
        }
        break
      }
      case 'sector.remove': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city) {
          city.sectors = city.sectors.filter((s) => s.id !== event.sectorId)
        }
        break
      }
      case 'agent.spawn': {
        const city = cities.find((c) => c.id === event.cityId)
        const sectorIdx = city?.sectors.findIndex((s) => s.id === event.sectorId) ?? -1
        if (city && sectorIdx >= 0) {
          const target = city.sectors[sectorIdx]!
          if (!target.agents.some((a) => a.id === event.agent.id)) {
            city.sectors[sectorIdx] = {
              ...target,
              agents: [...target.agents, event.agent]
            }
          }
        }
        break
      }
      case 'agent.retire': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city) {
          city.sectors = city.sectors.map((s) => ({
            ...s,
            agents: s.agents.filter((a) => a.id !== event.agentId)
          }))
        }
        break
      }
      case 'building.construct': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city && !city.modules.some((m) => m.id === event.node.id)) {
          city.modules.push(event.node)
          city.maxRing = Math.max(city.maxRing, event.node.ring)
        }
        break
      }
      case 'building.remodel': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city) {
          city.modules = city.modules.map((m) => (m.id === event.node.id ? event.node : m))
        }
        break
      }
      case 'building.demolish': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city) {
          city.modules = city.modules.filter((m) => m.id !== event.nodeId)
        }
        break
      }
      case 'edge.link': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city && !city.edges.some((e) => e.id === event.edge.id)) {
          city.edges.push(event.edge)
        }
        break
      }
      case 'edge.unlink': {
        const city = cities.find((c) => c.id === event.cityId)
        if (city) {
          city.edges = city.edges.filter((e) => e.id !== event.edgeId)
        }
        break
      }
      case 'pulse.dispatch': {
        sawPulseDispatch = true
        if (!activeDispatches.some((d) => d.id === event.dispatch.id)) {
          activeDispatches.push(event.dispatch)
        }
        cities = cities.map((city) =>
          city.id !== event.dispatch.cityId
            ? city
            : {
                ...city,
                sectors: city.sectors.map((sector) => ({
                  ...sector,
                  agents: sector.agents.map((agent) =>
                    agent.id === event.dispatch.agentId
                      ? { ...agent, busy: true, activeTripId: event.dispatch.id }
                      : agent
                  )
                }))
              }
        )
        break
      }
      case 'pulse.arrived': {
        const arrivedIdx = activeDispatches.findIndex((d) => d.id === event.dispatchId)
        const removed = arrivedIdx >= 0 ? activeDispatches.splice(arrivedIdx, 1)[0] : undefined
        const clearBusy = removed?.pulseKind === 'report'
        cities = cities.map((city) => ({
          ...city,
          sectors: city.sectors.map((sector) => ({
            ...sector,
            agents: sector.agents.map((agent) => {
              const matchesTrip = agent.activeTripId === event.dispatchId
              const matchesRemoved = removed !== undefined && agent.id === removed.agentId
              if (!matchesTrip && !(clearBusy && matchesRemoved)) return agent
              const hasOtherDispatch = activeDispatches.some((d) => d.agentId === agent.id)
              const fallbackClearReturn =
                matchesTrip && !hasOtherDispatch && event.dispatchId.startsWith('return-')
              return {
                ...agent,
                activeTripId: matchesTrip ? null : agent.activeTripId,
                busy: (clearBusy && matchesRemoved) || fallbackClearReturn ? false : agent.busy
              }
            })
          }))
        }))
        break
      }
    }
  }

  const nextPaused = delta.paused !== undefined
    ? delta.paused
    : sawPulseDispatch
      ? false
      : world.paused
  const nextQueenWorking = delta.queenWorking !== undefined
    ? delta.queenWorking
    : sawPulseDispatch
      ? true
      : world.queenWorking
  const nextDispatches = nextPaused ? [] : activeDispatches
  const nextCities = nextPaused
    ? cities.map((city) => ({
        ...city,
        sectors: city.sectors.map((sector) => ({
          ...sector,
          agents: sector.agents.map((agent) =>
            agent.busy || agent.activeTripId !== null
              ? { ...agent, busy: false, activeTripId: null }
              : agent
          )
        }))
      }))
    : cities

  return {
    ...world,
    paused: nextPaused,
    queenWorking: nextQueenWorking,
    cities: nextCities,
    activeDispatches: nextDispatches,
    revision: delta.toRevision
  }
}
