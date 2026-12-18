import { For, onMount, type JSX } from "solid-js"
import { CopyButton, useCopy } from "./copy"
import { withBasePath } from "@/utils/base-path"
import { DrawnCheck, Icon } from "./icons"
import { cue, demoCue, demoLine, demoMotif, onSoundChange, setSound, soundOn, wakeDemo } from "./sound"

/*
 * The "How it works" slideshow: eight steps from installing the server to a live site, pasted and typed into a terminal,
 * then a last card, "That's all", with a little celebration. (It does not loop by itself: after that card it rests.)
 *
 * Markup: every slide is real HTML in its finished state (the server renders it that way, so the first paint
 * is the final layout; the first slide is shown, the rest are stacked in the same grid cell and hidden by CSS, and
 * a <noscript> style shows them all in a column). The script only adds: the typing, the controls, autoplay.
 * Nothing it does changes the size of the box.
 */

/** The base URL of the release files. The docs write it as <release-url>. */
export const RELEASE_URL = "https://github.com/Blankeos/crabploy/releases/latest/download"

const SERVER_INSTALL = `curl -fsSL ${RELEASE_URL}/install-server.sh | sudo sh`
const DOMAIN = "deploy.example.com"
/** The two laptop steps the server wizard prints: install the CLI, then (in a new terminal) log in. */
const LAPTOP_INSTALL = `curl -fsSL ${RELEASE_URL}/crabploy-installer.sh | sh`
const LOGIN_CMD = `crabploy login https://${DOMAIN}`

type Slide = {
  id: string
  label: string
  title: string
  line: string
  body: () => JSX.Element
}

const TOML: Array<[string, string, "s" | "n"]> = [
  ["name", '"my-app"', "s"],
  ["build", '"."', "s"],
  ["domain", '"my-app.example.com"', "s"],
  ["port", "3000", "n"],
]
const TOML_TEXT = TOML.map(([k, v]) => `${k}${" ".repeat(7 - k.length)}= ${v}`).join("\n")
/** The pieces of one line of the file, so a typed line can be coloured while it is being typed. */
const tomlSegs = (k: string, v: string, c: "s" | "n"): Array<[string, string]> => [
  [k, "k"],
  [`${" ".repeat(7 - k.length)}= `, ""],
  [v, c],
]
const NANO_CMD = "nano crabploy.toml"

/**
 * The window's title bar: the three dots on the left, the title in the middle, and on the right a slot that is always
 * the same size. When the window has something to copy, the Copy button lives in that slot, so nothing moves when it
 * changes to "Copied". The dots and the title are decoration; the button is not.
 */
function Chrome(props: { title: string; copy?: string; label?: string; children?: JSX.Element; class?: string }) {
  return (
    <div class={`sl-chrome ${props.class ?? ""}`}>
      <span class="sl-dots3" aria-hidden="true">
        <i />
        <i />
        <i />
      </span>
      {props.children ?? (
        <span class="sl-chrome__t" aria-hidden="true">
          {props.title}
        </span>
      )}
      <span class="sl-chrome__slot">{props.copy ? <ChromeCopy text={props.copy} label={props.label ?? "Copy"} /> : null}</span>
    </div>
  )
}

function ChromeCopy(props: { text: string; label: string }) {
  const copy = useCopy(() => props.text)
  return <CopyButton copy={copy} variant="ghost" label={props.label} />
}

/** A command line, typed. (Copying is done by the button in the window's title bar.) */
function CmdRow(props: { text: string; paste?: boolean; hold?: number }) {
  return (
    <div class="sl-row sl-cmdrow" data-hold={props.hold}>
      <span class="sl-p" aria-hidden="true">
        $
      </span>
      {/* data-paste: a long line people copy from the docs is not typed: it appears at once, like a paste */}
      <code class="sl-cmd" data-t={props.text} data-paste={props.paste ? "" : undefined}>
        {props.text}
      </code>
    </div>
  )
}

/** A line already in the terminal from an earlier step: shown finished, never typed again. */
function Past(props: { text: string }) {
  return (
    <div class="sl-row sl-past">
      <span class="sl-p" aria-hidden="true">
        $
      </span>
      <code class="sl-cmd">{props.text}</code>
    </div>
  )
}

function Out(props: { text: string; kind?: "ok" | "err" | "h" | "warn"; past?: boolean; steps?: string; hold?: number }) {
  return (
    <div class={`sl-row sl-out ${props.kind ? `sl-out--${props.kind}` : ""}`} data-o={props.past ? undefined : ""} data-steps={props.steps} data-hold={props.hold}>
      <code>{props.text}</code>
    </div>
  )
}

/** A line of the server wizard that asks something: the prompt prints, then the answer is typed after it (no answer: Enter takes the default). */
function Prompt(props: { prompt: string; answer?: string; linger?: number; hold?: number }) {
  return (
    <div class="sl-row sl-out sl-wz sl-prompt" data-o data-hold={props.hold}>
      <code>
        {props.prompt}
        {props.answer ? (
          <span class="sl-ans" data-t={props.answer} data-linger={props.linger}>
            {props.answer}
          </span>
        ) : null}
      </code>
    </div>
  )
}

/** A line of output with something inside it to highlight (the chosen domain). */
function Say(props: { kind?: "ok"; children: JSX.Element; hold?: number }) {
  return (
    <div class={`sl-row sl-out sl-wz ${props.kind ? `sl-out--${props.kind}` : ""}`} data-o data-hold={props.hold}>
      <code>{props.children}</code>
    </div>
  )
}

function Done(props: { text: string; past?: boolean }) {
  return (
    <div class="sl-row sl-out sl-out--ok sl-done" data-o={props.past ? undefined : ""}>
      <Icon name="circle-check" />
      <code>{props.text}</code>
    </div>
  )
}

