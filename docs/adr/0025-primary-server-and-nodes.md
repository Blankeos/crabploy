# 0025. A primary server and extra nodes

- Status: 🟡 Proposed (not part of milestone 1; nothing in this ADR is built)
- Date: 2026-12-18

## 🧭 In one minute

- **Every server you log in to is a primary**, even a single machine with no nodes. A primary is simply any `crabployd` you log in to. Logging in always targets a primary, and CLI profiles are always primaries. Users never log in to a node directly.
- **One machine is the default and stays that way.** No new concepts, no config, no extra RAM: a single-machine setup never mentions nodes.
- The server you log into is a **primary**: it owns accounts, login, app definitions and the audit log (a small PaaS backend).
- If you have more machines, each is a **node**: it also runs `crabployd`, **joins** the primary once, and then you deploy an app *to* a chosen node from the same login.
- Each node serves its own apps with its own proxy and its own certificates. The primary never carries app traffic.
- No clustering, no scheduler, no automatic failover. You choose the node.

## Context

Proposed model: the server you log into behaves like a PaaS backend that maintains auth and app state. Several machines are a different concept: additional machines that also run `crabployd` and are connected to the main server.

Where the existing ADRs stand:

- **0002** says every server runs an independent daemon, tied together by a lightweight registry.
- **0013** put that registry in a git file joined with daemon state. It is being dropped: the server is the source of truth, and recovery comes from encrypted off-server backups.
- **0018** gives the CLI local *profiles*, one per server it is logged into. This stays.
- **0007** requires rebuilding a server from backups, not automatic failover.
- **0020** sets a low idle-RAM goal.

Without a registry, 0002's "lightweight registry" has no home. This ADR defines what replaces it: not a file, but a **primary that knows its nodes**.

## Decision (proposed)

### 1. 🏷️ Terms

| Term | Meaning |
|---|---|
| **Primary** | Any `crabployd` you log in to, including a single machine with no nodes. Owns accounts, tokens, app definitions, deploy history and the audit log. Every installation starts as a primary, and logging in always targets a primary. |
| **Node** | An optional extra machine running `crabployd` that has **joined** a primary. Runs apps, a proxy and certificates for them. It is reachable only through its primary and is never logged into directly by users. |
| **Profile** | What the CLI keeps locally for a primary (0018). Every profile is a primary. Nodes never get a profile: you log in once, to the primary. |

Why "node": short, neutral, and not tied to a clustering product. "Worker" implies a scheduler handing out jobs, which this design does not have. "Server" stays reserved for the primary, since that is the word users already use. The terms can change before acceptance; the structure does not depend on them.

### 2. 🗃️ What each side stores

