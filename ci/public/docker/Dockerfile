# syntax=docker/dockerfile:1
# The gatehouse image from source with upstream Rust: docker build -f ci/public/docker/Dockerfile .
# --target toolchain stops at the build tools.
ARG BUILD_IMAGE=docker.io/library/rust:1.99.1-bookworm
ARG RUNTIME_IMAGE=docker.io/library/debian:bookworm-slim

FROM ${BUILD_IMAGE} AS toolchain
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl pkg-config \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /source
COPY Cargo.lock rust-toolchain.toml ./
COPY ci/public/tools.sh ./ci/public/tools.sh
RUN PUBLIC_TOOLS=/usr/local sh ci/public/tools.sh

FROM toolchain AS builder
COPY Cargo.toml ./
COPY crates ./crates
COPY webui ./webui
COPY ci/public ./ci/public
RUN sh ci/public/build.sh && sh ci/public/ui-build.sh

FROM ${RUNTIME_IMAGE} AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates docker.io \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 gatehouse \
    && useradd --uid 10001 --gid 10001 --create-home gatehouse \
    && mkdir -p /data /workspace && chown gatehouse:gatehouse /data /workspace
COPY --from=builder /source/target/release/gatehouse /usr/local/bin/gatehouse
COPY --from=builder /source/dist /opt/gatehouse/public
ENV GATEHOUSE_ORCH_DATA_DIR=/data GATEHOUSE_ORCH_SESSION_HOME_ROOT=/data/sessions
WORKDIR /workspace
USER 10001:10001
ENTRYPOINT ["gatehouse"]
CMD ["orchestrator", "config"]
