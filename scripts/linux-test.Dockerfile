# Test runner for machines where host -> container networking is not like a real Linux server
# (Docker Desktop and OrbStack on macOS stall existing connections for ~5 s when other
# containers start or stop). Used by scripts/test-in-linux.sh.
FROM rust:1-bookworm
COPY --from=docker:cli /usr/local/bin/docker /usr/local/bin/docker
RUN rustup component add clippy rustfmt
WORKDIR /work
