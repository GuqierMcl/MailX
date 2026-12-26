// Builds and packages the compile-time Windows portable archive:
//   MailX_<version>_windows-x64-portable.zip
//   MailX_<version>_windows-arm64-portable.zip
//
// IMPORTANT: Run this AFTER the standard `bun run tauri build` and installer
// collection step so the standard NSIS `-setup.exe` (+ `.sig`) has already been
// verified and copied into `dist-release/` before `mailx-desktop.exe` is
// recompiled with `--features portable`.
//
// Usage:
//   bun scripts/build-windows-portable.mjs --platform windows-x64 --version 0.9.12 --out-dir dist-release

import { spawnSync } from "node:child_process";
import { closeSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, readSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { checkBinaries } from "./check-windows-binaries.mjs";
import { releaseAssetName } from "./release-assets.mjs";

const root = resolve(import.meta.dirname, "..");

export const PORTABLE_IDENTIFIER = "com.mailxapp.desktop.portable";

export const WINDOWS_SIDECARS = {
  "windows-x64": "mailx-mcp-x86_64-pc-windows-msvc.exe",
  "windows-arm64": "mailx-mcp-aarch64-pc-windows-msvc.exe",
};

export function sidecarNameForPlatform(platform) {
  const name = WINDOWS_SIDECARS[platform];
  if (!name) {
    throw new Error(`不支持的 Windows 便携版平台 "${platform}"：只支持 ${Object.keys(WINDOWS_SIDECARS).join("、")}`);
  }
  return name;
}

export function portableArchiveName(version, platform) {
  sidecarNameForPlatform(platform);
  return releaseAssetName(version, platform, "-portable.zip");
}

export function portableConfigOverride() {
  return {
    identifier: PORTABLE_IDENTIFIER,
    build: {
      beforeBuildCommand: "",
    },
  };
}

/**
 * Returns true if `archivePath` starts with the standard ZIP local-file-header
 * signature (`PK\x03\x04`). Guards against GNU tar silently writing a `.tar`
 * stream with a `.zip` filename under Git Bash on Windows.
 */
export function hasZipSignature(archivePath) {
  if (!existsSync(archivePath)) return false;
  const fd = openSync(archivePath, "r");
  try {
    const header = Buffer.alloc(4);
    const bytesRead = readSync(fd, header, 0, 4, 0);
    return bytesRead === 4 && header[0] === 0x50 && header[1] === 0x4b && header[2] === 0x03 && header[3] === 0x04;
  } finally {
    closeSync(fd);
  }
}

export function createZipArchive(stageDir, archivePath) {
  const clearPartial = () => {
    if (existsSync(archivePath)) rmSync(archivePath, { force: true });
  };
  clearPartial();

  if (process.platform === "win32") {
    // Explicitly invoke System32\tar.exe (bsdtar) so Git Bash's
    // `/usr/bin/tar.exe` (GNU tar, which ignores `-a` for `.zip` and writes a
    // raw tar stream) is never selected from PATH.
    const tarBin = join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe");
    const tar = spawnSync(tarBin, ["-a", "-c", "-f", archivePath, "-C", stageDir, "MailX.exe", "mailx-mcp.exe"], {
      stdio: "inherit",
    });
    if (tar.status === 0 && hasZipSignature(archivePath)) return;
    clearPartial();

    const escapePs = (value) => value.replaceAll("'", "''");
    const mainExe = escapePs(join(stageDir, "MailX.exe"));
    const sidecarExe = escapePs(join(stageDir, "mailx-mcp.exe"));
    const destZip = escapePs(archivePath);
    const ps = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        `Compress-Archive -LiteralPath @('${mainExe}','${sidecarExe}') -DestinationPath '${destZip}' -Force`,
      ],
      { stdio: "inherit" },
    );
    if (ps.status === 0 && hasZipSignature(archivePath)) return;
    clearPartial();
    throw new Error(`无法创建有效的便携版 ZIP 压缩包：${archivePath}`);
  }

  // Non-Windows platforms (e.g. Ubuntu Linux / macOS CI running script tests):
  // prefer `zip`, then `bsdtar`, then `python3 -m zipfile` (never GNU `tar`).
  const candidates = [
    ["zip", ["-q", "-j", archivePath, join(stageDir, "MailX.exe"), join(stageDir, "mailx-mcp.exe")]],
    ["bsdtar", ["-a", "-c", "-f", archivePath, "-C", stageDir, "MailX.exe", "mailx-mcp.exe"]],
    [
      "python3",
      [
        "-c",
        "import os, sys, zipfile\nwith zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_DEFLATED) as zf:\n  for name in ('MailX.exe', 'mailx-mcp.exe'):\n    zf.write(os.path.join(sys.argv[2], name), name)\n",
        archivePath,
        stageDir,
      ],
    ],
  ];
  for (const [cmd, args] of candidates) {
    const res = spawnSync(cmd, args, { stdio: "inherit" });
    if (res.status === 0 && hasZipSignature(archivePath)) return;
    clearPartial();
  }
  throw new Error(`无法创建有效的便携版 ZIP 压缩包：${archivePath}`);
}

