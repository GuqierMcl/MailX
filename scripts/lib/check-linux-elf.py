#!/usr/bin/env python3
"""Verify ELF machine architecture and GLIBC version-needs ceiling.

Inspects GNU version requirements (Version needs section / VERNEED), not strings
or version definitions (which advertise what a library provides rather than what
it needs from glibc). Static ELF files without VERNEED (such as the outer
AppImage runtime) are accepted cleanly.
"""

import json
import os
import pathlib
import re
import subprocess
import sys

MAX_GLIBC = (2, 35)
MAX_GLIBC_LABEL = "GLIBC_2.35"


def parse_version_info(stdout: str) -> tuple[str | None, bool, set[str]]:
    in_needs = False
    has_needs = False
    machine = None
    versions: set[str] = set()
    for line in stdout.splitlines():
        if line.lstrip().startswith("Machine:"):
            machine = line.split(":", 1)[1].strip()
        if line.startswith("Version "):
            in_needs = line.startswith("Version needs section")
            has_needs |= in_needs
        if in_needs:
            versions.update(re.findall(r"\bName: (GLIBC_[A-Za-z0-9_.]+)", line))
    return machine, has_needs, versions


def check_glibc_versions(
    name: str,
    versions: set[str],
    limit: tuple[int, ...] = MAX_GLIBC,
) -> tuple[tuple[int, ...] | None, list[dict[str, str]]]:
    highest: tuple[int, ...] | None = None
    errors: list[dict[str, str]] = []
    for version in sorted(versions):
        suffix = version.removeprefix("GLIBC_")
        if not re.fullmatch(r"[0-9]+(?:\.[0-9]+)+", suffix):
            errors.append({"file": name, "error": "Unknown glibc requirement: " + version})
            continue
        numeric = tuple(map(int, suffix.split(".")))
        if highest is None or numeric > highest:
            highest = numeric
        if numeric > limit:
            errors.append({"file": name, "error": "Above Ubuntu 22.04 baseline: " + version})
    return highest, errors


def inspect_tree(
    root: pathlib.Path,
    expected_machine: str,
    extra_elf: pathlib.Path | None = None,
) -> dict:
    files = [
        (path, str(path.relative_to(root)))
        for path in root.rglob("*")
        if path.is_file() and not path.is_symlink()
    ]
    if extra_elf is not None:
        files.append((extra_elf, "@AppImage-runtime"))

    records = []
    errors = []
    highest: tuple[int, ...] | None = None

    for path, name in sorted(files, key=lambda item: item[1]):
        with path.open("rb") as stream:
            if stream.read(4) != b"\x7fELF":
                continue
        readelf_env = {**os.environ, "LC_ALL": "C"}
        result = subprocess.run(
            ["readelf", "--file-header", "--version-info", "--wide", str(path)],
            capture_output=True,
            text=True,
            env=readelf_env,
        )
        if result.returncode:
            errors.append({"file": name, "error": result.stderr.strip()})
            continue
        machine, has_needs, versions = parse_version_info(result.stdout)
        if machine != expected_machine:
            errors.append({"file": name, "error": f"Expected {expected_machine} ELF, got {machine}"})
        dynamic = subprocess.run(
            ["readelf", "--dynamic", "--wide", str(path)],
            capture_output=True,
            text=True,
            env=readelf_env,
        )
        if dynamic.returncode or ("(VERNEED)" in dynamic.stdout and not has_needs):
            errors.append({"file": name, "error": "Cannot inspect ELF version-needs table"})
        file_highest, version_errors = check_glibc_versions(name, versions)
        if file_highest is not None and (highest is None or file_highest > highest):
            highest = file_highest
        errors.extend(version_errors)
        records.append({"file": name, "machine": machine, "required_versions": sorted(versions)})

    if not records:
        errors.append({"error": "No ELF files were checked"})

    return {
        "ok": not errors,
        "maximum_allowed": MAX_GLIBC_LABEL,
        "highest_required": "GLIBC_" + ".".join(map(str, highest)) if highest else None,
        "elf_files_checked": len(records),
        "errors": errors,
        "files": records,
    }


def main(argv: list[str]) -> int:
    if len(argv) < 3 or len(argv) > 4:
        print(
            "Usage: python3 scripts/lib/check-linux-elf.py ROOT_DIR EXPECTED_MACHINE [EXTRA_ELF]",
            file=sys.stderr,
        )
        return 2
    root = pathlib.Path(argv[1])
    expected_machine = argv[2]
    extra_elf = pathlib.Path(argv[3]) if len(argv) == 4 and argv[3] else None
    report = inspect_tree(root, expected_machine, extra_elf)
    print(json.dumps(report, indent=2))
    if report["errors"]:
        if os.environ.get("GITHUB_ACTIONS"):
            print("::error::" + json.dumps(report["errors"]), file=sys.stderr)
        print(json.dumps(report["errors"], indent=2), file=sys.stderr)
        print("ELF architecture or glibc verification failed.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
