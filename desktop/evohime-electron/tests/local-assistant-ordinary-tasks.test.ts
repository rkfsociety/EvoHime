import { createHash } from 'node:crypto'
import { describe, expect, it } from 'vitest'
import { parseOwnerTaskLease } from '../src/main/local-assistant-ordinary-tasks'

describe('private owner ordinary task lease', () => {
  it('accepts only exact bounded identity, goal digest and unexpired canonical lease', () => {
    const id='12345678-1234-4234-8234-123456789abc'
    const goal='Read only'
    const lease={
      connection_id:'local-assistant-'+id, operation_id:id, grant_revision:2,
      project_id:'shell-project-'+'a'.repeat(64), identity_digest:'b'.repeat(64), project_version:1,
      goal, goal_digest:createHash('sha256').update(goal).digest('hex'),
      chat_id:'local-assistant-chat-'+id, task_id:'local-assistant-task-'+id,
      client_message_id:'local-assistant-message-'+id, lease:id, lease_expires_at_ms:11_000
    }
    expect(parseOwnerTaskLease(lease,1000)).toEqual(lease)
    for (const invalid of [
      {...lease, goal:'different'}, {...lease, task_id:'another-task'},
      {...lease, lease_expires_at_ms:1000}, {...lease, lease_expires_at_ms:16_001},
      {...lease, grant_revision:0}, {...lease, project_id:'ordinary-name'},
      {...lease, connection_id:id}
    ]) expect(parseOwnerTaskLease(invalid,1000)).toBeNull()
  })
})
