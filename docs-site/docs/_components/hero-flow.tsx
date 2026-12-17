/* The hero deploy-flow animation: inline SVG, driven only by CSS keyframes (no script, no canvas).
   One 14 second loop (with a rest at the end). Two layouts of the same drawing:
   - "wide" frames the centered hero text from the sides, the top and the bottom (screens of 1160px and up);
   - "tall" is a vertical flow shown under the hero on narrower screens.
   Design notes are in docs-site/DESIGN.md ("Hero flow"). */

const ICONS: Record<string, string> = {
 "circle-check": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><circle cx=\"12\" cy=\"12\" r=\"10\"/><path d=\"m16 9l-5.5 5.5L8 12\"/></g>",
 "undo-2": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M9 14L4 9l5-5\"/><path d=\"M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11\"/></g>",
 "git-pull-request": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><circle cx=\"18\" cy=\"18\" r=\"3\"/><circle cx=\"6\" cy=\"6\" r=\"3\"/><path d=\"M13 6h3a2 2 0 0 1 2 2v7M6 9v12\"/></g>",
 "timer": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M10 2h4m-2 12l3-3\"/><circle cx=\"12\" cy=\"14\" r=\"8\"/></g>",
 "server": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><rect width=\"20\" height=\"8\" x=\"2\" y=\"2\" rx=\"2\" ry=\"2\"/><rect width=\"20\" height=\"8\" x=\"2\" y=\"14\" rx=\"2\" ry=\"2\"/><path d=\"M6 6h.01M6 18h.01\"/></g>",
 "rocket": "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\"><path d=\"M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09\"/><path d=\"M9 12a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.4 22.4 0 0 1-4 2z\"/><path d=\"M9 12H4s.55-3.03 2-4c1.62-1.08 5 .05 5 .05\"/></g>",
 "x": "<path fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"2\" d=\"M18 6L6 18M6 6l12 12\"/>"
}

type Pts = [number, number][]

/** Visible from a to b (percent of the loop), with a one percent fade at each end. */
const show = (a: number, b: number, level = 1): Pts => [[0, 0], [a - 1, 0], [a, level], [b, level], [b + 1, 0], [100, 0]]

/* Opacity by element. Percent of the 14 s loop: 1% is 0.14 s.
   Beats: 8-20 deploy, 20-34 new version starts, 34-44 health check, 44-54 traffic switches,
   54-66 rollback, 66-90 preview that expires, 91-100 rest. */
const OPACITY: Record<string, Pts> = {
  // terminal lines
  t0: [[0, 1], [6, 1], [8, 0], [92, 0], [94, 1], [100, 1]],
  t1: show(8, 53),
  t1a: show(10, 33),
  t1b: show(34, 53),
  t2: show(54, 65),
  t2b: show(56, 65),
  t3: show(67, 90),
  t3b: show(69, 90),
  // slot v1
  aG: [[0, 1], [44, 1], [47, 0.5], [53, 0.5], [57, 1], [100, 1]],
  aLive: [[0, 1], [44, 1], [45, 0], [57, 0], [58, 1], [100, 1]],
  aStby: show(46, 55),
  // slot v2
  bG: [[0, 0], [19, 0], [21, 1], [55, 1], [58, 0.45], [88, 0.45], [92, 0], [100, 0]],
  bStart: show(21, 33),
  bHealth: show(34, 43),
  bLive: show(45, 54),
  bStop: show(57, 89),
  bAmber: show(21, 33),
  bGreen: [[0, 0], [33, 0], [34, 1], [88, 1], [91, 0], [100, 0]],
  chk: show(35, 54),
  // traffic rails (hot overlay) and the command pulse
  lA: [[0, 1], [43, 1], [45, 0], [56, 0], [58, 1], [100, 1]],
  lB: [[0, 0], [43, 0], [45, 1], [54, 1], [56, 0], [100, 0]],
  lC: show(70, 86, 0.9),
  rb: show(55, 64),
  // slot C (the preview) and its node on the left
  cG: [[0, 0], [70, 0], [72, 1], [86, 1], [89, 0], [100, 0]],
  prHot: show(66, 90),
  clock: show(73, 85),
  gone: show(86, 90),
  cMeta: show(73, 80),
  cMeta2: show(80, 86),
  // the steps list under the page's flow section
  s1: show(8, 20),
  s2: show(21, 33),
  s3: show(34, 43),
  s4: show(44, 54),
  s5: show(55, 65),
  s6: show(66, 90),
}

