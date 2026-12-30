import { createHash } from 'node:crypto'
import { describe, expect, it } from 'vitest'
import { parseOwnerTaskLease } from '../src/main/local-assistant-ordinary-tasks'
import { parseSelectedOrdinaryReservation, selectedOrdinaryReceiptMatches } from '../src/main/selected-ordinary-seed'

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
    const selected_settings={
      route_id:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',revision:'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
      provider:'openai_compatible',profile_id:'rout',model:'qwen/qwen4-35b',reasoning_selection:'core_default'
    }
    const settings_digest=createHash('sha256').update(JSON.stringify(selected_settings)).digest('hex')
    const selected={...lease,task_id:'local-assistant-task-selected-'+id,client_message_id:'local-assistant-message-selected-'+id,
      selected_settings,settings_digest}
    expect(parseOwnerTaskLease({...lease,selected_settings,settings_digest},1000)).toBeNull()
    expect(parseOwnerTaskLease({...lease,task_id:selected.task_id,client_message_id:selected.client_message_id},1000)).toBeNull()
    expect(parseOwnerTaskLease(selected,1000)).toEqual(selected)
    const reordered=Object.fromEntries(Object.entries(selected_settings).reverse())
    expect(parseOwnerTaskLease({...selected,selected_settings:reordered},1000)).toEqual(selected)
    for(const invalid of [
      {...lease,selected_settings},{...lease,settings_digest},
      {...selected,settings_digest:'f'.repeat(64)}, {...selected,extra:'unknown'},
      {...selected,selected_settings:{...selected_settings,reasoning_selection:'high'}},
      {...selected,selected_settings:{...selected_settings,provider:'literouter'}},
      {...selected,selected_settings:{...selected_settings,secret:'synthetic'}},
      {...selected,selected_settings:{...selected_settings,revision:selected_settings.route_id}}
    ]) expect(parseOwnerTaskLease(invalid,1000)).toBeNull()
    const reservation=parseSelectedOrdinaryReservation(selected_settings,settings_digest)!
    const effective={...selected_settings,permission_mode:'read_only',isolation_mode:'shared_workspace',route_policy:'verified_free_only'}
    expect(selectedOrdinaryReceiptMatches(effective,settings_digest,reservation)).toBe(true)
    expect(selectedOrdinaryReceiptMatches({...effective,permission_mode:'full'},settings_digest,reservation)).toBe(false)
    expect(selectedOrdinaryReceiptMatches({...effective,route_policy:'fallback'},settings_digest,reservation)).toBe(false)
    expect(selectedOrdinaryReceiptMatches(effective,'f'.repeat(64),reservation)).toBe(false)

    for (const invalid of [
      {...lease, goal:'different'}, {...lease, task_id:'another-task'},
      {...lease, lease_expires_at_ms:1000}, {...lease, lease_expires_at_ms:16_001},
      {...lease, grant_revision:0}, {...lease, project_id:'ordinary-name'},
      {...lease, connection_id:id}
    ]) expect(parseOwnerTaskLease(invalid,1000)).toBeNull()
  })
})
