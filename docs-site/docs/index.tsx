import { For } from "solid-js"
import { withBasePath } from "@/utils/base-path"

export const sidebar = false
export const toc = false
export const title = "Crabploy"
export const description =
  "Self-hosted deploys, CLI-first. A small deploy tool in Rust that people and agents can drive."

/* ------------------------------------------------------------------ */
/* The deploy flow: one 20 second loop, driven only by CSS keyframes.   */
/* Each entry is a list of [percent of the loop, value] points.         */
/* ------------------------------------------------------------------ */

type Pts = [number, number][]

/** Visible from a to b (percent of the loop), fading in and out over one percent. */
const show = (a: number, b: number, level = 1): Pts => [
  [0, 0],
  [a - 1, 0],
  [a, level],
  [b, level],
  [b + 1, 0],
  [100, 0],
]

const OPACITY: Record<string, Pts> = {
  // The terminal in the laptop window
  t0: [[0, 1], [4, 1], [5, 0], [91, 0], [92, 1], [100, 1]],
  t1: show(6, 44),
  t1a: show(7, 21),
  t1b: show(22, 44),
  r1: show(46, 59),
  r2: show(48, 59),
  p1: show(61, 89),
  p3: show(65, 89),
  // Slot A (version 1)
  aG: [[0, 1], [30, 1], [33, 0.55], [45, 0.55], [47, 1], [100, 1]],
  aLive: [[0, 1], [27, 1], [28, 0], [46, 0], [47, 1], [100, 1]],
  aDrain: show(29, 32),
  aStby: show(33, 44),
  // Slot B (version 2)
  bG: [[0, 0], [15, 0], [17, 1], [45, 1], [47, 0.55], [88, 0.55], [91, 0], [100, 0]],
  bStart: show(16, 22),
  bHealth: show(23, 31),
  bLive: show(33, 44),
  bStop: show(47, 88),
  bAmber: show(16, 22),
  bGreen: [[0, 0], [22, 0], [23, 1], [88, 1], [90, 0], [100, 0]],
  // Slot C (the preview)
  cG: [[0, 0], [61, 0], [63, 1], [85, 1], [88, 0], [100, 0]],
  cMeta: show(63, 78),
  cGone: show(80, 87),
  // Traffic and the command line
  lA: [[0, 1], [27, 1], [29, 0], [46, 0], [48, 1], [100, 1]],
  lB: [[0, 0], [27, 0], [29, 1], [45, 1], [46.5, 0], [100, 0]],
  lC: [[0, 0], [62, 0], [64, 1], [85, 1], [87, 0], [100, 0]],
  cmd: [[0, 0], [5, 0], [6, 1], [14, 1], [16, 0], [44, 0], [45.5, 1], [50, 1], [52, 0], [60, 0], [61, 1], [66, 1], [68, 0], [100, 0]],
  // The list of steps under the diagram
  s1: show(6, 26),
  s2: show(27, 44),
  s3: show(46, 59),
  s4: show(61, 89),
}

const BAR: Pts = [[0, 0], [63, 0], [80, 1], [89, 1], [89.5, 0], [100, 0]]

function frames(): string {
  const out: string[] = []
  for (const [name, pts] of Object.entries(OPACITY)) {
    out.push(
      `@keyframes cp-k-${name}{${pts.map(([p, v]) => `${p}%{opacity:${v}}`).join("")}}`,
    )
  }
  out.push(`@keyframes cp-k-bar{${BAR.map(([p, v]) => `${p}%{transform:scaleX(${v})}`).join("")}}`)
  const classes = [...Object.keys(OPACITY), "bar"].map(
    (n) => `.cp-flow .k-${n}{animation:cp-k-${n} var(--dur) ease-in-out infinite}`,
  )
  return `${out.join("\n")}\n@media (prefers-reduced-motion: no-preference){\n${classes.join("\n")}\n.cp-s__hl{animation-duration:var(--dur)}\n}`
}

/* ------------------------------------------------------------------ */
/* Two layouts of the same diagram: wide (a row) and narrow (a column). */
/* ------------------------------------------------------------------ */

type Cfg = {
  id: string
  vb: string
  win: { x: number; y: number; w: number; h: number }
  tx: number
  ty: number[]
  dots: { y: number }
  cmd: string
  proxy: { x: number; y: number; w: number; h: number }
  lines: { a: string; b: string; c: string }
  frame: { x: number; y: number; w: number; h: number }
  flabel: { x: number; y: number }
  slotX: number
  slotW: number
  slotH: number
  cys: number[]
  dotX: number
  nameX: number
  dyName: number
  dySub: number
  metaX: number
  metaAnchor: "start" | "end"
  dyMeta: number
  barX: number
  barW: number
  dyBar: number
}

