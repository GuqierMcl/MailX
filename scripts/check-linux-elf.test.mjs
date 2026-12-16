import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { resolve } from "node:path";

const libDir = resolve(import.meta.dirname, "lib");

function findPython() {
  for (const candidate of ["python3", "python"]) {
    const probe = spawnSync(candidate, ["-c", "import sys; assert sys.version_info >= (3, 10)"], {
      encoding: "utf8",
    });
    if (probe.status === 0) return candidate;
  }
  return null;
}

const python = findPython();

function runPython(code) {
  const result = spawnSync(python, ["-B", "-c", code], {
    cwd: libDir,
    encoding: "utf8",
  });
  expect(result.status, result.stderr).toBe(0);
  return JSON.parse(result.stdout);
}

describe("check-linux-elf.py", () => {
  test.skipIf(!python)("parses VERNEED sections and ignores version definitions", () => {
    const report = runPython(`
import importlib.util, json
spec = importlib.util.spec_from_file_location("check_linux_elf", "check-linux-elf.py")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
sample = """
ELF Header:
  Machine:                           Advanced Micro Devices X86-64

Version definition section '.gnu.version_d' contains 2 entries:
  0x001c: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_2.39

Version needs section '.gnu.version_r' contains 1 entry:
  0x0020:   Name: GLIBC_2.34  Flags: none  Version: 4
  0x0030:   Name: GLIBC_2.35  Flags: none  Version: 5
"""
machine, has_needs, versions = mod.parse_version_info(sample)
highest, errors = mod.check_glibc_versions("usr/bin/mailx-desktop", versions)
print(json.dumps({"machine": machine, "has_needs": has_needs, "versions": sorted(versions), "highest": highest, "errors": errors}))
`);
    expect(report).toEqual({
      machine: "Advanced Micro Devices X86-64",
      has_needs: true,
      versions: ["GLIBC_2.34", "GLIBC_2.35"],
      highest: [2, 35],
      errors: [],
    });
  });

  test.skipIf(!python)("rejects GLIBC requirements above 2.35 and malformed versions", () => {
    const report = runPython(`
import importlib.util, json
spec = importlib.util.spec_from_file_location("check_linux_elf", "check-linux-elf.py")
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
highest, errors = mod.check_glibc_versions("usr/bin/mailx-desktop", {"GLIBC_2.35", "GLIBC_2.39", "GLIBC_PRIVATE"})
print(json.dumps({"highest": highest, "errors": errors}))
`);
    expect(report.highest).toEqual([2, 39]);
    expect(report.errors).toEqual([
      { file: "usr/bin/mailx-desktop", error: "Above Ubuntu 22.04 baseline: GLIBC_2.39" },
      { file: "usr/bin/mailx-desktop", error: "Unknown glibc requirement: GLIBC_PRIVATE" },
    ]);
  });
});
