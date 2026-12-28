import { describe, expect, test } from "bun:test";
import { readdirSync, readFileSync, statSync } from "node:fs";
import * as path from "node:path";

import {
  buildNavigationColors,
  buildStackScreenOptions,
  buildSurfaceScreenOptions,
  resolveColorScheme,
  resolvePalette,
  toAppearanceOverride,
} from "./theme-derivations";
import {
  ACCOUNT_COLOR_PRESETS,
  DARK_ATTACHMENT_PALETTE,
  DARK_AVATAR_PALETTE,
  DARK_PALETTE,
  LIGHT_ATTACHMENT_PALETTE,
  LIGHT_AVATAR_PALETTE,
  LIGHT_PALETTE,
} from "./tokens";

const MOBILE_ROOT = path.resolve(import.meta.dir, "../..");

function collectSourceFiles(dir: string): string[] {
  const results: string[] = [];
  for (const entry of readdirSync(dir)) {
    const full = path.join(dir, entry);
    const stat = statSync(full);
    if (stat.isDirectory()) {
      results.push(...collectSourceFiles(full));
    } else if (
      (entry.endsWith(".ts") || entry.endsWith(".tsx")) &&
      !entry.endsWith(".test.ts") &&
      !entry.endsWith(".test.tsx") &&
      !entry.endsWith(".d.ts")
    ) {
      results.push(full);
    }
  }
  return results;
}

describe("mobile theme derivations", () => {
  test("resolves canonical colorScheme from settings and system scheme", () => {
    expect(resolveColorScheme("dark", "light")).toBe("dark");
    expect(resolveColorScheme("light", "dark")).toBe("light");
    expect(resolveColorScheme("system", "dark")).toBe("dark");
    expect(resolveColorScheme("system", "light")).toBe("light");
    expect(resolveColorScheme("system", null)).toBe("light");
    expect(resolveColorScheme("system", undefined)).toBe("light");
  });

  test("maps ThemeMode to RN 0.88 Appearance.setColorScheme override", () => {
    expect(toAppearanceOverride("dark")).toBe("dark");
    expect(toAppearanceOverride("light")).toBe("light");
    expect(toAppearanceOverride("system")).toBe("unspecified");
  });

  test("derives unified palette, navigation theme colors, and native stack options", () => {
    const darkPalette = resolvePalette("dark");
    expect(darkPalette).toBe(DARK_PALETTE);
    expect(darkPalette.colorScheme).toBe("dark");
    expect(darkPalette.statusBarStyle).toBe("light");

    const lightPalette = resolvePalette("light");
    expect(lightPalette).toBe(LIGHT_PALETTE);
    expect(lightPalette.colorScheme).toBe("light");
    expect(lightPalette.statusBarStyle).toBe("dark");

    const darkNav = buildNavigationColors(darkPalette);
    expect(darkNav.background).toBe(darkPalette.canvas);
    expect(darkNav.card).toBe(darkPalette.canvas);
    expect(darkNav.text).toBe(darkPalette.text);

    const darkStack = buildStackScreenOptions(darkPalette);
    expect(darkStack.headerUserInterfaceStyle).toBe("dark");
    expect(darkStack.headerBackButtonDisplayMode).toBe("minimal");
    expect(darkStack.headerStyle).toEqual({
      backgroundColor: darkPalette.canvas,
    });
    expect(darkStack.contentStyle).toEqual({
      backgroundColor: darkPalette.canvas,
    });

    const lightStack = buildStackScreenOptions(lightPalette);
    expect(lightStack.headerUserInterfaceStyle).toBe("light");
    expect(lightStack.headerStyle).toEqual({
      backgroundColor: lightPalette.canvas,
    });

    const darkSurface = buildSurfaceScreenOptions(darkPalette);
    expect(darkSurface.headerShown).toBe(false);
    expect(darkSurface.contentStyle).toEqual({
      backgroundColor: darkPalette.surface,
    });
  });

  test("keeps LIGHT_PALETTE, DARK_PALETTE, and preset tables symmetric", () => {
    expect(Object.keys(DARK_PALETTE).sort()).toEqual(
      Object.keys(LIGHT_PALETTE).sort(),
    );
    expect(DARK_AVATAR_PALETTE.length).toBe(LIGHT_AVATAR_PALETTE.length);
    expect(Object.keys(DARK_ATTACHMENT_PALETTE).sort()).toEqual(
      Object.keys(LIGHT_ATTACHMENT_PALETTE).sort(),
    );
    expect(ACCOUNT_COLOR_PRESETS.length).toBeGreaterThanOrEqual(2);
  });
});

describe("mobile theme single-source-of-truth guardrails", () => {
  const sourceFiles = [
    ...collectSourceFiles(path.join(MOBILE_ROOT, "app")),
    ...collectSourceFiles(path.join(MOBILE_ROOT, "src")),
  ];

  const isInThemeDir = (filePath: string) =>
    path.relative(MOBILE_ROOT, filePath).startsWith(`src${path.sep}theme${path.sep}`);

  const isRootLayout = (filePath: string) =>
    path.relative(MOBILE_ROOT, filePath) === path.join("app", "_layout.tsx");

  test("restricts useColorScheme and Appearance.setColorScheme to mobile/src/theme/", () => {
    const violations: string[] = [];
    for (const file of sourceFiles) {
      if (isInThemeDir(file)) continue;
      const content = readFileSync(file, "utf8");
      if (
        /\buseColorScheme\b/.test(content) ||
        /\bAppearance\.setColorScheme\b/.test(content)
      ) {
        violations.push(path.relative(MOBILE_ROOT, file));
      }
    }
    expect(violations).toEqual([]);
  });

  test("forbids raw hex and static rgba() color literals outside mobile/src/theme/", () => {
    const violations: string[] = [];
    const hexPattern = /#[0-9a-fA-F]{3,8}\b/g;
    const staticRgbaPattern = /\brgba\(\s*\d/g;

    for (const file of sourceFiles) {
      if (isInThemeDir(file)) continue;
      const lines = readFileSync(file, "utf8").split("\n");
      lines.forEach((line, idx) => {
        // Ignore single-line comments so doc comments can reference token values.
        const trimmed = line.trim();
        if (trimmed.startsWith("//") || trimmed.startsWith("*")) return;
        if (hexPattern.test(line) || staticRgbaPattern.test(line)) {
          violations.push(
            `${path.relative(MOBILE_ROOT, file)}:${idx + 1}: ${trimmed}`,
          );
        }
        hexPattern.lastIndex = 0;
        staticRgbaPattern.lastIndex = 0;
      });
    }
    expect(violations).toEqual([]);
  });

  test("centralizes native headerStyle and headerUserInterfaceStyle in theme/ and _layout.tsx", () => {
    const violations: string[] = [];
    for (const file of sourceFiles) {
      if (isInThemeDir(file) || isRootLayout(file)) continue;
      const content = readFileSync(file, "utf8");
      if (
        /\bheaderStyle\s*:/.test(content) ||
        /\bheaderUserInterfaceStyle\s*:/.test(content)
      ) {
        violations.push(path.relative(MOBILE_ROOT, file));
      }
    }
    expect(violations).toEqual([]);
  });
});
