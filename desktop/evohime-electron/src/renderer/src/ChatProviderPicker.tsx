import { translate } from './i18n'
import { useEffect, useMemo, useState } from 'react'

import {
  PROVIDER_KINDS,
  PROVIDER_PROFILE_IDS,
  type ChatProviderMode,
  type CodexStatus,
  type ConnectionState,
  type ProviderProfileId,
  type ProviderSummary
} from '@shared/api'

import { useShellApi } from './shell-api'
import { PROVIDER_PROFILE_LABELS } from './provider-labels'
import { useProviderState } from './provider-state'
import { UiIcon } from './UiIcon'

const CONNECTED_STATES: readonly ConnectionState[] = ['connected', 'replaying', 'resyncing']

const LABELS: Record<ChatProviderMode, string> = {
  literouter: 'LiteRouter',
  openai_compatible: 'OpenAI API',
  openai_responses: 'OpenAI Responses',
  ollama: 'Ollama',
  codex_cli: 'Codex CLI'
}

/** One selectable task route: a transport kind, optionally pinned to a vendor profile. */
interface ChatProviderOption {
  /** Stable `<select>` value; keeps provider and profile apart. */
  readonly key: string
  readonly provider: ChatProviderMode
  readonly profileId?: ProviderProfileId
  readonly label: string
}

/** Builds the `<select>` value for a provider/profile pair. */
export function chatProviderOptionKey(provider: ChatProviderMode, profileId?: ProviderProfileId | null): string {
  return provider === 'openai_compatible' && profileId ? `${provider}:${profileId}` : provider
}

/**
 * Reads back a composer selection persisted by {@link chatProviderOptionKey}.
 *
 * The stored value is written by an older build too, where the
 * OpenAI-compatible transport had no profile suffix, so an unknown or missing
 * payload resolves to `null` and the caller keeps its default route.
 */
export function parseChatProviderOptionKey(raw: string | null): { provider: ChatProviderMode; profileId?: ProviderProfileId } | null {
  if (raw === null || raw.length === 0) return null
  const [head, tail] = raw.split(':')
  if (head === undefined) return null
  if (tail !== undefined) {
    if (head !== 'openai_compatible') return null
    const profileId = PROVIDER_PROFILE_IDS.find((candidate) => candidate === tail)
    return profileId ? { provider: 'openai_compatible', profileId } : null
  }
  const known: readonly ChatProviderMode[] = [...PROVIDER_KINDS, 'codex_cli']
  const provider = known.find((candidate) => candidate === head)
  return provider ? { provider } : null
}

/**
 * Vendor profiles of the OpenAI-compatible transport.
 *
 * Every stored profile is a real endpoint with its own key and model, so each
 * one is listed separately: «OpenAI-compatible» alone would silently run the
 * task against whichever profile happened to be active in settings. A profile
 * without a stored key cannot run a task, so it is not offered here.
 */
function compatibleOptions(summary: ProviderSummary | null): readonly ChatProviderOption[] {
  const saved = summary?.compatibleProfiles ?? {}
  const activeId = summary?.provider === 'openai_compatible' ? summary.profileId : undefined
  const activeConfigured = summary?.provider === 'openai_compatible' && summary.configured === true
  const ids = PROVIDER_PROFILE_IDS.filter((profileId) => (
    saved[profileId]?.configured === true || (profileId === activeId && activeConfigured)
  ))
  return ids.map((profileId) => ({
    key: chatProviderOptionKey('openai_compatible', profileId),
    provider: 'openai_compatible' as const,
    profileId,
    label: PROVIDER_PROFILE_LABELS[profileId]
  }))
}

export interface ChatProviderPickerProps {
  readonly connection: ConnectionState
  readonly value: ChatProviderMode
  /** Vendor profile when `value` is `openai_compatible`. */
  readonly profileId?: ProviderProfileId | null
  readonly onChange: (value: ChatProviderMode, profileId?: ProviderProfileId) => void
  readonly disabled?: boolean
  readonly perChat?: boolean
  /** One-turn native route. It never mutates the saved API provider. */
  readonly nativeSelected?: boolean
  readonly nativeAvailable?: boolean
  readonly nativeUnavailableReason?: string
  readonly onNativeChange?: (selected: boolean) => void
}

