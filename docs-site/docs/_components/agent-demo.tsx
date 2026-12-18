import { For, onMount } from "solid-js"
import { typingGaps } from "./hero-slides"
import { demoCue, demoLine, demoMotif } from "./sound"

/**
 * "Built for agents": a terminal where a little agent (the pixel crab wearing a headset) runs Crabploy. It types real
 * commands, the CLI answers with its real output lines (see crates/crabploy/src/output.rs, envs.rs, ls.rs), and the
 * whole run loops. The agent hops along the top edge of the window to each new task and bobs while it types.
 *
 * - The server's HTML has the whole run, finished: that is what shows without JavaScript and with reduced motion (the
 *   window then scrolls, and the crab sits still).
 * - With motion, the window is a fixed height (nothing on the page moves), the animation is aria-hidden and a hidden
 *   copy of the same transcript is there for screen readers.
 * - It starts when about half of it is on screen, and stops (keeping its place) when it scrolls away or the tab is hidden.
 * - Keystrokes, output lines and the "live" line (the done motif) make a quiet sound only once the visitor has turned
 *   sound on or used the show above (the same rule as the show's own sounds, in sound.ts).
 */

type Kind = "note" | "cmd" | "mode" | "step" | "out" | "ok" | "warn"
type Line = { k: Kind; t: string; wait?: number }

/** The run, task by task. Output lines are the CLI's own wording. */
export const RUN: Line[][] = [
  [
    { k: "note", t: "# what is live?" },
    { k: "cmd", t: "crabploy ls" },
    { k: "out", t: "NAME     STATE    URL            DEPLOYED" },
    { k: "out", t: "shop     running  shop.dev       2h ago" },
    { k: "out", t: "  └ pr-7 running  pr-7.shop.dev  1d ago" },
  ],
  [
    { k: "note", t: "# ship the checkout fix" },
    { k: "cmd", t: "crabploy deploy" },
    { k: "mode", t: "▸ Build: on the server" },
    { k: "step", t: "-> building the image on the server", wait: 300 },
    { k: "step", t: "-> built the image", wait: 900 },
    { k: "step", t: "-> started the new version", wait: 350 },
    { k: "step", t: "-> waiting for the health check (try 1)", wait: 300 },
    { k: "step", t: "-> healthy", wait: 600 },
    { k: "step", t: "-> traffic switched to the new version", wait: 300 },
    { k: "ok", t: "done: shop is live at https://shop.dev (deploy d_7f3a)", wait: 250 },
  ],
  [
    { k: "note", t: "# all quiet since?" },
    { k: "cmd", t: "crabploy logs shop --lines 3" },
    { k: "out", t: "listening on :3000" },
    { k: "out", t: "GET /cart 200 12ms" },
    { k: "out", t: "POST /checkout 200 41ms" },
  ],
  [
    { k: "note", t: "# does it have every env it needs?" },
    { k: "cmd", t: "crabploy env ls shop" },
    { k: "warn", t: "missing: STRIPE_KEY is required by .env.schema, with no value for production. `crabploy env set STRIPE_KEY=... --target production` adds it." },
    { k: "cmd", t: "crabploy env set STRIPE_KEY=$STRIPE_KEY --target production" },
    { k: "out", t: "Set STRIPE_KEY." },
    { k: "out", t: "restart needed: shop still runs with the old values. `crabploy restart shop` applies them without a rebuild." },
    { k: "cmd", t: "crabploy restart shop" },
    { k: "step", t: "-> healthy", wait: 700 },
    { k: "step", t: "-> traffic switched to the new version", wait: 300 },
  ],
  [
    { k: "note", t: "# keep the PR preview for the review" },
    { k: "cmd", t: "crabploy preview extend shop pr-7 --for 7d" },
    { k: "ok", t: "Preview pr-7 of shop now expires 2026-12-25T09:00:00Z (in 7d)." },
  ],
]

