import type { NativeStackNavigationOptions, Theme } from "expo-router";

import type { ThemeMode } from "@mailx/generated/accounts";

import {
  DARK_PALETTE,
  LIGHT_PALETTE,
  type MailxPalette,
  type MobileColorScheme,
} from "./tokens";

export type AppearanceOverride = "light" | "dark" | "unspecified";

/**
 * Resolves the single canonical light/dark signal from user settings and OS appearance.
 */
export function resolveColorScheme(
  themeMode: ThemeMode,
  systemScheme: string | null | undefined,
): MobileColorScheme {
  if (themeMode === "dark") return "dark";
  if (themeMode === "light") return "light";
  return systemScheme === "dark" ? "dark" : "light";
}

/**
 * Maps MailX's persisted `ThemeMode` to React Native 0.88+'s `Appearance.setColorScheme`
 * TurboModule parameter (`"unspecified"` restores OS-driven light/dark on iOS & Android).
 */
export function toAppearanceOverride(themeMode: ThemeMode): AppearanceOverride {
  if (themeMode === "dark") return "dark";
  if (themeMode === "light") return "light";
  return "unspecified";
}

export function resolvePalette(colorScheme: MobileColorScheme): MailxPalette {
  return colorScheme === "dark" ? DARK_PALETTE : LIGHT_PALETTE;
}

export function buildNavigationColors(palette: MailxPalette): Theme["colors"] {
  return {
    primary: palette.primary,
    background: palette.canvas,
    card: palette.canvas,
    text: palette.text,
    border: palette.border,
    notification: palette.destructive,
  };
}

/**
 * Unified native `UINavigationBar` / Android toolbar options for all secondary routes
 * sitting on `palette.canvas` (Reader, Accounts, Add Account, Settings).
 */
export function buildStackScreenOptions(
  palette: MailxPalette,
): NativeStackNavigationOptions {
  return {
    headerTransparent: false,
    headerShadowVisible: false,
    headerUserInterfaceStyle: palette.colorScheme,
    headerStyle: { backgroundColor: palette.canvas },
    headerTintColor: palette.text,
    headerTitleStyle: { color: palette.text, fontWeight: "600" },
    headerBackButtonDisplayMode: "minimal",
    contentStyle: { backgroundColor: palette.canvas },
  };
}

/**
 * Unified options for custom-chrome surface routes (`index`, `search`, `compose`).
 */
export function buildSurfaceScreenOptions(
  palette: MailxPalette,
): NativeStackNavigationOptions {
  return {
    headerShown: false,
    contentStyle: { backgroundColor: palette.surface },
  };
}
