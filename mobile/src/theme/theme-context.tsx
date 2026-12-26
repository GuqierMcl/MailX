import React, { createContext, useContext, useEffect, useMemo, useRef } from "react";
import { Appearance, useColorScheme } from "react-native";
import {
  DarkTheme,
  DefaultTheme,
  type NativeStackNavigationOptions,
  type Theme,
} from "expo-router";
import * as SystemUI from "expo-system-ui";

import type { MailTheme, ThemeMode } from "@mailx/generated/accounts";

import {
  buildNavigationColors,
  buildStackScreenOptions,
  buildSurfaceScreenOptions,
  resolveColorScheme,
  resolvePalette,
  toAppearanceOverride,
} from "./theme-derivations";
import {
  LIGHT_PALETTE,
  type MailxPalette,
  type MobileColorScheme,
} from "./tokens";

export interface ThemeContextValue {
  palette: MailxPalette;
  colorScheme: MobileColorScheme;
  isDark: boolean;
  mailBodyDark: boolean;
  themeMode: ThemeMode;
  mailTheme: MailTheme;
  navigationTheme: Theme;
  stackScreenOptions: NativeStackNavigationOptions;
  surfaceScreenOptions: NativeStackNavigationOptions;
}

function buildRuntimeNavigationTheme(palette: MailxPalette): Theme {
  const base = palette.isDark ? DarkTheme : DefaultTheme;
  return {
    ...base,
    dark: palette.isDark,
    colors: buildNavigationColors(palette),
  };
}

const DEFAULT_THEME_VALUE: ThemeContextValue = {
  palette: LIGHT_PALETTE,
  colorScheme: "light",
  isDark: false,
  mailBodyDark: false,
  themeMode: "system",
  mailTheme: "follow",
  navigationTheme: buildRuntimeNavigationTheme(LIGHT_PALETTE),
  stackScreenOptions: buildStackScreenOptions(LIGHT_PALETTE),
  surfaceScreenOptions: buildSurfaceScreenOptions(LIGHT_PALETTE),
};

const ThemeContext = createContext<ThemeContextValue>(DEFAULT_THEME_VALUE);

/**
 * Single Source of Truth for mobile appearance (mirroring Desktop's `appearance.ts`).
 * Computes one canonical `colorScheme` and atomically synchronizes:
 * 1. JS semantic tokens (`palette`)
 * 2. Native OS window appearance (`Appearance.setColorScheme`)
 * 3. Expo Router / React Navigation `ThemeProvider` & native `UINavigationBar` options
 * 4. Native root window background (`SystemUI.setBackgroundColorAsync`)
 */
export function MailxThemeProvider({
  themeMode,
  mailTheme,
  children,
}: {
  themeMode: ThemeMode;
  mailTheme: MailTheme;
  children: React.ReactNode;
}) {
  const systemScheme = useColorScheme();
  const lastAppliedThemeModeRef = useRef<ThemeMode>("system");

  const value = useMemo<ThemeContextValue>(() => {
    const colorScheme = resolveColorScheme(themeMode, systemScheme);
    const isDark = colorScheme === "dark";
    const palette = resolvePalette(colorScheme);
    const mailBodyDark = mailTheme === "follow" && isDark;
    return {
      palette,
      colorScheme,
      isDark,
      mailBodyDark,
      themeMode,
      mailTheme,
      navigationTheme: buildRuntimeNavigationTheme(palette),
      stackScreenOptions: buildStackScreenOptions(palette),
      surfaceScreenOptions: buildSurfaceScreenOptions(palette),
    };
  }, [themeMode, mailTheme, systemScheme]);

  useEffect(() => {
    const prev = lastAppliedThemeModeRef.current;
    if (themeMode === "system" && prev === "system") {
      return;
    }
    lastAppliedThemeModeRef.current = themeMode;
    try {
      Appearance.setColorScheme(toAppearanceOverride(themeMode));
    } catch {
      // Ignore on runtimes where NativeAppearance is unavailable.
    }
  }, [themeMode]);

  useEffect(() => {
    void SystemUI.setBackgroundColorAsync(value.palette.canvas).catch(
      () => undefined,
    );
  }, [value.palette.canvas]);

  return (
    <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>
  );
}

export function useMailxTheme(): ThemeContextValue {
  return useContext(ThemeContext);
}
