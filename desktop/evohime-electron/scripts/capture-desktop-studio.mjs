// CI-only visual acceptance of the synthetic Hive and updater studios.
// Uses the same supported headless Chromium as GitHub Pages checks. No
// installed EvoHime, model request, project directory or live daemon is used.
import { mkdir, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { createRequire } from 'node:module'
import { createHash } from 'node:crypto'
import { createServer } from 'vite'

const output = resolve(process.env.DESKTOP_STUDIO_ARTIFACT_DIR ?? 'desktop-studio-artifacts')
const playwrightPath = process.env.DESKTOP_STUDIO_PLAYWRIGHT_PATH
if (!playwrightPath) throw new Error('Provide the CI-installed Playwright package path')
const { chromium } = createRequire(import.meta.url)(resolve(playwrightPath))
let server
let browser
let stage = 'starting'
const captureStarted = performance.now()
const timeout = setTimeout(() => {
  console.error('Desktop Studio visual capture timed out at ' + stage)
  process.exit(1)
}, 300_000)

async function changeScenario(page, scenario, expectedAgents, expectedSectors = null, expectedProjectSectors = null) {
  stage = 'scenario ' + scenario
  await page.getByRole('button', { name: 'Открыть пульт' }).click()
  await page.locator('.hive-studio__panel select').first().selectOption(scenario)
  await page.waitForFunction(({ agents, sectors }) => {
    const summary = document.querySelector('[data-testid="studio-agent-summary"]')?.textContent ?? ''
    return summary.includes('агентов: ' + agents + ' ·') &&
      (sectors === null || summary.trim().endsWith('секторов: ' + sectors))
  }, { agents: expectedAgents, sectors: expectedSectors })
  if (expectedProjectSectors !== null) {
    await page.waitForFunction(expected =>
      document.querySelector('[data-testid="studio-project-sector-count"]')?.textContent?.trim() === 'Секторов проекта: ' + expected,
    expectedProjectSectors)
  }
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

// Real responsive geometry from the synthetic browser fixture.
async function verifyHiveOverviewLayout(page, width, height, expectedAgents = 16) {
  stage = 'Hive overview layout ' + width + 'x' + height
  const layout = await page.locator('.hive-stage--dashboard').evaluate(element => {
    const bounds = selector => {
      const r = element.querySelector(selector).getBoundingClientRect()
      return { x: r.x, y: r.y, width: r.width, height: r.height, bottom: r.bottom }
    }
    const list = element.querySelector('.hive-agent-list')
    const buttons = Array.from(list.querySelectorAll('.hive-agent-button'))
    const toolbar = element.querySelector('.hive-toolbar')
    const toolbarStatus = element.querySelector('.hive-toolbar__status')
    const toolbarControls = toolbar.querySelector('.hive-console__controls')
    const footer = element.querySelector('.hive-city-scene__footer')
    const mapStatus = element.querySelector('.hive-city-scene__status-badges')
    const withinAndSeparate = (parent, children) => {
      const outer = parent.getBoundingClientRect()
      const items = Array.from(children).map(child => child.getBoundingClientRect())
      return items.every((rect, index) => rect.left >= outer.left - 1 && rect.right <= outer.right + 1 &&
        rect.top >= outer.top - 1 && rect.bottom <= outer.bottom + 1 && items.slice(index + 1).every(other =>
          rect.right <= other.left + 1 || other.right <= rect.left + 1 || rect.bottom <= other.top + 1 || other.bottom <= rect.top + 1))
    }
    const cameraControls = element.querySelector('.hive-city-scene__camera-hud')
    const labelFits = buttons.every(button => {
      const card = button.getBoundingClientRect()
      const label = button.querySelector('.hive-agent-button__label').getBoundingClientRect()
      return label.top >= card.top - 1 && label.bottom <= card.bottom + 1
    })
    return {
      strip: bounds('.hive-hud-agents'), canvas: bounds('[data-testid="hive-city-canvas"]'),
      tabs: bounds('.hive-work-panel__tabs'), work: bounds('.hive-work-panel'),
      buttonCount: buttons.length, labelFits, listWidth: list.clientWidth, listScrollWidth: list.scrollWidth,
      documentWidth: document.documentElement.scrollWidth, viewportWidth: document.documentElement.clientWidth,
      stageWidth: element.clientWidth, stageScrollWidth: element.scrollWidth,
      stageHeight: element.clientHeight, stageScrollHeight: element.scrollHeight,
      toolbarWidth: toolbar.clientWidth, toolbarScrollWidth: toolbar.scrollWidth,
      toolbarHeight: toolbar.getBoundingClientRect().height,
      toolbarCompactRow: getComputedStyle(toolbar).flexWrap === 'nowrap' &&
        getComputedStyle(toolbarStatus).order === '0',
      toolbarControlsWidth: toolbarControls.clientWidth, toolbarControlsScrollWidth: toolbarControls.scrollWidth,
      toolbarTextWidth: toolbarStatus.clientWidth, toolbarTextScrollWidth: toolbarStatus.scrollWidth,
      toolbarTextHeight: toolbarStatus.getBoundingClientRect().height,
      statusNoOverlap: withinAndSeparate(toolbarStatus, toolbarStatus.children),
      footerNoOverlap: withinAndSeparate(footer, footer.children) && (!mapStatus || withinAndSeparate(mapStatus, mapStatus.children)),
      toolbarNoOverlap: withinAndSeparate(toolbar, toolbar.children),
      footerWidth: footer.clientWidth, footerScrollWidth: footer.scrollWidth,
      footerHeight: footer.getBoundingClientRect().height,
      projectWidth: element.querySelector('.hive-toolbar__project')?.getBoundingClientRect().width ?? 0,
      mapStatusWidth: mapStatus?.clientWidth ?? 0, mapStatusScrollWidth: mapStatus?.scrollWidth ?? 0,
      cameraControlsVisible: !!cameraControls && cameraControls.getBoundingClientRect().width > 0 &&
        Array.from(cameraControls.querySelectorAll('button, [data-testid="hive-camera-zoom"]')).every(item => {
          const r = item.getBoundingClientRect()
          return r.width > 0 && r.left >= 0 && r.right <= document.documentElement.clientWidth + 1
        }),
      fitLabel: cameraControls?.querySelector('.hive-city-scene__fit-btn')?.textContent?.trim()
    }
  })
  if (layout.buttonCount !== expectedAgents || !layout.labelFits || layout.listScrollWidth <= layout.listWidth ||
      layout.strip.height > 108 || (width > 760 && layout.tabs.bottom > height + 1) ||
      (width > 760 ? layout.work.x <= layout.canvas.x : layout.work.y <= layout.canvas.y) ||
      layout.documentWidth > width + 1 || layout.stageScrollWidth > layout.stageWidth + 1 ||
      layout.toolbarScrollWidth > layout.toolbarWidth + 1 || layout.toolbarTextScrollWidth > layout.toolbarTextWidth + 1 ||
      layout.toolbarControlsScrollWidth > layout.toolbarControlsWidth + 1 ||
      (layout.stageWidth >= 1260 && !layout.toolbarCompactRow) ||
      layout.footerScrollWidth > layout.footerWidth + 1 || layout.mapStatusScrollWidth > layout.mapStatusWidth + 1 ||
      !layout.statusNoOverlap || !layout.footerNoOverlap || !layout.toolbarNoOverlap ||
      layout.projectWidth > 200 + 1 ||
      !layout.cameraControlsVisible || !layout.fitLabel ||
      layout.canvas.height < (width >= 1200 ? 410 : 220)) {
    throw new Error('Hive overview should avoid horizontal text overflow and keep map controls visible: ' + JSON.stringify(layout))
  }
  // At short/narrow sizes a vertical workspace scroll is preferable to a
  // clipped canvas or text. Prove the existing Fit control is reachable,
  // and restore the original scroll without changing the map selection.
  if (width <= 980 || layout.stageScrollHeight > layout.stageHeight + 1) {
    const workspace = page.locator('.hive-stage--dashboard')
    const originalScroll = await workspace.evaluate(element => element.scrollTop)
    const fit = page.getByRole('button', { name: 'Вписать карту' })
    try {
      await fit.scrollIntoViewIfNeeded()
      const reached = await fit.evaluate(button => {
        const stage = button.closest('.hive-stage--dashboard')
        const outer = stage?.getBoundingClientRect()
        const bounds = button.getBoundingClientRect()
        return !!outer && bounds.top >= Math.max(0, outer.top) - 1 &&
          bounds.bottom <= Math.min(innerHeight, outer.bottom) + 1
      })
      if (!reached) throw new Error('Hive Fit control cannot be reached by vertical workspace scroll')
    } finally {
      await workspace.evaluate((element, top) => { element.scrollTop = top }, originalScroll)
    }
  }
  console.info('Hive overview layout: ' + JSON.stringify(layout))
}

async function verifyLocalAssistantConsentLayout(page, origin, width, height, language) {
  stage = `Local assistant consent layout ${language} ${width}x${height}`
  await page.setViewportSize({ width, height })
  await page.goto(`${origin}/consent-layout-studio.html?lang=${language}`, { waitUntil: 'domcontentloaded' })
  const dialog = page.getByRole('dialog', { name: language === 'en' ? 'Connect a local assistant?' : 'Подключить локального ассистента?' })
  await dialog.waitFor({ state: 'visible' })
  const fullAccess = dialog.getByRole('radio', { name: language === 'en' ? 'Full access' : 'Полный доступ', exact: true })
  await fullAccess.click()
  const sticky = dialog.getByTestId('local-assistant-pairing-sticky')
  const fingerprint = sticky.locator('.local-assistant-fingerprint')
  const verify = sticky.getByRole('checkbox', { name: language === 'en' ? 'I verified the fingerprint of my local adapter.' : 'Я сравнил отпечаток моего локального адаптера.' })
  const approve = sticky.getByRole('button', { name: language === 'en' ? 'Allow full access' : 'Разрешить полный доступ' })
  const decline = sticky.getByRole('button', { name: language === 'en' ? 'Decline' : 'Отклонить' })
  if (await verify.isChecked() || !(await approve.isDisabled())) {
    throw new Error(`Consent was pre-verified or enabled before fingerprint review at ${width}x${height}`)
  }
  const summary = dialog.getByText(language === 'en' ? 'All permissions and limits' : 'Все разрешения и ограничения')
  if (await summary.locator('..').evaluate(element => element.tagName !== 'DETAILS' || element.open)) {
    throw new Error('Technical consent details must start collapsed')
  }
  const before = await dialog.evaluate(element => {
    const rect = selector => {
      const item = element.querySelector(selector)
      if (!item) throw new Error(`Missing consent layout element ${selector}`)
      const box = item.getBoundingClientRect()
      return { top: box.top, right: box.right, bottom: box.bottom, left: box.left, width: box.width, height: box.height }
    }
    const stickyRect = rect('[data-testid="local-assistant-pairing-sticky"]')
    const fingerprintRect = rect('.local-assistant-fingerprint')
    const checkRect = rect('.local-assistant-pairing-identity input[type="checkbox"]')
    const footerRect = rect('.local-assistant-pairing-footer')
    const contentRect = rect('.local-assistant-pairing-content')
    const dialogRect = element.getBoundingClientRect()
    return {
      dialog: { top: dialogRect.top, bottom: dialogRect.bottom, right: dialogRect.right, left: dialogRect.left },
      sticky: stickyRect, fingerprint: fingerprintRect, check: checkRect, footer: footerRect, content: contentRect,
      viewportHeight: window.innerHeight, viewportWidth: document.documentElement.clientWidth,
      documentWidth: document.documentElement.scrollWidth,
      contentOverflow: getComputedStyle(element.querySelector('.local-assistant-pairing-content')).overflowY
    }
  })
  if (before.sticky.bottom > before.viewportHeight + 1 || before.sticky.bottom > before.dialog.bottom + 1 ||
      before.sticky.top < before.dialog.top - 1 || before.fingerprint.bottom > before.check.top + 1 ||
      before.check.bottom > before.footer.top + 1 || before.content.bottom > before.sticky.top + 1 ||
      before.sticky.left < before.dialog.left - 1 || before.sticky.right > before.dialog.right + 1 ||
      before.documentWidth > before.viewportWidth + 1 || before.contentOverflow !== 'auto') {
    throw new Error(`Consent footer is clipped, overlapping or outside its viewport: ${JSON.stringify(before)}`)
  }
  const screenshot = await page.screenshot({ scale: 'css' })
  if (screenshot.readUInt32BE(16) !== width || screenshot.readUInt32BE(20) !== height) {
    throw new Error(`Consent fixture captured the wrong viewport at ${width}x${height}`)
  }
  await writeFile(resolve(output, `local-assistant-consent-${language}-${width}x${height}.png`), screenshot)
  await verify.focus()
  await page.keyboard.press('Space')
  if (!(await verify.isChecked()) || (await approve.isDisabled()) || !(await decline.isVisible()) || !(await fingerprint.isVisible())) {
    throw new Error(`Consent controls are not keyboard operable and visible at ${width}x${height}`)
  }
  await summary.click()
  if (!(await summary.locator('..').evaluate(element => element.open))) {
    throw new Error('Technical consent details did not open')
  }
  const after = await dialog.evaluate(element => {
    const rect = selector => {
      const item = element.querySelector(selector)
      if (!item) throw new Error(`Missing consent layout element ${selector}`)
      const box = item.getBoundingClientRect()
      return { top: box.top, bottom: box.bottom }
    }
    return {
      sticky: rect('[data-testid="local-assistant-pairing-sticky"]'),
      fingerprint: rect('.local-assistant-fingerprint'),
      check: rect('.local-assistant-pairing-identity input[type="checkbox"]'),
      footer: rect('.local-assistant-pairing-footer'),
      viewportHeight: window.innerHeight
    }
  })
  if (Math.abs(after.sticky.top - before.sticky.top) > 1 ||
      Math.abs(after.fingerprint.top - before.fingerprint.top) > 1 ||
      Math.abs(after.check.top - before.check.top) > 1 ||
      Math.abs(after.footer.top - before.footer.top) > 1 ||
      after.sticky.bottom > after.viewportHeight + 1) {
    throw new Error(`Opening technical details moved the fixed consent controls at ${width}x${height}`)
  }
  console.info(`Local assistant consent layout verified: ${language} ${width}x${height}`)
}

// Assert real geometry (not jsdom): every tab and a synthetic RPM cooldown
// must preserve the canvas's size, origin and current fit/zoom.
async function verifyStableHiveLayout(page, width, height, exerciseRateLimit = false) {
  stage = 'stable Hive work pane ' + width + 'x' + height
  await page.setViewportSize({ width, height })
  const tabs = page.locator('.hive-work-panel__tabs')
  await tabs.locator('[data-hive-panel-tab="activity"]').click()
  await page.getByRole('button', { name: 'Вписать карту' }).click()
  await page.waitForTimeout(180)

  const read = () => page.locator('.hive-stage--dashboard').evaluate(element => {
    const rect = selector => {
      const r = element.querySelector(selector).getBoundingClientRect()
      return [r.x, r.y, r.width, r.height]
    }
    const rects = selector => Array.from(element.querySelectorAll(selector), node => {
      const r = node.getBoundingClientRect()
      return [r.x, r.y, r.width, r.height]
    }).flat()
    const buttons = Array.from(element.querySelectorAll('.hive-work-panel__tabs button'))
    const settings = element.querySelector('.hive-work-panel__body--settings')
    const firstSetting = settings?.firstElementChild
    return {
      canvas: rect('[data-testid="hive-city-canvas"]'),
      goal: rect('.hive-current-goal'),
      agents: rect('.hive-hud-agents'),
      notices: rect('.hive-work-notices'),
      toolbarStatus: rect('.hive-toolbar__status'),
      workers: rects('.hive-toolbar__status > .hive-toolbar__workers'),
      overview: rect('.hive-toolbar__status > .hive-toolbar__overview'),
      footer: rect('.hive-city-scene__footer'),
      work: rect('.hive-work-panel'),
      tabs: rect('.hive-work-panel__tabs'),
      zoom: element.querySelector('[data-testid="hive-camera-zoom"]')?.textContent,
      heights: buttons.map(button => button.getBoundingClientRect().height),
      nowrap: buttons.every(button => getComputedStyle(button).whiteSpace === 'nowrap'),
      settingsAtTop: settings?.hidden || !firstSetting ||
        firstSetting.getBoundingClientRect().top <= settings.getBoundingClientRect().top + 9
    }
  })
  const baseline = await read()
  const check = (current, label) => {
    const same = name => current[name].length === baseline[name].length &&
      current[name].every((value, i) => Math.abs(value - baseline[name][i]) <= 1)
    if (!['canvas', 'goal', 'agents', 'notices', 'toolbarStatus', 'workers', 'overview', 'footer', 'work', 'tabs'].every(same) ||
        current.zoom !== baseline.zoom || !current.nowrap || !current.settingsAtTop ||
        current.heights.length !== 4 || !current.heights.every(height => Math.abs(height - 32) <= 1) ||
        (width >= 1920 && (current.work[2] < 360 || current.work[2] > 380))) {
      throw new Error('Hive layout changed during ' + label + ': ' + JSON.stringify({ baseline, current }))
    }
  }
  check(baseline, 'baseline')
  for (const id of ['task', 'activity', 'summary', 'settings']) {
    await tabs.locator('[data-hive-panel-tab="' + id + '"]').click()
    await page.waitForTimeout(140)
    check(await read(), id)
  }

  if (exerciseRateLimit) {
    await page.getByRole('button', { name: 'Открыть пульт' }).click()
    await page.getByRole('checkbox', { name: 'Лимит RPM (симуляция)' }).check()
    await page.getByRole('button', { name: 'Скрыть пульт' }).click()
    await page.locator('.hive-work-notices').getByText(/лимит запросов за минуту достигнут/).waitFor({ state: 'visible' })
    await page.locator('[data-testid="hive-city-scene"][data-paused="true"]').waitFor({ state: 'visible' })
    if (await page.getByTestId('hive-pulse-paused').count()) throw new Error('Redundant lower pause badge is visible')
    await page.waitForTimeout(180)
    check(await read(), 'RPM cooldown')
    await snapshot(page, 'hive-stable-rpm-wide', width, height)
    await page.getByRole('button', { name: 'Открыть пульт' }).click()
    await page.getByRole('checkbox', { name: 'Лимит RPM (симуляция)' }).uncheck()
    await page.getByRole('button', { name: 'Скрыть пульт' }).click()
    await page.locator('.hive-work-notices p').waitFor({ state: 'hidden' })
    await page.waitForTimeout(180)
    check(await read(), 'RPM reset')
  }
  await tabs.locator('[data-hive-panel-tab="activity"]').click()
  console.info('Hive stable work pane: ' + JSON.stringify({ width, height, baseline, exerciseRateLimit }))
}

async function verifyNarrowHiveTaskAccess(page) {
  stage = 'narrow Hive task access'
  await page.setViewportSize({ width: 640, height: 720 })
  const openTask = page.getByRole('button', { name: 'Открыть задачу', exact: true })
  await openTask.waitFor({ state: 'visible' })
  await openTask.click()
  const selected = page.locator('[data-hive-panel-tab="task"][aria-pressed="true"]')
  await selected.waitFor({ state: 'visible' })
  await page.waitForFunction(() => {
    const tab = document.querySelector('[data-hive-panel-tab="task"]')
    const r = tab?.getBoundingClientRect()
    return document.activeElement === tab && r && r.top >= 0 && r.bottom <= innerHeight
  })
  await snapshot(page, 'hive-16-agents-narrow-task', 640, 720)
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.locator('.hive-stage--dashboard').evaluate(element => { element.scrollTop = 0 })
}

// Measure the visible synthetic renderer, independently of PNG encoding.
// rAF cadence is the browser's presentation opportunity, not GPU FPS or a
// direct measure of individual scene primitives. CDP metrics are page-level.
const sceneEvidence = { schema: 1, fixture: 'synthetic-hive-studio', browser: null, cases: [] }
async function captureSceneEvidence(page, name, recordFrames = false, appendCase = true) {
  stage = 'measure ' + name
  const canvas = page.getByTestId('hive-city-canvas')
  const bounds = await canvas.boundingBox()
  const zoom = await page.getByTestId('hive-camera-zoom').textContent()
  if (!bounds || !zoom) throw new Error('Hive scene or camera HUD is missing')
  let cdp
  const metrics = async () => {
    if (!cdp) return {}
    try {
      const result = await cdp.send('Performance.getMetrics')
      return Object.fromEntries(result.metrics.map(metric => [metric.name, metric.value]))
    } catch {
      return {}
    }
  }
  let before = {}, after = {}, timing
  try {
    cdp = await page.context().newCDPSession(page)
    await cdp.send('Performance.enable')
  } catch {
    // The visual acceptance is independent of optional Chromium counters.
    if (cdp) await cdp.detach().catch(() => {})
    cdp = undefined
  }
  try {
    before = await metrics()
    timing = await page.evaluate(() => new Promise(resolve => {
      const intervals = []
      let first, last, frame
      const finish = timedOut => {
        clearTimeout(timer)
        cancelAnimationFrame(frame)
        resolve({ elapsedMs: first === undefined ? null : last - first, intervals, timedOut })
      }
      const sample = now => {
        if (first === undefined) first = now
        if (last !== undefined) intervals.push(now - last)
        last = now
        if (now - first >= 2000) finish(false)
        else frame = requestAnimationFrame(sample)
      }
      const timer = setTimeout(() => finish(true), 4000)
      frame = requestAnimationFrame(sample)
    }))
    after = await metrics()
  } finally {
    if (cdp) await cdp.detach().catch(() => {})
  }
  const intervals = timing.intervals.slice().sort((a, b) => a - b)
  const quantile = q => intervals.length ? intervals[Math.floor((intervals.length - 1) * q)] : null
  const number = value => Number.isFinite(value) ? value : null
  const delta = name => Number.isFinite(before[name]) && Number.isFinite(after[name])
    ? Math.max(0, (after[name] - before[name]) * 1000) : null
  const evidence = {
    name, viewport: page.viewportSize(), canvasCssPx: { width: bounds.width, height: bounds.height }, zoom,
    elapsedMs: timing.elapsedMs, intervalCount: intervals.length, timedOut: timing.timedOut,
    rafIntervalMs: { median: quantile(.5), p95: quantile(.95), max: intervals.at(-1) ?? null },
    pageTaskMs: delta('TaskDuration'), pageScriptMs: delta('ScriptDuration'),
    jsHeapUsedBytesBefore: number(before.JSHeapUsedSize), jsHeapUsedBytesAfter: number(after.JSHeapUsedSize),
    frames: []
  }
  if (recordFrames) {
    stage = 'animation sequence ' + name
    // Preserve actual capture timing; encoding is deliberately outside the
    // performance sample. Full viewport PNGs keep UI and label context.
    const started = performance.now()
    for (let index = 0; index < 6; index += 1) {
      const wait = started + index * 300 - performance.now()
      if (wait > 0) await page.waitForTimeout(wait)
      const frameName = name + '-frame-' + String(index).padStart(2, '0') + '.png'
      const requestedAtMs = performance.now() - started
      const bytes = await page.screenshot({ scale: 'css' })
      const completedAtMs = performance.now() - started
      if (bytes.readUInt32BE(16) !== evidence.viewport.width || bytes.readUInt32BE(20) !== evidence.viewport.height || bytes.length < 20_000) {
        throw new Error('Invalid animation frame ' + frameName)
      }
      await writeFile(resolve(output, frameName), bytes)
      evidence.frames.push({
        file: frameName, requestedAtMs, completedAtMs, sha256: createHash('sha256').update(bytes).digest('hex')
      })
    }
  }
  if (appendCase) sceneEvidence.cases.push(evidence)
  console.info('Hive Studio evidence: ' + JSON.stringify(evidence))
  return evidence
}

async function zoomHive(page, name, width, height) {
  stage = 'zoom ' + name
  const canvas = page.getByTestId('hive-city-canvas')
  const zoomHud = page.getByTestId('hive-camera-zoom')
  const zoomBefore = parseInt(await zoomHud.textContent(), 10)
  const bounds = await canvas.boundingBox()
  if (!bounds || !Number.isFinite(zoomBefore)) throw new Error('Cannot inspect Hive zoom')
  await page.mouse.move(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2)
  // Exercise the actual mouse-wheel interaction, not a private camera API.
  for (let index = 0; index < 6; index += 1) {
    await page.mouse.wheel(0, -120)
    await page.waitForTimeout(80)
  }
  await page.mouse.move(2, 2)
  await page.waitForFunction(previous =>
    parseInt(document.querySelector('[data-testid="hive-camera-zoom"]')?.textContent ?? '', 10) > previous,
  zoomBefore)
  await captureHive(page, name, width, height)
}

// Deliberately separate from the seven comparable cadence captures: profiling
// makes performance.now calls on the renderer's main thread.
async function captureDensePhaseProfile(page, origin, viewport = { width: 1440, height: 900 }) {
  stage = 'dense64 scene phase profile ' + viewport.width + 'x' + viewport.height
  await page.setViewportSize(viewport)
  await page.goto(origin + '/hive-studio.html?sceneProfile=1', { waitUntil: 'domcontentloaded' })
  await changeScenario(page, 'max-projection', 64, 24)
  await page.getByTestId('hive-city-canvas').waitFor({ state: 'visible' })
  const phases = ['layoutPose', 'routeBuild', 'journeyStep', 'backdropAndGuides',
    'shipPlacement', 'scenePaint', 'labelPaint', 'total']
  try {
    await page.waitForFunction(() => {
      try {
        const result = JSON.parse(document.querySelector('[data-testid="studio-scene-profile"]')?.textContent ?? '')
        return result.status === 'ready' || (result.status === 'invalid' && result.reason === 'invalid_frame')
      } catch { return false }
    }, undefined, { timeout: 25_000 })
    const result = JSON.parse(await page.getByTestId('studio-scene-profile').textContent())
    const finite = value => Number.isFinite(value) && value >= 0
    const validRange = range => range && Number.isSafeInteger(range.min) && Number.isSafeInteger(range.max)
      && range.min >= 0 && range.max >= range.min
    const valid = result.status === 'ready' && result.warmupFrames === 20 && result.sampleCount === 120 &&
      phases.every(name => {
        const value = result.phases?.[name]
        return value && finite(value.p50Ms) && finite(value.p95Ms) && finite(value.maxMs)
          && value.p50Ms <= value.p95Ms && value.p95Ms <= value.maxMs
      }) && ['agents', 'dispatches', 'journeys'].every(name => validRange(result.activity?.[name])) &&
      result.activity.agents.min === 64 && result.activity.agents.max === 64
    // Store only the known bounded counters; never a raw arbitrary DOM report.
    if (!valid) return { status: 'unavailable', reason: result.status === 'invalid' ? 'renderer_profile_invalid' : 'profile_schema_invalid' }
    return {
      status: 'ready', fixture: 'dense64-of-256', warmupFrames: result.warmupFrames, sampleCount: result.sampleCount,
      zoom: await page.getByTestId('hive-camera-zoom').textContent(),
      phases: Object.fromEntries(phases.map(name => [name, {
        p50Ms: result.phases[name].p50Ms, p95Ms: result.phases[name].p95Ms, maxMs: result.phases[name].maxMs
      }])),
      activity: Object.fromEntries(['agents', 'dispatches', 'journeys'].map(name => [name,
        { min: result.activity[name].min, max: result.activity[name].max }]))
    }
  } catch {
    return { status: 'unavailable', reason: 'profile_not_ready_within_25s' }
  }
}

// Coordinates come from the opt-in actual paint, not a fabricated map or
// private camera mutation. Only ordinary wheel and middle-button pan change it.

const HIGH_DPI_VIEWPORT = { width: 1920, height: 1080 }
const HIGH_DPI_DPR = 2

// Actual backing dimensions, not an estimate from the viewport or a PNG.
// clientWidth/clientHeight are exactly the inputs used by the renderer.
async function readHighDpiBacking(page) {
  const selector = '[data-testid="hive-city-canvas"]'
  let settled = true
  try {
    await page.waitForFunction(({ selector, dpr }) => {
      const canvas = document.querySelector(selector)
      return canvas instanceof HTMLCanvasElement && window.devicePixelRatio === dpr &&
        canvas.clientWidth > 100 && canvas.clientHeight > 100 &&
        canvas.width === Math.round(canvas.clientWidth * dpr) &&
        canvas.height === Math.round(canvas.clientHeight * dpr)
    }, { selector, dpr: HIGH_DPI_DPR }, { timeout: 8000 })
  } catch {
    // Preserve the actual mismatched receipt instead of assuming emulation worked.
    settled = false
  }
  const geometry = await page.locator(selector).evaluate(canvas => {
    const rect = canvas.getBoundingClientRect()
    return {
      dpr: window.devicePixelRatio,
      canvasCssClientPx: { width: canvas.clientWidth, height: canvas.clientHeight },
      canvasCssRectPx: { width: rect.width, height: rect.height },
      canvasBackingPx: { width: canvas.width, height: canvas.height },
      backingPixels: canvas.width * canvas.height,
      backingPerCssClientPx: {
        x: canvas.clientWidth > 0 ? canvas.width / canvas.clientWidth : null,
        y: canvas.clientHeight > 0 ? canvas.height / canvas.clientHeight : null
      }
    }
  })
  return { ...geometry, settled, confirmed: settled && geometry.dpr === HIGH_DPI_DPR &&
    geometry.canvasCssClientPx.width > 100 && geometry.canvasCssClientPx.height > 100 &&
    geometry.backingPerCssClientPx.x === HIGH_DPI_DPR && geometry.backingPerCssClientPx.y === HIGH_DPI_DPR }
}

// One additional independent, bounded case after the original studio suite.
// No DPR2 screenshot, animation frames, full-canvas pixel readback, production
// instrumentation or GPU claims. Fresh document for cadence and phase profile.
async function captureHighDpiDenseCase(browser, origin, baselineProfile, errors) {
  const fixture = 'dense64-of-256'
  const result = {
    status: 'unavailable', fixture, viewportCssPx: HIGH_DPI_VIEWPORT, expectedDpr: HIGH_DPI_DPR,
    note: 'Synthetic headless Chromium; cadence is rAF, phases synchronous JS/Canvas API, not GPU or installed performance.'
  }
  // Keep the existing 300s watchdog authoritative and leave time for teardown.
  if (performance.now() - captureStarted > 225_000) {
    return { ...result, reason: 'insufficient_watchdog_budget' }
  }
  stage = 'high-DPI context'
  let context, cutoff, exceeded = false, step = 'context'
  try {
    context = await browser.newContext({ viewport: HIGH_DPI_VIEWPORT, deviceScaleFactor: HIGH_DPI_DPR })
    cutoff = setTimeout(() => {
      exceeded = true
      void context.close().catch(() => {})
    }, 60_000)
    await context.route('**/*', route => {
      const url = new URL(route.request().url())
      return url.pathname.startsWith('/hive-studio-api/') || (url.origin !== origin && !['data:', 'blob:'].includes(url.protocol))
        ? route.abort() : route.continue()
    })
    const page = await context.newPage()
    page.setDefaultTimeout(8000)
    page.on('pageerror', error => errors.push('DPR2 synthetic fixture: ' + error.message))
    await page.bringToFront()
    step = 'cold_document_and_backing'
    const started = performance.now()
    await page.goto(origin + '/hive-studio.html', { waitUntil: 'domcontentloaded' })
    await changeScenario(page, 'max-projection', 64, 24)
    await page.waitForFunction(() => document.querySelector('[data-testid="hive-agent-projection-count"]')?.textContent?.trim() === 'Показано 64 из 256')
    result.cadenceBackingBefore = await readHighDpiBacking(page)
    result.navigationAndFixtureToBackingMs = performance.now() - started
    if (!result.cadenceBackingBefore.confirmed) {
      return { ...result, reason: 'high_dpi_backing_not_confirmed' }
    }
    // Navigation, fixture controls and valid backing readiness, NOT pure raster-build time.
    await page.waitForTimeout(850)
    step = 'cadence'
    result.cadence = await captureSceneEvidence(page, 'hive-dense64-dpr2', false, false)
    result.cadenceBackingAfter = await readHighDpiBacking(page)
    step = 'phase_profile'
    result.phaseProfile = await captureDensePhaseProfile(page, origin, HIGH_DPI_VIEWPORT)
    result.profileBackingAfter = await readHighDpiBacking(page)
    const sameBacking = (a, b) => a.confirmed && b.confirmed &&
      a.canvasBackingPx.width === b.canvasBackingPx.width &&
      a.canvasBackingPx.height === b.canvasBackingPx.height && a.dpr === b.dpr
    const exactFixture = profile => profile?.status === 'ready' &&
      ['agents', 'dispatches', 'journeys'].every(name =>
        profile.activity?.[name]?.min === 64 && profile.activity[name].max === 64)
    result.comparableFixture = exactFixture(baselineProfile) && exactFixture(result.phaseProfile)
    result.stableBacking = sameBacking(result.cadenceBackingBefore, result.cadenceBackingAfter) &&
      sameBacking(result.cadenceBackingAfter, result.profileBackingAfter)
    const ready = result.comparableFixture && result.stableBacking &&
      !result.cadence.timedOut && result.cadence.intervalCount > 0
    return { ...result, status: ready ? 'ready' : 'partial',
      ...(ready ? {} : { reason: 'cadence_profile_or_geometry_not_confirmed' }) }
  } catch {
    return { ...result, status: result.cadence ? 'partial' : 'unavailable',
      reason: exceeded ? 'high_dpi_60s_budget' : 'high_dpi_' + step + '_not_confirmed' }
  } finally {
    clearTimeout(cutoff)
    if (context) await context.close().catch(() => {})
  }
}

async function captureFocusedObject(page, origin, kind, role = null) {
  stage = 'close-up ' + kind + (role ? ':' + role : '')
  const preferredZoom = role ? 2.2 : 1.1
  const preferredMinimumZoom = role ? 1.17 : 1
  const preferredMaximumZoom = role ? 2.6 : 1.5
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto(origin + '/hive-studio.html?sceneCapture=1', { waitUntil: 'domcontentloaded' })
  await changeScenario(page, 'standard', 5)
  stage = 'close-up ' + kind + (role ? ':' + role : '')
  const canvas = page.getByTestId('hive-city-canvas')
  await canvas.waitFor({ state: 'visible' })
  // The planet orbit now moves in ordinary motion mode, so a static material
  // portrait must use the same reduced-motion render path as station portraits.
  // Other overview, zoom and cadence captures still exercise normal motion.
  const freezePortrait = kind === 'cluster' || role !== null
  if (freezePortrait) {
    await page.evaluate(() => { document.documentElement.dataset.reduceMotion = 'true' })
    await page.getByRole('button', { name: 'Вписать карту' }).click()
    await page.waitForTimeout(250)
  }
  const readTargets = async () => {
    const report = JSON.parse(await page.getByTestId('studio-scene-targets').textContent())
    if (!Number.isFinite(report.width) || !Number.isFinite(report.height) || !Number.isFinite(report.zoom)
      || report.width < 100 || report.height < 100 || report.zoom <= 0
      || !Array.isArray(report.targets) || report.targets.length > 256) throw new Error('Invalid painted target report')
    return report
  }
  const visible = (report, item) => item && Number.isFinite(item.x) && Number.isFinite(item.y)
    && Number.isFinite(item.radius) && item.radius > 0 && item.x - item.radius >= 0
    && item.x + item.radius <= report.width && item.y - item.radius >= 0 && item.y + item.radius <= report.height
  await page.waitForFunction(({ expected, role }) => {
    try {
      const result = JSON.parse(document.querySelector('[data-testid="studio-scene-targets"]')?.textContent ?? '')
      return result.targets?.some(target => target.kind === expected && (role === null || target.role === role) && target.radius > 0 &&
        target.x - target.radius >= 0 && target.x + target.radius <= result.width &&
        target.y - target.radius >= 0 && target.y + target.radius <= result.height)
    } catch { return false }
  }, { expected: kind, role })
  const initial = await readTargets()
  if (freezePortrait) {
    // Confirm actual painted body positions are stable, rather than treating
    // the requested preference itself as a capture receipt.
    await page.waitForTimeout(200)
    const settled = await readTargets()
    const bodies = initial.targets.filter(item => item.kind === kind)
    if (!bodies.length || settled.zoom !== initial.zoom || bodies.some(item => {
      const current = settled.targets.find(t => t.kind === kind && t.id === item.id && t.role === item.role)
      return !current || Math.hypot(current.x - item.x, current.y - item.y) > 0.05
    })) throw new Error(kind + ' material portrait motion did not settle')
  }
  const halfCanvas = Math.min(initial.width, initial.height) / 2
  const fitZoom = item => (halfCanvas - 24) / (item.radius / initial.zoom)
  const candidates = initial.targets.filter(item => item.kind === kind && (role === null || item.role === role) && typeof item.id === 'string' && visible(initial, item)
    && (role !== null
      ? item.radius / initial.zoom * preferredMaximumZoom < halfCanvas - 12
      : fitZoom(item) >= initial.zoom * 1.12))
  const target = candidates.sort((a, b) => b.radius - a.radius)[0]
  if (!target) throw new Error('No visible painted ' + kind + ' fits close-up')
  // Planet names now determine world radius and the sun grows with the largest
  // planet. Frame the actual body rather than requiring it to fit at a fixed
  // scale; reserve one wheel increment (1.12) and a visible canvas margin.
  const maximumZoom = role ? preferredMaximumZoom : Math.min(preferredMaximumZoom, fitZoom(target))
  const desiredZoom = role ? preferredZoom : Math.min(preferredZoom, maximumZoom / 1.125)
  const minimumZoom = role ? preferredMinimumZoom : Math.min(preferredMinimumZoom, desiredZoom)
  const minimumBodyRadius = Math.min(40, target.radius / initial.zoom * minimumZoom * 0.9)
  const point = async () => {
    const report = await readTargets()
    const item = report.targets.find(t => t.id === target.id && t.kind === kind && (role === null || t.role === role))
    const bounds = await canvas.boundingBox()
    if (!bounds || !item || ![item.x, item.y, item.radius].every(Number.isFinite)) throw new Error('Painted target lost')
    return { report, item, bounds, dx: report.width / 2 - item.x, dy: report.height / 2 - item.y }
  }
  const center = async () => {
    for (let i = 0; i < 10; i += 1) {
      const { report, bounds, dx, dy } = await point()
      if (Math.hypot(dx, dy) < 20) return
      const x = bounds.x + report.width / 2, y = bounds.y + report.height / 2
      const sx = Math.max(-120, Math.min(120, dx)), sy = Math.max(-120, Math.min(120, dy))
      await page.mouse.move(x, y)
      await page.mouse.down({ button: 'middle' })
      try { await page.mouse.move(x + sx, y + sy, { steps: 2 }) }
      finally { await page.mouse.up({ button: 'middle' }) }
      await page.waitForTimeout(85)
    }
    const { report, item, dx, dy } = await point()
    throw new Error('Could not center actual painted ' + kind + ': ' + JSON.stringify({
      targetId: item.id, zoom: report.zoom, dx, dy
    }))
  }
  for (let step = 0; step < 30; step += 1) {
    await center()
    const { report, bounds } = await point()
    if (report.zoom >= desiredZoom) break
    await page.mouse.move(bounds.x + report.width / 2, bounds.y + report.height / 2)
    await page.mouse.wheel(0, -120)
    await page.waitForTimeout(90)
  }
  await center()
  await page.mouse.move(2, 2)
  const final = await point()
  const zoomHud = parseInt(await page.getByTestId('hive-camera-zoom').textContent(), 10)
  if (!Number.isFinite(zoomHud) || final.report.zoom < minimumZoom || final.report.zoom > maximumZoom || Math.abs(zoomHud - final.report.zoom * 100) > 2 ||
      !visible(final.report, final.item) || Math.hypot(final.dx, final.dy) > 50 ||
      final.item.radius < minimumBodyRadius ||
      (role !== null && (final.item.radiusMeaning !== 'station-paint-bound' || final.item.radius < 40))) {
    throw new Error('Unexpected actual close-up geometry: ' + JSON.stringify({ zoom: final.report.zoom, zoomHud, dx: final.dx, dy: final.dy, body: final.item }))
  }
  const name = role ? 'hive-station-' + role + '-close-up' : kind === 'queen' ? 'hive-star-close-up' : 'hive-planet-close-up'
  await snapshot(page, name, 1440, 900)
  // Verify the target stayed in frame while the actual PNG was encoded.
  const after = await point()
  if (!visible(after.report, after.item) || Math.hypot(after.dx, after.dy) > 80) throw new Error('Close-up target drifted out of frame')
  return {
    file: name + '.png', kind, targetId: target.id, zoomPercent: zoomHud,
    ...(freezePortrait ? { motion: 'reduced' } : {}),
    ...(role ? { role, radiusMeaning: final.item.radiusMeaning } : {}),
    viewport: { width: 1440, height: 900 }, canvas: { width: final.report.width, height: final.report.height },
    target: { x: final.item.x, y: final.item.y, radius: final.item.radius },
    afterCapture: { x: after.item.x, y: after.item.y, radius: after.item.radius }
  }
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

// Production TaskTimeline/ProjectSidebar, with six synthetic chats. Geometry
// is measured in Chromium; do not infer welcome height from the window size.
async function captureChatWelcome(page, origin, width, height) {
  stage = `chat welcome ${width}x${height}`
  await page.setViewportSize({ width, height })
  await page.goto(origin + '/chat-welcome-studio.html', { waitUntil: 'domcontentloaded' })
  await page.waitForFunction(() => document.querySelectorAll('.chat--empty .home__chats > li').length === 5 &&
    document.querySelectorAll('.chat-rail__project-chats .chats__item').length === 6 &&
    !!document.querySelector('.chat--empty .composer__eva-stage .eva-companion--prominent'))
  await page.evaluate(() => document.fonts.ready)
  await page.waitForTimeout(300)
  const layout = await page.locator('.chat--empty').evaluate(chat => {
    const welcome = chat.querySelector('.chat__scroll')
    const composer = chat.querySelector('.composer')
    const suggestions = chat.querySelector('.home__section--suggestions')
    const visible = node => !!node && node.getClientRects().length > 0 && node.getBoundingClientRect().height > 0
    const bounds = node => node.getBoundingClientRect()
    const inside = (node, parent) => visible(node) && bounds(node).top >= bounds(parent).top - 1 &&
      bounds(node).bottom <= bounds(parent).bottom + 1 && bounds(node).left >= bounds(parent).left - 1 &&
      bounds(node).right <= bounds(parent).right + 1
    const rows = [...welcome.querySelectorAll('.home__chats > li')].filter(visible)
    const items = [...welcome.querySelectorAll('.home__logo, .home__greeting, .home__subtitle, .home__section--recents, .home__chats > li')].filter(visible)
    const editor = composer.querySelector('textarea')
    const buttons = [...(suggestions?.querySelectorAll('button') ?? [])].filter(visible)
    const header = [...welcome.querySelectorAll('.home__logo, .home__greeting, .home__subtitle, .home__section--recents')].filter(visible)
    const ordered = header.every((node, index) => index === 0 || bounds(header[index - 1]).bottom <= bounds(node).top + 1) &&
      rows.every((node, index) => index === 0 || bounds(rows[index - 1]).bottom <= bounds(node).top + 1)
    return {
      height: welcome.clientHeight, availableHeight: bounds(welcome).height, scrollHeight: welcome.scrollHeight, width: welcome.clientWidth, scrollWidth: welcome.scrollWidth,
      outerHeight: chat.clientHeight, outerScrollHeight: chat.scrollHeight,
      containerName: getComputedStyle(welcome).containerName,
      loadedRows: welcome.querySelectorAll('.home__chats > li').length, visibleRows: rows.length,
      sidebarRows: document.querySelectorAll('.chat-rail__project-chats .chats__item').length,
      headingVisible: inside(welcome.querySelector('.home__logo'), welcome) &&
        inside(welcome.querySelector('.home__greeting'), welcome) && inside(welcome.querySelector('.home__subtitle'), welcome),
      welcomeFits: items.every(node => inside(node, welcome)), ordered,
      composerFits: inside(composer, chat) && inside(editor, composer) && bounds(welcome).bottom <= bounds(composer).top + 1,
      suggestionsFit: inside(suggestions, chat) && buttons.length === 4 && buttons.every(button => inside(button, suggestions)) &&
        bounds(composer).bottom <= bounds(suggestions).top + 1
    }
  })
  const expectedRows = layout.availableHeight <= 260 ? 0 : layout.availableHeight <= 310 ? 1 : layout.availableHeight <= 390 ? 2 :
    layout.availableHeight <= 480 ? 3 : layout.availableHeight <= 570 ? 4 : 5
  if (layout.containerName !== 'welcome-space' || layout.loadedRows !== 5 || layout.sidebarRows !== 6 ||
      layout.visibleRows !== expectedRows || layout.scrollHeight > layout.height + 1 || layout.scrollWidth > layout.width + 1 ||
      layout.outerScrollHeight > layout.outerHeight + 1 || !layout.headingVisible || !layout.welcomeFits || !layout.ordered ||
      !layout.composerFits || !layout.suggestionsFit) {
    throw new Error('Chat welcome should fit actual remaining area without scroll or overlap: ' + JSON.stringify(layout))
  }
  await snapshot(page, `chat-welcome-${width}x${height}`, width, height)
  // The sixth chat is not duplicated on the start page but remains reachable
  // in the actual ProjectSidebar. Opening it must restore ordinary history scroll.
  if (width === 1280) {
    await page.locator('.chat-rail__project-chats .chats__item').filter({ hasText: 'Архив работы над проектом' }).click()
    const scroll = page.locator('.chat:not(.chat--empty) .chat__scroll')
    await page.waitForFunction(() => {
      const node = document.querySelector('.chat:not(.chat--empty) .chat__scroll')
      return !!node && node.scrollHeight > node.clientHeight + 100
    })
    const historyScrolls = await scroll.evaluate(node => {
      node.scrollTop = 100
      return node.scrollTop > 0 && getComputedStyle(node).overflowY === 'auto' && getComputedStyle(node).containerName !== 'welcome-space'
    })
    if (!historyScrolls) throw new Error('Opening a sidebar-only chat lost native history scrolling')
  }
  console.info('Chat welcome layout: ' + JSON.stringify({ width, height, ...layout }))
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
  sceneEvidence.browser = browser.version()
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
  await verifyLocalAssistantConsentLayout(page, origin, 1280, 1032, 'ru')
  await verifyLocalAssistantConsentLayout(page, origin, 390, 720, 'en')
  stage = 'load Hive Studio'
  await page.goto(origin + '/hive-studio.html', { waitUntil: 'domcontentloaded' })
  await changeScenario(page, 'files', 16)
  await captureHive(page, 'hive-16-agents-wide', 1440, 900)
  await verifyHiveOverviewLayout(page, 1440, 900)
  await captureHive(page, 'hive-16-agents-1280x1032', 1280, 1032)
  await verifyHiveOverviewLayout(page, 1280, 1032)
  await verifyStableHiveLayout(page, 1280, 1032)
  await verifyStableHiveLayout(page, 1920, 1032, true)
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.waitForTimeout(180)
  await captureSceneEvidence(page, 'hive-16-agents-wide', true)
  await zoomHive(page, 'hive-16-agents-zoom', 1440, 900)
  await captureSceneEvidence(page, 'hive-16-agents-zoom', true)
  await page.getByRole('button', { name: 'Вписать карту' }).click()
  await captureHive(page, 'hive-16-agents-compact', 900, 720)
  await verifyHiveOverviewLayout(page, 900, 720)
  await verifyStableHiveLayout(page, 900, 720)
  await captureHive(page, 'hive-16-agents-narrow', 640, 720)
  await verifyHiveOverviewLayout(page, 640, 720)
  await captureHive(page, 'hive-16-agents-phone', 390, 720)
  await verifyHiveOverviewLayout(page, 390, 720)
  await verifyNarrowHiveTaskAccess(page)
  await page.setViewportSize({ width: 1440, height: 900 })
  await changeScenario(page, 'large', 5)
  await captureHive(page, 'hive-240-modules-wide', 1440, 900)
  await captureSceneEvidence(page, 'hive-240-modules-wide')
  await captureHive(page, 'hive-240-modules-1280x1032', 1280, 1032)
  await verifyHiveOverviewLayout(page, 1280, 1032, 5)
  await captureHive(page, 'hive-240-modules-compact', 900, 720)
  await verifyHiveOverviewLayout(page, 900, 720, 5)
  await captureHive(page, 'hive-240-modules-narrow', 640, 720)
  await verifyHiveOverviewLayout(page, 640, 720, 5)
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.getByRole('button', { name: 'Вписать карту' }).click()
  await zoomHive(page, 'hive-240-modules-zoom', 1440, 900)
  await captureSceneEvidence(page, 'hive-240-modules-zoom')
  await page.getByRole('button', { name: 'Вписать карту' }).click()
  await captureHiveSettings(page, 1440, 900)
  await captureHiveSettings(page, 900, 720)
  await captureHiveSettings(page, 640, 720)
  await page.setViewportSize({ width: 1440, height: 900 })
  await changeScenario(page, 'many-sectors', 1, 1, 48)
  await captureHive(page, 'hive-48-sectors-wide', 1440, 900)
  await captureSceneEvidence(page, 'hive-48-sectors-wide')
  await changeScenario(page, 'max-projection', 64, 24)
  await captureHive(page, 'hive-64-of-256-agents-wide', 1440, 900)
  await page.waitForFunction(() => document.querySelector('[data-testid="hive-agent-projection-count"]')?.textContent?.trim() === 'Показано 64 из 256')
  await verifyHiveOverviewLayout(page, 1440, 900, 64)
  await captureSceneEvidence(page, 'hive-64-of-256-agents-wide')
  await zoomHive(page, 'hive-64-of-256-agents-zoom', 1440, 900)
  await captureSceneEvidence(page, 'hive-64-of-256-agents-zoom')
  const phaseProfile = await captureDensePhaseProfile(page, origin)
  console.info('Hive Studio phase profile: ' + JSON.stringify(phaseProfile))
  const closeUps = []
  for (const kind of ['queen', 'cluster']) {
    try {
      const receipt = await captureFocusedObject(page, origin, kind)
      closeUps.push(receipt)
      console.info('Hive Studio close-up: ' + JSON.stringify(receipt))
    } finally {
      await page.evaluate(() => { document.documentElement.dataset.reduceMotion = 'false' })
    }
  }
  for (const role of ['executor', 'analyst', 'strategist', 'decision_coordinator']) {
    try {
      const receipt = await captureFocusedObject(page, origin, 'station', role)
      closeUps.push(receipt)
      console.info('Hive Studio close-up: ' + JSON.stringify(receipt))
    } finally {
      // The synthetic page is replaced on the next capture; restore its
      // default preference explicitly before visiting any settings studio.
      await page.evaluate(() => { document.documentElement.dataset.reduceMotion = 'false' })
    }
  }
  await writeFile(resolve(output, 'hive-scene-performance.json'), JSON.stringify({ ...sceneEvidence,
    phaseProfile, closeUps }, null, 2) + '\n')
  await captureGeneralSettings(page, origin, 1440, 900)
  await captureGeneralSettings(page, origin, 900, 720)
  await captureChatWelcome(page, origin, 1280, 1032)
  await captureChatWelcome(page, origin, 900, 720)
  await captureChatWelcome(page, origin, 1920, 1080)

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
  const highDpi = await captureHighDpiDenseCase(browser, origin, phaseProfile, errors)
  console.info('Hive Studio high-DPI evidence: ' + JSON.stringify(highDpi))
  await writeFile(resolve(output, 'hive-scene-performance.json'), JSON.stringify({ ...sceneEvidence,
    phaseProfile, closeUps, highDpi }, null, 2) + '\n')
  if (errors.length) throw new Error('Renderer error: ' + errors.join('; '))
} catch (error) {
  console.error('Desktop Studio failed at ' + stage, error)
  process.exitCode = 1
} finally {
  if (browser) await browser.close()
  if (server) await server.close()
  clearTimeout(timeout)
}
