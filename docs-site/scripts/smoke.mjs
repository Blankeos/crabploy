// After a deploy: is the live site really working? Exits non-zero when it is not.
//   node docs-site/scripts/smoke.mjs https://crabploy.carloantonioct.workers.dev
// 1) every script, module preload and stylesheet each page names answers 200 with a script or stylesheet type
//    (a page that names a file that was never deployed breaks the site's scripts)
// 2) in a real browser (Chromium): the landing page slideshow reacts to a click, a copy button shows "Copied",
//    and the same still works after moving to another page and back with the site's own links (no full reload).
import { createRequire } from "node:module"
import { existsSync } from "node:fs"
import { join } from "node:path"

const base = (process.argv[2] ?? "https://crabploy.carloantonioct.workers.dev").replace(/\/$/, "")
const PAGES = ["/", "/failover/", "/env/", "/compare", "/crabploy-cli/", "/crabployd-cli/", "/server-toml/", "/footprint/", "/templates/", "/build-on-the-server"]
const fails = []
const fail = (m) => {
  fails.push(m)
  console.error("FAIL " + m)
}

async function get(url) {
  const r = await fetch(url, { redirect: "follow", headers: { "cache-control": "no-cache" } })
  return { r, text: r.headers.get("content-type")?.includes("text/html") ? await r.text() : null }
}

// ---- 1. assets
for (const p of PAGES) {
  const { r, text } = await get(base + p)
  if (!r.ok) {
    fail(`${p} answered ${r.status}`)
    continue
  }
  const urls = new Set()
  for (const m of (text ?? "").matchAll(/<(?:script|link)\b[^>]*?\b(?:src|href)="([^"]+)"[^>]*>/g)) {
    if (/rel="(?:icon|apple-touch-icon|manifest|canonical|alternate|shortcut icon)"/.test(m[0])) continue
    const u = m[1]
    if (/^(?:https?:)?\/\//.test(u) && !u.startsWith(base)) continue
    if (!/\.(?:js|mjs|css)(?:\?|$)/.test(u)) continue
    urls.add(new URL(u, base + p).toString())
  }
  for (const u of urls) {
    const a = await fetch(u, { headers: { "cache-control": "no-cache" } })
    const ct = a.headers.get("content-type") ?? ""
    const want = /\.css(?:\?|$)/.test(u) ? /text\/css/ : /javascript/
    if (!a.ok) fail(`${p}: ${u.replace(base, "")} answered ${a.status}`)
    else if (!want.test(ct)) fail(`${p}: ${u.replace(base, "")} has type ${ct}`)
  }
  console.log(`${p}: ${urls.size} script/style files ok`)
}

