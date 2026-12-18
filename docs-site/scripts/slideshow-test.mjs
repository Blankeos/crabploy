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
//  6. the pause button holds the show exactly where it is (mid-typing: the text does not grow; during a rest: the meter
//     stays frozen and the show does not move on) and play carries on from that point (no restart); a control used while
//     paused shows its step finished and the show stays paused; scrolling away and back keeps it paused; K toggles it
//  7. "Deployed" on the live step (7) is a beat of its own: it is hidden while the step arrives and pops in only once
//     the step's entry animations have finished, whether the step is reached by Next from step 6 (the window opens),
//     by its number, by Previous from step 8 (a pan back) or by a swipe; with reduced motion it is simply there
// --quick: only checks 1, 2, 3 and a short pause/play (6, mid-typing) in WebKit (what the deploy smoke test runs).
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
    await page.waitForFunction(() => document.querySelectorAll("[data-dot]").length >= 3, null, { timeout: 8000 })
    // two animation frames: the page has laid out and painted after a change
    const settled = () => page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))))

    // 1. the idle terminal shows its prompt
    {
      const s = await state(page)
      if (s.followed && s.inBox < 1) fail(`${label}: the idle terminal shows nothing (its prompt row is scrolled out of the box)`)
      else ok(`${label}: the idle terminal shows its prompt`)
      await page.setViewportSize({ width: 390, height: 700 })
      await settled()
      const s2 = await state(page)
      if (s2.followed && s2.inBox < 1) fail(`${label}: a resize leaves the idle terminal empty`)
      else ok(`${label}: a resize keeps the idle terminal's prompt`)
      await page.setViewportSize(kind === "webkit" ? { width: 393, height: 659 } : { width: 412, height: 839 })
    }

    // 2. scrolling past the show, with the window resizing like a phone's address bar
    await page.evaluate(() => window.scrollTo(0, document.querySelector("#how-it-works").offsetTop - 500))
    await settled()
    let empty = 0, flat = 0, looks = 0, inView = 0
    const steps = quick ? 60 : 90
    for (let i = 0; i < steps; i++) {
      const down = (i % 40) < 20
      await page.evaluate((d) => window.scrollBy(0, d), down ? 34 : -34)
      if (i % 6 === 3) await page.setViewportSize({ width: 390, height: i % 12 === 3 ? 664 : 750 })
      // the sampling rhythm of a scroll gesture: on purpose, not a wait for something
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

    // 6. pause / play
    {
      const tapSel = async (sel) => {
        const b = await (await page.$(sel)).boundingBox()
        const x = b.x + b.width / 2, y = b.y + b.height / 2
        if (kind === "webkit") await page.touchscreen.tap(x, y)
        else await page.touchscreen.tap(x, y).catch(() => page.mouse.click(x, y))
      }
      const ppState = () => page.evaluate(() => document.querySelector("[data-pp]")?.dataset.state ?? "missing")
      // the text the active step has shown so far (typed characters and revealed rows)
      const shown = () =>
        page.evaluate(() => {
          const act = document.querySelector(".sl-slide.is-active")
          let n = 0
          for (const e of act.querySelectorAll("[data-t],[data-o]")) {
            if (e.dataset.t !== undefined) n += e.textContent.length
            else if (!e.classList.contains("is-hid")) n += 1000
          }
          return n
        })
      // A fresh page, so the first step types from its very beginning.
      await page.goto(base, { waitUntil: "networkidle" })
      await page.evaluate(() => document.querySelector("#how-it-works .sl-box").scrollIntoView({ block: "center" }))
      if ((await ppState()) === "missing") throw new Error("no pause button")
      // mid-typing
      const typing = await waitFor(async () => (await shown()) > 30 && (await page.evaluate(() => !!document.querySelector(".sl-slide.is-active.is-playing"))), 15000)
      if (typing < 0) throw new Error("the first step did not start typing")
      await tapSel("[data-pp]")
      const atPause = await shown()
      const hold = quick ? 1500 : 3000
      await page.waitForTimeout(hold) // intentional: the time the show must stay held
      const afterHold = await shown()
      // what the button shows (not just its attribute): the play icon, fully in (the pause must not freeze its own icon change)
      const iconIn = await page.evaluate(() => +getComputedStyle(document.querySelector('[data-pp] [data-i="play"]')).opacity)
      if ((await ppState()) !== "play") fail(`${label}: after pressing pause the button does not offer play`)
      else if (iconIn < 0.95) fail(`${label}: paused, but the button still shows the pause icon (play icon opacity ${iconIn})`)
      else if (afterHold !== atPause) fail(`${label}: paused mid-typing, but the text kept growing (${atPause} -> ${afterHold})`)
      else ok(`${label}: pause held the typing where it was for ${hold / 1000} s`)
      await tapSel("[data-pp]")
      let dropped = false
      const grew = await waitFor(async () => {
        const n = await shown()
        if (n < atPause) dropped = true
        return n > atPause
      }, 5000)
      if (dropped) fail(`${label}: play restarted the step instead of carrying on`)
      else if (grew < 0) fail(`${label}: play did not carry on typing within 5 s`)
      else ok(`${label}: play carried on from the same point (${(grew / 1000).toFixed(1)} s)`)

      if (!quick) {
        // during a rest: the meter freezes and the show does not move on
        const counting = await waitFor(() => page.evaluate(() => !!document.querySelector(".sl-slide.is-counting")), 40000)
        if (counting < 0) fail(`${label}: no rest (meter) to pause during`)
        else {
          await page.waitForTimeout(300) // let the meter fill a little, so a frozen meter is visible
          const at = await idx()
          await tapSel("[data-pp]")
          const fill = () => page.evaluate(() => +new DOMMatrix(getComputedStyle(document.querySelector(".sl-slide.is-active .sl-frame .sl-meter")).transform).a.toFixed(3))
          await page.waitForTimeout(200) // a style read right after the tap shows the last painted frame, not the held one
          const f1 = await fill()
          await page.waitForTimeout(3000) // intentional: longer than any rest
          const f2 = await fill()
          if ((await idx()) !== at) fail(`${label}: paused during a rest, but the show moved on`)
          else if (f1 !== f2 || f1 <= 0 || f1 >= 1) fail(`${label}: paused during a rest, but the meter was not frozen part-way (${f1} -> ${f2})`)
          else ok(`${label}: paused during a rest: the meter froze at ${f1} and the show stayed`)
          await tapSel("[data-pp]")
          const on = await waitFor(async () => (await idx()) !== at, 5000)
          if (on < 0) fail(`${label}: after play the rest did not finish`)
          else ok(`${label}: play finished the rest and moved on (${(on / 1000).toFixed(1)} s)`)
        }

        // a control while paused: the step shows finished, and the show stays paused
        await tapSel("[data-pp]")
        const before = await idx()
        await tapSel("[data-next]")
        const landed = await idx()
        const fin = await page.evaluate(() => !document.querySelector(".sl-slide.is-active")?.classList.contains("is-playing"))
        const moved = await waitFor(async () => (await idx()) !== landed, 6000)
        if (landed === before) fail(`${label}: Next did nothing while paused`)
        else if (!fin) fail(`${label}: Next while paused showed the step still typing`)
        else if (moved >= 0 || (await ppState()) !== "play") fail(`${label}: after Next while paused the show did not stay paused`)
        else ok(`${label}: Next while paused showed step ${landed + 1} finished and stayed paused for 6 s`)

        // scrolling away and back keeps it paused
        await page.evaluate(() => window.scrollTo(0, 0))
        await waitFor(() => page.evaluate(() => document.querySelector("[data-stage]").getBoundingClientRect().top > innerHeight), 3000)
        await page.waitForTimeout(800) // intentional: past the 'gone' confirmation delay
        await page.evaluate(() => document.querySelector("#how-it-works .sl-box").scrollIntoView({ block: "center" }))
        const back = await idx()
        const resumed = await waitFor(async () => (await idx()) !== back, 6000)
        if (resumed >= 0 || (await ppState()) !== "play") fail(`${label}: scrolling away and back un-paused the show`)
        else ok(`${label}: scrolling away and back kept the show paused`)

        // the keyboard: K plays and pauses
        await page.focus("[data-next]")
        await page.keyboard.press("k")
        const s1 = await ppState()
        await page.keyboard.press("k")
        const s2 = await ppState()
        if (s1 !== "pause" || s2 !== "play") fail(`${label}: K did not toggle pause/play (${s1}, ${s2})`)
        else ok(`${label}: K toggles pause and play`)

        // 7. "Deployed" waits for the live step to arrive
        if ((await ppState()) === "play") await tapSel("[data-pp]") // playing again: a paused show shows steps finished at once
        const LIVE = 6
        /** Watches every frame until the toast pops in: was it ever visible while the step was still arriving, and was
         *  anything of the step still arriving when it popped in? */
        const watchToast = () =>
          page.evaluate(() => {
            const live = document.querySelector('[data-slide="live"]')
            const t = live.querySelector(".sl-toast")
            const running = () =>
              live.getAnimations({ subtree: true }).filter((a) => a.playState === "running" && a.effect?.target && !t.contains(a.effect.target) && !a.effect.target.closest(".sl-meter") && a.effect.getTiming().iterations !== Infinity)
            const arriving = () => running().length
            const w = (window.__toast = { early: 0, atPop: -1 })
            const tick = () => {
              if (t.classList.contains("is-in")) {
                w.atPop = arriving()
                w.what = running().map((a) => `${a.effect.target.tagName}.${a.effect.target.getAttribute("class")}:${a.animationName ?? "script"}`)
                return
              }
              if (live.classList.contains("is-active") && getComputedStyle(t).visibility !== "hidden" && arriving() > 0) w.early++
              requestAnimationFrame(tick)
            }
            requestAnimationFrame(tick)
          })
        const toastResult = async (how) => {
          const popped = await waitFor(() => page.evaluate(() => window.__toast.atPop >= 0), 15000)
          const r = await page.evaluate(() => window.__toast)
          if (popped < 0) fail(`${label}: ${how}: "Deployed" never popped in`)
          else if (r.early || r.atPop) fail(`${label}: ${how}: "Deployed" showed while step 7 was still arriving (${r.early} frames early, ${r.atPop} animations running when it popped: ${(r.what ?? []).join(", ")})`)
          else ok(`${label}: ${how}: "Deployed" popped in after step 7 had arrived`)
        }
        const dot = (i) => `.sl-steps li:nth-child(${i + 1}) [data-dot]`
        /** Go to a step and let it settle (step 7 not showing, nothing moving), so the watch starts from rest. */
        const restOn = async (i) => {
          await tapSel(dot(i))
          const settled = await waitFor(
            () =>
              page.evaluate(
                (want) =>
                  document.querySelectorAll(".sl-slide.is-active").length === 1 &&
                  document.querySelector(".sl-slide.is-active").dataset.slide === want &&
                  document
                    .querySelector("[data-stage]")
                    .getAnimations({ subtree: true })
                    .filter((a) => a.playState === "running" && a.effect?.target && !a.effect.target.closest(".sl-meter") && a.effect.getTiming().iterations !== Infinity).length === 0,
                ["server", "laptop", "clone", "enter", "config", "deploy", "live", "preview", "done"][i],
              ),
            8000,
          )
          if (settled < 0) fail(`${label}: step ${i + 1} did not settle`)
        }
        // by its number, from step 2
        await restOn(1)
        await watchToast()
        await tapSel(dot(LIVE))
        await toastResult("by its number")
        // Next from step 6: the window opens over the terminal
        await restOn(LIVE - 1)
        await watchToast()
        await tapSel("[data-next]")
        await toastResult("Next from step 6")
        // Previous from step 8: a pan back
        await restOn(LIVE + 1)
        await watchToast()
        await tapSel("[data-prev]")
        await toastResult("Previous from step 8")
        // a swipe from step 6
        await restOn(LIVE - 1)
        await watchToast()
        {
          const b = await (await page.$("[data-stage]")).boundingBox()
          const y = b.y + b.height / 2
          await page.mouse.move(b.x + b.width * 0.8, y)
          await page.mouse.down()
          await page.mouse.move(b.x + b.width * 0.2, y, { steps: 6 })
          await page.mouse.up()
        }
        await toastResult("a swipe from step 6")
      }
    }
  } catch (e) {
    fail(`${label}: ${String(e).slice(0, 200)}`)
  }
  if (errors.length) fail(`${label}: page errors: ${errors.slice(0, 3).join(" | ")}`)
  await browser.close()
}

