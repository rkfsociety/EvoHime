import { EventEmitter } from 'node:events'
import { describe, expect, it, vi } from 'vitest'
import type { CorePipeClient } from '../src/main/ipc/pipe-client'
import type { OwnerProjectCreateResult, WorkspaceService } from '../src/main/workspace-service'
import { OrdinaryProjectCreateQueue, parseOrdinaryProjectCreateLease, parseProjectCreateRootStatus } from '../src/main/ordinary-project-create-queue'

const sample = {
  schema_version: 1,
  connection_id: 'local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',
  grant_revision: 4,
  operation_id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
  request_digest: 'd'.repeat(64),
  project_path_intent: 'C:\\Users\\Owner\\Evo',
  project_name: 'Evo',
  state: 'leased',
  generation: 'owner-generation-4',
  lease: 'cccccccc-cccc-4ccc-8ccc-cccccccccccc',
  lease_expires_at_ms: 20_000
}

describe('ordinary project create owner lease', () => {
  it('accepts a bounded exact owner lease and rejects path, grant, identity, and expiry changes', () => {
    expect(parseOrdinaryProjectCreateLease(sample, 10_000)).toMatchObject({
      connectionId: sample.connection_id, grantRevision: 4, operationId: sample.operation_id,
      pathIntent: sample.project_path_intent, projectName: 'Evo', generation: sample.generation, lease: sample.lease
    })
    expect(parseOrdinaryProjectCreateLease({...sample, project_path_intent: 'C:\\outside\\..\\Evo'}, 10_000)).toBeNull()
    expect(parseOrdinaryProjectCreateLease({...sample, grant_revision: 0}, 10_000)).toBeNull()
    expect(parseOrdinaryProjectCreateLease({...sample, operation_id: 'bad'}, 10_000)).toBeNull()
    expect(parseOrdinaryProjectCreateLease({...sample, lease_expires_at_ms: 25_001}, 10_000)).toBeNull()
    expect(parseOrdinaryProjectCreateLease({...sample, project_path_intent: '\\\\server\\share\\Evo'}, 10_000)).toBeNull()
  })

  it('requires the durable Core receipt to reconcile a committed operation', () => {
    expect(parseOrdinaryProjectCreateLease({...sample, state:'core_registered',
      workspace_path:'C:\\Users\\Owner\\Evo', canonical_path:'C:\\Users\\Owner\\Evo',
      directory_identity:'windows:1:2:3:4:5', project_id:'shell-project-x', project_title:'Evo',
      project_version:1, identity_digest:'a'.repeat(64)}, 10_000)).toMatchObject({
        state:'core_registered', projectTitle:'Evo', projectVersion:1
      })
    expect(parseOrdinaryProjectCreateLease({...sample, state:'core_registered'}, 10_000)).toBeNull()
    expect(parseOrdinaryProjectCreateLease({...sample, state:'completed',
      workspace_path:'C:\\Users\\Owner\\Evo', canonical_path:'C:\\Users\\Owner\\Evo',
      directory_identity:'windows:1:2:3:4:5', project_id:'shell-project-x', project_title:'Evo',
      project_version:1, identity_digest:'a'.repeat(64)}, 10_000)).toBeNull()
  })
  it('rejects root leases unless exact capability and durable root pin are present',()=>{
    const root={...sample,authority_kind:'approved_root',root_authorization_id:'dddddddd-dddd-4ddd-8ddd-dddddddddddd',
      root_revision:2,canonical_root_path:'C:\\Users\\Owner',root_directory_identity:'windows:1:2:3:4:5'}
    expect(parseOrdinaryProjectCreateLease(root,10_000)).toBeNull()
    expect(parseOrdinaryProjectCreateLease(root,10_000,true)).toMatchObject({authorityKind:'approved_root',rootAuthorizationId:root.root_authorization_id,rootRevision:2})
    expect(parseOrdinaryProjectCreateLease({...root,root_revision:0},10_000,true)).toBeNull()
    expect(parseOrdinaryProjectCreateLease({...root,authority_kind:'exact_folder'},10_000,true)).toBeNull()
    expect(parseOrdinaryProjectCreateLease({...root,state:'core_registered'},10_000,true)).toBeNull()
  })

  it('requires exact owner grant and CAS root revision; revocation retains tombstone without private path',()=>{
    const target={connectionId:sample.connection_id,grantRevision:sample.grant_revision,fingerprint:'e'.repeat(64)}
    const root={schema_version:1,root_id:'dddddddd-dddd-4ddd-8ddd-dddddddddddd',root_revision:2,
      connection_id:target.connectionId,grant_revision:target.grantRevision,fingerprint:target.fingerprint,
      canonical_root_path:'C:\\Users\\Owner',directory_identity:'windows:1:2:3:4:5',enabled:true}
    expect(parseProjectCreateRootStatus({schema_version:1,root_revision:2,root},target)).toMatchObject({rootRevision:2,root})
    expect(parseProjectCreateRootStatus({schema_version:1,root_revision:3,root:null},target)).toEqual({rootRevision:3,root:null})
    expect(parseProjectCreateRootStatus({schema_version:1,root_revision:3,root},target)).toBeNull()
    expect(parseProjectCreateRootStatus({schema_version:1,root_revision:2,root:{...root,fingerprint:'f'.repeat(64)}},target)).toBeNull()
    expect(parseProjectCreateRootStatus({schema_version:1,root_revision:2,root:{...root,extra:'private'}},target)).toBeNull()
  })
})

