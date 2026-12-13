ARG IM_DOCKER_RUNTIME_BASE=node:22-bookworm-slim
FROM scratch AS im-cargo-registry

FROM rust:1.96.0-bookworm AS build
ARG TARGETARCH
RUN if ! dpkg -s libpq-dev pkg-config 2>/dev/null | grep -cx 'Status: install ok installed' | grep -qx 2; then \
        apt-get update \
        && apt-get install -y --no-install-recommends libpq-dev pkg-config \
        && rm -rf /var/lib/apt/lists/*; \
    fi
WORKDIR /workspace
COPY . .
ENV RUSTUP_TOOLCHAIN=$RUST_VERSION CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS=1
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/workspace/target,id=standalone-web-im-target-${TARGETARCH},sharing=locked \
    --mount=type=bind,from=im-cargo-registry,target=/registry-seed \
    if [ -d /registry-seed/index ]; then \
        cp -an /registry-seed/index /registry-seed/cache /usr/local/cargo/registry/ \
        && export CARGO_NET_OFFLINE=true || exit 1; \
    fi \
    && cargo build --locked --no-default-features -p mp-server \
        --features diesel-backend,im,redis-cache --bin mp-server \
    && target/debug/mp-server seed standalone-web-im --help >/dev/null \
    && cargo build --locked --no-default-features \
        -p mp-im -p mp-migrate --features mp-im/gateway-bin,mp-migrate/im \
        --bin mp-im-gateway --bin mp-migrate \
    && mkdir -p /artifacts \
    && cp target/debug/mp-server target/debug/mp-im-gateway target/debug/mp-migrate /artifacts/

FROM ${IM_DOCKER_RUNTIME_BASE}
RUN if ! dpkg -s ca-certificates curl libpq5 openssl postgresql-client redis-tools 2>/dev/null \
        | grep -cx 'Status: install ok installed' | grep -qx 6; then \
        apt-get update \
        && apt-get install -y --no-install-recommends ca-certificates curl libpq5 openssl postgresql-client redis-tools \
        && rm -rf /var/lib/apt/lists/*; \
    fi
COPY --from=build /artifacts/ /usr/local/bin/
COPY --from=build /workspace/crates/mp-server/casbin/model.conf /workspace/crates/mp-server/casbin/model.conf
COPY --from=build /workspace/crates/mp-server/config/default.toml /workspace/crates/mp-server/config/default.toml
COPY --from=build /workspace/crates/mp-server/config/development.toml /workspace/crates/mp-server/config/development.toml
COPY --from=build /workspace/crates/mp-server/locales /workspace/crates/mp-server/locales
WORKDIR /workspace/web/apps/im
ENTRYPOINT ["node", "scripts/docker-acceptance-runtime.mjs"]
