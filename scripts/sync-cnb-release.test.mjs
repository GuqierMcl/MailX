import { afterEach, describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  DEFAULT_REPOSITORY,
  cnbDownloadBaseUrl,
  decodeReleasePayload,
  encodeReleasePayload,
  parseArgs,
  rewriteManifestForCnb,
  syncReleaseToCnb,
  triggerCnbMirrorBuild,
  updateAndVerifyChecksums,
  withdrawReleaseOnCnb,
} from "./sync-cnb-release.mjs";

const sha256 = (text) => createHash("sha256").update(text).digest("hex");

function sampleManifest(version = "0.7.1") {
  const base = `https://github.com/GuqierMcl/MailX/releases/download/v${version}`;
  return {
    version,
    notes: "### 🚀 Feature\n\n- Example / 示例 ([#1](https://github.com/GuqierMcl/MailX/pull/1))",
    pub_date: "2026-12-06T14:59:00Z",
    platforms: {
      "darwin-aarch64": {
        signature: "sig-darwin-arm64",
        url: `${base}/MailX_${version}_macos-arm64.app.tar.gz`,
      },
      "windows-x86_64": {
        signature: "sig-windows-x64",
        url: `${base}/MailX_${version}_windows-x64-setup.exe`,
      },
      "linux-x86_64": {
        signature: "sig-linux-x64",
        url: `${base}/MailX_${version}_linux-x64.AppImage`,
      },
    },
  };
}

