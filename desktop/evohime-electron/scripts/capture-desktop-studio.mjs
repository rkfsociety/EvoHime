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

// Settings are evaluated as an actual layout, not merely a React snapshot:
// changing tabs must never move the dialog or the navigation on screen.
async function captureHiveSettings(page, width, height) {
  stage = `Hive settings ${width}x${height}`
  await page.setViewportSize({ width, height })
  await page.getByRole('button', { name: 'Настройки улья', exact: true }).click()
  const dialog = page.locator('.hive-settings-redesign')
  await dialog.waitFor({ state: 'visible' })
  let baseline
  for (const tab of ['projects', 'providers', 'limits']) {
    stage = `Hive settings ${tab} ${width}x${height}`
    await page.locator(`button[data-hive-settings-tab="${tab}"]`).click()
    await page.locator(`button[data-hive-settings-tab="${tab}"][aria-selected="true"]`).waitFor()
    const layout = await dialog.evaluate(element => {
      const body = element.querySelector('.hive-settings-modal__body')
      const tabs = element.querySelector('.hive-settings-tabs')
      const { x, y, width, height } = element.getBoundingClientRect()
      return {
        x, y, width, height,
        tabsY: tabs.getBoundingClientRect().y,
        bodyWidth: body.clientWidth,
        bodyScrollWidth: body.scrollWidth,
        bodyHeight: body.clientHeight,
        bodyScrollHeight: body.scrollHeight,
        bodyOverflowY: getComputedStyle(body).overflowY
      }
    })
    if (layout.x < -1 || layout.y < -1 || layout.x + layout.width > width + 1 || layout.y + layout.height > height + 1) {
      throw new Error(`Hive settings dialog is outside the viewport: ${JSON.stringify(layout)}`)
    }
    if (layout.bodyScrollWidth > layout.bodyWidth + 2) {
      throw new Error(`Hive settings ${tab} overflows horizontally: ${JSON.stringify(layout)}`)
    }
    if (layout.bodyScrollHeight > layout.bodyHeight + 2 && !['auto', 'scroll'].includes(layout.bodyOverflowY)) {
      throw new Error(`Hive settings ${tab} clips its content: ${JSON.stringify(layout)}`)
    }
    if (!baseline) baseline = layout
    else for (const key of ['x', 'y', 'width', 'height', 'tabsY']) {
      if (Math.abs(layout[key] - baseline[key]) > 2) {
        throw new Error(`Hive settings ${tab} shifts ${key}: ${baseline[key]} -> ${layout[key]}`)
      }
    }
    await snapshot(page, `hive-settings-${tab}-${width}x${height}`, width, height)
  }
  await dialog.locator('.settings-modal__close').click()
  await dialog.waitFor({ state: 'hidden' })
}

