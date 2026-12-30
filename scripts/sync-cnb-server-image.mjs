#!/usr/bin/env bun
// Mirrors a verified multi-arch MailX Server OCI image from GHCR
// (`ghcr.io/guqiermcl/mailx-server`) to CNB's public Docker registry
// (`docker.cnb.cool/nieex/mailx/mailx-server`) for fast anonymous pulls in
// mainland China.
//
// Three modes are supported:
//   1. Resolve remote manifest digest (used by GitHub Actions after GHCR push):
//        bun scripts/sync-cnb-server-image.mjs --resolve-digest --ref 0.10.0 \
//          [--source-image ghcr.io/guqiermcl/mailx-server]
//
//   2. Trigger CNB native build (used by GitHub Actions so cross-border image
//      copying runs inside CNB with CNB's built-in temporary `$CNB_TOKEN`,
//      which already has `repo-registry:rw` on `docker.cnb.cool/nieex/mailx/*`):
//        bun scripts/sync-cnb-server-image.mjs --trigger-build \
//          --source-digest sha256:... --tags 0.10.0,v0.10.0,0.10,latest
//
//   3. Mirror OCI image directly (used inside `.cnb.yml` with `--from-env` and
//      CNB's built-in `$CNB_TOKEN`):
//        bun scripts/sync-cnb-server-image.mjs --from-env

import { createHash } from "node:crypto";
import { pathToFileURL } from "node:url";
import {
  CnbClient,
  DEFAULT_API_BASE,
  DEFAULT_API_TIMEOUT_MS,
  DEFAULT_BUILD_ATTEMPTS,
  DEFAULT_BUILD_RETRY_DELAY_MS,
  DEFAULT_MAX_ATTEMPTS,
  DEFAULT_POLL_INTERVAL_MS,
  DEFAULT_REPOSITORY,
  DEFAULT_TRANSFER_TIMEOUT_MS,
  DEFAULT_TRIGGER_BRANCH,
} from "./sync-cnb-release.mjs";

export const DEFAULT_SOURCE_IMAGE = "ghcr.io/guqiermcl/mailx-server";
export const DEFAULT_DEST_IMAGE = "docker.cnb.cool/nieex/mailx/mailx-server";
export const DEFAULT_TRIGGER_EVENT = "api_trigger_mirror_server_image";
export const DEFAULT_DEST_USERNAME = "cnb";
export const DEFAULT_BLOB_CONCURRENCY = 2;
export const DEFAULT_IMAGE_BUILD_TIMEOUT_MS = 25 * 60 * 1000;

export const MANIFEST_ACCEPT = [
  "application/vnd.oci.image.index.v1+json",
  "application/vnd.docker.distribution.manifest.list.v2+json",
  "application/vnd.oci.image.manifest.v1+json",
  "application/vnd.docker.distribution.manifest.v2+json",
].join(", ");

const SHA256_DIGEST = /^sha256:[0-9a-f]{64}$/;
const IMAGE_TAG = /^[A-Za-z0-9_][A-Za-z0-9._-]{0,127}$/;
const REGISTRY_HOST = /^[a-zA-Z0-9.-]+(?::\d{1,5})?$/;
const REPOSITORY_PATH = /^[a-z0-9]+(?:[._-][a-z0-9]+)*(?:\/[a-z0-9]+(?:[._-][a-z0-9]+)*)*$/;
const MAX_REDIRECTS = 5;

