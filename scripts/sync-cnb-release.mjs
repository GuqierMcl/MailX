#!/usr/bin/env bun
// Mirrors a published GitHub Release and its assets to CNB Releases
// (https://cnb.cool/NIEEX/MailX) as a mainland China download & updater mirror.
//
// Four modes are supported:
//   1. Trigger CNB native build (used by GitHub Actions so large binaries are
//      fetched and uploaded from inside CNB's network instead of over slow
//      cross-border uplinks):
//        bun scripts/sync-cnb-release.mjs --trigger-build --tag v0.7.1 \
//          [--make-latest] [--promote-latest-tag v0.7.0] [--overwrite-existing] \
//          [--withdraw [--skip-if-missing]]
//
//   2. Remote pull + mirror (used inside `.cnb.yml` with CNB's built-in
//      `$CNB_TOKEN`; only downloads assets missing on CNB plus checksums and
//      `latest.json`):
//        bun scripts/sync-cnb-release.mjs --github-repo GuqierMcl/MailX --tag v0.7.1 \
//          [--make-latest] [--promote-latest-tag v0.7.0] [--overwrite-existing]
//
//   3. Local directory mirror (offline/repair fallback):
//        bun scripts/sync-cnb-release.mjs --github-release release.json --assets-dir dist \
//          [--make-latest] [--promote-latest-tag v0.7.0] [--overwrite-existing]
//
//   4. Withdraw rollback (demotes a reverted-to-draft or deleted release on CNB
//      and restores CNB's `latest` alias to the current GitHub Latest without
//      uploading any draft assets):
//        bun scripts/sync-cnb-release.mjs --withdraw --tag v0.7.1 \
//          [--promote-latest-tag v0.7.0]
//
// GitHub stays the source of record:
//   - Draft releases are always refused.
//   - `latest.json` is rewritten so every platform URL points to CNB while
//     keeping the exact version, notes, pub_date and minisign signatures.
//   - `SHA256SUMS.txt` is verified against the downloaded files, and its
//     `latest.json` line is updated to match the rewritten CNB manifest.
//   - Ordinary installers and `.sig` files are uploaded first (skipping assets
//     already present on CNB unless `--overwrite-existing` is passed), followed
//     by `SHA256SUMS.txt` and `latest.json`, and finally `make_latest: "true"`
//     so CNB's `/releases/latest/download/latest.json` never points at missing
//     binaries.

