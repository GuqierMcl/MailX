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

# Only prepare an empty volume for the service or one-time empty-volume provisioning.
# Existing instances and recovery commands are opened by the target user with their original ownership.
if [ "$#" -eq 0 ] || [ "$1" = serve ] || [ "$1" = init-owner ]; then
  prepare_volume=1
  has_cli_data_dir=0
  DATA_DIR="${MAILX_DATA_DIR-/data}"

  if [ "${1-}" = init-owner ]; then
    seen_email=0
    seen_display_name=0
    seen_password_file=0
    seen_public_origin=0
    set -- "$@"
    shift_check=1
    for arg in "$@"; do
      if [ "$shift_check" = 1 ]; then
        shift_check=0
        expect_val=""
        continue
      fi
      if [ -z "$expect_val" ]; then
        case "$arg" in
          --data-dir)
            if [ "$has_cli_data_dir" = 1 ]; then prepare_volume=0; break; fi
            expect_val="--data-dir"
            ;;
          --email)
            if [ "$seen_email" = 1 ]; then prepare_volume=0; break; fi
            seen_email=1
            expect_val="--email"
            ;;
          --display-name)
            if [ "$seen_display_name" = 1 ]; then prepare_volume=0; break; fi
            seen_display_name=1
            expect_val="--display-name"
            ;;
          --password-file)
            if [ "$seen_password_file" = 1 ]; then prepare_volume=0; break; fi
            seen_password_file=1
            expect_val="--password-file"
            ;;
          --public-origin)
            if [ "$seen_public_origin" = 1 ]; then prepare_volume=0; break; fi
            seen_public_origin=1
            expect_val="--public-origin"
            ;;
          --trusted-proxy)
            expect_val="--trusted-proxy"
            ;;
          *)
            prepare_volume=0
            break
            ;;
        esac
      else
        case "$arg" in
          --*|'')
            prepare_volume=0
            break
            ;;
          *[![:space:]]*)
            if [ "$expect_val" = "--data-dir" ]; then
              DATA_DIR="$arg"
              has_cli_data_dir=1
            fi
            expect_val=""
            ;;
          *)
            prepare_volume=0
            break
            ;;
        esac
      fi
    done
    if [ -n "${expect_val-}" ] || [ "$seen_email" = 0 ]; then
      prepare_volume=0
    fi
  fi

  if [ "$prepare_volume" = 1 ]; then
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
    inspect_data_dir_path "$DATA_DIR"
    normalized="$(realpath -ms -- "$DATA_DIR")"
    if [ "$(realpath -m -- "$DATA_DIR")" != "$normalized" ]; then
      echo "[mailx-server] Set MAILX_DATA_DIR to a directory without symlinks." >&2
      exit 1
    fi
    # Give the server the exact path inspected here, whether from CLI, env, or file source.
    DATA_DIR="$normalized"
    if [ "$has_cli_data_dir" = 1 ]; then
      subcmd="$1"
      shift
      pair_count="$#"
      idx=0
      while [ "$idx" -lt "$pair_count" ]; do
        flag="$1"
        val="$2"
        shift 2
        if [ "$flag" = "--data-dir" ]; then
          set -- "$@" "$flag" "$DATA_DIR"
        else
          set -- "$@" "$flag" "$val"
        fi
        idx=$((idx + 2))
      done
      set -- "$subcmd" "$@"
    else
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
fi

exec gosu "${TARGET_UID}:${TARGET_GID}" /app/mailx-server "$@"
