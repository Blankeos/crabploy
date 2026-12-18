// The landing page's sounds (cuelume, docs-site/docs/_components/sound.ts), in real browsers: WebKit as an iPhone 15
// and Chromium.
//   node docs-site/scripts/sound-test.mjs [url]          (default: the live site; PLAYWRIGHT_DIR as for slideshow-test)
// What a visitor hears is counted where the browser makes it: every AudioContext made and every sound source started
// (an init script wraps them before the page runs). Checks, in each browser:
//  1. nothing is fetched or made before the visitor touches anything, while the show plays by itself
//  2. a copy is answered with a sound (the module is fetched on that first press, and only then)
//  3. the show's own sounds (keystrokes) stay silent while it plays by itself, until the visitor uses one of its controls;
//     then a step makes a sound, and typing does too
//  4. terminal output once the visitor opted in: a light tick per line, never closer than 90 ms nor more than 4 in
//     700 ms (a burst streams, it does not rattle); a warm note for a success line and a mallet fifth for a warning (in
//     the agent demo); and the "tun tununun" motif, four rising notes, when "Deployed" pops in on the live step
//  5. the speaker button: aria-pressed, off is silent, and the choice survives a reload
//  6. no page errors
// Which cue the page asked cuelume for is recorded by serving the page a thin wrapper of the real module (the page
// itself is unchanged); the motif is recognised by the notes its oscillators start.
import { createRequire } from "node:module"
import { existsSync } from "node:fs"
import { join } from "node:path"

const args = process.argv.slice(2)
const base = (args.find((a) => /^https?:/.test(a)) ?? "https://crabploy.carloantonioct.workers.dev/").replace(/\/?$/, "/")
const fails = []
const fail = (m) => (fails.push(m), console.error("FAIL " + m))
const ok = (m) => console.log("ok   " + m)
const check = (cond, m) => (cond ? ok(m) : fail(m))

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

// Runs in the page before its own scripts: counts audio contexts and started sources.
const PROBE = () => {
  const w = window
  w.__snd = { contexts: 0, starts: 0, notes: [] }
  for (const name of ["AudioContext", "webkitAudioContext"]) {
    const C = w[name]
    if (typeof C !== "function") continue
    w[name] = class extends C {
      constructor(...a) {
        super(...a)
        w.__snd.contexts++
      }
    }
  }
  for (const name of ["AudioScheduledSourceNode", "OscillatorNode", "AudioBufferSourceNode", "ConstantSourceNode"]) {
    const P = w[name]?.prototype
    if (!P || !Object.prototype.hasOwnProperty.call(P, "start")) continue
    const start = P.start
    P.start = function (...a) {
      w.__snd.starts++
      if (w.OscillatorNode && this instanceof w.OscillatorNode) w.__snd.notes.push(Math.round(this.frequency.value * 100) / 100)
      return start.apply(this, a)
    }
  }
}

