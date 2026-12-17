// Builds the template data for the docs site from the crabploy-templates repository.
//
//   node docs-site/scripts/gen-templates.mjs --repo <crabploy-templates> --upstream <dokploy meta checkout> [--logos]
//
// Inputs
//   --repo      a checkout of github.com/Blankeos/crabploy-templates (templates/<slug>/REPORT.md,
//               DEPLOY-RESULTS.md, VALIDATION.md). Default: ~/Desktop/projects/crabploy-templates
//   --upstream  a checkout of github.com/Dokploy/templates that has blueprints/<slug>/meta.json
//               (names, descriptions and tags). A sparse checkout of only those files is enough:
//                 git clone --depth 1 --filter=blob:none --no-checkout https://github.com/Dokploy/templates up
//                 cd up && git sparse-checkout init --no-cone && git sparse-checkout set '/blueprints/*/meta.json' && git checkout
//   --logos     also fetch the real logo (Simple Icons, CC0) for every template whose name matches one.
//               The marks stay trademarks of their owners; see docs-site/DESIGN.md.
//
// Outputs (committed)
//   docs/[static]/templates/templates.json   all templates, one per line (source of truth)
//   docs/_data/templates.ts                  the same data as a module (gittydocs copies only .ts/.tsx next to pages)
//   docs/_data/featured.ts                   the few apps shown on the landing page
//   docs/[static]/templates/logos/<slug>.svg real logos (with --logos)
//
// Hand-written templates (not converted from Dokploy) are folders whose meta.json has "source": { "handWritten": true } and
// carry their own name, description, tags and category; they need nothing in --upstream. Their deploy result is the table
// under "## Hand-written templates" in DEPLOY-RESULTS.md (a row whose Result starts with "passed").
//
// Status of each template ("st"):
//   deployed   deployed for real and answered a request: HTTP, or for a game relay its own ports (DEPLOY-RESULTS.md)
//   validated  converts and passes `crabploy deploy --dry-run`; not deployed
//   review     fails the dry run, or the converter says it needs a human decision

