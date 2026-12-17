// Build, check, deploy and smoke-test the docs site, holding the cross-worktree lock the whole time.
//   node docs-site/scripts/docs-deploy.mjs        (run from the repository root; `just docs-deploy` does)
import { spawnSync } from "node:child_process"
import { resolve } from "node:path"
import { withLock } from "./lock.mjs"
import { buildDocs } from "./docs-build.mjs"
import { checkDist } from "./check-dist.mjs"

const repo = process.cwd()
const dist = resolve(repo, "docs-site/dist")
const SITE = "https://crabploy.carloantonioct.workers.dev"
const sh = (cmd, args, opts = {}) => {
  const r = spawnSync(cmd, args, { stdio: "inherit", cwd: repo, ...opts })
  if (r.status !== 0) throw new Error(`${cmd} ${args.join(" ")} failed (${r.status})`)
}

await withLock("docs deploy", async () => {
  await buildDocs({ out: dist, repo, lock: false })
  sh("node", ["docs-site/scripts/brand.mjs", "inject", dist])
  sh("node", ["docs-site/scripts/open-hash.mjs", dist])
  const { problems } = checkDist(dist)
  if (problems.length) throw new Error("refusing to deploy a mixed build:\n  " + problems.slice(0, 5).join("\n  "))
  sh("bunx", ["wrangler@latest", "deploy", "--profile", "personal"], { cwd: resolve(repo, "docs-site"), env: { ...process.env, WRANGLER_HIDE_BANNER: "true" } })
  // the new version is served within seconds; retry the live check a few times before calling it a failure
  let ok = false
  for (let i = 1; i <= 3 && !ok; i++) {
    await new Promise((r) => setTimeout(r, i === 1 ? 4000 : 8000))
    ok = spawnSync("node", ["docs-site/scripts/smoke.mjs", SITE], { stdio: "inherit", cwd: repo }).status === 0
  }
  if (!ok) {
    console.error("\nThe site was deployed but the live check FAILED. Do not leave it like this: fix and run `just docs-deploy` again.")
    process.exit(1)
  }
})
