// Which checks a set of changed files needs. Anything not listed here counts as
// application code, so a new path is always checked in full until it is added.

/** Only the website reads these; no application build or test does. */
const SITE = /^(website\/|docs\/guides\/|docs\/assets\/screenshots\/)/;

/** Documentation and text that nothing builds. */
const DOCS = /^(docs\/.*\.(md|webp|png|jpg|svg)|[^/]+\.md|mobile\/CHANGELOG\.md$|LICENSE|\.github\/ISSUE_TEMPLATE\/.*\.md|\.github\/pull_request_template\.md)$/;

/** Everything the website is built from, including files the application shares. */
const SITE_INPUT = /^(website\/|docs\/guides\/|docs\/assets\/screenshots\/|branding\/|frontend\/public\/|CHANGELOG\.md$|package\.json$|bun\.lock$|\.github\/workflows\/(ci|website)\.yml$)/;

/**
 * - `code`: something may affect the application; run everything.
 * - `site`: website files, possibly with documentation; the website checks suffice.
 * - `docs`: documentation only.
 * `siteOnly` is the stricter answer for main: every file belongs to the website.
 * `website` says whether the website has to be built, whatever the scope.
 */
export function changeScope(files) {
  const website = files.some((file) => SITE_INPUT.test(file));
  if (files.length === 0) return { scope: "code", website: true, siteOnly: false };
  const siteOnly = files.every((file) => SITE.test(file));
  if (!files.every((file) => SITE.test(file) || DOCS.test(file))) return { scope: "code", website, siteOnly: false };
  return { scope: files.some((file) => SITE.test(file)) ? "site" : "docs", website, siteOnly };
}

/**
 * Paths that change how every platform builds and tests: dependencies, the
 * toolchain, build settings and the CI itself. A pull request touching one runs
 * the full Rust suite on every platform instead of only on Linux. Ordinary code
 * in `desktop/` or the build scripts is not listed: clippy compiles it on every
 * platform anyway, and the tests run there after merging.
 */
const PLATFORM =
  /^(Cargo\.lock|rust-toolchain\.toml|package\.json|\.config\/nextest\.toml|\.github\/workflows\/ci\.yml)$|^(\.cargo\/|scripts\/(mcp-sidecar|install-linux-build-deps))/;

/** Conditional compilation on the operating system: `cfg(windows)`, `cfg!(target_os = "macos")`, ... */
const PLATFORM_CFG = /\bcfg!?\s*\([^)]*\b(windows|unix|target_os|target_family|target_arch|target_env)\b/;

/** Generated TypeScript bindings emitted from Rust types (`bun run types:generate`). */
const FRONTEND_GENERATED = /^frontend\/src\/generated\//;

/** Frontend fixture files directly embedded into `mailx-core` via `include_str!`. */
const FRONTEND_RUST_EMBEDDED = /^frontend\/src\/features\/mail\/__fixtures__\/mailto-vectors\.json$/;

/** Server host and container packaging files. */
const SERVER_HOST = /^(server\/|docker\/|Dockerfile$|\.dockerignore$|compose(\.[^/]+)?\.ya?ml$)/;

/** Mobile host and FFI bridge files. */
const MOBILE_HOST = /^(mobile-ffi\/|mobile\/|scripts\/build-mobile-(ios|android)-rust\.mjs$)/;

/**
 * Files that warrant building the full server Docker image in CI.
 * Shared `core/` / `host-rpc/` / `locales/` edits are already compiled against
 * `mailx-server` by workspace clippy and tests, so PRs that only touch those
 * skip the expensive multi-stage `--release` Docker build. Member `Cargo.toml`
 * manifests remain included because `Dockerfile` copies them explicitly to
 * pre-build the workspace dependency layer.
 */
const SERVER_DOCKER =
  /^(server\/|docker\/|Dockerfile$|\.dockerignore$|compose(\.[^/]+)?\.ya?ml$|Cargo\.toml$|(core|host-rpc|desktop|mcp-server|mcp-bridge|mobile-ffi)\/Cargo\.toml$|Cargo\.lock$|rust-toolchain\.toml$|package\.json$|bun\.lock$|\.github\/workflows\/ci\.yml$)/;

/** Code paths that never affect `mobile-ffi` iOS compilation (excluding `PLATFORM` files). */
const NON_MOBILE_IOS_CODE =
  /^(desktop\/|mcp-server\/|mcp-bridge\/|frontend\/|locales\/|branding\/|scripts\/|\.github\/|bun\.lock$)/;

