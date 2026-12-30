import { createHash } from 'node:crypto'
import type { ChatSessionSettings } from '@shared/api'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

/** Current selected seed contract, intentionally limited to the proven compatible route. */
export interface SelectedOrdinarySettings {
  readonly route_id: string
  readonly revision: string
  readonly provider: 'openai_compatible'
  readonly profile_id: 'rout'
  readonly model: 'qwen/qwen4-35b'
  readonly reasoning_selection: 'core_default'
}

export interface SelectedOrdinaryReservation {
  readonly settings: SelectedOrdinarySettings
  readonly settingsDigest: string
}

/** Use the exact canonical field order, independent of input JSON property order. */
export function parseSelectedOrdinarySettings(value: unknown): SelectedOrdinarySettings | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null
  const x = value as Record<string, unknown>
  if (Object.keys(x).length !== 6 || typeof x.route_id !== 'string' || x.route_id.length !== 36 || !UUID.test(x.route_id)
    || typeof x.revision !== 'string' || x.revision.length !== 36 || !UUID.test(x.revision) || x.route_id === x.revision
    || x.provider !== 'openai_compatible' || x.profile_id !== 'rout' || x.model !== 'qwen/qwen4-35b'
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

/** This describes only the admitted chat; it does not change user's provider defaults. */
export function selectedOrdinarySession(settings: SelectedOrdinarySettings): ChatSessionSettings {
  return { provider:settings.provider, profileId:settings.profile_id, model:settings.model,
    permissionMode:'read_only', isolationMode:'shared_workspace' }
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