/* Pulses travel along a path (pathLength 100). Each window [a, b] is one trip. */
const trips = (from: number, to: number, len: number, gap = 0): [number, number][] => {
  const out: [number, number][] = []
  for (let a = from; a + len <= to; a += len + gap) out.push([a, a + len])
  return out
}
const PULSES: Record<string, [number, number][]> = {
  pCmd: [[9, 17], [54.5, 60], [67, 74]],
  pDeploy: [[17.5, 21]],
  pA: [...trips(1, 43, 6), ...trips(58, 92, 6)],
  pB: [[46, 50], [50.5, 54.5]],
  pPv: [[70, 78]],
}
const RING: Pts = [[0, 100], [73, 100], [85, 0], [100, 0]]

function frames(): string {
  const out: string[] = []
  const names: string[] = []
  for (const [n, pts] of Object.entries(OPACITY)) {
    out.push(`@keyframes cp-k-${n}{${pts.map(([p, v]) => `${p}%{opacity:${v}}`).join("")}}`)
    names.push(n)
  }
  for (const [n, wins] of Object.entries(PULSES)) {
    const pts: string[] = [`0%{opacity:0;stroke-dashoffset:5}`]
    for (const [a, b] of wins) {
      pts.push(`${Math.max(a - 0.05, 0.05)}%{opacity:0;stroke-dashoffset:5}`)
      pts.push(`${a}%{opacity:1;stroke-dashoffset:5}`)
      pts.push(`${b}%{opacity:1;stroke-dashoffset:-100}`)
      pts.push(`${b + 0.05}%{opacity:0;stroke-dashoffset:-100}`)
    }
    pts.push(`100%{opacity:0;stroke-dashoffset:5}`)
    out.push(`@keyframes cp-k-${n}{${pts.join("")}}`)
    names.push(n)
  }
  out.push(`@keyframes cp-k-ring{${RING.map(([p, v]) => `${p}%{stroke-dashoffset:${v}}`).join("")}}`)
  names.push("ring")
  const play = names.map((n) => `.cp-flow .k-${n}{animation:cp-k-${n} var(--dur) var(--flow-ease) infinite}`).join("\n")
  const steps = ["s1", "s2", "s3", "s4", "s5", "s6"]
    .map((s, i) => `.cp-steps .cp-s:nth-child(${i + 1})::before{animation:cp-k-${s} var(--dur) var(--flow-ease) infinite}`)
    .join("\n")
  const pause = `.cp-flowbg:hover *, .cp-flowtall:hover *{animation-play-state:paused !important}`
  return `${out.join("\n")}\n@media (prefers-reduced-motion: no-preference){\n.cp-flow{--dur:14s;--flow-ease:ease-in-out}\n${play}\n${steps}\n${pause}\n}`
}

/* ---------------------------------------------------------------- geometry */

type Cfg = {
  id: string
  vb: string
  term: { x: number; y: number; w: number; h: number }
  tx: number
  ty: number[]
  tdy: number
  cmd: string
  proxy: { x: number; y: number; w: number; h: number }
  toV1: string
  toV2: string
  pv: string
  frame: { x: number; y: number; w: number; h: number }
  flabel: { x: number; y: number }
  slotX: number
  slotW: number
  slotH: number
  cys: number[]
  dotDx: number
  nameDx: number
  nameDy: number
  metaDy: number
  iconDx: number
  pr: { x: number; y: number; w: number; h: number }
  chip: { x: number; y: number }
  barDy: number
  barW: number
}

