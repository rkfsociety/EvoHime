import type { CoreProjectBinding } from './workspace-store'
import type { RegisterProjectRequest } from './workspace-service'

/** Core's correlated result is the only registration proof. Broadcasts,
 * stale replies and renderer-supplied values cannot activate a project. */
export function parseProjectRegistration(
  raw: unknown, requestId: string, request: RegisterProjectRequest
): CoreProjectBinding | undefined {
  if (!raw || typeof raw !== 'object') return undefined
  const result = raw as Record<string, unknown>
  if (result['request_id'] !== requestId || result['ok'] !== true
    || !result['projection'] || typeof result['projection'] !== 'object') return undefined
  const projection = result['projection'] as Record<string, unknown>
  const version = projection['version']
  if (projection['project_id'] !== request.projectId
    || typeof version !== 'number' || !Number.isSafeInteger(version) || version < 1
    || (version !== request.expectedVersion && version !== request.expectedVersion + 1)
    || typeof projection['identity_digest'] !== 'string' || !/^[0-9a-f]{64}$/.test(projection['identity_digest'])) return undefined
  return { projectId: request.projectId, title: request.title, version, identityDigest: projection['identity_digest'] }
}
