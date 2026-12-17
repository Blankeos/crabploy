// A lock that works across worktrees on one machine (gittydocs builds in ONE shared cache folder per user, so two builds at
// the same time mix their output; see docs-site/README.md). mkdir is atomic; a lock whose process is gone is taken over.
import { mkdirSync, rmSync, readFileSync, writeFileSync, existsSync, statSync } from "node:fs"
import { join } from "node:path"
import { tmpdir } from "node:os"

const DIR = join(tmpdir(), "crabploy-docs-build.lock")
const STALE_MS = 25 * 60 * 1000

function alive(pid) {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

export async function withLock(label, fn, { waitMs = 10 * 60 * 1000 } = {}) {
  const start = Date.now()
  let warned = false
  for (;;) {
    try {
      mkdirSync(DIR)
      writeFileSync(join(DIR, "owner"), JSON.stringify({ pid: process.pid, label, cwd: process.cwd(), at: Date.now() }))
      break
    } catch (e) {
      if (e.code !== "EEXIST") throw e
      let owner = {}
      try {
        owner = JSON.parse(readFileSync(join(DIR, "owner"), "utf8"))
      } catch {}
      const age = existsSync(DIR) ? Date.now() - statSync(DIR).mtimeMs : 0
      if ((owner.pid && !alive(owner.pid)) || age > STALE_MS) {
        rmSync(DIR, { recursive: true, force: true })
        continue
      }
      if (!warned) {
        console.log(`waiting for another docs build/deploy to finish (${owner.label ?? "unknown"} in ${owner.cwd ?? "?"}) ...`)
        warned = true
      }
      if (Date.now() - start > waitMs) throw new Error(`gave up waiting for the docs build lock held by pid ${owner.pid}`)
      await new Promise((r) => setTimeout(r, 2000))
    }
  }
  try {
    return await fn()
  } finally {
    rmSync(DIR, { recursive: true, force: true })
  }
}