/** Files that can affect `mobile/` TypeScript checks (`mobile:typecheck` / `mobile:test`). */
const MOBILE_TS =
  /^(mobile\/|frontend\/src\/generated\/|frontend\/src\/lib\/core-rpc-client\.ts$|frontend\/src\/assets\/providers\/|locales\/|\.github\/workflows\/ci\.yml$|package\.json$)/;

/** Backend/host-only code paths that cannot affect the `frontend/` UI check suite. */
const NON_FRONTEND_CODE =
  /^(core\/|host-rpc\/|desktop\/|mcp-server\/|mcp-bridge\/|server\/|docker\/|mobile-ffi\/|mobile\/|Dockerfile$|\.dockerignore$|compose(\.[^/]+)?\.ya?ml$|Cargo\.toml$|Cargo\.lock$|rust-toolchain\.toml$|\.cargo\/|\.config\/nextest\.toml$|scripts\/lib\/(linux-builder\.Dockerfile|check-linux-elf\.py)$|scripts\/(mcp-sidecar|build-linux-installers|build-mobile-(ios|android)-rust\.mjs$|install-linux-build-deps|prepare-linux-appimage|check-linux-installers|check-linux-appimage|smoke-linux-appimage|test-windows-touchpad))/;

/** Workspace-wide Rust inputs whose changes require running the full `--workspace` suite. */
const WORKSPACE_RUST_INPUT =
  /^(core\/|frontend\/src\/features\/mail\/__fixtures__\/mailto-vectors\.json$|locales\/[^/]+\/(notifications|composeTemplates)\.json$|Cargo\.toml$|Cargo\.lock$|rust-toolchain\.toml$|\.cargo\/|\.config\/nextest\.toml$|\.github\/workflows\/ci\.yml$|package\.json$)/;

/** Shared desktop/MCP icon assets consumed by both `mailx-desktop` and `mailx-mcp-bridge`. */
const MCP_BRIDGE_ICON_INPUT = /^(desktop\/icons\/mcp\/|branding\/)/;

const DESKTOP_RUST_INPUT =
  /^(desktop\/|branding\/|locales\/[^/]+\/desktop\.json$|scripts\/lib\/(linux-builder\.Dockerfile|check-linux-elf\.py)$|scripts\/(build-linux-installers|install-linux-build-deps|prepare-linux-appimage|check-linux-installers|check-linux-appimage|smoke-linux-appimage|test-windows-touchpad|macos-dev-|check-macos-sdk|check-windows-binaries|updater-manifest))/;

const NON_RUST_KNOWN_CODE = /^(frontend\/src\/generated\/|locales\/|bun\.lock$|scripts\/|\.github\/)/;

/** Canonical workspace crate order for deterministic CLI/CI output. */
const WORKSPACE_PACKAGES = [
  "mailx-core",
  "mailx-host-rpc",
  "mailx-desktop",
  "mailx-mcp-server",
  "mailx-mcp-bridge",
  "mailx-mobile-ffi",
  "mailx-server",
];

function isNonCode(file) {
  return SITE.test(file) || DOCS.test(file);
}

function isPureFrontend(file) {
  return file.startsWith("frontend/") && !FRONTEND_GENERATED.test(file) && !FRONTEND_RUST_EMBEDDED.test(file);
}

/**
 * Orthogonal host/target scopes for code changes:
 * - `frontend`: false only when every changed code file is backend/host-only
 *   (repo guardrails still run, and Ubuntu Rust runs `types:check`).
 * - `rust`: false only when every changed code file is purely inside `frontend/`
 *   (excluding `frontend/src/generated/`) or non-code docs/site files.
 * - `desktopMatrix`: false when every changed file is confined to non-code,
 *   pure `frontend/`, server/Docker, or mobile files.
 * - `mobileIos`: true when `core/`, `host-rpc/`, `mobile-ffi/`, `mobile/`,
 *   `PLATFORM`, or any unknown code file changed.
 * - `mobileTs`: true when `mobile/`, shared TypeScript/provider/locale inputs, or CI manifests changed.
 * - `serverDocker`: true when server/Docker or root build manifests used by
 *   `Dockerfile` changed.
 */
