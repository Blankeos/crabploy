# 0025. A primary server and extra nodes

- Status: 🟡 Proposed (not part of milestone 1; nothing in this ADR is built)
- Date: 2026-12-18

## ✅ Decisions recorded (2026-12-17)

The maintainer accepted two of the recommendations in sections 11 and 12. The status of this ADR stays Proposed, because the node model (sections 1 to 10) is not accepted.

| Decision | Result |
|---|---|
| **1.** Recover fast is the stated failover philosophy. Automatic failover (Path 1, section 11) is out of scope for v1 and v1.x. (Open question 6.) | ✅ Accepted |
| **2.** `replicas = N` on one machine ships before nodes (section 12.4). (Open question 9.) | ✅ Accepted |
| **3.** Whether `crabploy nodes replace` and a guided `crabploy recover` are part of the first nodes release. (Open question 7.) | ⏳ Open |

All other open questions at the end of this ADR remain open.

## 🧭 In one minute

- **Every server you log in to is a primary**, even a single machine with no nodes. A primary is simply any `crabployd` you log in to. Logging in always targets a primary, and CLI profiles are always primaries. Users never log in to a node directly.
- **One machine is the default and stays that way.** No new concepts, no config, no extra RAM: a single-machine setup never mentions nodes.
- The server you log into is a **primary**: it owns accounts, login, app definitions and the audit log (a small PaaS backend).
- If you have more machines, each is a **node**: it also runs `crabployd`, **joins** the primary once, and then you deploy an app *to* a chosen node from the same login.
- Each node serves its own apps with its own proxy and its own certificates. The primary never carries app traffic.
- No clustering, no scheduler, no automatic failover. You choose the node.
- **Failover stance (section 11):** recover fast instead of failing over. If the primary is down, apps keep serving and only deploys and logins pause. A lost node or primary is replaced from backups, and the replacement is made quick and rehearsed.
- **"One CLI, many servers" already works today** through profiles. Nodes are a different, later feature.
- **Replicas and load balancing (section 12) are a third, separate idea.** Proposed staging: replicas on one machine first, then stateless replicas across nodes with DNS or an external load balancer. Nothing is built.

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

### 11. 🧯 Failover and recovery: feasibility (added 2026-12-18)

Two separate features are easy to mix up under "multiple machines":

1. **One CLI, many servers.** Available today. `crabploy login` saves a profile per server (0018) and any command can target any of them. Each server is independent. No new design is needed.
2. **Nodes** (sections 1 to 10 of this ADR): several machines under one primary, with a policy for what happens when a machine or the primary is lost. Not built.

Section 6 already states the shape of a failure. This section tests how far that can be pushed, in two directions: **Path 1**, automatic failover like a cluster scheduler, and **Path 2**, fast recovery with a rehearsed rebuild (0007). The labels A, B and C in section 10 are about how a primary talks to nodes and are unrelated to these paths.

#### 11.1 Control plane and data plane

| | Control plane (the primary) | Data plane (each node, or a single server) |
|---|---|---|
| Does | Accounts, login, app definitions, deploy history, audit log, deploy orders | Proxy, certificates, running containers, volumes |
| If it is down | Logins and deploys pause. Nothing else changes. | Only the apps on that machine are down. |
| State | The SQLite store, backed up off-server (0026) | The containers and volumes of its own apps, backed up per app (0026) |

The split is what makes the primary's failure survivable without any failover machinery: a dead primary stops *management*, not *traffic*. The proxy of every machine keeps serving its last known configuration, and each machine renews its own certificates (section 5). The remaining risk is that nobody can deploy or log in until the primary is restored.

#### 11.2 Path 1: automatic failover (cluster-style)

What it needs, piece by piece:

| Piece | What it takes | Cost |
|---|---|---|
| A standby copy of the primary's state | Continuous replication of the SQLite store to a second machine (a Litestream-style stream) or a backup every few minutes. Data loss window is the replication lag. | Medium. Extra network, an extra always-on process or a shorter timer, and a second machine that must stay patched. |
| **Manual** promotion of the standby | An admin runs one command on the standby, then repoints DNS or the CLI profile. | Cheap once the copy exists. |
| **Automatic** promotion | The machines must agree on exactly one primary. That needs a quorum of three voters or an external witness. With two machines, a network split makes both believe they are primary (split-brain): two sets of accounts, two ACME accounts, diverging deploy history. | Hard. This is the leader election and consensus that 0002 and section 7 rule out, and it adds constant heartbeat traffic and RAM against 0020. |
| Moving an app from a dead node to another node | Reliable failure detection (a slow network looks like a dead node), a decision about who restarts the app (so it never runs twice), images and secrets available on the target, and the app's data. | Stateless apps: medium. **Stateful apps: hard.** Data needs replication (per database engine, each with its own rules) or shared storage, and a crash-consistent copy is not a failover. |
| Sending visitors to the new machine | Low-TTL DNS updated through a provider API, or an external load balancer. The new node also needs certificates for the moved domains (HTTP-01 only works after DNS points at it, or a shared certificate store, or DNS-01). | Medium, and provider-specific. |

Verdict: feasible as a large, separate project. It would turn a tool with a few megabytes of idle memory into a small cluster manager and move the hard part (stateful data) onto Crabploy. **A primary that can be extended onto another machine** has three levels: a cold standby rebuilt from backups (Path 2), a warm standby promoted by hand, and an automatically elected primary. Only the first two fit the product principle (0017). The third is not planned.

#### 11.3 Path 2: recover fast instead of failing over

The stated philosophy: a replaceable server, a rehearsed rebuild, and no promise of zero downtime. This follows 0007: stateless apps are the easy case, data persistence is the hard part and gets explicit backup and restore.

**Why recover fast (sources).** Kamal and its author describe the same preference for simple, hand-run tooling over a system that reconciles state by itself. These passages are copied exactly; none of them discusses failover directly, and the link to failover is this ADR's own reasoning. Read on 2026-12-17.