import { createHash } from "node:crypto";
import { createReadStream, existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { gunzipSync, gzipSync } from "node:zlib";

export const DEFAULT_API_BASE = "https://api.cnb.cool";
export const DEFAULT_WEB_BASE = "https://cnb.cool";
export const DEFAULT_GITHUB_API_BASE = "https://api.github.com";
export const DEFAULT_GITHUB_REPOSITORY = "GuqierMcl/MailX";
export const DEFAULT_REPOSITORY = "NIEEX/MailX";
export const DEFAULT_TRIGGER_EVENT = "api_trigger_mirror_release";
export const DEFAULT_TRIGGER_BRANCH = "main";
export const DEFAULT_CONCURRENCY = 6;
// Large AppImages already take ~156s to cross the border on a good day; two
// streams finish faster than four streams fighting over the same uplink.
export const DEFAULT_DOWNLOAD_CONCURRENCY = 2;
export const DEFAULT_MAX_ATTEMPTS = 3;
export const DEFAULT_POLL_INTERVAL_MS = 5000;
// A build attempt may spend MAX_ATTEMPTS transfers plus backoff on one asset
// (3 x 600s + 15s ~= 30m), so its ceiling sits above that.
export const DEFAULT_BUILD_TIMEOUT_MS = 35 * 60 * 1000;
// The GitHub job retries a build that ended in failure once; the retry skips
// the assets the first attempt already uploaded and normally finishes fast.
export const DEFAULT_BUILD_ATTEMPTS = 2;
export const DEFAULT_BUILD_RETRY_DELAY_MS = 15_000;
export const DEFAULT_API_TIMEOUT_MS = 30_000;
// A single transfer's total deadline. Cross-border downloads of the largest
// AppImage already take ~156s on a good day, and CNB runners occasionally see
// them crawl; 600s leaves several times the healthy time as headroom, so a
// genuine outage still reports as a download timeout instead of losing a
// nearly finished file.
export const DEFAULT_TRANSFER_TIMEOUT_MS = 600_000;

const MANIFEST_NAME = "latest.json";
const CHECKSUMS_NAME = "SHA256SUMS.txt";

export function parseArgs(argv, env = process.env) {
  const args = {
    token: env.CNB_TOKEN || "",
    githubToken: env.GH_TOKEN || env.GITHUB_TOKEN || "",
    apiBase: env.CNB_API_BASE || DEFAULT_API_BASE,
    webBase: env.CNB_WEB_BASE || DEFAULT_WEB_BASE,
    githubApiBase: env.GITHUB_API_BASE || DEFAULT_GITHUB_API_BASE,
    repository: env.CNB_REPO || DEFAULT_REPOSITORY,
    concurrency: Number.parseInt(env.CNB_UPLOAD_CONCURRENCY || `${DEFAULT_CONCURRENCY}`, 10),
    downloadConcurrency: Number.parseInt(env.CNB_DOWNLOAD_CONCURRENCY || `${DEFAULT_DOWNLOAD_CONCURRENCY}`, 10),
    transferTimeoutMs: Number.parseInt(env.CNB_TRANSFER_TIMEOUT_MS || `${DEFAULT_TRANSFER_TIMEOUT_MS}`, 10),
    triggerBuild: false,
    triggerEvent: env.CNB_TRIGGER_EVENT || DEFAULT_TRIGGER_EVENT,
    triggerBranch: env.CNB_TRIGGER_BRANCH || DEFAULT_TRIGGER_BRANCH,
    githubRepo: "",
    tag: "",
    githubRelease: "",
    assetsDir: "",
    releasePayloadB64: "",
    fromEnv: false,
    makeLatest: false,
    promoteLatestTag: "",
    overwrite: false,
    withdraw: false,
    skipIfMissing: false,
  };
  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index];
    if (arg === "--github-release") args.githubRelease = argv[++index] ?? "";
    else if (arg === "--assets-dir") args.assetsDir = argv[++index] ?? "";
    else if (arg === "--github-repo") args.githubRepo = argv[++index] ?? "";
    else if (arg === "--tag") args.tag = argv[++index] ?? "";
    else if (arg === "--from-env") args.fromEnv = true;
    else if (arg === "--repo") args.repository = argv[++index] ?? "";
    else if (arg === "--api-base") args.apiBase = argv[++index] ?? "";
    else if (arg === "--web-base") args.webBase = argv[++index] ?? "";
    else if (arg === "--github-api-base") args.githubApiBase = argv[++index] ?? "";
    else if (arg === "--trigger-build") args.triggerBuild = true;
    else if (arg === "--trigger-event") args.triggerEvent = argv[++index] ?? "";
    else if (arg === "--trigger-branch") args.triggerBranch = argv[++index] ?? "";
    else if (arg === "--promote-latest-tag") args.promoteLatestTag = argv[++index] ?? "";
    else if (arg === "--make-latest") args.makeLatest = true;
    else if (arg === "--overwrite-existing") args.overwrite = true;
    else if (arg === "--withdraw") args.withdraw = true;
    else if (arg === "--skip-if-missing") args.skipIfMissing = true;
    else throw new Error(`Unknown argument: ${arg}`);
  }
  if (args.fromEnv) {
    args.githubRepo = args.githubRepo || env.MAILX_GITHUB_REPO || DEFAULT_GITHUB_REPOSITORY;
    args.tag = args.tag || env.MAILX_TAG || "";
    args.releasePayloadB64 = env.MAILX_RELEASE_B64 || "";
    args.makeLatest = args.makeLatest || env.MAILX_MAKE_LATEST === "true";
    args.promoteLatestTag = args.promoteLatestTag || env.MAILX_PROMOTE_LATEST_TAG || "";
    args.overwrite = args.overwrite || env.MAILX_OVERWRITE === "true";
    args.withdraw = args.withdraw || env.MAILX_WITHDRAW === "true";
  }
  if (!args.token) throw new Error("CNB_TOKEN is required");
  if (!args.repository || !/^[^/\s]+\/[^/\s]+$/.test(args.repository)) {
    throw new Error(`Invalid CNB repository path: ${args.repository}`);
  }
  if (!Number.isInteger(args.concurrency) || args.concurrency < 1) {
    throw new Error("CNB_UPLOAD_CONCURRENCY must be a positive integer");
  }
  if (!Number.isInteger(args.downloadConcurrency) || args.downloadConcurrency < 1) {
    throw new Error("CNB_DOWNLOAD_CONCURRENCY must be a positive integer");
  }
  if (args.withdraw && args.makeLatest) {
    throw new Error("--withdraw cannot be combined with --make-latest");
  }

  const hasLocal = Boolean(args.githubRelease || args.assetsDir);
  const hasRemote = Boolean(args.githubRepo);
  if (args.triggerBuild) {
    if (!args.tag) throw new Error("--trigger-build requires --tag TAG");
  } else if (args.withdraw) {
    if (!args.tag) throw new Error("--withdraw requires --tag TAG");
  } else if (hasRemote) {
    if (!/^[^/\s]+\/[^/\s]+$/.test(args.githubRepo)) {
      throw new Error(`Invalid GitHub repository path: ${args.githubRepo}`);
    }
    if (!args.tag) throw new Error("--github-repo requires --tag TAG");
  } else if (hasLocal) {
    if (!args.githubRelease || !args.assetsDir) {
      throw new Error("Local mode requires both --github-release FILE and --assets-dir DIR");
    }
  } else {
    throw new Error(
      "Usage: sync-cnb-release.mjs (--trigger-build --tag TAG | --withdraw --tag TAG | --github-repo OWNER/REPO --tag TAG | --github-release FILE --assets-dir DIR) [--make-latest] [--promote-latest-tag TAG] [--overwrite-existing]",
    );
  }
  return args;
}