const WIDE: Cfg = {
  id: "w",
  vb: "0 0 1200 720",
  term: { x: 28, y: 252, w: 252, h: 150 },
  tx: 50,
  ty: [322, 350, 378],
  tdy: 276,
  cmd: "M154 252 V48 H760",
  proxy: { x: 760, y: 20, w: 130, h: 56 },
  toV1: "M890 48 H906 V190 H948",
  toV2: "M890 48 H906 V320 H948",
  pv: "M123 640 V684 H1052 V500",
  frame: { x: 930, y: 96, w: 244, h: 544 },
  flabel: { x: 952, y: 124 },
  slotX: 948,
  slotW: 208,
  slotH: 100,
  cys: [190, 320, 450],
  dotDx: 22,
  nameDx: 40,
  nameDy: -6,
  metaDy: 18,
  iconDx: 170,
  pr: { x: 28, y: 580, w: 190, h: 60 },
  chip: { x: 906, y: 255 },
  barDy: 0,
  barW: 0,
}

const TALL: Cfg = {
  id: "t",
  vb: "0 0 360 690",
  term: { x: 20, y: 10, w: 320, h: 110 },
  tx: 42,
  ty: [64, 88, 112],
  tdy: 28,
  cmd: "M180 120 V150",
  proxy: { x: 110, y: 150, w: 140, h: 50 },
  toV1: "M180 200 V222 H26 V304 H44",
  toV2: "M180 200 V222 H26 V412 H44",
  pv: "M105 630 V566",
  frame: { x: 10, y: 226, w: 340, h: 380 },
  flabel: { x: 40, y: 250 },
  slotX: 44,
  slotW: 286,
  slotH: 92,
  cys: [304, 412, 520],
  dotDx: 22,
  nameDx: 40,
  nameDy: -6,
  metaDy: 18,
  iconDx: 248,
  pr: { x: 20, y: 630, w: 170, h: 50 },
  chip: { x: 26, y: 358 },
  barDy: 0,
  barW: 0,
}

function Ic(props: { name: string; x: number; y: number; s?: number; class?: string }) {
  return (
    <g
      class={props.class}
      transform={`translate(${props.x} ${props.y}) scale(${props.s ?? 1})`}
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      innerHTML={ICONS[props.name]}
    />
  )
}

function Crab(props: { x: number; y: number; s: number }) {
  return (
    <g transform={`translate(${props.x} ${props.y}) scale(${props.s})`} class="f-crab" fill="none" stroke="currentColor" stroke-width="4" stroke-linecap="round" stroke-linejoin="round">
      <path d="M18 27c-5-1-8-5-7-10 4 0 8 3 9 7" />
      <path d="M46 27c5-1 8-5 7-10-4 0-8 3-9 7" />
      <ellipse cx="32" cy="38" rx="15" ry="10" />
      <path d="M17 45l-4 5M24 48l-2 6M40 48l2 6M47 45l4 5" />
      <circle cx="26" cy="33" r="1.8" fill="currentColor" stroke="none" />
      <circle cx="38" cy="33" r="1.8" fill="currentColor" stroke="none" />
    </g>
  )
}