/**
 * Verifies PE architecture of `desktopExe` and `sidecarExe`, stages them as
 * `MailX.exe` and `mailx-mcp.exe`, and packages `<outDir>/MailX_<version>_<platform>-portable.zip`.
 */
export function packagePortableArchive({
  platform,
  version,
  desktopExe,
  sidecarExe,
  outDir,
  zipFn = createZipArchive,
}) {
  if (!existsSync(desktopExe)) throw new Error(`找不到便携版主程序：${desktopExe}`);
  if (!existsSync(sidecarExe)) throw new Error(`找不到 MCP sidecar：${sidecarExe}`);

  const stageDir = mkdtempSync(join(tmpdir(), "mailx-portable-stage-"));
  try {
    const stagedDesktop = join(stageDir, "MailX.exe");
    const stagedSidecar = join(stageDir, "mailx-mcp.exe");
    copyFileSync(desktopExe, stagedDesktop);
    copyFileSync(sidecarExe, stagedSidecar);

    checkBinaries(platform, [stagedDesktop, stagedSidecar]);

    mkdirSync(outDir, { recursive: true });
    const archivePath = resolve(outDir, portableArchiveName(version, platform));
    zipFn(stageDir, archivePath);
    return archivePath;
  } finally {
    rmSync(stageDir, { recursive: true, force: true });
  }
}

function argument(name) {
  const index = process.argv.indexOf(`--${name}`);
  return index < 0 ? undefined : process.argv[index + 1];
}

function readPackageVersion() {
  return JSON.parse(readFileSync(resolve(root, "package.json"), "utf8")).version;
}

if (import.meta.main) {
  try {
    const platform = argument("platform");
    const version = argument("version") || readPackageVersion();
    const outDir = resolve(argument("out-dir") ?? "dist-release");
    if (!platform) {
      throw new Error("用法：--platform <windows-x64|windows-arm64> [--version <版本>] [--out-dir <输出目录>]");
    }
    const sidecarName = sidecarNameForPlatform(platform);
    const configDir = mkdtempSync(join(tmpdir(), "mailx-portable-cfg-"));
    try {
      const configPath = join(configDir, "tauri.portable.json");
      writeFileSync(configPath, `${JSON.stringify(portableConfigOverride(), null, 2)}\n`);

      const bun = process.platform === "win32" ? "bun.exe" : "bun";
      const build = spawnSync(
        bun,
        [
          resolve(root, "scripts", "tauri.mjs"),
          "build",
          "--no-bundle",
          "--features",
          "portable",
          "--config",
          configPath,
        ],
        { cwd: root, stdio: "inherit", env: process.env },
      );
      if (build.status !== 0) {
        throw new Error(`便携版编译失败（退出码 ${build.status ?? "unknown"}）`);
      }

      const desktopExe = resolve(root, "target", "release", "mailx-desktop.exe");
      const sidecarExe = resolve(root, "desktop", "binaries", sidecarName);
      const archivePath = packagePortableArchive({
        platform,
        version,
        desktopExe,
        sidecarExe,
        outDir,
      });
      console.log(`Built portable archive: ${archivePath}`);
    } finally {
      rmSync(configDir, { recursive: true, force: true });
    }
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
