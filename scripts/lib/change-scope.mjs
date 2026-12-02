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
 * Paths whose behaviour can differ between operating systems, or that change how
 * every platform builds and tests. A pull request touching one runs the full Rust
 * suite on every platform instead of only on Linux.
 */
const PLATFORM =
  /^(desktop\/|mcp-server\/|mcp-bridge\/|core\/(Cargo\.toml|build\.rs)$|core\/src\/(settings|storage|tools\/attachments)(\/|\.rs$)|Cargo\.(toml|lock)$|rust-toolchain\.toml$|\.cargo\/|\.config\/nextest\.toml$|package\.json$|scripts\/(mcp-sidecar|install-linux-build-deps)|\.github\/workflows\/ci\.yml$)/;

/** Conditional compilation on the operating system: `cfg(windows)`, `cfg!(target_os = "macos")`, ... */
const PLATFORM_CFG = /\bcfg!?\s*\([^)]*\b(windows|unix|target_os|target_family|target_arch|target_env)\b/;

/**
 * Whether a change needs the full Rust suite on every platform: a platform path
 * changed, or a Rust file that branches on the platform, before or after the change.
 * `read(file)` returns the file's current text, or null when it no longer exists;
 * `removed` is the text the change removed from Rust files.
 */
export function platformScope(files, read, removed) {
  if (files.length === 0 || files.some((file) => PLATFORM.test(file))) return true;
  if (PLATFORM_CFG.test(removed)) return true;
  return files.some((file) => file.endsWith(".rs") && PLATFORM_CFG.test(read(file) ?? ""));
}

/** Renames are split, so a file moved out of the application still counts as code. */
export function changedFiles(git, range) {
  return git(["diff", "--name-only", "--no-renames", "-z", range]).split("\0").filter(Boolean);
}

/** The lines a change removed from Rust files, for {@link platformScope}. */
export function removedRust(git, range) {
  return git(["diff", "--no-renames", "--no-color", "-U0", range, "--", "*.rs"])
    .split("\n")
    .filter((line) => line.startsWith("-") && !line.startsWith("---"))
    .join("\n");
}
