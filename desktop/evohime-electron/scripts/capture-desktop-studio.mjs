// CI-only visual acceptance of the synthetic Hive and updater studios.
// Uses the same supported headless Chromium as GitHub Pages checks. No
// installed EvoHime, model request, project directory or live daemon is used.
import { mkdir, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { createRequire } from 'node:module'
import { createServer } from 'vite'

const output = resolve(process.env.DESKTOP_STUDIO_ARTIFACT_DIR ?? 'desktop-studio-artifacts')
const playwrightPath = process.env.DESKTOP_STUDIO_PLAYWRIGHT_PATH
if (!playwrightPath) throw new Error('Provide the CI-installed Playwright package path')
const { chromium } = createRequire(import.meta.url)(resolve(playwrightPath))
let server
let browser
let stage = 'starting'
const timeout = setTimeout(() => {
  console.error('Desktop Studio visual capture timed out at ' + stage)
  process.exit(1)
}, 120_000)

async function changeScenario(page, scenario, expectedAgents) {
  stage = 'scenario ' + scenario
  await page.getByRole('button', { name: 'Открыть пульт' }).click()
  await page.locator('.hive-studio__panel select').first().selectOption(scenario)
  await page.waitForFunction(expected =>
    document.querySelector('[data-testid="studio-agent-summary"]')?.textContent?.includes('агентов: ' + expected + ' ·'),
  expectedAgents)
  await page.getByRole('button', { name: 'Скрыть пульт' }).click()
  await page.locator('.hive-studio__panel').waitFor({ state: 'hidden' })
}

async function snapshot(page, name, width, height) {
  stage = 'capture ' + name
  const bytes = await page.screenshot({ scale: 'css' })
  // PNG IHDR contains the actual captured dimensions, not a platform window size.
  const actualWidth = bytes.readUInt32BE(16), actualHeight = bytes.readUInt32BE(20)
  if (actualWidth !== width || actualHeight !== height || bytes.length < 20_000) {
    throw new Error(`Invalid capture ${name}: ${actualWidth}x${actualHeight}, ${bytes.length} bytes`)
  }
  await writeFile(resolve(output, name + '.png'), bytes)
  console.info(`Desktop Studio captured: ${name}, ${actualWidth}x${actualHeight}, ${bytes.length} bytes`)
}

async function captureHive(page, name, width, height) {
  stage = 'paint ' + name
  await page.setViewportSize({ width, height })
  await page.getByTestId('hive-city-canvas').waitFor({ state: 'visible' })
  // Allow the real frame loop to paint the new topology/viewport. Reject a
  // blank canvas even if the surrounding UI is visible.
  await page.waitForFunction(() => {
    const canvas = document.querySelector('[data-testid="hive-city-canvas"]')
    const context = canvas?.getContext('2d')
    if (!context || canvas.width < 100 || canvas.height < 100) return false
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
  })
  await page.waitForTimeout(850)
  await snapshot(page, name, width, height)
}

try {
  stage = 'Vite server'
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
  console.info('Synthetic studio server ready')
  stage = 'Chromium'
  browser = await chromium.launch({ headless: true })
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: 1 })
  await context.route('**/*', route => {
    const url = new URL(route.request().url())
    return url.pathname.startsWith('/hive-studio-api/') || (url.origin !== origin && !['data:', 'blob:'].includes(url.protocol))
      ? route.abort() : route.continue()
  })
  const page = await context.newPage()
  page.setDefaultTimeout(20_000)
  const errors = []
  page.on('pageerror', error => errors.push(error.message))
  stage = 'load Hive Studio'
  await page.goto(origin + '/hive-studio.html', { waitUntil: 'domcontentloaded' })
  await changeScenario(page, 'files', 16)
  await captureHive(page, 'hive-16-agents-wide', 1440, 900)
  await captureHive(page, 'hive-16-agents-compact', 900, 720)
  await page.setViewportSize({ width: 1440, height: 900 })
  await changeScenario(page, 'large', 5)
  await captureHive(page, 'hive-240-modules-wide', 1440, 900)

  await page.setViewportSize({ width: 1240, height: 540 })
  for (const theme of ['dark', 'light']) {
    stage = 'updater ' + theme
    await page.goto(origin + '/updater-studio.html?theme=' + theme, { waitUntil: 'domcontentloaded' })
    await page.locator('[data-step-id="download"][data-step-state="active"]').waitFor({ state: 'visible' })
    await page.waitForFunction(() => {
      const group = getComputedStyle(document.querySelector('.updater-steps'))
      const card = getComputedStyle(document.querySelector('.updater-step'))
      return group.backgroundImage === 'none' && group.backgroundColor === 'rgba(0, 0, 0, 0)'
        && card.backgroundColor !== 'rgba(0, 0, 0, 0)'
    })
    await page.waitForTimeout(300)
    await snapshot(page, 'updater-six-modules-' + theme, 1240, 540)
  }
  if (errors.length) throw new Error('Renderer error: ' + errors.join('; '))
} catch (error) {
  console.error('Desktop Studio failed at ' + stage, error)
  process.exitCode = 1
} finally {
  if (browser) await browser.close()
  if (server) await server.close()
  clearTimeout(timeout)
}
