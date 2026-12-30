import { afterEach, describe, expect, test } from "bun:test";
import { createHash } from "node:crypto";
import {
  DEFAULT_DEST_IMAGE,
  DEFAULT_SOURCE_IMAGE,
  OciRegistryClient,
  computeTargetTags,
  mirrorServerImage,
  orderImageTags,
  parseArgs,
  parseImageRef,
  parseWwwAuthenticate,
  resolveRemoteManifestDigest,
  triggerCnbServerImageBuild,
} from "./sync-cnb-server-image.mjs";

const sha256 = (data) => `sha256:${createHash("sha256").update(data).digest("hex")}`;
const servers = [];

afterEach(() => {
  while (servers.length > 0) {
    servers.pop().stop(true);
  }
});

function createFakeOciFixture({ tamperBlobDigest = null, expireFirstDestTokenAfterUploads = 0 } = {}) {
  const sharedLayer = Buffer.from("shared-frontend-and-entrypoint-layer");
  const amd64Layer = Buffer.from("amd64-mailx-server-binary-layer");
  const arm64Layer = Buffer.from("arm64-mailx-server-binary-layer");
  const amd64Config = Buffer.from(JSON.stringify({ architecture: "amd64", os: "linux" }));
  const arm64Config = Buffer.from(JSON.stringify({ architecture: "arm64", os: "linux" }));
  const emptyConfig = Buffer.from("{}");
  const attAmd64Layer = Buffer.from(JSON.stringify({ predicateType: "https://slsa.dev/provenance/v1", arch: "amd64" }));
  const attArm64Layer = Buffer.from(JSON.stringify({ predicateType: "https://slsa.dev/provenance/v1", arch: "arm64" }));

  const blobs = new Map([
    [sha256(sharedLayer), sharedLayer],
    [sha256(amd64Layer), amd64Layer],
    [sha256(arm64Layer), arm64Layer],
    [sha256(amd64Config), amd64Config],
    [sha256(arm64Config), arm64Config],
    [sha256(emptyConfig), emptyConfig],
    [sha256(attAmd64Layer), attAmd64Layer],
    [sha256(attArm64Layer), attArm64Layer],
  ]);

  const makeImageManifest = (configBuf, layerBufs) => {
    const raw = Buffer.from(
      JSON.stringify({
        schemaVersion: 2,
        mediaType: "application/vnd.oci.image.manifest.v1+json",
        config: {
          mediaType: "application/vnd.oci.image.config.v1+json",
          digest: sha256(configBuf),
          size: configBuf.byteLength,
        },
        layers: layerBufs.map((buf) => ({
          mediaType: "application/vnd.oci.image.layer.v1.tar+gzip",
          digest: sha256(buf),
          size: buf.byteLength,
        })),
      }),
    );
    return { raw, digest: sha256(raw), mediaType: "application/vnd.oci.image.manifest.v1+json" };
  };

  const amd64Manifest = makeImageManifest(amd64Config, [amd64Layer, sharedLayer]);
  const arm64Manifest = makeImageManifest(arm64Config, [arm64Layer, sharedLayer]);

  const makeAttestation = (subjectManifest, layerBuf) => {
    const raw = Buffer.from(
      JSON.stringify({
        schemaVersion: 2,
        mediaType: "application/vnd.oci.image.manifest.v1+json",
        artifactType: "application/vnd.docker.attestation.manifest.v1+json",
        config: {
          mediaType: "application/vnd.oci.empty.v1+json",
          digest: sha256(emptyConfig),
          size: emptyConfig.byteLength,
          data: emptyConfig.toString("base64"),
        },
        layers: [
          {
            mediaType: "application/vnd.in-toto+json",
            digest: sha256(layerBuf),
            size: layerBuf.byteLength,
          },
        ],
        subject: {
          mediaType: subjectManifest.mediaType,
          digest: subjectManifest.digest,
          size: subjectManifest.raw.byteLength,
        },
      }),
    );
    return { raw, digest: sha256(raw), mediaType: "application/vnd.oci.image.manifest.v1+json" };
  };

  const attAmd64 = makeAttestation(amd64Manifest, attAmd64Layer);
  const attArm64 = makeAttestation(arm64Manifest, attArm64Layer);

  // Deliberately place an attestation BEFORE arm64 in the index to verify
  // dependency-ordered mirroring satisfies strict OCI 1.1 `subject` checks.
  const indexRaw = Buffer.from(
    JSON.stringify({
      schemaVersion: 2,
      mediaType: "application/vnd.oci.image.index.v1+json",
      manifests: [
        {
          mediaType: attArm64.mediaType,
          digest: attArm64.digest,
          size: attArm64.raw.byteLength,
          annotations: {
            "vnd.docker.reference.digest": arm64Manifest.digest,
            "vnd.docker.reference.type": "attestation-manifest",
          },
          platform: { architecture: "unknown", os: "unknown" },
        },
        {
          mediaType: amd64Manifest.mediaType,
          digest: amd64Manifest.digest,
          size: amd64Manifest.raw.byteLength,
          platform: { architecture: "amd64", os: "linux" },
        },
        {
          mediaType: attAmd64.mediaType,
          digest: attAmd64.digest,
          size: attAmd64.raw.byteLength,
          annotations: {
            "vnd.docker.reference.digest": amd64Manifest.digest,
            "vnd.docker.reference.type": "attestation-manifest",
          },
          platform: { architecture: "unknown", os: "unknown" },
        },
        {
          mediaType: arm64Manifest.mediaType,
          digest: arm64Manifest.digest,
          size: arm64Manifest.raw.byteLength,
          platform: { architecture: "arm64", os: "linux" },
        },
      ],
    }),
  );
  const indexDigest = sha256(indexRaw);

  const srcManifests = new Map([
    [indexDigest, { raw: indexRaw, mediaType: "application/vnd.oci.image.index.v1+json" }],
    ["0.10.0", { raw: indexRaw, mediaType: "application/vnd.oci.image.index.v1+json" }],
    [amd64Manifest.digest, amd64Manifest],
    [arm64Manifest.digest, arm64Manifest],
    [attAmd64.digest, attAmd64],
    [attArm64.digest, attArm64],
  ]);

  const cdnEvents = [];
  const cdnServer = Bun.serve({
    port: 0,
    fetch(request) {
      // Simulate external Azure/S3/Fastly CDN rejecting leaked registry tokens.
      if (request.headers.get("authorization")) {
        return new Response("Only one auth mechanism allowed", { status: 400 });
      }
      const url = new URL(request.url);
      const digest = decodeURIComponent(url.pathname.slice("/cdn/".length));
      const blob = blobs.get(digest);
      if (!blob) return new Response("not found", { status: 404 });
      cdnEvents.push(digest);
      if (tamperBlobDigest === digest) {
        return new Response(Buffer.from("corrupted-bytes-wrong-hash"), { status: 200 });
      }
      return new Response(blob, { status: 200 });
    },
  });
  servers.push(cdnServer);

  const srcServer = Bun.serve({
    port: 0,
    fetch(request) {
      const url = new URL(request.url);
      if (url.pathname === "/token") {
        return Response.json({ token: "ghcr-anon-token" });
      }
      if (request.headers.get("authorization") !== "Bearer ghcr-anon-token") {
        return new Response("unauthorized", {
          status: 401,
          headers: {
            "WWW-Authenticate": `Bearer realm="http://127.0.0.1:${srcServer.port}/token",service="ghcr.io",scope="repository:guqiermcl/mailx-server:pull"`,
          },
        });
      }
      const mMatch = /^\/v2\/guqiermcl\/mailx-server\/manifests\/(.+)$/.exec(url.pathname);
      if (mMatch) {
        const ref = decodeURIComponent(mMatch[1]);
        const found = srcManifests.get(ref);
        if (!found) return new Response("not found", { status: 404 });
        return new Response(found.raw, {
          status: 200,
          headers: {
            "Content-Type": found.mediaType,
            "Docker-Content-Digest": sha256(found.raw),
          },
        });
      }
      const bMatch = /^\/v2\/guqiermcl\/mailx-server\/blobs\/(.+)$/.exec(url.pathname);
      if (bMatch) {
        const digest = decodeURIComponent(bMatch[1]);
        if (!blobs.has(digest)) return new Response("not found", { status: 404 });
        return new Response("", {
          status: 307,
          headers: {
            Location: `http://127.0.0.1:${cdnServer.port}/cdn/${encodeURIComponent(digest)}?sig=signed`,
          },
        });
      }
      return new Response("not found", { status: 404 });
    },
  });
  servers.push(srcServer);

  const destBlobs = new Map();
  const destManifests = new Map();
  const destTagPushOrder = [];
  const destUploadIds = new Map();
  let destTokenSeq = 0;
  let activeDestToken = "";
  let uploadSeq = 0;
  let uploadCount = 0;
  let expiredOnce = false;

  const destServer = Bun.serve({
    port: 0,
    async fetch(request) {
      const url = new URL(request.url);
      if (url.pathname === "/service/token") {
        const expectedBasic = `Basic ${Buffer.from("cnb:cnb-ci-secret").toString("base64")}`;
        if (request.headers.get("authorization") !== expectedBasic) {
          return new Response("bad credentials", { status: 401 });
        }
        destTokenSeq += 1;
        activeDestToken = `cnb-jwt-${destTokenSeq}`;
        return Response.json({ token: activeDestToken, access_token: activeDestToken });
      }

      if (!activeDestToken || request.headers.get("authorization") !== `Bearer ${activeDestToken}`) {
        return new Response("unauthorized", {
          status: 401,
          headers: {
            "WWW-Authenticate": `Bearer realm="http://127.0.0.1:${destServer.port}/service/token",service="cnb-registry",scope="repository:nieex/mailx/mailx-server:pull,push"`,
          },
        });
      }

      if (url.pathname === "/v2/nieex/mailx/mailx-server/blobs/uploads/" && request.method === "POST") {
        if (expireFirstDestTokenAfterUploads > 0 && !expiredOnce && uploadCount >= expireFirstDestTokenAfterUploads) {
          expiredOnce = true;
          activeDestToken = "";
          return new Response("token expired", {
            status: 401,
            headers: {
              "WWW-Authenticate": `Bearer realm="http://127.0.0.1:${destServer.port}/service/token",service="cnb-registry",scope="repository:nieex/mailx/mailx-server:pull,push"`,
            },
          });
        }
        uploadSeq += 1;
        const id = `u-${uploadSeq}`;
        destUploadIds.set(id, true);
        return new Response("", {
          status: 202,
          headers: {
            Location: `/v2/nieex/mailx/mailx-server/blobs/uploads/${id}?_state=harbor-hmac-state`,
          },
        });
      }

      const upMatch = /^\/v2\/nieex\/mailx\/mailx-server\/blobs\/uploads\/([^/]+)$/.exec(url.pathname);
      if (upMatch && request.method === "PUT") {
        const id = upMatch[1];
        if (!destUploadIds.has(id) || url.searchParams.get("_state") !== "harbor-hmac-state") {
          return new Response("missing harbor _state query param", { status: 400 });
        }
        const digest = url.searchParams.get("digest");
        const bytes = new Uint8Array(await request.arrayBuffer());
        if (sha256(bytes) !== digest) {
          return new Response("digest mismatch", { status: 400 });
        }
        destBlobs.set(digest, bytes);
        destUploadIds.delete(id);
        uploadCount += 1;
        return new Response("", { status: 201, headers: { "Docker-Content-Digest": digest } });
      }

      const blobMatch = /^\/v2\/nieex\/mailx\/mailx-server\/blobs\/(.+)$/.exec(url.pathname);
      if (blobMatch && request.method === "HEAD") {
        const digest = decodeURIComponent(blobMatch[1]);
        return new Response("", { status: destBlobs.has(digest) ? 200 : 404 });
      }

      const mMatch = /^\/v2\/nieex\/mailx\/mailx-server\/manifests\/(.+)$/.exec(url.pathname);
      if (mMatch) {
        const ref = decodeURIComponent(mMatch[1]);
        if (request.method === "HEAD") {
          const found = destManifests.get(ref);
          if (!found) return new Response("", { status: 404 });
          return new Response("", {
            status: 200,
            headers: {
              "Content-Type": found.mediaType,
              "Docker-Content-Digest": found.digest,
            },
          });
        }
        if (request.method === "GET") {
          const found = destManifests.get(ref);
          if (!found) return new Response("not found", { status: 404 });
          return new Response(found.raw, {
            status: 200,
            headers: {
              "Content-Type": found.mediaType,
              "Docker-Content-Digest": found.digest,
            },
          });
        }
        if (request.method === "PUT") {
          const raw = new Uint8Array(await request.arrayBuffer());
          const mediaType = request.headers.get("content-type") || "";
          const parsed = JSON.parse(Buffer.from(raw).toString("utf8"));
          const digest = sha256(raw);

          // Enforce Harbor OCI 1.1 invariants:
          if (parsed.subject?.digest && !destManifests.has(parsed.subject.digest)) {
            return new Response(`subject ${parsed.subject.digest} not found`, { status: 400 });
          }
          if (Array.isArray(parsed.manifests)) {
            for (const item of parsed.manifests) {
              if (!destManifests.has(item.digest)) {
                return new Response(`child manifest ${item.digest} missing`, { status: 400 });
              }
            }
          }
          if (parsed.config?.digest && !destBlobs.has(parsed.config.digest)) {
            return new Response(`config blob ${parsed.config.digest} missing`, { status: 400 });
          }
          if (Array.isArray(parsed.layers)) {
            for (const layer of parsed.layers) {
              if (!destBlobs.has(layer.digest)) {
                return new Response(`layer blob ${layer.digest} missing`, { status: 400 });
              }
            }
          }

          const record = { raw, mediaType, digest };
          destManifests.set(digest, record);
          if (!ref.startsWith("sha256:")) {
            destManifests.set(ref, record);
            destTagPushOrder.push(ref);
          }
          return new Response("", { status: 201, headers: { "Docker-Content-Digest": digest } });
        }
      }

      return new Response("not found", { status: 404 });
    },
  });
  servers.push(destServer);

  return {
    sourceImage: `127.0.0.1:${srcServer.port}/guqiermcl/mailx-server`,
    destImage: `127.0.0.1:${destServer.port}/nieex/mailx/mailx-server`,
    indexDigest,
    amd64LayerDigest: sha256(amd64Layer),
    destBlobs,
    destManifests,
    destTagPushOrder,
    cdnEvents,
    getDestTokenSeq: () => destTokenSeq,
  };
}