| | Primary | Node |
|---|---|---|
| Accounts, roles, API keys, sessions | ✅ | ❌ (verifies requests with the primary's signature, see 3) |
| App definitions (`crabploy.toml` as deployed), deploy history | ✅ | the current spec of its own apps, enough to keep them running |
| Audit log | ✅ (nodes report events to it) | a short local buffer while the primary is unreachable |
| Running containers, volumes, routes, certificates | its own apps | its own apps |
| Backups | snapshot of the primary state (per the backups ADR) | snapshot of its own apps' state, pushed to the same off-server storage |

The primary is the source of truth for *what should run where*. Each daemon, primary or node, is the source of truth for what *runs on that machine* (0003 still holds per machine).

### 3. 🤝 How a node joins

1. On the primary, an admin runs `crabploy nodes join-token` (name optional). It prints a **one-time join token** that expires quickly (for example 1 hour) and is spent on first use.
2. On the new machine the existing server installer runs with the token (`install-server.sh ... --join <primary-host> --token <join-token>`). Without those flags it installs a primary, as today.
3. The node generates its own key pair locally and sends its public key plus the token. The primary records the node and returns its own signing information.
4. From then on both sides authenticate each other with these keys over TLS. Primary-to-node requests are signed by the primary, and the node checks the signature. Node-to-primary requests are signed by the node.
5. **Revoke:** `crabploy nodes rm <node>` on the primary removes the node's key. The node can no longer report to or take orders from the primary. Apps already running on it keep running until someone stops them on that machine.

Open detail: whether to use plain public-key signatures or mutual TLS with certificates issued by the primary. Both fit; the choice is an implementation detail for the build phase.

### 4. 🚀 Deploy flow

- **Images:** the node pulls images itself from the registry named in the app definition. The primary never relays images. (The same rule as a single machine: the server pulls.)
- **Telling a node what to run:** two shapes were considered (see section 10). **Recommendation: the node polls (or holds a long-lived outbound connection to) the primary.**
  - A node needs no inbound port open to the primary, so nodes behind NAT or strict firewalls work, and the primary does not need to reach every machine.
  - Only the primary's address needs to be reachable.
- **Flow:** `crabploy deploy --node edge-1` → the primary checks permission, records the deploy, and queues it for that node → the node picks it up, runs the same engine as a single machine (health check, swap, rollback) → the node reports each step back.
- **Status and logs:** the CLI asks the primary. Status comes from the node's last report. Live logs are streamed on request through the primary (the node opens an outbound stream while someone is watching), so clients never connect to nodes directly.
- **Rollback, destroy, previews:** the same commands, routed by the primary to the right node. Previews run on the node their app runs on.

### 5. 🌐 Traffic

- Every node runs **its own proxy** and gets **its own certificates**.
- DNS for an app's domain points at the node that runs it. The primary is not in the request path.
- There is **no cross-node proxying** in this proposal: an app on one node is not reachable through another node.
- The primary keeps the generated-domain rules of 0023 per node (each node uses its own public IP).

### 6. 💥 Failure modes

| What breaks | What happens |
|---|---|
| **Primary down** | Nodes keep serving running apps. Deploys and logins pause. The node keeps its short audit buffer and reports it when the primary returns. State is restored from the encrypted backups (backups ADR), then nodes reconnect with their existing keys. |
| **Node down** | The primary shows it as `unreachable` with the time of its last report. Nothing is moved automatically (0007): you restore the node from its backup onto a new machine, or redeploy the apps to another node yourself. |
| **Network split between primary and a node** | The node keeps serving what it has. Queued deploys wait. On reconnect the node reconciles by asking the primary for its current assignment, and never acts on stale orders (each order carries a version). |
| **Primary lost for good** | Rebuild it from backups onto a fresh VPS. Nodes reconnect if the new primary keeps the same address and keys. Otherwise rejoin with new tokens. |

The primary is a single point of failure for control (not for traffic). That is accepted and bounded by the backups ADR.

### 7. 🔁 What this changes in earlier ADRs

**Superseded:**
- **0002's registry sentence.** "A lightweight registry ties servers together" is replaced by "a primary that knows its nodes". 0002 gets a status note.
- **0013 (registry in a git file).** Already dropped in favour of server-as-source-of-truth plus backups. The cross-machine overview it wanted is provided by `crabploy nodes ls` and `crabploy status` against the primary, not by a file.
- **0003's "git is the truth for what is intended".** The primary now holds the deployed definition of each app, and the app's own `crabploy.toml` in its own repo remains the author's intent. 0003 gets a status note.

**Still true:**
- 🚫 **No clustering.** No Swarm-style setup, no Raft, no leader election.
- 🚫 **No scheduler** that decides where an app runs or moves apps automatically. You choose the node.
- 🧱 **No automatic failover** (0007).
- 🔓 **Each machine can serve its apps without the primary** for as long as it stays up.
- ⚖️ **Single machine = zero overhead** (0017, 0020).

### 8. ⌨️ CLI and footprint

CLI:
- Profiles stay one per **primary** (0018). Nodes are not logged into.
- `crabploy nodes ls [--json]`, `crabploy nodes join-token`, `crabploy nodes rm <node>`, `crabploy nodes rename <node> <name>`.
- Choose the target with `--node <name>` or a `node = "..."` key in the app's `crabploy.toml`. With no nodes joined, there is no `node` concept at all and these commands report "no nodes".
- `crabploy status` shows the node column only when at least one node exists.

Footprint (0020):
- A node is **the same `crabployd` binary in a different mode**, with no extra process.
- The primary adds a small table of nodes and a polling endpoint. With zero nodes this costs nothing measurable.
- The node's idle cost target stays in line with a single machine plus one outbound connection. This must be measured when it is built; no number is claimed here.

### 9. ⛔ Out of scope

- Moving an app between nodes automatically, load balancing across nodes, or a scheduler.
- Cross-node networking (apps on different nodes talking over a private overlay network).
- Highly available primaries (two primaries, leader election).
- Shared volumes between nodes.
- A node joining more than one primary.
- A dashboard for node management beyond the four screens of 0024 (a node column on the apps list is fine).

### 10. ⚖️ Alternatives considered

| | What it is | Verdict |
|---|---|---|
| **A. Independent servers + read-only CLI overview** | Every server is its own primary. The CLI profiles list is the only link, and a view command asks each server. | ✅ Simplest, and **it is what ships first** because it needs no new design. But there is no single login, no shared accounts, and no deploying to a chosen machine from one place. |
| **B. Primary + nodes, primary pushes orders** | The primary calls each node's API to run things. | ➖ Simple on paper, but the primary must reach every node (open inbound port, NAT problems), and each node exposes a control API to the internet. |
| **C. Primary + nodes, node polls or holds an outbound stream** | Nodes initiate every connection to the primary. | ✅ **Recommended.** Works behind NAT, the nodes expose no control port, and failure behaviour is simple (a node that cannot reach the primary just keeps what it has). The cost is a small delay on orders and a long-lived outbound connection. |
| Swarm / Kubernetes-style cluster | Shared scheduler and state. | ❌ Rejected again (0002): far too heavy and against the product principle. |

**Recommendation:** ship **A** as the real multi-machine story first (it is already how milestone 1 works with profiles). If shared accounts and one-login deploys to several machines become necessary, build **C**. Do not build B.

## Consequences

- ➕ One login and one audit log for several machines.
- ➕ A single machine pays nothing.
- ➕ Nodes need no inbound control port.
- ➖ The primary is a single point of failure for control, and its backups become more important.
- ➖ A new trust relationship (join, keys, revoke) to design and test carefully.
- ➖ The API grows (node reports, order queue, log streams).

## ❓ Open questions for the maintainer

1. Is the term **node** right, or do you prefer another word (for example "worker", "agent", "satellite")?
2. Is shipping **A first** (independent servers, read-only overview) acceptable, with **C** only when you need one login across machines?
3. Should an app be allowed to run on **several nodes at once** (the same app on node A and node B), or is one node per app a hard rule for now? The proposal assumes one node per app.
4. Should a node's apps remain **manageable directly** (CLI to the node) when the primary is down, as an emergency path, or is "restore the primary first" enough?
5. When a primary is rebuilt from backup at a **new address**, is re-joining nodes by hand acceptable, or should nodes find the new primary through a stable DNS name you control?
