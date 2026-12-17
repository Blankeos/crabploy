import { For, onCleanup, onMount } from "solid-js"
import { withBasePath } from "@/utils/base-path"

export const sidebar = false
export const toc = false
export const title = "Crabploy"
export const description =
  "Self-hosted deploys, CLI-first. A simple Dokploy-style tool in Rust that agents can drive."

const IDEAS = [
  {
    kicker: "CLI first",
    title: "Built for the terminal, and for agents.",
    body: "Every command prints JSON on request and never stops to ask a question you cannot skip. If you can run it, an agent can run it.",
    code: "crabploy deploy --json",
  },
  {
    kicker: "Previews",
    title: "Previews that clean up after themselves.",
    body: "Each preview gets an expiry date the moment it is created. A timer on the server deletes it, even if your CI is long gone.",
    code: "crabploy cleanup --dry-run",
  },
  {
    kicker: "Safe by default",
    title: "A database never dies by accident.",
    body: "Protected apps refuse to be destroyed without a long, deliberate flag. Auto-confirming scripts cannot unlock it.",
    code: "crabploy destroy my-db",
  },
]

export default function Page() {
  let root: HTMLDivElement | undefined

  onMount(() => {
    if (!root) return
    root.classList.add("cp--js")
    const items = root.querySelectorAll<HTMLElement>("[data-reveal]")
    if (!("IntersectionObserver" in window)) {
      items.forEach((el) => el.classList.add("is-in"))
      return
    }
    const io = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (e.isIntersecting) {
            e.target.classList.add("is-in")
            io.unobserve(e.target)
          }
        }
      },
      { threshold: 0.12 },
    )
    items.forEach((el) => io.observe(el))
    onCleanup(() => io.disconnect())
  })

  return (
    <div class="cp" ref={root}>
      <style>{css}</style>

      <section class="cp-hero">
        <div class="cp-hero__wash" aria-hidden="true" />
        <div class="cp-wrap cp-hero__inner">
          <div class="cp-hero__text">
          <p class="cp-tag" data-reveal style="--i:0">
            <span class="cp-tag__dot" aria-hidden="true" />
            Built and tested in Linux. Not yet run on a public server.
          </p>

          <h1 class="cp-h1" data-reveal style="--i:1">
            <CrabMark class="cp-h1__crab" />
            Deploy to your own server. From the terminal.
          </h1>

          <p class="cp-lede" data-reveal style="--i:2">
            Crabploy is a small deployment tool written in Rust. It feels as friendly as Dokploy, but
            it lives in your terminal, so you and your agents can ship without a dashboard in the
            way.
          </p>

          <div class="cp-actions" data-reveal style="--i:3">
            <a class="cp-btn cp-btn--solid" href={withBasePath("/introduction")}>
              Read the docs
              <IconArrow />
            </a>
            <a
              class="cp-btn cp-btn--line"
              href="https://github.com/blankeos/crabploy"
              target="_blank"
              rel="noopener noreferrer"
            >
              <IconGitHub />
              GitHub
              <span class="cp-sr">(opens in a new tab)</span>
            </a>
          </div>
          </div>

          <figure class="cp-term" data-reveal style="--i:4" aria-label="Example Crabploy session">
            <div class="cp-term__bar" aria-hidden="true">
              <i />
              <i />
              <i />
              <span>a session, shortened</span>
            </div>
            <pre class="cp-term__body">
              <code>
                <span class="c-dim">$ </span>crabploy deploy --tag v2{"\n"}
                pull <span class="c-ok">ok</span> · start <span class="c-ok">ok</span> · health{" "}
                <span class="c-ok">ok</span> · swap <span class="c-ok">ok</span> · drain{" "}
                <span class="c-ok">ok</span>
                {"\n\n"}
                <span class="c-dim">$ </span>crabploy deploy --preview pr-42{"\n"}
                <span class="c-ok">ok</span> <span class="c-hi">pr-42.myapp.example.com</span>{" "}
                (expires in 7 days)
              </code>
            </pre>
          </figure>
        </div>
      </section>

      <section class="cp-sec">
        <div class="cp-wrap">
          <header class="cp-sec__head" data-reveal>
            <p class="cp-kicker">Three ideas</p>
            <h2 class="cp-h2">Small on purpose.</h2>
            <p class="cp-sub">
              If a feature needs a bigger tool to explain it, it does not ship.
            </p>
          </header>

          <ul class="cp-grid">
            <For each={IDEAS}>
              {(idea, i) => (
                <li class="cp-card" data-reveal style={`--i:${i()}`}>
                  <p class="cp-card__kicker">{idea.kicker}</p>
                  <h3 class="cp-card__title">{idea.title}</h3>
                  <p class="cp-card__body">{idea.body}</p>
                  <code class="cp-card__code">{idea.code}</code>
                </li>
              )}
            </For>
          </ul>
        </div>
      </section>

      <section class="cp-sec cp-sec--tint">
        <div class="cp-wrap cp-split">
          <div data-reveal>
            <p class="cp-kicker">Recovery</p>
            <h2 class="cp-h2">Lose a server. Keep your apps.</h2>
            <p class="cp-sub cp-sub--left">
              A VPS can vanish for days. Crabploy backs up the server's own state and your databases to a
              bucket, encrypted so the server cannot read them, and rebuilds a fresh VPS from that bucket.
              No clusters, no failover puzzle.
            </p>
            <a class="cp-link" href={withBasePath("/recovery")}>
              How recovery works
              <IconArrow />
            </a>
          </div>

          <ol class="cp-steps" data-reveal style="--i:1">
            <li>
              <b>1</b>
              <span>The server knows what runs.</span>
            </li>
            <li>
              <b>2</b>
              <span>Encrypted backups leave the server every day.</span>
            </li>
            <li>
              <b>3</b>
              <span>A fresh VPS and the backups bring it all back.</span>
            </li>
          </ol>
        </div>
      </section>

      <section class="cp-sec cp-cta">
        <div class="cp-wrap" data-reveal>
          <CrabMark class="cp-cta__crab" />
          <h2 class="cp-h2">See what has been tested.</h2>
          <p class="cp-sub">
            The docs list, item by item, what was run with real containers and what still needs a real
            server.
          </p>
          <div class="cp-actions cp-actions--center">
            <a class="cp-btn cp-btn--solid" href={withBasePath("/status")}>
              What is tested
              <IconArrow />
            </a>
            <a class="cp-btn cp-btn--line" href={withBasePath("/quickstart")}>
              Quickstart
            </a>
          </div>
        </div>
      </section>
    </div>
  )
}