import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { homedir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const args = process.argv.slice(2)
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`)
  return i >= 0 ? args[i + 1] : fallback
}
const here = dirname(fileURLToPath(import.meta.url))
const docs = resolve(here, "..", "docs")
const repo = resolve(opt("repo", join(homedir(), "Desktop/projects/crabploy-templates")))
const upstream = opt("upstream") && resolve(opt("upstream"))
const wantLogos = args.includes("--logos")

if (!upstream) {
  console.error("missing --upstream <checkout of Dokploy/templates with blueprints/*/meta.json>")
  process.exit(2)
}

/** The apps shown on the landing page (all deployed for real and answered HTTP). */
const FEATURED = [
  "plausible", "umami", "ghost", "wordpress", "directus", "n8n", "grafana", "uptime-kuma",
  "vaultwarden", "metabase", "jellyfin", "bookstack", "excalidraw", "searxng", "adminer",
]

/** Categories for well-known apps whose Dokploy tags give none or a poor one. */
const SLUG_CATEGORY = { vaultwarden: "Security", jellyfin: "Media", excalidraw: "Productivity" }

/** How the landing page labels its apps. */
const FEATURED_DISPLAY = {
  wordpress: { name: "WordPress" }, jellyfin: { name: "Jellyfin" },
  metabase: { category: "Data" }, bookstack: { category: "Docs" }, excalidraw: { category: "Tools" },
  searxng: { category: "Search" }, adminer: { category: "Database" },
}

/** Dokploy tag -> one use-case category. The first tag of a template that appears here decides. */
const CATEGORY_OF = {
  ai: "AI", llm: "AI", mcp: "AI", agents: "AI",
  monitoring: "Monitoring", observability: "Monitoring", dashboard: "Monitoring",
  analytics: "Analytics", marketing: "Analytics",
  automation: "Automation", workflow: "Automation",
  media: "Media", streaming: "Media", video: "Media",
  security: "Security", privacy: "Security", authentication: "Security",
  database: "Database", postgres: "Database", postgresql: "Database",
  storage: "Storage", "file-sharing": "Storage", backup: "Storage", sync: "Storage", s3: "Storage",
  finance: "Business", business: "Business", crm: "Business",
  email: "Messaging", messaging: "Messaging", chat: "Messaging", communication: "Messaging",
  cms: "CMS",
  "developer-tools": "Dev tools", development: "Dev tools", devops: "Dev tools", api: "Dev tools", docker: "Dev tools",
  productivity: "Productivity", notes: "Productivity", documentation: "Productivity", "knowledge-base": "Productivity",
  bookmarks: "Productivity", "project-management": "Productivity", collaboration: "Productivity",
  networking: "Networking", proxy: "Networking",
}

/** Slug (or name) -> Simple Icons name, where the two differ. */
/** Templates whose name only coincides with an unrelated Simple Icons mark. */
const LOGO_EXCLUDE = new Set(["hermes", "flower"])

const LOGO_ALIAS = { plausible: "plausibleanalytics", "uptime-kuma": "uptimekuma" }

const read = (p) => readFileSync(p, "utf8")
const norm = (s) => s.toLowerCase().replace(/[^a-z0-9]/g, "")

/** meta.json of a hand-written template, or null for a converted one. */
function handMeta(slug) {
  const p = join(repo, "templates", slug, "meta.json")
  if (!existsSync(p)) return null
  try {
    const m = JSON.parse(readFileSync(p, "utf8"))
    return m?.source?.handWritten ? m : null
  } catch {
    return null
  }
}

// ---- the template folders
const slugs = readdirSync(join(repo, "templates")).filter((d) => existsSync(join(repo, "templates", d, "crabploy.toml"))).sort()

// ---- deployed for real: DEPLOY-RESULTS.md
const results = read(join(repo, "DEPLOY-RESULTS.md"))
const deployed = new Set()
{
  const passed = results.split(/^## Passed/m)[1]?.split(/^## /m)[0] ?? ""
  for (const m of passed.matchAll(/^\| ([a-z0-9][a-z0-9._-]*) \|/gm)) if (m[1] !== "Template") deployed.add(m[1])
  const rerun = results.split(/^## Re-run/m)[1]?.split(/^## /m)[0] ?? ""
  for (const m of rerun.matchAll(/^\| ([a-z0-9][a-z0-9._-]*) \|[^|]*\|\s*(\d{3})\s*\|/gm)) if (Number(m[2]) < 500) deployed.add(m[1])
}
{
  const hw = results.split(/^## Hand-written templates/m)[1]?.split(/^## /m)[0] ?? ""
  for (const m of hw.matchAll(/^\| ([a-z0-9][a-z0-9._-]*) \| passed\b/gm)) deployed.add(m[1])
}
const stated = results.match(/(\d+) passed/)?.[1]
const handDeployed = [...deployed].filter((slug) => handMeta(slug))
if (stated && Number(stated) !== deployed.size - handDeployed.length) console.warn(`warning: DEPLOY-RESULTS.md says ${stated} passed, parsed ${deployed.size - handDeployed.length}`)

// ---- dry-run failures: VALIDATION.md
const dryFail = new Set()
{
  const v = read(join(repo, "VALIDATION.md")).replace(/The same gap affects[^\n]*/g, "")
  for (const section of v.split(/^## /m).slice(1)) {
    for (const m of section.matchAll(/`([a-z0-9][a-z0-9-]*)`/g)) if (slugs.includes(m[1])) dryFail.add(m[1])
  }
  const stated = v.match(/\*\*(\d+) fail\*\*/)?.[1]
  if (stated && Number(stated) !== dryFail.size) console.warn(`warning: VALIDATION.md says ${stated} fail, parsed ${dryFail.size}`)
}

// ---- metadata
const clean = (text) => {
  const ascii = (text ?? "").replace(/[\u2018\u2019]/g, "'").replace(/[\u201c\u201d]/g, '"').replace(/[^\x20-\x7E]/g, " ")
  const sentences = ascii.replace(/\s+/g, " ").trim().split(/(?<=[.!?])\s/)
  const plain = sentences.find((s) => !/dokploy/i.test(s) && s.length > 20)
  const first = plain ?? (sentences[0] ?? "").replace(/\s+(on|with|via)\s+Dokploy/gi, "")
  const one = first.replace(/\s*\(.*?\)\s*/g, " ").trim()
  return one.length > 90 ? `${one.slice(0, 87).replace(/\s+\S*$/, "")}…` : one
}

// ---- logos
const logoDir = join(docs, "[static]", "templates", "logos")
mkdirSync(logoDir, { recursive: true })
let siNames = null
if (wantLogos) {
  const res = await fetch("https://api.iconify.design/collection?prefix=simple-icons")
  const col = await res.json()
  siNames = new Map()
  for (const n of [...(col.uncategorized ?? []), ...Object.values(col.categories ?? {}).flat()]) siNames.set(norm(n), n)
}

const out = []
const matched = []
for (const slug of slugs) {
  const hand = handMeta(slug)
  const meta = hand ?? JSON.parse(read(join(upstream, "blueprints", slug, "meta.json")))
  const report = read(join(repo, "templates", slug, "REPORT.md"))
  const conversion = report.match(/Status: \*\*(\w+)\*\*/)?.[1] ?? "ok"
  const tags = meta.tags ?? []
  const tag = tags.find((t) => CATEGORY_OF[t])
  const st = deployed.has(slug) ? "deployed" : dryFail.has(slug) || conversion === "manual" ? "review" : "validated"

  let logo = existsSync(join(logoDir, `${slug}.svg`)) && !LOGO_EXCLUDE.has(slug)
  if (!logo && siNames && !LOGO_EXCLUDE.has(slug)) {
    const si = siNames.get(norm(LOGO_ALIAS[slug] ?? slug)) ?? siNames.get(norm(meta.name ?? ""))
    if (si) {
      const svg = await (await fetch(`https://api.iconify.design/simple-icons/${si}.svg`)).text()
      if (svg.startsWith("<svg")) {
        writeFileSync(join(logoDir, `${slug}.svg`), svg)
        logo = true
        matched.push(`${slug} -> simple-icons/${si}`)
      }
    }
  }
  out.push({ slug, name: meta.name ?? slug, desc: hand ? String(meta.description ?? "") : clean(meta.description), cat: hand?.category ?? SLUG_CATEGORY[slug] ?? (tag ? CATEGORY_OF[tag] : "Other"), st, logo, ...(hand ? { hand: true } : {}) })
}