export function FlowSvg(props: { layout: "wide" | "tall" }) {
  const c = props.layout === "wide" ? WIDE : TALL
  const slot = (i: number) => ({ y: c.cys[i] - c.slotH / 2, cy: c.cys[i] })
  const A = slot(0)
  const B = slot(1)
  const C = slot(2)
  const metaX = c.slotX + c.nameDx
  const iconX = c.slotX + c.iconDx
  const pulse = (d: string, k: string) => <path d={d} pathLength="100" class={`f-pulse k-${k}`} />
  const meta = (k: string, cy: number, text: string) => (
    <text x={metaX} y={cy + c.metaDy} class={`f-meta k-${k}`}>
      {text}
    </text>
  )
  const Card = (p: { s: { y: number; cy: number }; cls: string; name: string; children?: any }) => (
    <g class={`f-slot ${p.cls}`}>
      <rect x={c.slotX} y={p.s.y} width={c.slotW} height={c.slotH} rx="16" class="f-card" />
      <text x={metaX} y={p.s.cy + c.nameDy} class="f-name">
        {p.name}
      </text>
      {p.children}
    </g>
  )

  return (
    <svg class={`cp-flow cp-flow--${c.id}`} viewBox={c.vb} role="img" aria-labelledby={`hf-t-${c.id} hf-d-${c.id}`}>
      <title id={`hf-t-${c.id}`}>How a Crabploy deploy goes</title>
      <desc id={`hf-d-${c.id}`}>
        A laptop runs crabploy deploy. The proxy on the server keeps sending traffic to version 1 while version 2 starts
        beside it. When version 2 is healthy, traffic switches to it with no downtime. A rollback sends traffic back to
        version 1. A pull request preview starts on its own address, then expires and is removed. The same steps are
        listed as text on the page.
      </desc>

      {/* laptop terminal */}
      <rect x={c.term.x - 16} y={c.term.y + c.term.h - 4} width={c.term.w + 32} height="14" rx="7" class="f-term f-base" />
      <rect x={c.term.x} y={c.term.y} width={c.term.w} height={c.term.h} rx="18" class="f-term" />
      <circle cx={c.term.x + 22} cy={c.term.y + 22} r="5" class="f-tdot f-tdot--1" />
      <circle cx={c.term.x + 40} cy={c.term.y + 22} r="5" class="f-tdot" />
      <circle cx={c.term.x + 58} cy={c.term.y + 22} r="5" class="f-tdot" />
      <g class="f-code">
        <text x={c.tx} y={c.ty[0]} class="k-t0">$ crabploy status</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-t0">v1 live</text>

        <text x={c.tx} y={c.ty[0]} class="k-t1">$ crabploy deploy</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-t1a">pull · start</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-t1b">health ok · swap</text>

        <text x={c.tx} y={c.ty[0]} class="k-t2">$ crabploy rollback</text>
        <text x={c.tx} y={c.ty[1]} class="f-mut k-t2b">back to v1</text>

        <text x={c.tx} y={c.ty[0]} class="k-t3">$ crabploy deploy</text>
        <text x={c.tx} y={c.ty[1]} class="k-t3">{"  --preview pr-42"}</text>
        <text x={c.tx} y={c.ty[2]} class="f-mut k-t3b">pr-42.example.com</text>
      </g>

      {/* rails (faint), then the lit traffic and the pulses */}
      <path d={c.cmd} class="f-rail" />
      <path d={c.toV1} class="f-rail" />
      <path d={c.toV2} class="f-rail" />
      <path d={c.pv} class="f-rail" />
      <g class="k-lA">
        <path d={c.toV1} class="f-hot" />
      </g>
      <g class="k-lB">
        <path d={c.toV2} class="f-hot" />
      </g>
      <g class="k-lC">
        <path d={c.pv} class="f-hot f-hot--soft" />
      </g>
      {pulse(c.cmd, "pCmd")}
      {pulse(c.toV2, "pDeploy")}
      {pulse(c.toV1, "pA")}
      {pulse(c.toV2, "pB")}
      {pulse(c.pv, "pPv")}

      {/* proxy */}
      <rect x={c.proxy.x} y={c.proxy.y} width={c.proxy.w} height={c.proxy.h} rx="16" class="f-proxy" />
      <Crab x={c.proxy.x + 12} y={c.proxy.y + c.proxy.h / 2 - 15} s={0.47} />
      <text x={c.proxy.x + 52} y={c.proxy.y + c.proxy.h / 2 + 6} class="f-name f-name--sm">
        proxy
      </text>

      {/* the server */}
      <rect x={c.frame.x} y={c.frame.y} width={c.frame.w} height={c.frame.h} rx="26" class="f-frame" />
      <Ic name="server" x={c.flabel.x} y={c.flabel.y - 16} s={0.75} class="f-flabel-i" />
      <text x={c.flabel.x + 24} y={c.flabel.y} class="f-flabel">
        server
      </text>
      <rect x={c.slotX} y={B.y} width={c.slotW} height={c.slotH} rx="16" class="f-empty" />
      <rect x={c.slotX} y={C.y} width={c.slotW} height={c.slotH} rx="16" class="f-empty" />

      <Card s={A} cls="k-aG" name="v1">
        <circle cx={c.slotX + c.dotDx} cy={A.cy} r="6" class="f-dot f-dot--ok" />
        {meta("aLive", A.cy, "live")}
        {meta("aStby", A.cy, "standby")}
      </Card>

      <Card s={B} cls="k-bG" name="v2">
        <circle cx={c.slotX + c.dotDx} cy={B.cy} r="6" class="f-dot f-dot--amber k-bAmber" />
        <circle cx={c.slotX + c.dotDx} cy={B.cy} r="6" class="f-dot f-dot--ok k-bGreen" />
        {meta("bStart", B.cy, "starting")}
        {meta("bHealth", B.cy, "healthy")}
        {meta("bLive", B.cy, "live")}
        {meta("bStop", B.cy, "stopped")}
        <Ic name="circle-check" x={iconX} y={B.cy - 12} class="f-ok k-chk" />
      </Card>

      <Card s={C} cls="k-cG" name="pr-42">
        <circle cx={c.slotX + c.dotDx} cy={C.cy} r="6" class="f-dot f-dot--ok" />
        {meta("cMeta", C.cy, "expires 7d")}
        {meta("cMeta2", C.cy, "expiring")}
        {meta("gone", C.cy, "removed")}
        <g class="k-clock">
          <circle cx={iconX + 12} cy={C.cy} r="17" class="f-ring-bg" />
          <circle cx={iconX + 12} cy={C.cy} r="17" class="f-ring k-ring" pathLength="100" transform={`rotate(-90 ${iconX + 12} ${C.cy})`} />
          <Ic name="timer" x={iconX} y={C.cy - 12} s={1} class="f-warn" />
        </g>
        <Ic name="x" x={iconX} y={C.cy - 12} class="f-mute k-gone" />
      </Card>

      {/* the rollback marker */}
      <g class="k-rb">
        <circle cx={c.chip.x} cy={c.chip.y} r="16" class="f-chip" />
        <Ic name="undo-2" x={c.chip.x - 10} y={c.chip.y - 10} s={0.83} class="f-accent" />
      </g>

      {/* the pull request */}
      <rect x={c.pr.x} y={c.pr.y} width={c.pr.w} height={c.pr.h} rx="16" class="f-proxy" />
      <rect x={c.pr.x} y={c.pr.y} width={c.pr.w} height={c.pr.h} rx="16" class="f-pr-hot k-prHot" />
      <Ic name="git-pull-request" x={c.pr.x + 16} y={c.pr.y + c.pr.h / 2 - 12} class="f-accent" />
      <text x={c.pr.x + 52} y={c.pr.y + c.pr.h / 2 + 6} class="f-name f-name--sm">
        pull request
      </text>
    </svg>
  )
}