/** One provider/mode choice for the next chat task. */
export function ChatProviderPicker({ connection, value, profileId = null, onChange, disabled = false, perChat = false,
  nativeSelected = false, nativeAvailable = false, nativeUnavailableReason, onNativeChange }: ChatProviderPickerProps): React.JSX.Element {
  const api = useShellApi()
  const { summary, apply } = useProviderState()
  const [codex, setCodex] = useState<CodexStatus | null>(null)
  const [switching, setSwitching] = useState(false)
  const connected = CONNECTED_STATES.includes(connection)

  useEffect(() => {
    if (!api) return
    void api.invoke('codex.getStatus', {}).then((outcome) => {
      if (outcome.ok) setCodex(outcome.value)
    })
  }, [api])

  const providerKey = chatProviderOptionKey(value, profileId)
  const currentKey = nativeSelected ? 'antigravity_cli' : providerKey

  const options = useMemo(() => {
    // Only routes that can actually run a task are offered: a provider without
    // a stored key would fail at the first request. OpenAI-compatible vendors
    // share one transport, so each stored key is its own entry.
    const apiOptions = PROVIDER_KINDS.flatMap((provider): readonly ChatProviderOption[] => (
      provider === 'openai_compatible'
        ? compatibleOptions(summary)
        : summary?.profiles?.[provider]?.configured === true
          ? [{ key: provider, provider, label: LABELS[provider] }]
          : []
    ))
    const withCodex: readonly ChatProviderOption[] = codex?.installed || value === 'codex_cli'
      // Installation and readiness are different states. Keep an installed
      // CLI selectable even after a transient app-server/auth failure; the
      // model picker performs a fresh refresh when this route is selected.
      ? [...apiOptions, { key: 'codex_cli', provider: 'codex_cli', label: LABELS.codex_cli }]
      : apiOptions
    return withCodex
  }, [codex?.installed, summary, value])

  useEffect(() => {
    if (nativeSelected) return
    if (!summary) return
    if (currentKey.length > 0 && options.some((option) => option.key === currentKey)) return
    // The stored selection may predate profile-aware keys. A chat saved as the
    // bare OpenAI-compatible transport ran the profile that was active back
    // then, so pin it to that same vendor instead of jumping to another one.
    const activeCompatible = value === 'openai_compatible' && summary.provider === 'openai_compatible'
      ? options.find((option) => option.provider === 'openai_compatible' && option.profileId === summary.profileId)
      : undefined
    const preferred = activeCompatible
      ?? options.find((option) => option.provider === value)
      ?? options[0]
    if (preferred) onChange(preferred.provider, preferred.profileId)
  }, [currentKey, nativeSelected, onChange, options, summary, value])

  // The settings surface changes the active provider for the next task too.
  // Keep the composer selection tied to that same Core-backed snapshot rather
  // than leaving a valid but stale localStorage choice selected.
  useEffect(() => {
    if (perChat || nativeSelected || !summary) return
    const preferredProvider = summary.provider
    // Codex CLI is a task route, not the persisted API-provider profile. Once
    // it is selected, the API profile must not immediately overwrite it.
    if (value === 'codex_cli') return
    const preferredProfileId = preferredProvider === 'openai_compatible' ? summary.profileId : undefined
    if (!options.some((option) => option.provider === preferredProvider && option.profileId === preferredProfileId)) return
    if (chatProviderOptionKey(preferredProvider, preferredProfileId) === currentKey) return
    window.localStorage.setItem('evohime.chat-provider-mode', chatProviderOptionKey(preferredProvider, preferredProfileId))
    onChange(preferredProvider, preferredProfileId)
  }, [currentKey, nativeSelected, onChange, options, perChat, summary, value])

  const select = async (nextKey: string): Promise<void> => {
    if (!api || nextKey === currentKey || switching) return
    if (nextKey === 'antigravity_cli') {
      if (nativeAvailable) onNativeChange?.(true)
      return
    }
    const option = options.find((item) => item.key === nextKey)
    if (!option) return
    if (nativeSelected) onNativeChange?.(false)
    // Every offered route has a stored key, so it can also become the active
    // API profile. Codex CLI is a task route, not a stored profile.
    if (!perChat && option.provider !== 'codex_cli') {
      setSwitching(true)
      try {
        const outcome = await api.invoke('provider.select', {
          provider: option.provider,
          ...(option.profileId ? { profileId: option.profileId } : {})
        })
        if (!outcome.ok) return
        apply(outcome.value.summary)
      } finally {
        setSwitching(false)
      }
    }
    if (!perChat) {
      window.localStorage.setItem('evohime.chat-provider-mode', option.key)
    }
    onChange(option.provider, option.profileId)
  }

  return (
    <label className="composer__provider">
      <span className="sr-only">{translate("Исполнитель задачи")}</span>
      <select
        aria-label={translate("Исполнитель задачи")}
        value={nativeSelected || options.some((option) => option.key === currentKey) ? currentKey : ''}
        disabled={disabled || switching || !connected || (options.length === 0 && !nativeAvailable && !nativeSelected)}
        onChange={(event) => void select(event.target.value)}
      >
        {options.length === 0 && !nativeSelected ? <option value="">{translate("Настрой провайдера")}</option> : null}
        {options.map((option) => (
          <option key={option.key} value={option.key}>{translate(option.label)}</option>
        ))}
        {onNativeChange || nativeSelected ? <option value="antigravity_cli" disabled={!nativeAvailable}>{translate('Antigravity CLI · Carbon / Medium')}{!nativeAvailable && nativeUnavailableReason ? ` — ${translate(nativeUnavailableReason)}` : ''}</option> : null}
      </select>
      <span className="composer__select-chevron" aria-hidden="true"><UiIcon name="chevron-down" size={12} /></span>
    </label>
  )
}
