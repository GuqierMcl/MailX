import { afterEach, describe, expect, test } from "bun:test";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  PORTABLE_IDENTIFIER,
  hasZipSignature,
  packagePortableArchive,
  portableArchiveName,
  portableConfigOverride,
  sidecarNameForPlatform,
} from "./build-windows-portable.mjs";

function fakePe(machine) {
  const bytes = Buffer.alloc(0x80);
  bytes[0] = 0x4d;
  bytes[1] = 0x5a;
  bytes.writeUInt32LE(0x40, 0x3c);
  bytes.write("PE\0\0", 0x40, "latin1");
  bytes.writeUInt16LE(machine, 0x44);
  return bytes;
}

describe("build-windows-portable", () => {
  let tempDir;
  afterEach(() => {
    if (tempDir) {
      rmSync(tempDir, { recursive: true, force: true });
      tempDir = undefined;
    }
  });

  test("computes expected portable archive and sidecar filenames", () => {
    expect(portableArchiveName("0.9.12", "windows-x64")).toBe("MailX_0.9.12_windows-x64-portable.zip");
    expect(portableArchiveName("0.9.12", "windows-arm64")).toBe("MailX_0.9.12_windows-arm64-portable.zip");
    expect(sidecarNameForPlatform("windows-x64")).toBe("mailx-mcp-x86_64-pc-windows-msvc.exe");
    expect(sidecarNameForPlatform("windows-arm64")).toBe("mailx-mcp-aarch64-pc-windows-msvc.exe");
    expect(() => portableArchiveName("0.9.12", "macos-arm64")).toThrow();
  });

  test("config override isolates portable identifier and skips frontend rebuild", () => {
    expect(portableConfigOverride()).toEqual({
      identifier: PORTABLE_IDENTIFIER,
      build: { beforeBuildCommand: "" },
    });
  });

  test("stages MailX.exe + mailx-mcp.exe, validates PE arch, and packages zip", () => {
    tempDir = mkdtempSync(join(tmpdir(), "mailx-portable-test-"));
    const desktopExe = join(tempDir, "mailx-desktop.exe");
    const sidecarExe = join(tempDir, "mailx-mcp-x86_64-pc-windows-msvc.exe");
    const outDir = join(tempDir, "dist-release");
    writeFileSync(desktopExe, fakePe(0x8664));
    writeFileSync(sidecarExe, fakePe(0x8664));

    let seenStage;
    const archivePath = packagePortableArchive({
      platform: "windows-x64",
      version: "0.9.12",
      desktopExe,
      sidecarExe,
      outDir,
      zipFn: (stageDir, target) => {
        seenStage = {
          hasMain: existsSync(join(stageDir, "MailX.exe")),
          hasMcp: existsSync(join(stageDir, "mailx-mcp.exe")),
        };
        writeFileSync(target, "zip-bytes");
      },
    });
    expect(seenStage).toEqual({ hasMain: true, hasMcp: true });
    expect(archivePath).toEndWith("MailX_0.9.12_windows-x64-portable.zip");
    expect(existsSync(archivePath)).toBe(true);
  });

  test("refuses packaging when executable architecture mismatches platform", () => {
    tempDir = mkdtempSync(join(tmpdir(), "mailx-portable-bad-"));
    const desktopExe = join(tempDir, "mailx-desktop.exe");
    const sidecarExe = join(tempDir, "mailx-mcp-aarch64-pc-windows-msvc.exe");
    writeFileSync(desktopExe, fakePe(0x8664)); // x64 instead of arm64!
    writeFileSync(sidecarExe, fakePe(0xaa64));

    expect(() =>
      packagePortableArchive({
        platform: "windows-arm64",
        version: "0.9.12",
        desktopExe,
        sidecarExe,
        outDir: join(tempDir, "out"),
      }),
    ).toThrow(/架构不符/);
  });

function listZipEntries(archivePath) {
  const buf = readFileSync(archivePath);
  let eocdOffset = -1;
  const minOffset = Math.max(0, buf.length - 65557);
  for (let i = buf.length - 22; i >= minOffset; i -= 1) {
    if (buf.readUInt32LE(i) === 0x06054b50) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset < 0) throw new Error("Missing ZIP EOCD record");
  const entryCount = buf.readUInt16LE(eocdOffset + 10);
  let pos = buf.readUInt32LE(eocdOffset + 16);
  const names = [];
  for (let i = 0; i < entryCount; i += 1) {
    if (buf.readUInt32LE(pos) !== 0x02014b50) {
      throw new Error(`Invalid ZIP central directory header at ${pos}`);
    }
    const nameLen = buf.readUInt16LE(pos + 28);
    const extraLen = buf.readUInt16LE(pos + 30);
    const commentLen = buf.readUInt16LE(pos + 32);
    names.push(buf.subarray(pos + 46, pos + 46 + nameLen).toString("utf8"));
    pos += 46 + nameLen + extraLen + commentLen;
  }
  return names;
}

  test("creates a real ZIP archive with PK magic bytes and expected top-level entries", () => {
    tempDir = mkdtempSync(join(tmpdir(), "mailx-portable-realzip-"));
    const desktopExe = join(tempDir, "mailx-desktop.exe");
    const sidecarExe = join(tempDir, "mailx-mcp-x86_64-pc-windows-msvc.exe");
    const outDir = join(tempDir, "dist-release");
    writeFileSync(desktopExe, fakePe(0x8664));
    writeFileSync(sidecarExe, fakePe(0x8664));

    const archivePath = packagePortableArchive({
      platform: "windows-x64",
      version: "0.9.12",
      desktopExe,
      sidecarExe,
      outDir,
    });
    expect(hasZipSignature(archivePath)).toBe(true);
    expect(listZipEntries(archivePath).sort()).toEqual(["MailX.exe", "mailx-mcp.exe"]);
  });
});
