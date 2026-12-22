// Run only the tests affected by the current branch / working-tree changes.
//
//   bun run test:changed                    # diff against origin/main (or main / HEAD) + untracked files
//   bun run test:changed --base HEAD~1      # compare against an explicit git ref
//   bun run test:changed --dry-run          # print planned commands without executing them
//   bun run test:changed origin/main...HEAD # inspect an explicit git diff range
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { changeScope, hostScopes, rustTestPackages } from "./lib/change-scope.mjs";
import { gitIn } from "./lib/release-pr.mjs";

const root = resolve(import.meta.dirname, "..");

const FRONTEND_FULL_TEST_INPUT =
  /^(package\.json$|bun\.lock$|frontend\/package\.json$|frontend\/vite\.config\.ts$|frontend\/vitest\.config\.ts$|frontend\/tsconfig.*\.json$|frontend\/src\/test\/|locales\/|\.github\/workflows\/ci\.yml$)/;

const SCRIPT_TEST_INPUT = /^(scripts\/|package\.json$)/;

export function parseArgs(args) {
  const options = { base: "", range: "", dryRun: false };
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--dry-run") {
      options.dryRun = true;
    } else if (arg === "--base" && args[i + 1]) {
      options.base = args[++i];
    } else if (arg === "-h" || arg === "--help") {
      options.help = true;
    } else if (!arg.startsWith("-") && !options.range) {
      options.range = arg;
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

/**
 * Computes the minimal ordered list of test commands for `files`.
 *
 * Each command entry is `{ label, command, args }`.
 */
export function planChangedTests(
  files,
  { hasNextest = false, fileExists = (relativePath) => existsSync(resolve(root, relativePath)) } = {},
) {
  if (files.length === 0) return [];
  const { scope, website } = changeScope(files);
  if (scope === "docs") return [];

  const commands = [];
  if (scope === "site") {
    commands.push({ label: "Website checks", command: "bun", args: ["run", "site:check"] });
    return commands;
  }
  if (website) {
    commands.push({ label: "Website checks", command: "bun", args: ["run", "site:check"] });
  }

  const scopes = hostScopes(files);
  if (files.some((file) => SCRIPT_TEST_INPUT.test(file))) {
    commands.push({ label: "Repository script tests", command: "bun", args: ["test", "./scripts/"] });
  }

  if (scopes.frontend) {
    const needsFullFrontend = files.some((file) => FRONTEND_FULL_TEST_INPUT.test(file));
    const relatedFiles = files
      .filter((file) => file.startsWith("frontend/src/") && fileExists(file))
      .map((file) => file.slice("frontend/".length));

    if (needsFullFrontend || relatedFiles.length === 0) {
      commands.push({ label: "Frontend tests (full)", command: "bun", args: ["run", "frontend:test"] });
    } else {
      commands.push({
        label: `Frontend related tests (${relatedFiles.length} file${relatedFiles.length === 1 ? "" : "s"})`,
        command: "bun",
        args: ["run", "--cwd", "frontend", "vitest", "related", "--run", "--passWithNoTests", ...relatedFiles],
      });
    }
  }

  if (scopes.mobileTs) {
    commands.push({ label: "Mobile TypeScript tests", command: "bun", args: ["run", "mobile:test"] });
  }

  if (scopes.rust) {
    const packages = rustTestPackages(files);
    if (packages.length > 0) {
      const isWorkspace = packages.length === 1 && packages[0] === "workspace";
      if (isWorkspace || packages.includes("mailx-desktop")) {
        commands.push({
          label: "Prepare placeholder MCP sidecar",
          command: "bun",
          args: ["scripts/mcp-sidecar.mjs", "--placeholder"],
        });
      }
      const cargoBase = hasNextest ? ["nextest", "run", "--locked"] : ["test", "--locked"];
      const pkgArgs = isWorkspace ? ["--workspace"] : packages.flatMap((pkg) => ["-p", pkg]);
      commands.push({
        label: isWorkspace
          ? `Rust tests (${hasNextest ? "nextest" : "cargo test"}, workspace)`
          : `Rust tests (${hasNextest ? "nextest" : "cargo test"}: ${packages.join(", ")})`,
        command: "cargo",
        args: [...cargoBase, ...pkgArgs],
      });
    } else if (files.some((file) => file.startsWith("frontend/src/generated/"))) {
      commands.push({ label: "Check generated Rust DTO types", command: "bun", args: ["run", "types:check"] });
    }
  }

  return commands;
}

function detectNextest() {
  const probe = spawnSync("cargo", ["nextest", "--version"], { stdio: "ignore" });
  return !probe.error && probe.status === 0;
}

function resolveDefaultBase(git) {
  for (const candidate of ["origin/main", "main"]) {
    try {
      return git(["merge-base", "HEAD", candidate]).trim();
    } catch {
      // Try next fallback.
    }
  }
  return "HEAD";
}

function collectChangedFiles(git, options) {
  if (options.range) {
    return git(["diff", "--name-only", "--no-renames", "-z", options.range]).split("\0").filter(Boolean);
  }
  const base = options.base || resolveDefaultBase(git);
  const diffFiles = git(["diff", "--name-only", "--no-renames", "-z", base]).split("\0").filter(Boolean);
  const untracked = git(["ls-files", "--others", "--exclude-standard", "-z"]).split("\0").filter(Boolean);
  return [...new Set([...diffFiles, ...untracked])].sort();
}

function runCommand(step) {
  console.log(`\n==> ${step.label}: ${step.command} ${step.args.join(" ")}`);
  const result = spawnSync(step.command, step.args, { cwd: root, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

if (import.meta.main) {
  try {
    const options = parseArgs(process.argv.slice(2));
    if (options.help) {
      console.log("Usage: bun run test:changed [--base <ref> | <range>] [--dry-run]");
      process.exit(0);
    }
    const git = gitIn(root);
    const files = collectChangedFiles(git, options);
    if (files.length === 0) {
      console.log("No changed files detected; nothing to run.");
      process.exit(0);
    }
    const hasNextest = detectNextest();
    const steps = planChangedTests(files, { hasNextest });
    if (steps.length === 0) {
      console.log(`Detected ${files.length} changed file(s) (docs/non-test scope); no tests needed.`);
      process.exit(0);
    }
    console.log(`Changed files (${files.length}): ${files.slice(0, 10).join(", ")}${files.length > 10 ? ", ..." : ""}`);
    if (options.dryRun) {
      for (const step of steps) {
        console.log(`[dry-run] ${step.label}: ${step.command} ${step.args.join(" ")}`);
      }
      process.exit(0);
    }
    for (const step of steps) {
      runCommand(step);
    }
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