const WIDE: Cfg = {
  id: "h",
  vb: "0 0 1000 430",
  win: { x: 20, y: 130, w: 270, h: 170 },
  tx: 42,
  ty: [196, 222, 248],
  dots: { y: 146 },
  cmd: "M290 222 H350",
  proxy: { x: 350, y: 180, w: 130, h: 84 },
  lines: {
    a: "M480 222 C 524 222 524 112 566 112",
    b: "M480 222 C 524 222 524 216 566 216",
    c: "M480 222 C 524 222 524 320 566 320",
  },
  frame: { x: 540, y: 24, w: 440, h: 386 },
  flabel: { x: 566, y: 54 },
  slotX: 566,
  slotW: 388,
  slotH: 84,
  cys: [112, 216, 320],
  dotX: 594,
  nameX: 616,
  dyName: -5,
  dySub: 17,
  metaX: 930,
  metaAnchor: "end",
  dyMeta: -5,
  barX: 616,
  barW: 240,
  dyBar: 32,
}

const NARROW: Cfg = {
  id: "v",
  vb: "0 0 360 710",
  win: { x: 20, y: 10, w: 320, h: 140 },
  tx: 40,
  ty: [72, 98, 124],
  dots: { y: 27 },
  cmd: "M180 160 V196",
  proxy: { x: 110, y: 196, w: 140, h: 84 },
  lines: {
    a: "M180 280 V304 H26 V398 H46",
    b: "M180 280 V304 H26 V508 H46",
    c: "M180 280 V304 H26 V618 H46",
  },
  frame: { x: 12, y: 316, w: 336, h: 380 },
  flabel: { x: 40, y: 344 },
  slotX: 46,
  slotW: 290,
  slotH: 96,
  cys: [398, 508, 618],
  dotX: 70,
  nameX: 90,
  dyName: -10,
  dySub: 10,
  metaX: 90,
  metaAnchor: "start",
  dyMeta: 32,
  barX: 90,
  barW: 200,
  dyBar: 40,
}

function Packet(props: { d: string; dur?: string }) {
  return (
    <circle r="4.5" class="f-pk">
      <animateMotion
        dur={props.dur ?? "1.8s"}
        repeatCount="indefinite"
        path={props.d}
        calcMode="spline"
        keyTimes="0;1"
        keySplines="0.45 0 0.2 1"
      />
    </circle>
  )
}

