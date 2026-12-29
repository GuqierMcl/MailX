import { afterEach, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  MOBILE_CHANGELOG_FILE,
  MOBILE_TAG_PREFIX,
  checkChangelogPrPolicy,
  hasEntries,
  releaseNotes,
  sectionBody,
  stampRelease,
} from "./lib/changelog.mjs";
import {
  bumpMobileVersion,
  checkMobileVersion,
  computeMobileBuildCode,
  parseMobileVersion,
  planMobileVersionWrite,
  resolveMobileBuildMetadata,
} from "./lib/mobile-version.mjs";
import { isMobileRelevantChange } from "./lib/release-collect.mjs";
import { classifyMobileReleaseChange, gitIn } from "./lib/release-pr.mjs";
import { repoRoot } from "./lib/version.mjs";

describe("mobile version & build code", () => {
  test("derives strictly monotonic build codes and numeric iOS marketing versions", () => {
    const sequence = [
      ["0.1.0-alpha.1", "0.1.0", 100_001],
      ["0.1.0-alpha.2", "0.1.0", 100_002],
      ["0.1.0-beta.1", "0.1.0", 100_301],
      ["0.1.0-beta.12", "0.1.0", 100_312],
      ["0.1.0-rc.1", "0.1.0", 100_601],
      ["0.1.0", "0.1.0", 100_900],
      ["0.1.1-alpha.1", "0.1.1", 101_001],
      ["0.2.0-beta.1", "0.2.0", 200_301],
      ["1.0.0", "1.0.0", 10_000_900],
      ["209.99.99", "209.99.99", 2_099_999_900],
    ];
    let prev = 0;
    for (const [ver, marketing, expectedCode] of sequence) {
      const meta = resolveMobileBuildMetadata(ver, {});
      expect(meta.marketingVersion).toBe(marketing);
      expect(meta.buildCode).toBe(expectedCode);
      expect(meta.buildCode).toBeGreaterThan(prev);
      expect(computeMobileBuildCode(ver)).toBe(expectedCode);
      prev = meta.buildCode;
    }
  });

  test("rejects out-of-range components and invalid build number overrides", () => {
    for (const bad of ["210.0.0", "1.100.0", "1.0.100", "0.1.0-alpha.300", "0.1.0-dev.1", "v0.1.0"]) {
      expect(() => parseMobileVersion(bad)).toThrow();
    }
    expect(
      resolveMobileBuildMetadata("0.1.0-beta.1", { MOBILE_BUILD_NUMBER_OVERRIDE: "100305" }).buildCode,
    ).toBe(100_305);
    expect(() =>
      resolveMobileBuildMetadata("0.1.0-beta.1", { MOBILE_BUILD_NUMBER_OVERRIDE: "100300" }),
    ).toThrow();
    expect(
      resolveMobileBuildMetadata("0.1.0-beta.1", {
        MOBILE_BUILD_NUMBER_OVERRIDE: "100300",
        MOBILE_ALLOW_LOWER_BUILD_NUMBER: "1",
      }).buildCode,
    ).toBe(100_300);
    expect(() =>
      resolveMobileBuildMetadata("0.1.0-beta.1", { MOBILE_BUILD_NUMBER_OVERRIDE: "abc" }),
    ).toThrow();
  });

  test("bumps mobile prerelease and stable versions cleanly", () => {
    expect(bumpMobileVersion("0.1.0-alpha.1", "pre", "beta")).toBe("0.1.0-beta.1");
    expect(bumpMobileVersion("0.1.0-beta.1", "pre")).toBe("0.1.0-beta.2");
    expect(bumpMobileVersion("0.1.0-beta.2", "release")).toBe("0.1.0");
  });

  test("verifies the live repository mobile/package.json and mobile/app.config.js", () => {
    const result = checkMobileVersion(repoRoot);
    expect(result.ok).toBe(true);
    expect(result.meta.marketingVersion).toMatch(/^\d+\.\d+\.\d+$/);
    expect(result.meta.buildCode).toBeGreaterThan(0);
  });
});