/** The result of a deploy: a small card that scales in with a green check, the word Live and the address as a chip. */
function Result(props: { url: string; past?: boolean }) {
  return (
    <div class="sl-result" data-o={props.past ? undefined : ""} data-anim={props.past ? undefined : ""} role="status">
      <span class="sl-result__ck">
        <DrawnCheck />
      </span>
      <b>Live</b>
      <span class="sl-result__url">{props.url}</span>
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

function Term(props: { title: string; copy: string; follow?: boolean; children: JSX.Element }) {
  return (
    <div class="sl-frame sl-frame--term">
      <Chrome title={props.title} copy={props.copy} label={props.copy.includes("\n") ? "Copy the commands" : "Copy the command"} />
      {/* data-follow: a long session (the wizard) scrolls like a real terminal: lines are appended and the whole thing scrolls up smoothly, the command included */}
      <div class="sl-body" data-fit data-follow={props.follow ? "" : undefined}>
        {props.children}
      </div>
    </div>
  )
}

/**
 * What `crabploy deploy` prints for a service that builds on the server: the mode line (where it builds, shortened), the upload, the build log as BuildKit prints it
 * (a few representative steps, the rest is left out), then the same health check and swap as any deploy. A second
 * deploy of the same app (the preview) finds its layers cached.
 */
const DEPLOY_LINES = (url: string, app: string, past = false, cached = false) => (
  <>
    <Out past={past} kind="h" text="▸ Build: on the server" />
    <Out past={past} text={`-> uploading build context (${cached ? "26" : "24"} KB)`} />
    <Out past={past} text="-> building the image on the server" />
    <Out past={past} text="   | #4 [1/4] FROM node:22-alpine" />
    <Out past={past} text={cached ? "   | #6 [3/4] RUN npm ci  CACHED" : "   | #6 [3/4] RUN npm ci"} />
    <Out past={past} text="-> built the image" />
    <Out past={past} text="-> healthy" />
    <Out past={past} text="-> traffic switched" />
    <Done past={past} text={`done: ${app} is live`} />
    <Result past={past} url={url.replace("https://", "")} />
  </>
)

/**
 * Steps that continue one terminal session keep what is already on screen. The earlier lines are plain markup (never
 * typed again) and only the new command types. A step that follows another in the same terminal starts with these.
 */
const CLONE_CMD = "git clone https://github.com/you/my-app.git"
const CD_CMD = "cd my-app"
const DEPLOY_CMD = "crabploy deploy"
const PREVIEW_CMD = "crabploy deploy --preview pr-42"
const CLONE_PROGRESS = ["Receiving objects:  31% (66/214)", "Receiving objects:  74% (159/214)", "Receiving objects: 100% (214/214), done."]
const CLONE_OUT = (past = false) => (
  <>
    <Out past={past} text="Cloning into 'my-app'..." />
    <Out past={past} text="remote: Enumerating objects: 214, done." />
    <Out past={past} text={CLONE_PROGRESS[2]} steps={past ? undefined : CLONE_PROGRESS.join("|")} />
    <Out past={past} text="Resolving deltas: 100% (96/96), done." />
  </>
)
const afterClone = () => (
  <>
    <Past text={CLONE_CMD} />
    {CLONE_OUT(true)}
  </>
)
const afterCd = () => (
  <>
    {afterClone()}
    <Past text={CD_CMD} />
  </>
)
const SLIDES: Slide[] = [
  {
    id: "server",
    label: "Server",
    title: "Install on server",
    line: "Point your domain at the server first.",
    body: () => (
      <Term title="server" copy={SERVER_INSTALL} follow>
        <CmdRow text={SERVER_INSTALL} paste hold={450} />
        {/* Each section of the wizard prints at a readable pace, then rests before the next one. */}
        <Out kind="h" text="▸ Checking this machine" />
        <Out kind="ok" text="  ✓ Docker 29.10.2" />
        <Out kind="ok" text="  ✓ this server's public address is 203.0.113.10" hold={850} />
        <Out kind="h" text="▸ Where will your server live?" />
        <Out text="  1) A free generated address            no domain or DNS needed, good to start and to try it out" />
        <Out text="  2) My own domain                       like deploy.example.com, you point it at this server" />
        <Prompt prompt="  Choose [1] " answer="2" linger={900} />
        <Out text="  Point an A record for your domain at this server (203.0.113.10) first, so HTTPS can be issued." hold={900} />
        <Prompt prompt={`  Your domain [${DOMAIN}] `} answer={DOMAIN} linger={1200} />
        <Prompt prompt="  Email for certificate notices (optional) [skip] " hold={700} />
        <Out kind="h" text={`▸ Checking DNS for ${DOMAIN}`} />
        <Out kind="ok" text={`  ✓ ${DOMAIN} points to this server`} hold={900} />
        <Out kind="h" text="▸ Create your admin account" />
        <Prompt prompt="  Your email: " answer="you@example.com" />
        {/* the real prompt echoes nothing; the dots only show that something was typed */}
        <Prompt prompt="  Password (10+ characters, or Enter to generate one): " answer="••••••••••••" />
        <Prompt prompt="  Type it again: " answer="••••••••••••" />
        <Out kind="ok" text="  ✓ password set" hold={900} />
        <Out kind="h" text="▸ Done" />
        <Say kind="ok">
          {"  ✓ crabployd 0.0.1 is running at https://"}
          <b class="sl-hl">{DOMAIN}</b>
        </Say>
        <Out text="On your laptop:" />
        <Out text={`  1. Install the CLI:     ${LAPTOP_INSTALL}`} />
        <Out text={`  2. In a new terminal:   ${LOGIN_CMD}`} />
      </Term>
    ),
  },
  {
    id: "laptop",
    label: "Laptop",
    title: "Install on your laptop",
    line: "Install the CLI, then log in from a new terminal.",
    body: () => (
      <Term title="laptop" copy={`${LAPTOP_INSTALL}\n${LOGIN_CMD}`} follow>
        <CmdRow text={LAPTOP_INSTALL} paste hold={450} />
        <Out text="downloading crabploy 0.0.1 aarch64-apple-darwin" />
        <Out text="installing to /Users/you/.cargo/bin" />
        <Out text="  crabploy" />
        <Out kind="ok" text="everything's installed!" />
        {/* the installer's own words: the new folder is on PATH in new terminals only */}
        <Out text="To add $HOME/.cargo/bin to your PATH, either restart your shell or run:" />
        <Out text="    source $HOME/.cargo/env (sh, bash, zsh)" hold={850} />
        {/* a new terminal picks up the new PATH; the cue is brief */}
        <Out kind="h" text="── new terminal ──" hold={500} />
        <CmdRow text={LOGIN_CMD} />
        <Prompt prompt="Email: " answer="you@example.com" />
        <Prompt prompt="Password: " answer="••••••••••••" hold={600} />
        <Say kind="ok" hold={900}>
          {"Logged in to https://"}
          <b class="sl-hl">{DOMAIN}</b>
          {' as you@example.com (owner). Saved as "'}
          {DOMAIN}
          {'" and now current; the token is in the macOS keychain.'}
        </Say>
      </Term>
    ),
  },
  {
    id: "clone",
    label: "Clone",
    title: "Clone",
    line: "Start from your own repo.",
    body: () => (
      <Term title="Terminal" copy={CLONE_CMD}>
        <CmdRow text={CLONE_CMD} paste />
        {CLONE_OUT()}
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
      <Term title="Terminal" copy={`${CLONE_CMD}\n${CD_CMD}`}>
        {afterClone()}
        <CmdRow text={CD_CMD} />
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
      <div class="sl-cfg" data-cfg="card">
        {/* 1. the terminal types the command that opens the file */}
        <div class="sl-frame sl-frame--term sl-cfg__term">
          <Chrome title="my-app" copy={`${CLONE_CMD}\n${CD_CMD}\n${NANO_CMD}`} label="Copy the commands" />
          <div class="sl-body" data-fit>
            {afterCd()}
            <CmdRow text={NANO_CMD} />
          </div>
        </div>
        {/* 2. the editor: the file is typed into it, then it is saved and closed */}
        <div class="sl-frame sl-frame--nano sl-cfg__nano" aria-hidden="true">
          <Chrome title="GNU nano  crabploy.toml" />
          <div class="sl-nano">
            <div class="sl-nano__text">
              <For each={TOML}>
                {([k, v, c]) => (
                  <div class="sl-nl">
                    <code>
                      <For each={tomlSegs(k, v, c)}>{([t, cls]) => <span class={cls} data-full={t}>{t}</span>}</For>
                    </code>
                    <i class="sl-ncur" />
                  </div>
                )}
              </For>
            </div>
            <div class="sl-nano__status">[ New File ]</div>
            <div class="sl-nbar">
              <span data-k="o">
                <b>^O</b> Write Out
              </span>
              <span data-k="x">
                <b>^X</b> Exit
              </span>
            </div>
          </div>
        </div>
        {/* 3. the finished file */}
        <div class="sl-frame sl-frame--file sl-cfg__card">
          <Chrome title="my-app / crabploy.toml" copy={TOML_TEXT} label="Copy the file" />
          <div class="sl-body sl-code">
            <For each={TOML}>
              {([k, v, c], i) => (
                <div class={`sl-line ${k === "build" ? "sl-line--ref" : ""}`}>
                  <span class="sl-ln" aria-hidden="true">
                    {i() + 1}
                  </span>
                  <code>
                    <span class="k">{k}</span>
                    {" ".repeat(7 - k.length)}= <span class={c}>{v}</span>
                  </code>
                  {k === "build" ? (
                    <span class="sl-linkchip" aria-hidden="true">
                      <Icon name="chevron-right" /> Dockerfile
                    </span>
                  ) : null}
                </div>
              )}
            </For>
          </div>
        </div>
      </div>
    ),
  },
  {
    id: "deploy",
    label: "Deploy",
    title: "Deploy",
    line: "One command. No downtime.",
    body: () => (
      <Term title="my-app" copy={DEPLOY_CMD}>
        {/* A fresh view (the title bar already names the folder): the command is the first thing you see. */}
        <CmdRow text={DEPLOY_CMD} />
        {DEPLOY_LINES("https://my-app.example.com", "my-app")}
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
        <Chrome title="" class="sl-chrome--b">
          <span class="sl-url" aria-hidden="true">
            <Icon name="lock" />
            <span data-t="my-app.example.com">my-app.example.com</span>
          </span>
        </Chrome>
        <div class="sl-site" role="img" aria-label="The deployed site, my-app: Hello from Crabploy, live">
          <div class="sl-site__nav" data-o>
            <PixelCrab class="sl-site__crab" />
            <b>my-app</b>
          </div>
          <h4 data-o>Hello from Crabploy</h4>
          <p data-o>Your app is up on your own server.</p>
          <span class="sl-pill" data-o>
            <i /> Live
          </span>
        </div>
        <div class="sl-toast" data-o data-anim aria-hidden="true">
          <DrawnCheck /> Deployed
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
      <Term title="my-app" copy={PREVIEW_CMD}>
        <CmdRow text={PREVIEW_CMD} />
        {DEPLOY_LINES("https://pr-42.my-app.example.com", "my-app--pr-42", false, true)}
      </Term>
    ),
  },
  {
    id: "done",
    label: "Done",
    title: "That's all.",
    line: "Your app is live. Every push deploys it.",
    body: () => (
      <div class="sl-frame sl-frame--done" data-done>
        {/* the confetti is made when the card is reached (never in the server's HTML) and clipped to the card */}
        <div class="sl-confetti" data-confetti aria-hidden="true" />
        <div class="sl-done__mark" data-mark aria-hidden="true">
          <span class="sl-done__ring" data-ring />
          <PixelCrab class="sl-done__crab" />
          <span class="sl-done__ck" data-ck>
            <DrawnCheck />
          </span>
        </div>
        <p class="sl-done__t">Live on your own server.</p>
        <div class="sl-done__cta">
          <a class="cp-btn sl-btn--go" href={withBasePath("/introduction")}>
            Read the docs
            <Icon name="arrow-right" />
          </a>
          <a class="cp-btn cp-btn--line" href="https://github.com/blankeos/crabploy" target="_blank" rel="noopener noreferrer">
            View on GitHub
            <span class="cp-sr">(opens in a new tab)</span>
          </a>
        </div>
        <button type="button" class="sl-replay" data-replay>
          <Icon name="rotate-ccw" />
          Replay
        </button>
      </div>
    ),
  },
]

/** A small seeded random generator (mulberry32): the same slide always types the same way, so tests are stable. */
function seeded(text: string) {
  let h = 1779033703 ^ text.length
  for (let i = 0; i < text.length; i++) {
    h = Math.imul(h ^ text.charCodeAt(i), 3432918353)
    h = (h << 13) | (h >>> 19)
  }
  let a = h >>> 0
  return () => {
    a = (a + 0x6d2b79f5) >>> 0
    let t = a
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

const TYPE_BUDGET = 900 // ms: a whole command never takes longer than this
const TYPE_CAP = 160 // ms: no single gap is ever longer than this
const PUNCT = new Set([" ", ".", "/", "-", "|", ":", "'", "=", "&", "_"])

/**
 * The pause before each character, like a person typing: uneven, with quick bursts and the odd short hesitation,
 * a little slower after spaces and punctuation, and never slow. A long command is scaled down to fit the budget
 * (the unevenness stays, in proportion).
 */
export function typingGaps(text: string, seed = text): number[] {
  const rnd = seeded(seed)
  const gaps: number[] = []
  let burst = 0
  for (let i = 0; i < text.length; i++) {
    let g: number
    if (burst > 0) {
      burst--
      g = 12 + rnd() * 8
    } else if (rnd() < 0.14) {
      burst = 1 + Math.floor(rnd() * 3)
      g = 12 + rnd() * 8
    } else if (rnd() < 0.05) {
      g = 110 + rnd() * 50
    } else {
      g = 28 + rnd() * 27
    }
    if (i > 0 && PUNCT.has(text[i - 1])) g *= 1.45
    gaps.push(g)
  }
  const sum = gaps.reduce((x, y) => x + y, 0)
  const k = sum > TYPE_BUDGET ? TYPE_BUDGET / sum : 1
  return gaps.map((g) => Math.min(TYPE_CAP, Math.max(8, g * k)))
}

/**
 * The pacing of the config file: a little slower than the commands (so a viewer can follow it) and still uneven, like a
 * person typing: characters 35 to 70 ms apart, a rare hesitation, a longer pause at the end of each line. The characters
 * are scaled to fit about 2.5 s, no gap is ever above 180 ms, so the whole file takes about 3.4 s with the line pauses.
 */
export function fileGaps(lens: number[], seed = "config:file", budget = 2500) {
  const rnd = seeded(seed)
  const raw = lens.map((n) =>
    Array.from({ length: n }, () => (rnd() < 0.06 ? 110 + rnd() * 60 : 35 + rnd() * 35)),
  )
  const sum = raw.flat().reduce((x, y) => x + y, 0)
  const k = sum > 0 ? Math.min(1.15, budget / sum) : 1
  const gaps = raw.map((l) => l.map((g) => Math.min(180, Math.max(12, g * k))))
  const pauses = lens.map(() => 250 + rnd() * 150)
  return { gaps, pauses }
}

/** The pause between output lines: quick, a little uneven. */
const lineGap = (rnd: () => number) => 60 + rnd() * 30
/** The long install slides (the server wizard, the laptop) print at a pace the eye can follow, and rest between sections. */
const slowGap = (rnd: () => number) => 170 + rnd() * 70
const SCROLL_MS = 220 // one line scrolls by in about this long (ease-out), never faster than the lines arrive

/** The repo, as a small floating card: it grows with the story (decoration only; the commands say the same). */
const TREE_FILES: Array<[string, string]> = [
  ["Dockerfile", "container"],
  ["server.js", "file-code"],
  ["package.json", "braces"],
  ["crabploy.toml", "file-cog"],
]
const TREE_STEP: Record<string, number> = { clone: 1, enter: 2, config: 3 } // by slide: 1 cloned, 2 inside, 3 new file. Hidden on every other slide.

function Tree() {
  return (
    <div class="sl-tree" data-tree data-step="0" data-load="idle" aria-hidden="true">
      <div class="sl-tree__head">
        <Icon name="folder-open" />
        <span>my-app/</span>
        <span class="sl-tree__st">
          <i class="sl-spin" />
          <DrawnCheck class="sl-tree__ok" />
        </span>
      </div>
      <ul>
        <For each={TREE_FILES}>
          {([name, icon]) => (
            <li class={name === "crabploy.toml" ? "is-new" : ""}>
              <Icon name={icon} />
              <span class="n">{name}</span>
              {name === "crabploy.toml" ? <b class="sl-tree__plus">+</b> : <i class="sk" />}
            </li>
          )}
        </For>
      </ul>
    </div>
  )
}

/** The mouse pointer that clicks the address in the deploy result (decoration: no pointer events, hidden from readers). */
function Cursor() {
  return (
    <>
      <span class="sl-ripple" data-ripple aria-hidden="true" />
      <span class="sl-cursor" data-cursor aria-hidden="true">
        <svg viewBox="0 0 22 26" width="22" height="26">
          <path d="M3 2v18l4.6-4.2 3.1 7.2 3.3-1.4-3.1-7.1 6.1-.3z" fill="#fff" stroke="#111" stroke-width="1.6" stroke-linejoin="round" />
        </svg>
      </span>
    </>
  )
}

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

    /** How long a finished step rests before the next one (the deploy step is short: the pointer click follows). */
    const HOLD: Record<string, number> = { server: 2200, laptop: 2000, clone: 1300, enter: 1300, config: 1400, deploy: 650, live: 1300, preview: 1700 }
    const holdFor = (s: HTMLElement) => HOLD[s.dataset.slide ?? ""] ?? 1300
    /** After the visitor used a control, autoplay waits this long before it carries on. */
    const IDLE = 4000

    const at = (id: string) => SLIDES.findIndex((x) => x.id === id)
    const I = { server: at("server"), laptop: at("laptop"), deploy: at("deploy"), live: at("live"), preview: at("preview"), done: at("done") }
    let idx = 0
    let visible = false
    let run = 0
    let hold: number | undefined
    // Playing is gated by being on screen: nothing runs until the show is about 40 % in view (and nothing runs again once it
    // is out of view or the tab is hidden); it then carries on where it stopped.
    let started = false // the show has been started (by scrolling to it, or by a control)
    // The show does not loop by itself: once the last card ("That's all") has been reached, autoplay is over until Replay.
    let ended = false
    let lastBurst = 0
    // `paused` is the state of the show's clock (all its timers and animations held). It is held while the show is out of
    // view or the tab is hidden, and while the visitor has paused it with the pause button (`userPaused`, their intent: it
    // outlasts scrolling away and back, and only the play button lifts it).
    let paused = false
    let userPaused = false
    // Reduced motion: no autoplay, unless the visitor asks for it with the play button (then it plays, with instant steps).
    let autoReduced = false
    let awaySince = 0 // when the show went out of view (or the tab was hidden)
    let holdDue = 0 // when the rest timer fires
    let holdLeft = 0 // the rest that was left when the show was paused during it
    let touching = false
    let hovering = false
    let lastUser = 0

    const tree = el.querySelector<HTMLElement>("[data-tree]")
    const treeRows = Array.from(tree?.querySelectorAll<HTMLElement>("li:not(.is-new)") ?? [])
    const cursor = el.querySelector<HTMLElement>("[data-cursor]")
    const ripple = el.querySelector<HTMLElement>("[data-ripple]")

    // Effects (the pointer, the window opening, the pan, the tree loading) can be cut short by any control; this tidies
    // up after them.
    let fx = 0
    let moving = false // a window is opening or panning right now
    const fxAnims: Animation[] = []
    // Every wait of the show goes through here, so the whole show can be paused (the remaining time is kept) and resumed.
    type Timer = { ms: number; start: number; h: number | undefined; r: () => void; keep: boolean }
    const timers = new Set<Timer>()
    const later = (ms: number, keep: boolean) =>
      new Promise<void>((res) => {
        const t: Timer = { ms, start: performance.now(), h: undefined, keep, r: () => (timers.delete(t), res()) }
        timers.add(t)
        if (!paused) t.h = window.setTimeout(t.r, ms)
      })
    /** An effect's wait: it is never cut short by finishing a step (the effects guard themselves with `fx`). */
    const sleep = (ms: number) => later(ms, true)
    /** A step's own wait: finishing the step drops it. */
    const wait = (ms: number) => later(ms, false)
    const clearWaits = () => {
      for (const t of [...timers])
        if (!t.keep) {
          window.clearTimeout(t.h)
          timers.delete(t)
        }
    }
    const cancelFx = () => {
      fx++
      moving = false
      for (const a of fxAnims.splice(0)) a.cancel()
      for (const s of slides) {
        s.classList.remove("is-leaving", "is-arriving", "is-arriving-go")
        s.querySelector<HTMLElement>(".sl-frame")?.style.removeProperty("transform-origin")
      }
      el.querySelectorAll(".is-hover").forEach((n) => n.classList.remove("is-hover"))
    }
    const anim = (node: Element, frames: Keyframe[], opts: KeyframeAnimationOptions) => {
      const a = node.animate(frames, opts)
      fxAnims.push(a)
      return a.finished.catch(() => undefined)
    }

    /** The file tree, in its resting state for a slide (no loading animation). */
    const treeFinal = (i: number) => {
      if (!tree) return
      const step = TREE_STEP[SLIDES[i].id] ?? 0
      tree.dataset.step = String(step)
      tree.dataset.load = step >= 1 ? "settled" : "idle"
      treeRows.forEach((li) => li.classList.add("is-in"))
      // On the config step the Dockerfile row answers the `build` line of the file.
      tree.classList.toggle("is-ref", SLIDES[i].id === "config")
    }
    const treeHide = () => {
      if (!tree) return
      tree.dataset.step = "0"
      tree.dataset.load = "idle"
      treeRows.forEach((li) => li.classList.remove("is-in"))
    }
    /** The clone is done: the folder appears with a spinner, the files resolve one by one, the spinner turns into a check. */
    const treeLoad = async (id: number) => {
      if (!tree) return
      tree.dataset.step = "1"
      tree.dataset.load = "spin"
      treeRows.forEach((li) => li.classList.remove("is-in"))
      await sleep(240)
      if (id !== fx) return
      for (const li of treeRows) {
        li.classList.add("is-in")
        await sleep(105)
        if (id !== fx) return
      }
      tree.dataset.load = "done"
      await sleep(450)
      if (id !== fx) return
      tree.dataset.load = "settled"
    }

    const steps = (s: HTMLElement) => Array.from(s.querySelectorAll<HTMLElement>("[data-t],[data-o]"))

    /**
     * A session that grows line by line scrolls like a real terminal: every new line (or wrapped row of a typed line) moves
     * the whole content up by that much, smoothly (a short ease-out), so older lines, the command included, slide off the top.
     * There is nothing sticky: the command is an ordinary row.
     */
    /** Marks a scrolled terminal (the soft fade at its top edge is an overlay on the frame, not a mask on the scrolling box). */
    const markScrolled = (b: HTMLElement, on: boolean) => {
      b.classList.toggle("is-scrolled", on)
      b.closest(".sl-frame")?.classList.toggle("is-scrolled", on)
    }
    const scrollAnims = new WeakMap<HTMLElement, number>()
    const scrollTargets = new Map<HTMLElement, number>() // the terminals that are scrolling right now, and where to
    const stopScroll = (b: HTMLElement) => {
      const raf = scrollAnims.get(b)
      if (raf) cancelAnimationFrame(raf)
      scrollAnims.delete(b)
      scrollTargets.delete(b)
    }
    const scrollTo = (b: HTMLElement, target: number, ms?: number) => {
      stopScroll(b)
      scrollTargets.set(b, target)
      const from = b.scrollTop
      const dist = target - from
      if (reduced || Math.abs(dist) < 0.5) {
        scrollTargets.delete(b)
        b.scrollTop = target
        markScrolled(b, b.scrollTop > 2)
        return
      }
      const t0 = performance.now()
      // Longer when there is more to travel (a block of lines arriving at once), so it reads as scrolling, not a jump.
      const dur = ms ?? Math.min(340, 80 + Math.abs(dist) * 1.5)
      const step = (now: number) => {
        const k = Math.max(0, Math.min(1, (now - t0) / dur)) // a frame's timestamp can be a hair before t0
        const e = 1 - Math.pow(1 - k, 3) // ease-out
        b.scrollTop = from + dist * e
        markScrolled(b, b.scrollTop > 2)
        if (k < 1) scrollAnims.set(b, requestAnimationFrame(step))
        else {
          scrollAnims.delete(b)
          scrollTargets.delete(b)
        }
      }
      scrollAnims.set(b, requestAnimationFrame(step))
    }
    const follow = (s: HTMLElement, line: HTMLElement) => {
      const b = s.querySelector<HTMLElement>("[data-follow]")
      if (!b) return
      const bottom = b.getBoundingClientRect().bottom - parseFloat(getComputedStyle(b).paddingBottom)
      const over = line.getBoundingClientRect().bottom - bottom
      // A calm scroll: one line over SCROLL_MS (a block that arrives at once takes a little longer, up to about 400 ms).
      if (over > 0.5) scrollTo(b, b.scrollTop + over, Math.min(400, SCROLL_MS + Math.max(0, over - 28) * 3))
    }

    /**
     * A terminal that has grown past its box shows its newest lines: the older ones scroll off the top.
     * RULE for every terminal slide (clone, cd, nano, deploy, preview, and any slide added later): the slide's OWN command
     * (its last command row) is always in view, while typing and when finished. Only older output, from earlier commands,
     * may scroll away. If the new lines outgrow the window, the end of the output is what gets cut off, never the command.
     * A slide that starts a fresh view (deploy, preview) keeps its output short enough to fit; this is the safety net.
     */
    /**
     * Where a following terminal rests: on its newest REVEALED row. The rows that are still to come already take room in the
     * box (they are only hidden), so the end of the box is not the end of what is shown: scrolling to the end of the box
     * (what a resize used to do, and the iPhone resizes the page whenever its address bar slides away while scrolling)
     * left the terminal looking empty. With nothing revealed yet it rests at the top, on the empty prompt.
     */
    const followRest = (b: HTMLElement) => {
      let last: HTMLElement | undefined
      for (const r of b.querySelectorAll<HTMLElement>(".sl-row")) if (getComputedStyle(r).visibility !== "hidden") last = r
      if (!last) return 0
      const pad = parseFloat(getComputedStyle(b).paddingBottom) || 0
      const bottom = last.getBoundingClientRect().bottom - b.getBoundingClientRect().top + b.scrollTop
      return Math.max(0, Math.min(b.scrollHeight - b.clientHeight, bottom + pad - b.clientHeight))
    }
    const fit = (s: HTMLElement) => {
      const b = s.querySelector<HTMLElement>("[data-fit]")
      if (!b) return
      // A following session (the wizard) is a plain terminal: it rests on its newest line, the older lines (the command included) above.
      if (b.hasAttribute("data-follow")) {
        if (!scrollAnims.has(b)) b.scrollTop = followRest(b)
        markScrolled(b, b.scrollTop > 2)
        return
      }
      b.scrollTop = b.scrollHeight
      if (b.scrollTop > 0) {
        const cmd = Array.from(b.querySelectorAll<HTMLElement>(".sl-cmdrow")).pop()
        if (cmd) {
          const inContent = cmd.getBoundingClientRect().top - b.getBoundingClientRect().top + b.scrollTop
          if (inContent < b.scrollTop + 6) b.scrollTop = Math.max(0, inContent - 6)
        }
      }
      markScrolled(b, b.scrollTop > 2)
    }

    const finish = (s: HTMLElement) => {
      run++
      clearWaits()
      for (const e of steps(s)) {
        if (e.dataset.t !== undefined) e.textContent = e.dataset.t
        if (e.dataset.steps) {
          const code = e.querySelector("code")
          if (code) code.textContent = e.dataset.steps.split("|").pop() ?? ""
        }
        e.classList.remove("is-typing", "is-hid", "is-in", "is-beat", "is-pasted")
        e.closest(".sl-cmdrow")?.classList.remove("is-flash")
      }
      s.classList.remove("is-playing")
      const fb = s.querySelector<HTMLElement>("[data-follow]")
      if (fb) {
        stopScroll(fb)
        fb.scrollTop = fb.scrollHeight
        markScrolled(fb, fb.scrollTop > 2)
      }
      if (s.dataset.slide === "done") {
        clearDone(s)
        s.querySelector("[data-ck]")?.classList.add("is-in")
      }
      if (s.dataset.slide === "config") {
        // The config step rests on the finished file: the editor and the terminal are put away.
        const cfg = s.querySelector<HTMLElement>(".sl-cfg")
        if (cfg) cfg.dataset.cfg = "card"
        s.querySelectorAll<HTMLElement>("[data-full]").forEach((n) => (n.textContent = n.dataset.full ?? ""))
        s.querySelectorAll(".sl-nl").forEach((n) => n.classList.remove("is-cur"))
        s.querySelector<HTMLElement>(".sl-nbar")?.removeAttribute("data-hl")
        s.classList.remove("is-cfg-run")
        s.classList.add("is-linked")
        tree?.classList.remove("is-away")
      }
    }

    // The meter: a thin line along the bottom of the window and a ring around the step's circle that fill while the show
    // waits to move on (the rest after a finished step, or the wait that follows a tap). Both are CSS animations of the same
    // length as the timer that moves the show on, started in the same moment; whenever the timer is dropped they go away.
    for (const sl of slides)
      if (sl.dataset.slide !== "done")
        for (const f of sl.querySelectorAll<HTMLElement>(".sl-frame")) {
          const m = document.createElement("i")
          m.className = "sl-meter"
          m.setAttribute("aria-hidden", "true")
          f.appendChild(m)
        }
    const meterOff = () => {
      for (const sl of slides) sl.classList.remove("is-counting")
      for (const d of dots) d.classList.remove("is-counting")
    }
    const meterOn = (ms: number) => {
      meterOff()
      const sl = slides[idx]
      void sl.offsetWidth // so the animation starts again from empty
      sl.style.setProperty("--hold", `${ms}ms`)
      sl.classList.add("is-counting")
      dots[idx]?.style.setProperty("--hold", `${ms}ms`)
      dots[idx]?.classList.add("is-counting")
    }
    /** Drops the timer that moves the show on (and the meter with it). */
    const stopHold = () => {
      window.clearTimeout(hold)
      hold = undefined
      holdLeft = 0
      meterOff()
    }
    const noAuto = () => reduced && !autoReduced

    /** Autoplay: when the current step is finished and nobody is holding it, move to the next after a short rest. */
    const schedule = () => {
      // While paused the rest timer is held (and the meter frozen where it is): nothing here may drop it.
      if (paused) return
      stopHold()
      if (noAuto() || ended || !visible || document.hidden || touching || hovering) return
      if (slides[idx].classList.contains("is-playing")) return
      const sinceUser = Date.now() - lastUser
      const delay = Math.max(holdFor(slides[idx]), IDLE - sinceUser)
      hold = window.setTimeout(() => go(idx + 1), delay)
      holdDue = performance.now() + delay
      meterOn(delay)
    }

    /**
     * The config step. The terminal types `nano crabploy.toml`, the window turns into the editor, the file is typed into
     * it a little slower than the rest of the show (so it can be read), ^O and ^X light up, and the editor closes on the
     * finished file. Everything lives in one box of one size, so nothing moves.
     */
    const playConfig = async (s: HTMLElement) => {
      const my = ++run
      clearWaits()
      const cfg = s.querySelector<HTMLElement>(".sl-cfg")!
      const cmd = s.querySelector<HTMLElement>(".sl-cfg__term [data-t]")!
      const bar = s.querySelector<HTMLElement>(".sl-nbar")!
      const lines = Array.from(s.querySelectorAll<HTMLElement>(".sl-nl"))
      const lineSegs = lines.map((l) => Array.from(l.querySelectorAll<HTMLElement>("[data-full]")))
      s.classList.remove("is-linked")
      s.classList.add("is-playing", "is-cfg-run")
      tree?.classList.remove("is-ref")
      if (tree) tree.dataset.step = "2"
      cmd.textContent = ""
      lineSegs.flat().forEach((n) => (n.textContent = ""))
      lines.forEach((l) => l.classList.remove("is-cur"))
      bar.removeAttribute("data-hl")
      cfg.dataset.cfg = "term"
      await wait(260)
      if (my !== run) return false

      // 1. the command
      cmd.classList.add("is-typing")
      {
        const gaps = typingGaps(NANO_CMD, "config:nano")
        const start = performance.now()
        let at = 0
        for (let i = 1; i <= NANO_CMD.length; i++) {
          cmd.textContent = NANO_CMD.slice(0, i)
          demoCue("type", { key: NANO_CMD[i - 1] === " " ? "space" : "printable", volume: 0.35 })
          at += gaps[i - 1]
          await wait(Math.max(0, start + at - performance.now()))
          if (my !== run) return false
        }
        cmd.classList.remove("is-typing")
      }
      await wait(300) // Enter
      demoCue("type", { key: "enter", volume: 0.35 })
      if (my !== run) return false

      // 2. the editor opens (quickly) and the file is typed into it
      cfg.dataset.cfg = "nano"
      tree?.classList.add("is-away") // on a phone the editor's shortcut bar would sit under the file card
      await wait(300)
      if (my !== run) return false
      const full = lineSegs.map((segs) => segs.map((n) => n.dataset.full ?? ""))
      const { gaps, pauses } = fileGaps(full.map((l) => l.join("").length))
      const start = performance.now()
      let at = 0
      for (let li = 0; li < lines.length; li++) {
        lines.forEach((l, j) => l.classList.toggle("is-cur", j === li))
        const total = full[li].join("").length
        for (let n = 1; n <= total; n++) {
          let left = n
          full[li].forEach((t, k) => {
            lineSegs[li][k].textContent = t.slice(0, Math.max(0, left))
            left -= t.length
          })
          demoCue("type", { key: "printable", volume: 0.3 })
          at += gaps[li][n - 1]
          await wait(Math.max(0, start + at - performance.now()))
          if (my !== run) return false
        }
        at += pauses[li]
        await wait(Math.max(0, start + at - performance.now()))
        if (my !== run) return false
      }

      // 3. save and exit: ^O, then ^X
      bar.dataset.hl = "o"
      await wait(300)
      if (my !== run) return false
      bar.dataset.hl = "x"
      await wait(300)
      if (my !== run) return false

      // 4. the editor closes on the finished file
      cfg.dataset.cfg = "card"
      tree?.classList.remove("is-away")
      await wait(260)
      if (my !== run) return false
      if (tree) {
        tree.dataset.step = "3"
        tree.classList.add("is-ref")
      }
      s.classList.add("is-linked")
      s.classList.remove("is-playing")
      return true
    }

    /**
     * The last card. The pixel crab pops in (scale and twist, like the step circles), a ring pulses once, the check draws
     * itself, the text and buttons rise in, and a little confetti bursts out of the crab (about 50 pieces, in the page's
     * colours, only transform and opacity). It is not repeated more than once every 6 s, and only plays while the show is on
     * screen; finishing the card (skip, back, reduced motion) shows it at rest with no confetti.
     */
    const doneAnims: Animation[] = []
    const calm = (n: Element, frames: Keyframe[], opts: KeyframeAnimationOptions) => {
      const a = n.animate(frames, opts)
      doneAnims.push(a)
      return a
    }
    const clearDone = (s: HTMLElement) => {
      for (const a of doneAnims.splice(0)) a.cancel()
      s.querySelector<HTMLElement>("[data-confetti]")?.replaceChildren()
      s.querySelector("[data-ck]")?.classList.remove("is-in")
    }
    const COLORS = ["#e0674b", "#c2381f", "#fff4e6", "#1f1712", "#6dbb82", "#ff8a6a"]
    const burst = (s: HTMLElement) => {
      const layer = s.querySelector<HTMLElement>("[data-confetti]")
      const mark = s.querySelector<HTMLElement>("[data-mark]")
      const card = s.querySelector<HTMLElement>("[data-done]")
      if (!layer || !mark || !card) return
      layer.replaceChildren()
      const c = card.getBoundingClientRect()
      const m = mark.getBoundingClientRect()
      const ox = m.left - c.left + m.width / 2
      const oy = m.top - c.top + m.height / 2
      for (let i = 0; i < 52; i++) {
        const p = document.createElement("i")
        const w = 5 + Math.random() * 5
        p.style.cssText = `position:absolute;left:${ox}px;top:${oy}px;width:${w}px;height:${w * (1.3 + Math.random() * 0.9)}px;background:${COLORS[i % COLORS.length]};border-radius:${Math.random() < 0.25 ? "50%" : "1px"};will-change:transform,opacity`
        layer.appendChild(p)
        const ang = -Math.PI / 2 + (Math.random() - 0.5) * Math.PI * 1.25 // mostly upward, a wide fan
        const v = 90 + Math.random() * 170
        const dx = Math.cos(ang) * v
        const up = Math.sin(ang) * v * 0.9 // negative: upwards
        const fall = c.height * (0.35 + Math.random() * 0.5)
        const rot = (Math.random() - 0.5) * 900
        const dur = 1600 + Math.random() * 600
        const a = calm(
          p,
          [
            { transform: "translate(-50%, -50%) rotate(0deg) scale(0.4)", opacity: 1, easing: "cubic-bezier(0.15, 0.7, 0.3, 1)" },
            { transform: `translate(calc(-50% + ${dx}px), calc(-50% + ${up}px)) rotate(${rot * 0.5}deg) scale(1)`, opacity: 1, offset: 0.38, easing: "cubic-bezier(0.5, 0, 0.9, 0.6)" },
            { transform: `translate(calc(-50% + ${dx * 1.15}px), calc(-50% + ${up + fall + 80}px)) rotate(${rot}deg) scale(0.9)`, opacity: 0 },
          ],
          { duration: dur, delay: Math.random() * 120, fill: "both" },
        )
        a.onfinish = () => p.remove()
      }
    }
    const playDone = async (s: HTMLElement, startDelay = 0) => {
      const my = ++run
      clearWaits()
      clearDone(s)
      s.classList.add("is-playing")
      // Everything starts hidden at once (the card may still be panning in), and the pop-ins are timed from `d`.
      const d = startDelay
      const q = (sel: string) => s.querySelector<HTMLElement>(sel)!
      const ease = "cubic-bezier(0.2, 0.9, 0.25, 1.15)"
      calm(q(".sl-done__crab"), [{ transform: "scale(0.3) rotate(-180deg)", opacity: 0 }, { transform: "none", opacity: 1 }], { duration: 520, delay: d, easing: ease, fill: "backwards" })
      void wait(d + 360).then(() => my === run && demoMotif("full"))
      calm(q("[data-ring]"), [{ transform: "scale(0.6)", opacity: 0.55 }, { transform: "scale(1.9)", opacity: 0 }], { duration: 950, delay: d + 220, easing: "ease-out", fill: "backwards" })
      q("[data-ck]").classList.add("is-in")
      calm(q("[data-ck]"), [{ transform: "scale(0) rotate(-120deg)", opacity: 0 }, { transform: "none", opacity: 1 }], { duration: 440, delay: d + 360, easing: ease, fill: "backwards" })
      const rise = [{ opacity: 0, transform: "translateY(10px)" }, { opacity: 1, transform: "none" }]
      calm(q(".sl-done__t"), rise, { duration: 380, delay: d + 480, easing: "ease-out", fill: "backwards" })
      calm(q(".sl-done__cta"), rise, { duration: 380, delay: d + 580, easing: "ease-out", fill: "backwards" })
      calm(q(".sl-replay"), rise, { duration: 380, delay: d + 680, easing: "ease-out", fill: "backwards" })
      if (d) await wait(d)
      if (my !== run) return false
      const now = Date.now()
      if (visible && !paused && !document.hidden && now - lastBurst > 6000) {
        lastBurst = now
        burst(s)
      }
      await wait(1100)
      if (my !== run) return false
      s.classList.remove("is-playing")
      return true
    }

    const play = async (s: HTMLElement, startDelay = 0) => {
      if (s.dataset.slide === "config" && !reduced) return playConfig(s)
      if (s.dataset.slide === "done" && !reduced) return playDone(s, startDelay)
      const my = ++run
      clearWaits()
      const list = steps(s)
      for (const e of list) {
        e.classList.remove("is-in", "is-beat", "is-pasted")
        if (e.dataset.t !== undefined) e.textContent = ""
        else e.classList.add("is-hid")
      }
      const fb = s.querySelector<HTMLElement>("[data-follow]")
      if (fb) {
        stopScroll(fb)
        fb.scrollTop = 0
        markScrolled(fb, false)
      }
      s.classList.add("is-playing")
      const rnd = seeded(`${s.dataset.slide}:lines`)
      const slow = !!fb // the two install slides
      const gap = () => (slow ? slowGap(rnd) : lineGap(rnd))
      const restOf = (n: HTMLElement) => Number(n.closest<HTMLElement>("[data-hold]")?.dataset.hold ?? 0)
      if (startDelay) await wait(startDelay)
      for (const e of list) {
        if (my !== run) return false
        const text = e.dataset.t
        if (text !== undefined) {
          e.classList.add("is-typing")
          if (e.hasAttribute("data-paste")) {
            // A pasted line: a beat with the cursor blinking on the empty prompt, then all of it at once (a quick flash of
            // the pasted text), then Enter.
            e.classList.add("is-beat")
            await wait(300)
            if (my !== run) return false
            e.classList.remove("is-beat")
            e.textContent = text
            e.classList.add("is-pasted")
            demoCue("tap", { emphasis: "subtle", volume: 0.5 })
            const row = e.closest(".sl-cmdrow")
            row?.classList.remove("is-flash")
            if (row) void (row as HTMLElement).offsetWidth // restart the flash
            row?.classList.add("is-flash")
            follow(s, e)
            await wait(130)
            if (my !== run) return false
            e.classList.remove("is-typing")
            await wait(gap())
            await wait(restOf(e))
            continue
          }
          const gaps = typingGaps(text, `${s.dataset.slide}:${text}`)
          // Aim at absolute times, so timer rounding on a busy phone never adds up past the budget.
          const start = performance.now()
          let at = 0
          for (let i = 1; i <= text.length; i++) {
            e.textContent = text.slice(0, i)
            demoCue("type", { key: text[i - 1] === " " ? "space" : "printable", volume: 0.35 })
            if (fb) follow(s, e)
            at += gaps[i - 1]
            await wait(Math.max(0, start + at - performance.now()))
            if (my !== run) return false
          }
          e.classList.remove("is-typing")
          demoCue("type", { key: "enter", volume: 0.35 })
          // An answer that is the point of the slide (the domain) rests a beat longer.
          if (e.dataset.linger) await wait(Number(e.dataset.linger))
          await wait(gap())
          await wait(restOf(e))
        } else {
          if (e.classList.contains("sl-toast")) {
            // "Deployed" is a beat of its own: it waits for the window to finish arriving (see toastBeat)
            await toastBeat()
            await wait(gap())
            continue
          }
          e.classList.remove("is-hid")
          if (e.classList.contains("sl-out")) demoLine(e.classList.contains("sl-out--warn") ? "warn" : e.classList.contains("sl-out--ok") ? "ok" : "out")
          follow(s, e)
          if (e.dataset.steps) {
            // A progress line ticks through a few quick steps.
            const code = e.querySelector("code")
            for (const part of e.dataset.steps.split("|")) {
              if (code) code.textContent = part
              await wait(48)
              if (my !== run) return false
            }
          }
          // The result card and the toast scale in; other lines just appear.
          if (e.dataset.anim !== undefined) {
            e.classList.add("is-in")
            demoLine("ok") // the deploy result card
          }
          await wait(gap())
          // The end of a section of the wizard: a rest, so the eye can read it before the next lines come. (A prompt that has an
          // answer rests after the answer is typed, not before.)
          if (!e.querySelector("[data-t]")) await wait(restOf(e))
        }
      }
      if (my !== run) return false
      s.classList.remove("is-playing")
      return true
    }

    /**
     * The numbered circles (the step buttons and the badge in the caption) twist in when their step becomes the current one:
     * from small and turned, to full size and upright, with a soft overshoot. The circle turns by 180 degrees, the number
     * inside turns back by 90, so it twists visibly but stays readable and ends upright. Only transforms and opacity
     * move, so nothing shifts. (The step that was current settles back from its larger size by a CSS transition.)
     * Reduced motion: no twist, the state just changes.
     */
    let marked = -1
    const twist = (circle: Element | null, to: string) => {
      if (reduced || !circle) return
      const ease = "cubic-bezier(0.2, 0.9, 0.25, 1.15)"
      circle.animate(
        [
          { transform: "scale(0.4) rotate(-180deg)", opacity: 0 },
          { transform: `scale(${to}) rotate(0deg)`, opacity: 1 },
        ],
        { duration: 420, easing: ease },
      )
      circle.firstElementChild?.animate([{ transform: "rotate(90deg)" }, { transform: "rotate(0deg)" }], { duration: 420, easing: ease })
    }
    const mark = (i: number) => {
      dots.forEach((d, j) => (j === i ? d.setAttribute("aria-current", "step") : d.removeAttribute("aria-current")))
      if (live) live.textContent = SLIDES[i].id === "done" ? `${SLIDES[i].title} ${SLIDES[i].line}` : `Step ${i + 1} of ${slides.length - 1}: ${SLIDES[i].title}. ${SLIDES[i].line}`
      if (SLIDES[i].id === "done") ended = true
      if (marked !== i) {
        const first = marked < 0
        marked = i
        if (!first) {
          twist(dots[i].querySelector(".sl-dot__n"), "1.1")
          twist(slides[i].querySelector(".sl-n"), "1")
        }
      }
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
      mark(idx)
      treeFinal(idx)
      fit(slides[idx])
      setBtn()
    }

    /** The mouse pointer glides to the address in the deploy result, hovers it and clicks. Resolves when it has clicked. */
    const clickAddress = async (s: HTMLElement, id: number) => {
      const chip = s.querySelector<HTMLElement>(".sl-result__url")
      if (!chip || !cursor || !ripple) return
      const st = stage.getBoundingClientRect()
      const c = chip.getBoundingClientRect()
      const x1 = c.left - st.left + c.width * 0.45
      const y1 = c.top - st.top + c.height * 0.5
      const x0 = Math.min(st.width - 34, x1 + 150)
      const y0 = Math.min(st.height - 34, y1 + 120)
      const xm = x0 + (x1 - x0) * 0.55 + 26 // a gentle bend: it swings out, then settles on the target
      const ym = y0 + (y1 - y0) * 0.55 - 20
      const at = (x: number, y: number, extra = "") => `translate(${x - 3}px, ${y - 2}px)${extra}`
      await anim(
        cursor,
        [
          { transform: at(x0, y0), opacity: 0 },
          { transform: at(xm, ym), opacity: 1, offset: 0.5 },
          { transform: at(x1, y1), opacity: 1 },
        ],
        { duration: 560, easing: "cubic-bezier(0.22, 0.7, 0.2, 1)", fill: "forwards" },
      )
      if (id !== fx) return
      chip.classList.add("is-hover")
      await sleep(110)
      if (id !== fx) return
      const svg = cursor.firstElementChild!
      demoCue("tap", { input: "mouse" })
      void anim(svg, [{ transform: "scale(1)" }, { transform: "scale(0.9)" }, { transform: "scale(1)" }], { duration: 180, easing: "ease-out" })
      ripple.style.transform = `translate(${x1}px, ${y1}px)`
      void anim(ripple, [{ opacity: 0.8, scale: "0.3" }, { opacity: 0, scale: "1.5" }], { duration: 420, easing: "ease-out" })
      void anim(chip, [{ transform: "scale(1)" }, { transform: "scale(0.96)" }, { transform: "scale(1.02)" }, { transform: "scale(1)" }], { duration: 220, easing: "ease-out" })
      await sleep(120)
    }

    /**
     * "Deployed" on the live window is a beat of its own: it is held back while the window arrives (opening over the
     * terminal, panning in, or simply shown), and pops in once every entry animation of that slide has finished, with
     * the done motif. Reduced motion: it is simply there.
     */
    const toastOf = () => slides[I.live].querySelector<HTMLElement>(".sl-toast")
    let toastRun = 0
    const holdToast = () => {
      const t = toastOf()
      if (!t || reduced) return
      toastRun++
      t.classList.remove("is-in")
      t.classList.add("is-hid")
    }
    const toastBeat = async () => {
      const t = toastOf()
      if (!t) return
      const my = ++toastRun
      if (reduced) {
        t.classList.remove("is-hid")
        return
      }
      t.classList.remove("is-in")
      t.classList.add("is-hid")
      const s = slides[I.live]
      for (let k = 0; k < 4; k++) {
        const entering = s
          .getAnimations({ subtree: true })
          .filter((a) => {
            const el = a.effect instanceof KeyframeEffect ? (a.effect.target as Element | null) : null
            // the autoplay meter's countdown and endless loops are not part of the step arriving
            return a.playState === "running" && !!el && !t.contains(el) && !el.closest(".sl-meter") && a.effect?.getTiming().iterations !== Infinity
          })
        if (!entering.length) break
        await Promise.all(entering.map((a) => a.finished.catch(() => undefined)))
      }
      if (my !== toastRun || idx !== I.live) return
      t.classList.remove("is-hid")
      void t.offsetWidth // restart the pop
      t.classList.add("is-in")
      demoMotif("short")
    }

    const frameOf = (s: HTMLElement) => s.querySelector<HTMLElement>(".sl-frame")!
    const capOf = (s: HTMLElement) => s.querySelector<HTMLElement>(".sl-cap")!

    /**
     * Opening a window, the way a desktop does it: the browser grows from the bottom of the stage (small, low, see-through,
     * then full size with a tiny overshoot) while the terminal behind it shrinks a little and dims. Going back reverses it.
     */
    const openWindow = async (from: number, to: number, ms: number, id: number, opening: boolean) => {
      const a = slides[from]
      const b = slides[to]
      finish(b)
      finish(a)
      if (to === I.live) holdToast()
      mark(to)
      treeFinal(to)
      idx = to
      moving = true
      const small = "translateY(54px) scale(0.35)"
      const fb = frameOf(b)
      const fa = frameOf(a)
      fa.style.transformOrigin = "50% 100%"
      fb.style.transformOrigin = "50% 100%"
      b.classList.add("is-active")
      const ease = opening ? "cubic-bezier(0.2, 0.9, 0.25, 1.05)" : "cubic-bezier(0.4, 0, 0.8, 0.4)"
      if (opening) {
        void anim(fb, [{ opacity: 0, transform: small }, { opacity: 1, transform: "none" }], { duration: ms, easing: ease, fill: "both" })
        void anim(fa, [{ transform: "none", opacity: 1 }, { transform: "scale(0.96)", opacity: 0.55 }], { duration: ms, easing: "ease-out", fill: "both" })
        void anim(b.querySelector(".sl-site")!, [{ opacity: 0 }, { opacity: 1 }], { duration: ms * 0.5, delay: ms * 0.5, easing: "ease-out", fill: "both" })
        void anim(capOf(a), [{ opacity: 1 }, { opacity: 0 }], { duration: ms * 0.35, fill: "both" })
        void anim(capOf(b), [{ opacity: 0 }, { opacity: 1 }], { duration: ms * 0.5, delay: ms * 0.45, fill: "both" })
      } else {
        // The browser (a, on top) shrinks toward the bottom; the terminal (b) comes back up.
        void anim(fa, [{ opacity: 1, transform: "none" }, { opacity: 0, transform: small }], { duration: ms, easing: ease, fill: "both" })
        void anim(fb, [{ transform: "scale(0.96)", opacity: 0.55 }, { transform: "none", opacity: 1 }], { duration: ms, easing: "ease-out", fill: "both" })
        void anim(capOf(a), [{ opacity: 1 }, { opacity: 0 }], { duration: ms * 0.35, fill: "both" })
        void anim(capOf(b), [{ opacity: 0 }, { opacity: 1 }], { duration: ms * 0.5, delay: ms * 0.45, fill: "both" })
      }
      fit(b)
      await sleep(ms)
      if (id !== fx) return false
      for (const x of fxAnims.splice(0)) x.cancel()
      fa.style.removeProperty("transform-origin")
      fb.style.removeProperty("transform-origin")
      a.classList.remove("is-active")
      a.setAttribute("aria-hidden", "true")
      b.setAttribute("aria-hidden", "false")
      moving = false
      return true
    }

    /**
     * Swiping between desktops: the outgoing window slides off to one side (a touch smaller and dimmer) while the next
     * slides in from the other, as one continuous move. The stage clips it, so nothing leaves the page.
     */
    const pan = async (from: number, to: number, dir: 1 | -1, ms: number, id: number, replay = true) => {
      const a = slides[from]
      const b = slides[to]
      finish(b)
      if (to === I.live) holdToast()
      mark(to)
      treeFinal(to)
      const gap = 24
      b.classList.add("is-active")
      b.setAttribute("aria-hidden", "false")
      fit(b)
      idx = to
      moving = true
      const ease = "cubic-bezier(0.45, 0, 0.2, 1)"
      void anim(b, [{ transform: `translateX(calc(${dir * 100}% + ${dir * gap}px))` }, { transform: "none" }], { duration: ms, easing: ease, fill: "both" })
      void anim(
        a,
        [
          { transform: "none", opacity: 1 },
          { transform: `translateX(calc(${-dir * 100}% + ${-dir * gap}px)) scale(0.97)`, opacity: 0.5 },
        ],
        { duration: ms, easing: ease, fill: "both" },
      )
      // The next window types its command while it settles into place (not when going back to a finished one).
      if (replay) {
        void play(b, Math.round(ms * 0.7)).then((done) => {
          if (done && id === fx) schedule()
        })
      }
      await sleep(ms)
      if (id !== fx) return false
      for (const x of fxAnims.splice(0)) x.cancel()
      a.classList.remove("is-active")
      a.setAttribute("aria-hidden", "true")
      moving = false
      return true
    }

    const go = (i: number, user = false) => {
      const n0 = slides.length
      if (user && userPaused) {
        // Paused by the visitor: a control shows the target step finished, and the show stays paused.
        lastUser = Date.now()
        started = true
        if (SLIDES[(i + n0) % n0].id !== "done") ended = false
        stopHold()
        cancelFx()
        show(i)
        finish(slides[idx])
        return
      }
      if (user) {
        lastUser = Date.now()
        started = true
        // Any hand navigation (previous, next, a dot, a key) goes through here. It drops the step that was still
        // typing (its waits are cut and its run is no longer current), and it lifts the 'stopped at the end' state when
        // the target is not the last card: autoplay comes back after the idle wait, with the meter showing it.
        run++
        clearWaits()
        if (SLIDES[(i + n0) % n0].id !== "done") ended = false
      }
      stopHold()
      // A tap in the middle of a move finishes that move at once (no swallowed taps), then goes on from there.
      const wasMoving = moving
      cancelFx()
      if (wasMoving) show(idx)
      const id = fx
      // Moving on while a step is still typing skips the typing: the next step appears finished. Going back
      // takes the newest lines away, so the earlier step is shown finished as well.
      const n = slides.length
      const target = (i + n) % n
      // (Next on the last card wraps round to the first: that is going on, not back.)
      const back = user && ((target < idx && !(idx === n - 1 && target === 0)) || (idx === 0 && target === n - 1))
      const skip = user && slides[idx].classList.contains("is-playing")
      const animated = !reduced && !skip

      // Deploy -> Live: the pointer clicks the address, then the browser opens over the terminal. By hand (next) only
      // the window opens, quickly. Going back from Live closes it.
      if (animated && idx === I.deploy && target === I.live) {
        void (async () => {
          if (!user) {
            await clickAddress(slides[I.deploy], id)
            if (id !== fx) return
            // The pointer fades away while the window opens.
            if (cursor) void anim(cursor, [{ opacity: 1 }, { opacity: 0 }], { duration: 200, fill: "forwards" })
          }
          if (!(await openWindow(I.deploy, I.live, user ? 320 : 420, id, true))) return
          await toastBeat()
          if (id !== fx) return
          schedule()
        })()
        return
      }
      if (animated && idx === I.live && target === I.deploy && user) {
        void (async () => {
          if (!(await openWindow(I.live, I.deploy, 300, id, false))) return
          schedule()
        })()
        return
      }
      // Server -> Laptop (another machine), Live -> Preview, Preview -> That's all and That's all -> Server (next on the last
      // card wraps round): pan to the right. By hand the other way (Laptop -> Server, Preview -> Live, That's all -> Preview): pan back.
      if (animated && ((idx === I.live && target === I.preview) || (idx === I.preview && target === I.done) || (idx === I.done && target === I.server) || (idx === I.server && target === I.laptop))) {
        void (async () => {
          if (await pan(idx, target, 1, 500, id)) {
            /* the next window schedules the next step when it has finished typing */
          }
        })()
        return
      }
      if (animated && ((idx === I.preview && target === I.live) || (idx === I.laptop && target === I.server) || (idx === I.done && target === I.preview)) && user) {
        void (async () => {
          if (await pan(idx, target, -1, 440, id, false)) {
            if (target === I.live) void toastBeat()
            schedule()
          }
        })()
        return
      }

      show(i)
      const s = slides[idx]
      if (reduced || skip || back) {
        finish(s)
        if (idx === I.live) {
          holdToast()
          void toastBeat()
        }
        schedule()
        return
      }
      // The file tree loads in once the clone has finished; before that it is hidden.
      const cloning = s.dataset.slide === "clone"
      if (cloning) treeHide()
      void play(s).then((done) => {
        if (!done) return
        if (cloning) void treeLoad(id)
        schedule()
      })
    }

    /** A step the visitor asked for: a light whoosh in its direction, and from now on the show may make its own sounds. */
    const step = (i: number) => {
      cue("navigate", { direction: i < idx ? "back" : "forward", emphasis: "subtle" })
      wakeDemo()
      go(i, true)
    }

    // Replay: from the first step again, with autoplay running (it had ended after the last card).
    el.querySelector("[data-replay]")?.addEventListener("click", () => {
      if (userPaused) {
        userPaused = false
        setBtn()
        resumeAll()
      }
      ended = false
      started = true
      step(0)
      lastUser = 0
    })
    // Controls
    el.querySelector("[data-prev]")?.addEventListener("click", () => step(idx - 1))
    el.querySelector("[data-next]")?.addEventListener("click", () => step(idx + 1))
    dots.forEach((d, j) => d.addEventListener("click", () => step(j)))
    el.addEventListener("keydown", (e) => {
      if (e.key === "ArrowRight") {
        e.preventDefault()
        step(idx + 1)
      } else if (e.key === "ArrowLeft") {
        e.preventDefault()
        step(idx - 1)
      } else if (e.key === "k" || e.key === "K" || (e.key === " " && !(e.target as HTMLElement).closest("button, a, input, textarea"))) {
        // K (and Space, when it is not pressing a button) pauses and plays.
        e.preventDefault()
        toggle()
      }
    })

    // Autoplay never dies. It rests while a finger is down on the slideshow (a scroll that starts on it just ends in a
    // pointercancel and it carries on) or while a mouse is over it, and for a few seconds after any control is used.
    // A finger can go down on the show and never report going up there (a scroll that takes over, a pinch, a system gesture):
    // so the rest is also ended by the page-wide up/cancel events and, last of all, by a guard timer. A touch can never
    // leave autoplay switched off.
    let touchGuard: number | undefined
    stage.addEventListener("pointerdown", (e) => {
      if (e.pointerType !== "mouse") {
        touching = true
        window.clearTimeout(touchGuard)
        touchGuard = window.setTimeout(() => release(), 2500)
      }
      if (!paused) stopHold()
    })
    const release = () => {
      window.clearTimeout(touchGuard)
      if (!touching) return
      touching = false
      schedule()
    }
    stage.addEventListener("pointerup", release)
    stage.addEventListener("pointercancel", release)
    for (const ev of ["pointerup", "pointercancel", "touchend", "touchcancel"]) window.addEventListener(ev, release, { passive: true })
    el.addEventListener("pointerenter", (e) => {
      if ((e as PointerEvent).pointerType !== "mouse") return
      hovering = true
      if (!paused) stopHold()
    })
    el.addEventListener("pointerleave", (e) => {
      if ((e as PointerEvent).pointerType !== "mouse") return
      hovering = false
      schedule()
    })
    // Using the copy button counts as using a control; tapping the stage while it types shows the finished state.
    el.addEventListener("click", (e) => {
      const t = e.target as HTMLElement
      if (t.closest(".sl-chrome__slot")) {
        lastUser = Date.now()
        schedule()
      }
    })
    stage.addEventListener("click", (e) => {
      const t = e.target as HTMLElement
      if (t.closest("button, a, .sl-cmdrow")) return
      if (swiped) {
        // the click a mouse drag ends with: the swipe has already moved the show on
        swiped = false
        return
      }
      cancelFx()
      show(idx)
      lastUser = Date.now()
      finish(slides[idx])
      schedule()
    })

    // Swipe
    let sx = 0
    let sy = 0
    let swiped = false
    stage.addEventListener("pointerdown", (e) => {
      sx = e.clientX
      sy = e.clientY
    })
    stage.addEventListener("pointerup", (e) => {
      const dx = e.clientX - sx
      const dy = e.clientY - sy
      swiped = Math.abs(dx) > 48 && Math.abs(dy) < 40
      if (swiped) step(dx < 0 ? idx + 1 : idx - 1)
    })

    /**
     * Nothing plays until the show is about 40 % in view: before that the first step is an idle terminal (a blinking cursor
     * on an empty prompt), nothing types and no timer runs. Out of view (under 15 %) or in a hidden tab everything pauses
     * (typing, timers, scrolling, transitions) and it carries on where it stopped when it comes back; after more than 30 s away
     * it starts again from the first step.
     */
    const idleFrame = (s: HTMLElement) => {
      const list = steps(s)
      for (const e of list) {
        e.classList.remove("is-in", "is-beat", "is-pasted", "is-typing")
        if (e.dataset.t !== undefined) e.textContent = ""
        else e.classList.add("is-hid")
      }
      list.find((e) => e.dataset.t !== undefined)?.classList.add("is-typing", "is-beat")
      const fb = s.querySelector<HTMLElement>("[data-follow]")
      if (fb) {
        stopScroll(fb)
        fb.scrollTop = 0
        markScrolled(fb, false)
      }
    }
    let heldAnims: Animation[] = []
    let heldScroll: Array<[HTMLElement, number]> = []
    /** Holds the whole show exactly where it is: the waits keep what is left of them, the animations (effects, twists, the
     * blinking cursor, the meter) stop on their frame, a scroll stops where it is, and the rest timer keeps its remaining time. */
    const pauseAll = () => {
      if (paused) return
      paused = true
      el.dataset.paused = ""
      const now = performance.now()
      if (hold !== undefined) {
        window.clearTimeout(hold)
        hold = undefined
        holdLeft = Math.max(0, holdDue - now)
      }
      for (const t of timers) {
        window.clearTimeout(t.h)
        t.h = undefined
        t.ms = Math.max(0, t.ms - (now - t.start))
      }
      // (Not the pause button's own icon change: it has just started, and it must finish to show the play icon.)
      const pp = el.querySelector("[data-pp]")
      heldAnims = el.getAnimations({ subtree: true }).filter((a) => a.playState === "running" && !pp?.contains(((a.effect as KeyframeEffect | null)?.target ?? null) as Node | null))
      for (const a of heldAnims) a.pause()
      heldScroll = [...scrollTargets]
      for (const [b] of heldScroll) stopScroll(b)
    }
    /** Carries on from exactly where `pauseAll` held it. */
    const resumeAll = () => {
      if (!paused) return
      paused = false
      delete el.dataset.paused
      const now = performance.now()
      for (const t of timers) {
        t.start = now
        t.h = window.setTimeout(t.r, t.ms)
      }
      for (const a of heldAnims.splice(0)) {
        if (a.playState !== "paused") continue // finished or cancelled since (a control was used while paused)
        try {
          a.play()
        } catch {
          /* the animation is gone */
        }
      }
      for (const [b, to] of heldScroll.splice(0)) if (b.isConnected) scrollTo(b, to)
      if (holdLeft > 0 && !noAuto() && !ended) {
        const left = holdLeft
        holdLeft = 0
        hold = window.setTimeout(() => go(idx + 1), left)
        holdDue = now + left
      } else schedule()
    }
    /** Back to the very beginning: the first step, from its first frame. */
    const restart = () => {
      for (const t of [...timers]) {
        window.clearTimeout(t.h)
        timers.delete(t)
      }
      for (const a of heldAnims.splice(0)) a.cancel()
      heldScroll = []
      holdLeft = 0
      paused = false
      delete el.dataset.paused
      ended = false
      cancelFx()
      show(0)
      idleFrame(slides[0])
      go(0)
    }
    const sync = () => {
      if (noAuto() || !started) return
      const here = visible && !document.hidden
      if (!here && !awaySince) awaySince = Date.now()
      const should = here && !userPaused
      if (should && paused) {
        const long = awaySince > 0 && Date.now() - awaySince > 30000
        awaySince = 0
        if (long && !ended) restart()
        else resumeAll()
      } else if (!should && !paused) pauseAll()
      if (here) awaySince = 0
    }

    // The pause / play button (WCAG 2.2.2: a show that moves on by itself can be paused). Paused is the visitor's choice:
    // scrolling away and back, or another tab, does not lift it; only play does.
    const ppBtn = el.querySelector<HTMLButtonElement>("[data-pp]")
    const setBtn = () => {
      if (!ppBtn) return
      const off = userPaused || noAuto()
      ppBtn.dataset.state = off ? "play" : "pause"
      ppBtn.setAttribute("aria-label", off ? "Play slideshow" : "Pause slideshow")
      ppBtn.disabled = SLIDES[idx]?.id === "done" // the last card has its own Replay
    }
    const toggle = () => {
      if (SLIDES[idx].id === "done") return
      cue("toggle", { direction: userPaused || noAuto() ? "forward" : "back", emphasis: "subtle" })
      wakeDemo()
      if (userPaused || noAuto()) {
        userPaused = false
        if (reduced) autoReduced = true
        lastUser = 0 // play means now: the step's own rest, not the wait that follows a control
        hovering = false // the mouse that pressed Play is over the show: pressing Play overrides the rest-while-hovering
        setBtn()
        if (live) live.textContent = "Playing"
        if (!started) {
          started = true
          resumeAll()
          go(0)
          return
        }
        if (paused) sync()
        else schedule()
      } else {
        userPaused = true
        setBtn()
        if (live) live.textContent = "Paused"
        pauseAll()
      }
    }
    ppBtn?.addEventListener("click", toggle)
    // The speaker: sound for the whole page on or off, remembered. Turning it on also lets the show make its own sounds.
    const spk = el.querySelector<HTMLButtonElement>("[data-spk]")
    const setSpk = () => {
      if (!spk) return
      const on = soundOn()
      spk.setAttribute("aria-pressed", String(on))
      spk.dataset.state = on ? "on" : "off"
    }
    spk?.addEventListener("click", () => setSound(!soundOn()))
    onSoundChange(setSpk)
    setSpk()
    show(0)
    if (!reduced) idleFrame(slides[0])
    // "In view" is judged against what a phone can show: a stage that is taller than half the screen counts as in view when
    // 40 % of it, or half of the screen, shows; it counts as gone below 15 % of it AND below a fifth of the screen. Going
    // out is confirmed after a moment (the address bar of a phone sliding away makes the numbers flicker), so a quick
    // out-and-in never pauses anything, and nothing is ever hidden or cleared by it: pausing only stops the clocks.
    let goneTimer: number | undefined
    const onScreen = (entries: IntersectionObserverEntry[]) => {
      const e = entries[entries.length - 1]
      const h = e.isIntersecting ? e.intersectionRect.height : 0
      const ratio = h / (e.boundingClientRect.height || 1)
      if (ratio >= 0.4 || h >= window.innerHeight * 0.5) {
        window.clearTimeout(goneTimer)
        visible = true
        if (!started && !reduced && !userPaused) {
          started = true
          go(0)
          return
        }
        sync()
      } else if (ratio < 0.15 && h < window.innerHeight * 0.2) {
        if (!visible) return
        window.clearTimeout(goneTimer)
        goneTimer = window.setTimeout(() => {
          visible = false
          sync()
        }, 350)
      }
    }
    const io = new IntersectionObserver(onScreen, { threshold: Array.from({ length: 21 }, (_, i) => i / 20) })
    io.observe(stage)
    document.addEventListener("visibilitychange", sync)
    window.addEventListener("resize", () => fit(slides[idx]))
    document.fonts?.ready.then(() => fit(slides[idx]))
    if (reduced) finish(slides[0])
  })

  return (
    <section class="cp-wrap sl" id="how-it-works" aria-labelledby="sl-h" ref={root}>
      <h2 id="sl-h" class="cp-h2">
        <Icon name="rocket" />
        How it works
      </h2>
      <div class="sl-box" role="group" aria-roledescription="slideshow" aria-label={`From installing the server to a live site, in ${SLIDES.length - 1} steps, then a last card`}>
        <div class="sl-ppwrap">
          <button type="button" class="sl-pp sl-spk" data-spk data-state="on" aria-pressed="true" aria-label="Sound" title="Sound">
            <span data-i="on">
              <Icon name="volume-2" />
            </span>
            <span data-i="off">
              <Icon name="volume-x" />
            </span>
          </button>
          <button type="button" class="sl-pp" data-pp data-state="pause" aria-label="Pause slideshow">
            <span data-i="pause">
              <Icon name="pause" />
            </span>
            <span data-i="play">
              <Icon name="play" />
            </span>
          </button>
        </div>
        <div class="sl-stage" data-stage>
          <For each={SLIDES}>
            {(s, i) => (
              <div class={`sl-slide ${i() === 0 ? "is-active" : ""}`} data-slide={s.id} aria-hidden={i() === 0 ? "false" : "true"}>
                <div class="sl-cap">
                  <span class="sl-n" aria-hidden="true">
                    <b class="sl-n__t">{s.id === "done" ? <Icon name="check" /> : i() + 1}</b>
                  </span>
                  <h3>{s.title}</h3>
                  <p>{s.line}</p>
                </div>
                {s.body()}
              </div>
            )}
          </For>
          <Tree />
          <Cursor />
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
                    aria-label={s.id === "done" ? "Done: that's all" : `Step ${i() + 1} of ${SLIDES.length - 1}: ${s.title}`}
                    title={s.title}
                    aria-current={i() === 0 ? "step" : undefined}
                  >
                    <span class="sl-dot__n">
                      <b class="sl-dot__nt">{s.id === "done" ? <Icon name="flag" /> : i() + 1}</b>
                    </span>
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
        <style>{`.sl-slide{grid-area:auto!important;visibility:visible!important;margin-bottom:1.6rem}.sl-ctrl,.cp-copy,.sl-tree,.sl-cursor,.sl-ripple{display:none!important}.sl-stage{display:block!important}.sl-frame--term{height:auto!important}.sl-frame--term .sl-body{overflow:visible!important}`}</style>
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
.sl-n__t, .sl-dot__nt { display: block; font: inherit; line-height: 1; }
.sl-n { grid-row: 1 / span 2; width: 2.1rem; height: 2.1rem; display: grid; place-items: center; border-radius: 50%; background: var(--accent); color: #fff; font-family: var(--mono); font-size: 0.95rem; font-weight: 600; }
:is(.dark) .sl-n { color: #1a0f0a; }
.sl-cap h3 { margin: 0; color: var(--ink); font-size: 1.2rem; font-weight: 700; line-height: 1.2; }
.sl-cap p { margin: 0; color: var(--mute); font-size: 1rem; }

/* frames */
.sl-stage { --sl-h: 24.5rem; }
@media (min-width: 640px) { .sl-stage { --sl-h: 23rem; } }
.sl-frame { position: relative; isolation: isolate; max-width: 46rem; margin: 0 auto; border-radius: 18px; overflow: hidden; background: var(--term); color: var(--term-ink); text-align: left; box-shadow: 0 18px 40px -26px rgba(36, 26, 19, 0.55); height: var(--sl-h); }
.sl-frame--term { display: flex; flex-direction: column; }
.sl-frame--term .sl-body { flex: 1; min-height: 0; overflow: hidden; }
/* The soft fade at the top edge of a scrolled terminal is an overlay on the frame (never a mask on the scrolling box: iOS Safari
   repaints a masked scroll container blank while the page scrolls). */
.sl-frame::after { content: ""; position: absolute; left: 0; right: 0; top: 2.9rem; height: 1.6rem; pointer-events: none; opacity: 0; background: linear-gradient(to bottom, var(--term), transparent); transition: opacity 0.2s; z-index: 2; }
.sl-frame.is-scrolled::after { opacity: 1; }
:is(.dark) .sl-frame { box-shadow: 0 0 0 1px var(--line); }
.sl-chrome { --slot: 5.9rem; display: grid; grid-template-columns: var(--slot) 1fr var(--slot); align-items: center; height: 2.9rem; padding: 0 0.7rem 0 0.9rem; border-bottom: 1px solid rgba(255,255,255,0.09); flex: none; }
@media (max-width: 560px) { .sl-chrome { --slot: 2rem; grid-template-columns: 4rem 1fr var(--slot); } }
.sl-dots3 { display: inline-flex; gap: 0.38rem; }
.sl-dots3 i { width: 0.68rem; height: 0.68rem; border-radius: 50%; background: #5a4a3f; }
.sl-dots3 i:nth-child(1) { background: #e0674b; } .sl-dots3 i:nth-child(2) { background: #e3b04a; } .sl-dots3 i:nth-child(3) { background: #6dbb82; }
.sl-chrome__t { text-align: center; font-family: var(--mono); font-size: 0.78rem; color: var(--term-mute); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
/* The right slot is always the same size, with or without a button, so nothing moves when "Copy" becomes "Copied". */
.sl-chrome__slot { width: var(--slot); height: 1.85rem; display: flex; justify-content: flex-end; align-items: center; }
.sl-chrome .cp-copy { position: relative; width: 100%; min-width: 0; min-height: 0; height: 1.85rem; padding: 0 0.5rem; gap: 0.35rem; font-size: 0.82rem; border-radius: 9px; }
.sl-chrome .cp-copy::after { content: ""; position: absolute; inset: -0.55rem; } /* a 44 px target without a taller bar */
@media (max-width: 560px) { .sl-chrome .cp-copy { padding: 0; } }
.sl-body { padding: 0.95rem 1.05rem 1.1rem; font-family: var(--mono); font-size: clamp(0.8rem, 3.1vw, 0.94rem); line-height: 1.65; }
.sl-row { display: flex; align-items: flex-start; gap: 0.6rem; min-height: 1.65em; }
.sl-row code { font-size: inherit; white-space: pre-wrap; word-break: break-word; min-width: 0; }
.sl-p { color: var(--term-key); flex: none; user-select: none; -webkit-user-select: none; }
.sl-cmd { flex: 1; color: var(--term-ink); }
.sl-out { padding-left: 1.2rem; color: var(--term-mute); }
.sl-out--ok { color: var(--term-str); }
.sl-out--h { color: var(--term-ink); font-weight: 600; margin-top: 0.25rem; }
.sl-out--warn { color: #e3b04a; }
.sl-body[data-follow] .sl-out { padding-left: 0; }
.sl-ans { color: var(--term-ink); }
.sl-ans.is-typing::after { content: ""; display: inline-block; width: 0.6em; height: 1.1em; margin-left: 1px; vertical-align: -0.2em; background: var(--term-ink); }
.sl-hl { color: var(--accent); font-weight: 700; }
:is(.dark) .sl-hl { color: #ff8a6a; }
/* a long session (the wizard): a real terminal; lines are appended and the content scrolls up, the command included */
.sl-body[data-follow] { scroll-behavior: auto; }
.sl-body[data-follow] .sl-out code { padding-left: 2ch; text-indent: -2ch; }
/* a pasted line: the cursor blinks on the empty prompt, then the text lands all at once with a quick flash */
.sl-cmdrow { position: relative; }
.sl-cmdrow.is-flash::before { content: ""; position: absolute; inset: 0 0 0 1.5rem; border-radius: 4px; background: rgba(224, 103, 75, 0.45); pointer-events: none; animation: sl-paste 0.36s ease-out 1 both; }
@keyframes sl-paste { 0% { opacity: 1; } 100% { opacity: 0; } }
.sl-done { align-items: flex-start; gap: 0.45rem; margin-top: 0.2rem; padding-left: 0; }
.sl-done .cp-i { margin-top: 0.28em; flex: none; }
.sl-idle { margin-top: 0.25rem; }
.sl-slot::after { content: ""; display: inline-block; width: 0.6em; height: 1.1em; vertical-align: -0.2em; background: var(--term-ink); opacity: 0.85; }
.sl-cmd.is-beat::after { animation: sl-blink 0.9s steps(2, start) infinite; }
.sl-cmd.is-typing::after { content: ""; display: inline-block; width: 0.6em; height: 1.1em; margin-left: 1px; vertical-align: -0.2em; background: var(--term-ink); }
.is-hid { visibility: hidden; }

/* the config step: a terminal, an editor and the finished file share one box, so nothing moves between them */
.sl-cfg { display: grid; }
.sl-cfg > .sl-frame { grid-area: 1 / 1; width: 100%; }
.sl-cfg[data-cfg="card"] > :not(.sl-cfg__card), .sl-cfg[data-cfg="term"] > :not(.sl-cfg__term), .sl-cfg[data-cfg="nano"] > :not(.sl-cfg__nano) { visibility: hidden; }
.sl-frame--nano { display: flex; flex-direction: column; }
.sl-nano { flex: 1; min-height: 0; display: flex; flex-direction: column; font-family: var(--mono); font-size: clamp(0.8rem, 3.1vw, 0.94rem); line-height: 1.65; }
.sl-nano__text { flex: 1; min-height: 0; padding: 0.95rem 1.05rem 0; overflow: hidden; }
.sl-nl { display: flex; align-items: center; min-height: 1.65em; }
.sl-nl code { font-size: inherit; white-space: pre; }
.sl-nl .k { color: var(--term-key); } .sl-nl .s { color: var(--term-str); } .sl-nl .n { color: var(--term-num); }
.sl-ncur { display: none; width: 0.6em; height: 1.1em; background: var(--term-ink); opacity: 0.85; }
.sl-nl.is-cur .sl-ncur { display: inline-block; }
.sl-nano__status { text-align: center; color: var(--term-mute); font-size: 0.78em; padding: 0.25rem 0; }
.sl-nbar { display: flex; gap: 1.5rem; padding: 0.6rem 1.05rem 0.75rem; border-top: 1px solid rgba(255, 255, 255, 0.09); color: var(--term-mute); font-size: 0.76rem; }
.sl-nbar span { transition: color 0.12s; }
.sl-nbar b { margin-right: 0.35em; padding: 0 0.32em; border-radius: 3px; background: var(--term-ink); color: var(--term); font-weight: 700; transition: background-color 0.12s, color 0.12s; }
.sl-nbar[data-hl="o"] [data-k="o"], .sl-nbar[data-hl="x"] [data-k="x"] { color: var(--term-ink); }
.sl-nbar[data-hl="o"] [data-k="o"] b, .sl-nbar[data-hl="x"] [data-k="x"] b { background: var(--accent); color: #fff; }
/* The build line points at the Dockerfile in the file tree (the tree is outside this box: it only gets the matching highlight) */
.sl-line--ref { margin: 0 -0.4rem; padding: 0 0.4rem; border-radius: 7px; transition: background-color 0.25s; }
.sl-linkchip { margin-left: 0.9rem; display: inline-flex; align-items: center; gap: 0.1rem; align-self: center; padding: 0 0.55rem 0 0.2rem; border-radius: 999px; background: rgba(255, 255, 255, 0.08); color: var(--term-key); font-size: 0.78em; line-height: 1.5; opacity: 0; transition: opacity 0.25s; white-space: nowrap; }
.sl-linkchip .cp-i { width: 0.85rem; height: 0.85rem; vertical-align: 0; }
.sl-slide.is-linked .sl-line--ref { background: rgba(255, 255, 255, 0.06); }
.sl-slide.is-linked .sl-linkchip { opacity: 1; }
@media (max-width: 639px) { .sl-tree { transition: opacity 0.18s; } .sl-tree.is-away { opacity: 0 !important; } }
.sl-tree.is-ref li:first-child { background: var(--accent-soft); color: var(--ink); font-weight: 600; }
.sl-tree.is-ref li:first-child .cp-i { color: var(--accent); }

/* the file */
.sl-code { padding-top: 1.1rem; }
.sl-line { display: flex; gap: 1rem; }
.sl-ln { width: 1.2em; text-align: right; color: var(--term-mute); opacity: 0.6; user-select: none; -webkit-user-select: none; }
.sl-line .k { color: var(--term-key); } .sl-line .s { color: var(--term-str); } .sl-line .n { color: var(--term-num); }
.sl-line code { white-space: pre; }

/* the browser */
.sl-frame--browser { background: var(--card); color: #241a13; display: flex; flex-direction: column; }
.sl-frame--browser .sl-site { flex: 1; }
.sl-chrome--b { background: #efe4d3; border-bottom: 1px solid #dccdb7; }
:is(.dark) .sl-chrome--b { background: #2a2018; border-bottom-color: #3a2d24; }
.sl-url { display: flex; align-items: center; justify-content: center; gap: 0.4rem; padding: 0.3rem 0.7rem; border-radius: 999px; background: #fffaf2; color: #4a3b30; font-family: var(--mono); font-size: 0.78rem; min-width: 0; }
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
.cp-check path { stroke-dasharray: 24; stroke-dashoffset: 0; }

/* the result of a deploy */
.sl-result { display: flex; align-items: center; flex-wrap: wrap; gap: 0.45rem 0.6rem; width: fit-content; max-width: 100%; margin: 0.55rem 0 0.15rem; padding: 0.45rem 0.8rem 0.45rem 0.5rem; border-radius: 14px; background: rgba(127, 212, 154, 0.13); border: 1px solid rgba(127, 212, 154, 0.38); color: var(--term-str); font-family: var(--sans); }
.sl-result__ck { flex: none; width: 1.65rem; height: 1.65rem; display: grid; place-items: center; border-radius: 50%; background: #2b9a57; color: #fff; }
.sl-result__ck .cp-i { width: 1rem; height: 1rem; vertical-align: 0; }
.sl-result b { color: var(--term-ink); font-size: 1.02rem; font-weight: 700; letter-spacing: -0.01em; }
.sl-result__url { min-width: 0; padding: 0.12rem 0.65rem; border-radius: 999px; background: rgba(255, 255, 255, 0.09); color: var(--term-str); font-family: var(--mono); font-size: clamp(0.76rem, 3vw, 0.88rem); text-decoration: underline; text-decoration-color: rgba(127, 212, 154, 0.5); text-underline-offset: 3px; overflow-wrap: anywhere; }

/* controls */
.sl-ctrl { display: flex; align-items: center; justify-content: center; gap: 0.35rem; margin-top: 1.1rem; }
.sl-nav { flex: none; width: 2.75rem; height: 2.75rem; display: grid; place-items: center; border: 1.5px solid var(--line); border-radius: 12px; background: var(--card); color: var(--ink); cursor: pointer; transition: border-color 0.18s var(--ease), transform 0.18s var(--ease); }
.sl-nav:hover { border-color: var(--ink); }
.sl-nav:active { transform: translateY(1px); }
.sl-nav .cp-i { width: 1.25rem; height: 1.25rem; vertical-align: 0; }
.sl-box { position: relative; }
/* Pause / play: one button for the whole show, in the top right corner of the caption row (the captions keep room for it). */
.sl-ppwrap { position: absolute; top: 0; left: 0; right: 0; max-width: 46rem; margin: 0 auto; display: flex; justify-content: flex-end; pointer-events: none; z-index: 4; }
.sl-pp { pointer-events: auto; position: relative; width: 2.4rem; height: 2.4rem; display: grid; place-items: center; padding: 0; border: 1.5px solid var(--line); border-radius: 999px; background: var(--card); color: var(--ink); cursor: pointer; transition: border-color 0.18s var(--ease), opacity 0.18s var(--ease), transform 0.18s var(--ease); touch-action: manipulation; -webkit-tap-highlight-color: transparent; user-select: none; -webkit-user-select: none; }
.sl-pp::before { content: ""; position: absolute; inset: -0.2rem; } /* a 44 px tap target */
.sl-pp:hover { border-color: var(--ink); }
.sl-pp:active { transform: scale(0.94); }
.sl-pp:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
.sl-pp > span { grid-area: 1 / 1; display: grid; place-items: center; transition: opacity 0.16s var(--ease), transform 0.16s var(--ease); }
.sl-pp .cp-i { width: 0.95rem; height: 0.95rem; vertical-align: 0; }
.sl-pp [data-i="play"] .cp-i { transform: translateX(1px); } /* optical centre of the triangle */
.sl-pp[data-state="pause"] [data-i="play"], .sl-pp[data-state="play"] [data-i="pause"] { opacity: 0; transform: scale(0.55); }
.sl-pp:disabled { opacity: 0; pointer-events: none; }
.sl-ppwrap { gap: 0.5rem; }
.sl-spk[data-state="on"] [data-i="off"], .sl-spk[data-state="off"] [data-i="on"] { opacity: 0; transform: scale(0.55); }
.sl-spk[data-state="off"] { color: var(--mute); }
.sl-cap { padding-right: 5.9rem; }
/* While paused the meter (the line and the ring) stays frozen on its fill. */
.sl[data-paused] .sl-meter, .sl[data-paused] .sl-dot__n::after { animation-play-state: paused; }
@media (prefers-reduced-motion: reduce) { .sl-pp, .sl-pp > span { transition: none; } }
.sl-steps { list-style: none; margin: 0; padding: 0; display: flex; gap: 0; min-width: 0; }
.sl-dot { min-width: 1.8rem; min-height: 2.75rem; padding: 0 0.15rem; display: grid; place-items: center; border: 0; background: transparent; color: var(--mute); cursor: pointer; font: 600 0.85rem var(--mono); }
.sl-dot__n { width: 1.6rem; height: 1.6rem; display: grid; place-items: center; border-radius: 50%; border: 1.5px solid var(--line); transition: background-color 0.18s var(--ease), color 0.18s var(--ease), border-color 0.18s var(--ease); }
.sl-dot:hover .sl-dot__n { border-color: var(--ink); color: var(--ink); }
.sl-dot[aria-current="step"] .sl-dot__n { background: var(--accent); border-color: var(--accent); color: #fff; }
:is(.dark) .sl-dot[aria-current="step"] .sl-dot__n { color: #1a0f0a; }
.sl-dot__t { display: none; }
.sl-dot__nt .cp-i { width: 0.9rem; height: 0.9rem; vertical-align: 0; }
.sl-n__t .cp-i { width: 1.15rem; height: 1.15rem; vertical-align: 0; }
@media (min-width: 760px) {
  .sl-dot { grid-auto-flow: column; gap: 0.45rem; padding: 0 0.75rem; border-radius: 12px; font: 600 0.95rem var(--sans); }
  .sl-dot__n { width: 1.6rem; height: 1.6rem; font: 600 0.8rem var(--mono); }
  .sl-dot__t { display: inline; }
  .sl-dot[aria-current="step"] { color: var(--ink); }
}
@media (max-width: 520px) { .sl-dot { min-width: 1.45rem; padding: 0; } .sl-dot__n { width: 1.4rem; height: 1.4rem; font-size: 0.72rem; } .sl-dot__nt .cp-i { width: 0.8rem; height: 0.8rem; } }
@media (max-width: 350px) { .sl-ctrl { gap: 0.1rem; } .sl-nav { width: 2.4rem; } .sl-dot { min-width: 1.3rem; } .sl-dot__n { width: 1.25rem; height: 1.25rem; font-size: 0.68rem; } }
/* phones and small tablets: the controls are one full-width bar under the window: chevrons pinned to the edges, the
   nine steps spread evenly between them, each step a full-height (44 px) tap target. Layout only. */
@media (max-width: 759px) {
  .sl-ctrl { max-width: 46rem; margin-left: auto; margin-right: auto; gap: 0.4rem; justify-content: space-between; }
  .sl-steps { flex: 1; justify-content: space-between; }
  .sl-steps > li { flex: 1 1 0; display: flex; justify-content: center; min-width: 0; }
  .sl-dot { width: 100%; min-width: 0; min-height: 2.75rem; padding: 0; }
  .sl-nav { width: 2.75rem; height: 2.75rem; }
  .sl-dot__n { width: 1.55rem; height: 1.55rem; font-size: 0.76rem; }
}
@media (max-width: 350px) { .sl-ctrl { gap: 0.2rem; } .sl-nav { width: 2.6rem; height: 2.75rem; } .sl-dot__n { width: 1.3rem; height: 1.3rem; font-size: 0.68rem; } }

/* the last card: "That's all" (a plain card, the same height as every other step) */
.sl-frame--done { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 0.85rem; padding: 1.1rem 1rem; text-align: center; background: var(--card); color: var(--ink); border: 1.5px solid var(--line); box-shadow: none; }
.sl-confetti { position: absolute; inset: 0; overflow: hidden; pointer-events: none; z-index: 3; }
.sl-done__mark { position: relative; width: 6.2rem; height: 4.6rem; display: grid; place-items: center; flex: none; }
.sl-done__crab { width: 4.9rem; height: auto; color: var(--accent); }
.sl-done__ring { position: absolute; left: 50%; top: 50%; width: 4.6rem; height: 4.6rem; margin: -2.3rem 0 0 -2.3rem; border-radius: 50%; border: 2px solid #2b9a57; opacity: 0; pointer-events: none; }
.sl-done__ck { position: absolute; right: 0.05rem; bottom: -0.2rem; width: 1.9rem; height: 1.9rem; display: grid; place-items: center; border-radius: 50%; background: #2b9a57; color: #fff; box-shadow: 0 0 0 3px var(--card); }
.sl-done__ck .cp-i { width: 1.1rem; height: 1.1rem; }
.sl-done__t { margin: 0; font-size: clamp(1.05rem, 4.6vw, 1.3rem); font-weight: 650; letter-spacing: -0.01em; }
.sl-done__cta { display: flex; flex-wrap: wrap; justify-content: center; gap: 0.55rem; }
.sl-frame--done a.sl-btn--go { background: var(--accent); border-color: var(--accent); color: #fff; text-decoration: none; }
.sl-frame--done a.sl-btn--go:hover { filter: brightness(1.06); }
:is(.dark) .sl-frame--done a.sl-btn--go { color: #1a0f0a; }
.sl-replay { display: inline-flex; align-items: center; gap: 0.4rem; min-height: 2.75rem; padding: 0 0.8rem; border: 0; background: transparent; color: var(--mute); font: 600 0.9rem var(--sans); cursor: pointer; border-radius: 10px; touch-action: manipulation; -webkit-tap-highlight-color: transparent; user-select: none; -webkit-user-select: none; }
.sl-replay:hover { color: var(--ink); }
.sl-replay .cp-i { width: 1rem; height: 1rem; }
.sl-frame--done::after { display: none; }

/* the repo, as a small card that floats over the bottom-right corner inside the window (it takes no room of its own) */
.sl-tree { position: absolute; z-index: 4; right: max(0.9rem, calc((100% - 46rem) / 2 + 0.9rem)); bottom: 0.9rem; width: 16.6rem; padding: 0.45rem 0.6rem 0.5rem; border-radius: 14px; background: var(--card); color: var(--ink); border: 1.5px solid var(--line); box-shadow: 0 14px 30px -14px rgba(36, 26, 19, 0.55); font-family: var(--mono); font-size: 0.68rem; line-height: 1.45; pointer-events: none; opacity: 0; transform: translateY(8px) scale(0.96); }
@media (min-width: 640px) { .sl-tree { width: 11.2rem; font-size: 0.8rem; padding: 0.5rem 0.65rem 0.55rem; } }
.sl-tree__head { display: flex; align-items: center; gap: 0.4rem; padding-bottom: 0.3rem; margin-bottom: 0.15rem; border-bottom: 1px solid var(--line); font-weight: 600; }
.sl-tree__head .cp-i, .sl-tree li .cp-i { width: 0.9rem; height: 0.9rem; flex: none; vertical-align: 0; color: var(--accent); }
.sl-tree__st { position: relative; margin-left: auto; width: 0.95rem; height: 0.95rem; flex: none; }
.sl-spin { position: absolute; inset: 0; border-radius: 50%; border: 2px solid var(--line); border-top-color: var(--accent); opacity: 0; }
.sl-tree__st .sl-tree__ok { position: absolute; inset: 0; width: 100%; height: 100%; color: #2b9a57; opacity: 0; }
.sl-tree[data-load="spin"] .sl-spin { opacity: 1; }
.sl-tree[data-load="done"] .sl-tree__ok { opacity: 1; }
.sl-tree ul { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: 1fr 1fr; column-gap: 0.3rem; }
@media (min-width: 640px) { .sl-tree ul { grid-template-columns: 1fr; } }
.sl-tree li { position: relative; display: flex; align-items: center; gap: 0.3rem; padding: 0.08rem 0.25rem; border-radius: 7px; min-width: 0; white-space: nowrap; }
.sl-tree li .cp-i { color: var(--mute); }
/* a file that has not loaded yet is a grey bar */
.sl-tree li .sk { position: absolute; left: 1.45rem; right: 0.4rem; top: 50%; height: 0.55em; margin-top: -0.275em; border-radius: 4px; background: var(--line); }
.sl-tree li.is-in .sk, .sl-tree li.is-new .sk { display: none; }
.sl-tree li:not(.is-in):not(.is-new) .cp-i, .sl-tree li:not(.is-in):not(.is-new) .n { opacity: 0; }
.sl-tree li.is-new { opacity: 0; transform: translateX(-4px); }
.sl-tree__plus { margin-left: auto; color: var(--accent); font-weight: 700; opacity: 0; }
.sl-tree[data-step]:not([data-step="0"]) { opacity: 1; transform: none; }
.sl-tree[data-step="2"] .sl-tree__head { color: var(--accent); }
.sl-tree[data-step="3"] li.is-new { opacity: 1; transform: none; }
.sl-tree[data-step="3"] li.is-new { background: var(--accent-soft); color: var(--ink); font-weight: 600; }
.sl-tree[data-step="3"] li.is-new .cp-i { color: var(--accent); }
.sl-tree[data-step="3"] .sl-tree__plus { opacity: 1; }

/* the mouse pointer and its click */
.sl-cursor { position: absolute; left: 0; top: 0; z-index: 6; width: 22px; height: 26px; pointer-events: none; opacity: 0; filter: drop-shadow(0 2px 3px rgba(0, 0, 0, 0.45)); will-change: transform; }
.sl-cursor svg { display: block; transform-origin: 3px 2px; }
.sl-ripple { position: absolute; left: 0; top: 0; z-index: 5; width: 36px; height: 36px; margin: -18px 0 0 -18px; border-radius: 50%; border: 2px solid rgba(127, 212, 154, 0.9); pointer-events: none; opacity: 0; }
.sl-result__url.is-hover { background: rgba(255, 255, 255, 0.2); text-decoration-color: var(--term-str); }

/* the stage clips the windows while they pan or open, so nothing can leave the page */
.sl-stage { position: relative; overflow-x: clip; }

/* quick taps: no double-tap zoom on the controls, no text selection, no callout. Pinch zoom of the page is untouched. */
.sl-nav, .sl-dot, .sl-chrome .cp-copy { touch-action: manipulation; -webkit-tap-highlight-color: transparent; user-select: none; -webkit-user-select: none; -webkit-touch-callout: none; }
.sl-stage { touch-action: pan-y pinch-zoom; }

/* the meter: a thin line along the bottom of the window and a ring around the active step, filling while the show waits to
   move on (transform and a registered angle only: nothing here changes any size) */
.sl-meter { position: absolute; left: 0; right: 0; bottom: 0; height: 2px; background: var(--accent); opacity: 0; transform: scaleX(0); transform-origin: left center; pointer-events: none; z-index: 3; }
.sl-dot__n { position: relative; }
@property --sl-p { syntax: "<angle>"; inherits: false; initial-value: 0deg; }
@media (prefers-reduced-motion: no-preference) {
  .sl-slide.is-counting .sl-meter { opacity: 0.55; animation: sl-meter-fill var(--hold, 1.3s) linear forwards; }
  .sl-dot.is-counting .sl-dot__n::after { content: ""; position: absolute; inset: -4px; border-radius: 50%; pointer-events: none; opacity: 0.7;
    background: conic-gradient(var(--accent) var(--sl-p), transparent 0);
    -webkit-mask: radial-gradient(farthest-side, transparent calc(100% - 2px), #000 calc(100% - 1.5px));
    mask: radial-gradient(farthest-side, transparent calc(100% - 2px), #000 calc(100% - 1.5px));
    animation: sl-meter-ring var(--hold, 1.3s) linear forwards; }
}
@keyframes sl-meter-fill { to { transform: scaleX(1); } }
@keyframes sl-meter-ring { to { --sl-p: 360deg; } }

/* motion */
@media (prefers-reduced-motion: no-preference) {
  .sl-dot__n { transition: background-color 0.18s var(--ease), color 0.18s var(--ease), border-color 0.18s var(--ease), transform 0.24s var(--ease); }
  .sl-dot[aria-current="step"] .sl-dot__n { transform: scale(1.1); }
  .sl-slot::after { animation: sl-blink 1.1s steps(2, start) infinite; }
  .sl-toast.is-in { animation: sl-pop 0.26s cubic-bezier(0.2, 0.9, 0.3, 1.35) both; }
  .sl-toast.is-in .cp-check path { animation: sl-draw 0.28s ease-out 0.1s both; }
  .sl-slide.is-cfg-run .sl-cfg[data-cfg="nano"] .sl-cfg__nano { animation: sl-open 0.28s cubic-bezier(0.2, 0.9, 0.3, 1) both; }
  .sl-slide.is-cfg-run .sl-cfg[data-cfg="card"] .sl-cfg__card { animation: sl-open 0.26s cubic-bezier(0.2, 0.9, 0.3, 1) both; }
  .sl-tree.is-ref li:first-child { animation: sl-ref 0.9s ease-out 1; }
  .sl-result { transform-origin: left center; }
  .sl-result.is-in { animation: sl-result-in 0.26s cubic-bezier(0.2, 0.9, 0.3, 1.35) both, sl-ring 0.9s ease-out 0.2s 1; }
  .sl-result.is-in .sl-result__ck { animation: sl-ck-pop 0.26s cubic-bezier(0.2, 0.9, 0.3, 1.5) 0.06s both; }
  .sl-result.is-in .cp-check path { animation: sl-draw 0.28s ease-out 0.14s both; }
}
@keyframes sl-open { from { opacity: 0; transform: scale(0.985); } to { opacity: 1; transform: none; } }
@keyframes sl-ref { 0% { box-shadow: 0 0 0 0 rgba(224, 103, 75, 0.55); } 100% { box-shadow: 0 0 0 9px rgba(224, 103, 75, 0); } }
@keyframes sl-turn { to { transform: rotate(360deg); } }
@keyframes sl-shimmer { from { opacity: 0.55; } to { opacity: 1; } }
@keyframes sl-blink { to { visibility: hidden; } }
@keyframes sl-pop { from { opacity: 0; transform: translateY(6px) scale(0.8); } to { opacity: 1; transform: none; } }
@keyframes sl-result-in { from { opacity: 0; transform: scale(0.8); } to { opacity: 1; transform: none; } }
@keyframes sl-ck-pop { from { transform: scale(0); } to { transform: none; } }
@keyframes sl-draw { from { stroke-dashoffset: 24; } to { stroke-dashoffset: 0; } }
@keyframes sl-ring { 0% { box-shadow: 0 0 0 0 rgba(127, 212, 154, 0.5); } 100% { box-shadow: 0 0 0 12px rgba(127, 212, 154, 0); } }
`