function sha256Digest(bytes) {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

/** Validates and splits `registry/repo` into `{ registryHost, repository }`. */
export function parseImageRef(image) {
  const trimmed = String(image || "").trim();
  if (!trimmed || /[\s@]/.test(trimmed)) {
    throw new Error(`Invalid OCI image reference: ${image}`);
  }
  const slash = trimmed.indexOf("/");
  if (slash <= 0 || slash === trimmed.length - 1) {
    throw new Error(`OCI image reference must include registry and repository: ${image}`);
  }
  const registryHost = trimmed.slice(0, slash);
  const repository = trimmed.slice(slash + 1);
  if (!REGISTRY_HOST.test(registryHost) || registryHost.includes("..")) {
    throw new Error(`Invalid OCI registry host: ${registryHost}`);
  }
  if (!REPOSITORY_PATH.test(repository)) {
    throw new Error(`Invalid OCI repository path: ${repository}`);
  }
  return { registryHost, repository };
}

/** Parses a `WWW-Authenticate` challenge header (`Bearer ...` or `Basic ...`). */
export function parseWwwAuthenticate(header) {
  const trimmed = String(header || "").trim();
  if (!trimmed) return null;
  const space = trimmed.search(/\s+/);
  const scheme = (space < 0 ? trimmed : trimmed.slice(0, space)).toLowerCase();
  const rest = space < 0 ? "" : trimmed.slice(space).trim();
  const params = {};
  const pairRegex = /([A-Za-z0-9_-]+)=(?:"((?:\\.|[^"\\])*)"|([^,\s]+))/g;
  let match;
  while ((match = pairRegex.exec(rest)) !== null) {
    const key = match[1].toLowerCase();
    const rawValue = match[2] !== undefined ? match[2].replace(/\\(.)/g, "$1") : match[3];
    params[key] = rawValue;
  }
  return { scheme, params };
}

/**
 * Validates, deduplicates, and orders image tags so specific version tags
 * (`0.10.0`, `v0.10.0`) are published first, minor aliases (`0.10`) next, and
 * `latest` strictly last.
 */
export function orderImageTags(rawTags) {
  const list = Array.isArray(rawTags)
    ? rawTags
    : String(rawTags || "")
        .split(",")
        .map((item) => item.trim())
        .filter(Boolean);
  const seen = new Set();
  const specific = [];
  const minor = [];
  let hasLatest = false;

  for (const tag of list) {
    if (!IMAGE_TAG.test(tag)) {
      throw new Error(`Invalid OCI image tag: ${tag}`);
    }
    if (seen.has(tag)) continue;
    seen.add(tag);
    if (tag === "latest") {
      hasLatest = true;
    } else if (/^\d+\.\d+$/.test(tag)) {
      minor.push(tag);
    } else {
      specific.push(tag);
    }
  }
  const ordered = [...specific, ...minor, ...(hasLatest ? ["latest"] : [])];
  if (ordered.length === 0) {
    throw new Error("At least one target image tag is required");
  }
  return ordered;
}

/** Computes target CNB image tags matching `publish-server-image.yml` semantics. */
export function computeTargetTags({ version, makeLatest = false, mode = "mirror" }) {
  const cleanVersion = String(version || "").trim().replace(/^v/, "");
  if (!cleanVersion || !IMAGE_TAG.test(cleanVersion)) {
    throw new Error(`Invalid release version for target tags: ${version}`);
  }
  const isPrerelease = cleanVersion.includes("-");
  const parts = cleanVersion.split(".");
  const majorMinor = !isPrerelease && parts.length >= 2 ? `${parts[0]}.${parts[1]}` : null;

  if (mode === "restore-latest") {
    return orderImageTags([...(majorMinor ? [majorMinor] : []), "latest"]);
  }
  const tags = [cleanVersion, `v${cleanVersion}`];
  if (makeLatest && majorMinor) {
    tags.push(majorMinor, "latest");
  }
  return orderImageTags(tags);
}