describe("mobile changelog & PR policy", () => {
  const dirs = [];
  afterEach(() => {
    for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
  });

  test("stamps mobile releases with mobile-v tag links and builds release notes", () => {
    const initial = `# MailX Mobile 更新日志

## [Unreleased]

### 🚀 Feature

- Support swipe actions. / 支持滑动整理。 ([#10](https://example.test/o/r/pull/10))
`;
    const stamped = stampRelease(initial, "0.1.0", "2026-12-29", "https://example.test/o/r", {
      tagPrefix: MOBILE_TAG_PREFIX,
      changelogLabel: MOBILE_CHANGELOG_FILE,
    });
    expect(stamped).toContain("[Unreleased]: https://example.test/o/r/compare/mobile-v0.1.0...HEAD");
    expect(stamped).toContain("[0.1.0]: https://example.test/o/r/releases/tag/mobile-v0.1.0");
    expect(hasEntries(sectionBody(stamped, "Unreleased"))).toBe(false);

    const dir = mkdtempSync(join(tmpdir(), "mailx-mobile-notes-"));
    dirs.push(dir);
    mkdirSync(join(dir, "mobile"), { recursive: true });
    writeFileSync(join(dir, MOBILE_CHANGELOG_FILE), stamped);
    const notes = releaseNotes(dir, "0.1.0", {
      changelogFile: MOBILE_CHANGELOG_FILE,
      footerFile: ".github/mobile-release-install-notes.md",
    });
    expect(notes).toContain("Support swipe actions.");
  });

  test("enforces separate PR changelog policy for root CHANGELOG.md and mobile/CHANGELOG.md", () => {
    expect(checkChangelogPrPolicy({ files: ["mobile/app/index.tsx"] }).allowed).toBe(true);
    expect(checkChangelogPrPolicy({ files: ["mobile/CHANGELOG.md"] }).allowed).toBe(false);
    expect(checkChangelogPrPolicy({ files: ["mobile/CHANGELOG.md"], isRelease: true }).allowed).toBe(false);
    expect(checkChangelogPrPolicy({ files: ["mobile/CHANGELOG.md"], isMobileRelease: true }).allowed).toBe(true);
    expect(checkChangelogPrPolicy({ files: ["CHANGELOG.md"], isMobileRelease: true }).allowed).toBe(false);
    expect(
      checkChangelogPrPolicy({ files: ["mobile/CHANGELOG.md"], labels: ["changelog-fix"] }).allowed,
    ).toBe(true);
  });

  test("classifies mobile-relevant commits accurately", () => {
    expect(isMobileRelevantChange(["mobile/app/index.tsx"])).toEqual({
      relevant: true,
      mobileDirect: true,
    });
    expect(isMobileRelevantChange(["mobile-ffi/src/commands.rs"])).toEqual({
      relevant: true,
      mobileDirect: true,
    });
    expect(isMobileRelevantChange(["core/src/imap/mod.rs"])).toEqual({
      relevant: true,
      mobileDirect: false,
    });
    expect(isMobileRelevantChange(["desktop/src/main.rs", "website/src/index.astro"])).toEqual({
      relevant: false,
      mobileDirect: false,
    });
  });
});

describe("classifyMobileReleaseChange", () => {
  const dirs = [];
  afterEach(() => {
    for (const dir of dirs.splice(0)) rmSync(dir, { recursive: true, force: true });
  });

  function repository() {
    const dir = mkdtempSync(join(tmpdir(), "mailx-mobile-release-pr-test-"));
    dirs.push(dir);
    const git = gitIn(dir);
    const write = (file, text) => {
      mkdirSync(dirname(join(dir, file)), { recursive: true });
      writeFileSync(join(dir, file), text);
    };
    const commit = (message) => {
      git(["add", "-A"]);
      git(["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "-m", message]);
      return git(["rev-parse", "HEAD"]).trim();
    };
    git(["init", "-q", "-b", "main"]);
    write(
      "mobile/package.json",
      `{\n  "name": "mailx-mobile",\n  "version": "0.1.0-alpha.1",\n  "dependencies": { "expo": "~58.1.1" }\n}\n`,
    );
    write("mobile/CHANGELOG.md", "# Mobile Changelog\n\n## [Unreleased]\n");
    write("mobile/app/index.tsx", "export default function Home() { return null; }\n");
    const base = commit("base");
    git(["switch", "-q", "-c", "release-mobile"]);
    const bump = (version) => {
      for (const [file, text] of planMobileVersionWrite(dir, version)) write(file, text);
    };
    return { dir, git, write, commit, base, bump };
  }

  test("accepts mobile version bump with or without mobile/CHANGELOG.md", () => {
    const repo = repository();
    repo.bump("0.1.0-beta.1");
    repo.write(
      "mobile/CHANGELOG.md",
      "# Mobile Changelog\n\n## [Unreleased]\n\n### 🚀 Feature\n\n- Beta. / 测试版。 ([#1](https://example.test/o/r/pull/1))\n",
    );
    expect(classifyMobileReleaseChange(repo.git, repo.base, repo.commit("mobile beta"))).toMatchObject({
      release: true,
      kind: "mobile-release",
      version: "0.1.0-beta.1",
    });

    const pkgOnly = repository();
    pkgOnly.bump("0.1.0-beta.2");
    expect(classifyMobileReleaseChange(pkgOnly.git, pkgOnly.base, pkgOnly.commit("bump"))).toMatchObject({
      release: true,
      version: "0.1.0-beta.2",
    });
  });

  test("rejects extra files, dependency edits in mobile/package.json, or non-increasing versions", () => {
    const extraFile = repository();
    extraFile.bump("0.1.0-beta.1");
    extraFile.write("mobile/app/index.tsx", "export default function Home() { return 1; }\n");
    expect(classifyMobileReleaseChange(extraFile.git, extraFile.base, extraFile.commit("x")).release).toBe(false);

    const depEdit = repository();
    depEdit.write(
      "mobile/package.json",
      `{\n  "name": "mailx-mobile",\n  "version": "0.1.0-beta.1",\n  "dependencies": { "expo": "~58.2.0" }\n}\n`,
    );
    expect(classifyMobileReleaseChange(depEdit.git, depEdit.base, depEdit.commit("x")).release).toBe(false);

    const unchanged = repository();
    unchanged.write("mobile/CHANGELOG.md", "# Mobile Changelog\n\n## [Unreleased]\n\n- Note\n");
    expect(classifyMobileReleaseChange(unchanged.git, unchanged.base, unchanged.commit("x")).release).toBe(false);

    const downgrade = repository();
    downgrade.bump("0.0.9");
    expect(classifyMobileReleaseChange(downgrade.git, downgrade.base, downgrade.commit("x")).release).toBe(false);
  });
});
