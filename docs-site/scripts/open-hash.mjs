// After a docs build: make a link like /failover/#replicas open that accordion item.
// Browsers scroll to a closed <details id="..."> but do not open it, and the docs framework has no place for page scripts,
// so this adds one small inline script to the pages that have accordion items (class "fp-item").
//   node docs-site/scripts/open-hash.mjs <dist>
import { readdirSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"

const SCRIPT = `<script>(function(){function o(){var h=decodeURIComponent(location.hash.slice(1));if(!h)return;var d=document.getElementById(h);if(d&&d.tagName==="DETAILS"){d.open=true;d.scrollIntoView()}}addEventListener("hashchange",o);o()})()</script>`

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walk(p, out)
    else if (name.endsWith(".html")) out.push(p)
  }
  return out
}

const dist = process.argv[2]
if (!dist) throw new Error("usage: open-hash.mjs <dist>")
let n = 0
for (const page of walk(resolve(dist))) {
  let html = readFileSync(page, "utf8")
  if (!html.includes("fp-item") || html.includes("getElementById(h)") || !html.includes("</body>")) continue
  writeFileSync(page, html.replace("</body>", `${SCRIPT}</body>`))
  n++
}
console.log(`added the open-from-link script to ${n} page(s) in ${dist}`)