- "Kamal marries the procedural simplicity of Capistrano with the advantages of modern containerization techniques. It sits on top of basic Docker, and harvests all the benefits you get from isolated containers with a sliver of the complexity associated with most other solutions." David Heinemeier Hansson, [Introducing Kamal](https://world.hey.com/dhh/introducing-kamal-9330a267), February 28, 2023.
- "Kamal was our ticket out of the cloud. A simple tool for deploying containerized applications onto our own hardware, without the need for the complexity of something like Kubernetes." David Heinemeier Hansson, [Kamal 2: Thou need not PaaS](https://world.hey.com/dhh/kamal-2-thou-need-not-paas-c9e8bd53), October 3, 2024.
- "Docker Swarm is much simpler than Kubernetes, but it’s still built on the same declarative model that uses state reconciliation. Kamal is intentionally designed around imperative commands, like Capistrano." Kamal documentation, [Kamal — Deploy web apps anywhere](https://kamal-deploy.org/).

Automatic failover is a state-reconciling system of the kind these passages set aside (Path 1 above). The user-facing version of this reasoning, with the seven failover approaches side by side, is the "Failover philosophy" docs page.

What exists today (0026):
- Encrypted off-server snapshots of the server state and of the data of each service, on a timer.
- `crabployd restore` and `crabploy restore --all` rebuild a fresh server, and `crabploy backup verify` checks that the newest backup decrypts.
- Measured once, locally: deleting a server with six apps and restoring onto a new empty one took **56 seconds**, data included. This used a local test environment, a local object store, and images already present. It is a floor for the mechanics, not a promise for a real VPS and a real network.

What the node model adds or needs (all cheap compared with Path 1):
- **A stable primary address.** The primary is addressed by a DNS name you control with a low TTL, so a rebuilt primary on a new machine is reached by the same name. Nodes reconnect with their existing keys because the node registry (names and public keys) is inside the restored snapshot.
- **`crabploy nodes replace <old-node> <new-node>`.** The primary already holds every app definition, so a replacement node can be given the old node's apps in one command. App data comes back from the per-app backups (0026). This is "spin up the next one" for a node.
- **`crabploy recover`** (a guided command, not an automatic one). It walks through the runbook: install on the new machine, restore the state, repoint the profile or DNS, confirm the nodes reconnect, restore the data of each app. It prints each step so the runbook and the tool cannot drift apart.
- **A restore drill.** A documented command or scheduled CI job that restores the newest backup onto a throwaway machine and checks that the apps answer. An untested backup is not a backup.

What a user feels:
- **A node dies:** its apps are down until the node is replaced. Apps on other nodes are unaffected.
- **The primary dies:** every app keeps serving. Nobody can deploy or log in until the primary is restored. This is the accepted trade-off of section 6.

#### 11.4 Recommendation

- Adopt **Path 2 as the stated philosophy** and the default for v1 and v1.x. Document it as a philosophy section in the user docs (done: the "Failover philosophy" page).
- Leave **Path 1 out of scope.** No consensus, no automatic promotion, no scheduler moving apps between machines.
- Keep one small, later option open, **only if real use shows the need**: a warm standby primary with manual promotion (state replicated, one command to promote). It stays a human decision, so split-brain cannot happen by itself.
- Build order if nodes are accepted: join and deploy-to-node first, then `nodes replace`, then `recover`, then the restore drill. Each step is useful without the next.

| Piece | Cost |
|---|---|
| Control/data plane split, apps keep serving while the primary is down | ✅ Already the design (section 6) |
| Encrypted backups, restore, verify | ✅ Built and tested locally (0026) |
| Stable primary DNS name, node registry in the snapshot | 🟢 Cheap |
| `nodes replace`, `recover`, restore drill | 🟢 Cheap to 🟡 medium |
| Warm standby with manual promotion | 🟡 Medium (replication stream, promotion command) |
| Automatic leader election, automatic promotion | 🔴 Hard, not planned |
| Moving apps off a dead node automatically | 🔴 Hard, not planned |
| Replicated data volumes for stateful apps | 🔴 Hard, not planned |

### 12. ⚖️ Horizontal scaling and load balancing (added 2026-12-18)

A third idea sits next to "one CLI, many servers" and "nodes": **run several copies (replicas) of one app and spread traffic across them.** It is separate from failover. Replicas answer "one copy is not enough"; failover (section 11) answers "the machine is gone". Nothing in this section is built.

#### 12.1 What exists today

Checked in the code (`crates/crabploy-proxy/src/router.rs`):
- Each route of an app points at **exactly one backend** (`RouteEntry.target`). There is no list of backends per route and no balancing policy.
- The proxy already has the parts a balancer needs for one backend: a connection per request, an in-flight request counter per backend, and graceful **draining** during a swap.
- Health is checked **when deploying** (the new backend must be healthy before traffic moves, and a failing version is refused). There is no continuous health check that removes a backend that fails later.
- `crabploy.toml` has no `replicas` key.

#### 12.2 Layer 1: replicas on one machine

Proposed: a `replicas = N` key per service in `crabploy.toml` (default 1, so nothing changes for anyone).

| Piece | What it takes | Cost |
|---|---|---|
| Start N containers of one service | The engine already starts and names containers for a swap. N copies means N names and N published addresses. | 🟢 Cheap |
| Spread requests across them | Give a route a list of backends. Round-robin or fewest in-flight requests (the in-flight counter already exists). | 🟢 Cheap |
| Rolling deploys one replica at a time | Start the new copy, wait for health, add it, drain one old copy, repeat. This makes updates smoother and keeps capacity during a deploy. | 🟡 Medium (the swap code assumes one old and one new backend) |
| Remove a failing replica | A periodic health probe per backend and passive failure detection (a few failed connections takes it out for a short time). | 🟡 Medium |
| Sticky sessions | A cookie or client-address rule that sends a visitor to the same replica. Many apps do not need it. | 🟡 Optional, later |
| Stateful services | Replicas of a database or of a service sharing one volume are **not** safe by default (two writers). Allowed only for services that declare they are stateless. A service with a volume or a `[backup]` section refuses `replicas > 1` unless told otherwise. | 🟢 A guard, not a feature |

Honest value: one machine gives **throughput across CPU cores and smoother rolling updates**, not protection from the machine dying.

#### 12.3 Layer 2: replicas across several nodes

Requires nodes (sections 1 to 10), with the one-node-per-app rule (open question 3) relaxed to allow the same stateless app on several nodes.

| Piece | What it takes | Cost |
|---|---|---|
| Choose where the copies run | `replicas` plus a node list for the app, with the primary recording which node runs which copy. | 🟡 Medium |
| Send visitors to the right node | Options: (a) **several DNS A records** (round-robin DNS: free, no extra component, but clients cache records and a dead node keeps receiving traffic until the record is removed); (b) an **external load balancer** such as Cloudflare's, which health-checks nodes and terminates TLS for you; (c) the **primary forwarding** to node addresses, which puts the primary in the request path and makes it a single point of failure for traffic, against the design in section 5. | (a) 🟢 cheap, weak; (b) 🟡 medium, provider-specific; (c) 🔴 against the design |
| Remove a dead node from rotation | The primary sees a node stop reporting and edits DNS through a provider API, or the external load balancer does it. | 🟡 Medium, provider-specific |
| **TLS certificates on several nodes** | HTTP-01 validation reaches only one node when several share a name. Either each node obtains its own certificate (works when DNS answers with every node and the validation request lands on a node that holds the token, which needs care), the primary obtains one and distributes it, or DNS-01 is used so that no node needs to be reachable. | 🔴 Hard, and needs its own decision |
| **Sessions and state** | Stateless apps work. Sessions held in one replica's memory, uploads written to a local disk and databases on one node do not, unless the app keeps them in a shared place. Crabploy cannot fix this for the app. | 🔴 Hard, and the app's responsibility |

#### 12.4 Recommendation: stage it

1. **Replicas on one machine first** (`replicas = N`, round-robin or fewest in-flight, rolling replacement, a guard for stateful services). Cheap, useful alone, and it reuses the proxy that exists.
2. **Then nodes with stateless replicas**, with traffic sent by **DNS records or an external load balancer** that the user chooses. Crabploy does not put the primary in the request path.
3. **Anything smarter only if real use needs it:** a built-in balancer across nodes, shared certificate storage, sticky sessions, autoscaling. None of it is planned.

Open decisions: whether `replicas` ships before nodes (recommended), the default balancing policy (round-robin or fewest in-flight), how a service declares that it is stateless, and how certificates work across nodes (decide when layer 2 is accepted).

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
5. When a primary is rebuilt from backup at a **new address**, is re-joining nodes by hand acceptable, or should nodes find the new primary through a stable DNS name you control? Section 11.3 recommends the DNS name.
6. ✅ **Accepted (2026-12-17).** Path 2 (recover fast, section 11) is the stated failover philosophy, with automatic failover (Path 1) out of scope for v1 and v1.x.
7. If nodes are built, should `crabploy nodes replace` and `crabploy recover` (section 11.3) be part of the **first** nodes release, or can they follow it?
8. Is a **warm standby primary with manual promotion** worth keeping as a "later, only if needed" option, or should it be ruled out now?
9. ✅ **Accepted (2026-12-17).** `replicas = N` on one machine ships **before** nodes (section 12.4).
10. Default balancing policy for replicas: round-robin, or fewest in-flight requests?
11. How does a service declare that it is **stateless** and safe to replicate, and should a service with a volume or a `[backup]` section refuse `replicas > 1` by default?