/** Where the crab stands on the top edge for each task, as a share of the window's width. */
const SPOTS = [0.06, 0.62, 0.3, 0.74, 0.44]

const lineText = (l: Line) => (l.k === "cmd" ? `$ ${l.t}` : l.t)

/** The agent: the official pixel crab (13 x 8) wearing a headset, on a 15 x 10 grid. */
const CRAB = [
  "...............",
  "...............",
  "...X.......X...",
  "..X.........X..",
  ".XX..X...X..XX.",
  ".X..XXXXXXX..X.",
  "...XXXXXXXXX...",
  "..XXXXXXXXXXX..",
  "...X.X...X.X...",
  "..X.X.....X.X..",
]
/** The headset: the band over the eyes, the ear cups, and the mic boom on the right. */
const HEADSET = [
  [4, 2], [5, 2], [6, 2], [7, 2], [8, 2], [9, 2], [10, 2],
  [3, 3], [11, 3],
  [3, 4], [11, 4],
  [3, 5], [11, 5],
  [12, 6],
]
const MIC: [number, number] = [13, 6]

function Agent() {
  const body = CRAB.flatMap((r, y) => r.split("").map((c, x) => (c === "X" ? [x, y] : null)).filter(Boolean) as number[][])
  const legsA = body.filter(([, y]) => y >= 8)
  const top = body.filter(([, y]) => y < 8)
  return (
    <span class="ag-agent" data-agent aria-hidden="true">
      <svg viewBox="0 0 15 10" shape-rendering="crispEdges">
        <g class="ag-body">
          <For each={top}>{([x, y]) => <rect x={x} y={y} width="1" height="1" />}</For>
        </g>
        <g class="ag-legs ag-legs--a">
          <For each={legsA}>{([x, y]) => <rect x={x} y={y} width="1" height="1" />}</For>
        </g>
        <g class="ag-legs ag-legs--b">
          {/* the other step: each leg one pixel over */}
          <For each={legsA}>{([x, y]) => <rect x={x + (x < 7 ? 1 : -1)} y={y} width="1" height="1" />}</For>
        </g>
        <g class="ag-set">
          <For each={HEADSET}>{([x, y]) => <rect x={x} y={y} width="1" height="1" />}</For>
        </g>
        <rect class="ag-mic" x={MIC[0]} y={MIC[1]} width="1" height="1" />
      </svg>
    </span>
  )
}

