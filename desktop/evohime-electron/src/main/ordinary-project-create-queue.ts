import { randomUUID } from 'node:crypto'
import type { CorePipeClient } from './ipc/pipe-client'
import type { OwnerProjectCreateCommitRequest, OwnerProjectCreateLease, OwnerProjectCreateReceipt, OwnerProjectCreateResult, WorkspaceService } from './workspace-service'
import type { AppLocale, ProjectCreateRootReceipt, ProjectCreateRootStatus, ProjectCreateRootTarget, ShellState } from '@shared/api'

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const CONNECTION = /^local-assistant-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/
const ROOT_CAPABILITY='ordinary_project_create_owner_root_v1'
const DIGEST=/^[0-9a-f]{64}$/
const DIRECTORY_ID=/^(?:windows:\d+:\d+:\d+:\d+:\d+|unix:\d+:\d+:\d+:\d+)$/
const record = (value: unknown): Record<string, unknown> | null => typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : null

/** Source-only wire parser; no owner capability is advertised in this candidate. */
export function parseProjectCreateRootStatus(value:unknown,target:ProjectCreateRootTarget): Omit<ProjectCreateRootStatus,'supported'>|null {
  const x=record(value)
  if(!x||Object.keys(x).length!==3||x.schema_version!==1||typeof x.root_revision!=='number'||!Number.isSafeInteger(x.root_revision)||x.root_revision<0)return null
  if(x.root===null)return {rootRevision:x.root_revision,root:null}
  const root=record(x.root)
  if(!root||Object.keys(root).length!==9||root.schema_version!==1||typeof root.root_id!=='string'||!UUID.test(root.root_id)
    ||root.root_revision!==x.root_revision||x.root_revision<1||root.connection_id!==target.connectionId
    ||root.grant_revision!==target.grantRevision||root.fingerprint!==target.fingerprint||!DIGEST.test(target.fingerprint)||root.enabled!==true
    ||typeof root.canonical_root_path!=='string'||!root.canonical_root_path||root.canonical_root_path.length>1024
    ||typeof root.directory_identity!=='string'||!DIRECTORY_ID.test(root.directory_identity))return null
  return {rootRevision:x.root_revision,root:root as unknown as ProjectCreateRootReceipt}
}

