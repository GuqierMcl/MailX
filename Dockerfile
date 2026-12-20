# syntax=docker/dockerfile:1

FROM oven/bun:1.3.12-debian AS frontend-builder
WORKDIR /build
COPY package.json bun.lock ./
COPY frontend/package.json ./frontend/package.json
COPY website/package.json ./website/package.json
RUN bun install --frozen-lockfile
COPY frontend ./frontend
COPY locales ./locales
COPY scripts ./scripts
RUN bun run frontend:build

FROM rust:1.94-bookworm AS rust-builder
WORKDIR /build
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev ca-certificates && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY core ./core
COPY host-rpc ./host-rpc
COPY desktop ./desktop
COPY mcp-server ./mcp-server
COPY mcp-bridge ./mcp-bridge
COPY mobile-ffi ./mobile-ffi
COPY server ./server
COPY locales ./locales
RUN cargo build --release -p mailx-server --locked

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

ENV MAILX_DATA_DIR=/data \
    MAILX_STATIC_DIR=/app/static

VOLUME ["/data"]
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["/app/mailx-server", "healthcheck"]

ENTRYPOINT ["/app/entrypoint.sh"]
CMD ["serve"]