function createFakeCnbServer({
  initialReleases = {},
  failFirstUploadFor = new Set(),
  buildStatuses = ["pending", "running", "success"],
  rejectBuildStartStatus = 0,
} = {}) {
  const releasesByTag = new Map();
  const releasesById = new Map();
  let nextId = 100;
  let buildPollIndex = 0;
  for (const [tag, data] of Object.entries(initialReleases)) {
    const record = {
      id: data.id ?? `${nextId++}`,
      tag_name: tag,
      name: data.name ?? tag,
      body: data.body ?? "",
      prerelease: Boolean(data.prerelease),
      make_latest: data.make_latest ?? "false",
      assets: [...(data.assets ?? [])],
    };
    releasesByTag.set(tag, record);
    releasesById.set(record.id, record);
  }

  const events = [];
  const uploadedBodies = new Map();
  const pendingUploads = new Map();
  const failedOnce = new Set();

  const server = Bun.serve({
    port: 0,
    async fetch(request) {
      const url = new URL(request.url);
      const { pathname } = url;

      if (pathname.startsWith("/upload/")) {
        const token = pathname.slice("/upload/".length);
        const pending = pendingUploads.get(token);
        if (!pending) return new Response("unknown upload token", { status: 404 });
        const body = await request.text();
        if (failFirstUploadFor.has(pending.assetName) && !failedOnce.has(pending.assetName)) {
          failedOnce.add(pending.assetName);
          events.push({ type: "upload_failed", assetName: pending.assetName });
          return new Response("transient error", { status: 502 });
        }
        pending.body = body;
        events.push({ type: "upload_put", assetName: pending.assetName, size: body.length });
        return new Response("", { status: 200 });
      }

      if (pathname.startsWith("/verify/")) {
        expect(request.headers.get("authorization")).toBe("Bearer secret-token");
        const token = pathname.slice("/verify/".length);
        const pending = pendingUploads.get(token);
        if (!pending) return new Response("unknown verify token", { status: 404 });
        const release = releasesById.get(pending.releaseId);
        release.assets = release.assets.filter((asset) => asset.name !== pending.assetName);
        release.assets.push({ name: pending.assetName });
        uploadedBodies.set(`${release.tag_name}:${pending.assetName}`, pending.body);
        events.push({ type: "upload_verify", tag: release.tag_name, assetName: pending.assetName, overwrite: pending.overwrite });
        return new Response("", { status: 200 });
      }

      expect(request.headers.get("accept")).toBe("application/vnd.cnb.api+json");
      expect(request.headers.get("authorization")).toBe("Bearer secret-token");

      const tagMatch = /^\/NIEEX\/MailX\/-\/releases\/tags\/(.+)$/.exec(pathname);
      if (tagMatch && request.method === "GET") {
        const tag = decodeURIComponent(tagMatch[1]);
        const found = releasesByTag.get(tag);
        if (!found) return new Response("not found", { status: 404 });
        return Response.json(found);
      }

      if (pathname === "/NIEEX/MailX/-/releases" && request.method === "POST") {
        const payload = await request.json();
        events.push({ type: "create_release", payload });
        const record = {
          id: `${nextId++}`,
          tag_name: payload.tag_name,
          name: payload.name,
          body: payload.body,
          prerelease: Boolean(payload.prerelease),
          make_latest: payload.make_latest ?? "false",
          assets: [],
        };
        releasesByTag.set(record.tag_name, record);
        releasesById.set(record.id, record);
        return Response.json(record, { status: 201 });
      }

      const patchMatch = /^\/NIEEX\/MailX\/-\/releases\/([^/]+)$/.exec(pathname);
      if (patchMatch && request.method === "PATCH") {
        const release = releasesById.get(patchMatch[1]);
        if (!release) return new Response("not found", { status: 404 });
        const payload = await request.json();
        events.push({ type: "patch_release", tag: release.tag_name, payload });
        if (payload.name !== undefined) release.name = payload.name;
        if (payload.body !== undefined) release.body = payload.body;
        if (payload.prerelease !== undefined) release.prerelease = Boolean(payload.prerelease);
        if (payload.make_latest !== undefined) release.make_latest = payload.make_latest;
        return new Response("", { status: 200 });
      }

      const uploadUrlMatch = /^\/NIEEX\/MailX\/-\/releases\/([^/]+)\/asset-upload-url$/.exec(pathname);
      if (uploadUrlMatch && request.method === "POST") {
        const releaseId = uploadUrlMatch[1];
        const payload = await request.json();
        const token = `${releaseId}-${encodeURIComponent(payload.asset_name)}-${events.length}`;
        pendingUploads.set(token, {
          releaseId,
          assetName: payload.asset_name,
          overwrite: Boolean(payload.overwrite),
          body: "",
        });
        events.push({ type: "asset_upload_url", assetName: payload.asset_name, overwrite: Boolean(payload.overwrite) });
        const origin = `http://127.0.0.1:${server.port}`;
        return Response.json({
          upload_url: `${origin}/upload/${token}`,
          verify_url: encodeURIComponent(`${origin}/verify/${token}`),
        });
      }

      if (pathname === "/NIEEX/MailX/-/build/start" && request.method === "POST") {
        const payload = await request.json();
        events.push({ type: "build_start", payload });
        if (rejectBuildStartStatus) {
          return new Response("forbidden", { status: rejectBuildStartStatus });
        }
        return Response.json({
          sn: "cnb-sn-001",
          success: true,
          buildLogUrl: "https://cnb.cool/NIEEX/MailX/-/build/logs/cnb-sn-001",
        });
      }

      if (pathname === "/NIEEX/MailX/-/build/status/cnb-sn-001" && request.method === "GET") {
        const status = buildStatuses[Math.min(buildPollIndex++, buildStatuses.length - 1)];
        events.push({ type: "build_status", status });
        return Response.json({
          status,
          pipelinesStatus: {
            "cnb-sn-001-001": {
              id: "cnb-sn-001-001",
              status,
              stages: [{ id: "stage-0", name: "Mirror GitHub release to CNB", status }],
            },
          },
        });
      }

      if (pathname === "/NIEEX/MailX/-/build/logs/stage/cnb-sn-001/cnb-sn-001-001/stage-0" && request.method === "GET") {
        events.push({ type: "build_stage_log", stageId: "stage-0" });
        return Response.json({
          id: "stage-0",
          name: "Mirror GitHub release to CNB",
          status: buildStatuses.at(-1),
          content: ["line 1 from CNB", "line 2 from CNB"],
          error: buildStatuses.at(-1) === "error" ? "boom" : "",
        });
      }

      return new Response(`unexpected ${request.method} ${pathname}`, { status: 400 });
    },
  });

  return {
    baseUrl: `http://127.0.0.1:${server.port}`,
    events,
    releasesByTag,
    uploadedBodies,
    stop: () => server.stop(true),
  };
}

