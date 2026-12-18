// The landing page's "Built for agents" terminal (docs-site/docs/_components/agent-demo.tsx), in WebKit as an iPhone 15
// and Chromium.
//   node docs-site/scripts/agent-test.mjs [url]          (default: the live site; PLAYWRIGHT_DIR as for slideshow-test)
// Checks, in each browser:
//  1. before it is on screen nothing plays: the window is empty, and screen readers get the whole transcript instead
//  2. on screen, the agent types a command, Crabploy's answer appears, and the agent hops to its next task
//  3. the block never changes height while it plays (nothing on the page moves)
//  4. scrolled away, it holds still (it carries on when it comes back)
//  5. with reduced motion: the finished run, readable and scrollable, with the agent standing still
//  6. no page errors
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

const SEL = "[data-agent-demo]"
const state = (page) =>
  page.evaluate((sel) => {
    const el = document.querySelector(sel)
    const scr = el.querySelector("[data-screen]")
    const agent = el.querySelector("[data-agent]")
    return {
      live: el.classList.contains("is-live"),
      paused: el.hasAttribute("data-paused"),
      hidden: scr.getAttribute("aria-hidden"),
      lines: scr.querySelectorAll(".ag-l").length,
      chars: scr.textContent.length,
      cmds: [...scr.querySelectorAll(".ag-l--cmd")].map((d) => d.textContent),
      transcript: el.querySelector("[data-transcript]")?.textContent ?? null,
      height: el.getBoundingClientRect().height,
      agentX: new DOMMatrix(getComputedStyle(agent).transform === "none" ? undefined : getComputedStyle(agent).transform).m41,
      agentAnims: agent.getAnimations({ subtree: true }).length,
    }
  }, SEL)

async function run(kind) {
  let browser
  try {
    browser = kind === "webkit" ? await pw.webkit.launch() : await pw.chromium.launch()
  } catch (e) {
    console.warn(`skip ${kind}: the browser is not installed here (${String(e).split("\n")[0].slice(0, 90)})`)
    return
  }
  const device = kind === "webkit" ? pw.devices["iPhone 15"] : pw.devices["Pixel 7"]
  const L = kind
  try {
    // --- with motion
    {
      const ctx = await browser.newContext({ ...device })
      const page = await ctx.newPage()
      const errors = []
      page.on("pageerror", (e) => errors.push(String(e).slice(0, 160)))
      await page.goto(base, { waitUntil: "networkidle" })
      await page.waitForFunction((sel) => document.querySelector(sel)?.classList.contains("is-live"), SEL, { timeout: 10000 })

      // 1. not on screen yet: nothing plays, the transcript is there for screen readers
      // an observation window: what is checked is that nothing starts during it
      await page.waitForTimeout(1500)
      let s = await state(page)
      check(s.lines === 0 && s.paused, `${L}: off screen the window is empty and holds still`)
      check(s.hidden === "true" && (s.transcript ?? "").includes("crabploy deploy") && s.transcript.includes("crabploy preview extend"), `${L}: the animation is hidden from screen readers and the whole transcript is given to them instead`)

      // 2. on screen: it types a command, the answer comes, the agent moves on to the next task
      await page.evaluate((sel) => document.querySelector(sel).scrollIntoView({ block: "center" }), SEL)
      const h0 = (await state(page)).height
      const heights = new Set([Math.round(h0)])
      const sample = async () => heights.add(Math.round((await state(page)).height))
      await page.waitForFunction((sel) => [...document.querySelectorAll(`${sel} .ag-l--cmd`)].some((d) => d.textContent === "$ crabploy ls"), SEL, { timeout: 15000 })
      ok(`${L}: the agent types its first command`)
      await sample()
      await page.waitForFunction((sel) => document.querySelector(`${sel} .ag-l--out`)?.textContent.startsWith("NAME"), SEL, { timeout: 15000 })
      ok(`${L}: Crabploy's answer appears`)
      await sample()
      const x0 = (await state(page)).agentX
      await page.waitForFunction((sel) => !!document.querySelector(`${sel} .ag-l--ok`), SEL, { timeout: 30000 })
      s = await state(page)
      check(s.cmds.includes("$ crabploy deploy"), `${L}: it deploys, through to the "done: ... live" line`)
      check(s.agentX !== x0, `${L}: the agent hopped to its next task (x ${Math.round(x0)} -> ${Math.round(s.agentX)})`)
      await sample()

      // 3. no layout shift
      check(heights.size === 1, `${L}: the block kept one height while it played (${[...heights].join(", ")} px)`)

      // 4. scrolled away it holds still; back on screen it carries on
      await page.evaluate(() => window.scrollTo(0, 0))
      await page.waitForFunction((sel) => document.querySelector(sel).hasAttribute("data-paused"), SEL, { timeout: 5000 })
      const held = (await state(page)).chars
      // an observation window: what is checked is that nothing happens during it
      await page.waitForTimeout(1500)
      check((await state(page)).chars === held, `${L}: scrolled away, it holds still`)
      await page.evaluate((sel) => document.querySelector(sel).scrollIntoView({ block: "center" }), SEL)
      await page.waitForFunction(([sel, n]) => document.querySelector(`${sel} [data-screen]`).textContent.length > n, [SEL, held], { timeout: 15000 })
      ok(`${L}: back on screen, it carries on`)

      check(errors.length === 0, `${L}: no page errors${errors.length ? ": " + errors.join(" | ") : ""}`)
      await ctx.close()
    }

    // --- 5. reduced motion
    {
      const ctx = await browser.newContext({ ...device, reducedMotion: "reduce" })
      const page = await ctx.newPage()
      await page.goto(base, { waitUntil: "networkidle" })
      await page.evaluate((sel) => document.querySelector(sel).scrollIntoView({ block: "center" }), SEL)
      await page.waitForFunction(() => document.querySelectorAll("[data-dot]").length >= 3) // the page has hydrated
      const s = await state(page)
      check(!s.live && s.hidden === null && s.cmds.length >= 6 && s.cmds.includes("$ crabploy preview extend shop pr-7 --for 7d"), `${L} (reduced motion): the finished run is shown, readable (${s.lines} lines, ${s.cmds.length} commands)`)
      check(s.transcript === null, `${L} (reduced motion): no second copy for screen readers (the window itself is readable)`)
      check(s.agentAnims === 0, `${L} (reduced motion): the agent stands still`)
      const scrolls = await page.evaluate((sel) => {
        const scr = document.querySelector(`${sel} [data-screen]`)
        return scr.scrollHeight > scr.clientHeight && getComputedStyle(scr).overflowY === "auto" && scr.tabIndex === 0
      }, SEL)
      check(scrolls, `${L} (reduced motion): the window scrolls, and can be reached and scrolled with the keyboard`)
      await ctx.close()
    }
  } catch (e) {
    fail(`${L}: ${String(e).split("\n")[0]}`)
  } finally {
    await browser.close()
  }
}

for (const k of ["webkit", "chromium"]) await run(k)
console.log(fails.length ? `\n${fails.length} failed` : "\nall passed")
process.exit(fails.length ? 1 : 0)
