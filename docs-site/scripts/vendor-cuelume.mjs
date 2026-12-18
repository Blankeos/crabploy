// Vendors cuelume (MIT, https://github.com/danielwh2/cuelume) for the landing page's sounds: downloads the pinned
// version from npm, checks the tarball against the registry's integrity hash, and bundles only what the page uses
// (play, setEnabled, setVolume, unlock) into one minified ES module in docs-site/vendor/, which the docs build copies to
// /static/vendor/ (gittydocs' own [static] folder only takes media files). The page loads it on the
// visitor's first interaction, never up front. The site has no package.json, so this is how the dependency is pinned.
//
//   node docs-site/scripts/vendor-cuelume.mjs          (bun must be on PATH)
//
// To update: change VERSION, run it, look at the size it prints, and commit the new file (and remove the old one).
import { createHash } from "node:crypto"
import { spawnSync } from "node:child_process"
import { mkdtempSync, writeFileSync, readFileSync, rmSync, mkdirSync, statSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve, dirname } from "node:path"
import { gzipSync } from "node:zlib"
import { fileURLToPath } from "node:url"

const VERSION = "0.2.10"
const here = dirname(fileURLToPath(import.meta.url))
const out = resolve(here, `../vendor/cuelume-${VERSION}.js`)

const meta = await (await fetch(`https://registry.npmjs.org/cuelume/${VERSION}`)).json()
const tgz = Buffer.from(await (await fetch(meta.dist.tarball)).arrayBuffer())
const [algo, want] = meta.dist.integrity.split("-")
const got = createHash(algo).update(tgz).digest("base64")
if (got !== want) throw new Error(`cuelume ${VERSION}: tarball integrity mismatch`)

const work = mkdtempSync(join(tmpdir(), "cuelume-"))
try {
  writeFileSync(join(work, "c.tgz"), tgz)
  const x = spawnSync("tar", ["xzf", "c.tgz"], { cwd: work, stdio: "inherit" })
  if (x.status !== 0) throw new Error("could not unpack the tarball")
  const license = readFileSync(join(work, "package/LICENSE"), "utf8").trim()
  writeFileSync(join(work, "entry.js"), `export { play, setEnabled, setVolume, unlock } from "./package/dist/index.js"\n`)
  const b = spawnSync("bun", ["build", "entry.js", "--minify", "--format", "esm", "--target", "browser", "--outfile", "bundle.js"], { cwd: work, stdio: "inherit" })
  if (b.status !== 0) throw new Error("bun build failed")
  const code = readFileSync(join(work, "bundle.js"), "utf8")
  const banner = `/*! cuelume ${VERSION} | ${license.split("\n").slice(0, 3).join(" ").replace(/\s+/g, " ")} | licence: cuelume-${VERSION}.LICENSE.txt */\n`
  mkdirSync(dirname(out), { recursive: true })
  writeFileSync(out, banner + code)
  writeFileSync(out.replace(/\.js$/, ".LICENSE.txt"), license + "\n")
  const raw = statSync(out).size
  const gz = gzipSync(readFileSync(out)).length
  console.log(`wrote ${out}: ${(raw / 1024).toFixed(1)} KB, ${(gz / 1024).toFixed(1)} KB gzipped`)
} finally {
  rmSync(work, { recursive: true, force: true })
}
