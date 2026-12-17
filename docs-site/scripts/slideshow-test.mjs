// The landing page slideshow, in real browsers (Chromium and WebKit with an iPhone's touch screen).
//   node docs-site/scripts/slideshow-test.mjs [url] [--quick]        (default: the live site)
//   PLAYWRIGHT_DIR=/tmp/pw-test node docs-site/scripts/slideshow-test.mjs http://127.0.0.1:4461/
// Checks, each in WebKit (iPhone 15) and Chromium:
//  1. the idle terminal (before the show has started) shows its prompt: it is not scrolled past its only visible row
//  2. a page that scrolls past the show again and again, with the window resizing the way a phone's address bar makes it
//     (it slides away while scrolling), never leaves the terminal empty (rows showing inside the box, and the picture of the box is not blank)
//  3. autoplay moves on by itself (step 1 -> 2), also after a TAP on the stage (a touch must not leave autoplay switched off)
//  4. the meter fills while it waits and the show moves on when it is full
//  5. after tapping Previous (on step 3, on step 2, and on the final card) autoplay comes back by itself after the idle wait,
//     with the meter showing the countdown (a hand navigation must never leave the show stopped)
// --quick: only checks 1, 2 and 3 in WebKit (what the deploy smoke test runs).
import { createRequire } from "node:module"
import { existsSync } from "node:fs"
import { join } from "node:path"

const args = process.argv.slice(2)
const quick = args.includes("--quick")
const base = (args.find((a) => /^https?:/.test(a)) ?? "https://crabploy.carloantonioct.workers.dev/").replace(/\/?$/, "/")
const fails = []
const fail = (m) => (fails.push(m), console.error("FAIL " + m))
const ok = (m) => console.log("ok   " + m)

function loadPlaywright() {
  const dirs = [process.env.PLAYWRIGHT_DIR, "/tmp/pw-test", process.cwd(), join(process.cwd(), "docs-site")].filter(Boolean)
  for (const d of dirs) if (existsSync(join(d, "node_modules", "playwright"))) return createRequire(join(d, "x.js"))("playwright")
  return null
}
const pw = loadPlaywright()
if (!pw) {
  console.error("playwright is not installed (set PLAYWRIGHT_DIR to a folder with node_modules/playwright)")
  process.exit(1)
}

/** Standard deviation of the brightness of a picture (a blank terminal is one flat colour). */
const spread = (page, png) =>
  page.evaluate(async (b64) => {
    const img = await createImageBitmap(await (await fetch("data:image/png;base64," + b64)).blob())
    const c = document.createElement("canvas")
    c.width = img.width
    c.height = img.height
    const x = c.getContext("2d")
    x.drawImage(img, 0, 0)
    const d = x.getImageData(0, 0, c.width, c.height).data
    let n = 0, sum = 0, sq = 0
    for (let i = 0; i < d.length; i += 16) {
      const v = d[i] * 0.3 + d[i + 1] * 0.59 + d[i + 2] * 0.11
      n++; sum += v; sq += v * v
    }
    const m = sum / n
    return Math.sqrt(Math.max(0, sq / n - m * m))
  }, png.toString("base64"))

const state = (page) =>
  page.evaluate(() => {
    const act = document.querySelector(".sl-slide.is-active")
    const fb = act?.querySelector("[data-follow]")
    const rows = fb ? [...fb.querySelectorAll(".sl-row")].filter((r) => getComputedStyle(r).visibility !== "hidden") : []
    const br = fb?.getBoundingClientRect()
    const inBox = br ? rows.filter((r) => { const q = r.getBoundingClientRect(); return q.bottom > br.top + 3 && q.top < br.bottom - 3 }).length : -1
    const sr = document.querySelector("[data-stage]").getBoundingClientRect()
    const fr = act?.querySelector(".sl-frame")?.getBoundingClientRect()
    return { slide: act?.dataset.slide, playing: !!act?.classList.contains("is-playing"), inBox, followed: !!fb, frame: fr ? { x: fr.x, y: fr.y, width: fr.width, height: fr.height } : null, stageTop: sr.top, stageH: sr.height, vh: innerHeight }
  })

