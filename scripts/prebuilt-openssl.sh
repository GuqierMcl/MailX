#!/usr/bin/env bash
# Prebuild the vendored OpenSSL install prefix once and reuse it across CI runs.
#
# Why: `openssl = { features = ["vendored"] }` makes openssl-sys compile OpenSSL
# from C sources on every cold build (8-30 minutes per platform). That prefix is
# deterministic for a given openssl-src version and target, so it can be built
# once, cached, and handed back to openssl-sys through `OPENSSL_DIR`. With
# `OPENSSL_NO_VENDOR=1`, openssl-sys then skips the C build entirely (seconds).
#
# Usage:
#   bash scripts/prebuilt-openssl.sh key [PLATFORM]
#   bash scripts/prebuilt-openssl.sh detect-platform
#   bash scripts/prebuilt-openssl.sh cache-dir [PLATFORM]
#   bash scripts/prebuilt-openssl.sh capture PLATFORM TARGET_DIR DEST_DIR
#   bash scripts/prebuilt-openssl.sh verify DIR
#   bash scripts/prebuilt-openssl.sh export DIR
#   bash scripts/prebuilt-openssl.sh export-shell DIR
#
# `export` prints GITHUB_ENV assignments (KEY=VALUE, no `export` prefix) for a
# verified prefix; `export-shell` prints `export KEY=VALUE` lines for `eval` in a
# local shell. Nothing is written to disk by either.
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
repo_root=$(cd -- "$script_dir/.." && pwd -P)

# Relative to GITHUB_WORKSPACE so `actions/cache` and the Linux builder
# container (which mounts the repo at the same path) see the same directory.
CACHE_DIRNAME='.mailx-openssl'

fail() {
  echo "prebuilt-openssl: $*" >&2
  exit 1
}

usage() {
  sed -n '2,20p' "${BASH_SOURCE[0]}" >&2
  exit 2
}

# The openssl-src crate version, e.g. 300.6.1+3.6.3, pinned in Cargo.lock.
src_version() {
  awk '
    /^name = "openssl-src"$/ { in_pkg = 1; next }
    in_pkg && /^version = "/ {
      sub(/^version = "/, ""); sub(/"$/, ""); print; exit
    }
    in_pkg && /^\[\[package\]\]/ { in_pkg = 0 }
  ' "$repo_root/Cargo.lock"
}

# The user-facing OpenSSL version, e.g. 3.6.3 (the part after '+').
openssl_version() {
  local v
  v=$(src_version)
  [ -n "$v" ] || fail "openssl-src version not found in Cargo.lock"
  printf '%s\n' "${v#*+}"
}

# Cache keys must avoid '+' (it is awkward in cache keys and URLs).
cache_key() {
  local platform=$1 v
  v=$(src_version)
  [ -n "$v" ] || fail "openssl-src version not found in Cargo.lock"
  printf 'mailx-openssl-v1-%s-%s\n' "$platform" "${v//+/-}"
}

detect_platform() {
  local os=${RUNNER_OS:-$(uname -s)} arch=${RUNNER_ARCH:-$(uname -m)}
  case "$os" in
    Linux)
      case "$arch" in
        X64|x86_64) echo linux-x64-gnu ;;
        ARM64|aarch64) echo linux-arm64-gnu ;;
        *) fail "unsupported Linux architecture: $arch" ;;
      esac
      ;;
    macOS|Darwin)
      case "$arch" in
        X64|x86_64) echo macos-x64 ;;
        ARM64|arm64|aarch64) echo macos-arm64 ;;
        *) fail "unsupported macOS architecture: $arch" ;;
      esac
      ;;
    Windows|Windows_NT|MINGW*|MSYS*)
      case "$arch" in
        X64|x86_64|AMD64) echo windows-x64-msvc ;;
        ARM64|aarch64) echo windows-arm64-msvc ;;
        *) fail "unsupported Windows architecture: $arch" ;;
      esac
      ;;
    *) fail "unsupported runner OS: $os" ;;
  esac
}

