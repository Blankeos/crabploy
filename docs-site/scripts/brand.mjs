#!/usr/bin/env node
/*
 * The Crabploy logo files, generated from one pixel grid.
 *
 *   node docs-site/scripts/brand.mjs                 write every logo file (SVG and PNG)
 *   node docs-site/scripts/brand.mjs inject <dist>   after a docs build: add the favicon and share tags to every page
 *
 * The crab is 13 x 8 pixels (CRAB below). Everything else is built from it: marks in four colours, app icons,
 * horizontal and stacked lockups, the favicon, the share image. The "crabploy" wordmark and the share image's words are plain
 * outlines (brand-glyphs.json, made by brand-glyphs.py), so no file needs a font.
 *
 * Output goes to docs-site/docs/[static]/brand/ (served by the docs site at /static/brand/) and to assets/brand/
 * (for the README and anyone who needs the files). PNGs need `rsvg-convert` (brew install librsvg).
 */
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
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

// ---- the share image (1200 x 630, what link previews expect) -------------------------------------------------------------
// The landing hero as a card: the pixel lockup, the headline and lede, and a short `crabploy deploy` in a terminal.
// Every word is an outline (brand-glyphs.json), drawn at a font size in px: 1000 font units = 1 em.
const OG_W = 1200
const OG_H = 630
const LINE = "#e6d9c6"
const TERM = "#1f1712"
const TERM_INK = "#f3e8dc"
const TERM_MUTE = "#a99888"
const TERM_KEY = "#ffa98d"
const TERM_OK = "#9fd8a9"

/** One outlined line of text with its baseline at (x, y), `size` px per em. */
const words = (g, x, y, size, fill) => {
  const k = size / 1000
  return `<path fill="${fill}" transform="translate(${+(x - g.bounds[0] * k).toFixed(2)} ${y}) scale(${k})" d="${g.d}"/>`
}
const widthOf = (g, size) => ((g.bounds[2] - g.bounds[0]) * size) / 1000