export function cnbDownloadBaseUrl(webBase, repository, tag) {
  const base = webBase.replace(/\/+$/, "");
  return `${base}/${repository}/-/releases/download/${encodeURIComponent(tag)}`;
}

function assetNameFromUrl(rawUrl) {
  let parsed;
  try {
    parsed = new URL(rawUrl);
  } catch {
    throw new Error(`Invalid platform URL in ${MANIFEST_NAME}: ${rawUrl}`);
  }
  if (parsed.protocol !== "https:") {
    throw new Error(`Platform URL in ${MANIFEST_NAME} must use https: ${rawUrl}`);
  }
  const lastSegment = parsed.pathname.split("/").pop() || "";
  const decoded = decodeURIComponent(lastSegment);
  if (!decoded || decoded === "." || decoded === ".." || /[\\/]/.test(decoded)) {
    throw new Error(`Platform URL does not end with a valid asset filename: ${rawUrl}`);
  }
  return decoded;
}

/**
 * Rewrites a Tauri updater manifest so every platform download URL points to
 * CNB while preserving version, notes, pub_date, signatures and verifying that
 * every referenced asset is present (either locally or already on CNB).
 */
export function rewriteManifestForCnb(manifest, { webBase, repository, tag, presentFiles }) {
  if (!manifest || typeof manifest !== "object") {
    throw new Error(`${MANIFEST_NAME} must be a JSON object`);
  }
  if (typeof manifest.version !== "string" || !manifest.version.trim()) {
    throw new Error(`${MANIFEST_NAME} has no version`);
  }
  if (!manifest.platforms || typeof manifest.platforms !== "object") {
    throw new Error(`${MANIFEST_NAME} has no platforms map`);
  }
  const entries = Object.entries(manifest.platforms);
  if (entries.length === 0) {
    throw new Error(`${MANIFEST_NAME} has an empty platforms map`);
  }

  const baseUrl = cnbDownloadBaseUrl(webBase, repository, tag);
  const present = new Set(presentFiles);
  const platforms = {};
  const missing = [];

  for (const [key, entry] of entries) {
    if (
      !entry ||
      typeof entry !== "object" ||
      typeof entry.url !== "string" ||
      typeof entry.signature !== "string" ||
      !entry.signature.trim()
    ) {
      throw new Error(`${MANIFEST_NAME} platform "${key}" is missing url or signature`);
    }
    const assetName = assetNameFromUrl(entry.url);
    if (!present.has(assetName)) {
      missing.push(`${key} (${assetName})`);
      continue;
    }
    platforms[key] = {
      ...entry,
      url: `${baseUrl}/${encodeURIComponent(assetName)}`,
    };
  }

  if (missing.length > 0) {
    throw new Error(`${MANIFEST_NAME} references missing asset(s) in assets directory: ${missing.join(", ")}`);
  }

  return {
    ...manifest,
    platforms,
  };
}

export function sha256File(filePath) {
  const hash = createHash("sha256");
  hash.update(readFileSync(filePath));
  return hash.digest("hex");
}

/**
 * Verifies every locally downloaded non-manifest file listed in
 * `SHA256SUMS.txt` and updates the `latest.json` digest line (if present) to
 * `manifestSha256`. Files already mirrored on CNB (`alreadyMirrored`) may be
 * omitted from `assetsDir` in incremental remote-pull runs.
 */
