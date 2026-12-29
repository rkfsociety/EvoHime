// Run in GitHub Actions after installing Playwright and Chromium.
const { chromium } = require("playwright");
const assert = require("node:assert/strict");
const http = require("node:http");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "../../site");
const records = JSON.parse(fs.readFileSync(path.join(root, "development/records.json"), "utf8")).items;
const types = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".json": "application/json", ".svg": "image/svg+xml", ".webp": "image/webp" };
const server = http.createServer((req, res) => {
  const pathname = new URL(req.url, "http://localhost").pathname;
  const file = path.resolve(root, "." + pathname + (pathname.endsWith("/") ? "index.html" : ""));
  if (!file.startsWith(root + path.sep)) { res.writeHead(403).end(); return; }
  fs.readFile(file, (error, data) => {
    if (error) { res.writeHead(404).end(); return; }
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" }).end(data);
  });
});

async function main() {
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const base = "http://127.0.0.1:" + server.address().port;
  const browser = await chromium.launch();
  try {
    for (const [width, height] of [[390, 844], [1080, 1920], [1440, 900], [2560, 1440]]) {
      const context = await browser.newContext({ viewport: { width, height } });
      const page = await context.newPage();
      const errors = [];
      page.on("pageerror", error => errors.push(error.message));
      // Release display titles are not version metadata. Match both immutable assets.
      const apk = { name: "EvoHime-Android.apk", state: "uploaded", size: 12, digest: "sha256:" + "a".repeat(64), updated_at: "2026-12-25T00:00:00Z" };
      const manifest = { name: "latest.json", state: "uploaded", size: 2, digest: "sha256:" + "b".repeat(64) };
      await page.route("https://api.github.com/**", route => {
        const pathname = new URL(route.request().url()).pathname;
        if (pathname.endsWith("/releases/tags/android-latest")) return route.fulfill({ headers: { "access-control-allow-origin": "*" }, json: { tag_name: "android-latest", name: "Legacy prose", assets: [apk, manifest] } });
        if (pathname.endsWith("/releases")) return route.fulfill({ headers: { "access-control-allow-origin": "*" }, json: [
          { tag_name: "android-v0.0.208", name: "Human-readable title", assets: [apk, manifest] },
          { tag_name: "android-v0.0.209", name: "Different release", assets: [apk, { ...manifest, digest: "sha256:" + "c".repeat(64) }] }
        ] });
        return route.fulfill({ headers: { "access-control-allow-origin": "*" }, json: {} });
      });
      async function checkWidth() {
        const sizes = await page.evaluate(() => ({
          viewport: document.documentElement.clientWidth,
          content: document.documentElement.scrollWidth
        }));
        assert.ok(sizes.content <= sizes.viewport, JSON.stringify({ width, height, url: page.url(), ...sizes }));
      }
      await page.goto(base + "/");
      await page.locator(".app-window").waitFor();
      await page.waitForFunction(() => document.getElementById("apk-version").textContent === "0.0.208");
      await checkWidth();
      await page.getByRole("button", { name: "EN" }).click();
      assert.match(await page.locator("h1").innerText(), /Eva helps you/);
      await page.goto(base + "/development/");
      await page.getByText(/Entries found/).waitFor();
      assert.ok(await page.locator("#cards .card").count() > 0);
      await checkWidth();
      assert.equal(await page.locator("#testing, #test-body, #test-issues").count(), 0);
      assert.equal(await page.locator("#cards .card").count(), records.filter(record => record.kind === "decision").length);
      await page.getByRole("button", { name: "All", exact: true }).click();
      assert.equal(await page.locator("#cards .card").count(), records.length);
      const implemented = records.filter(record => record.kind === "decision" && record.status === "done").length;
      await page.locator("#stats .stat").first().click();
      assert.equal(await page.locator("#cards .card").count(), implemented);
      await page.getByRole("button", { name: "Reset" }).click();
      await page.getByRole("button", { name: "Roadmap", exact: true }).click();
      assert.ok(await page.locator(".group-title").count() > 0);
      await page.locator("#search").fill("211");
      assert.equal(await page.locator("#cards .card").count(), 1);
      await page.getByRole("button", { name: "Reset" }).click();
      await page.getByRole("button", { name: "Roadmap", exact: true }).click();
      await page.locator("#status").selectOption("planned");
      assert.ok(await page.locator("#cards .card").count() > 0);
      await page.getByRole("button", { name: "RU" }).click();
      assert.match(await page.locator("h1").innerText(), /Развитие Евы/);
      await page.getByRole("button", { name: "Достижения", exact: true }).click();
      assert.equal(await page.locator("#cards .card").count(), records.filter(record => record.kind === "decision").length);
      await checkWidth();
      assert.deepEqual(errors, []);
      await context.close();
      console.log("Browser checks passed:", width, height);
    }
  } finally {
    await browser.close();
    server.close();
  }
}
main().catch(error => { console.error(error); server.close(); process.exitCode = 1; });