function og() {
  const G = glyphs.og
  const left = 76

  // lockup: crab + wordmark, the crab as tall as the letters' x-height-ish
  const ck = 5 // px per crab pixel
  const lockTop = 100
  const wordSize = 46
  const lockup =
    crab(RED, left, lockTop, ck) +
    `<path fill="${INK}" transform="translate(${left + GW * ck + 16 - wx0 * (wordSize / 1000)} ${lockTop + GH * ck - 2}) scale(${wordSize / 1000})" d="${W.d}"/>`

  // headline (two lines, the second in the accent) and lede
  const hs = 90
  const h1y = 284
  const h2y = h1y + Math.round(hs * 0.98)
  const ls = 29
  const l1y = h2y + 82
  const l2y = l1y + Math.round(ls * 1.4)
  const text =
    words(G.head1, left, h1y, hs, INK) +
    words(G.head2, left, h2y, hs, RED) +
    words(G.lede1, left + 2, l1y, ls, MUTE) +
    words(G.lede2, left + 2, l2y, ls, MUTE)

  // terminal
  const ts = 21
  const lh = 38
  const pad = 30
  const bar = 46
  const tw = 432
  const tx = OG_W - 64 - tw
  const th = bar + pad * 2 - 8 + lh * (G.term.length - 1) + 10
  const ty = Math.round((OG_H - th) / 2) + 8
  const colors = [TERM_INK, TERM_MUTE, TERM_MUTE, TERM_MUTE, TERM_OK, TERM_KEY]
  const ink = colors.map((c, i) => {
    const y = ty + bar + pad + 8 + i * lh
    const done = i === 4
    const x = tx + pad + (done ? 28 : 0)
    // the hero draws a check before "done"; the font has none, so it is a stroke here
    const check = done
      ? `<path d="M${tx + pad + 1} ${y - 7}l6 6l11 -13" fill="none" stroke="${TERM_OK}" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round"/>`
      : ""
    const underline = i === 5 ? `<rect x="${x}" y="${y + 6}" width="${widthOf(G.term[i], ts).toFixed(1)}" height="1.6" fill="${TERM_KEY}" fill-opacity="0.55"/>` : ""
    return check + words(G.term[i], x, y, ts, c) + underline
  })
  const dotsBar = [0, 1, 2]
    .map((i) => `<circle cx="${tx + 26 + i * 20}" cy="${ty + bar / 2}" r="6" fill="${["#ff7d5b", "#f2c879", "#9fd8a9"][i]}" fill-opacity="0.9"/>`)
    .join("")
  const terminal =
    `<rect x="${tx}" y="${ty + 14}" width="${tw}" height="${th}" rx="20" fill="${INK}" fill-opacity="0.22" filter="url(#blur)"/>` +
    `<rect x="${tx}" y="${ty}" width="${tw}" height="${th}" rx="20" fill="${TERM}"/>` +
    `<rect x="${tx}" y="${ty + bar}" width="${tw}" height="1" fill="#ffffff" fill-opacity="0.08"/>` +
    dotsBar +
    ink.join("")

  // the hero's dotted paper, fading out towards the edges; a thin frame like the site's cards
  const defs =
    `<pattern id="d" width="26" height="26" patternUnits="userSpaceOnUse"><circle cx="13" cy="13" r="1.5" fill="${LINE}"/></pattern>` +
    `<radialGradient id="f" cx="0.42" cy="0.45" r="0.75"><stop offset="0.2" stop-color="#fff"/><stop offset="0.85" stop-color="#fff" stop-opacity="0"/></radialGradient>` +
    `<mask id="m"><rect width="${OG_W}" height="${OG_H}" fill="url(#f)"/></mask>` +
    `<filter id="blur" x="-20%" y="-20%" width="140%" height="140%"><feGaussianBlur stdDeviation="18"/></filter>`
  const title = "Crabploy. Deploy to your own server."
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${OG_W} ${OG_H}" width="${OG_W}" height="${OG_H}" role="img" aria-label="${title}">
<title>${title}</title>
<defs>${defs}</defs>
<rect width="${OG_W}" height="${OG_H}" fill="${CREAM}"/><rect width="${OG_W}" height="${OG_H}" fill="url(#d)" mask="url(#m)"/>
<g shape-rendering="crispEdges">${lockup}</g>
${text}
${terminal}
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
put("og.png", png(og(), OG_W, OG_H))
// emails show the mark at 26 x 16 (2 px per pixel); this is it at 2x for sharp screens (crates/crabployd/src/mail.rs)
put("crabploy-mark-red-email-2x.png", png(mark(RED), GW * 4, GH * 4))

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

/**
 * The share tags gittydocs does not write (it writes og:title, og:description, og:image and the twitter card).
 * The site's address comes from the page's own og:image (gittydocs.jsonc site.socialBanner), so there is one place to change.
 * The image gets ?v=<content hash>: Slack, X and iMessage cache a preview by its image URL, so a new card needs a new URL.
 */
function shareTags(html, path, version) {
  const origin = html.match(/property="og:image" content="(https?:\/\/[^/"]+)/)?.[1]
  if (!origin) return { html, tags: "" }
  html = html.replace(/(\/static\/brand\/og\.png)(?=")/g, `$1?v=${version}`)
  const alt = "Crabploy: deploy to your own server. A terminal running crabploy deploy."
  const tags = [
    `<meta property="og:type" content="website">`,
    `<meta property="og:site_name" content="Crabploy">`,
    path === null ? "" : `<meta property="og:url" content="${origin}${path}">`,
    path === null ? "" : `<link rel="canonical" href="${origin}${path}">`,
    `<meta property="og:image:width" content="1200">`,
    `<meta property="og:image:height" content="630">`,
    `<meta property="og:image:type" content="image/png">`,
    `<meta property="og:image:alt" content="${alt}">`,
    `<meta name="twitter:image:alt" content="${alt}">`,
  ].join("")
  return { html, tags }
}

/** A built file's address on the site: index.html -> /, footprint/index.html -> /footprint/. Null for the 404 page. */
function pagePath(dist, file) {
  const rel = file.slice(dist.length + 1).split("\\").join("/")
  if (rel === "404.html") return null
  if (rel === "index.html") return "/"
  if (rel.endsWith("/index.html")) return "/" + rel.slice(0, -"index.html".length)
  return "/" + rel.replace(/\.html$/, "")
}

function inject(dist) {
  for (const f of ROOT_FILES) copyFileSync(join(SITE_OUT, f), join(dist, f))
  const version = createHash("sha256").update(readFileSync(join(SITE_OUT, "og.png"))).digest("hex").slice(0, 10)
  let n = 0
  for (const page of walk(dist)) {
    let html = readFileSync(page, "utf8")
    if (html.includes('rel="apple-touch-icon"') || !html.includes("</head>")) continue
    // The docs framework already writes a plain <link rel="icon">; ours replace it so there is one set.
    html = html.replace(/<link[^>]*rel="icon"[^>]*>/g, "")
    const share = shareTags(html, pagePath(dist, page), version)
    html = share.html.replace("</head>", `${TAGS}${share.tags}</head>`)
    writeFileSync(page, html)
    n++
  }
  console.log(`added the favicon and share tags to ${n} pages in ${dist}`)
}

const [cmd, arg] = process.argv.slice(2)
if (cmd === "inject") {
  if (!arg) throw new Error("usage: brand.mjs inject <dist>")
  inject(resolve(arg))
} else {
  writeAll()
}
