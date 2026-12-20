#!/bin/sh
set -eu

# Run as-is when the container was already started with a non-root `--user`
# (e.g. Kubernetes securityContext.runAsUser or rootless Podman).
if [ "$(id -u)" != "0" ]; then
  exec /app/mailx-server "$@"
fi

TARGET_UID="${PUID:-10001}"
TARGET_GID="${PGID:-10001}"

case "$TARGET_UID" in
  ''|*[!0-9]*|0*)
    echo "[mailx-server] PUID must be a positive non-zero numeric UID without leading zeros (got '$TARGET_UID')." >&2
    exit 1
    ;;
esac

case "$TARGET_GID" in
  ''|*[!0-9]*|0*)
    echo "[mailx-server] PGID must be a positive non-zero numeric GID without leading zeros (got '$TARGET_GID')." >&2
    exit 1
    ;;
esac

DATA_DIR="${MAILX_DATA_DIR:-/data}"
mkdir -p "$DATA_DIR"

# Align host bind-mount ownership (common on fnOS, Synology, Unraid, and CasaOS)
# before dropping privileges so `mailx-server` always runs unprivileged.
if [ ! -L "$DATA_DIR" ] && [ "$(stat -c '%u:%g' "$DATA_DIR" 2>/dev/null || echo '')" != "${TARGET_UID}:${TARGET_GID}" ]; then
  chown -h "${TARGET_UID}:${TARGET_GID}" "$DATA_DIR"
fi
for sub in auth users; do
  if [ -d "$DATA_DIR/$sub" ] && [ ! -L "$DATA_DIR/$sub" ]; then
    if [ "$(stat -c '%u:%g' "$DATA_DIR/$sub" 2>/dev/null || echo '')" != "${TARGET_UID}:${TARGET_GID}" ]; then
      chown -RP "${TARGET_UID}:${TARGET_GID}" "$DATA_DIR/$sub"
    fi
  fi
done

exec gosu "${TARGET_UID}:${TARGET_GID}" /app/mailx-server "$@"
