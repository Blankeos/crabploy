# 0028. Build the image on the server from the app's Dockerfile

- Status: ✅ Accepted (extended by [ADR 0031](0031-build-locally-and-upload-the-image.md): building on the deployer's machine and uploading the image)
- Date: 2026-12-17
- Recommended approach (2026-12-18): build in CI or on a laptop and push to a registry that the server pulls (`image = "..."`), the same flow Kamal uses. The three ways are numbered 1 registry (recommended), 2 build locally and upload (ADR 0031), 3 build on the server (this ADR); see the docs page "Where builds happen".

## Context
Until now a service needed a ready image (`image = "ghcr.io/you/app:tag"`): the owner, or CI, built it and pushed it to a registry, and the server pulled it. The introduction page listed this as a non-goal ("not a build system"), and ADR 0013 dropped a Crabploy-run registry. Two things changed the weighing:

- Dokploy builds on the server from a Dockerfile (and from buildpacks), and so does Vercel, and many people choose a self-hosted deploy tool for exactly that: `git push` or one command, no registry account, no CI step to write.
- Building on the server is slower and uses CPU and memory of the machine that also serves the apps. It is the less recommended path for a busy server, and the right choice for a small one.

The decision is how to offer it with the least new surface, in the spirit of ADR 0020 (low footprint) and the preference for one way over two.

## Decision
**One way to build: on the server, from the app's Dockerfile.** There is no second build path (no local build and image upload, no registry run by Crabploy). The prebuilt-image path (`image = ...`) stays as it was.

**Schema.** A service has `image` or `build`, never both:

```toml
name   = "shop"
build  = "."
port   = 3000
domain = "shop.example.com"
```

- `build` is the folder to build from, relative to `crabploy.toml`.
- `dockerfile` (default `Dockerfile`) is a path inside that folder.
- `build_args` is a table of `--build-arg` values; `${VAR}` expands from the environment like everywhere else in the file.
- Each service of a multi-service app can use either.

**Upload.** `crabploy deploy` packs the folder into a `.tar.gz` and uploads it to the daemon in pieces of at most 4 MiB (`PUT /v1/apps/{name}/context/{id}?offset=N`), then deploys with the id of the upload. Pieces are used because the proxy answers a request that takes more than a minute with a 504; one piece is one request, so a slow link still works. Pieces must arrive in order and the server checks the offset. The packer follows `.dockerignore` with Docker's rules (`*`, `**`, `?`, classes, `!` lines, later lines win, a matching parent leaves out its contents). It always leaves out `.git` unless `.dockerignore` says `!.git`, and always keeps the Dockerfile and `.dockerignore`. The limit is 256 MB compressed (`build_max_context_mb` in `server.toml`); a bigger upload is refused with a message that says what to put in `.dockerignore`. An upload nobody deploys with is deleted after one hour.

**Build.** The daemon unpacks the archive into its data directory (refusing paths outside it and anything that unpacks to more than 4 GB), then runs `docker build` with BuildKit through the Docker CLI and the local socket, and streams the log back as events (`{"event":"build","status":"log","message":"..."}`). The Docker CLI and its buildx plugin must be on the server; the server installer installs them with Docker. The image is tagged `crabploy-build/<app>:<deploy id>` and labeled `crabploy.app` and `crabploy.build`. The Docker layer cache lives in Docker and is reused between deploys; `crabploy deploy --no-cache` skips it.

**Why the CLI and not the Engine API.** BuildKit builds through the Engine API need a gRPC session that the daemon would have to implement. The legacy builder of the API works but is deprecated and lacks `RUN --mount`, heredocs and other syntax that Dockerfiles now use. The CLI is the supported interface to BuildKit.

**Queue and limits.**
- One build at a time for the whole server. A deploy that needs a build waits for the slot; its stream says so, and `crabploy status` shows `building` or `queued` against the service.
- A build that runs longer than 15 minutes (`build_timeout_secs`) is stopped.
- When the client leaves (Ctrl-C on the laptop, a lost connection) a build in progress is stopped. A deploy that is past its build is not: it finishes, as every deploy does.
- A failed or stopped build changes nothing else: it happens before the old version is stopped, so the running version keeps serving and the error says so (code `build_failed`, exit 4).

**Images.** After a deploy goes live the daemon keeps the newest 3 built images of the app (`build_keep_images`) and removes older ones; Docker refuses to remove an image a container uses. A rollback goes back to a retained image without building. A rollback to an image that was removed fails with a message that says to deploy again. `destroy` (and the removal of an expired preview) removes every image built for the app and its build log. Previews build their own image.

**Build arguments and secrets.**
- Values travel in the deploy request over TLS, are never stored in the definition kept in the database, and are handed to the Docker CLI through its environment (`--build-arg NAME`, no value), so they are not in the process list.
- Any exact occurrence of a value (three characters or more) in the build output is replaced by `***` before it is streamed or written to the build log.
- The audit log records that a build ran and the argument names, never the values.
- Names that would change how the CLI itself runs (`PATH`, `HOME`, `DOCKER_*`, `BUILDKIT_*`, `LD_*` and a few others) are refused.
- Build arguments are visible in the image history. Docker's own guidance is not to put real secrets in them; the docs say so.

**Roles.** Whoever may deploy may build. A member can therefore run commands on the server through a Dockerfile, which is already true of running a container of their choice. Teams that cannot accept that use the prebuilt-image path from CI and give members no deploy permission.

## Consequences
- ➕ A repo with a Dockerfile deploys with four lines and one command, with no registry, no CI and no extra account. A GitHub Action can build on the server by running `crabploy deploy`.
- ➕ Rollback to a recent version is instant and needs no rebuild.
- ➖ Builds use the server's CPU, memory and disk. With one build at a time and a timeout, a build cannot starve the apps by running many at once, but one build can still slow them. Layers and images take disk until cleaned up ([ADR 0047](0047-clean-up-old-images-and-build-cache.md)).
- ➖ The server needs the Docker CLI and the buildx plugin. The build runs through the daemon's Docker access, so it can do whatever the daemon can do with Docker.
- ➖ Large contexts are uploaded from the laptop each time; `.dockerignore` matters.
- ➖ A private base image needs a `docker login` done once for the daemon's Docker settings (`<data dir>/.docker`); Crabploy does not pass registry credentials to builds yet.

## Alternatives considered
- **Build on the laptop and send the image to the server.** Uses the laptop's CPU and is what Kamal does. It needs the image to travel (a registry, or `docker save` over the API), so it adds a second path and moves the cost to the user's machine and link. Not chosen; it can come later as an option if the server cost proves to be a problem. *(Update 2026-12-18: added as an option per deploy, `crabploy deploy --build local`, in [ADR 0031](0031-build-locally-and-upload-the-image.md).)*
- **The server clones the repository and builds.** Needs deploy keys, webhooks and a way to pick the commit. It is the natural way to build on every push, and can come later; the upload keeps one command and one mental model today and works for uncommitted changes and from CI.
- **Buildpacks (Nixpacks, Railpack, Cloud Native Buildpacks) for apps without a Dockerfile.** Useful, and a separate piece of work: another tool to ship and keep current. Not part of this decision.
- **The Docker Engine build API.** See above: it needs a BuildKit session or the deprecated builder.
- **Several builds in parallel.** Faster for a team, and the way to starve a small VPS. One at a time is the default, and a setting can raise it later if people ask.