export function parseArgs(argv, env = process.env) {
  const args = {
    sourceImage: env.MAILX_SOURCE_IMAGE || DEFAULT_SOURCE_IMAGE,
    sourceDigest: "",
    destImage: env.MAILX_DEST_IMAGE || DEFAULT_DEST_IMAGE,
    tags: [],
    ref: "",
    resolveDigest: false,
    triggerBuild: false,
    fromEnv: false,
    token: env.CNB_TOKEN || "",
    destUsername: env.CNB_TOKEN_USER_NAME || DEFAULT_DEST_USERNAME,
    sourceUsername: env.MAILX_SOURCE_USERNAME || "",
    sourcePassword: env.MAILX_SOURCE_PASSWORD || "",
    apiBase: env.CNB_API_BASE || DEFAULT_API_BASE,
    repository: env.CNB_REPO || DEFAULT_REPOSITORY,
    triggerEvent: env.CNB_TRIGGER_EVENT || DEFAULT_TRIGGER_EVENT,
    triggerBranch: env.CNB_TRIGGER_BRANCH || DEFAULT_TRIGGER_BRANCH,
    concurrency: Number.parseInt(env.MAILX_BLOB_CONCURRENCY || `${DEFAULT_BLOB_CONCURRENCY}`, 10),
    transferTimeoutMs: Number.parseInt(env.CNB_TRANSFER_TIMEOUT_MS || `${DEFAULT_TRANSFER_TIMEOUT_MS}`, 10),
  };

  for (let index = 0; index < argv.length; index++) {
    const arg = argv[index];
    if (arg === "--source-image") args.sourceImage = argv[++index] ?? "";
    else if (arg === "--source-digest") args.sourceDigest = argv[++index] ?? "";
    else if (arg === "--dest-image") args.destImage = argv[++index] ?? "";
    else if (arg === "--tags") args.tags = (argv[++index] ?? "").split(",").map((s) => s.trim()).filter(Boolean);
    else if (arg === "--ref") args.ref = argv[++index] ?? "";
    else if (arg === "--resolve-digest") args.resolveDigest = true;
    else if (arg === "--trigger-build") args.triggerBuild = true;
    else if (arg === "--from-env") args.fromEnv = true;
    else if (arg === "--repo") args.repository = argv[++index] ?? "";
    else if (arg === "--api-base") args.apiBase = argv[++index] ?? "";
    else if (arg === "--trigger-event") args.triggerEvent = argv[++index] ?? "";
    else if (arg === "--trigger-branch") args.triggerBranch = argv[++index] ?? "";
    else throw new Error(`Unknown argument: ${arg}`);
  }

  if (args.fromEnv) {
    args.sourceImage = args.sourceImage || env.MAILX_SOURCE_IMAGE || DEFAULT_SOURCE_IMAGE;
    args.sourceDigest = args.sourceDigest || (env.MAILX_SOURCE_DIGEST || "").trim();
    args.destImage = args.destImage || env.MAILX_DEST_IMAGE || DEFAULT_DEST_IMAGE;
    if (args.tags.length === 0 && env.MAILX_IMAGE_TAGS) {
      args.tags = env.MAILX_IMAGE_TAGS.split(",").map((s) => s.trim()).filter(Boolean);
    }
  }

  if (!Number.isInteger(args.concurrency) || args.concurrency < 1) {
    throw new Error("MAILX_BLOB_CONCURRENCY must be a positive integer");
  }
  parseImageRef(args.sourceImage);

  if (args.resolveDigest) {
    if (!args.ref || /[\s/]/.test(args.ref)) {
      throw new Error("--resolve-digest requires --ref TAG_OR_DIGEST");
    }
    return args;
  }

  parseImageRef(args.destImage);
  if (!SHA256_DIGEST.test(args.sourceDigest)) {
    throw new Error(`Invalid or missing --source-digest (expected sha256:<64 hex>): ${args.sourceDigest}`);
  }
  args.tags = orderImageTags(args.tags);

  if (!args.token) {
    throw new Error("CNB_TOKEN is required");
  }
  if (args.triggerBuild && (!args.repository || !/^[^/\s]+\/[^/\s]+$/.test(args.repository))) {
    throw new Error(`Invalid CNB repository path: ${args.repository}`);
  }
  return args;
}

async function withRetry(
  label,
  fn,
  { maxAttempts = DEFAULT_MAX_ATTEMPTS, retryDelayMs = (attempt) => 2 ** (attempt - 1) * 3000 } = {},
) {
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    const startedAt = Date.now();
    try {
      const result = await fn();
      const elapsed = ((Date.now() - startedAt) / 1000).toFixed(1);
      if (attempt > 1) console.log(`${label}: succeeded on attempt ${attempt} (${elapsed}s)`);
      return result;
    } catch (error) {
      if (attempt === maxAttempts) throw error;
      const delay = retryDelayMs(attempt);
      console.warn(`${label}: ${error.message}; retrying in ${(delay / 1000).toFixed(1)}s`);
      await new Promise((resolveDelay) => setTimeout(resolveDelay, delay));
    }
  }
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