function CrabMark(props: { class?: string }) {
  return (
    <svg
      class={props.class}
      viewBox="0 0 64 64"
      fill="none"
      stroke="currentColor"
      stroke-width="4"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M18 27c-5-1-8-5-7-10 4 0 8 3 9 7" />
      <path d="M46 27c5-1 8-5 7-10-4 0-8 3-9 7" />
      <ellipse cx="32" cy="37" rx="15" ry="10" />
      <path d="M24 29v-5M40 29v-5" />
      <path d="M17 44l-4 5M24 47l-2 6M40 47l2 6M47 44l4 5" />
    </svg>
  )
}

function IconArrow() {
  return (
    <svg class="cp-ico" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M3 8h10M9 4l4 4-4 4" />
    </svg>
  )
}

function IconGitHub() {
  return (
    <svg class="cp-ico" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82a7.6 7.6 0 0 1 4 0c1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.01 8.01 0 0 0 16 8c0-4.42-3.58-8-8-8z" />
    </svg>
  )
}

const css = `
@import url("https://fonts.googleapis.com/css2?family=Geist:wght@400;500;600&family=Geist+Mono:wght@400;500&family=Instrument+Serif&display=swap");
.cp {
  --bg: #fbfbfa;
  --bg-tint: #f7f6f3;
  --surface: #ffffff;
  --ink: #111111;
  --ink-soft: #2f3437;
  --muted: #787774;
  --line: #eaeaea;
  --red-bg: #fdebec;
  --red-ink: #9f2f2d;
  --ease: cubic-bezier(0.16, 1, 0.3, 1);
  --serif: "Instrument Serif", "Newsreader", "Lyon Text", Georgia, serif;
  --sans: "Geist", "SF Pro Display", "Helvetica Neue", system-ui, sans-serif;
  --mono: "Geist Mono", "SF Mono", ui-monospace, "JetBrains Mono", monospace;
  width: 100%;
  background: var(--bg);
  color: var(--ink-soft);
  font-family: var(--sans);
  line-height: 1.6;
  -webkit-font-smoothing: antialiased;
}
:is(.dark) .cp {
  --bg: #111111;
  --bg-tint: #161616;
  --surface: #181818;
  --ink: #f5f4f1;
  --ink-soft: #cfcdc8;
  --muted: #8d8b86;
  --line: rgba(255, 255, 255, 0.09);
  --red-bg: #3a1d1d;
  --red-ink: #f3b6b4;
}
.cp *, .cp *::before, .cp *::after { box-sizing: border-box; }
.cp-wrap { width: min(64rem, 100%); margin: 0 auto; padding: 0 clamp(1.25rem, 4vw, 2rem); }
.cp-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }

/* reveal */
.cp--js [data-reveal] { opacity: 0; transform: translateY(12px); }
.cp--js [data-reveal].is-in {
  opacity: 1;
  transform: none;
  transition: opacity 600ms var(--ease), transform 600ms var(--ease);
  transition-delay: calc(var(--i, 0) * 80ms);
}

/* hero */
.cp-hero { position: relative; padding: clamp(4rem, 12vw, 8rem) 0 clamp(3.5rem, 8vw, 6rem); overflow: hidden; }
.cp-hero__wash {
  position: absolute; inset: -30% 0 auto; height: 80%; pointer-events: none;
  background: radial-gradient(ellipse 60% 50% at 50% 0%, rgba(159, 47, 45, 0.05), transparent 70%);
}
.cp-hero__inner { position: relative; display: grid; gap: 3rem; align-items: center; }
@media (min-width: 62rem) { .cp-hero__inner { grid-template-columns: 1.15fr 1fr; gap: 3.5rem; } }
.cp-tag {
  display: inline-flex; align-items: center; gap: 0.5rem; margin: 0 0 1.5rem;
  padding: 0.25rem 0.75rem; border-radius: 9999px;
  background: var(--red-bg); color: var(--red-ink);
  font-size: 0.7rem; letter-spacing: 0.05em; text-transform: uppercase; font-weight: 500;
}
.cp-tag__dot { width: 0.4rem; height: 0.4rem; border-radius: 9999px; background: currentColor; }
.cp-h1 {
  position: relative; margin: 0; max-width: 16ch;
  font-family: var(--serif); font-weight: 400; color: var(--ink);
  font-size: clamp(2.75rem, 7.5vw, 5rem); line-height: 1.05; letter-spacing: -0.03em;
}
.cp-h1__crab { width: 0.8em; height: 0.8em; margin-right: 0.25em; vertical-align: -0.05em; color: var(--red-ink); }
.cp-lede { max-width: 38rem; margin: 1.5rem 0 0; font-size: clamp(1.05rem, 2vw, 1.2rem); color: var(--muted); }
.cp-actions { display: flex; flex-wrap: wrap; gap: 0.75rem; margin-top: 2rem; }
.cp-actions--center { justify-content: center; }

.cp-btn {
  display: inline-flex; align-items: center; gap: 0.5rem; padding: 0.65rem 1.1rem;
  border-radius: 6px; border: 1px solid transparent;
  font: inherit; font-size: 0.95rem; font-weight: 500; text-decoration: none; cursor: pointer;
  transition: background-color 200ms var(--ease), transform 200ms var(--ease), border-color 200ms var(--ease);
}
.cp-btn:active { transform: scale(0.98); }
.cp-btn--solid { background: var(--ink); color: var(--bg); }
.cp-btn--solid:hover { background: var(--ink-soft); }
.cp-btn--line { background: transparent; color: var(--ink); border-color: var(--line); }
.cp-btn--line:hover { border-color: var(--muted); }
.cp a:focus-visible { outline: 2px solid var(--red-ink); outline-offset: 3px; }
.cp-ico { width: 1rem; height: 1rem; flex-shrink: 0; }

/* terminal */
.cp-term {
  margin: 0; width: 100%; border: 1px solid var(--line); border-radius: 12px;
  background: var(--surface); overflow: hidden;
}
.cp-term__bar {
  display: flex; align-items: center; gap: 0.4rem; padding: 0.6rem 0.85rem;
  border-bottom: 1px solid var(--line); background: var(--bg-tint);
}
.cp-term__bar i { width: 0.6rem; height: 0.6rem; border-radius: 9999px; background: var(--line); display: block; }
.cp-term__bar span { margin-left: 0.5rem; font-family: var(--mono); font-size: 0.7rem; color: var(--muted); }
.cp-term__body { margin: 0; padding: 1.25rem 1.4rem; white-space: pre-wrap; overflow-wrap: anywhere; font-family: var(--mono); font-size: 0.85rem; line-height: 1.7; color: var(--ink); background: transparent; }
.cp-term__body code { font: inherit; background: none; padding: 0; }
.c-dim { color: var(--muted); } .c-ok { color: #346538; } :is(.dark) .cp .c-ok { color: #8fd18f; }
.c-hi { color: var(--ink); font-weight: 600; } .c-key { color: #1f6c9f; } .c-str { color: var(--red-ink); }
:is(.dark) .cp .c-key { color: #7cc4f0; }

/* sections */
.cp-sec { padding: clamp(4rem, 9vw, 7rem) 0; border-top: 1px solid var(--line); }
.cp-sec--tint { background: var(--bg-tint); }
.cp-sec__head { max-width: 38rem; margin-bottom: 3rem; }
.cp-kicker { margin: 0 0 0.75rem; font-family: var(--mono); font-size: 0.75rem; letter-spacing: 0.05em; text-transform: uppercase; color: var(--muted); }
.cp-h2 { margin: 0; font-family: var(--serif); font-weight: 400; color: var(--ink); font-size: clamp(2rem, 4.5vw, 3rem); line-height: 1.1; letter-spacing: -0.02em; }
.cp-sub { margin: 1rem 0 0; color: var(--muted); font-size: 1.05rem; }
.cp-sub--left { max-width: 32rem; }

/* bento */
.cp-grid { list-style: none; margin: 0; padding: 0; display: grid; gap: 1rem; grid-template-columns: 1fr; }
@media (min-width: 52rem) {
  .cp-grid { grid-template-columns: 1.3fr 1fr 1fr; }
}
.cp-card {
  display: flex; flex-direction: column; padding: clamp(1.5rem, 3vw, 2.25rem);
  border: 1px solid var(--line); border-radius: 12px; background: var(--surface);
  transition: box-shadow 200ms var(--ease), border-color 200ms var(--ease);
}
.cp-card:hover { box-shadow: 0 2px 8px rgba(0, 0, 0, 0.04); border-color: color-mix(in srgb, var(--muted) 35%, var(--line)); }
.cp-card__kicker { margin: 0 0 1rem; font-family: var(--mono); font-size: 0.7rem; letter-spacing: 0.05em; text-transform: uppercase; color: var(--red-ink); }
.cp-card__title { margin: 0; font-family: var(--serif); font-weight: 400; font-size: 1.6rem; line-height: 1.15; letter-spacing: -0.015em; color: var(--ink); }
.cp-card__body { margin: 1rem 0 1.5rem; color: var(--muted); font-size: 0.95rem; flex: 1; }
.cp-card__code { align-self: flex-start; white-space: nowrap; max-width: 100%; overflow-x: auto; padding: 0.3rem 0.6rem; border: 1px solid var(--line); border-radius: 4px; background: var(--bg-tint); font-family: var(--mono); font-size: 0.78rem; color: var(--ink); }

/* recovery */
.cp-split { display: grid; gap: 3rem; align-items: center; }
@media (min-width: 52rem) { .cp-split { grid-template-columns: 1.1fr 1fr; gap: 5rem; } }
.cp-link { display: inline-flex; align-items: center; gap: 0.4rem; margin-top: 1.5rem; color: var(--ink); font-weight: 500; text-decoration: none; border-bottom: 1px solid var(--line); padding-bottom: 2px; transition: border-color 200ms var(--ease); }
.cp-link:hover { border-color: var(--ink); }
.cp-steps { list-style: none; margin: 0; padding: 0; border: 1px solid var(--line); border-radius: 12px; background: var(--surface); }
.cp-steps li { display: flex; align-items: center; gap: 1rem; padding: 1.25rem 1.5rem; }
.cp-steps li + li { border-top: 1px solid var(--line); }
.cp-steps b { flex: none; display: grid; place-items: center; width: 1.75rem; height: 1.75rem; border-radius: 9999px; background: var(--red-bg); color: var(--red-ink); font-family: var(--mono); font-size: 0.8rem; font-weight: 500; }
.cp-steps span { color: var(--ink); }

/* cta */
.cp-cta { text-align: center; }
.cp-cta .cp-sub { max-width: 34rem; margin-left: auto; margin-right: auto; }
.cp-cta__crab { width: 2.75rem; height: 2.75rem; margin: 0 auto 1.25rem; display: block; color: var(--red-ink); }

@media (prefers-reduced-motion: reduce) {
  .cp--js [data-reveal] { opacity: 1; transform: none; }
  .cp--js [data-reveal].is-in, .cp-btn, .cp-card, .cp-link { transition: none; }
}
`
