#!/usr/bin/env bun
// Builds mailx-mobile-ffi for Android using cargo-ndk and places the resulting
// libmailx_mobile_ffi.so slices into
// mobile/modules/mailx-core-bridge/android/src/main/jniLibs/<abi>/.
//
// Usage:
//   bun scripts/build-mobile-android-rust.mjs              # debug, arm64-v8a + x86_64
//   bun scripts/build-mobile-android-rust.mjs --arm64-only # debug, arm64-v8a only (faster)
//   bun scripts/build-mobile-android-rust.mjs --release    # release, arm64-v8a + x86_64

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const repoRoot = resolve(import.meta.dirname, "..");
const args = new Set(process.argv.slice(2));
const release = args.has("--release");
const arm64Only = args.has("--arm64-only");
const profile = release ? "release" : "debug";

const ABI_SPECS = arm64Only
  ? [{ abi: "arm64-v8a", rustTarget: "aarch64-linux-android" }]
  : [
      { abi: "arm64-v8a", rustTarget: "aarch64-linux-android" },
      { abi: "x86_64", rustTarget: "x86_64-linux-android" },
    ];

const MIN_ANDROID_API = "24";
const outRoot = resolve(
  repoRoot,
  "mobile/modules/mailx-core-bridge/android/src/main/jniLibs",
);

function compareVersionNames(a, b) {
  const partsA = a.split(/[.-]/).map((p) => Number.parseInt(p, 10));
  const partsB = b.split(/[.-]/).map((p) => Number.parseInt(p, 10));
  const len = Math.max(partsA.length, partsB.length);
  for (let i = 0; i < len; i += 1) {
    const na = Number.isNaN(partsA[i]) ? 0 : (partsA[i] ?? 0);
    const nb = Number.isNaN(partsB[i]) ? 0 : (partsB[i] ?? 0);
    if (na !== nb) return na - nb;
  }
  return a.localeCompare(b);
}

function discoverNdkHome() {
  for (const key of ["ANDROID_NDK_HOME", "ANDROID_NDK_ROOT", "NDK_HOME"]) {
    const val = process.env[key]?.trim();
    if (val && existsSync(val)) {
      return val;
    }
  }

  const home = homedir();
  const sdkCandidates = [
    process.env.ANDROID_HOME,
    process.env.ANDROID_SDK_ROOT,
    process.platform === "darwin" ? join(home, "Library/Android/sdk") : null,
    process.platform === "linux" ? join(home, "Android/Sdk") : null,
    process.platform === "linux" ? "/usr/local/lib/android/sdk" : null,
    process.platform === "win32" && process.env.LOCALAPPDATA
      ? join(process.env.LOCALAPPDATA, "Android", "Sdk")
      : null,
  ].filter(Boolean);

  for (const sdkRoot of sdkCandidates) {
    const ndkDir = join(sdkRoot, "ndk");
    if (!existsSync(ndkDir)) continue;
    const versions = readdirSync(ndkDir, { withFileTypes: true })
      .filter(
        (entry) =>
          entry.isDirectory() &&
          existsSync(join(ndkDir, entry.name, "source.properties")),
      )
      .map((entry) => entry.name)
      .sort(compareVersionNames);
    if (versions.length > 0) {
      return join(ndkDir, versions[versions.length - 1]);
    }
  }
  return null;
}

function run(cmd, cmdArgs, extraEnv = {}) {
  const result = spawnSync(cmd, cmdArgs, {
    cwd: repoRoot,
    stdio: "inherit",
    env: {
      ...process.env,
      ...extraEnv,
    },
  });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    process.exit(result.status ?? 1);
  }
}

const ndkHome = discoverNdkHome();
if (!ndkHome) {
  console.error(
    "Android NDK not found. Install NDK (e.g. ndk;27.1.12297006) and set ANDROID_NDK_HOME or ANDROID_HOME.",
  );
  process.exit(1);
}

const ndkCheck = spawnSync("cargo", ["ndk", "--version"], {
  cwd: repoRoot,
  encoding: "utf8",
});
if (ndkCheck.status !== 0) {
  console.error(
    "cargo-ndk is required to build mailx-mobile-ffi for Android. Install it with: cargo install cargo-ndk --locked",
  );
  process.exit(1);
}

const rustTargets = ABI_SPECS.map((spec) => spec.rustTarget);
console.log(
  `Building mailx-mobile-ffi (${profile}) for Android ABIs: ${ABI_SPECS.map((s) => s.abi).join(", ")} (NDK: ${ndkHome})`,
);

// Ensure required rustup targets are installed.
const installedOut = spawnSync("rustup", ["target", "list", "--installed"], {
  cwd: repoRoot,
  encoding: "utf8",
});
const installed = new Set(
  (installedOut.stdout || "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean),
);
const missing = rustTargets.filter((target) => !installed.has(target));
if (missing.length > 0) {
  console.log(`Installing missing rustup targets: ${missing.join(", ")}`);
  run("rustup", ["target", "add", ...missing]);
}

rmSync(outRoot, { recursive: true, force: true });
mkdirSync(outRoot, { recursive: true });

const cargoNdkArgs = ["ndk", "-P", MIN_ANDROID_API];
for (const spec of ABI_SPECS) {
  cargoNdkArgs.push("-t", spec.abi);
}
cargoNdkArgs.push("-o", outRoot, "build", "-p", "mailx-mobile-ffi", "--locked");
if (release) {
  cargoNdkArgs.push("--release");
}

run("cargo", cargoNdkArgs, { ANDROID_NDK_HOME: ndkHome });

for (const spec of ABI_SPECS) {
  const soPath = resolve(outRoot, spec.abi, "libmailx_mobile_ffi.so");
  if (!existsSync(soPath)) {
    throw new Error(`Expected shared library not found: ${soPath}`);
  }
}

console.log(`Created Android jniLibs in ${outRoot}`);
