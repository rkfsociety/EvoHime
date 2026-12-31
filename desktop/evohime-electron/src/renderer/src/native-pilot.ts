/** A one-shot route is independent from the persistent normal provider selection. */
export function nativePilotSupported(capabilities: readonly unknown[]): boolean {
  return capabilities.includes('ordinary_chat_turn_queue') && capabilities.includes('ordinary_chat_native_owner_v2')
}

/** Project-free native chat needs its additive Core/Shell authority contract. */
export function nativePrivateChatContextSupported(capabilities: readonly unknown[]): boolean {
  return nativePilotSupported(capabilities) && capabilities.includes('ordinary_chat_native_private_context_v1')
}

/** Current pilot only. Never include a normal provider/profile or fallback. */
export function nativePilotPayload() {
  return {preferredRouteHint:'antigravity_native', executionKind:'dialogue', model:'gemini-4-carbon-medium',
    permissionMode:'full', isolationMode:'shared_workspace', reasoningEffort:'medium'} as const
}
