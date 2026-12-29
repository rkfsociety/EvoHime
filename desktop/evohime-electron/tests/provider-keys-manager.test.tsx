// @vitest-environment jsdom
import { cleanup, render, screen, waitFor, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { CommandOutcome, EvoHimeApiV1, ProviderKind, ProviderProfileId, ProviderSummary, RendererCommand } from '../src/shared/api'
import { ProviderForm } from '../src/renderer/src/ProviderForm'
import { ProviderStateProvider } from '../src/renderer/src/provider-state'

type Family = NonNullable<ProviderSummary['credentialFamilies']>[number]
type Key = Family['keys'][number]
const calls: { command: string; payload: Record<string, unknown> }[] = []
let current: ProviderSummary

function key(id: string, name: string, selected: boolean): Key {
  return { id, name, selected, configured: true }
}
function ok<C extends RendererCommand>(value: unknown): CommandOutcome<C> {
  return { ok: true, value } as CommandOutcome<C>
}
function family(provider: Family['provider'], profileId?: ProviderProfileId, keys: readonly Key[] = [], selectedKeyId: string | null = null): Family {
  return { provider, ...(profileId ? { profileId } : {}), revision: 0, selectedKeyId, keys }
}

function updateFamily(next: Family) {
  const credentialFamilies = [...(current.credentialFamilies ?? []).filter(entry =>
    entry.provider !== next.provider || entry.profileId !== next.profileId), next]
  const configured = next.selectedKeyId !== null
  const profiles = next.provider === 'openai_compatible' || next.provider === 'literouter'
    || next.provider === 'openai_responses'
    ? { ...current.profiles, [next.provider]: { ...current.profiles[next.provider], configured } }
    : current.profiles
  const compatibleProfiles = next.provider === 'openai_compatible' && next.profileId
    ? { ...current.compatibleProfiles, [next.profileId]: {
      ...current.compatibleProfiles?.[next.profileId]!,
      configured
    } }
    : current.compatibleProfiles
  const selected = current.provider === next.provider && (next.provider !== 'openai_compatible' || current.profileId === next.profileId)
  current = {
    ...current, profiles, credentialFamilies,
    ...(compatibleProfiles ? { compatibleProfiles } : {}),
    ...(selected ? { configured } : {})
  }
}

function choose(provider: ProviderKind, profileId?: ProviderProfileId) {
  const profile = provider === 'openai_compatible' && profileId
    ? current.compatibleProfiles?.[profileId] ?? current.profiles.openai_compatible
    : current.profiles[provider]
  current = {
    ...current, provider, ...profile,
    ...(provider === 'openai_compatible' && profileId ? { profileId } : {}),
    profiles: { ...current.profiles, [provider]: profile }
  }
}

beforeEach(() => {
  calls.length = 0
  current = {
    provider: 'literouter', model: 'model-a', baseUrl: '', tier: 'free', configured: false,
    hiveApiKeyConfigured: false, hiveFallbackApiKeyConfigured: false,
    profiles: {
      literouter: { model: 'model-a', baseUrl: '', tier: 'free', configured: false },
      openai_compatible: { model: '', baseUrl: '', tier: 'paid', configured: false },
      openai_responses: { model: '', baseUrl: '', tier: 'paid', configured: false },
      ollama: { model: 'local', baseUrl: 'http://127.0.0.1:11434/v1', tier: 'free', configured: true }
    },
    compatibleProfiles: {
      rout: { model: 'qwen/qwen4-35b', baseUrl: 'https://api.rout.my/v1', tier: 'free', configured: true, profileId: 'rout' },
      deepseek: { model: 'deepseek-chat', baseUrl: 'https://api.deepseek.com/v1', tier: 'paid', configured: true, profileId: 'deepseek' }
    },
    credentialFamilies: [
      family('literouter'),
      family('openai_compatible', 'rout', [key('rout-a', 'Route work', true), key('rout-b', 'Route home', false)], 'rout-a'),
      family('openai_compatible', 'deepseek', [key('deepseek-a', 'DeepSeek work', true)], 'deepseek-a')
    ]
  }
  const api: EvoHimeApiV1 = {
    apiVersion: 1,
    invoke: (async (command: RendererCommand, raw: unknown) => {
      const payload = (raw ?? {}) as Record<string, unknown>
      calls.push({ command, payload })
      if (command === 'provider.get') return ok(current)
      if (command === 'provider.select') {
        choose(payload.provider as ProviderKind, payload.profileId as ProviderProfileId | undefined)
        return ok({ summary: current, restarted: false })
      }
      if (command === 'provider.save') {
        const provider = payload.provider as Family['provider']
        const profileId = payload.profileId as ProviderProfileId | undefined
        choose(provider, profileId)
        if (!current.credentialFamilies?.some(entry => entry.provider === provider && entry.profileId === profileId)) {
          updateFamily(family(provider, profileId))
        }
        return ok({ summary: current, restarted: false })
      }
      if (command === 'provider.credentials.save' || command === 'provider.credentials.select' || command === 'provider.credentials.remove') {
        const previous = current.credentialFamilies?.find(entry =>
          entry.provider === payload.provider && entry.profileId === payload.profileId)
        if (!previous || previous.revision !== payload.expectedRevision) return { ok: false, code: 'invalid-payload', message: 'stale fixture' }
        let keys = previous.keys
        let selectedKeyId = previous.selectedKeyId
        if (command === 'provider.credentials.save') {
          if (typeof payload.keyId === 'string') {
            keys = keys.map(entry => entry.id === payload.keyId ? { ...entry, name: String(payload.name) } : entry)
          } else {
            keys = [...keys, key('new-key', String(payload.name), false)]
          }
        } else if (command === 'provider.credentials.select') {
          selectedKeyId = String(payload.keyId)
          keys = keys.map(entry => ({ ...entry, selected: entry.id === selectedKeyId }))
        } else {
          keys = keys.filter(entry => entry.id !== payload.keyId)
          if (selectedKeyId === payload.keyId) selectedKeyId = null
        }
        updateFamily({ ...previous, revision: previous.revision + 1, keys, selectedKeyId })
        return ok({ summary: current, restarted: false })
      }
      return ok({ accepted: true })
    }) as EvoHimeApiV1['invoke'],
    subscribe: () => () => {},
    writeClipboardText: async () => true,
    openExternal: async () => true,
    setLocale: () => {},
    setTheme: () => {},
    pathForFile: () => ''
  }
  Object.defineProperty(window, 'evohime', { value: { v1: api }, configurable: true })
})

afterEach(() => { cleanup(); vi.restoreAllMocks() })

function renderForm() {
  render(<ProviderStateProvider><ProviderForm connection="connected" /></ProviderStateProvider>)
}
async function manager() {
  return within(await screen.findByRole('region', { name: 'Ключи провайдера' }))
}
async function addKey(name: string, secret: string) {
  const ui = await manager()
  await userEvent.click(ui.getByRole('button', { name: 'Добавить ключ' }))
  await userEvent.type(ui.getByLabelText('Название ключа'), name)
  const password = ui.getByLabelText('Ключ API') as HTMLInputElement
  expect(password.type).toBe('password')
  await userEvent.type(password, secret)
  await userEvent.click(ui.getByRole('button', { name: 'Сохранить', exact: true }))
}

describe('unified named provider credentials', () => {
  it('creates, explicitly activates, renames without retyping the secret, and removes exactly one LiteRouter key', async () => {
    renderForm()
    const ui = await manager()
    expect(screen.queryByRole('region', { name: 'Ключи LiteRouter' })).toBeNull()
    await addKey('Work', 'secret-test-key')
    await ui.findByText('Ключ сохранён. Выберите его активным для использования.')
    expect(ui.getByText('Активный ключ не выбран')).toBeTruthy()
    expect(calls).toContainEqual({ command: 'provider.credentials.save', payload: {
      provider: 'literouter', expectedRevision: 0, name: 'Work', apiKey: 'secret-test-key'
    } })
    expect(calls.some(call => call.command === 'provider.credentials.select')).toBe(false)
    expect(calls.some(call => call.command === 'provider.save')).toBe(false)
    expect(ui.queryByLabelText('Ключ API')).toBeNull()
    expect(document.body.textContent).not.toContain('secret-test-key')

    await userEvent.click(ui.getByRole('button', { name: 'Сделать активным' }))
    await ui.findByText('Активный ключ: Work')
    expect(calls).toContainEqual({ command: 'provider.credentials.select', payload: {
      provider: 'literouter', keyId: 'new-key', expectedRevision: 1
    } })
    await userEvent.click(ui.getByRole('button', { name: 'Изменить ключ' }))
    expect((ui.getByLabelText('Ключ API') as HTMLInputElement).value).toBe('')
    await userEvent.clear(ui.getByLabelText('Название ключа'))
    await userEvent.type(ui.getByLabelText('Название ключа'), 'New name')
    await userEvent.click(ui.getByRole('button', { name: 'Сохранить', exact: true }))
    await ui.findByText('Активный ключ: New name')
    expect(calls).toContainEqual({ command: 'provider.credentials.save', payload: {
      provider: 'literouter', keyId: 'new-key', expectedRevision: 2, name: 'New name', apiKey: ''
    } })

    vi.spyOn(window, 'confirm').mockReturnValue(true)
    await userEvent.click(ui.getByRole('button', { name: 'Удалить ключ' }))
    await ui.findByText('Активный ключ не выбран')
    expect(calls).toContainEqual({ command: 'provider.credentials.remove', payload: {
      provider: 'literouter', keyId: 'new-key', expectedRevision: 3
    } })
  })

  it('isolates vendor profile lists and discards an unsaved password when switching providers', async () => {
    renderForm()
    await userEvent.selectOptions(await screen.findByLabelText('Провайдер'), 'rout')
    let ui = await manager()
    await ui.findByRole('option', { name: 'Route work' })
    expect(ui.queryByRole('option', { name: 'DeepSeek work' })).toBeNull()
    await userEvent.selectOptions(ui.getByLabelText('Сохранённые ключи'), 'rout-b')
    await userEvent.click(ui.getByRole('button', { name: 'Сделать активным' }))
    await ui.findByText('Активный ключ: Route home')
    expect(calls).toContainEqual({ command: 'provider.credentials.select', payload: {
      provider: 'openai_compatible', profileId: 'rout', keyId: 'rout-b', expectedRevision: 0
    } })
    await userEvent.click(ui.getByRole('button', { name: 'Изменить ключ' }))
    await userEvent.type(ui.getByLabelText('Ключ API'), 'not-for-deepseek')
    await userEvent.selectOptions(screen.getByLabelText('Провайдер'), 'deepseek')
    ui = await manager()
    await ui.findByRole('option', { name: 'DeepSeek work' })
    expect(ui.queryByRole('option', { name: 'Route home' })).toBeNull()
    expect(ui.queryByLabelText('Ключ API')).toBeNull()
    await userEvent.click(ui.getByRole('button', { name: 'Изменить ключ' }))
    expect((ui.getByLabelText('Ключ API') as HTMLInputElement).value).toBe('')
    expect(JSON.stringify(calls)).not.toContain('not-for-deepseek')
  })

  it('requires an explicit refresh after a stale family revision and never retries the secret write', async () => {
    renderForm()
    const ui = await manager()
    const previous = current.credentialFamilies?.find(entry => entry.provider === 'literouter')
    if (!previous) throw new Error('missing fixture family')
    updateFamily({ ...previous, revision: 1 })

    await addKey('Stale', 'stale-secret')
    await ui.findByRole('alert')
    expect(ui.getByRole('alert').textContent).not.toContain('stale fixture')
    expect(calls.filter(call => call.command === 'provider.credentials.save')).toHaveLength(1)
    await userEvent.click(ui.getByRole('button', { name: 'Обновить список ключей' }))
    await waitFor(() => expect(ui.queryByLabelText('Ключ API')).toBeNull())
    expect(calls.filter(call => call.command === 'provider.credentials.save')).toHaveLength(1)
    expect(calls.filter(call => call.command === 'provider.get')).toHaveLength(2)
    await addKey('Fresh', 'fresh-secret')
    await ui.findByText('Ключ сохранён. Выберите его активным для использования.')
    expect(calls).toContainEqual({ command: 'provider.credentials.save', payload: {
      provider: 'literouter', expectedRevision: 1, name: 'Fresh', apiKey: 'fresh-secret'
    } })
  })

  it('saves an unconfigured endpoint without a secret before adding a key, and hides the manager for keyless Ollama', async () => {
    renderForm()
    await userEvent.selectOptions(await screen.findByLabelText('Провайдер'), 'openai_responses')
    let ui = await manager()
    expect(ui.getByText('Сначала сохраните адрес и настройки провайдера.')).toBeTruthy()
    expect((ui.getByRole('button', { name: 'Добавить ключ' }) as HTMLButtonElement).disabled).toBe(true)
    await userEvent.click(screen.getByRole('button', { name: 'Сохранить настройки провайдера' }))
    await waitFor(() => expect((ui.getByRole('button', { name: 'Добавить ключ' }) as HTMLButtonElement).disabled).toBe(false))
    expect(calls.find(call => call.command === 'provider.save')?.payload).toMatchObject({
      provider: 'openai_responses', apiKey: ''
    })
    await addKey('Response key', 'response-secret')
    await ui.findByText('Ключ сохранён. Выберите его активным для использования.')
    expect(calls).toContainEqual({ command: 'provider.credentials.save', payload: {
      provider: 'openai_responses', expectedRevision: 0, name: 'Response key', apiKey: 'response-secret'
    } })
    await userEvent.selectOptions(screen.getByLabelText('Провайдер'), 'ollama')
    await waitFor(() => expect(screen.queryByRole('region', { name: 'Ключи провайдера' })).toBeNull())
    expect(screen.queryByLabelText('Ключ API')).toBeNull()
  })
})