async function run(kind) {
  let browser
  try {
    browser = kind === "webkit" ? await pw.webkit.launch() : await pw.chromium.launch()
  } catch (e) {
    console.warn(`skip ${kind}: the browser is not installed here (${String(e).split("\n")[0].slice(0, 90)})`)
    return
  }
  const ctx = await browser.newContext(kind === "webkit" ? { ...pw.devices["iPhone 15"] } : { ...pw.devices["Pixel 7"] })
  await ctx.addInitScript(PROBE)
  const page = await ctx.newPage()
  const errors = []
  page.on("pageerror", (e) => errors.push(String(e).slice(0, 160)))
  const fetched = []
  page.on("request", (r) => r.url().includes("/static/vendor/cuelume") && !r.url().includes("?real") && fetched.push(r.url()))
  // the real module, wrapped so the test can see which cue was asked for
  await page.route((u) => u.pathname.endsWith("/static/vendor/cuelume-0.2.10.js") && !u.search, (route) =>
    route.fulfill({
      contentType: "text/javascript",
      body: `import * as real from "${new URL(route.request().url()).pathname}?real"
export const setEnabled = real.setEnabled, setVolume = real.setVolume, unlock = real.unlock
export function play(name, o) { (window.__cues ||= []).push({ name, volume: o?.volume, t: performance.now() }); return real.play(name, o) }`,
    }),
  )
  const cues = () => page.evaluate(() => window.__cues ?? [])
  const isTick = (c) => c.name === "select" && c.volume === 0.18
  const snd = () => page.evaluate(() => ({ ...window.__snd }))
  const until = (fn, arg, ms = 15000) => page.waitForFunction(fn, arg, { timeout: ms })
  /** The text typed so far in the active step (it grows while the show types). */
  const typedLen = () => page.evaluate(() => [...document.querySelectorAll(".sl-slide.is-active [data-t]")].reduce((n, e) => n + (e.textContent ?? "").length, 0))
  const typedMore = async (n) => {
    const from = await typedLen()
    await until(
      ([sel, want]) => [...document.querySelectorAll(sel)].reduce((k, e) => k + (e.textContent ?? "").length, 0) >= want,
      [".sl-slide.is-active [data-t]", from + n],
    )
  }
  const L = kind
  try {
    await page.goto(base, { waitUntil: "networkidle" })
    await until(() => document.querySelectorAll("[data-dot]").length >= 3)

    // 1. the show plays by itself (scrolled into view, no touch): silent, nothing fetched
    await page.evaluate(() => document.querySelector("#how-it-works .sl-box").scrollIntoView({ block: "center" }))
    await typedMore(6)
    let s = await snd()
    check(s.contexts === 0 && s.starts === 0 && fetched.length === 0, `${L}: the show typing by itself makes no sound and loads nothing (${s.contexts} contexts, ${s.starts} starts, ${fetched.length} fetches)`)

    // the speaker starts on (pressed), the default
    const spk = page.locator("[data-spk]")
    check((await spk.getAttribute("aria-pressed")) === "true", `${L}: the speaker button starts pressed (sound on)`)

    // 2. a copy is answered with a sound
    await page.locator(".cp-copy").first().click()
    await until(() => window.__snd.starts > 0)
    s = await snd()
    check(fetched.length === 1, `${L}: the sound module is fetched once, on the first press (${fetched.length})`)
    ok(`${L}: copying makes a sound (${s.starts} sources started)`)

    // 3. the show's own keystrokes stay silent until the visitor uses the show
    await page.evaluate(() => document.querySelector("#how-it-works .sl-box").scrollIntoView({ block: "center" }))
    const before = (await snd()).starts
    await typedMore(8)
    check((await snd()).starts === before, `${L}: the show typing by itself stays silent after a copy (the demo has not been used)`)
    await page.locator("[data-next]").click()
    await until((n) => window.__snd.starts > n, before)
    const afterStep = (await snd()).starts
    ok(`${L}: a step taken by the visitor makes a sound`)
    // a mouse resting on the show holds its autoplay: move it away, as a visitor reading on would
    await page.mouse.move(2, 2)
    // the next steps type on their own now; their keystrokes are heard (a step that only shows output has no typing:
    // keep going until one types)
    await until(
      ([n, sel]) => window.__snd.starts > n + 2 && [...document.querySelectorAll(sel)].some((e) => (e.textContent ?? "").length > 0),
      [afterStep, ".sl-slide.is-active [data-t]"],
      30000,
    )
    ok(`${L}: after that the show's own typing is heard`)

    // 4. output lines: ticks (throttled), a note for success, the motif when the deploy lands
    await until(() => (window.__cues ?? []).some((c) => c.name === "select" && c.volume === 0.18), null, 30000)
    ok(`${L}: output lines tick as they print`)
    await until(() => (window.__cues ?? []).some((c) => c.name === "ready"), null, 40000)
    ok(`${L}: a success line plays its warm note`)
    const motif = [523.25, 659.25, 783.99, 1046.5]
    const hasMotif = () =>
      page.evaluate((m) => {
        const n = window.__snd.notes
        let k = 0
        for (const f of n) if (f === m[k] && ++k === m.length) return true
        return false
      }, motif)
    await page.locator("[data-dot]").nth(6).click() // step 7: the live site, where "Deployed" pops in
    await page.mouse.move(2, 2)
    await until(() => document.querySelector(".sl-toast")?.classList.contains("is-in"), null, 15000)
    await until((m) => {
      const n = window.__snd.notes
      let k = 0
      for (const f of n) if (f === m[k] && ++k === m.length) return true
      return false
    }, motif, 5000)
    check(await hasMotif(), `${L}: "Deployed" plays the rising four-note motif`)
    // the agent demo's warning line
    await page.evaluate(() => document.querySelector("[data-agent-demo]").scrollIntoView({ block: "center" }))
    await until(() => (window.__cues ?? []).some((c) => c.name === "warning"), null, 60000)
    ok(`${L}: a warning line plays its own cue (the agent demo's missing env)`)
    const t = (await cues()).filter(isTick).map((c) => c.t)
    let worst = 0
    let closest = Infinity
    for (let i = 0; i < t.length; i++) {
      worst = Math.max(worst, t.filter((x) => x >= t[i] && x - t[i] < 700).length)
      if (i) closest = Math.min(closest, t[i] - t[i - 1])
    }
    check(t.length >= 4 && worst <= 4 && closest >= 89, `${L}: bursts of output stream rather than rattle (${t.length} ticks, at most ${worst} in 700 ms, closest ${Math.round(closest)} ms apart)`)

    // 5. the speaker: off is silent and remembered
    await spk.click()
    check((await spk.getAttribute("aria-pressed")) === "false", `${L}: the speaker button turns sound off (aria-pressed=false)`)
    check((await page.evaluate(() => localStorage.getItem("crabploy.sound"))) === "off", `${L}: the choice is stored`)
    await page.reload({ waitUntil: "networkidle" })
    await until(() => document.querySelectorAll("[data-dot]").length >= 3)
    // the served HTML says "on"; the page reads the stored choice when it starts up
    const kept = await until(() => document.querySelector("[data-spk]")?.getAttribute("aria-pressed") === "false", null, 8000).then(() => true, () => false)
    check(kept, `${L}: sound is still off after a reload`)
    await page.locator(".cp-copy").first().click()
    await page.locator("[data-next]").click()
    await until(() => document.querySelector(".cp-copy")?.getAttribute("data-state") === "done")
    s = await snd()
    check(s.starts === 0, `${L}: with sound off, a copy and a step are silent (${s.starts} starts)`)
    await spk.focus()
    await page.keyboard.press("Enter")
    check((await spk.getAttribute("aria-pressed")) === "true", `${L}: the speaker button works from the keyboard`)
    await until(() => window.__snd.starts > 0)
    ok(`${L}: turning sound on answers with a sound`)

    // 6. no page errors
    check(errors.length === 0, `${L}: no page errors${errors.length ? ": " + errors.join(" | ") : ""}`)
  } catch (e) {
    fail(`${L}: ${String(e).split("\n")[0]}`)
  } finally {
    await browser.close()
  }
}

for (const k of ["webkit", "chromium"]) await run(k)
console.log(fails.length ? `\n${fails.length} failed` : "\nall passed")
process.exit(fails.length ? 1 : 0)
