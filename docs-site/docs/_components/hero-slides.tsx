import { For, onMount, type JSX } from "solid-js"
import { CopyButton, useCopy } from "./copy"
import { Icon } from "./icons"

/*
 * The "How it works" slideshow: seven steps from install to a live site, typed into a terminal.
 *
 * Markup: every slide is real HTML in its finished state (the server renders it that way, so the first paint
 * is the final layout; the first slide is shown, the rest are stacked in the same grid cell and hidden by CSS, and
 * a <noscript> style shows them all in a column). The script only adds: the typing, the controls, autoplay.
 * Nothing it does changes the size of the box.
 */

/** The base URL of the release files. The docs write it as <release-url>. */
export const RELEASE_URL = "https://github.com/Blankeos/crabploy/releases/latest/download"

const INSTALL = `curl --proto '=https' --tlsv1.2 -LsSf ${RELEASE_URL}/crabploy-installer.sh | sh`
const DEPLOY_ID = "d_01a283b87020c55b1a7b"

type Slide = {
  id: string
  label: string
  title: string
  line: string
  body: () => JSX.Element
}

const TOML: Array<[string, string, "s" | "n"]> = [
  ["name", '"hello"', "s"],
  ["image", '"ghcr.io/you/hello"', "s"],
  ["domain", '"hello.example.com"', "s"],
  ["port", "3000", "n"],
]

function Chrome(props: { title: string }) {
  return (
    <div class="sl-chrome" aria-hidden="true">
      <span class="sl-dots3">
        <i />
        <i />
        <i />
      </span>
      <span class="sl-chrome__t">{props.title}</span>
    </div>
  )
}

/** A command line: typed, with a copy button at the right end. Clicking the line copies it. */
function CmdRow(props: { text: string }) {
  const copy = useCopy(() => props.text)
  return (
    <div class="sl-row sl-cmdrow" onClick={() => void copy.run()}>
      <span class="sl-p" aria-hidden="true">
        $
      </span>
      <code class="sl-cmd" data-t={props.text}>
        {props.text}
      </code>
      <span class="sl-copy" data-o>
        <CopyButton copy={copy} variant="ghost" label={`Copy: ${props.text}`} />
      </span>
    </div>
  )
}

function Settled(props: { text: string }) {
  return (
    <div class="sl-row sl-settled">
      <span class="sl-p" aria-hidden="true">
        $
      </span>
      <code class="sl-cmd">{props.text}</code>
    </div>
  )
}

function Out(props: { text: string; kind?: "ok" | "err" }) {
  return (
    <div class={`sl-row sl-out ${props.kind ? `sl-out--${props.kind}` : ""}`} data-o>
      <code>{props.text}</code>
    </div>
  )
}

function Done(props: { text: string }) {
  return (
    <div class="sl-row sl-out sl-out--ok sl-done" data-o>
      <Icon name="circle-check" />
      <code>{props.text}</code>
    </div>
  )
}

function Idle() {
  return (
    <div class="sl-row sl-idle" data-o aria-hidden="true">
      <span class="sl-p">$</span>
      <span class="sl-slot" />
    </div>
  )
}

function Term(props: { title: string; children: JSX.Element }) {
  return (
    <div class="sl-frame sl-frame--term">
      <Chrome title={props.title} />
      <div class="sl-body">{props.children}</div>
    </div>
  )
}

const DEPLOY_LINES = (url: string, app: string, image: string) => (
  <>
    <Out text={`-> pulling ${image}`} />
    <Out text="-> started the new version" />
    <Out text="-> waiting for the health check (try 1)" />
    <Out text="-> healthy" />
    <Out text="-> traffic switched to the new version" />
    <Done text={`done: ${app} is live at ${url} (deploy ${DEPLOY_ID})`} />
  </>
)

