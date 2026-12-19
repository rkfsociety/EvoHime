// @vitest-environment jsdom
import { cleanup, render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { afterEach, expect, it, vi } from 'vitest'
import { HiveCatalogDropdown } from '../src/renderer/src/HiveCatalogDropdown'

afterEach(() => cleanup())

it('filters long model ids and selects a draft without saving', async () => {
  const onSelect = vi.fn()
  render(<HiveCatalogDropdown label="Модель Улья" current="custom/model" includeCurrent
    models={['google/gemini-4-neon', 'openai/gpt-example']} disabled={false} onSelect={onSelect} />)
  await userEvent.click(screen.getByRole('button', { name: 'Модель Улья' }))
  expect(screen.getByRole('option', { name: 'custom/model' })).toBeTruthy()
  await userEvent.type(screen.getByRole('textbox', { name: 'Поиск модели' }), 'gemini')
  expect(screen.queryByRole('option', { name: 'openai/gpt-example' })).toBeNull()
  await userEvent.click(screen.getByRole('option', { name: 'google/gemini-4-neon' }))
  expect(onSelect).toHaveBeenCalledWith('google/gemini-4-neon')
})

it('allows resetting to the provider default', async () => {
  const onSelect = vi.fn()
  render(<HiveCatalogDropdown label="Резервная модель Улья" current="model" includeCurrent
    models={['model']} disabled={false} onSelect={onSelect} />)
  await userEvent.click(screen.getByRole('button', { name: 'Резервная модель Улья' }))
  await userEvent.click(screen.getByRole('option', { name: 'По умолчанию провайдера' }))
  expect(onSelect).toHaveBeenCalledWith('')
})