describe("rewriteManifestForCnb", () => {
  test("rewrites every platform URL to CNB while preserving signatures and metadata", () => {
    const manifest = sampleManifest("0.7.1");
    const rewritten = rewriteManifestForCnb(manifest, {
      webBase: "https://cnb.cool",
      repository: DEFAULT_REPOSITORY,
      tag: "v0.7.1",
      presentFiles: [
        "MailX_0.7.1_macos-arm64.app.tar.gz",
        "MailX_0.7.1_windows-x64-setup.exe",
        "MailX_0.7.1_linux-x64.AppImage",
      ],
    });
    expect(rewritten.version).toBe("0.7.1");
    expect(rewritten.notes).toBe(manifest.notes);
    expect(rewritten.pub_date).toBe(manifest.pub_date);
    expect(rewritten.platforms["darwin-aarch64"]).toEqual({
      signature: "sig-darwin-arm64",
      url: "https://cnb.cool/NIEEX/MailX/-/releases/download/v0.7.1/MailX_0.7.1_macos-arm64.app.tar.gz",
    });
    expect(rewritten.platforms["windows-x86_64"].url).toBe(
      `${cnbDownloadBaseUrl("https://cnb.cool", "NIEEX/MailX", "v0.7.1")}/MailX_0.7.1_windows-x64-setup.exe`,
    );
  });

  test("rejects when a manifest references a missing local asset", () => {
    expect(() =>
      rewriteManifestForCnb(sampleManifest("0.7.1"), {
        webBase: "https://cnb.cool",
        repository: DEFAULT_REPOSITORY,
        tag: "v0.7.1",
        presentFiles: ["MailX_0.7.1_macos-arm64.app.tar.gz"],
      }),
    ).toThrow(/missing asset/);
  });

  test("rejects non-https platform URLs", () => {
    const manifest = sampleManifest("0.7.1");
    manifest.platforms["linux-x86_64"].url = "http://example.com/MailX_0.7.1_linux-x64.AppImage";
    expect(() =>
      rewriteManifestForCnb(manifest, {
        webBase: "https://cnb.cool",
        repository: DEFAULT_REPOSITORY,
        tag: "v0.7.1",
        presentFiles: [
          "MailX_0.7.1_macos-arm64.app.tar.gz",
          "MailX_0.7.1_windows-x64-setup.exe",
          "MailX_0.7.1_linux-x64.AppImage",
        ],
      }),
    ).toThrow(/must use https/);
  });
});

describe("updateAndVerifyChecksums", () => {
  let directory;
  afterEach(() => directory && rmSync(directory, { recursive: true, force: true }));

  test("verifies binary checksums and updates only the latest.json entry", () => {
    directory = mkdtempSync(join(tmpdir(), "mailx-cnb-sums-"));
    writeFileSync(join(directory, "app.dmg"), "dmg-bytes");
    writeFileSync(join(directory, "latest.json"), "new-manifest");

    const original = [
      `${sha256("dmg-bytes")}  app.dmg`,
      `${sha256("old-manifest")}  latest.json`,
      "",
    ].join("\n");
    const newManifestHash = sha256("new-manifest");
    const updated = updateAndVerifyChecksums(original, directory, newManifestHash);
    expect(updated).toBe([
      `${sha256("dmg-bytes")}  app.dmg`,
      `${newManifestHash}  latest.json`,
      "",
    ].join("\n"));
  });

  test("throws on checksum mismatch for downloaded binaries", () => {
    directory = mkdtempSync(join(tmpdir(), "mailx-cnb-sums-"));
    writeFileSync(join(directory, "app.dmg"), "corrupted-bytes");
    const original = `${sha256("expected-bytes")}  app.dmg\n`;
    expect(() => updateAndVerifyChecksums(original, directory, null)).toThrow(/SHA-256 mismatch/);
  });
});