describe("sync-cnb-server-image helpers", () => {
  test("parseImageRef validates registry and lowercase repo path", () => {
    expect(parseImageRef(DEFAULT_SOURCE_IMAGE)).toEqual({
      registryHost: "ghcr.io",
      repository: "guqiermcl/mailx-server",
    });
    expect(parseImageRef(DEFAULT_DEST_IMAGE)).toEqual({
      registryHost: "docker.cnb.cool",
      repository: "nieex/mailx/mailx-server",
    });
    expect(parseImageRef("127.0.0.1:5000/org/app")).toEqual({
      registryHost: "127.0.0.1:5000",
      repository: "org/app",
    });
    expect(() => parseImageRef("ghcr.io/guqiermcl/mailx-server:latest")).toThrow();
    expect(() => parseImageRef("ghcr.io/UpperCase/app")).toThrow();
    expect(() => parseImageRef("noslash")).toThrow();
  });

  test("parseWwwAuthenticate parses quoted Bearer and Basic challenges", () => {
    expect(
      parseWwwAuthenticate(
        'Bearer realm="https://docker.cnb.cool/service/token",service="cnb-registry",scope="repository:nieex/mailx/mailx-server:pull,push"',
      ),
    ).toEqual({
      scheme: "bearer",
      params: {
        realm: "https://docker.cnb.cool/service/token",
        service: "cnb-registry",
        scope: "repository:nieex/mailx/mailx-server:pull,push",
      },
    });
    expect(parseWwwAuthenticate('Basic realm="registry"')).toEqual({
      scheme: "basic",
      params: { realm: "registry" },
    });
  });

  test("orderImageTags and computeTargetTags place specific versions before minor and latest last", () => {
    expect(orderImageTags(["latest", "0.10", "v0.10.0", "0.10.0", "latest"])).toEqual([
      "v0.10.0",
      "0.10.0",
      "0.10",
      "latest",
    ]);
    expect(computeTargetTags({ version: "0.10.0", makeLatest: true })).toEqual([
      "0.10.0",
      "v0.10.0",
      "0.10",
      "latest",
    ]);
    expect(computeTargetTags({ version: "0.10.0-beta.1", makeLatest: true })).toEqual([
      "0.10.0-beta.1",
      "v0.10.0-beta.1",
    ]);
    expect(computeTargetTags({ version: "v0.9.15", mode: "restore-latest" })).toEqual([
      "0.9",
      "latest",
    ]);
    expect(() => orderImageTags(["bad/tag"])).toThrow();
  });

  test("parseArgs validates required flags and refuses missing CNB_TOKEN", () => {
    const digest = `sha256:${"a".repeat(64)}`;
    expect(
      parseArgs(["--resolve-digest", "--ref", "0.9.15"], {}),
    ).toMatchObject({ resolveDigest: true, ref: "0.9.15", sourceImage: DEFAULT_SOURCE_IMAGE });

    expect(
      parseArgs(["--from-env"], {
        CNB_TOKEN: "tok",
        MAILX_SOURCE_DIGEST: digest,
        MAILX_IMAGE_TAGS: "latest,0.10.0,v0.10.0,0.10",
      }),
    ).toMatchObject({
      sourceDigest: digest,
      tags: ["0.10.0", "v0.10.0", "0.10", "latest"],
      destUsername: "cnb",
    });

    expect(() => parseArgs(["--from-env"], { MAILX_SOURCE_DIGEST: digest, MAILX_IMAGE_TAGS: "latest" })).toThrow(
      /CNB_TOKEN/,
    );
    expect(() =>
      parseArgs(["--from-env"], { CNB_TOKEN: "tok", MAILX_SOURCE_DIGEST: "sha256:short", MAILX_IMAGE_TAGS: "latest" }),
    ).toThrow(/source-digest/);
  });

  test("OciRegistryClient refuses non-HTTPS schemes unless allowInsecureHttp is set", () => {
    expect(
      () => new OciRegistryClient({ image: "127.0.0.1:5000/org/app", scheme: "http" }),
    ).toThrow(/insecure/);
  });
});