// ---- 1b. every page names the same client entry (one build, not a mix)
{
  const { text } = await get(base + "/")
  const hrefs = new Set([...(text ?? "").matchAll(/<a\b[^>]*?\bhref="(\/[^"#?]*)"/g)].map((m) => m[1]))
  const entries = new Map()
  for (const h of [...hrefs].slice(0, 40)) {
    const r = await get(base + h)
    const m = r.text?.match(/entry-client-routing\.[A-Za-z0-9_-]+\.js/)
    if (m) entries.set(m[0], [...(entries.get(m[0]) ?? []), h])
  }
  if (entries.size > 1) fail(`pages are from different builds: ${[...entries].map(([k, v]) => `${k} (${v.slice(0, 3).join(", ")})`).join(" vs ")}`)
  else console.log(`${[...hrefs].length} linked pages, all from one build`)
}

// ---- 2. a real browser
function loadPlaywright() {
  const dirs = [process.env.PLAYWRIGHT_DIR, "/tmp/pw-test", process.cwd(), join(process.cwd(), "docs-site")].filter(Boolean)
  for (const d of dirs) {
    if (existsSync(join(d, "node_modules", "playwright"))) return createRequire(join(d, "x.js"))("playwright")
  }
  return null
}
const pw = loadPlaywright()
if (!pw) {
  fail("playwright is not installed (set PLAYWRIGHT_DIR to a folder with node_modules/playwright); could not run the browser check")
} else {
  const browser = await pw.chromium.launch()
  const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, permissions: ["clipboard-read", "clipboard-write"] })
  const page = await ctx.newPage()
  const errors = []
  page.on("pageerror", (e) => errors.push(String(e).slice(0, 200)))
  page.on("response", (r) => {
    if (r.status() >= 400 && /\.(?:js|css)(?:\?|$)/.test(r.url())) errors.push(`${r.status()} ${r.url().replace(base, "")}`)
  })
  const stage = '[aria-roledescription="slideshow"]'
  async function slideshowReacts(label) {
    // find the step buttons (dots) inside the hero slideshow; click one that is not active and expect the state to change
    const state = () =>
      page.evaluate(() => {
        const dots = [...document.querySelectorAll('[data-dot]')]
        const active = dots.findIndex((d) => d.getAttribute("aria-selected") === "true" || d.getAttribute("aria-current") === "step" || d.classList.contains("is-active") || d.dataset.active === "true")
        return { n: dots.length, active }
      })
    await page.locator("body").evaluate(() => window.scrollTo(0, 0))
    const stageEl = page.locator(stage).first()
    await stageEl.scrollIntoViewIfNeeded({ timeout: 8000 }).catch(() => {})
    await page.waitForFunction(() => document.querySelectorAll("[data-dot]").length >= 3, null, { timeout: 8000 }).catch(() => {})
    const before = await state()
    if (before.n < 3) return fail(`${label}: found only ${before.n} slideshow step buttons`)
    const target = before.active === 2 ? 3 : 2
    // click, then wait (bounded) for the slideshow to show that step; a page whose script does
    // not run never gets there, which is what this check is for
    const deadline = Date.now() + 5000
    let after = before
    while (Date.now() < deadline) {
      await page.evaluate((i) => {
        const dots = [...document.querySelectorAll('[data-dot]')]
        dots[i].click()
      }, target)
      await page.waitForFunction((t) => {
        const dots = [...document.querySelectorAll('[data-dot]')]
        return dots[t] && (dots[t].getAttribute("aria-selected") === "true" || dots[t].getAttribute("aria-current") === "step" || dots[t].classList.contains("is-active") || dots[t].dataset.active === "true")
      }, target, { timeout: 1000 }).catch(() => {})
      after = await state()
      if (after.active === target) break
    }
    if (after.active !== target) fail(`${label}: clicking step ${target + 1} did not change the slideshow (active ${before.active} -> ${after.active})`)
    else console.log(`${label}: slideshow reacts to a click (step ${before.active + 1} -> ${after.active + 1})`)
  }
  async function copyWorks(label) {
    const btn = page.locator("button[aria-label*='Copy' i], button:has-text('Copy')").first()
    await btn.scrollIntoViewIfNeeded({ timeout: 8000 }).catch(() => {})
    await btn.click({ timeout: 8000 }).catch((e) => fail(`${label}: could not click a copy button (${String(e).slice(0, 80)})`))
    const copied = await page.waitForFunction(() => /Copied/i.test(document.body.innerText), null, { timeout: 2000 }).then(() => true, () => false)
    if (!copied) fail(`${label}: no "Copied" state after clicking a copy button`)
    else console.log(`${label}: copy button shows Copied`)
  }
  try {
    await page.goto(base + "/", { waitUntil: "networkidle" })
    await slideshowReacts("first load")
    await copyWorks("first load")
    // move to other pages with the site's own links (no reload) and back
    await page.evaluate(() => {
      window.scrollTo(0, 0)
      window.__marker = 1
    })
    const nav = async (href, label) => {
      const ok = await page.evaluate((h) => {
        const a = document.querySelector(`a[href="${h}"]`)
        if (!a) return false
        a.click()
        return true
      }, href)
      if (!ok) return fail(`${label}: no link to ${href} found`)
      await page.waitForURL((u) => u.pathname.replace(/\/$/, "") === href.replace(/\/$/, ""), { timeout: 8000 }).catch(() => fail(`${label}: client-side navigation to ${href} did not happen`))
      // a full reload (the bug this guards against) would happen while requests are still going
      await page.waitForLoadState("networkidle").catch(() => {})
      if (!(await page.evaluate(() => window.__marker === 1))) fail(`${label}: the page reloaded instead of navigating inside the app`)
    }
    await nav("/introduction", "to /introduction")
    await nav("/install", "to /install")
    await nav("/templates", "to /templates")
    await nav("/", "back to /")
    await slideshowReacts("after navigating away and back")
    await copyWorks("after navigating away and back")
    // a second visit with a warm cache
    await page.reload({ waitUntil: "networkidle" })
    await slideshowReacts("second visit (warm cache)")
  } catch (e) {
    fail("browser check crashed: " + String(e).slice(0, 200))
  }
  for (const e of errors) fail("browser reported: " + e)
  await browser.close()
}

// ---- 3. the slideshow, in WebKit with a phone's touch screen (an empty terminal while scrolling, autoplay that does not move on)
{
  const { spawnSync } = await import("node:child_process")
  const here = new URL("./slideshow-test.mjs", import.meta.url).pathname
  const r = spawnSync(process.execPath, [here, base + "/", "--quick"], { encoding: "utf8", env: process.env, timeout: 240000 })
  process.stdout.write(r.stdout ?? "")
  if (r.status !== 0) fail("the slideshow test failed" + (r.stderr ? ": " + r.stderr.trim().split("\n").slice(-3).join(" | ").slice(0, 300) : ""))
}

if (fails.length) {
  console.error(`\nSMOKE TEST FAILED (${fails.length}):`)
  for (const f of fails) console.error("  - " + f)
  process.exit(1)
}
console.log("\nsmoke test passed")
