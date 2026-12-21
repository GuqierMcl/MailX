import { describe, expect, test } from "bun:test";
import { parseArgs, planChangedTests } from "./test-changed.mjs";

describe("parseArgs", () => {
  test("parses flags and range", () => {
    expect(parseArgs([])).toEqual({ base: "", range: "", dryRun: false });
    expect(parseArgs(["--dry-run", "--base", "HEAD~2"])).toEqual({ base: "HEAD~2", range: "", dryRun: true });
    expect(parseArgs(["origin/main...HEAD", "--dry-run"])).toEqual({
      base: "",
      range: "origin/main...HEAD",
      dryRun: true,
    });
  });

  test("rejects unknown flags", () => {
    expect(() => parseArgs(["--bogus"])).toThrow("Unknown argument");
  });
});

describe("planChangedTests", () => {
  const alwaysExists = () => true;

  test("skips everything for docs-only changes", () => {
    expect(planChangedTests(["README.md", "docs/architecture/overview.md"], { fileExists: alwaysExists })).toEqual([]);
  });

  test("runs only website check for site-only changes", () => {
    expect(planChangedTests(["website/src/pages/en/index.astro"], { fileExists: alwaysExists })).toEqual([
      { label: "Website checks", command: "bun", args: ["run", "site:check"] },
    ]);
  });

  test("includes website check when website and frontend code both change", () => {
    expect(
      planChangedTests(["website/src/pages/en/index.astro", "frontend/src/features/mail/view.tsx"], {
        fileExists: alwaysExists,
      }).map((s) => s.args),
    ).toEqual([
      ["run", "site:check"],
      ["run", "--cwd", "frontend", "vitest", "related", "--run", "--passWithNoTests", "src/features/mail/view.tsx"],
    ]);
  });

  test("uses vitest related for scoped frontend edits without touching Rust", () => {
    const plan = planChangedTests(["frontend/src/features/mail/view.tsx"], { fileExists: alwaysExists });
    expect(plan).toEqual([
      {
        label: "Frontend related tests (1 file)",
        command: "bun",
        args: ["run", "--cwd", "frontend", "vitest", "related", "--run", "--passWithNoTests", "src/features/mail/view.tsx"],
      },
    ]);
  });

  test("falls back to full frontend tests when vitest config or locales change", () => {
    const plan = planChangedTests(["frontend/vitest.config.ts"], { fileExists: alwaysExists });
    expect(plan).toEqual([{ label: "Frontend tests (full)", command: "bun", args: ["run", "frontend:test"] }]);
  });

  test("runs only mailx-server tests when only server/ changes", () => {
    const plan = planChangedTests(["server/src/auth/mod.rs"], { hasNextest: true, fileExists: alwaysExists });
    expect(plan).toEqual([
      {
        label: "Rust tests (nextest: mailx-server)",
        command: "cargo",
        args: ["nextest", "run", "--locked", "-p", "mailx-server"],
      },
    ]);
  });

  test("prepares placeholder sidecar and runs only mailx-desktop for desktop-only changes", () => {
    const plan = planChangedTests(["desktop/src/tray.rs"], { hasNextest: false, fileExists: alwaysExists });
    expect(plan).toEqual([
      { label: "Prepare placeholder MCP sidecar", command: "bun", args: ["scripts/mcp-sidecar.mjs", "--placeholder"] },
      {
        label: "Rust tests (cargo test: mailx-desktop)",
        command: "cargo",
        args: ["test", "--locked", "-p", "mailx-desktop"],
      },
    ]);
  });

  test("runs host-rpc and its direct host dependents without mailx-core", () => {
    const plan = planChangedTests(["host-rpc/src/accounts.rs"], { hasNextest: true, fileExists: alwaysExists });
    expect(plan.map((s) => s.args)).toEqual([
      ["scripts/mcp-sidecar.mjs", "--placeholder"],
      ["nextest", "run", "--locked", "-p", "mailx-host-rpc", "-p", "mailx-desktop", "-p", "mailx-mobile-ffi", "-p", "mailx-server"],
    ]);
  });

  test("runs workspace Rust tests when core/ changes", () => {
    const plan = planChangedTests(["core/src/app.rs"], { hasNextest: true, fileExists: alwaysExists });
    expect(plan.map((s) => s.args)).toEqual([
      ["scripts/mcp-sidecar.mjs", "--placeholder"],
      ["nextest", "run", "--locked", "--workspace"],
    ]);
  });
});
