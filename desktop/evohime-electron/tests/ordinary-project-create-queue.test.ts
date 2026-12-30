import { describe, expect, it } from 'vitest'
import { parseOrdinaryProjectCreateLease } from '../src/main/ordinary-project-create-queue'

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
})