// Deployed first, so the first screen of the gallery shows what has been run for real.
const RANK = { deployed: 0, validated: 1, review: 2 }
out.sort((a, b) => RANK[a.st] - RANK[b.st] || a.name.localeCompare(b.name, "en", { sensitivity: "base" }))

const counts = { total: out.length, handWritten: out.filter((t) => t.hand).length, deployed: 0, validated: 0, review: 0, logos: 0 }
for (const t of out) { counts[t.st]++; if (t.logo) counts.logos++ }
const categories = [...new Set(out.map((t) => t.cat))].filter((c) => c !== "Other").sort()
if (out.some((t) => t.cat === "Other")) categories.push("Other")
const upstreamCommit = read(join(repo, "UPSTREAM")).match(/[0-9a-f]{40}/)?.[0] ?? ""

const data = { source: "Dokploy/templates, and hand-written", commit: upstreamCommit, counts, categories, templates: out }
const staticDir = join(docs, "[static]", "templates")
const json = `{\n"source": ${JSON.stringify(data.source)},\n"commit": ${JSON.stringify(data.commit)},\n"counts": ${JSON.stringify(counts)},\n"categories": ${JSON.stringify(categories)},\n"templates": [\n${out.map((t) => JSON.stringify(t)).join(",\n")}\n]\n}\n`
writeFileSync(join(staticDir, "templates.json"), json)

mkdirSync(join(docs, "_data"), { recursive: true })
const banner = "// Generated by docs-site/scripts/gen-templates.mjs. Do not edit.\n"
writeFileSync(join(docs, "_data", "templates.ts"), `${banner}export const templates = ${json.trim()} as const\nexport default templates\n`)

const featured = FEATURED.map((slug) => {
  const t = out.find((x) => x.slug === slug)
  if (!t) throw new Error(`featured template missing: ${slug}`)
  if (!t.logo) throw new Error(`featured template has no logo: ${slug}`)
  const d = FEATURED_DISPLAY[slug] ?? {}
  return { name: d.name ?? t.name, slug, category: d.category ?? t.cat, logo: `/static/templates/logos/${slug}.svg` }
})
writeFileSync(
  join(docs, "_data", "featured.ts"),
  `${banner}export const featured = ${JSON.stringify({ count: counts.total, templates: featured }, null, 2)} as const\nexport default featured\n`,
)

console.log(`templates: ${counts.total} (deployed ${counts.deployed}, validated ${counts.validated}, review ${counts.review}); logos: ${counts.logos}`)
if (matched.length) console.log(`new logos:\n  ${matched.join("\n  ")}`)