export function AgentDemo() {
  let root: HTMLElement | undefined

  onMount(() => {
    if (!root) return
    const el = root
    const screen = el.querySelector<HTMLElement>("[data-screen]")!
    const agent = el.querySelector<HTMLElement>("[data-agent]")!
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return // the finished run, scrollable, as served

    // From here on the window plays: fixed, aria-hidden, with the same transcript hidden for screen readers.
    const sr = document.createElement("div")
    sr.className = "cp-sr"
    sr.dataset.transcript = ""
    sr.textContent = RUN.flat().map(lineText).join("\n")
    el.appendChild(sr)
    screen.setAttribute("aria-hidden", "true")
    screen.removeAttribute("tabindex")
    screen.removeAttribute("aria-label")
    screen.removeAttribute("role")
    el.classList.add("is-live")
    screen.replaceChildren()

    // A clock that only runs while the window is on screen and the tab is visible.
    let running = false
    el.setAttribute("data-paused", "") // held until it is seen on screen
    let waiters: (() => void)[] = []
    const gate = () => (running ? Promise.resolve() : new Promise<void>((r) => waiters.push(r)))
    const setRunning = (on: boolean) => {
      running = on
      el.toggleAttribute("data-paused", !on)
      if (on) {
        const w = waiters
        waiters = []
        w.forEach((f) => f())
      }
    }
    const wait = async (ms: number) => {
      let left = ms
      while (left > 0) {
        await gate()
        const t0 = performance.now()
        await new Promise((r) => setTimeout(r, Math.min(left, 80)))
        left -= performance.now() - t0
      }
    }

    const row = (l: Line) => {
      const d = document.createElement("div")
      d.className = `ag-l ag-l--${l.k}`
      if (l.k === "cmd") {
        const p = document.createElement("span")
        p.className = "ag-p"
        p.textContent = "$ "
        d.append(p, document.createElement("span"))
      } else d.textContent = l.t
      screen.appendChild(d)
      screen.scrollTop = screen.scrollHeight
      return d
    }

    const hop = async (to: number) => {
      // the crab starts 0.9rem in from the left edge; keep the same margin on the right
      const w = el.getBoundingClientRect().width - agent.getBoundingClientRect().width - 2 * agent.offsetLeft
      const from = Number(agent.dataset.x ?? 0)
      const x = Math.round(Math.max(0, w) * to)
      agent.dataset.x = String(x)
      agent.classList.add("is-walk")
      const a = agent.animate(
        [
          { transform: `translateX(${from}px) translateY(0)` },
          { transform: `translateX(${(from + x) / 2}px) translateY(-14px)`, offset: 0.5 },
          { transform: `translateX(${x}px) translateY(0)` },
        ],
        { duration: 560, easing: "cubic-bezier(0.3, 0.7, 0.4, 1)", fill: "forwards" },
      )
      await a.finished.catch(() => undefined)
      agent.classList.remove("is-walk")
    }
    const cheer = () => {
      const x = agent.dataset.x ?? "0"
      agent.animate(
        [
          { transform: `translateX(${x}px) translateY(0)` },
          { transform: `translateX(${x}px) translateY(-9px)`, offset: 0.4 },
          { transform: `translateX(${x}px) translateY(0)` },
        ],
        { duration: 380, easing: "ease-out" },
      )
    }

    const type = async (target: HTMLElement, text: string) => {
      agent.classList.add("is-typing")
      const gaps = typingGaps(text, `agent:${text}`)
      for (let i = 1; i <= text.length; i++) {
        target.textContent = text.slice(0, i)
        demoCue("type", { key: text[i - 1] === " " ? "space" : "printable", volume: 0.3 })
        await wait(gaps[i - 1])
      }
      agent.classList.remove("is-typing")
      await wait(180)
      demoCue("type", { key: "enter", volume: 0.3 })
    }

    const play = async () => {
      for (;;) {
        for (const [i, task] of RUN.entries()) {
          await gate() // nothing starts while it is off screen
          await hop(SPOTS[i % SPOTS.length])
          await gate()
          for (const l of task) {
            if (l.k === "note") {
              row(l)
              await wait(420)
            } else if (l.k === "cmd") {
              const d = row(l)
              d.classList.add("is-typing")
              await type(d.lastElementChild as HTMLElement, l.t)
              d.classList.remove("is-typing")
              await wait(260)
            } else {
              await wait(l.wait ?? 110)
              row(l)
              if (l.k === "ok") {
                cheer()
                // a deploy that went live gets the done motif; other good news a warm note
                if (l.t.includes(" is live at ")) demoMotif("short")
                else demoLine("ok")
              } else demoLine(l.k === "warn" ? "warn" : "out")
            }
          }
          await wait(1300)
        }
        // the end of the run: a beat, a clear, and again from the top
        await wait(1600)
        el.classList.add("is-clearing")
        await wait(280)
        screen.replaceChildren()
        el.classList.remove("is-clearing")
        await wait(500)
      }
    }

    // Plays while at least about half of it is on screen and the tab is visible.
    let inView = false
    const sync = () => setRunning(inView && document.visibilityState === "visible")
    new IntersectionObserver(
      (es) => {
        inView = es.some((e) => e.isIntersecting && e.intersectionRatio >= 0.45)
        sync()
      },
      { threshold: [0, 0.45, 0.6] },
    ).observe(el)
    document.addEventListener("visibilitychange", sync)
    void play()
  })

  return (
    <figure class="cp-file ag" ref={root} data-agent-demo>
      <Agent />
      <figcaption>an agent runs Crabploy</figcaption>
      <div class="ag-screen" data-screen tabindex="0" role="region" aria-label="An agent's terminal: the commands it ran and what Crabploy answered">
        <For each={RUN.flat()}>
          {(l) => (
            <div class={`ag-l ag-l--${l.k}`}>
              {l.k === "cmd" ? (
                <>
                  <span class="ag-p">$ </span>
                  <span>{l.t}</span>
                </>
              ) : (
                l.t
              )}
            </div>
          )}
        </For>
      </div>
    </figure>
  )
}

