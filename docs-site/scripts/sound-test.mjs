// The landing page's sounds (cuelume, docs-site/docs/_components/sound.ts), in real browsers: WebKit as an iPhone 15
// and Chromium.
//   node docs-site/scripts/sound-test.mjs [url]          (default: the live site; PLAYWRIGHT_DIR as for slideshow-test)
// What a visitor hears is counted where the browser makes it: every AudioContext made and every sound source started
// (an init script wraps them before the page runs). Checks, in each browser:
//  1. nothing is fetched or made before the visitor touches anything, while the show plays by itself
//  2. a copy is answered with a sound (the module is fetched on that first press, and only then)
//  3. the show's own sounds (keystrokes) stay silent while it plays by itself, until the visitor uses one of its controls;
//     then a step makes a sound, and typing does too
//  4. the speaker button: aria-pressed, off is silent, and the choice survives a reload
//  5. no page errors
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
  w.__snd = { contexts: 0, starts: 0 }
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
  page.on("request", (r) => r.url().includes("/static/vendor/cuelume") && fetched.push(r.url()))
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

    // 4. the speaker: off is silent and remembered
    await spk.click()
    check((await spk.getAttribute("aria-pressed")) === "false", `${L}: the speaker button turns sound off (aria-pressed=false)`)
    check((await page.evaluate(() => localStorage.getItem("crabploy.sound"))) === "off", `${L}: the choice is stored`)
    await page.reload({ waitUntil: "networkidle" })
    await until(() => document.querySelectorAll("[data-dot]").length >= 3)
    check((await spk.getAttribute("aria-pressed")) === "false", `${L}: sound is still off after a reload`)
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

    // 5. no page errors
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