export class OciRegistryClient {
  constructor({
    image,
    username = "",
    password = "",
    scheme = "https",
    allowInsecureHttp = false,
    fetchImpl = fetch,
    apiTimeoutMs = DEFAULT_API_TIMEOUT_MS,
    transferTimeoutMs = DEFAULT_TRANSFER_TIMEOUT_MS,
  }) {
    const { registryHost, repository } = parseImageRef(image);
    if (scheme !== "https" && !(scheme === "http" && allowInsecureHttp)) {
      throw new Error(`Refusing insecure OCI registry scheme: ${scheme}`);
    }
    this.image = image;
    this.registryHost = registryHost;
    this.repository = repository;
    this.scheme = scheme;
    this.allowInsecureHttp = allowInsecureHttp;
    this.baseUrl = `${scheme}://${registryHost}`;
    this.baseUrlObject = new URL(this.baseUrl);
    this.username = username;
    this.password = password;
    this.fetchImpl = fetchImpl;
    this.apiTimeoutMs = apiTimeoutMs;
    this.transferTimeoutMs = transferTimeoutMs;
    this.authHeader = null;
    this.authPromise = null;
  }

  assertAllowedProtocol(url) {
    if (url.protocol === "https:") return;
    if (url.protocol === "http:" && this.allowInsecureHttp) return;
    throw new Error(`Refusing insecure non-HTTPS URL: ${url.origin}${url.pathname}`);
  }

  async authenticate(wwwAuthenticate) {
    const challenge = parseWwwAuthenticate(wwwAuthenticate);
    if (!challenge) {
      throw new Error(`Registry ${this.registryHost} returned 401 without WWW-Authenticate header`);
    }
    if (challenge.scheme === "basic") {
      if (!this.username || !this.password) {
        throw new Error(`Registry ${this.registryHost} requires Basic credentials`);
      }
      const basic = Buffer.from(`${this.username}:${this.password}`, "utf8").toString("base64");
      this.authHeader = `Basic ${basic}`;
      return;
    }
    if (challenge.scheme !== "bearer") {
      throw new Error(`Unsupported registry auth scheme "${challenge.scheme}" on ${this.registryHost}`);
    }
    const realm = challenge.params.realm;
    if (!realm) {
      throw new Error(`Bearer auth challenge from ${this.registryHost} is missing realm`);
    }
    const tokenUrl = new URL(realm);
    this.assertAllowedProtocol(tokenUrl);
    if (challenge.params.service) tokenUrl.searchParams.set("service", challenge.params.service);
    if (challenge.params.scope) tokenUrl.searchParams.set("scope", challenge.params.scope);

    const headers = { Accept: "application/json" };
    if (this.username && this.password) {
      const basic = Buffer.from(`${this.username}:${this.password}`, "utf8").toString("base64");
      headers.Authorization = `Basic ${basic}`;
    }

    const res = await this.fetchImpl(tokenUrl.toString(), {
      method: "GET",
      headers,
      signal: AbortSignal.timeout(this.apiTimeoutMs),
    });
    if (!res.ok) {
      throw new Error(`Token exchange failed on ${tokenUrl.origin}${tokenUrl.pathname} (${res.status}): ${await res.text()}`);
    }
    const data = await res.json();
    const token = data.token || data.access_token;
    if (!token || typeof token !== "string") {
      throw new Error(`Token endpoint ${tokenUrl.origin}${tokenUrl.pathname} returned no token`);
    }
    this.authHeader = `Bearer ${token}`;
  }

