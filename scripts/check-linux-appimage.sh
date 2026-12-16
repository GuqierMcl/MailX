#!/usr/bin/env bash
# Check the dlopen-only tray dependency chain inside an extracted AppImage.
# Run this in the same clean Linux runtime used by smoke-linux-appimage.sh.
set -euo pipefail

if [[ ${1:-} == --help ]]; then
  echo "Usage: bash scripts/check-linux-appimage.sh APPDIR EVIDENCE_DIR [APPIMAGE]"
  exit 0
fi
if [[ $# -lt 2 || $# -gt 3 || $(uname -s) != Linux ]]; then
  echo "Expected an extracted AppDir and evidence directory on Linux." >&2
  exit 2
fi

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
appdir=$(realpath "$1")
mkdir -p "$2"
evidence=$(realpath "$2")
libraries=(
  libayatana-appindicator3.so.1
  libayatana-indicator3.so.7
  libayatana-ido3-0.4.so.0
  libdbusmenu-glib.so.4
  libdbusmenu-gtk3.so.4
)
case $(uname -m) in
  x86_64) elf_machine='Advanced Micro Devices X86-64'; multiarch=x86_64-linux-gnu ;;
  aarch64) elf_machine=AArch64; multiarch=aarch64-linux-gnu ;;
  *) echo "Unsupported AppImage smoke host architecture: $(uname -m)" >&2; exit 2 ;;
esac
library_path="$appdir/usr/lib:$appdir/usr/lib/$multiarch:$appdir/lib:$appdir/lib/$multiarch"

# Inspect GNU version requirements, not strings or version definitions (which
# advertise what a library provides rather than what it needs from glibc).
python3 "$script_dir/lib/check-linux-elf.py" "$appdir" "$elf_machine" "${3:-}" > "$evidence/glibc.json"

for name in "${libraries[@]}"; do
  library="$appdir/usr/lib/$name"
  if [[ ! -f $library ]]; then
    echo "AppImage is missing its bundled tray dependency: $name" >&2
    exit 1
  fi
  readelf --file-header "$library" > "$evidence/$name.elf.txt"
  readelf --dynamic "$library" > "$evidence/$name.dynamic.txt"
  soname=$(awk -F '[][]' '/\(SONAME\)/ { print $2 }' "$evidence/$name.dynamic.txt")
  if [[ $soname != "$name" ]]; then
    echo "Unexpected SONAME for $library: $soname" >&2
    exit 1
  fi
  if ! LD_LIBRARY_PATH="$library_path" ldd "$library" > "$evidence/$name.ldd.txt" 2>&1; then
    cat "$evidence/$name.ldd.txt" >&2
    exit 1
  fi
  if grep -q 'not found' "$evidence/$name.ldd.txt"; then
    cat "$evidence/$name.ldd.txt" >&2
    exit 1
  fi
done

# The dependency is loaded dynamically by libappindicator-sys, so inspecting
# only the application's DT_NEEDED entries cannot detect this regression.
LD_LIBRARY_PATH="$library_path" python3 - "$appdir" > "$evidence/tray-load.json" <<'PY'
import ctypes
import json
import pathlib
import sys

library = pathlib.Path(sys.argv[1]) / "usr/lib/libayatana-appindicator3.so.1"
loaded = ctypes.CDLL(str(library))
print(json.dumps({"library": loaded._name, "loaded": True}, indent=2))
PY
echo "Bundled AppIndicator and its dependency chain loaded successfully."
