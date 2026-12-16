# 0016. First milestone scope

- Status: ✅ Accepted (Carlo, 2026-12-17: "go all out and ambitious")
- Date: 2026-12-17

## Context
We need a first version Carlo can actually use on his own VPS. We offered three sizes: engine only, engine + login, or engine + previews. Carlo chose the **ambitious** one: everything above, in the first milestone.

## Decision
Milestone 1 contains **three layers**, built **in this order**. Each layer is a checkpoint that works on its own, so something real exists early even though the total is big.

### 🧱 Slice 1: the engine (on a real VPS, with TLS)
- 🚀 Deploy with zero downtime. A `curl` loop hits the app during the deploy: **no failed requests**.
- 💥 Deploy a **deliberately broken** version: health checks reject it and the old version keeps serving.
- ⏪ **Roll back** to the previous version.
- 📋 `crabploy status --json` lists what runs on that server.
- 🔒 TLS works (certificates issued and renewed).
- 🦀 The proxy is our own (0012), with no fallback. The spike held up; what it left unproven is tracked as tasks P1 to P4 in the task list.
- 📋 The **conformance checklist** in 0021 (the groups marked 🟢 *Port*) passes as our own Rust tests.
- Auth for this slice only: one **bootstrap admin key** created on the server (0018 open item: first admin). It is replaced by real login in slice 2, not kept as a second way in.

### 🔑 Slice 2: login and API keys (0010)
- `crabploy login` (username + password) from a laptop.
- Admin creates users on the server. API keys for CI are created and revoked on the server.
- Same token kind everywhere; token stored in the OS keychain or an owner-only file.
- Minimal roles only: **admin** and **member**. The final role split is settled in 0010.

### 🔖 Slice 3: previews with expiry (0005)
- Deploy a preview with a label and an expiry.
- A push resets the expiry. The **daemon** deletes expired previews on a timer.
- `crabploy cleanup --dry-run` shows what would go; `crabploy cleanup` does it.
- Only labeled previews can ever expire; production apps and databases never do (0005, 0006).

## "Done" test
Run on a **real VPS**, not a local mock:
1. Everything in slice 1, including the curl loop, the broken deploy and the rollback.
2. Login from a different machine, and a CI-style call using an API key.
3. Create a preview, see it expire (use a short test expiry), and confirm `cleanup --dry-run` matches what the timer does.
4. 🪶 **Footprint measured** (0020).

### 🪶 Footprint target (✅ confirmed by Carlo, 2026-12-17)
- Measure **idle RAM of the daemon + proxy together** (resident memory, after the system has been idle for about 10 minutes, with one small app deployed), and measure the proxy separately.
- **Bar:** at or below the Haloy idle number Carlo already measured on his VPS. No new Haloy benchmark. If he no longer has that number, take **one** idle reading from his current Haloy install, not a comparison test.
- **Stretch:** 20% lower than that bar. This is a guess at "better if possible", not a measured claim; change it freely.
- We deliberately do not write an absolute MB number until we have the Haloy figure.

## 📐 Spec and tasks
The concrete spec is [`../spec/milestone-1.md`](../spec/milestone-1.md) and the build order is [`../spec/milestone-1-tasks.md`](../spec/milestone-1-tasks.md). The task list includes taking **one idle RAM reading from Carlo's current Haloy install on his VPS** at measurement time.

## What the ambition costs (said plainly)
- 💸 This is the biggest possible first milestone: our own proxy path, our own deploy engine, auth, a store, a scheduler, TLS, and previews, before anything is "done".
- ⏳ The slice order is the safety net: if time runs out, slice 1 alone is still a usable deploy tool, and slices 1 + 2 are a usable team tool.
- ⚠️ The proxy (0012) is the biggest risk on the critical path. It is the first thing to decide and the first thing to build.
- 🧪 Every slice needs the real-VPS test, which takes time to do properly.

## Explicitly out of milestone 1
- 🖥️ Any UI or dashboard (0017).
- 📈 Monitoring beyond a link to Beszel, plus at most on-demand numbers in `status` (0014).
- 💾 Database backups and restore (0015): they come right after, since rebuild-from-scratch (0007) needs them.
- 🌐 Multi-server registry join (0013): the CLI can hold several server contexts (0018), but the cross-server overview comes later.
- 🛡️ Read-only role, fine-grained roles, token rotation tooling, device-code login (0010).
- 🔁 Failover (0007).
- 🧬 Env integration beyond "deploy receives env vars" (0011).

## Consequences
- ➕ A clear pass/fail test for "is this real?".
- ➕ Carlo gets the full feel (laptop login, CI keys, previews) in one milestone.
- ➖ Large scope: slower to the first working deploy than engine-only. Mitigated by the slice order.
- ➖ Backups arrive after milestone 1, so milestone 1 is not yet a full disaster-recovery story.

## Alternatives considered
- 🅐 Engine only with a bootstrap key: smallest, but only usable from the server or by sharing one key.
- 🅑 Engine + login and API keys: the same, minus previews.
- 🅒 Engine + previews, no login: the most visible feature, but no real auth on a reachable daemon.

Carlo picked the union of all three.