describe("mirrorServerImage end-to-end OCI 1.1 flow", () => {
  test("mirrors multi-arch index + attestations with CDN redirect stripping, Harbor _state preservation, token refresh, and incremental skip", async () => {
    const fixture = createFakeOciFixture({ expireFirstDestTokenAfterUploads: 2 });

    const resolved = await resolveRemoteManifestDigest(
      { sourceImage: fixture.sourceImage, ref: "0.10.0" },
      { sourceScheme: "http", allowInsecureHttp: true },
    );
    expect(resolved).toBe(fixture.indexDigest);

    const args = {
      sourceImage: fixture.sourceImage,
      sourceDigest: fixture.indexDigest,
      destImage: fixture.destImage,
      tags: ["latest", "0.10", "0.10.0", "v0.10.0"],
      destUsername: "cnb",
      token: "cnb-ci-secret",
      concurrency: 2,
      transferTimeoutMs: 10_000,
    };

    const firstRun = await mirrorServerImage(args, {
      sourceScheme: "http",
      destScheme: "http",
      allowInsecureHttp: true,
      retryOptions: { maxAttempts: 2, retryDelayMs: () => 10 },
    });

    // 8 distinct blobs total (sharedLayer uploaded only once, emptyConfig decoded inline via data: "e30=").
    expect(firstRun.digest).toBe(fixture.indexDigest);
    expect(firstRun.blobsUploaded).toBe(8);
    expect(firstRun.manifestsUploaded).toBe(4);
    expect(fixture.destTagPushOrder).toEqual(["0.10.0", "v0.10.0", "0.10", "latest"]);
    expect(fixture.getDestTokenSeq()).toBeGreaterThanOrEqual(2);
    // Inline emptyConfig ("{}") skipped CDN fetch; 7 other blobs fetched cleanly without auth header leak.
    expect(fixture.cdnEvents.length).toBe(7);

    // Second run is fully incremental: 0 blobs and 0 child manifests re-uploaded.
    const secondRun = await mirrorServerImage(args, {
      sourceScheme: "http",
      destScheme: "http",
      allowInsecureHttp: true,
      retryOptions: { maxAttempts: 1, retryDelayMs: () => 10 },
    });
    expect(secondRun.blobsUploaded).toBe(0);
    expect(secondRun.manifestsUploaded).toBe(0);
    expect(secondRun.manifestsSkipped).toBe(4);
  });

  test("fails closed on corrupted blob SHA-256 without publishing tags", async () => {
    const fixture = createFakeOciFixture({ tamperBlobDigest: undefined });
    // Re-create with amd64Layer tampered.
    const tampered = createFakeOciFixture({ tamperBlobDigest: fixture.amd64LayerDigest });

    await expect(
      mirrorServerImage(
        {
          sourceImage: tampered.sourceImage,
          sourceDigest: tampered.indexDigest,
          destImage: tampered.destImage,
          tags: ["0.10.0", "latest"],
          destUsername: "cnb",
          token: "cnb-ci-secret",
          concurrency: 2,
          transferTimeoutMs: 10_000,
        },
        {
          sourceScheme: "http",
          destScheme: "http",
          allowInsecureHttp: true,
          retryOptions: { maxAttempts: 1, retryDelayMs: () => 10 },
        },
      ),
    ).rejects.toThrow(/Blob (size|SHA-256) mismatch/);

    expect(tampered.destTagPushOrder).toEqual([]);
  });
});

