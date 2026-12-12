import { release } from 'node:os'
import { join } from 'node:path'

import { app, BrowserWindow, dialog, nativeTheme, screen, type TitleBarOverlay } from 'electron'

import type { AppLocale, AppTheme } from '../shared/api'
import { attachContextMenu } from './context-menu'
import { hardenWebContents, isProduction, type HardeningOptions } from './security'
import { dataDirectory, resourcePath } from './paths'
import { pruneOldUiBundles, resolveUiEntry } from './ui-bundle'
import type { WindowBounds, WindowState } from './window-state'

/**
 * The single application window. It never gets Node integration, always runs a
 * sandboxed renderer, and only loads the packaged renderer entry point. The
 * renderer is a separate build output so release tooling can version and
 * replace it without rebuilding native code.
 */

export interface WindowOptions extends HardeningOptions {
  readonly onRendererFailure: (reason: string) => void
  readonly getLocale?: () => AppLocale
  readonly shouldShowOnReady?: () => boolean
  readonly restoreState?: WindowState | null
  readonly onWindowStateChanged?: (state: WindowState) => void
}

const TITLEBAR_HEIGHT = 48
const DARK_BACKGROUND = '#0c1017'
const LIGHT_BACKGROUND = '#f3f5f9'

function windowBackgroundColor(dark: boolean): string {
  return dark ? DARK_BACKGROUND : LIGHT_BACKGROUND
}

/**
 * Windows 11 exposes the Acrylic backdrop material (build 22000+), which blurs
 * and tints content behind the window. On older systems the window keeps its
 * solid background color as a graceful fallback.
 */
function supportsAcrylic(): boolean {
  if (process.platform !== 'win32') return false
  const [major = 0, , build = 0] = release().split('.').map((part) => Number(part))
  return major > 10 || (major === 10 && build >= 22000)
}

function titleBarOverlayOptions(dark: boolean): TitleBarOverlay {
  return {
    color: '#00000000',
    symbolColor: dark ? '#a6b1c2' : '#516075',
    height: TITLEBAR_HEIGHT
  }
}

/** Updates the native theme source so window chrome matches the renderer theme. */
export function applyWindowTheme(theme: AppTheme): void {
  nativeTheme.themeSource = theme
}

