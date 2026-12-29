#!/bin/sh
set -eu
unset _MAILX_VOLUME_HELPER_PID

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

inspect_data_dir_path() {
  case "$1" in
    /*) check_path="$1" ;;
    *) check_path="$PWD/$1" ;;
  esac
  prefix=""
  old_ifs="$IFS"
  IFS='/'
  set -f
  for part in $check_path; do
    if [ -z "$part" ] || [ "$part" = "." ]; then
      continue
    fi
    if [ "$part" = ".." ]; then
      target_dir="${prefix:-/}"
      if [ ! -d "$target_dir" ] || [ -L "$target_dir" ]; then
        set +f
        IFS="$old_ifs"
        echo "[mailx-server] Use a data directory without symlinks or unresolved parent components." >&2
        exit 1
      fi
      prefix="${prefix%/*}"
    else
      prefix="$prefix/$part"
      if [ -L "$prefix" ] || { [ -e "$prefix" ] && [ ! -d "$prefix" ]; }; then
        set +f
        IFS="$old_ifs"
        echo "[mailx-server] Set MAILX_DATA_DIR to a directory without symlinks." >&2
        exit 1
      fi
    fi
  done
  set +f
  IFS="$old_ifs"
}

# The unprivileged server parses the CLI and reads all input files once. Only
# after validation does it write an absolute, single-line path on fd 3. The
# helper must inspect it independently before using root privileges.
prepare_volume() {
  rm -- "$control_dir/request"
  rmdir -- "$control_dir"
  IFS= read -r data_dir || exit 1
  case "$data_dir" in
    /*) ;;
    *) exit 1 ;;
  esac
  inspect_data_dir_path "$data_dir"
  normalized="$(realpath -ms -- "$data_dir")"
  if [ "$(realpath -m -- "$data_dir")" != "$normalized" ]; then
    echo "[mailx-server] Set MAILX_DATA_DIR to a directory without symlinks." >&2
    exit 1
  fi
  if [ ! -d "$normalized" ]; then
    mkdir -p -- "$normalized"
  fi
  first_entry="$(find "$normalized" -mindepth 1 -maxdepth 1 -print -quit)"
  if [ -z "$first_entry" ]; then
    if [ "$(stat -c '%u:%g' -- "$normalized")" != "$TARGET_UID:$TARGET_GID" ]; then
      chown -h "$TARGET_UID:$TARGET_GID" -- "$normalized"
    fi
  elif ! gosu "$TARGET_UID:$TARGET_GID" test -w "$normalized"; then
    echo "[mailx-server] Check the mounted volume's ownership and PUID/PGID." >&2
    exit 1
  fi
}

if [ "$#" -eq 0 ] || [ "$1" = serve ] || [ "$1" = init-owner ]; then
  # Both ends open before exec. Invalid invocations close the writer without
  # sending a path. The FIFO is unlinked immediately and never carries secrets.
  control_dir="$(mktemp -d /dev/shm/mailx-volume.XXXXXXXX)"
  mkfifo -m 0600 "$control_dir/request"
  chown "$TARGET_UID:$TARGET_GID" -- "$control_dir/request"
  prepare_volume < "$control_dir/request" &
  export _MAILX_VOLUME_HELPER_PID=$!
  exec 3> "$control_dir/request"
fi

exec gosu "$TARGET_UID:$TARGET_GID" /app/mailx-server "$@"
