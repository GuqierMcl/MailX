// Independent mobile version helpers (`mobile/package.json` + `mobile/app.config.js`).
import { existsSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";
import {
  PRERELEASE_IDS,
  bumpVersion,
  compareVersions,
  isPrerelease,
  repoRoot,
} from "./version.mjs";

const require = createRequire(import.meta.url);
const {
  computeMobileBuildCode,
  parseMobileVersion,
  resolveMobileBuildMetadata,
} = require("../../mobile/version-utils.js");

export const MOBILE_PACKAGE_FILE = "mobile/package.json";
export const MOBILE_APP_CONFIG_FILE = "mobile/app.config.js";
export const MOBILE_TAG_PREFIX = "mobile-v";

export {
  PRERELEASE_IDS,
  bumpVersion,
  compareVersions,
  computeMobileBuildCode,
  isPrerelease,
  parseMobileVersion,
  resolveMobileBuildMetadata,
};

export function bumpMobileVersion(current, command, id) {
  parseMobileVersion(current);
  const next = bumpVersion(current, command, id);
  parseMobileVersion(next);
  return next;
}

export function readMobileVersion(dir = repoRoot) {
  const pkgPath = resolve(dir, MOBILE_PACKAGE_FILE);
  const version = JSON.parse(readFileSync(pkgPath, "utf8")).version;
  if (typeof version !== "string" || !version.trim()) {
    throw new Error(`${MOBILE_PACKAGE_FILE} 缺少有效的 version 字段`);
  }
  return version;
}

export function checkMobileVersion(dir = repoRoot, env = {}) {
  const version = readMobileVersion(dir);
  const meta = resolveMobileBuildMetadata(version, env);

  const configPath = resolve(dir, MOBILE_APP_CONFIG_FILE);
  if (existsSync(configPath)) {
    const prevOverride = process.env.MOBILE_BUILD_NUMBER_OVERRIDE;
    const prevAllowLower = process.env.MOBILE_ALLOW_LOWER_BUILD_NUMBER;
    if (env.MOBILE_BUILD_NUMBER_OVERRIDE === undefined) {
      delete process.env.MOBILE_BUILD_NUMBER_OVERRIDE;
    } else {
      process.env.MOBILE_BUILD_NUMBER_OVERRIDE = env.MOBILE_BUILD_NUMBER_OVERRIDE;
    }
    if (env.MOBILE_ALLOW_LOWER_BUILD_NUMBER === undefined) {
      delete process.env.MOBILE_ALLOW_LOWER_BUILD_NUMBER;
    } else {
      process.env.MOBILE_ALLOW_LOWER_BUILD_NUMBER = env.MOBILE_ALLOW_LOWER_BUILD_NUMBER;
    }
    try {
      delete require.cache[require.resolve(configPath)];
      const pkgPath = resolve(dir, MOBILE_PACKAGE_FILE);
      if (existsSync(pkgPath)) {
        delete require.cache[require.resolve(pkgPath)];
      }
      const exported = require(configPath);
      const cfg = typeof exported === "function" ? exported({}) : exported;
      const problems = [];
      if (cfg.version !== meta.version) {
        problems.push(
          `${MOBILE_APP_CONFIG_FILE}: version (${cfg.version}) != ${meta.version}`,
        );
      }
      if (cfg.ios?.version !== meta.marketingVersion) {
        problems.push(
          `${MOBILE_APP_CONFIG_FILE}: ios.version (${cfg.ios?.version}) != ${meta.marketingVersion}`,
        );
      }
      if (cfg.ios?.buildNumber !== String(meta.buildCode)) {
        problems.push(
          `${MOBILE_APP_CONFIG_FILE}: ios.buildNumber (${cfg.ios?.buildNumber}) != ${meta.buildCode}`,
        );
      }
      if (cfg.android?.version !== meta.version) {
        problems.push(
          `${MOBILE_APP_CONFIG_FILE}: android.version (${cfg.android?.version}) != ${meta.version}`,
        );
      }
      if (cfg.android?.versionCode !== meta.buildCode) {
        problems.push(
          `${MOBILE_APP_CONFIG_FILE}: android.versionCode (${cfg.android?.versionCode}) != ${meta.buildCode}`,
        );
      }
      if (problems.length > 0) {
        return { ok: false, version, meta, problems };
      }
    } finally {
      if (prevOverride === undefined) {
        delete process.env.MOBILE_BUILD_NUMBER_OVERRIDE;
      } else {
        process.env.MOBILE_BUILD_NUMBER_OVERRIDE = prevOverride;
      }
      if (prevAllowLower === undefined) {
        delete process.env.MOBILE_ALLOW_LOWER_BUILD_NUMBER;
      } else {
        process.env.MOBILE_ALLOW_LOWER_BUILD_NUMBER = prevAllowLower;
      }
    }
  }

  return { ok: true, version, meta, problems: [] };
}

/** New contents (relative path -> text) that set `mobile/package.json` to `version`. */
export function planMobileVersionWrite(dir, version) {
  parseMobileVersion(version);
  const text = readFileSync(resolve(dir, MOBILE_PACKAGE_FILE), "utf8");
  const pattern = /("version"\s*:\s*")[^"]+(")/;
  if (!pattern.test(text)) {
    throw new Error(`${MOBILE_PACKAGE_FILE}：找不到版本号字段`);
  }
  return new Map([[MOBILE_PACKAGE_FILE, text.replace(pattern, `$1${version}$2`)]]);
}