describe("syncReleaseToCnb end-to-end", () => {
  let directory;
  let server;
  afterEach(() => {
    if (server) {
      server.stop();
      server = null;
    }
    if (directory) {
      rmSync(directory, { recursive: true, force: true });
      directory = null;
    }
  });

  function writeFixtureRelease(version, releaseMeta) {
    directory = mkdtempSync(join(tmpdir(), "mailx-cnb-e2e-"));
    const assetsDir = join(directory, "assets");
    const files = {
      [`MailX_${version}_macos-arm64.app.tar.gz`]: "A".repeat(400),
      [`MailX_${version}_windows-x64-setup.exe`]: "B".repeat(200),
      [`MailX_${version}_linux-x64.AppImage`]: "C".repeat(300),
      [`MailX_${version}_macos-arm64.dmg`]: "D".repeat(500),
    };
    const manifestJson = `${JSON.stringify(sampleManifest(version), null, 2)}\n`;
    const checksumLines = [
      ...Object.entries(files).map(([name, content]) => `${sha256(content)}  ${name}`),
      `${sha256(manifestJson)}  latest.json`,
    ];

    mkdirSync(assetsDir, { recursive: true });
    for (const [name, content] of Object.entries(files)) {
      writeFileSync(join(assetsDir, name), content);
    }
    writeFileSync(join(assetsDir, "latest.json"), manifestJson);
    writeFileSync(join(assetsDir, "SHA256SUMS.txt"), `${checksumLines.join("\n")}\n`);

    const releasePath = join(directory, "release.json");
    writeFileSync(
      releasePath,
      JSON.stringify({
        tagName: `v${version}`,
        name: `MailX ${version}`,
        body: "Release notes",
        targetCommitish: "main",
        isDraft: false,
        isPrerelease: false,
        ...releaseMeta,
      }),
    );
    return { assetsDir, releasePath };
  }

  test("uploads primary assets largest-first, then SHA256SUMS.txt, then latest.json, and marks latest last", async () => {
    server = createFakeCnbServer({ failFirstUploadFor: new Set(["MailX_0.7.1_windows-x64-setup.exe"]) });
    const { assetsDir, releasePath } = writeFixtureRelease("0.7.1");

    const args = parseArgs(
      ["--github-release", releasePath, "--assets-dir", assetsDir, "--make-latest"],
      {
        CNB_TOKEN: "secret-token",
        CNB_API_BASE: server.baseUrl,
        CNB_UPLOAD_CONCURRENCY: "1",
      },
    );
    await syncReleaseToCnb(args, { retryOptions: { maxAttempts: 2, retryDelayMs: () => 1 } });

    // Create release must NOT set make_latest prematurely.
    const createEvent = server.events.find((event) => event.type === "create_release");
    expect(createEvent.payload.make_latest).toBeUndefined();

    // Verify upload order: largest primary assets -> SHA256SUMS.txt -> latest.json -> mark latest.
    const verifiedOrder = server.events
      .filter((event) => event.type === "upload_verify")
      .map((event) => event.assetName);
    expect(verifiedOrder).toEqual([
      "MailX_0.7.1_macos-arm64.dmg",
      "MailX_0.7.1_macos-arm64.app.tar.gz",
      "MailX_0.7.1_linux-x64.AppImage",
      "MailX_0.7.1_windows-x64-setup.exe",
      "SHA256SUMS.txt",
      "latest.json",
    ]);

    const lastEvent = server.events.at(-1);
    expect(lastEvent).toEqual({
      type: "patch_release",
      tag: "v0.7.1",
      payload: { make_latest: "true" },
    });

    // Uploaded latest.json points to CNB and matches uploaded SHA256SUMS.txt.
    const uploadedManifest = server.uploadedBodies.get("v0.7.1:latest.json");
    const parsedManifest = JSON.parse(uploadedManifest);
    expect(parsedManifest.platforms["darwin-aarch64"].url).toBe(
      "https://cnb.cool/NIEEX/MailX/-/releases/download/v0.7.1/MailX_0.7.1_macos-arm64.app.tar.gz",
    );
    const uploadedSums = server.uploadedBodies.get("v0.7.1:SHA256SUMS.txt");
    expect(uploadedSums).toContain(`${sha256(uploadedManifest)}  latest.json`);
  });

  test("skips already-mirrored binaries on rerun while refreshing checksums and latest.json", async () => {
    server = createFakeCnbServer({
      initialReleases: {
        "v0.7.1": {
          assets: [
            { name: "MailX_0.7.1_macos-arm64.dmg" },
            { name: "MailX_0.7.1_macos-arm64.app.tar.gz" },
            { name: "latest.json" },
            { name: "SHA256SUMS.txt" },
          ],
        },
      },
    });
    const { assetsDir, releasePath } = writeFixtureRelease("0.7.1");
    const args = parseArgs(["--github-release", releasePath, "--assets-dir", assetsDir], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
      CNB_UPLOAD_CONCURRENCY: "1",
    });

    await syncReleaseToCnb(args);

    const uploaded = server.events
      .filter((event) => event.type === "upload_verify")
      .map((event) => ({ name: event.assetName, overwrite: event.overwrite }));
    expect(uploaded).toEqual([
      { name: "MailX_0.7.1_linux-x64.AppImage", overwrite: false },
      { name: "MailX_0.7.1_windows-x64-setup.exe", overwrite: false },
      { name: "SHA256SUMS.txt", overwrite: true },
      { name: "latest.json", overwrite: true },
    ]);
  });

  test("refuses draft releases and refuses marking prereleases as latest", async () => {
    const draft = writeFixtureRelease("0.8.0-rc.1", { isDraft: true });
    const draftArgs = parseArgs(["--github-release", draft.releasePath, "--assets-dir", draft.assetsDir], {
      CNB_TOKEN: "secret-token",
    });
    await expect(syncReleaseToCnb(draftArgs)).rejects.toThrow(/draft release/);

    rmSync(directory, { recursive: true, force: true });
    const pre = writeFixtureRelease("0.8.0-rc.1", { isPrerelease: true });
    const preArgs = parseArgs(
      ["--github-release", pre.releasePath, "--assets-dir", pre.assetsDir, "--make-latest"],
      { CNB_TOKEN: "secret-token" },
    );
    await expect(syncReleaseToCnb(preArgs)).rejects.toThrow(/prerelease/);
  });

  test("restores the previous release as CNB latest when a bad release is demoted to prerelease", async () => {
    server = createFakeCnbServer({
      initialReleases: {
        "v0.7.0": { id: "10", prerelease: false, make_latest: "false" },
        "v0.7.1": { id: "11", prerelease: false, make_latest: "true" },
      },
    });
    const { assetsDir, releasePath } = writeFixtureRelease("0.7.1", { isPrerelease: true });
    const args = parseArgs(
      ["--github-release", releasePath, "--assets-dir", assetsDir, "--promote-latest-tag", "v0.7.0"],
      {
        CNB_TOKEN: "secret-token",
        CNB_API_BASE: server.baseUrl,
        CNB_UPLOAD_CONCURRENCY: "2",
      },
    );

    await syncReleaseToCnb(args);

    expect(server.releasesByTag.get("v0.7.1").prerelease).toBe(true);
    expect(server.releasesByTag.get("v0.7.0").make_latest).toBe("true");
    expect(readFileSync(join(assetsDir, "latest.json"), "utf8")).toContain("https://cnb.cool/NIEEX/MailX");
  });

  test("remote pull mode downloads only missing binaries plus checksums and manifest", async () => {
    const version = "0.7.1";
    const files = {
      [`MailX_${version}_macos-arm64.app.tar.gz`]: "A".repeat(400),
      [`MailX_${version}_windows-x64-setup.exe`]: "B".repeat(200),
      [`MailX_${version}_linux-x64.AppImage`]: "C".repeat(300),
    };
    const manifestJson = `${JSON.stringify(sampleManifest(version), null, 2)}\n`;
    const checksumsText = `${[
      ...Object.entries(files).map(([name, content]) => `${sha256(content)}  ${name}`),
      `${sha256(manifestJson)}  latest.json`,
    ].join("\n")}\n`;
    const allRemoteFiles = {
      ...files,
      "latest.json": manifestJson,
      "SHA256SUMS.txt": checksumsText,
    };

    const downloadedNames = [];
    const ghServer = Bun.serve({
      port: 0,
      fetch(request) {
        const { pathname } = new URL(request.url);
        if (pathname === "/repos/GuqierMcl/MailX/releases/tags/v0.7.1") {
          const origin = `http://127.0.0.1:${ghServer.port}`;
          return Response.json({
            tag_name: "v0.7.1",
            name: "MailX 0.7.1",
            body: "Notes",
            target_commitish: "main",
            draft: false,
            prerelease: false,
            assets: Object.entries(allRemoteFiles).map(([name, content]) => ({
              name,
              size: Buffer.byteLength(content),
              browser_download_url: `${origin}/dl/${encodeURIComponent(name)}`,
            })),
          });
        }
        if (pathname.startsWith("/dl/")) {
          const name = decodeURIComponent(pathname.slice("/dl/".length));
          downloadedNames.push(name);
          return new Response(allRemoteFiles[name], { status: 200 });
        }
        return new Response("not found", { status: 404 });
      },
    });

    try {
      server = createFakeCnbServer({
        initialReleases: {
          "v0.7.1": {
            assets: [{ name: "MailX_0.7.1_macos-arm64.app.tar.gz" }],
          },
        },
      });
      const args = parseArgs(["--github-repo", "GuqierMcl/MailX", "--tag", "v0.7.1", "--make-latest"], {
        CNB_TOKEN: "secret-token",
        CNB_API_BASE: server.baseUrl,
        GITHUB_API_BASE: `http://127.0.0.1:${ghServer.port}`,
        CNB_UPLOAD_CONCURRENCY: "2",
        CNB_DOWNLOAD_CONCURRENCY: "2",
      });

      await syncReleaseToCnb(args);

      // Already-mirrored macOS archive was neither re-downloaded nor re-uploaded.
      expect(downloadedNames).not.toContain("MailX_0.7.1_macos-arm64.app.tar.gz");
      expect(downloadedNames.sort()).toEqual([
        "MailX_0.7.1_linux-x64.AppImage",
        "MailX_0.7.1_windows-x64-setup.exe",
        "SHA256SUMS.txt",
        "latest.json",
      ]);
      expect(server.releasesByTag.get("v0.7.1").make_latest).toBe("true");
      const uploadedManifest = JSON.parse(server.uploadedBodies.get("v0.7.1:latest.json"));
      expect(uploadedManifest.platforms["darwin-aarch64"].url).toBe(
        "https://cnb.cool/NIEEX/MailX/-/releases/download/v0.7.1/MailX_0.7.1_macos-arm64.app.tar.gz",
      );
      // Also verify MAILX_RELEASE_B64 handoff mode (zero api.github.com calls).
      const payloadB64 = encodeReleasePayload({
        tagName: "v0.7.1",
        name: "MailX 0.7.1",
        body: "Notes",
        targetCommitish: "main",
        isDraft: false,
        isPrerelease: false,
        assets: Object.entries(allRemoteFiles).map(([name, content]) => ({
          name,
          size: Buffer.byteLength(content),
          url: `http://127.0.0.1:${ghServer.port}/dl/${encodeURIComponent(name)}`,
        })),
      });
      expect(decodeReleasePayload(payloadB64).tagName).toBe("v0.7.1");

      server.stop();
      server = createFakeCnbServer();
      const handoffArgs = parseArgs(["--from-env"], {
        CNB_TOKEN: "secret-token",
        CNB_API_BASE: server.baseUrl,
        GITHUB_API_BASE: "http://127.0.0.1:1", // unreachable on purpose: must not call api.github.com
        MAILX_TAG: "v0.7.1",
        MAILX_MAKE_LATEST: "true",
        MAILX_RELEASE_B64: payloadB64,
      });
      await syncReleaseToCnb(handoffArgs);
      expect(server.releasesByTag.get("v0.7.1").make_latest).toBe("true");
    } finally {
      ghServer.stop(true);
    }
  });
});

