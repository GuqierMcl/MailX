import React from "react";
import {
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
  type StyleProp,
  type ViewStyle,
} from "react-native";
import { BlurView } from "expo-blur";
import {
  GlassContainer,
  GlassView,
  isLiquidGlassAvailable,
  type GlassStyle,
} from "expo-glass-effect";
import * as Haptics from "expo-haptics";

import { useMailxTheme } from "@/theme/theme-context";

/**
 * True on iOS 26+ where Apple's native UIGlassEffect (Liquid Glass) is available.
 * Evaluated dynamically so tests and older iOS versions degrade cleanly.
 */
export function supportsNativeLiquidGlass(): boolean {
  if (Platform.OS !== "ios") return false;
  try {
    return isLiquidGlassAvailable();
  } catch {
    return false;
  }
}

export interface GlassSurfaceProps {
  children: React.ReactNode;
  style?: StyleProp<ViewStyle>;
  glassEffectStyle?: GlassStyle;
  tintColor?: string;
  isInteractive?: boolean;
  borderRadius?: number;
}

/**
 * Platform-adaptive translucent floating container:
 * - iOS 26+: native UIGlassEffect via expo-glass-effect GlassView
 * - iOS < 26: native UIBlurEffect via expo-blur BlurView
 * - Android: custom frosted translucent surface styled with MailX palette tokens
 */
export function GlassSurface({
  children,
  style,
  glassEffectStyle = "regular",
  tintColor,
  isInteractive = false,
  borderRadius = 22,
}: GlassSurfaceProps) {
  const { palette, isDark } = useMailxTheme();

  if (supportsNativeLiquidGlass()) {
    return (
      <GlassView
        glassEffectStyle={glassEffectStyle}
        tintColor={tintColor}
        isInteractive={isInteractive}
        colorScheme={isDark ? "dark" : "light"}
        style={[{ borderRadius, overflow: "hidden" }, style]}
      >
        {children}
      </GlassView>
    );
  }

  if (Platform.OS === "ios") {
    return (
      <BlurView
        intensity={isDark ? 65 : 80}
        tint={isDark ? "dark" : "light"}
        style={[
          {
            borderRadius,
            overflow: "hidden",
            borderWidth: StyleSheet.hairlineWidth,
            borderColor: palette.glassFallbackBorder,
          },
          style,
        ]}
      >
        {children}
      </BlurView>
    );
  }

  return (
    <View
      style={[
        {
          borderRadius,
          overflow: "hidden",
          backgroundColor: tintColor ?? palette.glassFallbackBg,
          borderWidth: StyleSheet.hairlineWidth,
          borderColor: palette.glassFallbackBorder,
          elevation: 6,
        },
        style,
      ]}
    >
      {children}
    </View>
  );
}

/**
 * Groups adjacent Liquid Glass buttons on iOS 26+ so their glass shapes
 * merge smoothly with native UIGlassContainerEffect spacing.
 */
export function GlassPillGroup({
  children,
  spacing = 8,
  style,
}: {
  children: React.ReactNode;
  spacing?: number;
  style?: StyleProp<ViewStyle>;
}) {
  if (supportsNativeLiquidGlass()) {
    return (
      <GlassContainer
        spacing={spacing}
        style={[styles.groupRow, { gap: spacing }, style]}
      >
        {children}
      </GlassContainer>
    );
  }
  return <View style={[styles.groupRow, { gap: spacing }, style]}>{children}</View>;
}

export interface GlassButtonProps {
  onPress: () => void;
  accessibilityLabel: string;
  label?: string;
  icon?: React.ReactNode;
  disabled?: boolean;
  active?: boolean;
  destructive?: boolean;
  compact?: boolean;
  style?: StyleProp<ViewStyle>;
  haptic?: boolean;
}

/**
 * Interactive Liquid Glass button for floating headers, reader toolbars,
 * pills, and primary sheet actions.
 */
export function GlassButton({
  onPress,
  accessibilityLabel,
  label,
  icon,
  disabled = false,
  active = false,
  destructive = false,
  compact = false,
  style,
  haptic = true,
}: GlassButtonProps) {
  const { palette } = useMailxTheme();
  const isIconOnly = Boolean(icon) && !label;
  const radius = isIconOnly ? 999 : 20;

  const tintColor = destructive
    ? palette.destructiveBg
    : active
      ? palette.selectionBg
      : undefined;

  const textColor = destructive
    ? palette.destructive
    : active
      ? palette.primary
      : palette.text;

  const handlePress = () => {
    if (disabled) return;
    if (haptic && Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    onPress();
  };

  return (
    <Pressable
      onPress={handlePress}
      disabled={disabled}
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      accessibilityState={{ disabled, selected: active }}
      style={({ pressed }) => [
        pressed && !disabled ? styles.pressed : undefined,
        disabled ? styles.disabled : undefined,
        style,
      ]}
    >
      <GlassSurface
        isInteractive={!disabled}
        tintColor={tintColor}
        borderRadius={radius}
        style={[
          styles.buttonInner,
          isIconOnly
            ? compact
              ? styles.iconOnlyCompact
              : styles.iconOnly
            : compact
              ? styles.pillCompact
              : styles.pill,
        ]}
      >
        {icon}
        {label ? (
          <Text
            numberOfLines={1}
            style={[
              styles.buttonLabel,
              compact ? styles.buttonLabelCompact : undefined,
              { color: textColor },
            ]}
          >
            {label}
          </Text>
        ) : null}
      </GlassSurface>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  groupRow: {
    flexDirection: "row",
    alignItems: "center",
  },
  buttonInner: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 6,
  },
  iconOnly: {
    width: 44,
    height: 44,
  },
  iconOnlyCompact: {
    width: 36,
    height: 36,
  },
  pill: {
    minHeight: 40,
    paddingHorizontal: 14,
    paddingVertical: 8,
  },
  pillCompact: {
    minHeight: 34,
    paddingHorizontal: 12,
    paddingVertical: 6,
  },
  buttonLabel: {
    fontSize: 15,
    fontWeight: "600",
  },
  buttonLabelCompact: {
    fontSize: 13,
    fontWeight: "600",
  },
  pressed: {
    opacity: 0.82,
    transform: [{ scale: 0.96 }],
  },
  disabled: {
    opacity: 0.45,
  },
});