async function run(kind) {
  const label = kind
  let browser
  try {
    browser = kind === "webkit" ? await pw.webkit.launch() : await pw.chromium.launch()
  } catch (e) {
    console.warn(`skip ${label}: the browser is not installed here (${String(e).split("\n")[0].slice(0, 90)})`)
    return
  }
  const ctx = await browser.newContext(kind === "webkit" ? { ...pw.devices["iPhone 15"] } : { ...pw.devices["Pixel 7"] })
  const page = await ctx.newPage()
  const errors = []
  page.on("pageerror", (e) => errors.push(String(e).slice(0, 160)))
  try {
    await page.goto(base, { waitUntil: "networkidle" })
    await page.waitForTimeout(900)

    // 1. the idle terminal shows its prompt
    {
      const s = await state(page)
      if (s.followed && s.inBox < 1) fail(`${label}: the idle terminal shows nothing (its prompt row is scrolled out of the box)`)
      else ok(`${label}: the idle terminal shows its prompt`)
      await page.setViewportSize({ width: 390, height: 700 })
      await page.waitForTimeout(250)
      const s2 = await state(page)
      if (s2.followed && s2.inBox < 1) fail(`${label}: a resize leaves the idle terminal empty`)
      else ok(`${label}: a resize keeps the idle terminal's prompt`)
      await page.setViewportSize(kind === "webkit" ? { width: 393, height: 659 } : { width: 412, height: 839 })
    }

    // 2. scrolling past the show, with the window resizing like a phone's address bar
    await page.evaluate(() => window.scrollTo(0, document.querySelector("#how-it-works").offsetTop - 500))
    await page.waitForTimeout(600)
    let empty = 0, flat = 0, looks = 0, inView = 0
    const steps = quick ? 60 : 90
    for (let i = 0; i < steps; i++) {
      const down = (i % 40) < 20
      await page.evaluate((d) => window.scrollBy(0, d), down ? 34 : -34)
      if (i % 6 === 3) await page.setViewportSize({ width: 390, height: i % 12 === 3 ? 664 : 750 })
      await page.waitForTimeout(110)
      const s = await state(page)
      if (!(s.stageTop < s.vh - 80 && s.stageTop + s.stageH > 80)) continue
      inView++
      if (s.followed && s.inBox < 1) empty++
      if (s.frame && i % 3 === 0 && s.frame.y > 0 && s.frame.y + s.frame.height < s.vh) {
        looks++
        const sd = await spread(page, await page.screenshot({ clip: { x: Math.max(0, s.frame.x), y: s.frame.y + 52, width: s.frame.width, height: Math.min(s.frame.height - 60, 240) } }))
        if (sd < 6) flat++
      }
    }
    if (empty || flat) fail(`${label}: the terminal was empty while scrolling (${empty} samples without a visible row, ${flat}/${looks} flat pictures, of ${inView} samples in view)`)
    else ok(`${label}: the terminal stayed filled while scrolling past it and resizing (${inView} samples in view, ${looks} pictures)`)

    // 3. autoplay moves on by itself, also after a tap on the stage
    await page.setViewportSize(kind === "webkit" ? { width: 393, height: 659 } : { width: 412, height: 839 })
    await page.evaluate(() => document.querySelector("#how-it-works .sl-box").scrollIntoView({ block: "center" }))
    const idx = () => page.evaluate(() => [...document.querySelectorAll("[data-dot]")].findIndex((d) => d.getAttribute("aria-current") === "step"))
    const waitFor = async (pred, ms) => {
      const t0 = Date.now()
      while (Date.now() - t0 < ms) {
        if (await pred()) return Date.now() - t0
        await page.waitForTimeout(250)
      }
      return -1
    }
    const start = await idx()
    const took = await waitFor(async () => (await idx()) !== start, 40000)
    if (took < 0) fail(`${label}: autoplay did not move on from step ${start + 1} within 40 s`)
    else ok(`${label}: autoplay moved on by itself (step ${start + 1} -> ${(await idx()) + 1} after ${(took / 1000).toFixed(1)} s)`)

    const tapped = await idx()
    const box = await (await page.$("[data-stage]")).boundingBox()
    const tx = box.x + box.width / 2, ty = box.y + Math.min(box.height / 2, 200)
    if (kind === "webkit") await page.touchscreen.tap(tx, ty)
    else await page.touchscreen.tap(tx, ty).catch(() => page.mouse.click(tx, ty))
    const t2 = await waitFor(async () => (await idx()) !== tapped, 40000)
    if (t2 < 0) fail(`${label}: after a tap on the stage autoplay did not move on again within 40 s`)
    else ok(`${label}: after a tap on the stage autoplay carried on (${(t2 / 1000).toFixed(1)} s)`)

    // 4. the meter
    if (!quick) {
      const sawMeter = await waitFor(() => page.evaluate(() => !!document.querySelector(".sl-slide.is-counting")), 40000)
      if (sawMeter < 0) fail(`${label}: no meter while the show waits to move on`)
      else {
        const r = await page.evaluate(
          () =>
            new Promise((res) => {
              const sl = document.querySelector(".sl-slide.is-counting")
              const bar = sl.querySelector(".sl-frame .sl-meter")
              const hold = parseFloat(getComputedStyle(sl).getPropertyValue("--hold")) || 0
              const dots = [...document.querySelectorAll("[data-dot]")]
              const from = dots.findIndex((d) => d.getAttribute("aria-current") === "step")
              const t0 = performance.now()
              const seen = []
              const tick = () => {
                const m = new DOMMatrix(getComputedStyle(bar).transform)
                seen.push(+m.a.toFixed(2))
                const now = dots.findIndex((d) => d.getAttribute("aria-current") === "step")
                if (now !== from) return res({ hold, seen, moved: performance.now() - t0 })
                if (performance.now() - t0 > hold + 2500) return res({ hold, seen, moved: -1 })
                requestAnimationFrame(tick)
              }
              tick()
            }),
        )
        const peak = Math.max(...r.seen)
        if (r.moved < 0) fail(`${label}: the meter ran but the show did not move on`)
        else if (peak < 0.85) fail(`${label}: the meter did not fill (peak ${peak})`)
        else ok(`${label}: the meter filled (peak ${peak}) and the show moved on ${Math.round(r.moved)} ms after it began (hold ${Math.round(r.hold)} ms)`)
      }
    }

    // 5. Previous never leaves the show stopped (also from the final card, where autoplay rests)
    if (!quick) {
      const tapSel = async (sel) => {
        const b = await (await page.$(sel)).boundingBox()
        const x = b.x + b.width / 2, y = b.y + b.height / 2
        if (kind === "webkit") await page.touchscreen.tap(x, y)
        else await page.touchscreen.tap(x, y).catch(() => page.mouse.click(x, y))
      }
      const dotCount = await page.evaluate(() => document.querySelectorAll("[data-dot]").length)
      const cases = [
        { name: "on step 3", from: 2 },
        { name: "on step 2", from: 1 },
        { name: "on the final card", from: dotCount - 1 },
      ]
      for (const c of cases) {
        await page.evaluate(() => document.querySelector("#how-it-works .sl-box").scrollIntoView({ block: "center" }))
        await page.evaluate((j) => document.querySelectorAll("[data-dot]")[j].click(), c.from)
        await waitFor(async () => (await idx()) === c.from, 5000)
        // on the final card: wait until its celebration has finished playing (that is where autoplay stops)
        if (c.from === dotCount - 1) await waitFor(() => page.evaluate(() => !document.querySelector(".sl-slide.is-active")?.classList.contains("is-playing")), 8000)
        await tapSel("[data-prev]")
        const landed = await idx()
        const meter = waitFor(() => page.evaluate(() => !!document.querySelector(".sl-slide.is-counting")), 9000)
        const moved = await waitFor(async () => (await idx()) !== landed, 4000 + 9000 + 3000)
        const sawMeter = await meter
        if (moved < 0) fail(`${label}: after Previous ${c.name} the show stayed on step ${landed + 1} (autoplay did not come back)`)
        else if (sawMeter < 0) fail(`${label}: after Previous ${c.name} the show moved on, but no meter showed the countdown`)
        else ok(`${label}: after Previous ${c.name} autoplay came back by itself (moved on after ${(moved / 1000).toFixed(1)} s, meter seen)`)
      }
    }
  } catch (e) {
    fail(`${label}: ${String(e).slice(0, 200)}`)
  }
  if (errors.length) fail(`${label}: page errors: ${errors.slice(0, 3).join(" | ")}`)
  await browser.close()
}

await run("webkit")
if (!quick) await run("chromium")
console.log(fails.length ? `\n${fails.length} check(s) failed` : "\nslideshow: all checks passed")
process.exit(fails.length ? 1 : 0)
