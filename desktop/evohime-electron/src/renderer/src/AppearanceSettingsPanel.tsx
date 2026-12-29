import { useEffect, useRef, useState } from 'react'

import { BrandLotus } from './BrandLotus'
import { ACCENT_COLORS, DEFAULT_APPEARANCE, themeStyle, type AppearanceSettings } from './appearance'
import { useT } from './i18n'
import { UiIcon } from './UiIcon'

const themes = [['dark', 'Тёмная'], ['light', 'Светлая'], ['system', 'Как в Windows']] as const
const accents = [
  ['violet', 'Фиолетовый'], ['blue', 'Синий'],
  ['teal', 'Бирюзовый'], ['rose', 'Розовый']
] as const

// Store a bounded raster copy only. Never persist paths or original metadata.
async function wallpaperCopy(file: File): Promise<string> {
  if (!['image/jpeg', 'image/png', 'image/webp'].includes(file.type) || file.size > 12 * 1024 * 1024) {
    throw new Error('Unsupported wallpaper')
  }
  const bitmap = await createImageBitmap(file)
  try {
    const canvas = document.createElement('canvas')
    const scale = Math.min(1, 1600 / Math.max(bitmap.width, bitmap.height))
    canvas.width = Math.max(1, Math.round(bitmap.width * scale))
    canvas.height = Math.max(1, Math.round(bitmap.height * scale))
    const context = canvas.getContext('2d')
    if (!context) throw new Error('Canvas unavailable')
    context.drawImage(bitmap, 0, 0, canvas.width, canvas.height)
    return canvas.toDataURL('image/jpeg', 0.8)
  } finally {
    bitmap.close()
  }
}

interface Props {
  readonly settings: AppearanceSettings
  readonly onChange: (settings: AppearanceSettings) => void
}

