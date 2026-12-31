const MODEL_LIMIT = 128
const PROBE_ERRORS = [
  'busy', 'unsupported_platform', 'not_installed', 'invalid_executable', 'workspace_unavailable',
  'process_unavailable', 'timeout', 'output_limit', 'invalid_version', 'invalid_catalog',
  'cleanup_unconfirmed'
] as const

export interface AntigravityProbeStatus {
  readonly installed: boolean
  readonly cli_version: string | null
  readonly login_status: 'signed_in' | 'signed_out' | 'unknown'
  readonly models: readonly { readonly id: string }[]
  readonly catalog_digest: string | null
  readonly catalog_kind: 'flat_cli'
  readonly acp_protocol_version: null
  readonly probe_error: typeof PROBE_ERRORS[number] | null
  readonly execution_available: false
  readonly execution_block_reason: 'antigravity_execution_policy_unverified'
}

const record = (value: unknown): Record<string, unknown> | null =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null
const safeModelId = (id: string): boolean => /^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}$/.test(id)
  && !id.includes('..')
const supportsLoginStatus = (version: string | null): boolean => version === '1.6.5' || version === '1.6.7'
const exact = (value: Record<string, unknown>, keys: readonly string[]): boolean =>
  Object.keys(value).length === keys.length && keys.every(key => Object.prototype.hasOwnProperty.call(value, key))

/** Reconstruct only bounded metadata from one correlated private Core response.
 * This preview contract deliberately cannot assert execution readiness.
 */
export function parseAntigravityProbeReply(value: unknown, requestId: string): AntigravityProbeStatus | null | undefined {
  const reply = record(value)
  if (!reply || !exact(reply, ['request_id', 'status']) || reply.request_id !== requestId) return undefined
  if (reply.status === null) return null
  const status = record(reply.status)
  if (!status || !exact(status, [
    'installed', 'cli_version', 'login_status', 'models', 'catalog_digest', 'catalog_kind', 'acp_protocol_version', 'probe_error',
    'execution_available', 'execution_block_reason'
  ])) return undefined
  const { installed, cli_version, login_status, models, catalog_digest, catalog_kind, acp_protocol_version, probe_error, execution_available, execution_block_reason } = status
  if (typeof installed !== 'boolean'
    || !(cli_version === null || typeof cli_version === 'string' && cli_version.length <= 32 && /^\d+\.\d+\.\d+$/.test(cli_version))
    || !['signed_in', 'signed_out', 'unknown'].includes(login_status as string)
    || login_status !== 'unknown' && (!installed || !supportsLoginStatus(cli_version))
    || catalog_kind !== 'flat_cli' || acp_protocol_version !== null
    || !(probe_error === null || typeof probe_error === 'string' && PROBE_ERRORS.some(error => error === probe_error))
    || execution_available !== false || execution_block_reason !== 'antigravity_execution_policy_unverified'
    || !(catalog_digest === null || typeof catalog_digest === 'string' && /^[0-9a-f]{64}$/.test(catalog_digest))
    || !Array.isArray(models) || models.length > MODEL_LIMIT
    || !installed && (cli_version !== null || models.length > 0 || catalog_digest !== null || acp_protocol_version !== null)
    || probe_error === null && (catalog_digest === null || models.length === 0 || !installed || cli_version === null)
    || probe_error !== null && (catalog_digest !== null || models.length > 0)) return undefined
  const parsed: { id: string }[] = []
  const seen = new Set<string>()
  for (const raw of models) {
    const model = record(raw)
    if (!model || !exact(model, ['id'])
      || typeof model.id !== 'string' || !safeModelId(model.id)
      || seen.has(model.id)) return undefined
    seen.add(model.id)
    parsed.push({ id: model.id })
  }
  return {
    installed, cli_version, login_status: login_status as AntigravityProbeStatus['login_status'], models: parsed, catalog_digest: catalog_digest as string | null, catalog_kind, acp_protocol_version,
    probe_error: probe_error as AntigravityProbeStatus['probe_error'],
    execution_available, execution_block_reason
  }
}