cache_dir() {
  local platform=${1:-}
  if [ -n "$platform" ]; then
    printf '%s/%s\n' "$CACHE_DIRNAME" "$platform"
  else
    printf '%s\n' "$CACHE_DIRNAME"
  fi
}

# Validate that DIR is a complete install prefix matching Cargo.lock's version.
verify() {
  local dir=$1 expected libssl libcrypto
  expected=$(openssl_version)
  [ -d "$dir" ] || fail "prefix directory does not exist: $dir"
  [ -f "$dir/include/openssl/opensslv.h" ] || fail "missing include/openssl/opensslv.h in $dir"
  grep -q "OPENSSL_VERSION_TEXT \"OpenSSL ${expected}" "$dir/include/openssl/opensslv.h" \
    || fail "OpenSSL header version does not match Cargo.lock (expected ${expected}) in $dir"

  libssl=$(find "$dir/lib" -maxdepth 1 \( -name 'libssl.a' -o -name 'libssl.lib' \) -print -quit 2>/dev/null || true)
  libcrypto=$(find "$dir/lib" -maxdepth 1 \( -name 'libcrypto.a' -o -name 'libcrypto.lib' \) -print -quit 2>/dev/null || true)
  [ -n "$libssl" ] || fail "missing libssl.a/libssl.lib in $dir/lib"
  [ -n "$libcrypto" ] || fail "missing libcrypto.a/libcrypto.lib in $dir/lib"
  echo "verified OpenSSL ${expected} prefix at $dir"
}

# Copy the vendored build's install prefix (produced by a cargo build with the
# vendored feature) into DEST_DIR and verify it.
capture() {
  local platform=$1 target_dir=$2 dest=$3 install
  [ -d "$target_dir" ] || fail "target directory does not exist: $target_dir"
  install=$(find "$target_dir" -type d -path '*/openssl-sys-*/out/openssl-build/install' -print -quit 2>/dev/null || true)
  [ -n "$install" ] || fail "no openssl-sys install prefix found under $target_dir (was vendored OpenSSL built?)"
  mkdir -p "$dest"
  cp -R "$install/." "$dest/"
  verify "$dest"
  echo "captured platform '$platform' prefix from $install"
}

# Emit the three variables that make openssl-sys use the verified prefix.
# Uses target-agnostic variables; callers that also build cross targets (iOS)
# must override the per-target *_OPENSSL_NO_VENDOR variables to keep vendoring.
openssl_env() {
  local dir=$1 abs
  verify "$dir" >/dev/null
  abs=$(cd "$dir" && pwd -P)
  # Git Bash reports /d/a/... paths; MSVC's linker needs a Windows-style path.
  if command -v cygpath >/dev/null 2>&1 && [[ "$abs" == /* ]]; then
    abs=$(cygpath -m "$abs")
  fi
  printf 'OPENSSL_NO_VENDOR=1\n'
  printf 'OPENSSL_STATIC=1\n'
  printf 'OPENSSL_DIR=%s\n' "$abs"
}

[[ $# -ge 1 ]] || usage
cmd=$1
shift

case "$cmd" in
  key)
    platform=${1:-$(detect_platform)}
    cache_key "$platform"
    ;;
  detect-platform)
    detect_platform
    ;;
  cache-dir)
    cache_dir "${1:-}"
    ;;
  capture)
    [[ $# -eq 3 ]] || usage
    capture "$1" "$2" "$3"
    ;;
  verify)
    [[ $# -eq 1 ]] || usage
    verify "$1"
    ;;
  export)
    # GITHUB_ENV format: KEY=VALUE, one per line, no `export` prefix.
    [[ $# -eq 1 ]] || usage
    openssl_env "$1"
    ;;
  export-shell)
    # Local shell format: `export KEY=VALUE`, safe to pass through `eval`.
    [[ $# -eq 1 ]] || usage
    openssl_env "$1" | sed 's/^/export /'
    ;;
  *)
    usage
    ;;
esac
