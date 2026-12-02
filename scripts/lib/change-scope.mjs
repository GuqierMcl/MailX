// Which checks a set of changed files needs. Anything not listed here counts as
// application code, so a new path is always checked in full until it is added.

/** Only the website reads these; no application build or test does. */
const SITE = /^(website\/|docs\/guides\/|docs\/assets\/screenshots\/)/;

/** Documentation and text that nothing builds. */
const DOCS = /^(docs\/.*\.(md|webp|png|jpg|svg)|[^/]+\.md|LICENSE|\.github\/ISSUE_TEMPLATE\/.*\.md|\.github\/pull_request_template\.md)$/;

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
