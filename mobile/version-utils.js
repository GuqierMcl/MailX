// Shared mobile version parsing and deterministic integer build-code mapping.
// Used by both `mobile/app.config.js` (Expo CNG) and `scripts/lib/mobile-version.mjs`.

const PRERELEASE_IDS = ["alpha", "beta", "rc"];
const MOBILE_VERSION_RE =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(alpha|beta|rc)\.([1-9]\d*))?$/;

const MAX_MAJOR = 209;
const MAX_MINOR = 99;
const MAX_PATCH = 99;
const MAX_PRERELEASE_COUNTER = 299;
const MAX_BUILD_CODE = 2_100_000_000;

const STAGE_BASE = {
  alpha: 0,
  beta: 300,
  rc: 600,
};
const STABLE_STAGE_OFFSET = 900;

function parseMobileVersion(text) {
  if (typeof text !== "string") {
    throw new Error(`无效的移动端版本号 "${String(text)}"`);
  }
  const match = MOBILE_VERSION_RE.exec(text);
  if (!match) {
    throw new Error(
      `无效的移动端版本号 "${text}"：只支持 x.y.z 或 x.y.z-(${PRERELEASE_IDS.join("|")}).N（N 从 1 开始）`,
    );
  }
  const major = Number(match[1]);
  const minor = Number(match[2]);
  const patch = Number(match[3]);
  const pre = match[4] ? { id: match[4], n: Number(match[5]) } : null;

  if (major > MAX_MAJOR) {
    throw new Error(`移动端主版本号不能超过 ${MAX_MAJOR}：${text}`);
  }
  if (minor > MAX_MINOR) {
    throw new Error(`移动端次版本号不能超过 ${MAX_MINOR}：${text}`);
  }
  if (patch > MAX_PATCH) {
    throw new Error(`移动端修订版本号不能超过 ${MAX_PATCH}：${text}`);
  }
  if (pre && pre.n > MAX_PRERELEASE_COUNTER) {
    throw new Error(`移动端预发布序号不能超过 ${MAX_PRERELEASE_COUNTER}：${text}`);
  }

  return { major, minor, patch, pre };
}

function computeMobileBuildCode(parsedOrText) {
  const parsed =
    typeof parsedOrText === "string"
      ? parseMobileVersion(parsedOrText)
      : parsedOrText;
  const stageOffset = parsed.pre
    ? STAGE_BASE[parsed.pre.id] + parsed.pre.n
    : STABLE_STAGE_OFFSET;
  return (
    parsed.major * 10_000_000 +
    parsed.minor * 100_000 +
    parsed.patch * 1_000 +
    stageOffset
  );
}

function resolveMobileBuildMetadata(version, env = process.env) {
  const parsed = parseMobileVersion(version);
  const marketingVersion = `${parsed.major}.${parsed.minor}.${parsed.patch}`;
  const derivedBuildCode = computeMobileBuildCode(parsed);

  let buildCode = derivedBuildCode;
  const rawOverride = env?.MOBILE_BUILD_NUMBER_OVERRIDE?.trim();
  if (rawOverride) {
    if (!/^[1-9]\d*$/.test(rawOverride)) {
      throw new Error(
        `MOBILE_BUILD_NUMBER_OVERRIDE 必须为正整数：${rawOverride}`,
      );
    }
    const parsedOverride = Number(rawOverride);
    if (!Number.isSafeInteger(parsedOverride) || parsedOverride > MAX_BUILD_CODE) {
      throw new Error(
        `MOBILE_BUILD_NUMBER_OVERRIDE 超出允许上限 ${MAX_BUILD_CODE}：${rawOverride}`,
      );
    }
    if (
      parsedOverride < derivedBuildCode &&
      env?.MOBILE_ALLOW_LOWER_BUILD_NUMBER !== "1"
    ) {
      throw new Error(
        `MOBILE_BUILD_NUMBER_OVERRIDE (${parsedOverride}) 低于版本 ${version} 推导构建号 (${derivedBuildCode})；如确需覆盖请同时设置 MOBILE_ALLOW_LOWER_BUILD_NUMBER=1`,
      );
    }
    buildCode = parsedOverride;
  }

  return {
    version,
    marketingVersion,
    buildCode,
    isPrerelease: parsed.pre !== null,
  };
}

module.exports = {
  MAX_BUILD_CODE,
  MAX_MAJOR,
  MAX_MINOR,
  MAX_PATCH,
  MAX_PRERELEASE_COUNTER,
  PRERELEASE_IDS,
  computeMobileBuildCode,
  parseMobileVersion,
  resolveMobileBuildMetadata,
};
