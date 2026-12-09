#!/usr/bin/env bun
// Mirrors a published GitHub Release and its assets to CNB Releases
// (https://cnb.cool/NIEEX/MailX) as a mainland China download & updater mirror.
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
//
// Usage:
//   bun scripts/sync-cnb-release.mjs \
//     --github-release release.json \
//     --assets-dir dist \
//     [--make-latest] \
//     [--promote-latest-tag v0.7.0] \
//     [--overwrite-existing] \
//     [--repo NIEEX/MailX]
//
// Environment:
//   CNB_TOKEN              Required access token with write access to the repo.
//   CNB_API_BASE           Overrides https://api.cnb.cool (used by tests).
//   CNB_WEB_BASE           Overrides https://cnb.cool (used by tests).
//   CNB_REPO               Overrides NIEEX/MailX.
//   CNB_UPLOAD_CONCURRENCY Positive integer upload concurrency (default 3).

import { createHash } from "node:crypto";
import { createReadStream, existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

export const DEFAULT_API_BASE = "https://api.cnb.cool";
export const DEFAULT_WEB_BASE = "https://cnb.cool";
export const DEFAULT_REPOSITORY = "NIEEX/MailX";
export const DEFAULT_CONCURRENCY = 3;
export const DEFAULT_MAX_ATTEMPTS = 4;

const MANIFEST_NAME = "latest.json";
const CHECKSUMS_NAME = "SHA256SUMS.txt";

export function parseArgs(argv, env = process.env) {
  const args = {
    token: env.CNB_TOKEN || "",
    apiBase: env.CNB_API_BASE || DEFAULT_API_BASE,
    webBase: env.CNB_WEB_BASE || DEFAULT_WEB_BASE,
    repository: env.CNB_REPO || DEFAULT_REPOSITORY,
    concurrency: Number.parseInt(env.CNB_UPLOAD_CONCURRENCY || `${DEFAULT_CONCURRENCY}`, 10),
    githubRelease: "",
    assetsDir: "",
    makeLatest: false,
    promoteLatestTag: "",
    overwrite: false,
  };
  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index];
    if (arg === "--github-release") args.githubRelease = argv[++index] ?? "";
    else if (arg === "--assets-dir") args.assetsDir = argv[++index] ?? "";
    else if (arg === "--repo") args.repository = argv[++index] ?? "";
    else if (arg === "--api-base") args.apiBase = argv[++index] ?? "";
    else if (arg === "--web-base") args.webBase = argv[++index] ?? "";
    else if (arg === "--promote-latest-tag") args.promoteLatestTag = argv[++index] ?? "";
    else if (arg === "--make-latest") args.makeLatest = true;
    else if (arg === "--overwrite-existing") args.overwrite = true;
    else throw new Error(`Unknown argument: ${arg}`);
  }
  if (!args.token) throw new Error("CNB_TOKEN is required");
  if (!args.githubRelease || !args.assetsDir) {
    throw new Error(
      "Usage: sync-cnb-release.mjs --github-release release.json --assets-dir DIR [--make-latest] [--promote-latest-tag TAG] [--overwrite-existing] [--repo ORG/REPO]",
    );
  }
  if (!args.repository || !/^[^/\s]+\/[^/\s]+$/.test(args.repository)) {
    throw new Error(`Invalid CNB repository path: ${args.repository}`);
  }
  if (!Number.isInteger(args.concurrency) || args.concurrency < 1) {
    throw new Error("CNB_UPLOAD_CONCURRENCY must be a positive integer");
  }
  return args;
}

export function cnbDownloadBaseUrl(webBase, repository, tag) {
  const base = webBase.replace(/\/+$/, "");
  return `${base}/${repository}/-/releases/download/${encodeURIComponent(tag)}`;
}