/** 7, with reduced motion: on step 7 "Deployed" is there at once, still. */
async function reducedToast(kind) {
  let browser
  try {
    browser = kind === "webkit" ? await pw.webkit.launch() : await pw.chromium.launch()
  } catch {
    return
  }
  const ctx = await browser.newContext({ ...(kind === "webkit" ? pw.devices["iPhone 15"] : pw.devices["Pixel 7"]), reducedMotion: "reduce" })
  const page = await ctx.newPage()
  try {
    await page.goto(base, { waitUntil: "networkidle" })
    await page.waitForFunction(() => document.querySelectorAll("[data-dot]").length >= 3, null, { timeout: 8000 })
    await page.evaluate(() => document.querySelector("#how-it-works .sl-box").scrollIntoView({ block: "center" }))
    // started up: with reduced motion the show waits for Play (the served HTML shows Pause)
    await page.waitForFunction(() => document.querySelector("[data-pp]")?.dataset.state === "play", null, { timeout: 8000 })
    await page.locator(".sl-steps li:nth-child(7) [data-dot]").click()
    await page.waitForFunction(() => document.querySelector('[data-slide="live"]').classList.contains("is-active"), null, { timeout: 5000 })
    const r = await page.evaluate(() => {
      const t = document.querySelector('[data-slide="live"] .sl-toast')
      return { visible: getComputedStyle(t).visibility !== "hidden", anims: t.getAnimations({ subtree: true }).length }
    })
    if (!r.visible || r.anims) fail(`${kind} (reduced motion): "Deployed" was not simply there on step 7 (${JSON.stringify(r)})`)
    else ok(`${kind} (reduced motion): "Deployed" is there at once on step 7, still`)
  } catch (e) {
    fail(`${kind} (reduced motion): ${String(e).slice(0, 200)}`)
  }
  await browser.close()
}

await run("webkit")
if (!quick) await run("chromium")
if (!quick) for (const k of ["webkit", "chromium"]) await reducedToast(k)
console.log(fails.length ? `\n${fails.length} check(s) failed` : "\nslideshow: all checks passed")
process.exit(fails.length ? 1 : 0)