const SLIDES: Slide[] = [
  {
    id: "install",
    label: "Install",
    title: "Install",
    line: "One command on your laptop.",
    body: () => (
      <Term title="Terminal">
        <CmdRow text={INSTALL} />
        <Idle />
      </Term>
    ),
  },
  {
    id: "clone",
    label: "Clone",
    title: "Clone",
    line: "Start from your own repo.",
    body: () => (
      <Term title="Terminal">
        <CmdRow text="git clone https://github.com/you/my-app" />
        <Out text="Cloning into 'my-app'..." />
        <Idle />
      </Term>
    ),
  },
  {
    id: "enter",
    label: "Enter",
    title: "Go to the app",
    line: "Step into the folder.",
    body: () => (
      <Term title="Terminal">
        <Settled text="git clone https://github.com/you/my-app" />
        <CmdRow text="cd my-app" />
        <Idle />
      </Term>
    ),
  },
  {
    id: "config",
    label: "Config",
    title: "Add one file",
    line: "Four lines describe the app.",
    body: () => (
      <div class="sl-frame sl-frame--file">
        <Chrome title="my-app / crabploy.toml" />
        <div class="sl-body sl-code">
          <For each={TOML}>
            {([k, v, c], i) => (
              <div class="sl-line" data-o>
                <span class="sl-ln" aria-hidden="true">
                  {i() + 1}
                </span>
                <code>
                  <span class="k">{k}</span>
                  {" ".repeat(7 - k.length)}= <span class={c}>{v}</span>
                </code>
              </div>
            )}
          </For>
        </div>
      </div>
    ),
  },
  {
    id: "deploy",
    label: "Deploy",
    title: "Deploy",
    line: "One command. Health-checked, no downtime.",
    body: () => (
      <Term title="my-app">
        <CmdRow text="crabploy deploy" />
        {DEPLOY_LINES("https://hello.example.com", "hello", "ghcr.io/you/hello:latest")}
        <Idle />
      </Term>
    ),
  },
  {
    id: "live",
    label: "Live",
    title: "It's live",
    line: "Open the address. There it is.",
    body: () => (
      <div class="sl-frame sl-frame--browser">
        <div class="sl-chrome sl-chrome--b" aria-hidden="true">
          <span class="sl-dots3">
            <i />
            <i />
            <i />
          </span>
          <span class="sl-url">
            <Icon name="lock" />
            <span data-t="hello.example.com">hello.example.com</span>
          </span>
        </div>
        <div class="sl-site" role="img" aria-label="The deployed site: Hello from Crabploy, live">
          <div class="sl-site__nav" data-o>
            <PixelCrab class="sl-site__crab" />
            <b>hello</b>
          </div>
          <h4 data-o>Hello from Crabploy</h4>
          <p data-o>Your app is up on your own server.</p>
          <span class="sl-pill" data-o>
            <i /> Live
          </span>
        </div>
        <div class="sl-toast" data-o aria-hidden="true">
          <Icon name="check" /> Deployed
        </div>
      </div>
    ),
  },
  {
    id: "preview",
    label: "Preview",
    title: "A preview for every PR",
    line: "Its own address. It cleans itself up.",
    body: () => (
      <Term title="my-app">
        <CmdRow text="crabploy deploy --preview pr-42" />
        {DEPLOY_LINES("https://pr-42.hello.example.com", "hello--pr-42", "ghcr.io/you/hello:latest")}
        <Idle />
      </Term>
    ),
  },
]

