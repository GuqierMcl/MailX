#!/usr/bin/env bun
// Builds mailx-mobile-ffi for iOS and packages MailxMobileFfi.xcframework
// into mobile/modules/mailx-core-bridge/ios/MailxMobileFfi.xcframework.
//
// Usage:
//   bun scripts/build-mobile-ios-rust.mjs                  # debug, device + simulator
//   bun scripts/build-mobile-ios-rust.mjs --sim-only       # debug, simulator only (faster)
//   bun scripts/build-mobile-ios-rust.mjs --device-only    # debug, device only (arm64 iOS)
//   bun scripts/build-mobile-ios-rust.mjs --release        # release, device + simulator
//   bun scripts/build-mobile-ios-rust.mjs --release --device-only  # release, device only (App Store / TestFlight)

import { spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const repoRoot = resolve(import.meta.dirname, "..");
const args = new Set(process.argv.slice(2));
const release = args.has("--release");
const simOnly = args.has("--sim-only");
const deviceOnly = args.has("--device-only");
if (simOnly && deviceOnly) {
  console.error("Cannot pass both --sim-only and --device-only.");
  process.exit(1);
}
const profile = release ? "release" : "debug";

const targets = deviceOnly
  ? ["aarch64-apple-ios"]
  : simOnly
    ? ["aarch64-apple-ios-sim"]
    : ["aarch64-apple-ios", "aarch64-apple-ios-sim"];

const outRoot = resolve(
  repoRoot,
  "mobile/modules/mailx-core-bridge/ios/MailxMobileFfi.xcframework",
);
const stagingHeaders = resolve(repoRoot, "target/mobile-ffi-headers");
const headerSrc = resolve(repoRoot, "mobile-ffi/include/mailx_mobile_ffi.h");

function run(cmd, cmdArgs, extraEnv = {}) {
  const result = spawnSync(cmd, cmdArgs, {
    cwd: repoRoot,
    stdio: "inherit",
    env: {
      ...process.env,
      IPHONEOS_DEPLOYMENT_TARGET: process.env.IPHONEOS_DEPLOYMENT_TARGET || "16.0",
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

console.log(
  `Building mailx-mobile-ffi (${profile}) for iOS targets: ${targets.join(", ")}`,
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
const missing = targets.filter((target) => !installed.has(target));
if (missing.length > 0) {
  console.log(`Installing missing rustup targets: ${missing.join(", ")}`);
  run("rustup", ["target", "add", ...missing]);
}

for (const target of targets) {
  const cargoArgs = ["build", "-p", "mailx-mobile-ffi", "--locked", "--target", target];
  if (release) cargoArgs.push("--release");
  run("cargo", cargoArgs);
}

// Prepare C header + modulemap directory for XCFramework slices.
rmSync(stagingHeaders, { recursive: true, force: true });
mkdirSync(stagingHeaders, { recursive: true });
cpSync(headerSrc, resolve(stagingHeaders, "mailx_mobile_ffi.h"));
writeFileSync(
  resolve(stagingHeaders, "module.modulemap"),
  `module MailxMobileFfi {\n    header "mailx_mobile_ffi.h"\n    export *\n}\n`,
  "utf8",
);

rmSync(outRoot, { recursive: true, force: true });
mkdirSync(resolve(outRoot, ".."), { recursive: true });

const xcArgs = ["-create-xcframework"];
for (const target of targets) {
  const libPath = resolve(
    repoRoot,
    "target",
    target,
    profile,
    "libmailx_mobile_ffi.a",
  );
  if (!existsSync(libPath)) {
    throw new Error(`Expected static library not found: ${libPath}`);
  }
  xcArgs.push("-library", libPath, "-headers", stagingHeaders);
}
xcArgs.push("-output", outRoot);

run("xcodebuild", xcArgs);
console.log(`Created ${outRoot}`);