async function captureGeneralSettings(page, origin, width, height) {
  stage = `general settings ${width}x${height}`
  await page.setViewportSize({ width, height })
  await page.goto(origin + '/settings-studio.html' + (width >= 1200 ? '?sidebar=expanded' : ''), { waitUntil: 'domcontentloaded' })
  await page.locator('.settings-page--appearance').waitFor({ state: 'visible' })
  await page.locator('.settings-modal__close').click()
  const gear = page.getByRole('button', { name: 'Настройки', exact: true })
  await gear.waitFor({ state: 'visible' })
  const bounds = await gear.boundingBox()
  if (await gear.count() !== 1 || !bounds || bounds.width < 40 || bounds.height < 40 || bounds.x < 0 || bounds.y < 0 || bounds.x + bounds.width > width || bounds.y + bounds.height > height || await gear.locator('svg').count() !== 1) {
    throw new Error('Sidebar settings gear must be visible and in bounds: ' + JSON.stringify(bounds))
  }
  await snapshot(page, `settings-entry-${width}x${height}`, width, height)
  await gear.click()
  const nav = page.locator('.settings-tabs')
  await page.locator('.settings-page--appearance').waitFor({ state: 'visible' })
  // Common settings are visible immediately; technical tabs remain discoverable.
  if (await nav.locator('[role="tab"]:visible').count() !== 6 || await page.locator('#settings-tab-diagnostics').isVisible()) {
    throw new Error('Advanced settings must be collapsed on first open')
  }
  const disclosure = page.locator('button[aria-controls="settings-advanced-tabs"]')
  await disclosure.click()
  if (await nav.locator('[role="tab"]:visible').count() !== 11 || !await page.locator('#settings-tab-diagnostics').isVisible()) {
    throw new Error('Advanced settings disclosure did not reveal every section')
  }
  await disclosure.click()
  const switchLayout = await page.locator('.settings-page--appearance .theme-switch__track').evaluateAll(tracks => tracks.map(track => {
    const r = track.getBoundingClientRect()
    const thumb = getComputedStyle(track, '::before')
    const transform = thumb.transform === 'none' ? 0 : new DOMMatrixReadOnly(thumb.transform).m41
    return { width: r.width, height: r.height, x: parseFloat(thumb.left) + transform, y: parseFloat(thumb.top), w: parseFloat(thumb.width), h: parseFloat(thumb.height) }
  }))
  if (switchLayout.length < 3 || switchLayout.some(s => !Number.isFinite(s.x) || !Number.isFinite(s.y) || s.x < 0 || s.y < 0 || s.x + s.w > s.width + 0.1 || s.y + s.h > s.height + 0.1)) {
    throw new Error(`Appearance switch thumb outside its track: ${JSON.stringify(switchLayout)}`)
  }
  await snapshot(page, `settings-appearance-${width}x${height}`, width, height)
  await page.locator('#settings-tab-provider').click()
  await page.locator('.provider-form__grid--credentials').waitFor({ state: 'visible' })
  await snapshot(page, `settings-provider-${width}x${height}`, width, height)

  // Search must expose a hidden advanced tab without requiring the group to be opened first.
  await page.locator('.settings-directory input[type="search"]').fill('Диагностика')
  await page.locator('#settings-tab-diagnostics').waitFor({ state: 'visible' })
  await page.locator('#settings-tab-diagnostics').click()
  // Technical export filters are intentionally collapsed by default.
  const diagnosticDisclosure = page.locator('.diagnostics-settings details').filter({ has: page.locator('.diagnostics-settings__filters') })
  await diagnosticDisclosure.locator('summary').waitFor({ state: 'visible' })
  if (await page.locator('.diagnostics-settings__filters').isVisible()) {
    throw new Error('Technical diagnostics filters must be collapsed on first open')
  }
  await diagnosticDisclosure.locator('summary').click()
  await page.locator('.diagnostics-settings__filters').waitFor({ state: 'visible' })
  const diagnosticLayout = await diagnosticDisclosure.evaluate(element => {
    const filters = element.querySelector('.diagnostics-settings__filters').getBoundingClientRect()
    // The primary local-report action is outside this disclosure. Compare
    // these filters only to their own export actions, not the top save button.
    const actions = element.querySelector('.diagnostics-settings__actions').getBoundingClientRect()
    const panel = element.closest('.diagnostics-settings')
    return { filterBottom: filters.bottom, actionsTop: actions.top, width: panel.clientWidth, scrollWidth: panel.scrollWidth }
  })
  if (diagnosticLayout.actionsTop < diagnosticLayout.filterBottom - 1 || diagnosticLayout.scrollWidth > diagnosticLayout.width + 2) {
    throw new Error(`Diagnostic filter/action layout overlaps: ${JSON.stringify(diagnosticLayout)}`)
  }
  await snapshot(page, `settings-diagnostics-${width}x${height}`, width, height)
  await page.goto(origin + '/settings-studio.html?tab=diagnostics', { waitUntil: 'domcontentloaded' })
  await page.locator('#settings-tab-diagnostics[aria-selected="true"]').waitFor({ state: 'visible' })
  await snapshot(page, `settings-advanced-${width}x${height}`, width, height)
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
  await captureHiveSettings(page, 1440, 900)
  await captureHiveSettings(page, 900, 720)
  await captureHiveSettings(page, 640, 720)
  await captureGeneralSettings(page, origin, 1440, 900)
  await captureGeneralSettings(page, origin, 900, 720)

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