  async fetchWithRedirects(method, urlObject, { headers = {}, body = undefined, isTransfer = false } = {}) {
    let currentUrl = urlObject;
    let currentMethod = method;
    let currentBody = body;
    const timeoutMs = isTransfer ? this.transferTimeoutMs : this.apiTimeoutMs;

    for (let hop = 0; hop <= MAX_REDIRECTS; hop++) {
      this.assertAllowedProtocol(currentUrl);
      const reqHeaders = { ...headers };
      if (currentUrl.origin === this.baseUrlObject.origin && this.authHeader) {
        reqHeaders.Authorization = this.authHeader;
      } else {
        delete reqHeaders.Authorization;
        delete reqHeaders.authorization;
      }

      const response = await this.fetchImpl(currentUrl.toString(), {
        method: currentMethod,
        headers: reqHeaders,
        body: currentBody,
        redirect: "manual",
        signal: AbortSignal.timeout(timeoutMs),
      });

      if (response.status >= 300 && response.status < 400) {
        const location = response.headers.get("location");
        if (!location) return response;
        const nextUrl = new URL(location, currentUrl);
        this.assertAllowedProtocol(nextUrl);
        if (response.status === 303) {
          currentMethod = "GET";
          currentBody = undefined;
        }
        currentUrl = nextUrl;
        continue;
      }
      return response;
    }
    throw new Error(`Too many redirects (${MAX_REDIRECTS}) while fetching ${urlObject.pathname}`);
  }

  async fetchRegistry(method, pathOrUrl, options = {}) {
    const targetUrl = new URL(pathOrUrl, this.baseUrl);
    this.assertAllowedProtocol(targetUrl);

    const attemptedAuth = this.authHeader;
    let response = await this.fetchWithRedirects(method, targetUrl, options);
    if (response.status === 401 && targetUrl.origin === this.baseUrlObject.origin) {
      const challenge = response.headers.get("www-authenticate");
      if (!this.authPromise) {
        if (this.authHeader === attemptedAuth) {
          this.authHeader = null;
          this.authPromise = this.authenticate(challenge).finally(() => {
            this.authPromise = null;
          });
        }
      }
      if (this.authPromise) {
        await this.authPromise;
      }
      response = await this.fetchWithRedirects(method, targetUrl, options);
    }
    return response;
  }

  async getManifest(ref, expectedDigest = null) {
    const res = await this.fetchRegistry(
      "GET",
      `/v2/${this.repository}/manifests/${encodeURIComponent(ref)}`,
      { headers: { Accept: MANIFEST_ACCEPT } },
    );
    if (!res.ok) {
      throw new Error(`GET manifest ${this.image}@${ref} failed (${res.status}): ${await res.text()}`);
    }
    const bytes = new Uint8Array(await res.arrayBuffer());
    const digest = sha256Digest(bytes);
    const expected = expectedDigest || (SHA256_DIGEST.test(ref) ? ref : null);
    if (expected && digest !== expected) {
      throw new Error(`Manifest digest mismatch for ${this.image}@${ref}: expected ${expected}, got ${digest}`);
    }
    const parsed = JSON.parse(Buffer.from(bytes).toString("utf8"));
    const headerType = (res.headers.get("content-type") || "").split(";")[0].trim();
    const contentType = headerType || parsed.mediaType || "application/vnd.oci.image.manifest.v1+json";
    return { bytes, contentType, digest, parsed };
  }

  async hasManifest(digest) {
    const res = await this.fetchRegistry(
      "HEAD",
      `/v2/${this.repository}/manifests/${encodeURIComponent(digest)}`,
      { headers: { Accept: MANIFEST_ACCEPT } },
    );
    if (res.status === 404) return false;
    if (res.status === 200) {
      const headerDigest = res.headers.get("docker-content-digest");
      if (headerDigest && headerDigest !== digest) return false;
      return true;
    }
    throw new Error(`HEAD manifest ${this.image}@${digest} failed (${res.status})`);
  }

  async putManifest(refOrTag, bytes, contentType) {
    const res = await this.fetchRegistry(
      "PUT",
      `/v2/${this.repository}/manifests/${encodeURIComponent(refOrTag)}`,
      {
        headers: {
          "Content-Type": contentType,
          "Content-Length": `${bytes.byteLength}`,
        },
        body: bytes,
      },
    );
    if (res.status !== 200 && res.status !== 201) {
      throw new Error(`PUT manifest ${this.image}:${refOrTag} failed (${res.status}): ${await res.text()}`);
    }
  }

  async hasBlob(digest) {
    const res = await this.fetchRegistry("HEAD", `/v2/${this.repository}/blobs/${encodeURIComponent(digest)}`);
    if (res.status === 404) return false;
    if (res.status === 200) return true;
    throw new Error(`HEAD blob ${this.image}@${digest} failed (${res.status})`);
  }

