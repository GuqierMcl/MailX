import React, { useEffect, useMemo, useRef, useState } from "react";
import { StyleSheet, View } from "react-native";
import { usePathname } from "expo-router";

import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

import MailBodyDomEditor from "./MailBodyDomEditor";

let hasWarmedComposeDom = false;

class WarmupErrorBoundary extends React.Component<
  { children: React.ReactNode },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true };
  }

  componentDidCatch(): void {
    hasWarmedComposeDom = true;
  }

  render(): React.ReactNode {
    return this.state.failed ? null : this.props.children;
  }
}

/**
 * Silently pre-warms the Android/iOS WebView engine and Expo DOM TipTap bundle
 * once per app session while the inbox is idle, then unmounts immediately so
 * no background WebView remains resident in memory.
 */
export function ComposeWebViewWarmup() {
  const pathname = usePathname();
  const { bootstrapped, accounts } = useMailxApp();
  const { palette, isDark } = useMailxTheme();
  const [warming, setWarming] = useState(false);
  const readyHandledRef = useRef(false);
  const finishTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (finishTimerRef.current) {
        clearTimeout(finishTimerRef.current);
        finishTimerRef.current = null;
      }
    },
    [],
  );

  const editorPalette = useMemo(
    () => ({
      surface: palette.surface,
      surfaceMuted: palette.surfaceMuted,
      text: palette.text,
      textMuted: palette.textMuted,
      textSubtle: palette.textSubtle,
      primary: palette.primary,
      border: palette.border,
    }),
    [palette],
  );

  useEffect(() => {
    if (
      hasWarmedComposeDom ||
      !bootstrapped ||
      accounts.length === 0 ||
      pathname === "/compose"
    ) {
      return;
    }

    let cancelled = false;
    let idleTimer: ReturnType<typeof setTimeout> | null = null;
    const rafId = requestAnimationFrame(() => {
      idleTimer = setTimeout(() => {
        if (!cancelled && !hasWarmedComposeDom) {
          setWarming(true);
        }
      }, 700);
    });

    return () => {
      cancelled = true;
      cancelAnimationFrame(rafId);
      if (idleTimer) {
        clearTimeout(idleTimer);
      }
    };
  }, [accounts.length, bootstrapped, pathname]);

  useEffect(() => {
    if (!warming) return;
    const safetyTimer = setTimeout(() => {
      hasWarmedComposeDom = true;
      setWarming(false);
    }, 4000);
    return () => clearTimeout(safetyTimer);
  }, [warming]);

  if (!warming || hasWarmedComposeDom || pathname === "/compose") {
    return null;
  }

  return (
    <View pointerEvents="none" style={styles.hiddenHost} accessible={false}>
      <WarmupErrorBoundary>
        <MailBodyDomEditor
          dom={{
            scrollEnabled: false,
            useExpoDOMWebView: true,
            unstable_useExpoModulesBridge: false,
            containerStyle: styles.tinyWebView,
            style: styles.tinyWebView,
          }}
          initialHtml="<p></p>"
          draftKind="new"
          placeholder=""
          expandQuoteLabel=""
          isDark={isDark}
          palette={editorPalette}
          onBodyChange={() => undefined}
          onFormatStateChange={() => undefined}
          onEditorReady={() => {
            if (readyHandledRef.current) return;
            readyHandledRef.current = true;
            // Defer unmount by one tick so Expo DOM's NATIVE_ACTION_RESULT ack
            // completes before the native DomWebView view tag is destroyed.
            finishTimerRef.current = setTimeout(() => {
              finishTimerRef.current = null;
              hasWarmedComposeDom = true;
              setWarming(false);
            }, 150);
          }}
        />
      </WarmupErrorBoundary>
    </View>
  );
}

const styles = StyleSheet.create({
  hiddenHost: {
    position: "absolute",
    left: -10,
    top: -10,
    width: 1,
    height: 1,
    opacity: 0,
    overflow: "hidden",
  },
  tinyWebView: {
    width: 1,
    height: 1,
    backgroundColor: "transparent",
  },
});
