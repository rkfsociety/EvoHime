// CI-only visual acceptance of the synthetic Hive and updater studios.
// No installed EvoHime, model request, project directory or live daemon is used.
import { app, BrowserWindow } from 'electron'
import { mkdir, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { createServer } from 'vite'

app.disableHardwareAcceleration()
app.on('window-all-closed', () => {})
const output = resolve(process.env.DESKTOP_STUDIO_ARTIFACT_DIR ?? 'desktop-studio-artifacts')
let server
let window
const timeout = setTimeout(() => {
  console.error('Hive Studio visual capture timed out')
  app.exit(1)
}, 90_000)

async function waitFor(contents, expression, description) {
  const end = Date.now() + 15_000
  while (Date.now() < end) {
    if (await contents.executeJavaScript(expression)) return
    await new Promise(resolve => setTimeout(resolve, 100))
  }
  throw new Error('Hive Studio did not render: ' + description)
}

async function changeScenario(contents, scenario, expectedAgents) {
  await contents.executeJavaScript(`document.querySelector('[aria-label="Открыть пульт"]').click()`)
  await waitFor(contents, `Boolean(document.querySelector('.hive-studio__panel select'))`, 'scenario controls')
  await contents.executeJavaScript(`(() => {
    const select = document.querySelector('.hive-studio__panel select')
    select.value = ${JSON.stringify(scenario)}
    select.dispatchEvent(new Event('change', { bubbles: true }))
  })()`)
  await waitFor(contents, `document.querySelector('[data-testid="studio-agent-summary"]')?.textContent?.includes(${JSON.stringify('агентов: ' + expectedAgents + ' ·')}) === true`, 'scenario agent count')
  await contents.executeJavaScript(`document.querySelector('[aria-label="Скрыть пульт"]').click()`)
  await waitFor(contents, `!document.querySelector('.hive-studio__panel')`, 'closed simulation controls')
}
async function capture(contents, name, width, height) {
  await waitFor(contents, `Math.abs(window.innerWidth - ${width}) <= 2 && Math.abs(window.innerHeight - ${height}) <= 2`, 'requested content size')
  await waitFor(contents, `(() => {
    const canvas = document.querySelector('[data-testid="hive-city-canvas"]')
    return Boolean(canvas && canvas.width > 100 && canvas.height > 100)
  })()`, 'active canvas')
  // Let the real frame loop run after a resize or scenario change. A
  // non-uniform canvas proves that the scene itself painted, not just chrome.
  await contents.executeJavaScript('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))')
  await new Promise(resolve => setTimeout(resolve, 1000))
  await waitFor(contents, `(() => {
    const canvas = document.querySelector('[data-testid="hive-city-canvas"]')
    const context = canvas?.getContext('2d')
    if (!context) return false
    const { width, height } = canvas
    const data = context.getImageData(0, 0, width, height).data
    const colors = new Set()
    for (let y = 0; y < height; y += Math.max(1, Math.floor(height / 32))) {
      for (let x = 0; x < width; x += Math.max(1, Math.floor(width / 32))) {
        const i = (y * width + x) * 4
        colors.add(data[i] + ',' + data[i+1] + ',' + data[i+2] + ',' + data[i+3])
        if (colors.size > 4) return true
      }
    }
    return false
  })()`, 'painted canvas')
  await snapshot(contents, name, width, height)
}

async function snapshot(contents, name, width, height) {
  const image = await contents.capturePage(undefined, { stayHidden: true, stayAwake: true })
  const size = image.getSize()
  if (image.isEmpty() || size.width < width || size.height < height) {
    throw new Error(`Invalid capture ${name}: ${size.width}x${size.height}`)
  }
  const bytes = image.toPNG()
  if (bytes.length < 20_000) throw new Error('Unexpectedly small capture: ' + name)
  await writeFile(resolve(output, name + '.png'), bytes)
  console.info(`Desktop Studio captured: ${name}, ${size.width}x${size.height}, ${bytes.length} bytes`)
}

try {
  await app.whenReady()
  await mkdir(output, { recursive: true })
  server = await createServer({
    configFile: resolve('vite.studio.config.ts'),
    server: { host: '127.0.0.1', port: 0, strictPort: true, hmr: false },
    logLevel: 'warn'
  })
  await server.listen()
  const address = server.httpServer?.address()
  if (!address || typeof address === 'string') throw new Error('Studio HTTP server has no local port')
  const origin = `http://127.0.0.1:${address.port}`
  window = new BrowserWindow({
    width: 1440, height: 900, useContentSize: true, show: false,
    webPreferences: {
      contextIsolation: true, nodeIntegration: false, sandbox: true,
      offscreen: true, backgroundThrottling: false, partition: 'hive-studio-ci'
    }
  })
  const contents = window.webContents
  // Only serve the CI fixture from this process' local Vite origin.
  contents.session.webRequest.onBeforeRequest((details, callback) => {
    const url = new URL(details.url)
    callback({ cancel: url.pathname.startsWith('/hive-studio-api/') || (url.origin !== origin && !['data:', 'blob:'].includes(url.protocol)) })
  })
  contents.setWindowOpenHandler(() => ({ action: 'deny' }))
  contents.on('will-navigate', (event, url) => { if (new URL(url).origin !== origin) event.preventDefault() })
  const errors = []
  contents.on('preload-error', (_event, _path, error) => errors.push(String(error)))
  contents.on('render-process-gone', (_event, details) => errors.push(details.reason))
  await contents.loadURL(origin + '/hive-studio.html')
  await waitFor(contents, `Boolean(document.querySelector('[aria-label="Открыть пульт"]'))`, 'stand ready')
  await changeScenario(contents, 'files', 16)
  await capture(contents, 'hive-16-agents-wide', 1440, 900)
  window.setContentSize(900, 720)
  await capture(contents, 'hive-16-agents-compact', 900, 720)
  window.setContentSize(1440, 900)
  await changeScenario(contents, 'large', 5)
  await capture(contents, 'hive-240-modules-wide', 1440, 900)
  window.setContentSize(1240, 540)
  for (const theme of ['dark', 'light']) {
    await contents.loadURL(origin + '/updater-studio.html?theme=' + theme)
    await waitFor(contents, `Math.abs(window.innerWidth - 1240) <= 2 && Math.abs(window.innerHeight - 540) <= 2`, 'updater content size')
    await waitFor(contents, `Boolean(document.querySelector('[data-step-id="download"][data-step-state="active"]'))`, 'synthetic updater status')
    await waitFor(contents, `(() => {
      const group = getComputedStyle(document.querySelector('.updater-steps'))
      const card = getComputedStyle(document.querySelector('.updater-step'))
      return group.backgroundImage === 'none' && group.backgroundColor === 'rgba(0, 0, 0, 0)'
        && card.backgroundColor !== 'rgba(0, 0, 0, 0)'
    })()`, 'transparent stage group and visible stage cards')
    await contents.executeJavaScript('new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))')
    await snapshot(contents, 'updater-six-modules-' + theme, 1240, 540)
  }
  if (errors.length) throw new Error('Renderer error: ' + errors.join('; '))
  window.destroy()
  await server.close()
  clearTimeout(timeout)
  app.exit(0)
} catch (error) {
  console.error(error)
  if (window && !window.isDestroyed()) window.destroy()
  if (server) await server.close()
  clearTimeout(timeout)
  app.exit(1)
}