export function hostScopes(files) {
  if (files.length === 0) {
    return {
      frontend: true,
      rust: true,
      desktopMatrix: true,
      mobileIos: true,
      mobileTs: true,
      serverDocker: true,
    };
  }
  const codeFiles = files.filter((file) => !isNonCode(file));
  if (codeFiles.length === 0) {
    return {
      frontend: false,
      rust: false,
      desktopMatrix: false,
      mobileIos: false,
      mobileTs: false,
      serverDocker: false,
    };
  }
  const frontend = !codeFiles.every((file) => NON_FRONTEND_CODE.test(file));
  const rust = !codeFiles.every(isPureFrontend);
  const desktopMatrix = !codeFiles.every(
    (file) => isPureFrontend(file) || SERVER_HOST.test(file) || MOBILE_HOST.test(file),
  );
  const mobileIos = codeFiles.some(
    (file) =>
      PLATFORM.test(file) ||
      (!SERVER_HOST.test(file) && !NON_MOBILE_IOS_CODE.test(file)),
  );
  const mobileTs = codeFiles.some((file) => MOBILE_TS.test(file));
  const serverDocker = codeFiles.some((file) => SERVER_DOCKER.test(file));
  return { frontend, rust, desktopMatrix, mobileIos, mobileTs, serverDocker };
}

/**
 * Narrowed Cargo package list for Rust tests based on the workspace's one-way
 * dependency graph (`core` -> `host-rpc` / `mcp-server` -> host crates).
 *
 * Returns:
 * - `["workspace"]` when any core/workspace-wide or unrecognized code file changed (fail-safe);
 * - `[]` when no Rust crate's tests can be affected;
 * - a canonical ordered list of affected Cargo package names otherwise.
 */
export function rustTestPackages(files) {
  if (files.length === 0) return ["workspace"];
  const relevant = files.filter((file) => !isNonCode(file) && !isPureFrontend(file));
  if (relevant.length === 0) return [];

  const packages = new Set();
  for (const file of relevant) {
    if (WORKSPACE_RUST_INPUT.test(file)) {
      return ["workspace"];
    }
    if (file.startsWith("host-rpc/")) {
      packages.add("mailx-host-rpc");
      packages.add("mailx-desktop");
      packages.add("mailx-server");
      packages.add("mailx-mobile-ffi");
    } else if (file.startsWith("mcp-server/")) {
      packages.add("mailx-mcp-server");
      packages.add("mailx-mcp-bridge");
      packages.add("mailx-desktop");
      packages.add("mailx-server");
    } else if (file.startsWith("mcp-bridge/") || /^scripts\/mcp-sidecar/.test(file)) {
      packages.add("mailx-mcp-bridge");
      packages.add("mailx-desktop");
    } else if (MCP_BRIDGE_ICON_INPUT.test(file)) {
      packages.add("mailx-mcp-bridge");
      packages.add("mailx-desktop");
    } else if (DESKTOP_RUST_INPUT.test(file)) {
      packages.add("mailx-desktop");
    } else if (SERVER_HOST.test(file)) {
      packages.add("mailx-server");
    } else if (MOBILE_HOST.test(file)) {
      packages.add("mailx-mobile-ffi");
    } else if (NON_RUST_KNOWN_CODE.test(file)) {
      // Known non-Rust code path (e.g. non-embedded locales, JS scripts, generated TS).
    } else {
      // Unknown code path: fail safe and run the full workspace test suite.
      return ["workspace"];
    }
  }
  return WORKSPACE_PACKAGES.filter((pkg) => packages.has(pkg));
}

/**
 * Whether a change needs the full Rust suite on every platform: a platform path
 * changed, or the changed Rust lines or the lines around them (`diff`, see
 * {@link rustDiff}) branch on the platform. Whole files are not checked: a few
 * files that every feature touches, like the desktop entry point, also hold a
 * platform branch somewhere.
 */
export function platformScope(files, diff) {
  if (files.length === 0 || files.some((file) => PLATFORM.test(file))) return true;
  return PLATFORM_CFG.test(diff);
}

/** Renames are split, so a file moved out of the application still counts as code. */
export function changedFiles(git, range) {
  return git(["diff", "--name-only", "--no-renames", "-z", range]).split("\0").filter(Boolean);
}

/**
 * The changed lines of Rust files with five lines around each change, for
 * {@link platformScope}: enough to see the attribute on an item that changed.
 */
export function rustDiff(git, range) {
  return git(["diff", "--no-renames", "--no-color", "-U5", range, "--", "*.rs"])
    .split("\n")
    .filter((line) => /^[-+ ]/.test(line) && !line.startsWith("---") && !line.startsWith("+++"))
    .join("\n");
}
