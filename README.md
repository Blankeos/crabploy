<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/crabploy-lockup-horizontal-dark.svg">
    <img alt="Crabploy" src="assets/brand/crabploy-lockup-horizontal.svg" width="420">
  </picture>
</p>

<p align="center">
  <b>Deploy to your own server.</b><br>
  Zero-downtime deploys, rollbacks and preview deployments from your terminal. Written in Rust.
</p>

<p align="center">
  <a href="https://crabploy.carloantonioct.workers.dev">Docs</a> ·
  <a href="docs/overview.md">Overview</a> ·
  <a href="docs/guides/install.md">Install</a> ·
  <a href="docs/adr/README.md">Decisions</a>
</p>

---

## Install

On your server (a fresh Linux VPS, as root):

```sh
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/install-server.sh | sudo sh
```

On your laptop:

```sh
curl -fsSL https://github.com/Blankeos/crabploy/releases/latest/download/crabploy-installer.sh | sh
```

## Deploy

Four lines describe an app:

```toml
# crabploy.toml
name   = "hello"
image  = "traefik/whoami"
domain = "hello.example.com"
port   = 80
```

```sh
crabploy login https://deploy.example.com   # once per server
crabploy deploy                             # health-checked, no downtime
```

Push to deploy from GitHub, a preview for every pull request, rollbacks, encrypted backups and a dashboard for your phone: see the [docs](https://crabploy.carloantonioct.workers.dev).

## More

- `crabployd` runs on your server (daemon and proxy). `crabploy` is the CLI for your laptop and CI.
- Contributing and tests: [CONTRIBUTING.md](CONTRIBUTING.md). Security: [SECURITY.md](SECURITY.md).
- Logo files and their rules: [assets/brand](assets/brand).
- License: [MIT](LICENSE)