export function parseOrdinaryProjectCreateLease(value: unknown, now = Date.now(), rootCapable=false): OwnerProjectCreateLease | null {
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
  const root=item.authority_kind==='approved_root'
  if(item.authority_kind!==undefined&&item.authority_kind!=='exact_folder'&&!root)return null
  if(root&&(!rootCapable||typeof item.root_authorization_id!=='string'||!UUID.test(item.root_authorization_id)
    ||typeof item.root_revision!=='number'||!Number.isSafeInteger(item.root_revision)||item.root_revision<1
    ||typeof item.canonical_root_path!=='string'||!item.canonical_root_path||item.canonical_root_path.length>1024
    ||typeof item.root_directory_identity!=='string'||!DIRECTORY_ID.test(item.root_directory_identity)))return null
  if(!root&&['root_authorization_id','root_revision','canonical_root_path','root_directory_identity'].some(key=>Object.hasOwn(item,key)))return null
  if (item.state === 'core_registered' && (typeof item.workspace_path !== 'string'
    || typeof item.canonical_path !== 'string' || typeof item.directory_identity !== 'string'
    || typeof item.project_id !== 'string' || typeof item.project_title !== 'string' || typeof item.project_version !== 'number'
    || !Number.isSafeInteger(item.project_version) || item.project_version < 1
    || typeof item.identity_digest !== 'string' || !/^[0-9a-f]{64}$/.test(item.identity_digest))) return null
  return { connectionId: item.connection_id, grantRevision: item.grant_revision, operationId: item.operation_id,
    requestDigest:item.request_digest, pathIntent: item.project_path_intent,
    projectName: item.project_name, generation: item.generation, lease: item.lease, expiresAt: item.lease_expires_at_ms,
    state: item.state, ...(root?{authorityKind:'approved_root' as const,rootAuthorizationId:item.root_authorization_id as string,
      rootRevision:item.root_revision as number,canonicalRootPath:item.canonical_root_path as string,rootDirectoryIdentity:item.root_directory_identity as string}:{}),
    ...(typeof item.workspace_path === 'string' ? {workspacePath:item.workspace_path} : {}),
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
  private rootBusy = false
  private stopped = false
  private lifecycle = 0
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
    this.lifecycle++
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

  private liveSocket(generation:string,lifecycle:number):boolean {
    return !this.stopped&&lifecycle===this.lifecycle&&!!generation&&generation===this.client.ownerSessionGeneration&&this.client.state.connection==='connected'
  }
  private call(operation: string, payload: unknown,generation=this.client.ownerSessionGeneration,lifecycle=this.lifecycle): Promise<Record<string, unknown> | null> {
    if(!this.liveSocket(generation,lifecycle))return Promise.resolve(null)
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
        if (!this.liveSocket(generation,lifecycle)) {finish(null);return}
        if (Buffer.byteLength(payload, 'utf8') > 32_768) return
        try {
          const body = record(JSON.parse(payload))
          if (body?.request_id !== requestId) return
          finish(body.accepted === true ? record(body.result) : null)
        } catch { /* malformed event cannot authorize a project */ }
      }
      const timer = setTimeout(() => finish(null), 6_000)
      this.client.on('owner-project-create-result', receive)
      if (!this.liveSocket(generation,lifecycle)||!this.client.sendConnectedOnly({ requestId, remoteConversationChannels: {
        schemaVersion: 1, operation, connectionId: 'local-assistant-ordinary-queue',
        expectedVersion: 0, idempotencyKey: requestId,
        payload: payload === null ? Buffer.alloc(0) : Buffer.from(JSON.stringify(payload), 'utf8')
      } })) finish(null)
    })
  }

  private supportsRoot():boolean {
    return !this.stopped&&this.client.state.connection==='connected'&&this.client.state.capabilities.includes(ROOT_CAPABILITY)
      &&this.client.state.capabilities.includes('ordinary_project_create_queue')
  }
  private rootPayload(target:ProjectCreateRootTarget) {
    return {schema_version:1,connection_id:target.connectionId,grant_revision:target.grantRevision,fingerprint:target.fingerprint}
  }
  async rootStatus(target:ProjectCreateRootTarget):Promise<ProjectCreateRootStatus> {
    if(!this.supportsRoot())return {supported:false,rootRevision:0,root:null}
    const generation=this.client.ownerSessionGeneration,lifecycle=this.lifecycle
    const reply=await this.call('local_bridge.owner_project_root_status',this.rootPayload(target),generation,lifecycle)
    const result=parseProjectCreateRootStatus(reply,target)
    if(!result||!this.liveSocket(generation,lifecycle))throw new Error('owner-root-status-unavailable')
    return {supported:true,...result}
  }
  async rootPick(target:ProjectCreateRootTarget&{expectedRootRevision:number},locale:AppLocale):Promise<ProjectCreateRootStatus&{cancelled:boolean}> {
    if(!this.supportsRoot()||this.rootBusy||this.inFlight)throw new Error('owner-root-busy')
    this.rootBusy=true
    try {
      const generation=this.client.ownerSessionGeneration,lifecycle=this.lifecycle
      const current=await this.rootStatus(target)
      if(!this.liveSocket(generation,lifecycle)||!current.supported||current.root||current.rootRevision!==target.expectedRootRevision)throw new Error('owner-root-stale')
      const live=()=>this.supportsRoot()&&this.liveSocket(generation,lifecycle)
      const selected=await this.workspaces.chooseOwnerProjectRoot(target.fingerprint,locale,live)
      if(!live())throw new Error('owner-root-stale')
      if(!selected)return {...current,cancelled:true}
      const result=parseProjectCreateRootStatus(await this.call('local_bridge.owner_project_root_approve',{
        ...this.rootPayload(target),expected_root_revision:target.expectedRootRevision,root_path:selected.path,expected_root_directory_identity:selected.directoryIdentity
      },generation,lifecycle),target)
      if(!result?.root||result.rootRevision!==target.expectedRootRevision+1||!live())throw new Error('owner-root-unconfirmed')
      if(result.root.canonical_root_path!==selected.path||result.root.directory_identity!==selected.directoryIdentity){
        // The root changed between native consent and Core opening it. Fence that exact recorded revision, never claim approval.
        await this.call('local_bridge.owner_project_root_revoke',{...this.rootPayload(target),expected_root_revision:result.rootRevision},generation,lifecycle)
        throw new Error('owner-root-changed')
      }
      return {supported:true,...result,cancelled:false}
    } finally {this.rootBusy=false}
  }
  async rootRevoke(target:ProjectCreateRootTarget&{expectedRootRevision:number}):Promise<ProjectCreateRootStatus> {
    if(!this.supportsRoot()||this.rootBusy||this.inFlight)throw new Error('owner-root-busy')
    this.rootBusy=true
    try {
      const generation=this.client.ownerSessionGeneration,lifecycle=this.lifecycle
      const current=await this.rootStatus(target)
      if(!this.liveSocket(generation,lifecycle)||!current.supported||!current.root||current.rootRevision!==target.expectedRootRevision)throw new Error('owner-root-stale')
      const result=parseProjectCreateRootStatus(await this.call('local_bridge.owner_project_root_revoke',{
        ...this.rootPayload(target),expected_root_revision:target.expectedRootRevision
      },generation,lifecycle),target)
      if(!result||result.root||result.rootRevision!==target.expectedRootRevision+1||!this.liveSocket(generation,lifecycle))throw new Error('owner-root-unconfirmed')
      return {supported:true,...result}
    } finally {this.rootBusy=false}
  }

  private async poll(): Promise<void> {
    if (this.stopped || this.inFlight || this.rootBusy) return
    this.observeConnection(this.client.state)
    if (this.client.state.connection !== 'connected') return
    if (!this.client.state.capabilities.includes('ordinary_project_create_queue')) return
    this.inFlight = true
    try {
      const generation=this.client.ownerSessionGeneration,lifecycle=this.lifecycle
      const rootCapable=this.supportsRoot()
      const body = await this.call('local_bridge.owner_project_create_poll', null,generation,lifecycle)
      if(!this.liveSocket(generation,lifecycle))return
      const lease = parseOrdinaryProjectCreateLease(body?.request,Date.now(),rootCapable)
      if (!lease) return
      const live = () => this.liveSocket(generation,lifecycle)
        && (lease.authorityKind!=='approved_root'||this.supportsRoot())&&Date.now() < lease.expiresAt
        && this.client.state.connection === 'connected'
        && this.client.state.capabilities.includes('ordinary_project_create_queue')
      const result = lease.state === 'core_registered'
        ? await this.workspaces.reconcileOwnerProjectReceipt(lease, live)
        : await this.workspaces.registerOwnerConfirmedProject(lease, input=>this.commit(input,generation,lifecycle), live)
      if (!result || !live()) return
      if (result.outcome === 'registered') {
        if (await this.ack(lease, result,generation,lifecycle) && this.liveSocket(generation,lifecycle)) this.onCompleted()
      } else {
        await this.ack(lease, result,generation,lifecycle)
      }
    } finally {
      this.inFlight = false
    }
  }

  private async commit(input: OwnerProjectCreateCommitRequest,generation:string,lifecycle:number): Promise<OwnerProjectCreateReceipt | null> {
    const result = await this.call('local_bridge.owner_project_create_commit', {
      connection_id: input.connectionId,
      grant_revision: input.grantRevision,
      operation_id: input.operationId,
      request_digest: input.requestDigest,
      generation: input.generation,
      lease: input.lease,
      workspace_path: input.workspacePath,
      ...(input.rootAuthorizationId?{root_authorization_id:input.rootAuthorizationId,root_revision:input.rootRevision}:
        {canonical_path:input.canonicalPath,directory_identity:input.directoryIdentity})
    },generation,lifecycle)
    if (!this.liveSocket(generation,lifecycle)||!result || result.state !== 'core_registered' || typeof result.project_id !== 'string'
      || typeof result.project_title !== 'string' || typeof result.project_version !== 'number'
      || typeof result.identity_digest !== 'string' || !/^[0-9a-f]{64}$/.test(result.identity_digest)
      || typeof result.canonical_path !== 'string' || typeof result.directory_identity !== 'string') return null
    if(input.rootAuthorizationId&&typeof result.workspace_path!=='string')return null
    return { projectId:result.project_id, title:result.project_title, version:result.project_version,
      ...(typeof result.workspace_path==='string'?{workspacePath:result.workspace_path}:{}),
      identityDigest:result.identity_digest, canonicalPath:result.canonical_path, directoryIdentity:result.directory_identity }
  }

  private async ack(
    lease: OwnerProjectCreateLease,
    result: OwnerProjectCreateResult,generation:string,lifecycle:number
  ): Promise<boolean> {
    const live=()=>this.liveSocket(generation,lifecycle)&&Date.now()<lease.expiresAt
    if (!live()) return false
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
    const first = await this.call('local_bridge.owner_project_create_ack', payload,generation,lifecycle)
    if (!live()) return false
    if (first?.state === 'completed') return true
    const replay = await this.call('local_bridge.owner_project_create_ack', payload,generation,lifecycle)
    return live()&&replay?.state === 'completed'
  }
}