export function updateAndVerifyChecksums(
  checksumsText,
  assetsDir,
  manifestSha256,
  alreadyMirrored = new Set(),
) {
  const lines = checksumsText.split(/\r?\n/);
  const updated = [];
  for (const line of lines) {
    if (!line.trim()) continue;
    const match = /^([0-9a-f]{64})([ *]{2})(.+)$/.exec(line);
    if (!match) {
      throw new Error(`Unrecognized line in ${CHECKSUMS_NAME}: ${line}`);
    }
    const [, expectedDigest, separator, fileName] = match;
    if (fileName === MANIFEST_NAME) {
      if (manifestSha256) {
        updated.push(`${manifestSha256}${separator}${fileName}`);
      } else {
        updated.push(line);
      }
      continue;
    }
    if (/[\\/]/.test(fileName) || fileName === "." || fileName === "..") {
      throw new Error(`Unsafe filename in ${CHECKSUMS_NAME}: ${fileName}`);
    }
    const fullPath = join(assetsDir, fileName);
    if (!existsSync(fullPath)) {
      if (alreadyMirrored.has(fileName)) {
        updated.push(line);
        continue;
      }
      throw new Error(`${CHECKSUMS_NAME} lists missing file: ${fileName}`);
    }
    const actualDigest = sha256File(fullPath);
    if (actualDigest !== expectedDigest) {
      throw new Error(`SHA-256 mismatch for ${fileName}: expected ${expectedDigest}, got ${actualDigest}`);
    }
    updated.push(line);
  }
  return `${updated.join("\n")}\n`;
}

export class CnbClient {
  constructor({
    apiBase,
    repository,
    token,
    fetchImpl = fetch,
    apiTimeoutMs = DEFAULT_API_TIMEOUT_MS,
    transferTimeoutMs = DEFAULT_TRANSFER_TIMEOUT_MS,
  }) {
    this.apiBase = apiBase.replace(/\/+$/, "");
    this.repository = repository;
    this.token = token;
    this.fetchImpl = fetchImpl;
    this.apiTimeoutMs = apiTimeoutMs;
    this.transferTimeoutMs = transferTimeoutMs;
  }

  async getReleaseByTag(tag) {
    return this.request(
      "GET",
      `/${this.repository}/-/releases/tags/${encodeURIComponent(tag)}`,
      null,
      true,
    );
  }

  /**
   * Creates or updates the CNB release metadata without flipping `make_latest`.
   * Flipping `make_latest` happens only after every asset and `latest.json` are
   * uploaded and confirmed.
   */
  async ensureRelease(tag, githubRelease) {
    const metadata = {
      name: githubRelease.name || tag,
      body: githubRelease.body || "",
      prerelease: Boolean(githubRelease.isPrerelease),
    };
    const existing = await this.getReleaseByTag(tag);
    if (!existing) {
      return this.request("POST", `/${this.repository}/-/releases`, {
        tag_name: tag,
        target_commitish: githubRelease.targetCommitish || "",
        ...metadata,
      });
    }
    await this.request("PATCH", `/${this.repository}/-/releases/${existing.id}`, metadata);
    return existing;
  }

  async markLatest(releaseId) {
    await this.request("PATCH", `/${this.repository}/-/releases/${releaseId}`, {
      make_latest: "true",
    });
  }

  async markPrerelease(releaseId) {
    await this.request("PATCH", `/${this.repository}/-/releases/${releaseId}`, {
      prerelease: true,
    });
  }

  async startBuild({ branch, event, title, env }) {
    return this.request("POST", `/${this.repository}/-/build/start`, {
      branch,
      event,
      title,
      sync: "false",
      env,
    });
  }

  async getBuildStatus(sn) {
    return this.request("GET", `/${this.repository}/-/build/status/${encodeURIComponent(sn)}`);
  }

  async getBuildStageLog(sn, pipelineId, stageId) {
    return this.request(
      "GET",
      `/${this.repository}/-/build/logs/stage/${encodeURIComponent(sn)}/${encodeURIComponent(pipelineId)}/${encodeURIComponent(stageId)}`,
      null,
      true,
    );
  }

  async uploadAsset(releaseId, filePath, overwrite) {
    const size = statSync(filePath).size;
    const target = await this.request(
      "POST",
      `/${this.repository}/-/releases/${releaseId}/asset-upload-url`,
      {
        asset_name: basename(filePath),
        size,
        overwrite: Boolean(overwrite),
      },
    );
    if (!target?.upload_url || !target?.verify_url) {
      throw new Error(`CNB asset-upload-url response missing upload_url or verify_url for ${basename(filePath)}`);
    }

    const body = typeof Bun !== "undefined" ? Bun.file(filePath) : createReadStream(filePath);
    const uploadInit = {
      method: "PUT",
      headers: {
        "Content-Type": "application/octet-stream",
        "Content-Length": `${size}`,
      },
      body,
      signal: AbortSignal.timeout(this.transferTimeoutMs),
      ...(typeof Bun === "undefined" ? { duplex: "half" } : {}),
    };
    const upload = await this.fetchImpl(target.upload_url, uploadInit);
    if (!upload.ok) {
      throw new Error(`CNB object upload failed with ${upload.status}: ${await upload.text()}`);
    }

    const verify = await this.fetchImpl(decodeURIComponent(target.verify_url), {
      method: "POST",
      headers: this.headers(),
      signal: AbortSignal.timeout(this.apiTimeoutMs),
    });
    if (!verify.ok) {
      throw new Error(`CNB upload confirmation failed with ${verify.status}: ${await verify.text()}`);
    }
  }

