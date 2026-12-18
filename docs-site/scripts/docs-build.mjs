// Build the docs site safely.
//   node docs-site/scripts/docs-build.mjs --out <dir> [--no-lock]
// gittydocs builds inside ONE cache folder per user (~/Library/Caches/gittydocs/web/<version>), so two builds running at the same
// time (two worktrees, two tasks) mix their output: pages from one build, scripts from the other. The site then loads, but
// its scripts stop working after the first page. So: take a lock across worktrees, build into an empty folder, and check
// that the result is one consistent build; retry when it is not (a build run without this script can still collide).
import { spawnSync } from "node:child_process"
import { rmSync, mkdirSync, cpSync, copyFileSync } from "node:fs"
import { resolve } from "node:path"
import { withLock } from "./lock.mjs"
import { checkDist } from "./check-dist.mjs"

export async function buildDocs({ out, repo = process.cwd(), lock = true }) {
  const run = () => {
    rmSync(out, { recursive: true, force: true })
    mkdirSync(out, { recursive: true })
    for (let attempt = 1; attempt <= 3; attempt++) {
      const r = spawnSync("gittydocs", ["build", "docs-site/docs", "--out", out], { cwd: repo, stdio: "inherit" })
      if (r.status !== 0) {
        if (attempt === 3) throw new Error("gittydocs build failed")
        continue
      }
      // Scripts the pages load on demand (gittydocs' [static] folder only copies media): docs-site/vendor -> /static/vendor
      cpSync(resolve(repo, "docs-site/vendor"), resolve(out, "static/vendor"), { recursive: true })
      // Moved pages: Workers static assets read `_redirects` from the root of the assets folder
      copyFileSync(resolve(repo, "docs-site/redirects"), resolve(out, "_redirects"))
      const { problems, pages } = checkDist(out)
      if (problems.length === 0) {
        console.log(`built ${pages} pages, one consistent build`)
        return
      }
      console.error(`attempt ${attempt}: the build output is mixed:`)
      for (const p of problems.slice(0, 5)) console.error("  - " + p)
      rmSync(out, { recursive: true, force: true })
      mkdirSync(out, { recursive: true })
    }
    throw new Error("could not produce a consistent build after 3 attempts (is another gittydocs build running outside the lock?)")
  }
  if (lock) await withLock("docs build", async () => run())
  else run()
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = process.argv.slice(2)
  const i = args.indexOf("--out")
  if (i < 0) throw new Error("usage: docs-build.mjs --out <dir> [--no-lock]")
  await buildDocs({ out: resolve(args[i + 1]), lock: !args.includes("--no-lock") })
}