  async downloadBlob(descriptor) {
    const { digest, size, data } = descriptor;
    if (!SHA256_DIGEST.test(digest)) {
      throw new Error(`Invalid blob digest: ${digest}`);
    }
    if (typeof data === "string" && data.length > 0) {
      const decoded = new Uint8Array(Buffer.from(data, "base64"));
      if (sha256Digest(decoded) === digest && (typeof size !== "number" || decoded.byteLength === size)) {
        return decoded;
      }
    }
    const res = await this.fetchRegistry(
      "GET",
      `/v2/${this.repository}/blobs/${encodeURIComponent(digest)}`,
      { isTransfer: true },
    );
    if (!res.ok) {
      throw new Error(`GET blob ${this.image}@${digest} failed (${res.status}): ${await res.text()}`);
    }
    const bytes = new Uint8Array(await res.arrayBuffer());
    if (typeof size === "number" && size >= 0 && bytes.byteLength !== size) {
      throw new Error(`Blob size mismatch for ${digest}: expected ${size}, got ${bytes.byteLength}`);
    }
    const actualDigest = sha256Digest(bytes);
    if (actualDigest !== digest) {
      throw new Error(`Blob SHA-256 mismatch for ${digest}: got ${actualDigest}`);
    }
    return bytes;
  }

  async uploadBlob(digest, bytes) {
    const startRes = await this.fetchRegistry("POST", `/v2/${this.repository}/blobs/uploads/`, {
      headers: { "Content-Length": "0" },
    });
    if (startRes.status !== 202 && startRes.status !== 201) {
      throw new Error(`POST blob upload start for ${digest} failed (${startRes.status}): ${await startRes.text()}`);
    }
    if (startRes.status === 201) return;

    const location = startRes.headers.get("location");
    if (!location) {
      throw new Error(`POST blob upload start for ${digest} returned no Location header`);
    }
    const uploadUrl = new URL(location, this.baseUrl);
    this.assertAllowedProtocol(uploadUrl);
    uploadUrl.searchParams.set("digest", digest);

    const putRes = await this.fetchRegistry("PUT", uploadUrl.toString(), {
      headers: {
        "Content-Type": "application/octet-stream",
        "Content-Length": `${bytes.byteLength}`,
      },
      body: bytes,
      isTransfer: true,
    });
    if (putRes.status !== 201 && putRes.status !== 200) {
      throw new Error(`PUT blob ${digest} failed (${putRes.status}): ${await putRes.text()}`);
    }
  }
}

function isAttestationOrSubjectDescriptor(descriptor) {
  return (
    descriptor?.annotations?.["vnd.docker.reference.type"] === "attestation-manifest" ||
    Boolean(descriptor?.subject)
  );
}

function isForeignLayer(descriptor) {
  return typeof descriptor?.mediaType === "string" && descriptor.mediaType.includes(".foreign.");
}

/**
 * Mirrors an OCI multi-arch index (or single manifest) from `sourceImage` at
 * `sourceDigest` to `destImage` and publishes all requested `tags` (`latest`
 * strictly last).
 */
