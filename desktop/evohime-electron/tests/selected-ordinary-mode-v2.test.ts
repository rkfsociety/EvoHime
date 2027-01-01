import { createHash } from 'node:crypto'
import { describe, expect, it } from 'vitest'
import { parseSelectedOrdinarySettings, parseSelectedOrdinaryModeV2Reservation, selectedOrdinaryModeV2ReceiptMatches, selectedOrdinaryModeV2Session } from '../src/main/selected-ordinary-seed'

const base={route_id:'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa',revision:'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
  provider:'openai_compatible',profile_id:'rout',model:'qwen/qwen4-35b',reasoning_selection:'core_default'} as const
function reservation(permission_mode?:'read_only'|'ask'|'full') {
  const settings={...base,...(permission_mode && permission_mode!=='read_only' ? {permission_mode} : {})}
  return parseSelectedOrdinaryModeV2Reservation(settings,createHash('sha256').update(JSON.stringify(settings),'utf8').digest('hex'))!
}

describe('selected ordinary permission modes v2',()=>{
  it('accepts exact configured model identifiers, never aliases or dynamic routes',()=>{
    expect(parseSelectedOrdinarySettings({...base,model:'fixture/other-model@explicit'})?.model).toBe('fixture/other-model@explicit')
    for (const model of ['alias','fixture/model@cheapest','fixture/model@FASTEST','fixture/model/extra','fixture/model\n']) {
      expect(parseSelectedOrdinarySettings({...base,model})).toBeNull()
    }
  })
  it('leaves read_only on the legacy parser and binds ask/full as the last signed field',()=>{
    const ask=reservation('ask'),full=reservation('full')
    expect(parseSelectedOrdinaryModeV2Reservation(base,createHash('sha256').update(JSON.stringify(base),'utf8').digest('hex'))).toBeNull()
    expect(parseSelectedOrdinaryModeV2Reservation({...base,permission_mode:'read_only'},'0'.repeat(64))).toBeNull()
    expect(Object.keys(ask.settings).at(-1)).toBe('permission_mode')
    expect(Object.keys(full.settings).at(-1)).toBe('permission_mode')
    expect(selectedOrdinaryModeV2Session(full.settings)).toEqual({provider:'openai_compatible',profileId:'rout',model:'qwen/qwen4-35b',
      isolationMode:'shared_workspace',reasoningEffort:'auto'})
  })

  it('rejects unknown fields, explicit default, altered digest and mode-mismatched receipts',()=>{
    const full=reservation('full')
    const settings={...base,permission_mode:'full'}
    const digest=createHash('sha256').update(JSON.stringify(settings),'utf8').digest('hex')
    expect(parseSelectedOrdinaryModeV2Reservation({...settings,extra:'secret'},digest)).toBeNull()
    expect(parseSelectedOrdinaryModeV2Reservation(settings,'f'.repeat(64))).toBeNull()
    const effective={...settings,isolation_mode:'shared_workspace',route_policy:'verified_free_only'}
    expect(selectedOrdinaryModeV2ReceiptMatches(effective,digest,full)).toBe(true)
    expect(selectedOrdinaryModeV2ReceiptMatches({...effective,permission_mode:'ask'},digest,full)).toBe(false)
    expect(selectedOrdinaryModeV2ReceiptMatches({...effective,route_policy:'fallback'},digest,full)).toBe(false)
  })
})
