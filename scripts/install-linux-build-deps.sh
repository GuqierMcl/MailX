#!/usr/bin/env bash
set -euo pipefail

packages=(
  libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev
  librsvg2-dev libdbus-1-dev libasound2-dev pkg-config
)
case "${1:-}" in
  --packaging)
    packages+=(
      build-essential binutils ca-certificates curl wget file desktop-file-utils
      libglib2.0-bin libgdk-pixbuf2.0-bin librsvg2-common libatomic1
      squashfs-tools unzip xz-utils git python3
      patchelf xdg-utils rpm libarchive-tools
    )
    ;;
  '') ;;
  *) echo 'Usage: bash scripts/install-linux-build-deps.sh [--packaging]' >&2; exit 2 ;;
esac

as_root() {
  if [ "$(id -u)" -eq 0 ]; then
    "$@"
  else
    sudo "$@"
  fi
}

sources=(/etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources /etc/apt/apt-mirrors.txt)
for source in "${sources[@]}"; do
  if [ -f "$source" ]; then as_root cp -a "$source" "$source.runner"; fi
done

use_runner_mirrors() {
  for source in "${sources[@]}"; do
    if [ -f "$source.runner" ]; then as_root cp -a "$source.runner" "$source"; fi
  done
}

# Support both direct sources and GitHub's mirror+file layout. APT verifies the
# archive signatures regardless of which mirror served the files.
use_mirrors() {
  use_runner_mirrors
  for source in /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.sources; do
    if [ -f "$source" ]; then
      as_root sed -i -E 's#https?://('"$1"')[.]ubuntu[.]com/'"$2"'(/|[[:space:]]|$)#'"$3"'\2#g' "$source"
    fi
  done
  if [ -f /etc/apt/apt-mirrors.txt ]; then
    printf '%s/\tpriority:1\n' "$3" | as_root tee /etc/apt/apt-mirrors.txt > /dev/null
    if [ "$#" -eq 4 ]; then
      printf '%s/\tpriority:2\n' "$4" | as_root tee -a /etc/apt/apt-mirrors.txt > /dev/null
    fi
  fi
}

apt_options=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30)
install_dependencies() {
  as_root timeout 180 apt-get "${apt_options[@]}" update --error-on=any &&
    as_root timeout 300 apt-get "${apt_options[@]}" install -y --no-install-recommends "${packages[@]}"
}

scheme=https
if [ ! -f /etc/ssl/certs/ca-certificates.crt ]; then
  scheme=http
fi

case "$(dpkg --print-architecture)" in
  amd64)
    official=( 'azure[.]archive' ubuntu "${scheme}://archive.ubuntu.com/ubuntu" "${scheme}://security.ubuntu.com/ubuntu" )
    fallback=( 'azure[.]archive|archive|security' ubuntu "${scheme}://mirrors.edge.kernel.org/ubuntu" "${scheme}://mirrors.ocf.berkeley.edu/ubuntu" )
    ;;
  arm64)
    official=( '[[:alnum:].-]+' ubuntu-ports "${scheme}://ports.ubuntu.com/ubuntu-ports" )
    fallback=( '[[:alnum:].-]+' ubuntu-ports "${scheme}://mirrors.ocf.berkeley.edu/ubuntu-ports" )
    ;;
  *) echo 'Expected an Ubuntu amd64 or arm64 runner.' >&2; exit 2 ;;
esac

use_mirrors "${official[@]}"
if install_dependencies; then exit 0; fi
echo '::warning::Official Ubuntu mirrors failed; retrying with the runner mirror.'
use_runner_mirrors
if install_dependencies; then exit 0; fi
echo '::warning::The runner mirror failed; retrying with community mirrors.'
use_mirrors "${fallback[@]}"
install_dependencies