function Flow(props: { c: Cfg }) {
  const c = props.c
  const slot = (i: number) => ({ y: c.cys[i] - c.slotH / 2, cy: c.cys[i] })
  const A = slot(0)
  const B = slot(1)
  const C = slot(2)

  const Slot = (p: { s: { y: number; cy: number }; cls: string; name: string; sub: string; children: any }) => (
    <g class={`f-slot ${p.cls}`}>
      <rect x={c.slotX} y={p.s.y} width={c.slotW} height={c.slotH} rx="14" class="f-card" />
      <circle cx={c.dotX} cy={p.s.cy} r="6" class="f-dot-base" />
      <text x={c.nameX} y={p.s.cy + c.dyName} class="f-name">
        {p.name}
      </text>
      <text x={c.nameX} y={p.s.cy + c.dySub} class="f-sub">
        {p.sub}
      </text>
      {p.children}
    </g>
  )

  const meta = (cls: string, y: number, text: string) => (
    <text x={c.metaX} y={y + c.dyMeta} text-anchor={c.metaAnchor} class={`f-meta k-${cls}`}>
      {text}
    </text>
  )

  return (
    <svg
      class={`cp-flow__svg cp-flow__svg--${c.id}`}
      viewBox={c.vb}
      role="img"
      aria-labelledby={`flow-t-${c.id} flow-d-${c.id}`}
    >
      <title id={`flow-t-${c.id}`}>How a Crabploy deploy goes</title>
      <desc id={`flow-d-${c.id}`}>
        A laptop runs crabploy deploy. The proxy on the server keeps sending traffic to version 1 while version 2 starts
        beside it. When version 2 passes its health check, traffic switches to it with no dropped requests. A rollback
        sends traffic back to version 1. A preview for a pull request starts on its own host, then expires and is
        removed. The same steps are listed in the text below the diagram.
      </desc>

      {/* the laptop's terminal */}
      <rect x={c.win.x} y={c.win.y} width={c.win.w} height={c.win.h} rx="16" class="f-term" />
      <circle cx={c.win.x + 20} cy={c.win.y + c.dots.y - c.win.y} r="5" class="f-tdot f-tdot--1" />
      <circle cx={c.win.x + 38} cy={c.win.y + c.dots.y - c.win.y} r="5" class="f-tdot" />
      <circle cx={c.win.x + 56} cy={c.win.y + c.dots.y - c.win.y} r="5" class="f-tdot" />
      <text x={c.win.x + c.win.w - 18} y={c.dots.y + 4} text-anchor="end" class="f-tlabel">
        your laptop
      </text>
      <g class="f-code">
        <text x={c.tx} y={c.ty[0]} class="k-t0">$ crabploy status</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-t0">hello  v1  healthy</text>

        <text x={c.tx} y={c.ty[0]} class="k-t1">$ crabploy deploy</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-t1a">pull · start · health</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-t1b">health ok · swap ok</text>

        <text x={c.tx} y={c.ty[0]} class="k-r1">$ crabploy rollback hello</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-r2">back to v1 · swap ok</text>

        <text x={c.tx} y={c.ty[0]} class="k-p1">$ crabploy deploy</text>
        <text x={c.tx} y={c.ty[1]} class="k-p1">{"\u00a0\u00a0\u00a0\u00a0--preview pr-42"}</text>
        <text x={c.tx} y={c.ty[2]} class="f-mut k-p3">pr-42.hello.example.com</text>
      </g>

      {/* command line from the laptop to the proxy */}
      <path d={c.cmd} class="f-rail" />
      <g class="k-cmd">
        <path d={c.cmd} class="f-hot" />
        <Packet d={c.cmd} dur="1.1s" />
      </g>

      {/* the proxy */}
      <rect x={c.proxy.x} y={c.proxy.y} width={c.proxy.w} height={c.proxy.h} rx="16" class="f-proxy" />
      <g transform={`translate(${c.proxy.x + c.proxy.w / 2 - 17} ${c.proxy.y + 8}) scale(0.53)`} class="f-crab">
        <CrabPaths />
      </g>
      <text x={c.proxy.x + c.proxy.w / 2} y={c.proxy.y + 58} text-anchor="middle" class="f-name f-name--sm">
        proxy
      </text>
      <text x={c.proxy.x + c.proxy.w / 2} y={c.proxy.y + 75} text-anchor="middle" class="f-sub f-sub--sm">
        TLS · routes
      </text>

      {/* traffic rails */}
      <path d={c.lines.a} class="f-rail" />
      <path d={c.lines.b} class="f-rail" />
      <path d={c.lines.c} class="f-rail f-rail--ghost" />
      <g class="k-lA">
        <path d={c.lines.a} class="f-hot" />
        <Packet d={c.lines.a} />
      </g>
      <g class="k-lB">
        <path d={c.lines.b} class="f-hot" />
        <Packet d={c.lines.b} />
      </g>
      <g class="k-lC">
        <path d={c.lines.c} class="f-hot f-hot--soft" />
        <Packet d={c.lines.c} />
      </g>

      {/* the server */}
      <rect x={c.frame.x} y={c.frame.y} width={c.frame.w} height={c.frame.h} rx="24" class="f-frame" />
      <text x={c.flabel.x} y={c.flabel.y} class="f-flabel">
        your server
      </text>

      {/* empty places, so the layout never jumps */}
      <rect x={c.slotX} y={B.y} width={c.slotW} height={c.slotH} rx="14" class="f-empty" />
      <rect x={c.slotX} y={C.y} width={c.slotW} height={c.slotH} rx="14" class="f-empty" />

      <Slot s={A} cls="k-aG" name="hello v1" sub="traefik/whoami:v1">
        <circle cx={c.dotX} cy={A.cy} r="6" class="f-dot f-dot--ok" />
        {meta("aLive", A.cy, "live")}
        {meta("aDrain", A.cy, "draining")}
        {meta("aStby", A.cy, "standby")}
      </Slot>

      <Slot s={B} cls="k-bG" name="hello v2" sub="traefik/whoami:v2">
        <circle cx={c.dotX} cy={B.cy} r="6" class="f-dot f-dot--amber k-bAmber" />
        <circle cx={c.dotX} cy={B.cy} r="6" class="f-dot f-dot--ok k-bGreen" />
        {meta("bStart", B.cy, "starting")}
        {meta("bHealth", B.cy, "health check ok")}
        {meta("bLive", B.cy, "live")}
        {meta("bStop", B.cy, "stopped")}
      </Slot>

      <Slot s={C} cls="k-cG" name="hello--pr-42" sub="pr-42.hello.example.com">
        <circle cx={c.dotX} cy={C.cy} r="6" class="f-dot f-dot--ok" />
        <rect x={c.barX} y={C.cy + c.dyBar} width={c.barW} height="4" rx="2" class="f-bar-bg" />
        <rect x={c.barX} y={C.cy + c.dyBar} width={c.barW} height="4" rx="2" class="f-bar k-bar" />
        {meta("cMeta", C.cy, "expires in 7d")}
        {meta("cGone", C.cy, "expired · removed")}
      </Slot>
    </svg>
  )
}