export const agentCss = `
.ag { position: relative; overflow: visible; margin-top: 2.6rem; }
.ag figcaption { border-radius: 16px 16px 0 0; }
.ag-screen { height: 16.5rem; overflow: auto; padding: 0.85rem 1rem 1rem; font-family: var(--mono); font-size: 0.75rem; line-height: 1.6; white-space: pre-wrap; word-break: break-word; scroll-behavior: smooth; overscroll-behavior: contain; }
.ag-screen:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
.ag.is-live .ag-screen { overflow: hidden; -webkit-mask-image: linear-gradient(to bottom, transparent 0, #000 1.1rem); mask-image: linear-gradient(to bottom, transparent 0, #000 1.1rem); }
@media (min-width: 560px) { .ag-screen { font-size: 0.8rem; height: 17.5rem; } }
.ag-l { min-height: 1.6em; }
.ag-l--note { color: var(--term-mute); font-style: italic; }
.ag-l--note:not(:first-child) { margin-top: 0.55em; }
.ag-l--cmd { color: var(--term-ink); }
.ag-p { color: var(--term-mute); }
.ag-l--mode { color: var(--term-key); }
.ag-l--step, .ag-l--out { color: var(--term-mute); }
.ag-l--out { color: color-mix(in srgb, var(--term-ink) 80%, var(--term-mute)); }
.ag-l--ok { color: var(--term-str); }
.ag-l--warn { color: #f0c36b; }
.ag-l.is-typing::after { content: ""; display: inline-block; width: 0.55em; height: 1.05em; margin-left: 1px; vertical-align: -0.18em; background: var(--term-ink); }
.ag.is-clearing .ag-screen > * { opacity: 0; transition: opacity 0.25s var(--ease); }

/* The agent stands on the window's top edge (its feet just over the line). */
.ag-agent { position: absolute; left: 0.9rem; top: 0; width: 3.75rem; height: 2.5rem; translate: 0 calc(-100% + 0.32rem); z-index: 2; pointer-events: none; }
.ag-agent svg { display: block; width: 100%; height: 100%; overflow: visible; }
.ag-body, .ag-legs { fill: var(--accent); }
.ag-set { fill: var(--ink); }
.ag-mic { fill: #6dbb82; }
.ag-legs--b { display: none; }
.ag-agent.is-walk .ag-legs--a, .ag-agent.is-typing .ag-legs--a { animation: ag-step 0.24s steps(1) infinite; }
.ag-agent.is-walk .ag-legs--b, .ag-agent.is-typing .ag-legs--b { display: inline; animation: ag-step 0.24s steps(1) infinite reverse; }
.ag-agent.is-typing svg { animation: ag-bob 0.3s ease-in-out infinite alternate; }
.ag-agent.is-typing .ag-mic { animation: ag-blink 0.5s steps(1) infinite; }
@keyframes ag-step { 0% { opacity: 1; } 50% { opacity: 0; } }
@keyframes ag-bob { from { transform: translateY(0); } to { transform: translateY(-1.5px); } }
@keyframes ag-blink { 0% { opacity: 1; } 50% { opacity: 0.25; } }
.ag[data-paused] .ag-agent *, .ag[data-paused] .ag-agent svg { animation-play-state: paused; }
@media (prefers-reduced-motion: reduce) { .ag-agent *, .ag-agent svg { animation: none !important; } .ag-screen { scroll-behavior: auto; } }
`