export function Slides() {
  let root: HTMLElement | undefined

  onMount(() => {
    if (!root) return
    const el = root
    const slides = Array.from(el.querySelectorAll<HTMLElement>("[data-slide]"))
    const dots = Array.from(el.querySelectorAll<HTMLButtonElement>("[data-dot]"))
    const stage = el.querySelector<HTMLElement>("[data-stage]")!
    const live = el.querySelector<HTMLElement>("[data-live]")
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches
    const HOLD = 2200

    let idx = 0
    let auto = !reduced
    let visible = false
    let run = 0
    let hold: number | undefined
    let tick: number | undefined

    const steps = (s: HTMLElement) => Array.from(s.querySelectorAll<HTMLElement>("[data-t],[data-o]"))
    const wait = (ms: number) =>
      new Promise<void>((r) => {
        tick = window.setTimeout(r, ms)
      })

    const finish = (s: HTMLElement) => {
      run++
      window.clearTimeout(tick)
      for (const e of steps(s)) {
        if (e.dataset.t !== undefined) e.textContent = e.dataset.t
        e.classList.remove("is-typing", "is-hid")
      }
      s.classList.remove("is-playing")
    }

    const play = async (s: HTMLElement) => {
      const my = ++run
      window.clearTimeout(tick)
      const list = steps(s)
      for (const e of list) {
        if (e.dataset.t !== undefined) e.textContent = ""
        else e.classList.add("is-hid")
      }
      s.classList.add("is-playing")
      for (const e of list) {
        if (my !== run) return false
        const text = e.dataset.t
        if (text !== undefined) {
          e.classList.add("is-typing")
          const per = Math.max(7, Math.min(24, 600 / Math.max(text.length, 1)))
          for (let i = 1; i <= text.length; i++) {
            e.textContent = text.slice(0, i)
            await wait(per)
            if (my !== run) return false
          }
          e.classList.remove("is-typing")
          await wait(140)
        } else {
          e.classList.remove("is-hid")
          await wait(100)
        }
      }
      if (my !== run) return false
      s.classList.remove("is-playing")
      return true
    }

    const stopAuto = () => {
      auto = false
      window.clearTimeout(hold)
    }

    const show = (i: number) => {
      const n = slides.length
      idx = (i + n) % n
      slides.forEach((s, j) => {
        const on = j === idx
        s.classList.toggle("is-active", on)
        s.setAttribute("aria-hidden", String(!on))
        if (!on) finish(s)
      })
      dots.forEach((d, j) => {
        if (j === idx) d.setAttribute("aria-current", "step")
        else d.removeAttribute("aria-current")
      })
      if (live) live.textContent = `Step ${idx + 1} of ${n}: ${SLIDES[idx].title}`
    }

    const go = (i: number, user = false) => {
      if (user) stopAuto()
      window.clearTimeout(hold)
      // Moving on while a step is still typing skips the typing: the next step appears finished.
      const skip = user && slides[idx].classList.contains("is-playing")
      show(i)
      const s = slides[idx]
      if (reduced || skip) {
        finish(s)
        return
      }
      void play(s).then((done) => {
        if (done && auto && visible) hold = window.setTimeout(() => go(idx + 1), HOLD)
      })
    }

    // Controls
    el.querySelector("[data-prev]")?.addEventListener("click", () => go(idx - 1, true))
    el.querySelector("[data-next]")?.addEventListener("click", () => go(idx + 1, true))
    dots.forEach((d, j) => d.addEventListener("click", () => go(j, true)))
    el.addEventListener("keydown", (e) => {
      if (e.key === "ArrowRight") {
        e.preventDefault()
        go(idx + 1, true)
      } else if (e.key === "ArrowLeft") {
        e.preventDefault()
        go(idx - 1, true)
      }
    })

    // Any touch of the slideshow ends autoplay for good. Tapping the stage while it types shows the finished state.
    el.addEventListener("pointerdown", stopAuto)
    el.addEventListener("focusin", stopAuto)
    stage.addEventListener("click", (e) => {
      const t = e.target as HTMLElement
      if (t.closest("button, .sl-cmdrow")) return
      stopAuto()
      finish(slides[idx])
    })

    // Swipe
    let sx = 0
    let sy = 0
    stage.addEventListener("pointerdown", (e) => {
      sx = e.clientX
      sy = e.clientY
    })
    stage.addEventListener("pointerup", (e) => {
      const dx = e.clientX - sx
      const dy = e.clientY - sy
      if (Math.abs(dx) > 48 && Math.abs(dy) < 40) go(dx < 0 ? idx + 1 : idx - 1, true)
    })

    // Only animate while it is on screen. Out of view it rests on the finished state.
    show(0)
    const io = new IntersectionObserver(
      (entries) => {
        const on = entries.some((x) => x.isIntersecting && x.intersectionRatio >= 0.3)
        if (on === visible) return
        visible = on
        if (on) {
          if (auto) go(idx)
          else if (!reduced && !slides[idx].dataset.seen) {
            slides[idx].dataset.seen = "1"
            go(idx)
          }
        } else {
          window.clearTimeout(hold)
          finish(slides[idx])
        }
      },
      { threshold: [0, 0.3, 0.6] },
    )
    io.observe(stage)
    if (reduced) finish(slides[0])
  })

  return (
    <section class="cp-wrap sl" id="how-it-works" aria-labelledby="sl-h" ref={root}>
      <h2 id="sl-h" class="cp-h2">
        <Icon name="rocket" />
        How it works
      </h2>
      <div class="sl-box" role="group" aria-roledescription="slideshow" aria-label="From install to a live site, in seven steps">
        <div class="sl-stage" data-stage>
          <For each={SLIDES}>
            {(s, i) => (
              <div class={`sl-slide ${i() === 0 ? "is-active" : ""}`} data-slide aria-hidden={i() === 0 ? "false" : "true"}>
                <div class="sl-cap">
                  <span class="sl-n" aria-hidden="true">
                    {i() + 1}
                  </span>
                  <h3>{s.title}</h3>
                  <p>{s.line}</p>
                </div>
                {s.body()}
              </div>
            )}
          </For>
        </div>
        <div class="sl-ctrl">
          <button type="button" class="sl-nav" data-prev aria-label="Previous step">
            <Icon name="chevron-left" />
          </button>
          <ol class="sl-steps">
            <For each={SLIDES}>
              {(s, i) => (
                <li>
                  <button
                    type="button"
                    class="sl-dot"
                    data-dot
                    aria-label={`Step ${i() + 1} of ${SLIDES.length}: ${s.label}`}
                    aria-current={i() === 0 ? "step" : undefined}
                  >
                    <span class="sl-dot__n">{i() + 1}</span>
                    <span class="sl-dot__t">{s.label}</span>
                  </button>
                </li>
              )}
            </For>
          </ol>
          <button type="button" class="sl-nav" data-next aria-label="Next step">
            <Icon name="chevron-right" />
          </button>
        </div>
        <p class="cp-sr" aria-live="polite" data-live />
      </div>
      <noscript>
        <style>{`.sl-slide{grid-area:auto!important;visibility:visible!important;margin-bottom:1.6rem}.sl-ctrl,.cp-copy,.sl-copy{display:none!important}.sl-stage{display:block!important}`}</style>
      </noscript>
    </section>
  )
}

