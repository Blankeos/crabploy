# Sources checked: Kamal and DHH (failover and comparison pages)

Read on **2026-12-17** by fetching the live pages. Quotes used in the docs are word for word from these pages, with their source. Claims about Kamal in the comparison page come only from these pages; anything not found there is marked "none documented", "not measured" or "unverified" on that page.

## Quoted in the "Failover philosophy" page and in ADR 0025 (section 11.3)

| Source | Date shown | Quoted passage |
|---|---|---|
| David Heinemeier Hansson, [Introducing Kamal](https://world.hey.com/dhh/introducing-kamal-9330a267) | February 28, 2023 | "Kamal marries the procedural simplicity of Capistrano with the advantages of modern containerization techniques. It sits on top of basic Docker, and harvests all the benefits you get from isolated containers with a sliver of the complexity associated with most other solutions." |
| David Heinemeier Hansson, [Kamal 2: Thou need not PaaS](https://world.hey.com/dhh/kamal-2-thou-need-not-paas-c9e8bd53) | October 3, 2024 | "Kamal was our ticket out of the cloud. A simple tool for deploying containerized applications onto our own hardware, without the need for the complexity of something like Kubernetes." |
| Kamal documentation, [Kamal — Deploy web apps anywhere](https://kamal-deploy.org/) | none shown | "Docker Swarm is much simpler than Kubernetes, but it’s still built on the same declarative model that uses state reconciliation. Kamal is intentionally designed around imperative commands, like Capistrano." |

Also read, not quoted: David Heinemeier Hansson, [We have left the cloud](https://world.hey.com/dhh/we-have-left-the-cloud-251760fb) (June 23, 2023), which says the stack uses "Kamal to do zero-downtime app deploys and rollbacks".

**What the sources do not say.** None of them discusses failover, recovery or backups. An earlier draft of the failover page said that "stateless apps are the easy case, and the hard part is the data" is Kamal's stance; no page read here says that, so the claim was removed. The connection between Kamal's simplicity and Crabploy's recover-fast stance is Crabploy's own reasoning and is labelled as such.

## Used for the Kamal column of the comparison page

- [Kamal — Installation](https://kamal-deploy.org/docs/installation/): SSH with root by default, installs Docker, builds the Dockerfile and pushes the image, `kamal-proxy` on ports 80 and 443, routes after `GET /up` returns 200, a load balancer is needed for several servers.
- [Proxy](https://kamal-deploy.org/docs/configuration/proxy/): `kamal-proxy`, automatic HTTPS through Let's Encrypt "requires that we are deploying to one server and the host option is set". [kamal proxy](https://kamal-deploy.org/docs/commands/proxy/): zero-downtime deployments.
- [Booting](https://kamal-deploy.org/docs/configuration/booting/): hosts booted in groups with a limit and a wait. [Roles](https://kamal-deploy.org/docs/configuration/roles/): server roles (web, job), not user roles. [Configuration overview](https://kamal-deploy.org/docs/configuration/overview/): destinations (`-d staging`).
- [Registry](https://kamal-deploy.org/docs/configuration/docker-registry/): Docker Hub by default; a server name starting with `localhost` starts a local registry. [GitHub releases](https://github.com/basecamp/kamal/releases): 2.8.0 (2025-10-19) "Use local docker registry to push and pull app images"; 2.12.0 (2026-06-18) is the latest read. The repository licence is MIT.
- [kamal audit](https://kamal-deploy.org/docs/commands/audit/), [kamal lock](https://kamal-deploy.org/docs/commands/lock/), [kamal rollback](https://kamal-deploy.org/docs/commands/rollback/), [kamal accessory](https://kamal-deploy.org/docs/commands/accessory/), [Accessories](https://kamal-deploy.org/docs/configuration/accessories/).

## Not verified

- "Rails 8.1.2 and later no longer needs a registry": not found in the docs or release notes read. The comparison page says "unverified".
- Kamal's memory use: not measured.
- Kamal templates, a web UI and per-pull-request previews: none found in the docs read. Absence from the docs is not proof that nothing exists.