  async request(method, path, body = null, allow404 = false) {
    const response = await this.fetchImpl(`${this.apiBase}${path}`, {
      method,
      headers: this.headers(body !== null),
      body: body === null ? undefined : JSON.stringify(body),
      signal: AbortSignal.timeout(this.apiTimeoutMs),
    });
    if (allow404 && response.status === 404) return null;
    if (!response.ok) {
      const responseText = await response.text();
      const hint =
        (response.status === 401 || response.status === 403) && path.includes("/-/build/")
          ? " (check that CNB_TOKEN includes the repo-cnb-trigger:rw permission)"
          : "";
      throw new Error(`CNB API ${method} ${path} failed with ${response.status}: ${responseText}${hint}`);
    }
    const text = await response.text();
    if (!text.trim()) return null;
    return JSON.parse(text);
  }

  headers(json = false) {
    return {
      Accept: "application/vnd.cnb.api+json",
      Authorization: `Bearer ${this.token}`,
      ...(json ? { "Content-Type": "application/json" } : {}),
    };
  }
}

async function withRetry(label, fn, { maxAttempts = DEFAULT_MAX_ATTEMPTS, retryDelayMs = (attempt) => 2 ** (attempt - 1) * 5000 } = {}) {
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    const startedAt = Date.now();
    try {
      console.log(`${label}: starting (attempt ${attempt}/${maxAttempts})`);
      const result = await fn();
      const elapsed = ((Date.now() - startedAt) / 1000).toFixed(1);
      console.log(`${label}: done (${elapsed}s)`);
      return result;
    } catch (error) {
      if (attempt === maxAttempts) throw error;
      const delay = retryDelayMs(attempt);
      console.warn(`${label}: ${error.message}; retrying in ${delay / 1000}s`);
      await new Promise((resolveDelay) => setTimeout(resolveDelay, delay));
    }
  }
}

function listFilesLargestFirst(dir) {
  return readdirSync(dir)
    .map((name) => join(dir, name))
    .filter((filePath) => statSync(filePath).isFile())
    .sort((left, right) => statSync(right).size - statSync(left).size || basename(left).localeCompare(basename(right)));
}

async function mapWithConcurrency(items, concurrency, worker) {
  let next = 0;
  async function run() {
    while (next < items.length) {
      const index = next++;
      await worker(items[index]);
    }
  }
  await Promise.all(Array.from({ length: Math.min(concurrency, items.length) }, run));
}

export function encodeReleasePayload(release) {
  const compact = {
    tagName: release.tagName || release.tag_name,
    name: release.name || release.tagName || release.tag_name,
    body: release.body || "",
    targetCommitish: release.targetCommitish || release.target_commitish || "",
    isDraft: Boolean(release.isDraft ?? release.draft),
    isPrerelease: Boolean(release.isPrerelease ?? release.prerelease),
    assets: (release.assets || []).map((asset) => ({
      name: asset.name,
      size: asset.size || 0,
      url: asset.url || asset.browser_download_url,
    })),
  };
  return gzipSync(Buffer.from(JSON.stringify(compact), "utf8")).toString("base64");
}

export function decodeReleasePayload(encoded) {
  return JSON.parse(gunzipSync(Buffer.from(encoded, "base64")).toString("utf8"));
}

async function fetchGithubRelease(githubApiBase, githubRepo, tag, githubToken, fetchImpl = fetch) {
  const base = githubApiBase.replace(/\/+$/, "");
  const headers = {
    Accept: "application/vnd.github+json",
    "User-Agent": "MailX-CNB-Mirror",
    ...(githubToken ? { Authorization: `Bearer ${githubToken}` } : {}),
  };
  const response = await fetchImpl(`${base}/repos/${githubRepo}/releases/tags/${encodeURIComponent(tag)}`, { headers });
  if (!response.ok) {
    throw new Error(`GitHub API failed with ${response.status} for ${githubRepo}@${tag}: ${await response.text()}`);
  }
  const data = await response.json();
  return {
    tagName: data.tag_name,
    name: data.name || data.tag_name,
    body: data.body || "",
    targetCommitish: data.target_commitish || "",
    isDraft: Boolean(data.draft),
    isPrerelease: Boolean(data.prerelease),
    assets: (data.assets || []).map((asset) => ({
      name: asset.name,
      size: asset.size || 0,
      url: asset.browser_download_url,
    })),
  };
}