const STEPS = [
  { n: "1", t: "Deploy", b: "The new version starts beside the old one and has to pass its health check.", k: "s1" },
  { n: "2", t: "Switch", b: "Traffic moves to the new version and the old requests drain. If the check fails, nothing changes.", k: "s2" },
  { n: "3", t: "Roll back", b: "One command goes back to the previous version through the same health-checked switch.", k: "s3" },
  { n: "4", t: "Preview", b: "A pull request can get its own copy on its own host. The server removes it when it expires.", k: "s4" },
]

const COMMANDS = [
  ["deploy", "Ship the app in crabploy.toml: pull, health check, zero-downtime swap."],
  ["status", "What runs on the server, and any preview with its expiry."],
  ["rollback", "Back to the previous or a chosen version, through the same health-checked swap."],
  ["logs", "An app's logs. A multi-service app shows every service, prefixed with its name."],
  ["cleanup", "Remove the previews that have expired. Nothing that is not a preview is ever removed."],
  ["destroy", "Remove an app. Protected apps refuse without --force-protected."],
  ["login", "Log in with a username and password, or an API key. Saved per server."],
  ["key", "API keys for CI. Shown once, can expire, can be rerolled and revoked."],
]

const BUILT_IN = [
  ["Zero-downtime swaps", "A health check decides. A new version that never gets healthy is refused and the old one keeps serving."],
  ["Previews that expire", "Each one gets its label and expiry when it is created. A timer on the server removes it, even if your CI is gone."],
  ["Logins and API keys", "Admin and member roles, keys for CI, a log of who did what. The server stores only hashes."],
  ["Backups you can restore", "The server's own state and your databases go to a bucket, encrypted so the server cannot read them. A fresh VPS rebuilds from it."],
  ["Templates", "804 Dokploy templates converted. Of the 39 deployed in tests, 36 answered a request."],
]

const NOT_HERE = [
  "A dashboard in version 1. A small one, four screens, may come later.",
  "Clusters or automatic failover. Recovery is a backup and a fresh server.",
  "Building your images. You push an image; Crabploy runs it.",
  "Mounting the Docker socket into your apps.",
  "Charts and alerts. Link Beszel for that.",
]

const DRY_RUN = `{
  "app": {
    "domain": "hello.example.com",
    "health": "tcp",
    "image": "traefik/whoami",
    "name": "hello",
    "port": 80,
    "protected": false,
    "strategy": "bluegreen"
  },
  "dry_run": true,
  "env_names": [],
  "env_not_set": [],
  "ok": true,
  "registry_auth": false,
  "tag": "latest"
}`