describe('owner queue lifecycle',()=>{
  function fake() {
    const client=Object.assign(new EventEmitter(),{
      ownerSessionGeneration:'socket-1',
      state:{connection:'connected',capabilities:['ordinary_project_create_owner_root_v1','ordinary_project_create_queue']},
      sendConnectedOnly:vi.fn((_message:unknown)=>true)
    })
    const workspace={registerOwnerConfirmedProject:vi.fn(async():Promise<OwnerProjectCreateResult>=>({outcome:'registered',binding:{projectId:'shell-project-x',title:'Evo',version:1,identityDigest:'a'.repeat(64)},workspacePath:sample.project_path_intent,canonicalPath:sample.project_path_intent,directoryIdentity:'windows:1:2:3:4:5'}))}
    const completed=vi.fn()
    const queue=new OrdinaryProjectCreateQueue(client as unknown as CorePipeClient,workspace as unknown as WorkspaceService,completed)
    const respond=(result:unknown,accepted=true)=>{
      const args=client.sendConnectedOnly.mock.calls.at(-1)?.[0] as {requestId:string}
      client.emit('owner-project-create-result',JSON.stringify({request_id:args.requestId,accepted,result}))
    }
    return {client,workspace,completed,queue,respond,poll:()=> (queue as unknown as {poll:()=>Promise<void>}).poll()}
  }
  it('does not send root operations after stop, nor accept late status receipts',async()=>{
    const {queue,client,respond}=fake()
    const target={connectionId:sample.connection_id,grantRevision:sample.grant_revision,fingerprint:'e'.repeat(64)}
    const pending=queue.rootStatus(target)
    queue.stop()
    respond({schema_version:1,root_revision:0,root:null})
    await expect(pending).rejects.toThrow('owner-root-status-unavailable')
    expect(await queue.rootStatus(target)).toEqual({supported:false,rootRevision:0,root:null})
    await expect(queue.rootRevoke({...target,expectedRootRevision:1})).rejects.toThrow('owner-root-busy')
    expect(client.sendConnectedOnly).toHaveBeenCalledTimes(1)
  })
  it('does not replay or notify after stop during ACK',async()=>{
    const {queue,client,completed,respond,poll}=fake()
    const pending=poll()
    respond({request:{...sample,lease_expires_at_ms:Date.now()+10_000}})
    await Promise.resolve()
    await Promise.resolve()
    expect(client.sendConnectedOnly).toHaveBeenCalledTimes(2)
    completed.mockClear()
    respond({state:'completed'})
    queue.stop()
    await pending
    expect(client.sendConnectedOnly).toHaveBeenCalledTimes(2)
    expect(completed).not.toHaveBeenCalled()
  })
  it('does not replay ACK after a disconnect or a changed socket',async()=>{
    const {queue,client,respond,poll}=fake()
    const pending=poll()
    respond({request:{...sample,lease_expires_at_ms:Date.now()+10_000}})
    await Promise.resolve()
    await Promise.resolve()
    expect(client.sendConnectedOnly).toHaveBeenCalledTimes(2)
    client.state.connection='disconnected'
    client.ownerSessionGeneration='socket-2'
    respond(null,false)
    await pending
    expect(client.sendConnectedOnly).toHaveBeenCalledTimes(2)
    queue.stop()
  })
})