describe("triggerCnbServerImageBuild", () => {
  test("starts CNB build with exact env vars, prints logs, and retries once on failure", async () => {
    let buildStarts = 0;
    const receivedEnvs = [];
    const cnbServer = Bun.serve({
      port: 0,
      async fetch(request) {
        const url = new URL(request.url);
        expect(request.headers.get("authorization")).toBe("Bearer trigger-token");
        if (url.pathname === "/NIEEX/MailX/-/build/start" && request.method === "POST") {
          const body = await request.json();
          buildStarts += 1;
          receivedEnvs.push(body);
          return Response.json({
            success: true,
            sn: `sn-${buildStarts}`,
            buildLogUrl: `https://cnb.cool/NIEEX/MailX/-/build/logs/sn-${buildStarts}`,
          });
        }
        if (url.pathname === "/NIEEX/MailX/-/build/status/sn-1") {
          return Response.json({
            status: "failed",
            pipelinesStatus: { p1: { id: "p1", stages: [{ id: "s1", name: "mirror" }] } },
          });
        }
        if (url.pathname === "/NIEEX/MailX/-/build/status/sn-2") {
          return Response.json({
            status: "success",
            pipelinesStatus: { p1: { id: "p1", stages: [{ id: "s1", name: "mirror" }] } },
          });
        }
        if (url.pathname.includes("/-/build/logs/stage/")) {
          return Response.json({ status: "success", content: ["Published latest"] });
        }
        return new Response("not found", { status: 404 });
      },
    });
    servers.push(cnbServer);

    const digest = `sha256:${"b".repeat(64)}`;
    const result = await triggerCnbServerImageBuild(
      {
        apiBase: `http://127.0.0.1:${cnbServer.port}`,
        repository: "NIEEX/MailX",
        token: "trigger-token",
        triggerBranch: "main",
        triggerEvent: "api_trigger_mirror_server_image",
        sourceImage: DEFAULT_SOURCE_IMAGE,
        sourceDigest: digest,
        destImage: DEFAULT_DEST_IMAGE,
        tags: ["latest", "0.10.0", "v0.10.0", "0.10"],
      },
      { pollIntervalMs: 5, retryDelayMs: 5, buildAttempts: 2 },
    );

    expect(result).toMatchObject({ sn: "sn-2", status: "success" });
    expect(buildStarts).toBe(2);
    expect(receivedEnvs[0]).toMatchObject({
      branch: "main",
      event: "api_trigger_mirror_server_image",
      env: {
        MAILX_SOURCE_IMAGE: DEFAULT_SOURCE_IMAGE,
        MAILX_SOURCE_DIGEST: digest,
        MAILX_DEST_IMAGE: DEFAULT_DEST_IMAGE,
        MAILX_IMAGE_TAGS: "0.10.0,v0.10.0,0.10,latest",
      },
    });
  });
});