export default function Page() {
  return (
    <div class="cp">
      <style>{frames()}</style>
      <style>{css}</style>

      <div class="cp-hero cp-wrap">
        <h1 class="cp-h1">
          Deploy to your own server, <span class="cp-h1__alt">from the terminal.</span>
        </h1>
        <p class="cp-lede">
          Crabploy is a small deploy tool written in Rust. A new version starts next to the old one, has to pass its
          health check, and only then gets traffic. If it fails, nothing changes.
        </p>
        <div class="cp-actions">
          <a class="cp-btn cp-btn--solid" href={withBasePath("/introduction")}>
            Read the docs
            <IconArrow />
          </a>
          <a class="cp-btn cp-btn--line" href="https://github.com/blankeos/crabploy" target="_blank" rel="noopener noreferrer">
            <IconGitHub />
            GitHub
            <span class="cp-sr">(opens in a new tab)</span>
          </a>
        </div>
        <p class="cp-status">
          <span class="cp-status__dot" aria-hidden="true" />
          Built and tested in Linux with real containers. Not yet run on a public server.{" "}
          <a href={withBasePath("/status")}>What is tested</a>
        </p>
      </div>

      <section class="cp-wrap cp-flow" aria-labelledby="flow-h">
        <h2 id="flow-h" class="cp-h2">
          The old version keeps serving until the new one is ready.
        </h2>
        <div class="cp-flow__stage">
          <Flow c={WIDE} />
          <Flow c={NARROW} />
        </div>
        <ol class="cp-steps">
          <For each={STEPS}>
            {(s) => (
              <li class="cp-s">
                <span class={`cp-s__hl k-${s.k}`} aria-hidden="true" />
                <span class="cp-s__n" aria-hidden="true">
                  {s.n}
                </span>
                <div>
                  <h3>{s.t}</h3>
                  <p>{s.b}</p>
                </div>
              </li>
            )}
          </For>
        </ol>
      </section>

      <section class="cp-wrap cp-two">
        <div>
          <h2 class="cp-h2">One small file.</h2>
          <p class="cp-p">
            Four lines are enough for one service. Several services, volumes, env and backups are more keys in the same
            file.
          </p>
          <figure class="cp-file">
            <figcaption>crabploy.toml</figcaption>
            <pre>
              <code>
                <span class="k">name</span>   = <span class="s">"hello"</span>
                {"\n"}
                <span class="k">image</span>  = <span class="s">"traefik/whoami"</span>
                {"\n"}
                <span class="k">domain</span> = <span class="s">"hello.example.com"</span>
                {"\n"}
                <span class="k">port</span>   = <span class="n">80</span>
                {"\n"}
                <span class="k">health</span> = <span class="s">"tcp"</span>
              </code>
            </pre>
          </figure>
        </div>
        <div>
          <h2 class="cp-h2">Made for agents too.</h2>
          <p class="cp-p">
            Every command takes <code>--json</code> and prints one JSON value per line. This is the real answer from{" "}
            <code>crabploy deploy --dry-run</code>. It checks the file and sends nothing.
          </p>
          <figure class="cp-file cp-file--dark">
            <figcaption>crabploy deploy --dry-run --json</figcaption>
            <pre>
              <code>{DRY_RUN}</code>
            </pre>
          </figure>
        </div>
      </section>

      <section class="cp-wrap">
        <h2 class="cp-h2">What it does.</h2>
        <ul class="cp-list">
          <For each={BUILT_IN}>
            {(x) => (
              <li>
                <h3>{x[0]}</h3>
                <p>{x[1]}</p>
              </li>
            )}
          </For>
        </ul>
      </section>

      <section class="cp-wrap cp-two cp-two--top">
        <div>
          <h2 class="cp-h2">Commands you will use.</h2>
          <dl class="cp-cmds">
            <For each={COMMANDS}>
              {(c) => (
                <>
                  <dt>crabploy {c[0]}</dt>
                  <dd>{c[1]}</dd>
                </>
              )}
            </For>
          </dl>
        </div>
        <div>
          <h2 class="cp-h2">Install is one paste.</h2>
          <p class="cp-p">
            One line on the server, one on your laptop. Both check a checksum first and are safe to run again.{" "}
            <code>&lt;release-url&gt;</code> is the release location, set in one place until it is published.
          </p>
          <figure class="cp-file cp-file--dark cp-file--wrap">
            <figcaption>on the server, as root</figcaption>
            <pre>
              <code>
                curl -fsSL &lt;release-url&gt;/install-server.sh | sudo sh -s -- --host deploy.example.com
              </code>
            </pre>
          </figure>
          <figure class="cp-file cp-file--dark cp-file--wrap">
            <figcaption>on your laptop</figcaption>
            <pre>
              <code>
                curl --proto '=https' --tlsv1.2 -LsSf &lt;release-url&gt;/crabploy-installer.sh | sh{"\n"}
                crabploy login https://deploy.example.com --code &lt;setup-code&gt;
              </code>
            </pre>
          </figure>
          <p class="cp-small">
            <a href={withBasePath("/install")}>Install in detail</a>
          </p>
        </div>
      </section>

      <section class="cp-wrap cp-two cp-two--top">
        <div>
          <h2 class="cp-h2">What it leaves out, on purpose.</h2>
          <ul class="cp-no">
            <For each={NOT_HERE}>{(t) => <li>{t}</li>}</For>
          </ul>
        </div>
        <div>
          <h2 class="cp-h2">Where it stands.</h2>
          <p class="cp-p">
            It is built and tested in Linux with real containers, a real S3 server, a real Postgres and a fresh Debian
            machine. That includes deploys, rollbacks, previews, logins, encrypted backups and a rebuild from them.
          </p>
          <p class="cp-p">
            It has not run on a public server with real DNS and a real Let's Encrypt certificate, and it has not been
            measured against another tool's memory use on one. The docs say, item by item, which is which.
          </p>
          <p class="cp-small">
            <a href={withBasePath("/status")}>What is tested</a> · <a href={withBasePath("/quickstart")}>Quickstart</a>
          </p>
        </div>
      </section>

      <div class="cp-foot cp-wrap">
        <CrabMark class="cp-foot__crab" />
        <p>
          Crabploy is open source. <a href="https://github.com/blankeos/crabploy">github.com/blankeos/crabploy</a>
        </p>
      </div>
    </div>
  )
}