export async function mirrorServerImage(args, options = {}) {
  const orderedTags = orderImageTags(args.tags);
  const src = options.sourceClient ?? new OciRegistryClient({
    image: args.sourceImage,
    username: args.sourceUsername,
    password: args.sourcePassword,
    scheme: options.sourceScheme || "https",
    allowInsecureHttp: Boolean(options.allowInsecureHttp),
    fetchImpl: options.fetchImpl ?? fetch,
    transferTimeoutMs: args.transferTimeoutMs,
  });
  const dest = options.destClient ?? new OciRegistryClient({
    image: args.destImage,
    username: args.destUsername,
    password: args.token,
    scheme: options.destScheme || "https",
    allowInsecureHttp: Boolean(options.allowInsecureHttp),
    fetchImpl: options.fetchImpl ?? fetch,
    transferTimeoutMs: args.transferTimeoutMs,
  });

  const heartbeat = setInterval(() => {
    console.log("CNB server image mirror still running...");
  }, 60_000);
  heartbeat.unref?.();

  const stats = {
    digest: "",
    tags: orderedTags,
    blobsUploaded: 0,
    blobsSkipped: 0,
    manifestsUploaded: 0,
    manifestsSkipped: 0,
  };
  const verifiedBlobsOnDest = new Set();
  const visitedManifests = new Set();

  async function ensureBlob(descriptor) {
    if (!descriptor || isForeignLayer(descriptor)) return;
    const { digest, size } = descriptor;
    if (verifiedBlobsOnDest.has(digest)) return;
    const exists = await withRetry(`check blob ${digest.slice(0, 19)}`, () => dest.hasBlob(digest), options.retryOptions);
    if (exists) {
      verifiedBlobsOnDest.add(digest);
      stats.blobsSkipped += 1;
      return;
    }
    const mb = typeof size === "number" ? ` (${(size / (1024 * 1024)).toFixed(2)} MiB)` : "";
    await withRetry(
      `mirror blob ${digest.slice(0, 19)}${mb}`,
      async () => {
        const bytes = await src.downloadBlob(descriptor);
        await dest.uploadBlob(digest, bytes);
      },
      options.retryOptions,
    );
    verifiedBlobsOnDest.add(digest);
    stats.blobsUploaded += 1;
    console.log(`Mirrored blob ${digest.slice(0, 19)}${mb}`);
  }

  async function mirrorNode(manifestObj, isRoot) {
    if (!isRoot && visitedManifests.has(manifestObj.digest)) return;
    visitedManifests.add(manifestObj.digest);

    const { parsed } = manifestObj;
    if (Array.isArray(parsed.manifests)) {
      if (parsed.manifests.length === 0) {
        throw new Error(`OCI index ${manifestObj.digest} contains no child manifests`);
      }
      // Mirror primary platform manifests before attestation / subject-bearing
      // manifests so strict OCI 1.1 registries (Harbor) always find `subject`.
      const primary = parsed.manifests.filter((item) => !isAttestationOrSubjectDescriptor(item));
      const secondary = parsed.manifests.filter((item) => isAttestationOrSubjectDescriptor(item));

      for (const descriptor of [...primary, ...secondary]) {
        if (!SHA256_DIGEST.test(descriptor.digest)) {
          throw new Error(`Invalid child manifest digest: ${descriptor.digest}`);
        }
        const child = await withRetry(
          `fetch child manifest ${descriptor.digest.slice(0, 19)}`,
          () => src.getManifest(descriptor.digest, descriptor.digest),
          options.retryOptions,
        );
        await mirrorNode(child, false);
      }

      if (!isRoot) {
        const exists = await dest.hasManifest(manifestObj.digest);
        if (exists) {
          stats.manifestsSkipped += 1;
        } else {
          await withRetry(
            `put nested index ${manifestObj.digest.slice(0, 19)}`,
            () => dest.putManifest(manifestObj.digest, manifestObj.bytes, manifestObj.contentType),
            options.retryOptions,
          );
          stats.manifestsUploaded += 1;
        }
      }
      return;
    }

    if (parsed.config && Array.isArray(parsed.layers)) {
      if (!isRoot && (await dest.hasManifest(manifestObj.digest))) {
        stats.manifestsSkipped += 1;
        console.log(`Child manifest ${manifestObj.digest.slice(0, 19)} already present on CNB; skipping.`);
        return;
      }
      const uniqueBlobs = new Map();
      for (const blob of [parsed.config, ...parsed.layers]) {
        if (blob?.digest && !uniqueBlobs.has(blob.digest)) {
          uniqueBlobs.set(blob.digest, blob);
        }
      }
      await mapWithConcurrency([...uniqueBlobs.values()], args.concurrency, ensureBlob);
      if (!isRoot) {
        await withRetry(
          `put child manifest ${manifestObj.digest.slice(0, 19)}`,
          () => dest.putManifest(manifestObj.digest, manifestObj.bytes, manifestObj.contentType),
          options.retryOptions,
        );
        stats.manifestsUploaded += 1;
      }
      return;
    }

    throw new Error(`Unsupported OCI manifest schema (${manifestObj.contentType}) at ${manifestObj.digest}`);
  }

  try {
    const root = await withRetry(
      `fetch root manifest ${args.sourceDigest.slice(0, 19)}`,
      () => src.getManifest(args.sourceDigest, args.sourceDigest),
      options.retryOptions,
    );
    stats.digest = root.digest;
    console.log(
      `Mirroring ${args.sourceImage}@${root.digest} -> ${args.destImage} (${orderedTags.join(", ")})`,
    );

    await mirrorNode(root, true);

    for (const tag of orderedTags) {
      await withRetry(
        `push tag :${tag}`,
        () => dest.putManifest(tag, root.bytes, root.contentType),
        options.retryOptions,
      );
      console.log(`Published ${args.destImage}:${tag}`);
    }

    const verifyTag = orderedTags[orderedTags.length - 1];
    await withRetry(
      `verify tag :${verifyTag}`,
      () => dest.getManifest(verifyTag, root.digest),
      options.retryOptions,
    );
    console.log(
      `CNB mirror complete (${args.destImage}:${verifyTag} == ${root.digest}; ` +
        `blobs uploaded=${stats.blobsUploaded}, skipped=${stats.blobsSkipped}; ` +
        `manifests uploaded=${stats.manifestsUploaded}, skipped=${stats.manifestsSkipped}).`,
    );
    return stats;
  } finally {
    clearInterval(heartbeat);
  }
}

