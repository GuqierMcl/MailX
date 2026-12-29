# syntax=docker/dockerfile:1

FROM oven/bun:1.3.12-debian AS frontend-builder
WORKDIR /build
COPY package.json bun.lock ./
COPY frontend/package.json ./frontend/package.json
COPY website/package.json ./website/package.json
RUN bun install --frozen-lockfile --network-concurrency=6
COPY frontend ./frontend
COPY locales ./locales
COPY scripts ./scripts
RUN bun run frontend:build

FROM rust:1.94-bookworm AS rust-builder
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev ca-certificates && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY core/Cargo.toml ./core/Cargo.toml
COPY host-rpc/Cargo.toml ./host-rpc/Cargo.toml
COPY desktop/Cargo.toml ./desktop/Cargo.toml
COPY mcp-server/Cargo.toml ./mcp-server/Cargo.toml
COPY mcp-bridge/Cargo.toml ./mcp-bridge/Cargo.toml
COPY mobile-ffi/Cargo.toml ./mobile-ffi/Cargo.toml
COPY server/Cargo.toml ./server/Cargo.toml

# Pre-build third-party Cargo dependencies into their own Docker layer so
# source-only changes do not recompile the dependency graph. Remove all
# workspace stub artifacts and fingerprints before copying real sources.
RUN mkdir -p core/src core/benches host-rpc/src desktop/src mcp-server/src mcp-bridge/src mobile-ffi/src server/src \
    && touch core/src/lib.rs host-rpc/src/lib.rs mcp-server/src/lib.rs mobile-ffi/src/lib.rs server/src/lib.rs \
    && printf 'fn main() {}\n' > core/benches/body_fetch.rs \
    && printf 'fn main() {}\n' > core/benches/body_open.rs \
    && printf 'fn main() {}\n' > core/benches/storage_perf.rs \
    && printf 'fn main() {}\n' > desktop/src/main.rs \
    && printf 'fn main() {}\n' > desktop/build.rs \
    && printf 'fn main() {}\n' > mcp-bridge/src/main.rs \
    && printf 'fn main() {}\n' > mcp-bridge/build.rs \
    && printf 'fn main() {}\n' > server/src/main.rs \
    && cargo build --release -p mailx-server --locked \
    && rm -rf core host-rpc desktop mcp-server mcp-bridge mobile-ffi server \
       target/release/mailx-server \
       target/release/mailx-server.d \
       target/release/deps/mailx_* \
       target/release/deps/libmailx_* \
       target/release/build/mailx-* \
       target/release/.fingerprint/mailx-*

COPY core ./core
COPY host-rpc ./host-rpc
COPY desktop ./desktop
COPY mcp-server ./mcp-server
COPY mcp-bridge ./mcp-bridge
COPY mobile-ffi ./mobile-ffi
COPY server ./server
COPY locales ./locales
RUN cargo build --release -p mailx-server --locked
# Keep Cargo's release code generation intact. Only strip the executable shipped in the image.
RUN strip --strip-unneeded target/release/mailx-server

FROM debian:bookworm-slim AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates tzdata gosu \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 mailx \
    && useradd --uid 10001 --gid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin --no-create-home mailx \
    && mkdir -p /app/static /data \
    && chown -R 10001:10001 /app /data

WORKDIR /app
COPY --from=rust-builder --chown=10001:10001 /build/target/release/mailx-server ./mailx-server
COPY --from=frontend-builder --chown=10001:10001 /build/frontend/dist ./static
COPY --chmod=0755 docker/entrypoint.sh ./entrypoint.sh

ENV MAILX_EXPORT_DIR=/exports \
    MAILX_DATA_DIR=/data \
    MAILX_STATIC_DIR=/app/static

VOLUME ["/data"]
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/mailx-server", "healthcheck"]

ENTRYPOINT ["/app/entrypoint.sh"]
CMD ["serve"]
