# connect-server for cloud mixer nodes. Build from the repository root:
#
#   docker build -f infra/node/Dockerfile -t corevideo-connect/server:<git sha> .
#
# Stage 1 builds the release binary (libopus from source needs CMake and a C compiler; aws-lc-rs,
# str0m's crypto, builds with the same C toolchain plus CMake, no NASM on x86_64 Linux). Stage 2 is
# distroless (glibc, libgcc, CA certificates; no shell), running as the image's `nonroot` user.
# Base images are pinned by digest; bump them deliberately, with the Rust pin in rust-toolchain.toml.

FROM rust:1.100.1-slim-trixie@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS build
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake g++ make pkg-config perl \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# Only what the workspace build reads (see Dockerfile.dockerignore).
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
COPY tests/fixtures ./tests/fixtures
# rust-toolchain.toml names clippy and rustfmt; the build needs neither, so do not fetch them.
ENV RUSTUP_TOOLCHAIN=1.100.1
# No BuildKit-only syntax (cache mounts): the AMI builder runs the stock Amazon Linux docker
# package, whose classic builder must build this too.
RUN cargo build --release --locked -p connect-server \
 && cp target/release/connect-server /connect-server

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
ARG GIT_SHA=unknown
LABEL org.opencontainers.image.source="https://github.com/iamfatness/CoreVideo-Connect" \
      org.opencontainers.image.revision="${GIT_SHA}" \
      org.opencontainers.image.title="connect-server"
COPY --from=build /connect-server /usr/local/bin/connect-server
USER nonroot
# Configuration is CONNECT_* environment only (crates/connect-server/src/config.rs); on a node the
# systemd unit passes /run/corevideo-connect/server.env, written by boot.sh.
ENTRYPOINT ["/usr/local/bin/connect-server"]
