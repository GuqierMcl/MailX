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

# Only prepare an empty volume for the service or one-time empty-volume provisioning.
# Existing instances and recovery commands are opened by the target user with their original ownership.
if [ "$#" -eq 0 ] || [ "$1" = serve ] || [ "$1" = init-owner ]; then
  has_cli_data_dir=0
  DATA_DIR="${MAILX_DATA_DIR-/data}"
  if [ "${1-}" = init-owner ]; then
    prev_flag=""
    for arg in "$@"; do
      if [ "$prev_flag" = "--data-dir" ]; then
        DATA_DIR="$arg"
        has_cli_data_dir=1
        break
      fi
      prev_flag="$arg"
    done
  fi
  if [ "$has_cli_data_dir" = 0 ] && [ "${MAILX_DATA_DIR_FILE+x}" = x ]; then
    case "$MAILX_DATA_DIR_FILE" in
      *[![:space:]]*) ;;
      *) echo "[mailx-server] MAILX_DATA_DIR_FILE must name a readable file." >&2; exit 1 ;;
    esac
    DATA_DIR="$(gosu "${TARGET_UID}:${TARGET_GID}" head -n 1 -- "$MAILX_DATA_DIR_FILE")"
  fi
  DATA_DIR="$(printf '%s' "$DATA_DIR" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
  if [ -z "$DATA_DIR" ]; then
    echo "[mailx-server] MAILX_DATA_DIR must name a directory." >&2
    exit 1
  fi
  normalized="$(realpath -ms -- "$DATA_DIR")"
  if [ "$(realpath -m -- "$DATA_DIR")" != "$normalized" ]; then
    echo "[mailx-server] Set MAILX_DATA_DIR to a directory without symlinks." >&2
    exit 1
  fi
  # Give the server the exact path inspected here, including for a file source.
  DATA_DIR="$normalized"
  if [ "$has_cli_data_dir" = 0 ]; then
    export MAILX_DATA_DIR="$DATA_DIR"
    unset MAILX_DATA_DIR_FILE
  fi
  if [ ! -d "$DATA_DIR" ]; then
    mkdir -p -- "$DATA_DIR"
  fi
  first_entry="$(find "$DATA_DIR" -mindepth 1 -maxdepth 1 -print -quit)"
  if [ -z "$first_entry" ]; then
    if [ "$(stat -c '%u:%g' -- "$DATA_DIR")" != "${TARGET_UID}:${TARGET_GID}" ]; then
      chown -h "${TARGET_UID}:${TARGET_GID}" -- "$DATA_DIR"
    fi
  elif ! gosu "${TARGET_UID}:${TARGET_GID}" test -w "$DATA_DIR"; then
    echo "[mailx-server] Check the mounted volume's ownership and PUID/PGID." >&2
    exit 1
  fi
fi

exec gosu "${TARGET_UID}:${TARGET_GID}" /app/mailx-server "$@"