describe("triggerCnbMirrorBuild", () => {
  let server;
  afterEach(() => {
    if (server) {
      server.stop();
      server = null;
    }
  });

  test("triggers CNB build with env variables and polls until success", async () => {
    server = createFakeCnbServer({ buildStatuses: ["pending", "running", "success"] });
    const args = parseArgs(["--trigger-build", "--tag", "v0.7.1", "--make-latest"], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
    });
    const result = await triggerCnbMirrorBuild(args, { pollIntervalMs: 1, timeoutMs: 5000 });
    expect(result.status).toBe("success");
    expect(result.sn).toBe("cnb-sn-001");
    expect(server.events.some((event) => event.type === "build_stage_log")).toBe(true);

    const envParsed = parseArgs(["--from-env"], {
      CNB_TOKEN: "secret-token",
      MAILX_TAG: "v0.7.1",
      MAILX_MAKE_LATEST: "true",
      MAILX_OVERWRITE: "false",
    });
    expect(envParsed.githubRepo).toBe("GuqierMcl/MailX");
    expect(envParsed.tag).toBe("v0.7.1");
    expect(envParsed.makeLatest).toBe(true);
    expect(envParsed.overwrite).toBe(false);

    const startEvent = server.events.find((event) => event.type === "build_start");
    expect(startEvent.payload).toEqual({
      branch: "main",
      event: "api_trigger_mirror_release",
      title: "Mirror release v0.7.1",
      sync: "false",
      env: {
        MAILX_TAG: "v0.7.1",
        MAILX_MAKE_LATEST: "true",
        MAILX_PROMOTE_LATEST_TAG: "",
        MAILX_OVERWRITE: "false",
      },
    });
  });

  test("reports build failure and includes permission hint on 403", async () => {
    server = createFakeCnbServer({ buildStatuses: ["running", "error"] });
    const args = parseArgs(["--trigger-build", "--tag", "v0.7.1"], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
    });
    await expect(triggerCnbMirrorBuild(args, { pollIntervalMs: 1, timeoutMs: 5000, retryDelayMs: 1 })).rejects.toThrow(
      /ended with status "error"/,
    );

    server.stop();
    server = createFakeCnbServer({ rejectBuildStartStatus: 403 });
    const forbiddenArgs = parseArgs(["--trigger-build", "--tag", "v0.7.1"], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
    });
    await expect(triggerCnbMirrorBuild(forbiddenArgs, { pollIntervalMs: 1 })).rejects.toThrow(
      /repo-cnb-trigger:rw/,
    );
  });

  test("retries a build that ended in failure and succeeds", async () => {
    server = createFakeCnbServer({ buildStatuses: ["error", "success"] });
    const args = parseArgs(["--trigger-build", "--tag", "v0.7.2"], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
    });
    const result = await triggerCnbMirrorBuild(args, { pollIntervalMs: 1, timeoutMs: 5000, retryDelayMs: 1 });
    expect(result.status).toBe("success");
    expect(server.events.filter((event) => event.type === "build_start")).toHaveLength(2);
  });

  test("passes MAILX_WITHDRAW when triggering a withdrawal rollback build and respects --skip-if-missing", async () => {
    expect(() =>
      parseArgs(["--trigger-build", "--withdraw", "--make-latest", "--tag", "v0.8.1"], {
        CNB_TOKEN: "secret-token",
      }),
    ).toThrow(/cannot be combined/);

    server = createFakeCnbServer({
      initialReleases: {
        "v0.8.1": { id: "81", prerelease: false, make_latest: "true" },
      },
      buildStatuses: ["success"],
    });
    const skippedArgs = parseArgs(["--trigger-build", "--withdraw", "--skip-if-missing", "--tag", "v0.8.9"], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
    });
    const skipped = await triggerCnbMirrorBuild(skippedArgs, { pollIntervalMs: 1, timeoutMs: 5000 });
    expect(skipped.skipped).toBe(true);
    expect(server.events.some((event) => event.type === "build_start")).toBe(false);

    const args = parseArgs(
      ["--trigger-build", "--withdraw", "--skip-if-missing", "--tag", "v0.8.1", "--promote-latest-tag", "v0.8.0"],
      {
        CNB_TOKEN: "secret-token",
        CNB_API_BASE: server.baseUrl,
      },
    );
    expect(args.withdraw).toBe(true);
    await triggerCnbMirrorBuild(args, { pollIntervalMs: 1, timeoutMs: 5000 });
    const startEvent = server.events.find((event) => event.type === "build_start");
    expect(startEvent.payload).toEqual({
      branch: "main",
      event: "api_trigger_mirror_release",
      title: "Withdraw release v0.8.1",
      sync: "false",
      env: {
        MAILX_TAG: "v0.8.1",
        MAILX_MAKE_LATEST: "false",
        MAILX_PROMOTE_LATEST_TAG: "v0.8.0",
        MAILX_OVERWRITE: "false",
        MAILX_WITHDRAW: "true",
      },
    });
  });
});

