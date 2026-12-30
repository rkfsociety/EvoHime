import { randomUUID } from 'node:crypto'
import type { CorePipeClient } from './ipc/pipe-client'
import type { OwnerProjectCreateCommitRequest, OwnerProjectCreateLease, OwnerProjectCreateReceipt, OwnerProjectCreateResult, WorkspaceService } from './workspace-service'
import type { ShellState } from '@shared/api'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const CONNECTION = /^local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const record = (value: unknown): Record<string, unknown> | null => typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null

export function parseOrdinaryProjectCreateLease(value: unknown, now = Date.now()): OwnerProjectCreateLease | null {
  const item = record(value)
  if (!item || item.schema_version !== 1 || typeof item.connection_id !== 'string' || !CONNECTION.test(item.connection_id)
    || typeof item.grant_revision !== 'number' || !Number.isSafeInteger(item.grant_revision) || item.grant_revision < 1
    || typeof item.operation_id !== 'string' || !UUID.test(item.operation_id)
    || typeof item.request_digest !== 'string' || !/^[0-9a-f]{64}$/.test(item.request_digest)
    || typeof item.project_path_intent !== 'string' || !item.project_path_intent || item.project_path_intent.length > 1024
    || !/^(?:[A-Za-z]:[\\/]|\\\\|\/)/.test(item.project_path_intent)
    || item.project_path_intent.startsWith('\\\\') || item.project_path_intent.startsWith('//')
    || (item.project_path_intent.includes(':') && !/^[A-Za-z]:[\\/]/.test(item.project_path_intent))
    || item.project_path_intent.split(/[\\/]/).some(part => part === '.' || part === '..')
    || [...item.project_path_intent].some(char => char.charCodeAt(0) < 0x20)
    || typeof item.project_name !== 'string' || !item.project_name.trim() || item.project_name.length > 120
    || item.project_name.trim() !== item.project_name || [...item.project_name].some(char => char.charCodeAt(0) < 0x20)
    || typeof item.generation !== 'string' || !item.generation || item.generation.length > 128
    || typeof item.lease !== 'string' || !UUID.test(item.lease)
    || typeof item.lease_expires_at_ms !== 'number' || !Number.isSafeInteger(item.lease_expires_at_ms)
    || item.lease_expires_at_ms <= now || item.lease_expires_at_ms > now + 15_000
    || (item.state !== 'leased' && item.state !== 'core_registered')) return null
  if (item.state === 'core_registered' && (typeof item.workspace_path !== 'string'
    || typeof item.canonical_path !== 'string' || typeof item.directory_identity !== 'string'
    || typeof item.project_id !== 'string' || typeof item.project_title !== 'string' || typeof item.project_version !== 'number'
    || !Number.isSafeInteger(item.project_version) || item.project_version < 1
    || typeof item.identity_digest !== 'string' || !/^[0-9a-f]{64}$/.test(item.identity_digest))) return null
  return { connectionId: item.connection_id, grantRevision: item.grant_revision, operationId: item.operation_id,
    requestDigest:item.request_digest, pathIntent: item.project_path_intent,
    projectName: item.project_name, generation: item.generation, lease: item.lease, expiresAt: item.lease_expires_at_ms,
    state: item.state, ...(typeof item.workspace_path === 'string' ? {workspacePath:item.workspace_path} : {}),
    ...(typeof item.canonical_path === 'string' ? {canonicalPath:item.canonical_path} : {}),
    ...(typeof item.directory_identity === 'string' ? {directoryIdentity:item.directory_identity} : {}),
    ...(typeof item.project_id === 'string' ? {projectId:item.project_id} : {}),
    ...(typeof item.project_title === 'string' ? {projectTitle:item.project_title} : {}),
    ...(typeof item.project_version === 'number' ? {projectVersion:item.project_version} : {}),
    ...(typeof item.identity_digest === 'string' ? {identityDigest:item.identity_digest} : {}) }
}

/** Owner Shell poller for signed ordinary-project create intents. */
export class OrdinaryProjectCreateQueue {
  private timer: NodeJS.Timeout | null = null
  private inFlight = false
  private stopped = false
  private wasConnected = false
  private readonly onClientState = (state: ShellState) => this.observeConnection(state)

  constructor(
    private readonly client: CorePipeClient,
    private readonly workspaces: WorkspaceService,
    private readonly onCompleted: () => void = () => undefined
  ) {}

  start(): void {
    if (this.timer) return
    this.stopped = false
    this.client.on('state', this.onClientState)
    this.observeConnection(this.client.state)
    this.timer = setInterval(() => void this.poll().catch(() => undefined), 1_500)
    this.timer.unref?.()
    void this.poll().catch(() => undefined)
  }

  stop(): void {
    this.stopped = true
    this.wasConnected = false
    this.client.off('state', this.onClientState)
    if (this.timer) clearInterval(this.timer)
    this.timer = null
  }

