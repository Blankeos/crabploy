# 0031. Build on the deployer's machine or in CI and upload the image (no registry)

- Status: ✅ Accepted
- Date: 2026-12-18
- Recommended approach (2026-12-18): build in CI or on a laptop and push to a registry that the server pulls (`image = "..."`), the same flow Kamal uses. The three ways are numbered 1 registry (recommended), 2 build locally and upload (this ADR), 3 build on the server (ADR 0028); see the docs page "Where builds happen".
- Extends [ADR 0028](0028-build-on-the-server.md)

## Context
After ADR 0028 there were two ways to get an image onto the server: build it on the server from the app's Dockerfile (`build = "."`), or push it to a registry and let the server pull it (`image = "..."`). Building on the server costs the server's CPU and memory while it runs; the registry way needs a registry account and credentials. A third way avoids both: build where the deploy runs (a laptop or a CI runner) and send the finished image straight to the server. ADR 0028 listed it as a possible later option.

The three ways, as the docs name them:
1. build on the server (ADR 0028)
2. build on the deployer's machine or in CI and upload the image (this ADR)
3. build anywhere, push to a registry, the server pulls

## Decision
**Where a service with `build` is built is chosen per deploy**, not per app: `crabploy deploy --build local` (or `--local-build`, or `CRABPLOY_BUILD=local`). `build_where = "server" | "local"` next to `build` in `crabploy.toml` sets the default for teams that always want one; the flag or the environment wins over the file; without any of them the server builds. `image = "..."` stays the registry way and takes no flag.

**Client.**
1. Checks that `docker buildx` is available on this machine, with a plain error if not.
2. Asks the server which platform it runs (`GET /v1/build/platform`, the Docker host's `Os/Arch`, for example `linux/amd64`), so an Apple-silicon laptop builds an image an amd64 server can run.
3. Builds with `docker buildx build --platform <server platform> --load`, tagged `crabploy.local/<app>:<id>`. Build arguments are passed by name (`--build-arg NAME`) with the values in the environment of the `docker` process, so they are not in the process list; any value of three characters or more is replaced by `***` in the printed log. The build log streams to the terminal (or as `build` events with `--json`).
4. `docker save`s the image into a gzipped file in a private temporary folder, counting the uncompressed bytes and computing the SHA-256 of the compressed file, removes its local tag (the layers stay in Docker's build cache), and uploads the file in pieces through the same endpoint as a build context (`PUT /v1/apps/{app}/context/{id}?offset=N&kind=image`). The deploy request then carries `build.image = { tag, bytes, sha256 }`.

**Server.** In place of the build, the engine:
1. checks the upload's SHA-256 against the request (a mismatch is refused as damaged);
2. refuses when Docker's folder has less than twice the uncompressed image size free (`df` on Docker's root directory; when that cannot be told, Docker itself reports a full disk);
3. runs `docker load`, checks the archive held exactly the announced tag, and refuses an image built for another platform than the server;
4. tags it `crabploy-build/<app>:<deploy id>` like a build made here and removes the upload's own tag.

From there it is the normal deploy: health check, swap, drain. Because the image has the same name as a server build, rollback without rebuilding, keeping the newest `build_keep_images`, preview cleanup and `destroy` work unchanged. A failed build (on the client) sends nothing; a failed load changes nothing; the running version keeps serving either way.

**Limits.** An uploaded image may weigh at most `build_max_image_mb` compressed (default 2048, in `server.toml`), separate from `build_max_context_mb` for build contexts. An upload that no deploy uses is removed after an hour, as for contexts. Whoever may deploy may upload an image (the roles table, ADR 0030). The audit log records that an image built elsewhere was uploaded, its size and the deploy id; there are no build arguments on the server side.

**Layer reuse is not done yet.** The whole image is uploaded on every deploy. Sending only the layers the server does not have needs a custom archive and a server that answers which layers it holds; it is a follow-up, not part of this decision.

## Consequences
- ➕ Builds can run off the server, on a laptop or a CI runner, with no registry account.
- ➕ One upload path and one image naming scheme for both build locations: rollback, pruning and previews needed no change.
- ➕ An image for the wrong CPU is refused before it can fail a health check.
- ➖ The whole image travels on every deploy. A large image on a slow upload link is slow; a registry (way 3) is better there.
- ➖ The deployer needs Docker with buildx. An arm64 server built from an amd64 runner (or the reverse) uses emulation and is slower.
- ➖ Build arguments are in the image history, as with any Docker build.

## Alternatives considered
- **A registry run by Crabploy.** Gives layer reuse for free, but it is another service to run, secure and back up (ADR 0013 dropped it).
- **`docker save | ssh server docker load`.** Needs SSH access to the server, which Crabploy's model avoids: everything goes through the authenticated API.
- **Pick the location per app only (`build_where`).** CI and laptops often want different places for the same app; the per-deploy flag covers both, with the file as a default.
