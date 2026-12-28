import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Keyboard,
  KeyboardAvoidingView,
  Modal,
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
  type StyleProp,
  type ViewStyle,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import {
  Gesture,
  GestureDetector,
  GestureHandlerRootView,
} from "react-native-gesture-handler";
import Animated, {
  Easing,
  runOnJS,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { useMailxTheme } from "@/theme/theme-context";

const SHEET_OFFSET = 360;
const SCRIM_OPEN_MS = 220;
const SHEET_OPEN_MS = 250;
const CLOSE_DURATION_MS = 170;

export interface BottomSheetRenderHelpers {
  /**
   * Smoothly animates the sheet down and fades out the backdrop scrim, then
   * unmounts `<Modal>` before invoking `afterClose` (prevents iOS UIKit
   * conflicts when presenting an Alert, route modal, or secondary sheet).
   */
  closeThen: (afterClose?: () => void) => void;
}

export interface BottomSheetModalProps {
  visible: boolean;
  onClose: () => void;
  dismissible?: boolean;
  title?: string;
  subtitle?: string;
  closeAccessibilityLabel?: string;
  cardStyle?: StyleProp<ViewStyle>;
  children:
    | React.ReactNode
    | ((helpers: BottomSheetRenderHelpers) => React.ReactNode);
}

/**
 * Cross-platform bottom sheet modal with decoupled animations:
 * - Full-screen dark backdrop scrim fades purely via `opacity` (zero sliding edge)
 * - Bottom card slides independently via `translateY` + supports swipe-down on grabber/header
 */
export function BottomSheetModal({
  visible,
  onClose,
  dismissible = true,
  title,
  subtitle,
  closeAccessibilityLabel = "Close",
  cardStyle,
  children,
}: BottomSheetModalProps) {
  const { palette } = useMailxTheme();
  const insets = useSafeAreaInsets();

  const [mounted, setMounted] = useState(visible);
  const [androidKeyboardInset, setAndroidKeyboardInset] = useState(0);
  const closingRef = useRef(false);
  const dismissibleRef = useRef(dismissible);
  dismissibleRef.current = dismissible;
  const pendingAfterCloseRef = useRef<(() => void) | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (Platform.OS !== "android" || !mounted) {
      setAndroidKeyboardInset(0);
      return;
    }
    const showSub = Keyboard.addListener("keyboardDidShow", (event) => {
      setAndroidKeyboardInset(event.endCoordinates?.height ?? 0);
    });
    const hideSub = Keyboard.addListener("keyboardDidHide", () => {
      setAndroidKeyboardInset(0);
    });
    return () => {
      showSub.remove();
      hideSub.remove();
    };
  }, [mounted]);

  const backdropOpacity = useSharedValue(0);
  const translateY = useSharedValue(SHEET_OFFSET);

  const finishClose = useCallback(() => {
    closingRef.current = false;
    setMounted(false);
    onCloseRef.current();
    const nextAction = pendingAfterCloseRef.current;
    pendingAfterCloseRef.current = null;
    if (nextAction) {
      setTimeout(() => {
        nextAction();
      }, 24);
    }
  }, []);

  const closeThen = useCallback(
    (afterClose?: () => void) => {
      if (afterClose) {
        pendingAfterCloseRef.current = afterClose;
      }
      if (!mounted) {
        if (pendingAfterCloseRef.current) {
          const fn = pendingAfterCloseRef.current;
          pendingAfterCloseRef.current = null;
          fn();
        }
        return;
      }
      if (closingRef.current) return;
      closingRef.current = true;

      backdropOpacity.value = withTiming(0, {
        duration: CLOSE_DURATION_MS,
        easing: Easing.in(Easing.cubic),
      });
      translateY.value = withTiming(
        SHEET_OFFSET,
        {
          duration: CLOSE_DURATION_MS,
          easing: Easing.in(Easing.cubic),
        },
        (finished) => {
          if (finished) {
            runOnJS(finishClose)();
          }
        },
      );
    },
    [backdropOpacity, finishClose, mounted, translateY],
  );

  useEffect(() => {
    if (visible) {
      closingRef.current = false;
      pendingAfterCloseRef.current = null;
      setMounted(true);
      backdropOpacity.value = 0;
      translateY.value = SHEET_OFFSET;
      backdropOpacity.value = withTiming(1, {
        duration: SCRIM_OPEN_MS,
        easing: Easing.out(Easing.cubic),
      });
      translateY.value = withTiming(0, {
        duration: SHEET_OPEN_MS,
        easing: Easing.out(Easing.cubic),
      });
    } else if (mounted && !closingRef.current) {
      closeThen();
    }
  }, [visible, mounted, backdropOpacity, translateY, closeThen]);

  const requestUserDismiss = useCallback(() => {
    if (!dismissibleRef.current) return;
    closeThen();
  }, [closeThen]);

  const panGesture = useMemo(
    () =>
      Gesture.Pan()
        .enabled(dismissible)
        .activeOffsetY([6, 999])
        .failOffsetX([-24, 24])
        .onUpdate((event) => {
          const dy = Math.max(0, event.translationY);
          translateY.value = dy;
          backdropOpacity.value = Math.max(0, 1 - dy / SHEET_OFFSET);
        })
        .onEnd((event) => {
          if (event.translationY > 88 || event.velocityY > 550) {
            runOnJS(requestUserDismiss)();
          } else {
            translateY.value = withTiming(0, {
              duration: 180,
              easing: Easing.out(Easing.cubic),
            });
            backdropOpacity.value = withTiming(1, {
              duration: 180,
              easing: Easing.out(Easing.cubic),
            });
          }
        }),
    [backdropOpacity, dismissible, requestUserDismiss, translateY],
  );

  const scrimAnimatedStyle = useAnimatedStyle(() => ({
    opacity: backdropOpacity.value,
  }));

  const sheetAnimatedStyle = useAnimatedStyle(() => ({
    transform: [{ translateY: translateY.value }],
  }));

  const helpers = useMemo<BottomSheetRenderHelpers>(
    () => ({ closeThen }),
    [closeThen],
  );

  if (!mounted) return null;

  return (
    <Modal
      visible={mounted}
      transparent
      statusBarTranslucent
      animationType="none"
      onRequestClose={requestUserDismiss}
    >
      <GestureHandlerRootView style={styles.root}>
        <Animated.View
          style={[
            styles.scrim,
            { backgroundColor: palette.scrim },
            scrimAnimatedStyle,
          ]}
        >
          <Pressable
            style={StyleSheet.absoluteFill}
            onPress={requestUserDismiss}
            disabled={!dismissible}
            accessibilityRole="button"
            accessibilityLabel={closeAccessibilityLabel}
          />
        </Animated.View>

        <KeyboardAvoidingView
          pointerEvents="box-none"
          style={[
            styles.sheetContainer,
            Platform.OS === "android" && androidKeyboardInset > 0
              ? { paddingBottom: androidKeyboardInset }
              : undefined,
          ]}
          behavior={Platform.OS === "ios" ? "padding" : undefined}
        >
          <Animated.View
            style={[
              styles.sheetCard,
              {
                backgroundColor: palette.surface,
                shadowColor: palette.shadowColor,
                paddingBottom: Math.max(insets.bottom, 16) + 8,
              },
              sheetAnimatedStyle,
              cardStyle,
            ]}
          >
            <GestureDetector gesture={panGesture}>
              <View>
                <View
                  style={[
                    styles.grabber,
                    { backgroundColor: palette.sheetGrabber },
                  ]}
                />
                {title ? (
                  <View style={styles.header}>
                    <View style={styles.headerTextCol}>
                      <Text style={[styles.title, { color: palette.text }]}>
                        {title}
                      </Text>
                      {subtitle ? (
                        <Text
                          style={[
                            styles.subtitle,
                            { color: palette.textMuted },
                          ]}
                        >
                          {subtitle}
                        </Text>
                      ) : null}
                    </View>
                    <Pressable
                      onPress={requestUserDismiss}
                      disabled={!dismissible}
                      hitSlop={10}
                      accessibilityRole="button"
                      accessibilityLabel={closeAccessibilityLabel}
                      style={({ pressed }) => [
                        styles.closeBtn,
                        {
                          backgroundColor: pressed
                            ? palette.controlBg
                            : palette.surfaceMuted,
                          opacity: dismissible ? 1 : 0.45,
                        },
                      ]}
                    >
                      <Ionicons
                        name="close"
                        size={18}
                        color={palette.textMuted}
                      />
                    </Pressable>
                  </View>
                ) : null}
              </View>
            </GestureDetector>

            {typeof children === "function" ? children(helpers) : children}
          </Animated.View>
        </KeyboardAvoidingView>
      </GestureHandlerRootView>
    </Modal>
  );
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
  },
  scrim: {
    position: "absolute",
    top: 0,
    right: 0,
    bottom: 0,
    left: 0,
  },
  sheetContainer: {
    flex: 1,
    justifyContent: "flex-end",
  },
  sheetCard: {
    borderTopLeftRadius: 24,
    borderTopRightRadius: 24,
    maxHeight: "68%",
    shadowOpacity: 0.16,
    shadowRadius: 16,
    shadowOffset: { width: 0, height: -4 },
    elevation: 16,
  },
  grabber: {
    width: 36,
    height: 4,
    borderRadius: 2,
    alignSelf: "center",
    marginTop: 8,
    marginBottom: 8,
  },
  header: {
    flexDirection: "row",
    alignItems: "flex-start",
    justifyContent: "space-between",
    gap: 12,
    paddingHorizontal: 18,
    paddingBottom: 12,
  },
  headerTextCol: {
    flex: 1,
    minWidth: 0,
    paddingTop: 2,
  },
  title: {
    fontSize: 17,
    fontWeight: "700",
    letterSpacing: -0.2,
  },
  subtitle: {
    fontSize: 13,
    lineHeight: 18,
    marginTop: 2,
  },
  closeBtn: {
    width: 30,
    height: 30,
    borderRadius: 15,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
});