/**
 * Extracts and validates the asset filename from a manifest platform URL.
 */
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
 * every referenced asset exists in `presentFiles`.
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
    if (!entry || typeof entry !== "object" || typeof entry.url !== "string" || typeof entry.signature !== "string" || !entry.signature.trim()) {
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
 * Verifies every downloaded non-manifest file listed in `SHA256SUMS.txt` and
 * updates the `latest.json` digest line (if present) to `manifestSha256`.
 */
export function updateAndVerifyChecksums(checksumsText, assetsDir, manifestSha256) {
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
  constructor({ apiBase, repository, token, fetchImpl = fetch }) {
    this.apiBase = apiBase.replace(/\/+$/, "");
    this.repository = repository;
    this.token = token;
    this.fetchImpl = fetchImpl;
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
      ...(typeof Bun === "undefined" ? { duplex: "half" } : {}),
    };
    const upload = await this.fetchImpl(target.upload_url, uploadInit);
    if (!upload.ok) {
      throw new Error(`CNB object upload failed with ${upload.status}: ${await upload.text()}`);
    }

    const verify = await this.fetchImpl(decodeURIComponent(target.verify_url), {
      method: "POST",
      headers: this.headers(),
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
    });
    if (allow404 && response.status === 404) return null;
    if (!response.ok) {
      throw new Error(`CNB API ${method} ${path} failed with ${response.status}: ${await response.text()}`);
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

async function uploadWithRetry(client, releaseId, filePath, overwrite, { maxAttempts = DEFAULT_MAX_ATTEMPTS, retryDelayMs = (attempt) => 2 ** (attempt - 1) * 5000 } = {}) {
  const name = basename(filePath);
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    try {
      console.log(`${name}: uploading (attempt ${attempt}/${maxAttempts})`);
      await client.uploadAsset(releaseId, filePath, overwrite);
      console.log(`${name}: uploaded`);
      return;
    } catch (error) {
      if (attempt === maxAttempts) throw error;
      const delay = retryDelayMs(attempt);
      console.warn(`${name}: ${error.message}; retrying in ${delay / 1000}s`);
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

export async function syncReleaseToCnb(args, options = {}) {
  const githubRelease = JSON.parse(readFileSync(resolve(args.githubRelease), "utf8"));
  const tag = githubRelease.tagName;
  if (!tag) throw new Error("GitHub release JSON has no tagName");
  if (githubRelease.isDraft) {
    throw new Error(`Refusing to mirror draft release ${tag} to CNB`);
  }
  if (args.makeLatest && githubRelease.isPrerelease) {
    throw new Error(`Refusing to mark prerelease ${tag} as CNB latest`);
  }

  const assetsDir = resolve(args.assetsDir);
  const allFiles = listFilesLargestFirst(assetsDir);
  const fileNames = allFiles.map((filePath) => basename(filePath));

  // Rewrite latest.json (when present) to point at CNB, and verify/update SHA256SUMS.txt.
  const manifestPath = join(assetsDir, MANIFEST_NAME);
  let manifestSha256 = null;
  if (existsSync(manifestPath)) {
    const rawManifest = JSON.parse(readFileSync(manifestPath, "utf8"));
    const rewritten = rewriteManifestForCnb(rawManifest, {
      webBase: args.webBase,
      repository: args.repository,
      tag,
      presentFiles: fileNames,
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
    );
    writeFileSync(checksumsPath, updatedChecksums);
  }

  const client = options.client ?? new CnbClient({
    apiBase: args.apiBase,
    repository: args.repository,
    token: args.token,
  });

  const release = await client.ensureRelease(tag, githubRelease);
  const mirrored = new Set((release.assets || []).map((asset) => asset.name));

  // 1. Upload all installers, signatures, and other binary assets first.
  const primaryAssets = allFiles.filter((filePath) => {
    const name = basename(filePath);
    if (name === MANIFEST_NAME || name === CHECKSUMS_NAME) return false;
    return args.overwrite || !mirrored.has(name);
  });
  console.log(`CNB release ${tag}: ${mirrored.size} asset(s) already present, ${primaryAssets.length} primary asset(s) to upload.`);
  await mapWithConcurrency(primaryAssets, args.concurrency, (filePath) =>
    uploadWithRetry(client, release.id, filePath, args.overwrite, options.retryOptions),
  );

  // 2. Upload SHA256SUMS.txt, then latest.json last so clients never fetch a
  //    manifest pointing at binaries that are not on CNB yet.
  if (existsSync(checksumsPath)) {
    const shouldOverwrite = args.overwrite || mirrored.has(CHECKSUMS_NAME);
    await uploadWithRetry(client, release.id, checksumsPath, shouldOverwrite, options.retryOptions);
  }
  if (existsSync(manifestPath)) {
    const shouldOverwrite = args.overwrite || mirrored.has(MANIFEST_NAME);
    await uploadWithRetry(client, release.id, manifestPath, shouldOverwrite, options.retryOptions);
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
      console.log(`CNB release ${args.promoteLatestTag}: not present as a normal release on CNB, skipping latest restore.`);
    }
  }
}

if (import.meta.main || (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)) {
  try {
    const args = parseArgs(process.argv.slice(2));
    await syncReleaseToCnb(args);
  } catch (error) {
    console.error(error?.message || error);
    process.exit(1);
  }
}
