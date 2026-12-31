import { describe, expect, it } from 'vitest'
import { nativePilotPayload, nativePilotSupported } from '../src/renderer/src/native-pilot'

describe('one-shot native pilot',()=>{
  it('does not advertise a normal fallback and requires exact negotiated peer capability',()=>{
    expect(nativePilotSupported([])).toBe(false)
    expect(nativePilotSupported(['ordinary_chat_turn_queue','ordinary_chat_native_antigravity_v1'])).toBe(false)
    expect(nativePilotSupported(['ordinary_chat_turn_queue'])).toBe(false)
    expect(nativePilotSupported(['ordinary_chat_native_owner_v2'])).toBe(false)
    expect(nativePilotSupported(['ordinary_chat_turn_queue','ordinary_chat_native_owner_v2'])).toBe(true)
    expect(nativePilotPayload()).toEqual({preferredRouteHint:'antigravity_native',executionKind:'dialogue',model:'gemini-4-carbon-medium',
      permissionMode:'full',isolationMode:'shared_workspace',reasoningEffort:'medium'})
    expect(nativePilotPayload()).not.toHaveProperty('provider')
    expect(nativePilotPayload()).not.toHaveProperty('profileId')
  })
})
