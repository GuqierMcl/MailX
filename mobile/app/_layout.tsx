import "@/i18n";

import React, { useEffect, useMemo } from "react";
import { Platform, StyleSheet, View } from "react-native";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { Stack } from "expo-router";
import * as SplashScreen from "expo-splash-screen";
import { StatusBar } from "expo-status-bar";
import * as SystemUI from "expo-system-ui";
import { GestureHandlerRootView } from "react-native-gesture-handler";
import { SafeAreaProvider } from "react-native-safe-area-context";

import { AnimatedSplashOverlay } from "@/components/AnimatedSplashOverlay";
import { ComposeWebViewWarmup } from "@/features/compose/ComposeWebViewWarmup";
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
  const { palette, isDark } = useMailxTheme();
  const { bootstrapped } = useMailxApp();

  useEffect(() => {
    void SystemUI.setBackgroundColorAsync(palette.surface).catch(() => undefined);
  }, [palette.surface]);

  return (
    <View style={[styles.root, { backgroundColor: palette.surface }]}>
      <StatusBar style={isDark ? "light" : "dark"} />
      <Stack
        screenOptions={{
          headerTransparent: false,
          headerShadowVisible: false,
          headerStyle: { backgroundColor: palette.surface },
          headerTintColor: palette.text,
          headerTitleStyle: { color: palette.text, fontWeight: "600" },
          contentStyle: { backgroundColor: palette.surface },
        }}
      >
        <Stack.Screen name="index" options={{ headerShown: false }} />
        <Stack.Screen
          name="search"
          options={{
            headerShown: false,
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
            headerBackButtonDisplayMode: "minimal",
          }}
        />
        <Stack.Screen
          name="accounts/index"
          options={{
            headerBackButtonDisplayMode: "minimal",
          }}
        />
        <Stack.Screen
          name="accounts/add"
          options={{
            presentation: "modal",
            headerBackButtonDisplayMode: "minimal",
          }}
        />
        <Stack.Screen
          name="settings/index"
          options={{
            headerBackButtonDisplayMode: "minimal",
            headerStyle: { backgroundColor: palette.canvas },
            contentStyle: { backgroundColor: palette.canvas },
          }}
        />
        <Stack.Screen
          name="settings/[section]"
          options={{
            headerBackButtonDisplayMode: "minimal",
            headerStyle: { backgroundColor: palette.canvas },
            contentStyle: { backgroundColor: palette.canvas },
          }}
        />
        <Stack.Screen
          name="compose"
          options={{
            presentation: "modal",
            headerShown: false,
            gestureEnabled: false,
          }}
        />
      </Stack>
      <ComposeWebViewWarmup />
      <AnimatedSplashOverlay ready={bootstrapped} />
    </View>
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