  private observeConnection(state: ShellState): void {
    if (this.stopped || state.connection !== 'connected') {
      this.wasConnected = false
      return
    }
    if (!this.wasConnected) {
      this.wasConnected = true
      this.onCompleted()
    }
  }

  private call(operation: string, payload: unknown): Promise<Record<string, unknown> | null> {
    const requestId = randomUUID()
    return new Promise(resolve => {
      let done = false
      const finish = (value: Record<string, unknown> | null) => {
        if (done) return
        done = true
        clearTimeout(timer)
        this.client.off('owner-project-create-result', receive)
        resolve(value)
      }
      const receive = (payload: string) => {
        if (Buffer.byteLength(payload, 'utf8') > 32_768) return
        try {
          const body = record(JSON.parse(payload))
          if (body?.request_id !== requestId) return
          finish(body.accepted === true ? record(body.result) : null)
        } catch { /* malformed event cannot authorize a project */ }
      }
      const timer = setTimeout(() => finish(null), 6_000)
      this.client.on('owner-project-create-result', receive)
      if (!this.client.sendConnectedOnly({ requestId, remoteConversationChannels: {
        schemaVersion: 1, operation, connectionId: 'local-assistant-ordinary-queue',
        expectedVersion: 0, idempotencyKey: requestId,
        payload: payload === null ? Buffer.alloc(0) : Buffer.from(JSON.stringify(payload), 'utf8')
      } })) finish(null)
    })
  }

  private async poll(): Promise<void> {
    if (this.stopped || this.inFlight) return
    this.observeConnection(this.client.state)
    if (this.client.state.connection !== 'connected') return
    if (!this.client.state.capabilities.includes('ordinary_project_create_queue')) return
    this.inFlight = true
    try {
      const body = await this.call('local_bridge.owner_project_create_poll', null)
      const lease = parseOrdinaryProjectCreateLease(body?.request)
      if (!lease) return
      const live = () => !this.stopped && Date.now() < lease.expiresAt
        && this.client.state.connection === 'connected'
        && this.client.state.capabilities.includes('ordinary_project_create_queue')
      const result = lease.state === 'core_registered'
        ? await this.workspaces.reconcileOwnerProjectReceipt(lease, live)
        : await this.workspaces.registerOwnerConfirmedProject(lease, this.commit.bind(this), live)
      if (!result || !live()) return
      if (result.outcome === 'registered') {
        if (await this.ack(lease, result)) this.onCompleted()
      } else {
        await this.ack(lease, result)
      }
    } finally {
      this.inFlight = false
    }
  }

  private async commit(input: OwnerProjectCreateCommitRequest): Promise<OwnerProjectCreateReceipt | null> {
    const result = await this.call('local_bridge.owner_project_create_commit', {
      connection_id: input.connectionId,
      grant_revision: input.grantRevision,
      operation_id: input.operationId,
      request_digest: input.requestDigest,
      generation: input.generation,
      lease: input.lease,
      workspace_path: input.workspacePath,
      canonical_path: input.canonicalPath,
      directory_identity: input.directoryIdentity
    })
    if (!result || result.state !== 'core_registered' || typeof result.project_id !== 'string'
      || typeof result.project_title !== 'string' || typeof result.project_version !== 'number'
      || typeof result.identity_digest !== 'string' || !/^[0-9a-f]{64}$/.test(result.identity_digest)
      || typeof result.canonical_path !== 'string' || typeof result.directory_identity !== 'string') return null
    return { projectId:result.project_id, title:result.project_title, version:result.project_version,
      identityDigest:result.identity_digest, canonicalPath:result.canonical_path, directoryIdentity:result.directory_identity }
  }

  private async ack(
    lease: OwnerProjectCreateLease,
    result: OwnerProjectCreateResult
  ): Promise<boolean> {
    if (this.client.state.connection !== 'connected' || Date.now() >= lease.expiresAt) return false
    const payload = {
      connection_id: lease.connectionId,
      grant_revision: lease.grantRevision,
      operation_id: lease.operationId,
      request_digest: lease.requestDigest,
      generation: lease.generation,
      lease: lease.lease,
      outcome: result.outcome,
      ...(result.outcome === 'registered' ? {
        project_id: result.binding.projectId,
        project_title: result.binding.title,
        project_version: result.binding.version,
        identity_digest: result.binding.identityDigest,
        workspace_path: result.workspacePath,
        canonical_path: result.canonicalPath,
        directory_identity: result.directoryIdentity
      } : {})
    }
    const first = await this.call('local_bridge.owner_project_create_ack', payload)
    if (first?.state === 'completed') return true
    if (this.client.state.connection !== 'connected') return false
    const replay = await this.call('local_bridge.owner_project_create_ack', payload)
    return replay?.state === 'completed'
  }
}