export const flowCss = `
.cp-flow { display: block; width: 100%; height: auto; overflow: visible; color: var(--ink); }
.cp-flow text { font-family: var(--sans); }
.f-term { fill: var(--term); }
.f-base { opacity: 0.8; }
.f-tdot { fill: #4a3c33; } .f-tdot--1 { fill: var(--accent); }
.f-code text { font-family: var(--mono); font-size: 15px; fill: var(--term-ink); }
.f-code .f-mut { fill: var(--term-mute); }
.f-proxy { fill: var(--card); stroke: var(--line); stroke-width: 2; }
.f-crab { color: var(--accent); }
.f-name { font-size: 18px; font-weight: 650; fill: var(--ink); }
.f-name--sm { font-size: 16px; }
.f-meta { font-family: var(--mono) !important; font-size: 13px; fill: var(--ink2); }
.f-frame { fill: none; stroke: var(--line); stroke-width: 2; stroke-dasharray: 3 9; stroke-linecap: round; }
.f-flabel { font-family: var(--mono) !important; font-size: 13px; letter-spacing: 0.12em; text-transform: uppercase; fill: var(--mute); }
.f-flabel-i { color: var(--mute); }
.f-card { fill: var(--card); stroke: var(--line); stroke-width: 2; }
.f-empty { fill: none; stroke: var(--line); stroke-width: 1.5; stroke-dasharray: 4 7; opacity: 0.9; }
.f-dot--ok { fill: var(--ok); } .f-dot--amber { fill: var(--amber); }
.f-ok { color: var(--ok); } .f-warn { color: var(--amber); } .f-accent { color: var(--accent); } .f-mute { color: var(--mute); }
.f-rail { fill: none; stroke: var(--line); stroke-width: 3; stroke-linecap: round; stroke-linejoin: round; }
.f-hot { fill: none; stroke: var(--accent); stroke-width: 3; stroke-linecap: round; stroke-linejoin: round; opacity: 0.55; }
.f-hot--soft { opacity: 0.4; }
.f-pulse { fill: none; stroke: var(--accent); stroke-width: 5; stroke-linecap: round; stroke-dasharray: 5 400; stroke-dashoffset: 5; opacity: 0; }
.f-chip { fill: var(--card); stroke: var(--accent); stroke-width: 2; }
.f-ring-bg { fill: none; stroke: var(--line); stroke-width: 3; }
.f-ring { fill: none; stroke: var(--amber); stroke-width: 3; stroke-linecap: round; stroke-dasharray: 100; stroke-dashoffset: 30; }
.f-pr-hot { fill: none; stroke: var(--accent); stroke-width: 2.5; opacity: 0; }

/* the still version: what a reader sees without motion */
.cp-flow .k-t0, .cp-flow .k-t1a, .cp-flow .k-t2, .cp-flow .k-t2b, .cp-flow .k-t3, .cp-flow .k-t3b,
.cp-flow .k-aLive, .cp-flow .k-bStart, .cp-flow .k-bHealth, .cp-flow .k-bStop, .cp-flow .k-bAmber,
.cp-flow .k-lA, .cp-flow .k-cMeta2, .cp-flow .k-gone { opacity: 0; }
.cp-flow .k-aG { opacity: 0.55; }
.cp-flow .k-rb { opacity: 0.9; }
.cp-flow .k-prHot { opacity: 1; }
.cp-flow .k-lC { opacity: 0.9; }
@media (prefers-reduced-motion: reduce) { .f-pulse { display: none; } }
.cp-steps .cp-s { position: relative; }
.cp-steps .cp-s::before { content: ""; position: absolute; inset: -0.35rem -0.6rem; border-radius: 14px; background: var(--accent-soft); opacity: 0; z-index: 0; }
.cp-steps .cp-s > * { position: relative; z-index: 1; }

/* where the drawing lives */
.cp-flowbg { display: none; }
.cp-flowtall { display: block; max-width: 420px; margin: 0 auto; }
@media (min-width: 1160px) {
  .cp-hero { padding: 0 !important; display: grid; }
  .cp-hero__inner { grid-area: 1 / 1; position: relative; z-index: 1; align-self: center; padding-top: 3.6rem; padding-bottom: 1.4rem; }
  .cp-hero .cp-cmd { max-width: 34rem; }
  .cp-hero .cp-h1 { font-size: clamp(4rem, 6.9vw, 6.4rem); }
  .cp-flowbg { display: block; grid-area: 1 / 1; align-self: center; position: relative; z-index: 0; width: 100%; max-width: 1440px; margin: 0 auto; aspect-ratio: 1200 / 720; }
  .cp-flowtall-wrap { display: none; }
  #hero-flow { position: absolute; width: 1px; height: 1px; padding: 0 !important; margin: -1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
}
${frames()}
`