describe("withdrawReleaseOnCnb", () => {
  let server;
  afterEach(() => {
    if (server) {
      server.stop();
      server = null;
    }
  });

  test("demotes a withdrawn mirrored release and restores the previous latest tag", async () => {
    server = createFakeCnbServer({
      initialReleases: {
        "v0.8.0": { id: "80", prerelease: false, make_latest: "false" },
        "v0.8.1": { id: "81", prerelease: false, make_latest: "true" },
      },
    });
    const args = parseArgs(["--from-env"], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
      MAILX_TAG: "v0.8.1",
      MAILX_PROMOTE_LATEST_TAG: "v0.8.0",
      MAILX_WITHDRAW: "true",
    });
    expect(args.withdraw).toBe(true);
    await withdrawReleaseOnCnb(args);

    expect(server.releasesByTag.get("v0.8.1").prerelease).toBe(true);
    expect(server.releasesByTag.get("v0.8.0").make_latest).toBe("true");
  });

  test("is idempotent when the withdrawn tag was never mirrored to CNB", async () => {
    server = createFakeCnbServer({
      initialReleases: {
        "v0.8.0": { id: "80", prerelease: false, make_latest: "false" },
      },
    });
    const args = parseArgs(["--withdraw", "--tag", "v0.8.2", "--promote-latest-tag", "v0.8.0"], {
      CNB_TOKEN: "secret-token",
      CNB_API_BASE: server.baseUrl,
    });
    await withdrawReleaseOnCnb(args);

    expect(server.releasesByTag.has("v0.8.2")).toBe(false);
    expect(server.releasesByTag.get("v0.8.0").make_latest).toBe("true");
  });
});
