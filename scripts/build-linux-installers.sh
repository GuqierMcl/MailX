#!/usr/bin/env bash
# Build or verify Linux desktop installers (.deb, .rpm, .AppImage) inside an
# Ubuntu 22.04 (glibc 2.35) Docker container matching the host architecture.
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
repo_root=$(cd -- "$script_dir/.." && pwd -P)

fail() {
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then
    echo "::error::$*"
  fi
  echo "$*" >&2
  exit 1
}

usage() {
  cat >&2 <<'EOF'
Usage:
  bash scripts/build-linux-installers.sh --release
  bash scripts/build-linux-installers.sh --unsigned
  bash scripts/build-linux-installers.sh --check PLATFORM DEB RPM APPIMAGE
EOF
  exit 2
}

[[ $# -ge 1 ]] || usage
case $1 in
  --release | --unsigned)
    [[ $# -eq 1 ]] || usage
    mode=$1
    ;;
  --check)
    [[ $# -eq 5 ]] || usage
    mode=$1
    shift
    check_platform=$1
    check_deb=$(realpath "$2")
    check_rpm=$(realpath "$3")
    check_appimage=$(realpath "$4")
    ;;
  *) usage ;;
esac

[[ $(uname -s) == Linux ]] || fail "Linux installer builds require a Linux host."
command -v docker > /dev/null || fail "Docker is required to build Linux installers."

rust_channel=$(sed -nE 's/^channel *= *"([^"]+)".*/\1/p' "$repo_root/rust-toolchain.toml" | head -n 1)
bun_version=$(sed -nE 's/.*"packageManager" *: *"bun@([^"]+)".*/\1/p' "$repo_root/package.json" | head -n 1)
[[ -n $rust_channel ]] || fail "Could not parse Rust toolchain channel from rust-toolchain.toml."
[[ -n $bun_version ]] || fail "Could not parse Bun version from package.json."

dockerfile="$repo_root/scripts/lib/linux-builder.Dockerfile"
deps_script="$repo_root/scripts/install-linux-build-deps.sh"
image_hash=$(sha256sum "$dockerfile" "$deps_script" | sha256sum | cut -c1-12)
image_tag="mailx-linux-builder:ubuntu-22.04-${rust_channel}-${bun_version}-${image_hash}"

if ! docker image inspect "$image_tag" > /dev/null 2>&1; then
  docker build \
    --file "$dockerfile" \
    --build-arg "RUST_CHANNEL=$rust_channel" \
    --build-arg "BUN_VERSION=$bun_version" \
    --tag "$image_tag" \
    "$repo_root"
fi

if [[ $mode == --check ]]; then
  for artifact in "$check_deb" "$check_rpm" "$check_appimage"; do
    case "$artifact" in
      "$repo_root"/*) ;;
      *) fail "Artifact must reside inside the repository root for containerized verification: $artifact" ;;
    esac
  done
  docker run --rm \
    --user "$(id -u):$(id -g)" \
    --mount "type=bind,src=$repo_root,dst=$repo_root" \
    --workdir "$repo_root" \
    --env APPIMAGE_EXTRACT_AND_RUN=1 \
    --env "GITHUB_ACTIONS=${GITHUB_ACTIONS:-}" \
    "$image_tag" \
    bash scripts/check-linux-installers.sh "$check_platform" "$check_deb" "$check_rpm" "$check_appimage"
  exit 0
fi

if [[ $mode == --release ]]; then
  [[ -n ${TAURI_SIGNING_PRIVATE_KEY:-} ]] || fail "TAURI_SIGNING_PRIVATE_KEY must be set for --release builds."
fi

mkdir -p "$HOME/.cargo/registry" "$HOME/.cargo/git" "$HOME/.bun/install/cache"
builder_home=$(mktemp -d)
trap 'rm -rf -- "$builder_home"' EXIT
mkdir -p "$builder_home/cargo-home/registry" "$builder_home/cargo-home/git" "$builder_home/.bun/install/cache"

docker_args=(
  run --rm
  --user "$(id -u):$(id -g)"
  --mount "type=bind,src=$repo_root,dst=$repo_root"
  --workdir "$repo_root"
  --mount "type=bind,src=$builder_home,dst=/tmp/builder-home"
  --mount "type=bind,src=$HOME/.cargo/registry,dst=/tmp/builder-home/cargo-home/registry"
  --mount "type=bind,src=$HOME/.cargo/git,dst=/tmp/builder-home/cargo-home/git"
  --mount "type=bind,src=$HOME/.bun/install/cache,dst=/tmp/builder-home/.bun/install/cache"
  --env HOME=/tmp/builder-home
  --env CARGO_HOME=/tmp/builder-home/cargo-home
  --env RUSTUP_HOME=/opt/rust/rustup
  --env "RUSTUP_TOOLCHAIN=$rust_channel"
  --env PATH=/opt/rust/cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
  --env APPIMAGE_EXTRACT_AND_RUN=1
  --env CARGO_TERM_COLOR=always
)

# Reuse a prebuilt OpenSSL install prefix when one was restored into the
# workspace. The repo is bind-mounted at the same path inside the container, so
# OPENSSL_DIR (an absolute path under the workspace) stays valid there. Passing
# by name keeps openssl-sys from recompiling OpenSSL from C sources (minutes).
if [[ -n ${OPENSSL_DIR:-} && -d ${OPENSSL_DIR} ]] \
  && [[ ${OPENSSL_NO_VENDOR:-} == "1" ]]; then
  docker_args+=(
    --env OPENSSL_DIR
    --env OPENSSL_NO_VENDOR
    --env OPENSSL_STATIC
  )
  echo "Reusing prebuilt OpenSSL prefix in container: $OPENSSL_DIR"
fi

if [[ $mode == --release ]]; then
  # Pass signing variables by name only so secret values never appear in argv.
  docker_args+=(--env TAURI_SIGNING_PRIVATE_KEY)
  if [[ -n ${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-} ]]; then
    docker_args+=(--env TAURI_SIGNING_PRIVATE_KEY_PASSWORD)
  fi
fi

if [[ $mode == --release ]]; then
  build_cmd='
    set -euo pipefail
    bun install --frozen-lockfile
    bun scripts/prepare-linux-appimage.mjs --out /tmp/tauri-linux-appimage.json
    bun run tauri build --config /tmp/tauri-linux-appimage.json
  '
else
  build_cmd='
    set -euo pipefail
    bun install --frozen-lockfile
    bun scripts/prepare-linux-appimage.mjs --out /tmp/tauri-linux-appimage.json
    bun run tauri build \
      --bundles deb,rpm,appimage \
      --config '\''{"bundle":{"createUpdaterArtifacts":false}}'\'' \
      --config /tmp/tauri-linux-appimage.json
  '
fi

docker "${docker_args[@]}" "$image_tag" bash -ec "$build_cmd"
