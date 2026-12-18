#!/usr/bin/env bash
# Verify the package architecture, dependency metadata, GLIBC_2.35 ceiling and
# executables in each Linux installer (.deb, .rpm, .AppImage).
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)

fail() {
  if [[ -n ${GITHUB_ACTIONS:-} ]]; then
    echo "::error::$*"
  fi
  echo "$*" >&2
  exit 1
}

[[ $# -eq 4 ]] || fail "Usage: bash scripts/check-linux-installers.sh PLATFORM DEB RPM APPIMAGE"
case $1 in
  linux-x64)
    deb_arch=amd64
    rpm_arch=x86_64
    elf_machine='Advanced Micro Devices X86-64'
    ;;
  linux-arm64)
    deb_arch=arm64
    rpm_arch=aarch64
    elf_machine=AArch64
    ;;
  *) fail "Unknown Linux platform: $1" ;;
esac

deb=$(realpath "$2")
rpm=$(realpath "$3")
appimage=$(realpath "$4")
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

require_arch() {
  local path=$1 expected=$2 actual=$3
  [[ $actual == "$expected" ]] || fail "$path has architecture '$actual', expected '$expected'."
}

check_elf() {
  local binary=$1
  [[ -x $binary ]] || fail "Missing or non-executable binary: $binary"
  local header
  header=$(LC_ALL=C readelf --file-header --wide "$binary")
  require_arch "$binary" "$elf_machine" "$(awk -F ': *' '/Machine:/ { print $2 }' <<< "$header")"
}

require_arch "$deb" "$deb_arch" "$(dpkg-deb -f "$deb" Architecture)"
require_arch "$rpm" "$rpm_arch" "$(rpm -qp --qf '%{ARCH}' "$rpm")"

# Verify DEB runtime dependencies and tray recommendation are explicitly declared.
deb_depends=$(dpkg-deb -f "$deb" Depends)
for expected_dep in \
  'libc6 (>= 2.35)' \
  'libwebkit2gtk-4.1-0' \
  'libgtk-3-0' \
  'libasound2t64 | libasound2' \
  'libdbus-1-3' \
  'libssl3t64 | libssl3'
do
  grep -Fq "$expected_dep" <<< "$deb_depends" \
    || fail "$deb Depends is missing '$expected_dep' (got: $deb_depends)."
done

deb_recommends=$(dpkg-deb -f "$deb" Recommends)
grep -Fq 'libayatana-appindicator3-1 | libappindicator3-1' <<< "$deb_recommends" \
  || fail "$deb Recommends is missing 'libayatana-appindicator3-1 | libappindicator3-1' (got: $deb_recommends)."

# Inspect structured RPM Requires and Recommends headers so a literal mangled
# requirement such as "glibc >= 2.35" inside REQUIRENAME cannot slip past rpm -qpR.
rpm_req_names=$(rpm -qp --qf '[%{REQUIRENAME}\n]' "$rpm")
while IFS= read -r req_name; do
  [[ -n $req_name ]] || continue
  if [[ $req_name == *[[:space:]]* ]]; then
    fail "$rpm contains whitespace inside REQUIRENAME '$req_name'; Tauri's RPM writer expects bare capability names."
  fi
done <<< "$rpm_req_names"

for expected_req in \
  'libc.so.6(GLIBC_2.35)(64bit)' \
  'libwebkit2gtk-4.1.so.0()(64bit)' \
  'libgtk-3.so.0()(64bit)' \
  'libasound.so.2()(64bit)' \
  'libdbus-1.so.3()(64bit)' \
  'libssl.so.3()(64bit)'
do
  grep -Fxq "$expected_req" <<< "$rpm_req_names" \
    || fail "$rpm REQUIRENAME is missing '$expected_req'."
done

rpm_rec_names=$(rpm -qp --qf '[%{RECOMMENDNAME}\n]' "$rpm")
while IFS= read -r rec_name; do
  [[ -n $rec_name ]] || continue
  if [[ $rec_name == *[[:space:]]* ]]; then
    fail "$rpm contains whitespace inside RECOMMENDNAME '$rec_name'; Tauri's RPM writer expects bare capability names."
  fi
done <<< "$rpm_rec_names"

grep -Fxq 'libayatana-appindicator3.so.1()(64bit)' <<< "$rpm_rec_names" \
  || fail "$rpm RECOMMENDNAME is missing 'libayatana-appindicator3.so.1()(64bit)'."

dpkg-deb -x "$deb" "$scratch/deb"
mkdir "$scratch/rpm"
# Tauri's RPM writer does not emit the archive-size tag rpm2cpio expects.
bsdtar -xf "$rpm" -C "$scratch/rpm"

check_elf "$appimage"
if ! (cd "$scratch" && APPIMAGE_EXTRACT_AND_RUN=1 "$appimage" --appimage-extract > extract.log 2>&1); then
  tail -n 20 "$scratch/extract.log" >&2
  fail "Could not extract $appimage."
fi
for root in "$scratch/deb" "$scratch/rpm" "$scratch/squashfs-root"; do
  check_elf "$root/usr/bin/mailx-desktop"
  check_elf "$root/usr/bin/mailx-mcp"
done

python3 "$script_dir/lib/check-linux-elf.py" "$scratch/deb" "$elf_machine" > "$scratch/deb-elf.json"
python3 "$script_dir/lib/check-linux-elf.py" "$scratch/rpm" "$elf_machine" > "$scratch/rpm-elf.json"
python3 "$script_dir/lib/check-linux-elf.py" "$scratch/squashfs-root" "$elf_machine" "$appimage" > "$scratch/appimage-elf.json"

# The AppImage carries the same desktop entry (generated from the deb template)
# under usr/share/applications, so it gets the same MimeType / StartupWMClass checks.
for root in "$scratch/deb" "$scratch/rpm" "$scratch/squashfs-root"; do
  grep -Eq '^MimeType=.*x-scheme-handler/mailto;' "$root"/usr/share/applications/*.desktop \
    || fail "Missing x-scheme-handler/mailto MimeType in desktop entry under $root"
  grep -Eq '^StartupWMClass=mailx-desktop$' "$root"/usr/share/applications/*.desktop \
    || fail "Missing StartupWMClass=mailx-desktop in desktop entry under $root; docks cannot match the running window to its icon."
done

echo "Verified DEB, RPM and AppImage metadata, architectures and GLIBC_2.35 baseline for $1."