export async function resolveRemoteManifestDigest(args, options = {}) {
  const src = options.sourceClient ?? new OciRegistryClient({
    image: args.sourceImage,
    username: args.sourceUsername,
    password: args.sourcePassword,
    scheme: options.sourceScheme || "https",
    allowInsecureHttp: Boolean(options.allowInsecureHttp),
    fetchImpl: options.fetchImpl ?? fetch,
  });
  const manifest = await withRetry(
    `resolve ${args.sourceImage}:${args.ref}`,
    () => src.getManifest(args.ref),
    options.retryOptions,
  );
  return manifest.digest;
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

export async function triggerCnbServerImageBuild(args, options = {}) {
  const client = options.client ?? new CnbClient({
    apiBase: args.apiBase,
    repository: args.repository,
    token: args.token,
    fetchImpl: options.fetchImpl ?? fetch,
  });
  const orderedTags = orderImageTags(args.tags);
  const pollIntervalMs = options.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS;
  const timeoutMs = options.timeoutMs ?? DEFAULT_IMAGE_BUILD_TIMEOUT_MS;
  const buildAttempts = options.buildAttempts ?? DEFAULT_BUILD_ATTEMPTS;
  const retryDelayMs = options.retryDelayMs ?? DEFAULT_BUILD_RETRY_DELAY_MS;

  const env = {
    MAILX_SOURCE_IMAGE: args.sourceImage,
    MAILX_SOURCE_DIGEST: args.sourceDigest,
    MAILX_DEST_IMAGE: args.destImage,
    MAILX_IMAGE_TAGS: orderedTags.join(","),
  };

  for (let attempt = 1; attempt <= buildAttempts; attempt++) {
    const started = await client.startBuild({
      branch: args.triggerBranch,
      event: args.triggerEvent,
      title: `Mirror server image (${orderedTags.join(", ")})`,
      env,
    });
    if (!started?.success || !started?.sn) {
      throw new Error(`CNB server image build did not start: ${JSON.stringify(started)}`);
    }
    console.log(
      `CNB server image mirror build started: sn=${started.sn}${attempt > 1 ? ` (attempt ${attempt}/${buildAttempts})` : ""}`,
    );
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
      if (
        status === "error" ||
        status === "failed" ||
        status === "fail" ||
        status === "cancel" ||
        status === "cancelled" ||
        status === "timeout"
      ) {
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

if (import.meta.main || (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)) {
  try {
    const args = parseArgs(process.argv.slice(2));
    if (args.resolveDigest) {
      const digest = await resolveRemoteManifestDigest(args);
      console.log(digest);
    } else if (args.triggerBuild) {
      await triggerCnbServerImageBuild(args);
    } else {
      await mirrorServerImage(args);
    }
  } catch (error) {
    console.error(error?.message || error);
    process.exit(1);
  }
}