export function PixelCrab(props: { class?: string }) {
  const rows = [
    "..X.......X..",
    ".X.........X.",
    "XX..X...X..XX",
    "X..XXXXXXX..X",
    "..XXXXXXXXX..",
    ".XXXXXXXXXXX.",
    "..X.X...X.X..",
    ".X.X.....X.X.",
  ]
  return (
    <svg class={props.class} viewBox="0 0 13 8" fill="currentColor" shape-rendering="crispEdges" aria-hidden="true">
      <For each={rows}>
        {(r, y) => <For each={r.split("")}>{(c, x) => (c === "X" ? <rect x={x()} y={y()} width="1" height="1" /> : null)}</For>}
      </For>
    </svg>
  )
}

export const slidesCss = `
.sl-box { margin-top: 1rem; }
.sl-stage { display: grid; }
.sl-slide { grid-area: 1 / 1; min-width: 0; visibility: hidden; }
.sl-slide.is-active { visibility: visible; }
.sl-cap { display: grid; grid-template-columns: auto 1fr; column-gap: 0.7rem; align-items: center; margin: 0 auto 0.9rem; max-width: 46rem; text-align: left; }
.sl-n { grid-row: 1 / span 2; width: 2.1rem; height: 2.1rem; display: grid; place-items: center; border-radius: 50%; background: var(--accent); color: #fff; font-family: var(--mono); font-size: 0.95rem; font-weight: 600; }
:is(.dark) .sl-n { color: #1a0f0a; }
.sl-cap h3 { margin: 0; color: var(--ink); font-size: 1.2rem; font-weight: 700; line-height: 1.2; }
.sl-cap p { margin: 0; color: var(--mute); font-size: 1rem; }

/* frames */
.sl-frame { position: relative; max-width: 46rem; margin: 0 auto; border-radius: 18px; overflow: hidden; background: var(--term); color: var(--term-ink); text-align: left; box-shadow: 0 18px 40px -26px rgba(36, 26, 19, 0.55); min-height: 21.5rem; }
@media (min-width: 640px) { .sl-frame { min-height: 17.5rem; } }
:is(.dark) .sl-frame { box-shadow: 0 0 0 1px var(--line); }
.sl-chrome { display: flex; align-items: center; gap: 0.7rem; padding: 0.6rem 0.9rem; border-bottom: 1px solid rgba(255,255,255,0.09); }
.sl-dots3 { display: inline-flex; gap: 0.38rem; }
.sl-dots3 i { width: 0.68rem; height: 0.68rem; border-radius: 50%; background: #5a4a3f; }
.sl-dots3 i:nth-child(1) { background: #e0674b; } .sl-dots3 i:nth-child(2) { background: #e3b04a; } .sl-dots3 i:nth-child(3) { background: #6dbb82; }
.sl-chrome__t { flex: 1; text-align: center; margin-right: 2.6rem; font-family: var(--mono); font-size: 0.78rem; color: var(--term-mute); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sl-body { padding: 0.95rem 1.05rem 1.1rem; font-family: var(--mono); font-size: clamp(0.8rem, 3.1vw, 0.94rem); line-height: 1.65; }
.sl-row { display: flex; align-items: flex-start; gap: 0.6rem; min-height: 1.65em; }
.sl-row code { font-size: inherit; white-space: pre-wrap; word-break: break-word; min-width: 0; }
.sl-p { color: var(--term-key); flex: none; user-select: none; -webkit-user-select: none; }
.sl-cmd { flex: 1; color: var(--term-ink); }
.sl-cmdrow { cursor: pointer; border-radius: 8px; }
.sl-settled { opacity: 0.55; }
.sl-out { padding-left: 1.2rem; color: var(--term-mute); }
.sl-out--ok { color: var(--term-str); }
.sl-done { align-items: flex-start; gap: 0.45rem; margin-top: 0.2rem; padding-left: 0; }
.sl-done .cp-i { margin-top: 0.28em; flex: none; }
.sl-idle { margin-top: 0.25rem; }
.sl-slot::after { content: ""; display: inline-block; width: 0.6em; height: 1.1em; vertical-align: -0.2em; background: var(--term-ink); opacity: 0.85; }
.sl-cmd.is-typing::after { content: ""; display: inline-block; width: 0.6em; height: 1.1em; margin-left: 1px; vertical-align: -0.2em; background: var(--term-ink); }
.sl-copy { flex: none; margin: -0.35rem -0.4rem -0.35rem 0; }
.is-hid { visibility: hidden; }

/* the file */
.sl-code { padding-top: 1.1rem; }
.sl-line { display: flex; gap: 1rem; }
.sl-ln { width: 1.2em; text-align: right; color: var(--term-mute); opacity: 0.6; user-select: none; -webkit-user-select: none; }
.sl-line .k { color: var(--term-key); } .sl-line .s { color: var(--term-str); } .sl-line .n { color: var(--term-num); }
.sl-line code { white-space: pre; }

/* the browser */
.sl-frame--browser { background: var(--card); color: #241a13; }
.sl-chrome--b { background: #efe4d3; border-bottom: 1px solid #dccdb7; }
:is(.dark) .sl-chrome--b { background: #2a2018; border-bottom-color: #3a2d24; }
.sl-url { flex: 1; display: flex; align-items: center; justify-content: center; gap: 0.4rem; margin-right: 2.6rem; padding: 0.3rem 0.7rem; border-radius: 999px; background: #fffaf2; color: #4a3b30; font-family: var(--mono); font-size: 0.78rem; min-width: 0; }
:is(.dark) .sl-url { background: #17110d; color: #d8ccbe; }
.sl-url .cp-i { width: 0.85rem; height: 0.85rem; color: #2b7a49; vertical-align: 0; }
:is(.dark) .sl-url .cp-i { color: #7fd49a; }
.sl-site { padding: 1rem 1.3rem 2.4rem; background: #fffdf8; color: #241a13; min-height: 16.5rem; }
@media (min-width: 640px) { .sl-site { min-height: 12.5rem; } }
:is(.dark) .sl-site { background: #fffdf8; }
.sl-site__nav { display: flex; align-items: center; gap: 0.5rem; padding-bottom: 0.8rem; border-bottom: 1px solid #e6d9c6; }
.sl-site__nav b { font-size: 1rem; }
.sl-site__crab { width: 1.7rem; height: 1.05rem; color: #c2381f; }
.sl-site h4 { margin: 1.6rem 0 0.2rem; font-size: clamp(1.7rem, 7vw, 2.4rem); font-weight: 800; letter-spacing: -0.04em; line-height: 1; color: #241a13; }
.sl-site p { margin: 0 0 0.9rem; color: #5b4a3e; }
.sl-pill { display: inline-flex; align-items: center; gap: 0.45rem; padding: 0.22rem 0.75rem; border-radius: 999px; background: #e3f3e8; color: #1f6a3c; font-weight: 650; font-size: 0.9rem; }
.sl-pill i { width: 0.55rem; height: 0.55rem; border-radius: 50%; background: #2b9a57; }
.sl-toast { position: absolute; right: 0.8rem; bottom: 0.8rem; display: inline-flex; align-items: center; gap: 0.4rem; padding: 0.45rem 0.8rem; border-radius: 12px; background: #1f1712; color: #9fd8a9; font-weight: 600; font-size: 0.9rem; box-shadow: 0 10px 24px -10px rgba(0,0,0,0.6); }
.sl-toast .cp-i { width: 1rem; height: 1rem; vertical-align: 0; }

/* controls */
.sl-ctrl { display: flex; align-items: center; justify-content: center; gap: 0.35rem; margin-top: 1.1rem; }
.sl-nav { flex: none; width: 2.75rem; height: 2.75rem; display: grid; place-items: center; border: 1.5px solid var(--line); border-radius: 12px; background: var(--card); color: var(--ink); cursor: pointer; transition: border-color 0.18s var(--ease), transform 0.18s var(--ease); }
.sl-nav:hover { border-color: var(--ink); }
.sl-nav:active { transform: translateY(1px); }
.sl-nav .cp-i { width: 1.25rem; height: 1.25rem; vertical-align: 0; }
.sl-steps { list-style: none; margin: 0; padding: 0; display: flex; gap: 0.1rem; min-width: 0; }
.sl-dot { min-width: 2.2rem; min-height: 2.75rem; padding: 0 0.15rem; display: grid; place-items: center; border: 0; background: transparent; color: var(--mute); cursor: pointer; font: 600 0.85rem var(--mono); }
.sl-dot__n { width: 1.9rem; height: 1.9rem; display: grid; place-items: center; border-radius: 50%; border: 1.5px solid var(--line); transition: background-color 0.18s var(--ease), color 0.18s var(--ease), border-color 0.18s var(--ease); }
.sl-dot:hover .sl-dot__n { border-color: var(--ink); color: var(--ink); }
.sl-dot[aria-current="step"] .sl-dot__n { background: var(--accent); border-color: var(--accent); color: #fff; }
:is(.dark) .sl-dot[aria-current="step"] .sl-dot__n { color: #1a0f0a; }
.sl-dot__t { display: none; }
@media (min-width: 760px) {
  .sl-dot { grid-auto-flow: column; gap: 0.45rem; padding: 0 0.75rem; border-radius: 12px; font: 600 0.95rem var(--sans); }
  .sl-dot__n { width: 1.6rem; height: 1.6rem; font: 600 0.8rem var(--mono); }
  .sl-dot__t { display: inline; }
  .sl-dot[aria-current="step"] { color: var(--ink); }
}
@media (max-width: 360px) { .sl-dot { min-width: 1.95rem; } .sl-dot__n { width: 1.7rem; height: 1.7rem; } }

/* motion */
@media (prefers-reduced-motion: no-preference) {
  .sl-slot::after { animation: sl-blink 1.1s steps(2, start) infinite; }
  .sl-toast { animation: sl-pop 0.28s var(--ease) both; }
}
@keyframes sl-blink { to { visibility: hidden; } }
@keyframes sl-pop { from { opacity: 0; transform: translateY(6px) scale(0.96); } to { opacity: 1; transform: none; } }
`
