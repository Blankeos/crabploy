// Is this build output one consistent build? Checks a folder of built pages (before deploy) or exits non-zero.
//   node docs-site/scripts/check-dist.mjs <dist>
// A mixed output (pages from one build, scripts from another) is what breaks the site after the first page load:
//  - every local script, modulepreload and stylesheet a page names must exist in the folder
//  - every page must name the same client entry file (one build has exactly one)
//  - every chunk a script imports must exist
import { readdirSync, readFileSync, statSync, existsSync } from "node:fs"
import { join, resolve } from "node:path"

export function checkDist(dist) {
  const root = resolve(dist)
  const problems = []
  const pages = []
  const walk = (d) => {
    for (const n of readdirSync(d)) {
      const p = join(d, n)
      if (statSync(p).isDirectory()) walk(p)
      else if (n.endsWith(".html")) pages.push(p)
    }
  }
  walk(root)
  if (pages.length === 0) problems.push("no html pages found")
  const entries = new Map()
  const seen = new Set()
  for (const page of pages) {
    const html = readFileSync(page, "utf8")
    const urls = new Set()
    for (const m of html.matchAll(/<(?:script|link)\b[^>]*?\b(?:src|href)="([^"]+)"[^>]*>/g)) {
      const tag = m[0]
      if (/rel="(?:icon|apple-touch-icon|manifest|canonical|alternate|shortcut icon)"/.test(tag)) continue
      urls.add(m[1])
    }
    for (const u of urls) {
      if (/^(?:https?:)?\/\//.test(u) || u.startsWith("data:") || u.startsWith("#")) continue
      const clean = u.split("?")[0].split("#")[0]
      if (!/\.(?:js|mjs|css)$/.test(clean)) continue
      const file = join(root, clean)
      if (!existsSync(file)) problems.push(`${page.slice(root.length)} names ${u} which is not in the build`)
      seen.add(clean)
      if (/entry-client-routing/.test(clean)) entries.set(clean, (entries.get(clean) ?? 0) + 1)
    }
  }
  if (entries.size > 1) problems.push(`pages name different client entries (a mixed build): ${[...entries.keys()].join(", ")}`)
  // chunks imported by scripts
  const queue = [...seen].filter((u) => u.endsWith(".js") || u.endsWith(".mjs"))
  const visited = new Set()
  while (queue.length) {
    const u = queue.pop()
    if (visited.has(u)) continue
    visited.add(u)
    const file = join(root, u)
    if (!existsSync(file)) continue
    const js = readFileSync(file, "utf8")
    for (const m of js.matchAll(/["'](\.{1,2}\/[^"']+?\.(?:js|css))["']/g)) {
      const target = new URL(m[1], "http://x" + u).pathname
      if (!existsSync(join(root, target))) problems.push(`${u} imports ${m[1]} which is not in the build`)
      else if (target.endsWith(".js")) queue.push(target)
    }
  }
  return { problems, pages: pages.length }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const dist = process.argv[2]
  if (!dist) throw new Error("usage: check-dist.mjs <dist>")
  const { problems, pages } = checkDist(dist)
  if (problems.length) {
    console.error(`build output is NOT consistent (${problems.length} problem(s)):`)
    for (const p of problems.slice(0, 20)) console.error("  - " + p)
    process.exit(1)
  }
  console.log(`build output is consistent (${pages} pages)`)
}