export function AppearanceSettingsPanel({ settings, onChange }: Props): React.JSX.Element {
  const t = useT()
  const [name, setName] = useState('')
  const [failed, setFailed] = useState(false)
  const [file, setFile] = useState<File | null>(null)
  const latest = useRef(settings)
  useEffect(() => { latest.current = settings }, [settings])
  useEffect(() => {
    if (!file) return
    let active = true
    void wallpaperCopy(file).then(wallpaper => {
      if (active) onChange({ ...latest.current, wallpaper })
    }, () => {
      if (active) setFailed(true)
    }).finally(() => {
      if (active) setFile(null)
    })
    return () => { active = false }
  }, [file, onChange])

  const patch = (values: Partial<AppearanceSettings>) => onChange({ ...settings, ...values })
  const duplicate = settings.presets.some(preset => preset.name.toLowerCase() === name.trim().toLowerCase())
  return (
    <section className="appearance-settings" aria-label={t('Внешний вид')}>
      <div className="appearance-settings__heading">
        <h3>{t('Внешний вид')}</h3>
        <button type="button" disabled={!!file} onClick={() => {
          setFailed(false)
          patch(themeStyle(DEFAULT_APPEARANCE))
        }}>{t('Сбросить')}</button>
      </div>
      <h4>{t('Тема')}</h4>
      <div className="theme-cards" role="group" aria-label={t('Тема')}
        data-eva-snapshot-region="appearance_theme_cards"
        style={{ backgroundColor: 'light-dark(#f7f8fb, #151b26)', isolation: 'isolate', overflow: 'hidden' }}>
        {themes.map(([theme, label]) => (
          <button type="button" key={theme} aria-pressed={settings.theme === theme} onClick={() => patch({ theme })}>
            <span className={`theme-preview theme-preview--${theme}`} aria-hidden="true">
              <BrandLotus size={88} />
            </span>
            {t(label)}
            {settings.theme === theme && <span className="theme-check"><UiIcon name="check" size={15} /></span>}
          </button>
        ))}
      </div>
      <div className="theme-row" role="group" aria-label={t('Цвет акцента')}>
        <span>{t('Цвет акцента')}</span>
        <div className="theme-swatches">
          {accents.map(([accent, label]) => {
            const selected = !settings.customColor && settings.accent === accent
            return <button type="button" key={accent} style={{ background: ACCENT_COLORS[accent] }} aria-label={t(label)} title={t(label)}
              aria-pressed={selected} onClick={() => patch({ accent, customColor: null })}>
              {selected && <UiIcon name="check" size={18} />}
            </button>
          })}
          <input type="color" className={settings.customColor ? 'theme-custom-selected' : undefined} aria-label={t('Свой цвет')} title={t('Свой цвет')} value={settings.customColor ?? ACCENT_COLORS[settings.accent]}
            onChange={event => patch({ customColor: event.target.value })} />
        </div>
      </div>
      <div className="theme-row" role="group" aria-label={t('Размер интерфейса')}>
        <span>{t('Размер интерфейса')}</span>
        <div className="theme-segments">{(['90', '100', '110'] as const).map(scale =>
          <button type="button" key={scale} aria-pressed={settings.scale === scale} onClick={() => patch({ scale })}>{scale}%</button>
        )}</div>
      </div>
      <div className="theme-row" role="group" aria-label={t('Плотность')}>
        <span>{t('Плотность')}</span>
        <div className="theme-segments">{(['comfortable', 'compact'] as const).map(density =>
          <button type="button" key={density} aria-pressed={settings.density === density} onClick={() => patch({ density })}>
            {t(density === 'comfortable' ? 'Комфортная' : 'Компактная')}
          </button>
        )}</div>
      </div>
      <label className="theme-row">{t('Уменьшить анимацию')}
        <span className="theme-switch">
          <input type="checkbox" role="switch" checked={settings.reduceMotion} onChange={event => patch({ reduceMotion: event.target.checked })} />
          <span className="theme-switch__track" aria-hidden="true" />
        </span>
      </label>
      <label className="theme-row">{t('Язык')}
        <select value={settings.locale} onChange={event => patch({ locale: event.target.value as AppearanceSettings['locale'] })}>
          <option value="ru">{t('Русский')}</option><option value="en">{t('Английский')}</option>
        </select>
      </label>
      <h4>{t('Звук')}</h4>
      <label className="theme-row">{t('Звуковые уведомления')}
        <span className="theme-switch">
          <input type="checkbox" role="switch" checked={settings.notificationSounds !== false} onChange={event => patch({ notificationSounds: event.target.checked })} />
          <span className="theme-switch__track" aria-hidden="true" />
        </span>
      </label>
      <p className="appearance-settings__sound-hint">{t('Готовый ответ, ошибка и запрос разрешения. Громкость зависит от настроек Windows.')}</p>
      <h4>{t('Живая Ева')}</h4>
      <label className="theme-row">{t('Показывать Еву')}
        <span className="theme-switch">
          <input type="checkbox" role="switch" checked={settings.companionEnabled !== false} onChange={event => patch({ companionEnabled: event.target.checked })} />
          <span className="theme-switch__track" aria-hidden="true" />
        </span>
      </label>
      <label className="theme-row">{t('Размер персонажа')}
        <span><input type="range" min="48" max="104" value={settings.companionSize ?? 72} disabled={settings.companionEnabled === false} onChange={event => patch({ companionSize: event.target.valueAsNumber })} /> {settings.companionSize ?? 72}px</span>
      </label>
      <label className="theme-row">{t('Интенсивность движения')}
        <span><input type="range" min="0" max="100" value={settings.companionIntensity ?? 50} disabled={settings.reduceMotion || settings.companionEnabled === false} onChange={event => patch({ companionIntensity: event.target.valueAsNumber })} /> {settings.companionIntensity ?? 50}%</span>
      </label>
      <h4>{t('Оформление окна')}</h4>
      {(['transparency', 'glow'] as const).map(key => (
        <label className="theme-row" key={key}>
          {t(key === 'glow' ? 'Свечение лотоса' : 'Прозрачность панелей')}
          <span><input type="range" min="0" max="100" value={settings[key]} onChange={event => patch({ [key]: event.target.valueAsNumber })} /> {settings[key]}%</span>
        </label>
      ))}
      <label className="theme-row">{t('Анимация лотоса')}
        <select disabled={settings.reduceMotion} value={settings.lotus} onChange={event => patch({ lotus: event.target.value as AppearanceSettings['lotus'] })}>
          <option value="breathe">{t('Дыхание')}</option><option value="float">{t('Парение')}</option><option value="still">{t('Без движения')}</option>
        </select>
      </label>
      <div className="theme-row">
        <label>{t('Фон окна')} <input type="file" disabled={!!file} accept="image/png,image/jpeg,image/webp" onChange={event => {
          setFailed(false)
          setFile(event.target.files?.[0] ?? null)
          event.target.value = ''
        }} /></label>
        {settings.wallpaper && <button type="button" disabled={!!file} onClick={() => patch({ wallpaper: null })}>{t('Убрать фон')}</button>}
      </div>
      {failed && <p role="alert">{t('Не удалось загрузить фон. Выбери PNG, JPEG или WebP до 12 МБ.')}</p>}
      <h4>{t('Мои темы')}</h4>
      <form className="theme-row" onSubmit={event => {
        event.preventDefault()
        if (!name.trim() || duplicate || file) return
        patch({ presets: [...settings.presets, { name: name.trim(), style: themeStyle(settings) }] })
        setName('')
      }}>
        <input type="text" value={name} maxLength={40} aria-label={t('Название темы')} placeholder={t('Название темы')} onChange={event => setName(event.target.value)} />
        <button type="submit" disabled={!name.trim() || duplicate || !!file}>{t('Сохранить')}</button>
      </form>
      {duplicate && <p role="status">{t('Такое название уже занято')}</p>}
      {settings.presets.map(preset => <div className="theme-row" key={preset.name}>
        <button type="button" disabled={!!file} onClick={() => patch(preset.style)}>{preset.name}</button>
        <button type="button" aria-label={t('Удалить') + ' ' + preset.name} onClick={() => patch({ presets: settings.presets.filter(item => item !== preset) })}>{t('Удалить')}</button>
      </div>)}
    </section>
  )
}
