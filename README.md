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

Crabploy is two programs: `crabployd`, the daemon and proxy on your server, and `crabploy`, the command line on your laptop or in CI. What is built, and what has and has not been tested, is listed in [docs/spec/verified.md](docs/spec/verified.md).

The logo files and their rules are in [assets/brand](assets/brand).

## Contributing: the CLI reference

The CLI reference pages are generated: `docs-site/docs/crabploy-cli.mdx` from the clap definition in `crates/crabploy/src/cli.rs`, and `docs-site/docs/crabployd-cli.mdx` from `crates/crabployd/src/cli_help.rs`. Add a command or a flag there and run `just cli-docs`; CI fails if a committed page is stale.