async function downloadAsset(asset, destPath, fetchImpl = fetch, timeoutMs = DEFAULT_TRANSFER_TIMEOUT_MS) {
  const response = await fetchImpl(asset.url, {
    headers: { "User-Agent": "MailX-CNB-Mirror" },
    redirect: "follow",
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!response.ok) {
    throw new Error(`download failed with ${response.status}`);
  }
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (asset.size > 0 && bytes.byteLength !== asset.size) {
    throw new Error(`downloaded ${bytes.byteLength} bytes, expected ${asset.size}`);
  }
  writeFileSync(destPath, bytes);
}

async function printBuildStageLogs(client, sn, statusResult) {
  const pipelines = statusResult?.pipelinesStatus;
  if (!pipelines || typeof pipelines !== "object") return;
  for (const [pipelineKey, pipeline] of Object.entries(pipelines)) {
    const pipelineId = pipeline?.id || pipelineKey;
    for (const stage of pipeline?.stages || []) {
      if (!stage?.id) continue;
      try {
        const detail = await client.getBuildStageLog(sn, pipelineId, stage.id);
        if (!detail) continue;
        console.log(`--- CNB stage [${stage.name || stage.id}] (${detail.status || stage.status || "unknown"}) ---`);
        for (const line of detail.content || []) {
          console.log(line);
        }
        if (detail.error) {
          console.error(`CNB stage error: ${detail.error}`);
        }
      } catch (error) {
        console.warn(`Could not fetch CNB stage log (${pipelineId}/${stage.id}): ${error.message}`);
      }
    }
  }
}

export async function triggerCnbMirrorBuild(args, options = {}) {
  const client = options.client ?? new CnbClient({
    apiBase: args.apiBase,
    repository: args.repository,
    token: args.token,
  });
  const pollIntervalMs = options.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS;
  const timeoutMs = options.timeoutMs ?? DEFAULT_BUILD_TIMEOUT_MS;

  if (args.withdraw && args.skipIfMissing) {
    const existing = await client.getReleaseByTag(args.tag);
    if (!existing) {
      console.log(`CNB release ${args.tag}: not present on CNB, skipping withdrawal build.`);
      return { sn: "", buildLogUrl: "", status: "skipped", skipped: true };
    }
  }

  const env = {
    MAILX_TAG: args.tag,
    MAILX_MAKE_LATEST: args.withdraw ? "false" : args.makeLatest ? "true" : "false",
    MAILX_PROMOTE_LATEST_TAG: args.promoteLatestTag || "",
    MAILX_OVERWRITE: args.withdraw ? "false" : args.overwrite ? "true" : "false",
  };
  if (args.withdraw) {
    env.MAILX_WITHDRAW = "true";
  }
  if (args.githubRelease && !args.withdraw) {
    const releaseData = JSON.parse(readFileSync(resolve(args.githubRelease), "utf8"));
    env.MAILX_RELEASE_B64 = encodeReleasePayload(releaseData);
  }
  const buildAttempts = options.buildAttempts ?? DEFAULT_BUILD_ATTEMPTS;
  const retryDelayMs = options.retryDelayMs ?? DEFAULT_BUILD_RETRY_DELAY_MS;

  for (let attempt = 1; attempt <= buildAttempts; attempt++) {
    const started = await client.startBuild({
      branch: args.triggerBranch,
      event: args.triggerEvent,
      title: args.withdraw ? `Withdraw release ${args.tag}` : `Mirror release ${args.tag}`,
      env,
    });
    if (!started?.success || !started?.sn) {
      throw new Error(`CNB build trigger did not start: ${JSON.stringify(started)}`);
    }
    console.log(`CNB build started: sn=${started.sn}${attempt > 1 ? ` (attempt ${attempt}/${buildAttempts})` : ""}`);
    if (started.buildLogUrl) {
      console.log(`CNB build logs: ${started.buildLogUrl}`);
    }

    const detail = started.buildLogUrl ? ` (logs: ${started.buildLogUrl})` : "";
    const deadline = Date.now() + timeoutMs;
    let lastLoggedAt = 0;
    let failure = null;
    while (Date.now() < deadline) {
      const result = await client.getBuildStatus(started.sn);
      const status = String(result?.status || "").toLowerCase();
      if (status === "success" || status === "succeeded") {
        await printBuildStageLogs(client, started.sn, result);
        console.log(`CNB build ${started.sn} succeeded.`);
        return { sn: started.sn, buildLogUrl: started.buildLogUrl || "", status };
      }
      if (status === "error" || status === "failed" || status === "fail" || status === "cancel" || status === "cancelled" || status === "timeout") {
        await printBuildStageLogs(client, started.sn, result);
        failure = new Error(`CNB build ${started.sn} ended with status "${status}"${detail}`);
        break;
      }
      if (Date.now() - lastLoggedAt >= 30_000) {
        console.log(`CNB build ${started.sn} status: ${status || "pending"}...`);
        lastLoggedAt = Date.now();
      }
      await new Promise((resolveWait) => setTimeout(resolveWait, pollIntervalMs));
    }
    if (!failure) {
      // The build may still be running; retrying now would race it for the
      // same release assets, so a wait deadline is never retried.
      throw new Error(`Timed out waiting for CNB build ${started.sn}${detail}`);
    }
    if (attempt < buildAttempts) {
      console.warn(`${failure.message}; retrying in ${Math.round(retryDelayMs / 1000)}s.`);
      await new Promise((resolveWait) => setTimeout(resolveWait, retryDelayMs));
      continue;
    }
    throw failure;
  }
}

export async function syncReleaseToCnb(args, options = {}) {
  const fetchImpl = options.fetchImpl ?? fetch;
  const client = options.client ?? new CnbClient({
    apiBase: args.apiBase,
    repository: args.repository,
    token: args.token,
    fetchImpl,
    transferTimeoutMs: args.transferTimeoutMs,
  });

  let githubRelease;
  let assetsDir;
  let tempDir = null;
  let release = null;
  let mirrored = new Set();

  const heartbeat = setInterval(() => {
    console.log("CNB mirror still running...");
  }, 60_000);
  heartbeat.unref?.();

  const remotePull = Boolean(args.releasePayloadB64 || args.githubRepo);
  try {
    if (args.releasePayloadB64) {
      githubRelease = decodeReleasePayload(args.releasePayloadB64);
    } else if (args.githubRepo) {
      githubRelease = await fetchGithubRelease(
        args.githubApiBase,
        args.githubRepo,
        args.tag,
        args.githubToken,
        fetchImpl,
      );
    } else {
      githubRelease = JSON.parse(readFileSync(resolve(args.githubRelease), "utf8"));
    }

    const tag = githubRelease.tagName;
    if (!tag) throw new Error("GitHub release JSON has no tagName");
    if (githubRelease.isDraft) {
      throw new Error(`Refusing to mirror draft release ${tag} to CNB`);
    }
    if (args.makeLatest && githubRelease.isPrerelease) {
      throw new Error(`Refusing to mark prerelease ${tag} as CNB latest`);
    }

    release = await client.ensureRelease(tag, githubRelease);
    mirrored = new Set((release.assets || []).map((asset) => asset.name));

    if (remotePull) {
      tempDir = mkdtempSync(join(tmpdir(), "mailx-cnb-mirror-"));
      assetsDir = tempDir;

      // Only download binaries not yet mirrored on CNB (plus always latest.json and SHA256SUMS.txt).
      const toDownload = (githubRelease.assets || [])
        .filter((asset) => {
          if (args.overwrite) return true;
          if (asset.name === MANIFEST_NAME || asset.name === CHECKSUMS_NAME) return true;
          return !mirrored.has(asset.name);
        })
        .sort((left, right) => (right.size || 0) - (left.size || 0) || left.name.localeCompare(right.name));

      console.log(
        `GitHub release ${tag}: ${(githubRelease.assets || []).length} total asset(s), ${mirrored.size} already on CNB, ${toDownload.length} to download.`,
      );
      await mapWithConcurrency(toDownload, args.downloadConcurrency, async (asset) => {
        if (/[\\/]/.test(asset.name) || asset.name === "." || asset.name === "..") {
          throw new Error(`Unsafe asset filename from GitHub release: ${asset.name}`);
        }
        await withRetry(
          `download ${asset.name}`,
          () => downloadAsset(asset, join(assetsDir, asset.name), fetchImpl, args.transferTimeoutMs),
          options.retryOptions,
        );
      });
    } else {
      assetsDir = resolve(args.assetsDir);
    }

    const allFiles = listFilesLargestFirst(assetsDir);
    const localFileNames = allFiles.map((filePath) => basename(filePath));
    const availableFileNames = new Set([...localFileNames, ...mirrored]);

    const manifestPath = join(assetsDir, MANIFEST_NAME);
    let manifestSha256 = null;
    if (existsSync(manifestPath)) {
      const rawManifest = JSON.parse(readFileSync(manifestPath, "utf8"));
      const rewritten = rewriteManifestForCnb(rawManifest, {
        webBase: args.webBase,
        repository: args.repository,
        tag,
        presentFiles: availableFileNames,
      });
      const manifestJson = `${JSON.stringify(rewritten, null, 2)}\n`;
      writeFileSync(manifestPath, manifestJson);
      manifestSha256 = createHash("sha256").update(manifestJson).digest("hex");
    }

    const checksumsPath = join(assetsDir, CHECKSUMS_NAME);
    if (existsSync(checksumsPath)) {
      const updatedChecksums = updateAndVerifyChecksums(
        readFileSync(checksumsPath, "utf8"),
        assetsDir,
        manifestSha256,
        remotePull && !args.overwrite ? mirrored : new Set(),
      );
      writeFileSync(checksumsPath, updatedChecksums);
    }

    // 1. Upload all installers, signatures, and other binary assets first.
    const primaryAssets = allFiles.filter((filePath) => {
      const name = basename(filePath);
      if (name === MANIFEST_NAME || name === CHECKSUMS_NAME) return false;
      return args.overwrite || !mirrored.has(name);
    });
    console.log(
      `CNB release ${tag}: ${mirrored.size} asset(s) already present, ${primaryAssets.length} primary asset(s) to upload.`,
    );
    await mapWithConcurrency(primaryAssets, args.concurrency, (filePath) =>
      withRetry(
        `upload ${basename(filePath)}`,
        () => client.uploadAsset(release.id, filePath, args.overwrite),
        options.retryOptions,
      ),
    );

    // 2. Upload SHA256SUMS.txt, then latest.json last so clients never fetch a
    //    manifest pointing at binaries that are not on CNB yet.
    if (existsSync(checksumsPath)) {
      const shouldOverwrite = args.overwrite || mirrored.has(CHECKSUMS_NAME);
      await withRetry(
        `upload ${CHECKSUMS_NAME}`,
        () => client.uploadAsset(release.id, checksumsPath, shouldOverwrite),
        options.retryOptions,
      );
    }
    if (existsSync(manifestPath)) {
      const shouldOverwrite = args.overwrite || mirrored.has(MANIFEST_NAME);
      await withRetry(
        `upload ${MANIFEST_NAME}`,
        () => client.uploadAsset(release.id, manifestPath, shouldOverwrite),
        options.retryOptions,
      );
    }

    // 3. Flip CNB's latest alias only after every file is confirmed.
    if (args.makeLatest) {
      await client.markLatest(release.id);
      console.log(`CNB release ${tag}: marked as latest.`);
    } else if (args.promoteLatestTag && args.promoteLatestTag !== tag) {
      const fallback = await client.getReleaseByTag(args.promoteLatestTag);
      if (fallback && !fallback.prerelease) {
        await client.markLatest(fallback.id);
        console.log(`CNB release ${args.promoteLatestTag}: restored as latest.`);
      } else {
        console.log(
          `CNB release ${args.promoteLatestTag}: not present as a normal release on CNB, skipping latest restore.`,
        );
      }
    }
  } finally {
    clearInterval(heartbeat);
    if (tempDir) {
      rmSync(tempDir, { recursive: true, force: true });
    }
  }
}

/**
 * Demotes a withdrawn (reverted-to-draft or deleted) GitHub release on CNB and
 * restores CNB's latest alias to the current GitHub Latest release without
 * uploading any draft assets.
 */
export async function withdrawReleaseOnCnb(args, options = {}) {
  const fetchImpl = options.fetchImpl ?? fetch;
  const client = options.client ?? new CnbClient({
    apiBase: args.apiBase,
    repository: args.repository,
    token: args.token,
    fetchImpl,
    transferTimeoutMs: args.transferTimeoutMs,
  });

  const existing = await client.getReleaseByTag(args.tag);
  if (!existing) {
    console.log(`CNB release ${args.tag}: not present on CNB, nothing to demote.`);
  } else if (!existing.prerelease) {
    await client.markPrerelease(existing.id);
    console.log(`CNB release ${args.tag}: marked as prerelease after withdrawal.`);
  } else {
    console.log(`CNB release ${args.tag}: already marked as prerelease on CNB.`);
  }

  if (args.promoteLatestTag && args.promoteLatestTag !== args.tag) {
    const fallback = await client.getReleaseByTag(args.promoteLatestTag);
    if (fallback && !fallback.prerelease) {
      await client.markLatest(fallback.id);
      console.log(`CNB release ${args.promoteLatestTag}: restored as latest.`);
    } else {
      console.log(
        `CNB release ${args.promoteLatestTag}: not present as a normal release on CNB, skipping latest restore.`,
      );
    }
  }
}

if (import.meta.main || (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)) {
  try {
    const args = parseArgs(process.argv.slice(2));
    if (args.triggerBuild) {
      await triggerCnbMirrorBuild(args);
    } else if (args.withdraw) {
      await withdrawReleaseOnCnb(args);
    } else {
      await syncReleaseToCnb(args);
    }
  } catch (error) {
    console.error(error?.message || error);
    process.exit(1);
  }
}
