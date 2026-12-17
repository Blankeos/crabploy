#!/usr/bin/env node
/*
 * The Crabploy logo files, generated from one pixel grid.
 *
 *   node docs-site/scripts/brand.mjs                 write every logo file (SVG and PNG)
 *   node docs-site/scripts/brand.mjs inject <dist>   after a docs build: add the favicon and share tags to every page
 *
 * The crab is 13 x 8 pixels (CRAB below). Everything else is built from it: marks in four colours, app icons,
 * horizontal and stacked lockups, the favicon, the share image. The "crabploy" wordmark and the tagline are plain
 * outlines (brand-glyphs.json, made by brand-glyphs.py), so no file needs a font.
 *
 * Output goes to docs-site/docs/[static]/brand/ (served by the docs site at /static/brand/) and to assets/brand/
 * (for the README and anyone who needs the files). PNGs need `rsvg-convert` (brew install librsvg).
 */
import { spawnSync } from "node:child_process"
import { copyFileSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const HERE = dirname(fileURLToPath(import.meta.url))
const REPO = resolve(HERE, "..", "..")
const SITE_OUT = join(REPO, "docs-site", "docs", "[static]", "brand")
const REPO_OUT = join(REPO, "assets", "brand")

const RED = "#c2381f"
const RED_DARK = "#ff7d5b" // the accent on dark backgrounds
const CREAM = "#fbf5ec"
const INK = "#17110d"
const WHITE = "#ffffff"
const MUTE = "#75655a"

// The crab. X is a pixel. Do not edit casually: it is the logo.
const CRAB = [
  "..X.......X..",
  ".X.........X.",
  "XX..X...X..XX",
  "X..XXXXXXX..X",
  "..XXXXXXXXX..",
  ".XXXXXXXXXXX.",
  "..X.X...X.X..",
  ".X.X.....X.X.",
]
const GW = 13
const GH = 8

const glyphs = JSON.parse(readFileSync(join(HERE, "brand-glyphs.json"), "utf8"))

/** The crab as one path of pixel runs (one rectangle per run of pixels in a row), on integer coordinates. */
function crabPath() {
  const out = []
  CRAB.forEach((row, y) => {
    let x = 0
    while (x < row.length) {
      if (row[x] !== "X") {
        x++
        continue
      }
      let w = 0
      while (row[x + w] === "X") w++
      out.push(`M${x} ${y}h${w}v1h-${w}z`)
      x += w
    }
  })
  return out.join("")
}
const D = crabPath()

const svg = (viewBox, body, extra = "") =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${viewBox}" shape-rendering="crispEdges"${extra}>${body}</svg>\n`
const crab = (fill, x = 0, y = 0, k = 1) =>
  `<path fill="${fill}" transform="translate(${x} ${y}) scale(${k})" d="${D}"/>`

// ---- marks ---------------------------------------------------------------------------------------------------------
const mark = (fill, title = "Crabploy") =>
  svg(`0 0 ${GW} ${GH}`, `<title>${title}</title>${crab(fill)}`, ` width="${GW * 8}" height="${GH * 8}" role="img" aria-label="${title}"`)

// ---- lockups (font units: 1000 per em; the wordmark baseline is y = 0) ----------------------------------------------
const W = glyphs.wordmark
const [wx0, wy0, wx1, wy1] = W.bounds
const wordW = wx1 - wx0

function horizontal(markFill, wordFill) {
  const m = 80 // one pixel of the crab = 80 units, so the crab is as tall as the letters
  const gap = 240
  const pad = 120
  const left = 0
  const wordX = GW * m + gap - wx0
  const width = GW * m + gap + wordW
  const vb = `${left - pad} ${wy0 - pad} ${width + pad * 2} ${wy1 - wy0 + pad * 2}`
  return svg(
    vb,
    `<title>Crabploy</title>${crab(markFill, 0, -GH * m, m)}<path fill="${wordFill}" transform="translate(${wordX} 0)" d="${W.d}"/>`,
    ` role="img" aria-label="Crabploy"`,
  )
}

function stacked(markFill, wordFill) {
  const m = 220
  const gap = 380
  const pad = 200
  const markW = GW * m
  const markX = Math.round((wordW - markW) / 2)
  const baseline = GH * m + gap - wy0
  const vb = `${-pad} ${-pad} ${wordW + pad * 2} ${baseline + wy1 + pad * 2}`
  return svg(
    vb,
    `<title>Crabploy</title>${crab(markFill, markX, 0, m)}<path fill="${wordFill}" transform="translate(${-wx0} ${baseline})" d="${W.d}"/>`,
    ` role="img" aria-label="Crabploy"`,
  )
}

// ---- icons, drawn at an exact pixel size so the crab stays crisp -----------------------------------------------------
/** A square of `size` px with the crab centred on whole pixels. `share` is how much of the width the crab may fill. */
function squareIcon(size, { bg, fg, rx = 0, share = 0.6 }) {
  const k = Math.max(1, Math.floor((size * share) / GW))
  const x = Math.floor((size - GW * k) / 2)
  const y = Math.floor((size - GH * k) / 2)
  const back = bg ? `<rect width="${size}" height="${size}" rx="${rx}" fill="${bg}"/>` : ""
  return svg(`0 0 ${size} ${size}`, `${back}${crab(fg, x, y, k)}`, ` width="${size}" height="${size}"`)
}

// The favicon is a 15 x 15 grid: the crab sits one pixel from the left, so it lands on whole pixels at 15, 30, 45 px.
const favicon = svg(
  "0 0 15 15",
  `<style>path{fill:${RED}}@media (prefers-color-scheme:dark){path{fill:${RED_DARK}}}</style><title>Crabploy</title><path transform="translate(1 3)" d="${D}"/>`,
  ` role="img" aria-label="Crabploy"`,
)

// ---- the share image (1280 x 640) ----------------------------------------------------------------------------------------
function og() {
  const T = glyphs.tagline
  const [tx0, ty0, tx1, ty1] = T.bounds
  const k = 14
  const crabW = GW * k
  const crabH = GH * k
  const ws = 560 / wordW // wordmark scale
  const wordH = (wy1 - wy0) * ws
  const ts = 700 / (tx1 - tx0) // tagline scale
  const tagH = (ty1 - ty0) * ts
  const gap1 = 52
  const gap2 = 40
  const total = crabH + gap1 + wordH + gap2 + tagH
  const top = Math.round((640 - total) / 2)
  const cx = Math.round((1280 - crabW) / 2)
  const wordTop = top + crabH + gap1
  const tagTop = wordTop + wordH + gap2
  const dots = `<pattern id="d" width="32" height="32" patternUnits="userSpaceOnUse"><rect x="15" y="15" width="2" height="2" fill="${INK}" fill-opacity="0.08"/></pattern>`
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 640" width="1280" height="640" role="img" aria-label="Crabploy. Deploy to your own server.">
<title>Crabploy. Deploy to your own server.</title>
<defs>${dots}</defs>
<rect width="1280" height="640" fill="${CREAM}"/><rect width="1280" height="640" fill="url(#d)"/>
<g shape-rendering="crispEdges">${crab(RED, cx, top, k)}</g>
<path fill="${INK}" transform="translate(${Math.round(640 - (wordW * ws) / 2 - wx0 * ws)} ${Math.round(wordTop - wy0 * ws)}) scale(${ws})" d="${W.d}"/>
<path fill="${MUTE}" transform="translate(${Math.round(640 - ((tx1 - tx0) * ts) / 2 - tx0 * ts)} ${Math.round(tagTop - ty0 * ts)}) scale(${ts})" d="${T.d}"/>
</svg>
`
}

// ---- files ----------------------------------------------------------------------------------------------------------
const files = new Map() // name -> string | Buffer

const put = (name, data) => files.set(name, data)

put("crabploy-mark.svg", mark("currentColor"))
put("crabploy-mark-red.svg", mark(RED))
put("crabploy-mark-red-dark.svg", mark(RED_DARK)) // the nav logo on a dark page
put("crabploy-mark-black.svg", mark(INK))
put("crabploy-mark-white.svg", mark(WHITE))
put("crabploy-icon-red-on-cream.svg", squareIcon(512, { bg: CREAM, fg: RED, rx: 112, share: 0.66 }))
put("crabploy-icon-white-on-black.svg", squareIcon(512, { bg: INK, fg: WHITE, rx: 112, share: 0.66 }))
put("crabploy-lockup-horizontal.svg", horizontal(RED, INK))
put("crabploy-lockup-horizontal-dark.svg", horizontal(RED_DARK, CREAM))
put("crabploy-lockup-horizontal-mono.svg", horizontal("currentColor", "currentColor"))
put("crabploy-lockup-stacked.svg", stacked(RED, INK))
put("crabploy-lockup-stacked-dark.svg", stacked(RED_DARK, CREAM))
put("crabploy-lockup-stacked-mono.svg", stacked("currentColor", "currentColor"))
put("favicon.svg", favicon)
put("og.svg", og())

function png(svgText, width, height) {
  const args = ["-w", String(width)]
  if (height) args.push("-h", String(height))
  const r = spawnSync("rsvg-convert", args, { input: svgText, maxBuffer: 64 * 1024 * 1024 })
  if (r.status !== 0) throw new Error(`rsvg-convert failed: ${r.stderr?.toString() || r.error}`)
  return r.stdout
}

const fav = (size) => png(squareIcon(size, { fg: RED, share: 0.87 }), size, size)
put("favicon-16.png", fav(16))
put("favicon-32.png", fav(32))
put("favicon-48.png", fav(48))
put("apple-touch-icon.png", png(squareIcon(180, { bg: CREAM, fg: RED }), 180, 180))
put("android-chrome-192.png", png(squareIcon(192, { bg: CREAM, fg: RED }), 192, 192))
put("android-chrome-512.png", png(squareIcon(512, { bg: CREAM, fg: RED }), 512, 512))
put("crabploy-icon-red-on-cream-512.png", png(squareIcon(512, { bg: CREAM, fg: RED, rx: 112, share: 0.66 }), 512, 512))
put("crabploy-icon-white-on-black-512.png", png(squareIcon(512, { bg: INK, fg: WHITE, rx: 112, share: 0.66 }), 512, 512))
for (const [name, fill] of [["red", RED], ["black", INK], ["white", WHITE]]) {
  put(`crabploy-mark-${name}-520.png`, png(mark(fill), GW * 40, GH * 40))
}
const hz = horizontal(RED, INK)
put("crabploy-lockup-horizontal.png", png(hz, 1200))
put("crabploy-lockup-horizontal@2x.png", png(hz, 2400))
put("crabploy-lockup-horizontal-dark@2x.png", png(horizontal(RED_DARK, CREAM), 2400))
put("crabploy-lockup-stacked.png", png(stacked(RED, INK), 900))
put("og.png", png(og(), 1280, 640))

/** favicon.ico: three PNGs in one container (16, 32, 48). */
function ico(images) {
  const head = Buffer.alloc(6)
  head.writeUInt16LE(1, 2)
  head.writeUInt16LE(images.length, 4)
  const dir = Buffer.alloc(16 * images.length)
  let offset = head.length + dir.length
  images.forEach(({ size, data }, i) => {
    dir.writeUInt8(size, i * 16)
    dir.writeUInt8(size, i * 16 + 1)
    dir.writeUInt16LE(1, i * 16 + 4)
    dir.writeUInt16LE(32, i * 16 + 6)
    dir.writeUInt32LE(data.length, i * 16 + 8)
    dir.writeUInt32LE(offset, i * 16 + 12)
    offset += data.length
  })
  return Buffer.concat([head, dir, ...images.map((i) => i.data)])
}
put("favicon.ico", ico([16, 32, 48].map((size) => ({ size, data: files.get(`favicon-${size}.png`) }))))

put(
  "site.webmanifest",
  JSON.stringify(
    {
      name: "Crabploy",
      short_name: "Crabploy",
      description: "Deploy to your own server.",
      start_url: "/",
      display: "standalone",
      background_color: CREAM,
      theme_color: CREAM,
      icons: [
        { src: "/static/brand/android-chrome-192.png", sizes: "192x192", type: "image/png", purpose: "any maskable" },
        { src: "/static/brand/android-chrome-512.png", sizes: "512x512", type: "image/png", purpose: "any maskable" },
      ],
    },
    null,
    2,
  ) + "\n",
)

function writeAll() {
  for (const dir of [SITE_OUT, REPO_OUT]) {
    mkdirSync(dir, { recursive: true })
    for (const [name, data] of files) writeFileSync(join(dir, name), data)
  }
  console.log(`wrote ${files.size} files to ${SITE_OUT}\n          and ${REPO_OUT}`)
}

// ---- inject: favicon and share tags into every built page --------------------------------------------------------------
const ROOT_FILES = ["favicon.ico", "apple-touch-icon.png", "site.webmanifest"]
const TAGS = [
  `<link rel="icon" href="/favicon.ico" sizes="48x48">`,
  `<link rel="icon" href="/static/brand/favicon.svg" type="image/svg+xml">`,
  `<link rel="apple-touch-icon" href="/apple-touch-icon.png">`,
  `<link rel="manifest" href="/site.webmanifest">`,
  `<meta name="theme-color" content="${CREAM}">`,
].join("")

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walk(p, out)
    else if (name.endsWith(".html")) out.push(p)
  }
  return out
}

function inject(dist) {
  for (const f of ROOT_FILES) copyFileSync(join(SITE_OUT, f), join(dist, f))
  let n = 0
  for (const page of walk(dist)) {
    let html = readFileSync(page, "utf8")
    if (html.includes('rel="apple-touch-icon"') || !html.includes("</head>")) continue
    // The docs framework already writes a plain <link rel="icon">; ours replace it so there is one set.
    html = html.replace(/<link[^>]*rel="icon"[^>]*>/g, "").replace("</head>", `${TAGS}</head>`)
    writeFileSync(page, html)
    n++
  }
  console.log(`added the favicon tags to ${n} pages in ${dist}`)
}

const [cmd, arg] = process.argv.slice(2)
if (cmd === "inject") {
  if (!arg) throw new Error("usage: brand.mjs inject <dist>")
  inject(resolve(arg))
} else {
  writeAll()
}
