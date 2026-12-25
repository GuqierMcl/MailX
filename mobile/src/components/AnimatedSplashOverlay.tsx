import React, { useEffect, useRef, useState } from "react";
import { Image, Platform, StyleSheet, View } from "react-native";
import * as SplashScreen from "expo-splash-screen";
import Animated, {
  Easing,
  runOnJS,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import markBlack from "@mailx/branding-png/mark-black-512.png";
import markWhite from "@mailx/branding-png/mark-white-512.png";
import wordmarkBlack from "@mailx/branding-png/wordmark-black-512.png";
import wordmarkWhite from "@mailx/branding-png/wordmark-white-512.png";

import { useMailxTheme } from "@/theme/theme-context";

const DISSOLVE_DURATION_MS = 190;
const SAFETY_TIMEOUT_MS = 2600;

/**
 * 1:1 pixel-aligned branded dissolve overlay bridging the OS splash screen
 * (iOS LaunchScreen / Android 12+ SplashScreen) smoothly into the live inbox.
 *
 * Uses `pointerEvents="none"` so touch gestures pass straight through to the
 * rendered inbox with zero input delay while the 190ms dissolve plays.
 */
export function AnimatedSplashOverlay({ ready }: { ready: boolean }) {
  const { palette, isDark } = useMailxTheme();
  const insets = useSafeAreaInsets();
  const [unmounted, setUnmounted] = useState(false);

  const startedRef = useRef(false);
  const nativeHiddenRef = useRef(false);

  const opacity = useSharedValue(1);
  const markScale = useSharedValue(1);

  const hideNativeSplashOnce = () => {
    if (nativeHiddenRef.current) return;
    nativeHiddenRef.current = true;
    void SplashScreen.hideAsync().catch(() => undefined);
  };

  useEffect(() => {
    const watchdog = setTimeout(() => {
      hideNativeSplashOnce();
      setUnmounted(true);
    }, SAFETY_TIMEOUT_MS);
    return () => clearTimeout(watchdog);
  }, []);

  useEffect(() => {
    if (!ready || startedRef.current) return;
    startedRef.current = true;

    let cancelled = false;
    const rafId = requestAnimationFrame(() => {
      if (cancelled) return;
      hideNativeSplashOnce();
      markScale.value = withTiming(1.035, {
        duration: DISSOLVE_DURATION_MS,
        easing: Easing.out(Easing.cubic),
      });
      opacity.value = withTiming(
        0,
        {
          duration: DISSOLVE_DURATION_MS,
          easing: Easing.out(Easing.cubic),
        },
        (finished) => {
          if (finished) {
            runOnJS(setUnmounted)(true);
          }
        },
      );
    });

    return () => {
      cancelled = true;
      cancelAnimationFrame(rafId);
    };
  }, [markScale, opacity, ready]);

  const containerAnimatedStyle = useAnimatedStyle(() => ({
    opacity: opacity.value,
  }));

  const markAnimatedStyle = useAnimatedStyle(() => ({
    transform: [{ scale: markScale.value }],
  }));

  if (unmounted) return null;

  const wordmarkBottom =
    Platform.OS === "android" ? 87.5 : Math.max(insets.bottom, 16) + 36;

  return (
    <Animated.View
      pointerEvents="none"
      accessible={false}
      style={[
        StyleSheet.absoluteFill,
        styles.overlay,
        { backgroundColor: palette.surface },
        containerAnimatedStyle,
      ]}
    >
      <Animated.Image
        source={isDark ? markWhite : markBlack}
        resizeMode="contain"
        style={[styles.mark, markAnimatedStyle]}
      />
      <View style={[styles.wordmarkWrap, { bottom: wordmarkBottom }]}>
        <Image
          source={isDark ? wordmarkWhite : wordmarkBlack}
          resizeMode="contain"
          style={[styles.wordmark, { opacity: isDark ? 0.88 : 0.82 }]}
        />
      </View>
    </Animated.View>
  );
}

const styles = StyleSheet.create({
  overlay: {
    alignItems: "center",
    justifyContent: "center",
    zIndex: 999,
  },
  mark: {
    width: 88,
    height: 88,
  },
  wordmarkWrap: {
    position: "absolute",
    left: 0,
    right: 0,
    alignItems: "center",
  },
  wordmark: {
    width: 74,
    height: 25,
  },
});
