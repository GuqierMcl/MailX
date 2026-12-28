import "@/i18n";

import React, { useMemo } from "react";
import { Platform, StyleSheet, View } from "react-native";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Stack, ThemeProvider } from "expo-router";
import * as SplashScreen from "expo-splash-screen";
import { StatusBar } from "expo-status-bar";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { SafeAreaProvider } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import { AnimatedSplashOverlay } from "@/components/AnimatedSplashOverlay";
import { ComposeWebViewWarmup } from "@/features/compose/ComposeWebViewWarmup";
import { resolveScopeDisplayTitle } from "@/lib/search-query";
import { MailxAppProvider, useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

export const unstable_settings = {
  initialRouteName: "index",
};

void SplashScreen.preventAutoHideAsync().catch(() => undefined);
if (Platform.OS === "ios") {
  try {
    SplashScreen.setOptions({ duration: 180, fade: true });
  } catch {
    // Ignore on runtimes where setOptions is unavailable.
  }
}

function RootStack() {
  const { t } = useTranslation();
  const {
    palette,
    navigationTheme,
    stackScreenOptions,
    surfaceScreenOptions,
  } = useMailxTheme();
  const { bootstrapped, scope } = useMailxApp();
  const mailboxTitle = resolveScopeDisplayTitle(scope, t);

  return (
    <ThemeProvider value={navigationTheme}>
      <View style={[styles.root, { backgroundColor: palette.canvas }]}>
        <StatusBar style={palette.statusBarStyle} />
        <Stack screenOptions={stackScreenOptions}>
          <Stack.Screen
            name="index"
            options={{
              ...surfaceScreenOptions,
              title: mailboxTitle,
            }}
          />
          <Stack.Screen
            name="search"
            options={{
              ...surfaceScreenOptions,
              title: t("common:search", { defaultValue: "Search" }),
              animation: "slide_from_bottom",
              gestureEnabled: true,
              gestureDirection: "vertical",
              fullScreenGestureEnabled: true,
              animationMatchesGesture: true,
              keyboardHandlingEnabled: true,
            }}
          />
          <Stack.Screen
            name="email/[id]"
            options={{
              title: "",
            }}
          />
          <Stack.Screen
            name="accounts/index"
            options={{
              title: t("accounts:manageAccounts", { defaultValue: "Accounts" }),
            }}
          />
          <Stack.Screen
            name="accounts/add"
            options={{
              presentation: "modal",
              title: t("accounts:addAccount", { defaultValue: "Add account" }),
            }}
          />
          <Stack.Screen
            name="settings/index"
            options={{
              title: t("settings:title", { defaultValue: "Settings" }),
            }}
          />
          <Stack.Screen
            name="settings/[section]"
            options={{
              title: t("settings:title", { defaultValue: "Settings" }),
            }}
          />
          <Stack.Screen
            name="compose"
            options={{
              ...surfaceScreenOptions,
              title: t("mail:compose", { defaultValue: "Compose" }),
              presentation: "modal",
              gestureEnabled: false,
            }}
          />
        </Stack>
        <ComposeWebViewWarmup />
        <AnimatedSplashOverlay ready={bootstrapped} />
      </View>
    </ThemeProvider>
  );
}

export default function RootLayout() {
  const queryClient = useMemo(
    () =>
      new QueryClient({
        defaultOptions: {
          queries: {
            staleTime: 15_000,
            retry: 1,
          },
        },
      }),
    [],
  );

  return (
    <GestureHandlerRootView style={styles.root}>
      <SafeAreaProvider>
        <QueryClientProvider client={queryClient}>
          <MailxAppProvider>
            <RootStack />
          </MailxAppProvider>
        </QueryClientProvider>
      </SafeAreaProvider>
    </GestureHandlerRootView>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
});