function CrabPaths() {
  return (
    <g fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="round" stroke-linejoin="round">
      <path d="M18 27c-5-1-8-5-7-10 4 0 8 3 9 7" />
      <path d="M46 27c5-1 8-5 7-10-4 0-8 3-9 7" />
      <ellipse cx="32" cy="38" rx="15" ry="10" />
      <path d="M17 45l-4 5M24 48l-2 6M40 48l2 6M47 45l4 5" />
      <circle cx="26" cy="33" r="1.6" fill="currentColor" stroke="none" />
      <circle cx="38" cy="33" r="1.6" fill="currentColor" stroke="none" />
    </g>
  )
}

function CrabMark(props: { class?: string }) {
  return (
    <svg class={props.class} viewBox="0 0 64 64" aria-hidden="true">
      <CrabPaths />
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
.cp {
  --bg: #fbf5ec;
  --paper: #fffaf2;
  --ink: #241a13;
  --ink2: #4a3b30;
  --mute: #75655a;
  --line: #e6d9c6;
  --accent: #c2381f;
  --accent-soft: #fbe2d9;
  --ok: #2b7a49;
  --amber: #b46f0c;
  --term: #1f1712;
  --term-ink: #f3e8dc;
  --term-mute: #a99888;
  --term-key: #ffa98d;
  --term-str: #9fd8a9;
  --term-num: #f2c879;
  --card: #fffdf8;
  --ease: cubic-bezier(0.22, 0.8, 0.2, 1);
  --dur: 20s;
  --sans: "Bricolage Grotesque", ui-sans-serif, system-ui, sans-serif;
  --mono: "Geist Mono", ui-monospace, "SF Mono", Menlo, monospace;
  width: 100%;
  background: var(--bg);
  color: var(--ink2);
  font-family: var(--sans);
  font-size: 1.0625rem;
  line-height: 1.55;
  -webkit-font-smoothing: antialiased;
  padding-bottom: 2rem;
}
:is(.dark) .cp {
  --bg: #17110d;
  --paper: #1f1812;
  --ink: #f6ece0;
  --ink2: #d8ccbe;
  --mute: #a39182;
  --line: #3a2d24;
  --accent: #ff7d5b;
  --accent-soft: #3b2018;
  --ok: #7fd49a;
  --amber: #f0b55c;
  --term: #110c09;
  --card: #1f1812;
}
.cp *, .cp *::before, .cp *::after { box-sizing: border-box; }
.cp a { color: inherit; text-decoration-color: color-mix(in srgb, var(--accent) 55%, transparent); text-underline-offset: 0.22em; }
.cp a:hover { color: var(--accent); }
.cp :focus-visible { outline: 3px solid var(--accent); outline-offset: 3px; border-radius: 6px; }
.cp code { font-family: var(--mono); font-size: 0.88em; }
.cp-wrap { width: 100%; max-width: 1140px; margin: 0 auto; padding: 0 1.25rem; }
.cp-sr { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }

/* hero */
.cp-hero { padding-top: clamp(1.6rem, 4.5vw, 3rem); padding-bottom: 0; }
.cp-h1 {
  margin: 0; max-width: 26ch; color: var(--ink);
  font-size: clamp(2.6rem, 8.6vw, 4.5rem); font-weight: 750; line-height: 0.98; letter-spacing: -0.035em;
  text-wrap: balance;
}
.cp-h1__alt { color: var(--accent); }
.cp-lede { max-width: 38rem; margin: 1.1rem 0 0; font-size: clamp(1.05rem, 2.2vw, 1.22rem); color: var(--ink2); }
.cp-actions { display: flex; flex-wrap: wrap; gap: 0.7rem; margin-top: 1.4rem; }
.cp-btn {
  display: inline-flex; align-items: center; gap: 0.55rem; padding: 0.78rem 1.15rem; border-radius: 12px;
  font-weight: 600; font-size: 0.98rem; text-decoration: none; border: 1.5px solid transparent;
  transition: transform 0.18s var(--ease), background-color 0.18s var(--ease), border-color 0.18s var(--ease);
}
.cp-btn:active { transform: translateY(1px); }
.cp-btn--solid { background: var(--ink); color: var(--bg) !important; }
.cp-btn--solid:hover { background: var(--accent); }
.cp-btn--line { border-color: var(--line); color: var(--ink); background: var(--card); }
.cp-btn--line:hover { border-color: var(--ink); }
.cp-ico { width: 1rem; height: 1rem; flex: none; }
.cp-status { margin: 1rem 0 0; max-width: 42rem; font-size: 0.92rem; color: var(--mute); }
.cp-status__dot { display: inline-block; width: 0.6rem; height: 0.6rem; margin-right: 0.55rem; border-radius: 50%; border: 2px solid var(--amber); vertical-align: 0.04em; }

/* sections */
.cp section { padding-top: clamp(2.8rem, 7vw, 5rem); }
.cp-h2 { margin: 0 0 0.9rem; color: var(--ink); font-size: clamp(1.55rem, 4.4vw, 2.3rem); font-weight: 700; line-height: 1.08; letter-spacing: -0.025em; max-width: 24ch; text-wrap: balance; }
.cp-p { margin: 0 0 1rem; max-width: 34rem; }
.cp-small { margin: 1rem 0 0; font-size: 0.95rem; color: var(--mute); }
.cp-two { display: grid; gap: clamp(2rem, 5vw, 3.5rem); }
@media (min-width: 880px) { .cp-two { grid-template-columns: 1fr 1fr; } }

/* the flow */
.cp-flow { padding-top: clamp(1.4rem, 3vw, 2rem) !important; }
.cp-flow__stage { margin-top: 1rem; color: var(--ink); background: var(--paper); border: 1px solid var(--line); border-radius: 28px; padding: 1.2rem 0.8rem; }
@media (min-width: 820px) { .cp-flow__stage { padding: 1.6rem 1.4rem; } }
.cp-flow__svg { display: block; width: 100%; height: auto; overflow: visible; }
.cp-flow__svg--v { display: block; max-width: 420px; margin: 0 auto; }
.cp-flow__svg--h { display: none; }
@media (min-width: 820px) {
  .cp-flow__svg--h { display: block; }
  .cp-flow__svg--v { display: none; }
}
.cp-flow text { font-family: var(--sans); }
.f-term { fill: var(--term); }
.f-tdot { fill: #4a3c33; }
.f-tdot--1 { fill: var(--accent); }
.f-tlabel { font-family: var(--mono) !important; font-size: 11.5px; fill: #a99888; }
.f-code text { font-family: var(--mono); font-size: 14.5px; fill: var(--term-ink); }
.f-code .f-mut { fill: var(--term-mute); }
.f-proxy { fill: var(--card); stroke: var(--line); stroke-width: 2; }
.f-crab { color: var(--accent); }
.f-name { font-size: 17px; font-weight: 650; fill: var(--ink); }
.f-name--sm { font-size: 15px; }
.f-sub { font-family: var(--mono) !important; font-size: 12.5px; fill: var(--mute); }
.f-sub--sm { font-size: 11.5px; }
.f-meta { font-family: var(--mono) !important; font-size: 13px; fill: var(--ink2); }
.f-frame { fill: none; stroke: var(--line); stroke-width: 2; stroke-dasharray: 3 9; stroke-linecap: round; }
.f-flabel { font-size: 13px; letter-spacing: 0.14em; text-transform: uppercase; fill: var(--mute); font-weight: 600; }
.f-card { fill: var(--card); stroke: var(--line); stroke-width: 2; }
.f-empty { fill: none; stroke: var(--line); stroke-width: 1.5; stroke-dasharray: 4 7; opacity: 0.8; }
.f-dot-base { fill: none; }
.f-dot--ok { fill: var(--ok); }
.f-dot--amber { fill: var(--amber); }
.f-rail { fill: none; stroke: var(--line); stroke-width: 2.5; stroke-linecap: round; stroke-linejoin: round; }
.f-rail--ghost { opacity: 0.6; }
.f-hot { fill: none; stroke: var(--accent); stroke-width: 3; stroke-linecap: round; stroke-linejoin: round; opacity: 0.55; }
.f-hot--soft { opacity: 0.35; }
.f-pk { fill: var(--accent); }
.f-bar-bg { fill: var(--line); }
.f-bar { fill: var(--accent); transform-box: fill-box; transform-origin: left center; }

/* static look: what a reader sees without motion */
.cp-flow .k-t0, .cp-flow .k-t1a, .cp-flow .k-r1, .cp-flow .k-r2, .cp-flow .k-p1, .cp-flow .k-p3,
.cp-flow .k-aLive, .cp-flow .k-aDrain, .cp-flow .k-bStart, .cp-flow .k-bHealth, .cp-flow .k-bStop,
.cp-flow .k-bAmber, .cp-flow .k-cGone, .cp-flow .k-lA, .cp-flow .k-cmd { opacity: 0; }
.cp-flow .k-aG { opacity: 0.6; }
.cp-flow .k-bar { transform: scaleX(0.45); }
.cp-s__hl { opacity: 0; }

@media (prefers-reduced-motion: reduce) {
  .f-pk { display: none; }
}
@media (prefers-reduced-motion: no-preference) {
  .cp-hero > * { animation: cp-in 0.7s var(--ease) both; }
  .cp-hero > *:nth-child(2) { animation-delay: 0.07s; }
  .cp-hero > *:nth-child(3) { animation-delay: 0.14s; }
  .cp-hero > *:nth-child(4) { animation-delay: 0.2s; }
}
@keyframes cp-in { from { opacity: 0; transform: translateY(10px); } to { opacity: 1; transform: none; } }

/* steps under the diagram */
.cp-steps { list-style: none; margin: 1.6rem 0 0; padding: 0; display: grid; gap: 0.25rem; }
@media (min-width: 820px) { .cp-steps { grid-template-columns: repeat(4, 1fr); gap: 1rem; } }
.cp-s { position: relative; display: flex; gap: 0.8rem; padding: 0.9rem 0.9rem 0.9rem 1rem; border-radius: 14px; }
.cp-s__hl { position: absolute; inset: 0; border-radius: 14px; background: var(--accent-soft); z-index: 0; }
.cp-s > *:not(.cp-s__hl) { position: relative; z-index: 1; }
.cp-s__n { flex: none; width: 1.9rem; height: 1.9rem; border-radius: 50%; display: grid; place-items: center; font-family: var(--mono); font-size: 0.85rem; font-weight: 600; color: var(--accent); border: 1.5px solid var(--accent); }
.cp-s h3 { margin: 0.1rem 0 0.2rem; color: var(--ink); font-size: 1.05rem; font-weight: 700; }
.cp-s p { margin: 0; font-size: 0.95rem; color: var(--ink2); }

/* files */
.cp-file { margin: 0 0 1rem; border-radius: 16px; background: var(--term); color: var(--term-ink); overflow: hidden; max-width: 36rem; }
.cp-file figcaption { padding: 0.6rem 1rem; font-family: var(--mono); font-size: 0.78rem; color: var(--term-mute); border-bottom: 1px solid rgba(255,255,255,0.08); }
.cp-file pre { margin: 0; padding: 1rem; overflow-x: auto; font-family: var(--mono); font-size: 0.88rem; line-height: 1.65; -webkit-overflow-scrolling: touch; user-select: all; }
.cp-file code { font-size: inherit; }
.cp-file .k { color: var(--term-key); } .cp-file .s { color: var(--term-str); } .cp-file .n { color: var(--term-num); }
.cp-file--wrap pre { white-space: pre-wrap; word-break: break-word; }

/* list of what it does */
.cp-list { list-style: none; margin: 1.4rem 0 0; padding: 0; display: grid; border-top: 1.5px solid var(--ink); }
.cp-list li { padding: 1.1rem 0; border-bottom: 1px solid var(--line); display: grid; gap: 0.25rem; }
.cp-list h3 { margin: 0; color: var(--ink); font-size: 1.15rem; font-weight: 700; }
.cp-list p { margin: 0; max-width: 40rem; }
@media (min-width: 820px) { .cp-list li { grid-template-columns: 17rem 1fr; gap: 2rem; } }

/* commands */
.cp-two--top { align-items: start; }
.cp-cmds { margin: 1.2rem 0 0; display: grid; gap: 0; border-top: 1.5px solid var(--ink); }
.cp-cmds dt { margin: 0; padding-top: 0.85rem; font-family: var(--mono); font-size: 0.9rem; font-weight: 500; color: var(--ink); }
.cp-cmds dd { margin: 0.15rem 0 0; padding-bottom: 0.85rem; border-bottom: 1px solid var(--line); font-size: 0.97rem; }

/* not here */
.cp-no { list-style: none; margin: 1.2rem 0 0; padding: 0; border-top: 1.5px solid var(--ink); }
.cp-no li { padding: 0.8rem 0 0.8rem 1.6rem; border-bottom: 1px solid var(--line); position: relative; }
.cp-no li::before { content: ""; position: absolute; left: 0.1rem; top: 1.2rem; width: 0.7rem; height: 2px; background: var(--accent); }

.cp-foot { display: flex; align-items: center; gap: 0.8rem; padding-top: 4rem; padding-bottom: 1rem; color: var(--mute); font-size: 0.95rem; }
.cp-foot p { margin: 0; }
.cp-foot__crab { width: 2.2rem; height: 2.2rem; flex: none; color: var(--accent); }
`
