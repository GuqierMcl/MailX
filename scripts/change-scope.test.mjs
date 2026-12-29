import { afterAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { changeScope, hostScopes, platformScope, rustTestPackages } from "./lib/change-scope.mjs";
import { gitIn } from "./lib/release-pr.mjs";

describe("changeScope", () => {
  const cases = [
    [["website/src/pages/en/index.astro"], "site", true, true],
    [["website/package.json", "docs/guides/en/index.md", "docs/assets/screenshots/en/inbox-dark.webp"], "site", true, true],
    [["website/README.md", "docs/architecture/overview.md"], "site", true, false],
    [["README.md", "docs/architecture/overview.md"], "docs", false, false],
    [["CHANGELOG.md"], "docs", true, false],
    [["mobile/CHANGELOG.md"], "docs", false, false],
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

describe("hostScopes", () => {
  const cases = [
    ["frontend-only", ["frontend/src/App.tsx"], { frontend: true, rust: false, desktopMatrix: false, mobileIos: false, mobileTs: false, serverDocker: false }],
    [
      "frontend plus docs and website",
      ["frontend/src/features/mail/view.tsx", "docs/architecture/ui-design.md", "website/src/pages/en/index.astro"],
      { frontend: true, rust: false, desktopMatrix: false, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "shared core-rpc-client",
      ["frontend/src/lib/core-rpc-client.ts"],
      { frontend: true, rust: false, desktopMatrix: false, mobileIos: false, mobileTs: true, serverDocker: false },
    ],
    [
      "frontend/src/generated",
      ["frontend/src/generated/accounts.ts"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: true, serverDocker: false },
    ],
    [
      "locales",
      ["locales/en/notifications.json"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: true, serverDocker: false },
    ],
    [
      "branding",
      ["branding/logo.svg"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "desktop-only",
      ["desktop/src/main.rs"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "Linux installer builder script and Dockerfile",
      ["scripts/build-linux-installers.sh", "scripts/lib/linux-builder.Dockerfile"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "mcp-server and mcp-bridge",
      ["mcp-server/src/handler.rs", "mcp-bridge/src/main.rs"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "server-only",
      ["server/src/main.rs"],
      { frontend: false, rust: true, desktopMatrix: false, mobileIos: false, mobileTs: false, serverDocker: true },
    ],
    [
      "Dockerfile, docker/, .dockerignore and compose.example.yaml",
      ["Dockerfile", "docker/entrypoint.sh", ".dockerignore", "compose.example.yaml", "docs/architecture/web-server.md"],
      { frontend: false, rust: true, desktopMatrix: false, mobileIos: false, mobileTs: false, serverDocker: true },
    ],
    [
      "server plus frontend",
      ["server/src/routes.rs", "frontend/src/App.tsx"],
      { frontend: true, rust: true, desktopMatrix: false, mobileIos: false, mobileTs: false, serverDocker: true },
    ],
    [
      "mobile-ffi-only",
      ["mobile-ffi/src/lib.rs"],
      { frontend: false, rust: true, desktopMatrix: false, mobileIos: true, mobileTs: false, serverDocker: false },
    ],
    [
      "mobile-only",
      ["mobile/modules/mailx-core/ios/MailxCoreModule.swift", "docs/architecture/mobile.md"],
      { frontend: false, rust: true, desktopMatrix: false, mobileIos: true, mobileTs: true, serverDocker: false },
    ],
    [
      "mobile screen only",
      ["mobile/app/index.tsx"],
      { frontend: false, rust: true, desktopMatrix: false, mobileIos: true, mobileTs: true, serverDocker: false },
    ],
    [
      "core shared crate",
      ["core/src/lib.rs"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: false, serverDocker: false },
    ],
    [
      "host-rpc shared crate",
      ["host-rpc/src/accounts.rs"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: false, serverDocker: false },
    ],
    [
      "CI workflow",
      [".github/workflows/ci.yml"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: true, serverDocker: true },
    ],
    [
      "Cargo.lock and rust-toolchain.toml",
      ["Cargo.lock", "rust-toolchain.toml"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: false, serverDocker: true },
    ],
    [
      "package.json",
      ["package.json"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: true, serverDocker: true },
    ],
    [
      "bun.lock",
      ["bun.lock"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: true },
    ],
    [
      "Cargo.toml",
      ["Cargo.toml"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: false, serverDocker: true },
    ],
    [
      "non-platform script",
      ["scripts/check-change-scope.mjs"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "unknown root code file",
      ["custom-crate/src/lib.rs"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: false, serverDocker: false },
    ],
    [
      "desktop member Cargo.toml affects Docker dependency pre-build",
      ["desktop/Cargo.toml"],
      { frontend: false, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: true },
    ],
    [
      "mailto shared fixture embedded by mailx-core",
      ["frontend/src/features/mail/__fixtures__/mailto-vectors.json"],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "docs-only",
      ["README.md", "docs/architecture/overview.md"],
      { frontend: false, rust: false, desktopMatrix: false, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "site-only",
      ["website/src/pages/en/index.astro", "docs/guides/en/index.md"],
      { frontend: false, rust: false, desktopMatrix: false, mobileIos: false, mobileTs: false, serverDocker: false },
    ],
    [
      "no files (fail-safe)",
      [],
      { frontend: true, rust: true, desktopMatrix: true, mobileIos: true, mobileTs: true, serverDocker: true },
    ],
  ];
  for (const [name, files, expected] of cases) {
    test(name, () => expect(hostScopes(files)).toEqual(expected));
  }
});

describe("rustTestPackages", () => {
  const cases = [
    ["no files (fail-safe)", [], ["workspace"]],
    ["docs-only", ["README.md", "docs/architecture/overview.md"], []],
    ["frontend-only", ["frontend/src/App.tsx"], []],
    ["non-embedded locale", ["locales/en/settings.json"], []],
    ["generated TS", ["frontend/src/generated/accounts.ts"], []],
    ["JS script", ["scripts/check-i18n.mjs"], []],
    ["desktop-only", ["desktop/src/main.rs"], ["mailx-desktop"]],
    ["mcp icon asset shared with bridge", ["desktop/icons/mcp/mailx-mcp.ico"], ["mailx-desktop", "mailx-mcp-bridge"]],
    ["branding shared with bridge", ["branding/logo.svg"], ["mailx-desktop", "mailx-mcp-bridge"]],
    ["mailto fixture embedded by core", ["frontend/src/features/mail/__fixtures__/mailto-vectors.json"], ["workspace"]],
    ["desktop embedded locale", ["locales/zh-CN/desktop.json"], ["mailx-desktop"]],
    ["server-only", ["server/src/main.rs"], ["mailx-server"]],
    ["docker entrypoint", ["docker/entrypoint.sh"], ["mailx-server"]],
    ["mobile-ffi-only", ["mobile-ffi/src/lib.rs"], ["mailx-mobile-ffi"]],
    ["mobile rust build scripts", ["scripts/build-mobile-android-rust.mjs", "scripts/build-mobile-ios-rust.mjs"], ["mailx-mobile-ffi"]],
    ["mcp-bridge-only", ["mcp-bridge/src/main.rs"], ["mailx-desktop", "mailx-mcp-bridge"]],
    ["mcp-server-only", ["mcp-server/src/handler.rs"], ["mailx-desktop", "mailx-mcp-server", "mailx-mcp-bridge", "mailx-server"]],
    ["host-rpc-only", ["host-rpc/src/accounts.rs"], ["mailx-host-rpc", "mailx-desktop", "mailx-mobile-ffi", "mailx-server"]],
    ["desktop + server", ["desktop/src/tray.rs", "server/src/api/mod.rs"], ["mailx-desktop", "mailx-server"]],
    ["core shared crate", ["core/src/app.rs"], ["workspace"]],
    ["core embedded locale", ["locales/en/notifications.json"], ["workspace"]],
    ["Cargo.lock", ["Cargo.lock"], ["workspace"]],
    ["unknown root code path (fail-safe)", ["custom-crate/src/lib.rs"], ["workspace"]],
  ];
  for (const [name, files, expected] of cases) {
    test(name, () => expect(rustTestPackages(files)).toEqual(expected));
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
    const farOut = run(`${near}...${far}`).stdout.toString();
    expect(farOut).toContain("platform=false\n");
    expect(farOut).toContain("frontend=false\nrust=true\ndesktop_matrix=true\nmobile_ios=true\nmobile_ts=false\nserver_docker=false\nrust_packages=workspace\n");
  });

  test("CLI emits narrowed host scopes for frontend-only and server-only commits", () => {
    mkdirSync(join(dir, "frontend/src"), { recursive: true });
    mkdirSync(join(dir, "server/src"), { recursive: true });
    writeFileSync(join(dir, "frontend/src/App.tsx"), "export const a = 1;\n");
    const c1 = commit();
    writeFileSync(join(dir, "frontend/src/App.tsx"), "export const a = 2;\n");
    const c2 = commit();
    expect(run(`${c1}...${c2}`).stdout.toString()).toContain(
      "scope=code\nwebsite=false\nsite-only=false\nplatform=false\nfrontend=true\nrust=false\ndesktop_matrix=false\nmobile_ios=false\nmobile_ts=false\nserver_docker=false\nrust_packages=none\n",
    );
    writeFileSync(join(dir, "server/src/main.rs"), "fn main() {}\n");
    const c3 = commit();
    expect(run(`${c2}...${c3}`).stdout.toString()).toContain(
      "scope=code\nwebsite=false\nsite-only=false\nplatform=false\nfrontend=false\nrust=true\ndesktop_matrix=false\nmobile_ios=false\nmobile_ts=false\nserver_docker=true\nrust_packages=mailx-server\n",
    );
  });

  test("a range that cannot be read fails", () => {
    expect(run("missing...HEAD").exitCode).not.toBe(0);
  });
});
