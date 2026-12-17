# Where builds happen

The user guide for building (ADR 0028). The same text is on the docs site as "Where builds happen".

An image has to be built somewhere. Pick one per deploy:

1. **On CI or your laptop, push to a registry, the server pulls** (available, **recommended**): the same proven flow Kamal uses. `image = "ghcr.io/you/shop"` and `crabploy deploy --tag <tag>`; for a private image set `CRABPLOY_REGISTRY_USER` and `CRABPLOY_REGISTRY_PASSWORD` for the deploy. Builds never use the server's CPU or memory, the registry caches layers, and rollbacks pull a known image.
2. **On your laptop or CI, push straight to the server** (available): `crabploy deploy --build local` builds with Docker where you are, for the server's CPU, and uploads the image to the server, no registry. It uploads the whole image on each deploy for now. See [ADR 0031](../adr/0031-build-locally-and-upload-the-image.md).
3. **On the server** (available): `build = "."` uploads your folder and the server builds the Dockerfile. Simplest to start: no CI, no registry. The build uses the server's CPU and memory. Details below.

Which one: real projects, 1 (recommended). Off-server builds without a registry, 2. Just trying it out or no CI yet, 3. An app can mix them per service.

## 3. Build on the server

Have a Dockerfile? You do not need a registry. Put `build` in the file and `crabploy deploy` sends your folder to the server, which builds the image there and swaps it in.

```toml
name   = "shop"
build  = "."
port   = 3000
domain = "shop.example.com"
```

```bash
crabploy deploy
# -> uploading the build context for shop (1.2 MB, 84 files)
# -> building the image on the server
#    | #5 [2/5] RUN npm ci
#    | ...
# -> built the image
# -> started the new version
# -> healthy
# -> traffic switched to the new version
# done: shop is live at https://shop.example.com
```

The rest is the same as any deploy: the new version starts next to the old one, passes its health check, then takes the traffic. A build that fails never touches the running version.

## 🪜 What happens

1. **Pack.** Your folder becomes one `.tar.gz`. `.dockerignore` is honoured the way Docker does it, and `.git` is left out unless you write `!.git`. The Dockerfile is always kept.
2. **Upload.** It goes to the server in small pieces, so a slow connection still works.
3. **Build.** The server runs `docker build` (BuildKit) and streams the log to your terminal. Layers are cached between deploys.
4. **Swap.** Health check, switch, drain: the normal zero-downtime deploy.

## ⚙️ The keys

| You write | It builds |
| --- | --- |
| `build = "."` | the `Dockerfile` in the folder `crabploy.toml` is in |
| `build = "web"` | `web/Dockerfile`, with `web` as the build context |
| `build = "Dockerfile.prod"` | that Dockerfile, with its folder as the build context |
| `build = "docker/web.Dockerfile"` | that Dockerfile, with `docker` as the build context |

For a Dockerfile outside the context, or build arguments, use the table:

```toml
name = "shop"

[build]
context    = "web"
dockerfile = "docker/Dockerfile.prod"
args       = { NPM_TOKEN = "${NPM_TOKEN}" }
```

With `image` next to `build`, the image is built where the deploy runs and pushed to that registry name, and the server pulls it (ADR 0033); see the docs site page "Where builds happen and how they ship".

In a multi-service app each service chooses: `[services.web]` can use `build` while `[services.db]` uses `image`.

`crabploy deploy --no-cache` builds without the layer cache.

## 📜 Build logs and status

- The build log streams during the deploy, and with `--json` every line is an event: `{"event":"build","status":"log","message":"..."}`.
- `crabploy logs shop --build` shows the log of the last build, also after it failed.
- `crabploy status` shows `building` or `queued` next to a service whose image is being built.

## 🚦 One build at a time

The server builds one image at a time. A second deploy that needs a build waits and says so. A build that takes more than 15 minutes is stopped. If you press Ctrl-C while it builds, the build is cancelled on the server and the running version carries on untouched.

## 🔐 Build arguments are not secrets

Crabploy keeps the values of build arguments (`[build] args`) out of its own records: they are not stored with the app, not in the audit log (which lists only the names), and any exact occurrence in the build output is replaced with `***`. Docker itself still writes build arguments into the image history, so do not use them for secrets that must stay inside the image's reach. Pass real secrets with `env` at run time.

## 🧹 Disk

The server keeps the last **3** builds of each app, so a rollback is instant and needs no rebuild. Older ones are removed after a deploy. Destroying an app (or an expired preview deployment) removes all of its images and its build log.

If a build is bigger than the limit (**256 MB** compressed), the upload is refused and says what to add to `.dockerignore`. `build_max_context_mb`, `build_timeout_secs` and `build_keep_images` in `server.toml` change the limits.

## ⚖️ Build here or build in CI?

Building on the server is the simple way to start: no registry, no extra account, one command. It uses the server's CPU and memory while it runs, and a big build on a small server slows the apps for a while. For real projects the recommended way is option 1: build in CI, push the image to a registry and keep `image = "..."`. An app can mix them.

## 🧱 What you need

- The Docker command and its **buildx** plugin on the server. The server installer's Docker install includes both.
- A base image that is public. For a private base image, run `docker login` once for the daemon's Docker settings (`<data dir>/.docker`). Crabploy does not pass registry credentials to builds yet.

## 🔁 In CI

[`examples/ci/push-to-deploy-build.yml`](../../examples/ci/push-to-deploy-build.yml) deploys on every push to `main` with no registry: the runner uploads the repository to the server and the server builds it. The image-based sample is [`push-to-deploy.yml`](../../examples/ci/push-to-deploy.yml).

## 🔬 For maintainers

- Code: `crates/crabployd/src/build.rs` (upload, queue, `docker build`, pruning), `crates/crabploy/src/context.rs` (packing and `.dockerignore`), the build step in `crates/crabployd/src/engine.rs`.
- Test: `crates/crabployd/tests/build.rs` runs the whole story against real Docker: `scripts/test-in-linux.sh -p crabployd --test build -- --nocapture`. It prints `MEASURED:` lines.
- The Linux test image carries the buildx plugin (`scripts/linux-test.Dockerfile`).
