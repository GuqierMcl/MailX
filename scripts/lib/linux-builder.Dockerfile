# Ubuntu 22.04 (glibc 2.35) builder image for Linux desktop installers.
# Built natively on ubuntu-24.04 (amd64) and ubuntu-24.04-arm (arm64) runners so
# compiled binaries and bundled AppImage libraries stay within GLIBC_2.35 while
# natively linking against WebKit2GTK 4.1 and OpenSSL 3.
FROM ubuntu:22.04

ARG RUST_CHANNEL
ARG BUN_VERSION

ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/opt/rust/rustup \
    CARGO_HOME=/opt/rust/cargo \
    PATH=/opt/rust/cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

COPY scripts/install-linux-build-deps.sh /tmp/install-linux-build-deps.sh

RUN test -n "$RUST_CHANNEL" && test -n "$BUN_VERSION" && \
    bash /tmp/install-linux-build-deps.sh --packaging && \
    rm -rf /var/lib/apt/lists/* /tmp/install-linux-build-deps.sh && \
    curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | \
      sh -s -- -y --no-modify-path --default-toolchain "$RUST_CHANNEL" --profile minimal -c clippy,rustfmt && \
    /opt/rust/cargo/bin/rustc --version && \
    chmod -R a+rX /opt/rust && \
    case "$(dpkg --print-architecture)" in \
      amd64) bun_pkg=bun-linux-x64 ;; \
      arm64) bun_pkg=bun-linux-aarch64 ;; \
      *) echo "Unsupported builder architecture: $(dpkg --print-architecture)" >&2; exit 2 ;; \
    esac && \
    curl --proto '=https' --tlsv1.2 -fsSL \
      "https://github.com/oven-sh/bun/releases/download/bun-v${BUN_VERSION}/${bun_pkg}.zip" \
      -o /tmp/bun.zip && \
    unzip -q /tmp/bun.zip -d /tmp/bun-unpack && \
    install -m 0755 "/tmp/bun-unpack/${bun_pkg}/bun" /usr/local/bin/bun && \
    rm -rf /tmp/bun.zip /tmp/bun-unpack && \
    test "$(/usr/local/bin/bun --version)" = "$BUN_VERSION"
