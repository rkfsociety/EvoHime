// Dev-only visual fixture. Never imports the native updater or connects to IPC.
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import type { EvoHimeUpdaterApi, UpdaterUiModule, UpdaterUiStatus } from '@shared/updater'
import { applyAppearance, DEFAULT_APPEARANCE } from './appearance'
import { setAppLocale } from './i18n'
import { UpdaterApp } from './UpdaterApp'

const labels = [
  ['shell-host', 'Оболочка Electron', 'Встроенный браузер работает в изолированном процессе.'],
  ['ui-bundle', 'Интерфейс EvoHime', 'Обновлён вид маршрутов и инструментов.'],
  ['core', 'EvoHime Core', 'Улей учитывает подтверждённую работу дочерних агентов.'],
  ['hive', 'Улей', 'Уточнены причины ожидания.'],
  ['computer-use', 'Управление экраном и IDE', 'Наведение без клика с проверкой границ.'],
  ['model-router', 'Маршрутизатор моделей', 'Проверка совместимости локальных моделей.']
] as const
const modules: UpdaterUiModule[] = labels.map(([id, label, summary], index) => ({
  id, label, installed: '0.0.100', available: '0.0.101',
  summary, changes: [summary], state: index === 0 ? 'active' : 'pending'
}))
const fixture: UpdaterUiStatus = {
  phase: 'applying', heading: 'Скачиваю обновление',
  badge: 'v0.0.100 → v0.0.101 · 13.8 / 158.1 МБ',
  message: 'Оболочка Electron · 1.1 МБ/с · осталось ~2 мин',
  detail: '', percent: 8, modules, canApply: false
}
const theme = new URLSearchParams(location.search).get('theme') === 'light' ? 'light' : 'dark'
applyAppearance({ ...DEFAULT_APPEARANCE, theme, locale: 'ru' })
setAppLocale('ru')
const api: EvoHimeUpdaterApi = {
  getStatus: async () => fixture,
  subscribe: () => () => {},
  close: async () => {},
  minimize: async () => {},
  hideToTray: async () => {}
}
Object.defineProperty(window, 'evohimeUpdater', { value: api, configurable: true })
const root = document.getElementById('root')
if (!root) throw new Error('Updater studio root is missing')
createRoot(root).render(<StrictMode><UpdaterApp /></StrictMode>)
