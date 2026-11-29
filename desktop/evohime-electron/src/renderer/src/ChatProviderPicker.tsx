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
  readonly configured: boolean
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
 * task against whichever profile happened to be active in settings.
 */
function compatibleOptions(summary: ProviderSummary | null): readonly ChatProviderOption[] {
  const saved = summary?.compatibleProfiles ?? {}
  const activeId = summary?.provider === 'openai_compatible' ? summary.profileId : undefined
  const ids = PROVIDER_PROFILE_IDS.filter((profileId) => saved[profileId] !== undefined || profileId === activeId)
  if (ids.length === 0) {
    return [{
      key: 'openai_compatible',
      provider: 'openai_compatible',
      label: LABELS.openai_compatible,
      configured: summary?.profiles?.openai_compatible?.configured === true
    }]
  }
  return ids.map((profileId) => {
    const active = profileId === activeId && summary?.provider === 'openai_compatible'
    return {
      key: chatProviderOptionKey('openai_compatible', profileId),
      provider: 'openai_compatible' as const,
      profileId,
      label: PROVIDER_PROFILE_LABELS[profileId],
      configured: saved[profileId]?.configured === true || (active && summary?.configured === true)
    }
  })
}

export interface ChatProviderPickerProps {
  readonly connection: ConnectionState
  readonly value: ChatProviderMode
  /** Vendor profile when `value` is `openai_compatible`. */
  readonly profileId?: ProviderProfileId | null
  readonly onChange: (value: ChatProviderMode, profileId?: ProviderProfileId) => void
  readonly disabled?: boolean
  readonly perChat?: boolean
}

/** One provider/mode choice for the next chat task. */
export function ChatProviderPicker({ connection, value, profileId = null, onChange, disabled = false, perChat = false }: ChatProviderPickerProps): React.JSX.Element {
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

  const currentKey = chatProviderOptionKey(value, profileId)

  const options = useMemo(() => {
    // The composer must offer every transport, not only the ones already
    // configured in settings: the provider choice belongs here, and an
    // unconfigured entry stays selectable (marked as needing a key) so the
    // task route can be picked before visiting settings. Configured routes
    // come first so a working provider is always one click away.
    const apiOptions = PROVIDER_KINDS.flatMap((provider): readonly ChatProviderOption[] => (
      provider === 'openai_compatible'
        ? compatibleOptions(summary)
        : [{
            key: provider,
            provider,
            label: LABELS[provider],
            configured: summary?.profiles?.[provider]?.configured === true
          }]
    ))
    const withCodex: readonly ChatProviderOption[] = codex?.installed
      // Installation and readiness are different states. Keep an installed
      // CLI selectable even after a transient app-server/auth failure; the
      // model picker performs a fresh refresh when this route is selected.
      ? [...apiOptions, { key: 'codex_cli', provider: 'codex_cli', label: LABELS.codex_cli, configured: true }]
      : apiOptions
    return [...withCodex].sort((left, right) => Number(right.configured) - Number(left.configured))
  }, [codex?.installed, summary])

  useEffect(() => {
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
      ?? options.find((option) => option.configured)
      ?? options[0]
    if (preferred) onChange(preferred.provider, preferred.profileId)
  }, [currentKey, onChange, options, summary, value])

  // The settings surface changes the active provider for the next task too.
  // Keep the composer selection tied to that same Core-backed snapshot rather
  // than leaving a valid but stale localStorage choice selected.
  useEffect(() => {
    if (perChat || !summary) return
    const preferredProvider = summary.provider
    // Codex CLI is a task route, not the persisted API-provider profile. Once
    // it is selected, the API profile must not immediately overwrite it.
    if (value === 'codex_cli') return
    const preferredProfileId = preferredProvider === 'openai_compatible' ? summary.profileId : undefined
    if (!options.some((option) => option.provider === preferredProvider && option.profileId === preferredProfileId)) return
    if (chatProviderOptionKey(preferredProvider, preferredProfileId) === currentKey) return
    window.localStorage.setItem('evohime.chat-provider-mode', chatProviderOptionKey(preferredProvider, preferredProfileId))
    onChange(preferredProvider, preferredProfileId)
  }, [currentKey, onChange, options, perChat, summary, value])

  const select = async (nextKey: string): Promise<void> => {
    if (!api || nextKey === currentKey || switching) return
    const option = options.find((item) => item.key === nextKey)
    if (!option) return
    // A route without a stored key is a valid choice for the next task, but it
    // must not become the active API profile: provider.select rejects it and
    // the composer hint tells the user where the key belongs.
    if (!perChat && option.provider !== 'codex_cli' && option.configured) {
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
      <span className="sr-only">{translate("Провайдер задачи")}</span>
      <select
        aria-label={translate("Провайдер задачи")}
        value={options.some((option) => option.key === currentKey) ? currentKey : ''}
        disabled={disabled || switching || !connected}
        onChange={(event) => void select(event.target.value)}
      >
        {options.map((option) => (
          <option key={option.key} value={option.key}>
            {option.configured ? translate(option.label) : `${translate(option.label)} · ${translate("нужен ключ")}`}
          </option>
        ))}
      </select>
      <span className="composer__select-chevron" aria-hidden="true"><UiIcon name="chevron-down" size={12} /></span>
    </label>
  )
}
