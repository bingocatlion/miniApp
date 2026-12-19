ARG RUST_VERSION=1.96.0
FROM rust:${RUST_VERSION}-bookworm AS build
ARG RUST_VERSION
RUN apt-get update \
    && apt-get install -y --no-install-recommends libpq-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /workspace
COPY . .
# Use the pinned image toolchain without installing the workspace's lint components.
RUN cargo "+${RUST_VERSION}" build --locked --release -p mp-im --features gateway-bin --bin mp-im-gateway

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libpq5 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /workspace/target/release/mp-im-gateway /usr/local/bin/mp-im-gateway
USER 10001:10001
ENV SERVER_HOST=0.0.0.0 SERVER_PORT=8081
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/mp-im-gateway"]
