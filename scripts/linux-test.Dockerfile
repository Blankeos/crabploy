# Test runner for machines where host -> container networking is not like a real Linux server
# (Docker Desktop and OrbStack on macOS stall existing connections for ~5 s when other
# containers start or stop). Used by scripts/test-in-linux.sh.
# CI points the two base images at a mirror: Docker Hub rate-limits GitHub's runners.
ARG RUST_IMAGE=rust:1-bookworm
ARG DOCKER_CLI_IMAGE=docker:cli
FROM $DOCKER_CLI_IMAGE AS docker-cli
FROM $RUST_IMAGE
COPY --from=docker-cli /usr/local/bin/docker /usr/local/bin/docker
# `docker build` (BuildKit) is a plugin: the server builds images with it (ADR 0028)
COPY --from=docker-cli /usr/local/libexec/docker/cli-plugins/docker-buildx /usr/local/libexec/docker/cli-plugins/docker-buildx
RUN rustup component add clippy rustfmt
WORKDIR /work
