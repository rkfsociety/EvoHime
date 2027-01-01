import { createHash } from 'node:crypto'
import type { ChatSessionSettings } from '@shared/api'
import type { PermissionMode } from '@shared/api'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

export function validSelectedModel(model: unknown): model is string {
  return typeof model === 'string' && model.length <= 256 && !/[\r\n]/.test(model)
    && /^[A-Za-z0-9._-]+\/[A-Za-z0-9._-]+(?:@[A-Za-z0-9._-]+)?$/.test(model)
    && !['cheapest','stable','fastest'].includes((model.split('@')[1] ?? '').toLowerCase())
}

/** An exact configured Rout candidate; Core still proves the zero-price route before admission. */
export interface SelectedOrdinarySettings {
  readonly route_id: string
  readonly revision: string
  readonly provider: 'openai_compatible'
  readonly profile_id: 'rout'
  readonly model: string
  readonly reasoning_selection: 'core_default'
}

export interface SelectedOrdinaryReservation {
  readonly settings: SelectedOrdinarySettings
  readonly settingsDigest: string
}

/** Strict opt-in owner selection contract. Legacy selected-seed remains read-only. */
export interface SelectedOrdinaryModeV2Settings extends SelectedOrdinarySettings {
  readonly permission_mode: PermissionMode
}

export interface SelectedOrdinaryModeV2Reservation {
  readonly settings: SelectedOrdinaryModeV2Settings
  readonly settingsDigest: string
}

export interface OwnerPolicyReceipt {
  readonly ownerPolicyEpoch: number
  readonly ownerPolicyLineage: string
  readonly ownerPolicyDigest: string
}

/** Exact Core owner-write receipt persisted privately with a Full admission. */
export interface OwnerWritePolicyReceipt {
  readonly project_id:string
  readonly project_version:number
  readonly identity_digest:string
  readonly owner_policy_epoch:number
  readonly owner_policy_lineage:string
  readonly owner_policy_digest:string
  readonly permission_mode:'full'
  readonly policy_revision:number
  readonly write_revision:number
}

/** Use the exact canonical field order, independent of input JSON property order. */
export function parseSelectedOrdinarySettings(value: unknown): SelectedOrdinarySettings | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null
  const x = value as Record<string, unknown>
  if (Object.keys(x).length !== 6 || typeof x.route_id !== 'string' || x.route_id.length !== 36 || !UUID.test(x.route_id)
    || typeof x.revision !== 'string' || x.revision.length !== 36 || !UUID.test(x.revision) || x.route_id === x.revision
    || x.provider !== 'openai_compatible' || x.profile_id !== 'rout' || !validSelectedModel(x.model)
    || x.reasoning_selection !== 'core_default') return null
  return { route_id:x.route_id, revision:x.revision, provider:x.provider, profile_id:x.profile_id,
    model:x.model, reasoning_selection:x.reasoning_selection }
}

export function parseSelectedOrdinaryReservation(settings: unknown, digest: unknown): SelectedOrdinaryReservation | null {
  const canonical = parseSelectedOrdinarySettings(settings)
  if (!canonical || typeof digest !== 'string'
    || digest !== createHash('sha256').update(JSON.stringify(canonical),'utf8').digest('hex')) return null
  return { settings:canonical, settingsDigest:digest }
}

/** Canonical mode-v2 JSON keeps permission_mode last and omits its read_only default. */
export function parseSelectedOrdinaryModeV2Settings(value: unknown): SelectedOrdinaryModeV2Settings | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null
  const x = value as Record<string, unknown>
  const base = parseSelectedOrdinarySettings({
    route_id:x.route_id, revision:x.revision, provider:x.provider, profile_id:x.profile_id,
    model:x.model, reasoning_selection:x.reasoning_selection
  })
  // Mode-v2 is opt-in for Ask/Full only. Missing/default read_only stays on
  // the legacy selected-seed parser and its unchanged receipt contract.
  if (!base || (x.permission_mode !== 'ask' && x.permission_mode !== 'full')) return null
  if (Object.keys(x).length !== 7) return null
  return { ...base, permission_mode:x.permission_mode as PermissionMode }
}

export function parseSelectedOrdinaryModeV2Reservation(settings: unknown, digest: unknown): SelectedOrdinaryModeV2Reservation | null {
  const canonical = parseSelectedOrdinaryModeV2Settings(settings)
  if (!canonical || typeof digest !== 'string') return null
  const digestSettings = { route_id:canonical.route_id, revision:canonical.revision, provider:canonical.provider,
    profile_id:canonical.profile_id, model:canonical.model, reasoning_selection:canonical.reasoning_selection,
    ...(canonical.permission_mode === 'read_only' ? {} : {permission_mode:canonical.permission_mode}) }
  if (digest !== createHash('sha256').update(JSON.stringify(digestSettings),'utf8').digest('hex')) return null
  return { settings:canonical, settingsDigest:digest }
}

/** This describes only the admitted chat; it does not change user's provider defaults. */
export function selectedOrdinarySession(settings: SelectedOrdinarySettings): ChatSessionSettings {
  return { provider:settings.provider, profileId:settings.profile_id, model:settings.model,
    permissionMode:'read_only', isolationMode:'shared_workspace' }
}

/** The persisted chat settings mirror the admitted provider, effort and actual permission mode. */
export function selectedOrdinaryModeV2Session(settings: SelectedOrdinaryModeV2Settings): ChatSessionSettings {
  return { provider:settings.provider, profileId:settings.profile_id, model:settings.model,
    isolationMode:'shared_workspace', reasoningEffort:'auto' }
}

export function selectedOrdinaryReceiptMatches(value: unknown, digest: unknown, reservation: SelectedOrdinaryReservation): boolean {
  if (!value || typeof value !== 'object' || Array.isArray(value) || digest !== reservation.settingsDigest) return false
  const x = value as Record<string, unknown>
  const { settings } = reservation
  return Object.keys(x).length === 9 && x.permission_mode === 'read_only' && x.isolation_mode === 'shared_workspace'
    && x.provider === settings.provider && x.profile_id === settings.profile_id && x.model === settings.model
    && x.reasoning_selection === settings.reasoning_selection && x.route_policy === 'verified_free_only'
    && x.route_id === settings.route_id && x.revision === settings.revision
}

/** Verify Core's exact effective receipt, including mode-v2 route identity. */
export function selectedOrdinaryModeV2ReceiptMatches(value: unknown, digest: unknown, reservation: SelectedOrdinaryModeV2Reservation): boolean {
  if (!value || typeof value !== 'object' || Array.isArray(value) || digest !== reservation.settingsDigest) return false
  const x = value as Record<string, unknown>
  const { settings } = reservation
  return Object.keys(x).length === 9 && x.permission_mode === settings.permission_mode
    && x.isolation_mode === 'shared_workspace' && x.provider === settings.provider
    && x.profile_id === settings.profile_id && x.model === settings.model
    && x.reasoning_selection === settings.reasoning_selection && x.route_policy === 'verified_free_only'
    && x.route_id === settings.route_id && x.revision === settings.revision
}