export function createMainWindow(options: WindowOptions): BrowserWindow {
  const dark = nativeTheme.shouldUseDarkColors
  const acrylic = supportsAcrylic()
  const savedState = options.restoreState ?? null
  const savedBounds = savedState && isWindowBoundsVisible(savedState.bounds)
    ? savedState.bounds
    : null
  const window = new BrowserWindow({
    width: savedBounds?.width ?? 1_360,
    height: savedBounds?.height ?? 860,
    minWidth: 1_280,
    minHeight: 800,
    useContentSize: true,
    ...(savedBounds ? { x: savedBounds.x, y: savedBounds.y } : { center: true }),
    show: false,
    titleBarStyle: 'hidden',
    titleBarOverlay: titleBarOverlayOptions(dark),
    backgroundColor: acrylic ? '#00000000' : windowBackgroundColor(dark),
    ...(acrylic ? { backgroundMaterial: 'acrylic' as const } : {}),
    icon: resourcePath('evohime-agent.ico'),
    autoHideMenuBar: true,
    webPreferences: {
      preload: join(__dirname, '../preload/index.js'),
      sandbox: true,
      contextIsolation: true,
      nodeIntegration: false,
      nodeIntegrationInWorker: false,
      nodeIntegrationInSubFrames: false,
      webviewTag: false,
      webSecurity: true,
      allowRunningInsecureContent: false,
      spellcheck: false,
      devTools: !isProduction()
    }
  })

  hardenWebContents(window.webContents, options)
  attachContextMenu(window, options.getLocale ? { getLocale: options.getLocale } : {})

  const syncTheme = (): void => {
    if (window.isDestroyed()) return
    const isDark = nativeTheme.shouldUseDarkColors
    // With Acrylic the system material draws the backdrop; repainting it would
    // cover the material, so only the fallback path recolors the window.
    if (!acrylic) window.setBackgroundColor?.(windowBackgroundColor(isDark))
    window.setTitleBarOverlay?.(titleBarOverlayOptions(isDark))
  }
  nativeTheme.on('updated', syncTheme)
  window.once('closed', () => {
    nativeTheme.off('updated', syncTheme)
  })

  if (options.onWindowStateChanged) {
    let persistTimer: ReturnType<typeof setTimeout> | null = null
    const initialContentBounds = window.getContentBounds()
    let lastNormalContentSize = {
      width: initialContentBounds.width,
      height: initialContentBounds.height
    }
    const rememberNormalContentSize = (): void => {
      if (window.isMaximized() || window.isMinimized()) return
      const { width, height } = window.getContentBounds()
      lastNormalContentSize = { width, height }
    }
    const persistWindowState = (): void => {
      persistTimer = null
      if (window.isDestroyed()) return
      rememberNormalContentSize()
      const normalBounds = window.getNormalBounds()
      options.onWindowStateChanged?.({
        bounds: {
          x: normalBounds.x,
          y: normalBounds.y,
          ...lastNormalContentSize
        },
        maximized: window.isMaximized()
      })
    }
    const scheduleWindowStatePersistence = (): void => {
      rememberNormalContentSize()
      if (persistTimer !== null) clearTimeout(persistTimer)
      persistTimer = setTimeout(persistWindowState, 250)
    }
    const flushWindowState = (): void => {
      if (persistTimer !== null) {
        clearTimeout(persistTimer)
        persistTimer = null
      }
      persistWindowState()
    }

    window.on('move', scheduleWindowStatePersistence)
    window.on('resize', scheduleWindowStatePersistence)
    window.on('maximize', scheduleWindowStatePersistence)
    window.on('unmaximize', scheduleWindowStatePersistence)
    window.on('close', flushWindowState)
    window.once('closed', () => {
      if (persistTimer !== null) clearTimeout(persistTimer)
    })
  }

  window.once('ready-to-show', () => {
    if (savedState?.maximized) window.maximize()
    if (options.shouldShowOnReady === undefined || options.shouldShowOnReady()) {
      focusWindow(window)
    }
  })

  window.webContents.on('render-process-gone', (_event, details) => {
    options.onRendererFailure(details.reason)
  })
  window.webContents.on('preload-error', (_event, _preloadPath, error) => {
    options.log('error', 'shell.preload_error', { error })
    options.onRendererFailure('preload-error')
  })
  window.webContents.on('unresponsive', () => {
    options.log('warn', 'shell.renderer_unresponsive', {})
  })

  void loadRenderer(window, options.log)
  return window
}

function isWindowBoundsVisible(bounds: WindowBounds): boolean {
  return screen.getAllDisplays().some(({ workArea }) => {
    const intersectionWidth = Math.min(bounds.x + bounds.width, workArea.x + workArea.width) -
      Math.max(bounds.x, workArea.x)
    const intersectionHeight = Math.min(bounds.y + bounds.height, workArea.y + workArea.height) -
      Math.max(bounds.y, workArea.y)
    // Keep enough of the title bar reachable so an unplugged monitor cannot
    // leave the restored window stranded outside the current desktop.
    return intersectionWidth >= 80 && intersectionHeight >= TITLEBAR_HEIGHT
  })
}

export async function loadRenderer(window: BrowserWindow, log?: WindowOptions['log']): Promise<void> {
  const devServerUrl = process.env['ELECTRON_RENDERER_URL']
  if (!isProduction() && devServerUrl) {
    return window.loadURL(devServerUrl)
  }
  if (!isProduction()) return window.loadFile(join(__dirname, '../ui-bundle/index.html'))
  const root = join(process.resourcesPath, '..')
  let entry: string
  try {
    const resolved = resolveUiEntry(root)
    if (!resolved) throw new Error('Missing installed UI bundle')
    entry = resolved
    await window.loadFile(entry)
  } catch (error) {
    if (window.isDestroyed()) return
    log?.('error', 'shell.ui_load_failed', { error })
    dialog.showErrorBox('EvoHime', 'Не удалось открыть интерфейс. Запустите установщик Евы для восстановления.')
    app.exit(1)
    return
  }
  void pruneOldUiBundles(root, dataDirectory(), entry).catch((error: unknown) => {
    log?.('warn', 'shell.ui_cleanup_failed', { error })
  })
}

/** Focuses the existing window for the single-instance handoff. */
export function focusWindow(window: BrowserWindow): void {
  if (window.isMinimized()) {
    window.restore()
  }
  if (!window.isVisible()) {
    window.show()
  }
  window.focus()
}
