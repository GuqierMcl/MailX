import { afterAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { changeScope, platformScope } from "./lib/change-scope.mjs";
import { gitIn } from "./lib/release-pr.mjs";

describe("changeScope", () => {
  const cases = [
    [["website/src/pages/en/index.astro"], "site", true, true],
    [["website/package.json", "docs/guides/en/index.md", "docs/assets/screenshots/en/inbox-dark.webp"], "site", true, true],
    [["website/README.md", "docs/architecture/overview.md"], "site", true, false],
    [["README.md", "docs/architecture/overview.md"], "docs", false, false],
    [["CHANGELOG.md"], "docs", true, false],
    [["website/src/a.ts", "frontend/src/App.tsx"], "code", true, false],
    [["website/package.json", "bun.lock"], "code", true, false],
    [["frontend/public/favicon.svg"], "code", true, false],
    [["core/src/lib.rs"], "code", false, false],
    [["scripts/check-change-scope.mjs"], "code", false, false],
    [[".github/workflows/ci.yml"], "code", true, false],
    [["website-extra/a.ts"], "code", false, false],
    [["core/website/a.rs"], "code", false, false],
    [[], "code", true, false],
  ];
  for (const [files, scope, website, siteOnly] of cases) {
    test(files.join(", ") || "no files", () => expect(changeScope(files)).toEqual({ scope, website, siteOnly }));
  }
});

describe("platformScope", () => {
  const cases = [
    ["core logic", ["core/src/mail/render.rs"], "+let a = 1;", false],
    ["frontend only", ["frontend/src/App.tsx"], "", false],
    ["desktop code without platform branches", ["desktop/src/main.rs"], "+commands::emails_move,", false],
    ["the desktop command list", ["desktop/build.rs"], '+"emails_move",', false],
    ["a crate manifest", ["desktop/Cargo.toml"], "", false],
    ["dependencies", ["Cargo.lock"], "", true],
    ["toolchain", ["rust-toolchain.toml"], "", true],
    ["build settings", [".cargo/config.toml"], "", true],
    ["nextest settings", [".config/nextest.toml"], "", true],
    ["CI workflow", [".github/workflows/ci.yml"], "", true],
    ["scripts", ["package.json"], "", true],
    ["the Linux build dependencies", ["scripts/install-linux-build-deps.sh"], "", true],
    ["a nested package manifest", ["frontend/package.json"], "", false],
    ["an added platform branch", ["core/src/net/a.rs"], "+#[cfg(windows)]\n+fn pipe() {}", true],
    ["a change next to a platform attribute", ["desktop/src/tray.rs"], ' #[cfg(target_os = "macos")]\n-fn a() {}\n+fn b() {}', true],
    ["target_os in cfg!", ["core/src/net/a.rs"], '+if cfg!(target_os = "macos") {}', true],
    ["nested cfg", ["core/src/net/a.rs"], "+#[cfg(all(test, not(unix)))]", true],
    ["a removed platform branch", ["core/src/net/a.rs"], "-#[cfg(unix)]", true],
    ["cfg on something else", ["core/src/net/a.rs"], "+#[cfg(test)]\n+#[cfg_attr(test, derive(Debug))]", false],
    ["no files", [], "", true],
  ];
  for (const [name, files, diff, platform] of cases) {
    test(name, () => expect(platformScope(files, diff)).toBe(platform));
  }
});

describe("check-change-scope", () => {
  const dir = mkdtempSync(join(tmpdir(), "mailx-change-scope-test-"));
  afterAll(() => rmSync(dir, { recursive: true, force: true }));
  const git = gitIn(dir);
  const commit = () => {
    git(["add", "-A"]);
    git(["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "-q", "-m", "c"]);
    return git(["rev-parse", "HEAD"]).trim();
  };
  const run = (range) => Bun.spawnSync([process.execPath, resolve(import.meta.dirname, "check-change-scope.mjs"), range], { cwd: dir });

  test("a file moved from the application into the website is code", () => {
    git(["init", "-q", "-b", "main"]);
    mkdirSync(join(dir, "core"));
    mkdirSync(join(dir, "website"));
    writeFileSync(join(dir, "core/a.rs"), "fn main() {}\n".repeat(20));
    const base = commit();
    renameSync(join(dir, "core/a.rs"), join(dir, "website/a.rs"));
    const head = commit();
    expect(run(`${base}...${head}`).stdout.toString()).toContain("scope=code\n");
    writeFileSync(join(dir, "website/中文.md"), "x\n");
    const next = commit();
    expect(run(`${head}..${next}`).stdout.toString()).toContain("scope=site\nwebsite=true\nsite-only=true\n");
  });

  test("a Rust change reports whether it touches platform code", () => {
    mkdirSync(join(dir, "core/src"), { recursive: true });
    const filler = Array.from({ length: 20 }, (_, i) => `fn f${i}() {}\n`).join("");
    writeFileSync(join(dir, "core/src/net.rs"), `#[cfg(windows)]\nfn pipe() {}\n${filler}fn plain() {}\n`);
    const base = commit();
    writeFileSync(join(dir, "core/src/net.rs"), `#[cfg(windows)]\nfn pipe() { 1; }\n${filler}fn plain() {}\n`);
    const near = commit();
    expect(run(`${base}...${near}`).stdout.toString()).toContain("scope=code\nwebsite=false\nsite-only=false\nplatform=true\n");
    writeFileSync(join(dir, "core/src/net.rs"), `#[cfg(windows)]\nfn pipe() { 1; }\n${filler}fn plain() { 1; }\n`);
    const far = commit();
    expect(run(`${near}...${far}`).stdout.toString()).toContain("platform=false\n");
  });

  test("a range that cannot be read fails", () => {
    expect(run("missing...HEAD").exitCode).not.toBe(0);
  });
});
