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
  /**
   * True (default) for true floating overlays (FAB, bottom dock, toast):
   * - iOS 26+: native UIGlassEffect (Liquid Glass)
   * - iOS < 26: native UIBlurEffect with soft shadow and tint overlay
   * - Android: 100% opaque elevated surface (prevents translucent elevation shadow bleed)
   * False for inline flat containers (e.g., search input bar).
   */
  floating?: boolean;
}

export function GlassSurface({
  children,
  style,
  glassEffectStyle = "regular",
  tintColor,
  isInteractive = false,
  borderRadius = 22,
  floating = true,
}: GlassSurfaceProps) {
  const { palette, colorScheme, isDark } = useMailxTheme();

  if (!floating) {
    return (
      <View
        style={[
          {
            borderRadius,
            overflow: "hidden",
            backgroundColor: tintColor ?? palette.controlBg,
            borderWidth: StyleSheet.hairlineWidth,
            borderColor: palette.controlBorder,
          },
          style,
        ]}
      >
        {children}
      </View>
    );
  }

  if (supportsNativeLiquidGlass()) {
    return (
      <GlassView
        key={colorScheme}
        glassEffectStyle={glassEffectStyle}
        tintColor={tintColor}
        isInteractive={isInteractive}
        colorScheme={colorScheme}
        style={[{ borderRadius }, style]}
      >
        {children}
      </GlassView>
    );
  }

  if (Platform.OS === "ios") {
    return (
      <View
        style={[
          {
            borderRadius,
            shadowColor: palette.shadowColor,
            shadowOpacity: isDark ? 0.26 : 0.08,
            shadowRadius: 12,
            shadowOffset: { width: 0, height: 4 },
          },
        ]}
      >
        <BlurView
          intensity={isDark ? 65 : 80}
          tint={colorScheme}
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
          {tintColor ? (
            <View
              pointerEvents="none"
              style={[StyleSheet.absoluteFill, { backgroundColor: tintColor }]}
            />
          ) : null}
          {children}
        </BlurView>
      </View>
    );
  }

  return (
    <View
      style={[
        {
          borderRadius,
          overflow: "hidden",
          backgroundColor: tintColor ?? palette.floatingBg,
          borderWidth: StyleSheet.hairlineWidth,
          borderColor: palette.floatingBorder,
          elevation: 4,
        },
        style,
      ]}
    >
      {children}
    </View>
  );
}

export interface GlassInputCapsuleProps {
  children: React.ReactNode;
  focused?: boolean;
  height?: number;
  borderRadius?: number;
  isInteractive?: boolean;
  style?: StyleProp<ViewStyle>;
}

/**
 * Adaptive full-capsule input surface for search:
 * - iOS 26+: native `<GlassView>` Liquid Glass (`isInteractive={true}` by
 *   default so UIKit draws its full specular rim and depth even on pure-white
 *   light surfaces, with zero `overflow: "hidden"` so outer refraction is
 *   never clipped).
 * - Android & iOS < 26: crisp `elevation: 0` flat tactile capsule with clear
 *   focus border contrast against `palette.surface`.
 */
export function GlassInputCapsule({
  children,
  focused = false,
  height = 36,
  borderRadius = 18,
  isInteractive = true,
  style,
}: GlassInputCapsuleProps) {
  const { palette, colorScheme } = useMailxTheme();

  if (supportsNativeLiquidGlass()) {
    return (
      <GlassView
        key={colorScheme}
        glassEffectStyle="regular"
        isInteractive={isInteractive}
        colorScheme={colorScheme}
        style={[
          {
            height,
            borderRadius,
            flexDirection: "row",
            alignItems: "center",
          },
          style,
        ]}
      >
        {children}
      </GlassView>
    );
  }

  return (
    <View
      style={[
        {
          height,
          borderRadius,
          flexDirection: "row",
          alignItems: "center",
          backgroundColor: palette.controlBg,
          borderWidth: focused ? 1 : StyleSheet.hairlineWidth,
          borderColor: focused
            ? palette.controlActiveBorder
            : palette.controlBorder,
        },
        style,
      ]}
    >
      {children}
    </View>
  );
}

/**
 * Groups adjacent buttons. On iOS 26+, wraps them in native `GlassContainer`
 * so their Liquid Glass shapes share specular context and merge smoothly.
 */
export function GlassPillGroup({
  children,
  spacing = 8,
  floating: _floating = false,
  style,
}: {
  children: React.ReactNode;
  spacing?: number;
  floating?: boolean;
  style?: StyleProp<ViewStyle>;
}) {
  const { colorScheme } = useMailxTheme();

  if (supportsNativeLiquidGlass()) {
    return (
      <GlassContainer
        key={colorScheme}
        spacing={spacing}
        style={[styles.groupRow, { gap: spacing }, style]}
      >
        {children}
      </GlassContainer>
    );
  }
  return <View style={[styles.groupRow, { gap: spacing }, style]}>{children}</View>;
}

/**
 * Single cohesive floating capsule for bottom action bars (Reader dock,
 * Inbox multi-select dock):
 * - iOS 26+: one continuous native Liquid Glass capsule (`UIGlassEffect`)
 * - iOS < 26: one continuous frosted `BlurView` capsule with soft outer shadow
 * - Android: one 100% opaque elevated capsule (zero multi-circle shadow noise)
 */
export function GlassDockCapsule({
  children,
  style,
}: {
  children: React.ReactNode;
  style?: StyleProp<ViewStyle>;
}) {
  return (
    <GlassSurface
      floating
      isInteractive
      borderRadius={26}
      style={[styles.dockCapsule, style]}
    >
      {children}
    </GlassSurface>
  );
}

export interface GlassDockActionProps {
  onPress: () => void;
  accessibilityLabel: string;
  icon: React.ReactNode;
  disabled?: boolean;
  active?: boolean;
  destructive?: boolean;
  haptic?: boolean;
}

export function GlassDockAction({
  onPress,
  accessibilityLabel,
  icon,
  disabled = false,
  active = false,
  destructive = false,
  haptic = true,
}: GlassDockActionProps) {
  const { palette } = useMailxTheme();
  const nativeLiquidGlass = supportsNativeLiquidGlass();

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
        styles.dockAction,
        {
          backgroundColor: active
            ? palette.controlActiveBg
            : !nativeLiquidGlass && pressed && !disabled
              ? destructive
                ? palette.controlDestructiveBg
                : palette.controlBg
              : "transparent",
        },
        !nativeLiquidGlass && pressed && !disabled
          ? styles.dockActionPressed
          : undefined,
        disabled ? styles.disabled : undefined,
      ]}
    >
      {icon}
    </Pressable>
  );
}

export interface GlassButtonProps {
  onPress: () => void;
  onLongPress?: () => void;
  accessibilityLabel: string;
  label?: string;
  icon?: React.ReactNode;
  trailing?: React.ReactNode;
  disabled?: boolean;
  active?: boolean;
  destructive?: boolean;
  compact?: boolean;
  /**
   * True for controls floating over content on Android / iOS < 26 (bottom dock, FAB).
   * On iOS 26+, default and `"nav"` buttons automatically use native `GlassView`
   * Liquid Glass while Android uses crisp shadow-free flat/ghost buttons.
   */
  floating?: boolean;
  /**
   * Set true when rendering inside a native `Stack.Screen` `headerRight`.
   * On iOS 26+, UIKit's `UINavigationBar` already wraps bar items in a native
   * Liquid Glass capsule, so this avoids rendering a nested inner pill border.
   */
  inNativeHeader?: boolean;
  /**
   * Visual hierarchy:
   * - "default": iOS 26+ native Liquid Glass pill; Android crisp flat tactile pill
   * - "nav": iOS 26+ native Liquid Glass icon button; Android borderless ghost icon
   * - "primary": solid high-contrast brand CTA (Send, Save, Add account, Retry)
   * - "ghost": borderless inline text/icon button on all platforms
   */
  variant?: "default" | "primary" | "ghost" | "nav";
  borderRadius?: number;
  style?: StyleProp<ViewStyle>;
  contentStyle?: StyleProp<ViewStyle>;
  haptic?: boolean;
}

export function GlassButton({
  onPress,
  onLongPress,
  accessibilityLabel,
  label,
  icon,
  trailing,
  disabled = false,
  active = false,
  destructive = false,
  compact = false,
  floating = false,
  inNativeHeader = false,
  variant = "default",
  borderRadius: customBorderRadius,
  style,
  contentStyle,
  haptic = true,
}: GlassButtonProps) {
  const { palette } = useMailxTheme();
  const nativeLiquidGlass = supportsNativeLiquidGlass();
  const isIconOnly = Boolean(icon) && !label && !trailing;
  const radius =
    customBorderRadius ??
    (isIconOnly ? (compact ? 18 : 22) : compact ? 17 : 20);

  const sizeStyle = isIconOnly
    ? compact
      ? styles.iconOnlyCompact
      : styles.iconOnly
    : compact
      ? styles.pillCompact
      : styles.pill;

  const handlePress = () => {
    if (disabled) return;
    if (haptic && Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    onPress();
  };

  const handleLongPress = () => {
    if (disabled || !onLongPress) return;
    if (haptic && Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Medium);
    }
    onLongPress();
  };

  const hitSlop = compact ? 6 : 4;

  // Native iOS 26+ UINavigationBar already supplies the outer Liquid Glass capsule
  if (inNativeHeader && nativeLiquidGlass) {
    const headerTextColor = destructive
      ? palette.destructive
      : active
        ? palette.primary
        : palette.text;
    return (
      <Pressable
        onPress={handlePress}
        onLongPress={onLongPress ? handleLongPress : undefined}
        disabled={disabled}
        hitSlop={hitSlop}
        accessibilityRole="button"
        accessibilityLabel={accessibilityLabel}
        accessibilityState={{ disabled, selected: active }}
        style={() => [
          styles.nativeHeaderInner,
          !label ? styles.nativeHeaderIconOnly : undefined,
          disabled ? styles.disabled : undefined,
          style,
          contentStyle,
        ]}
      >
        {icon}
        {label ? (
          <Text
            numberOfLines={1}
            style={[
              styles.buttonLabel,
              compact ? styles.buttonLabelCompact : undefined,
              { color: headerTextColor },
            ]}
          >
            {label}
          </Text>
        ) : null}
        {trailing}
      </Pressable>
    );
  }

  if (variant === "primary") {
    return (
      <Pressable
        onPress={handlePress}
        onLongPress={onLongPress ? handleLongPress : undefined}
        disabled={disabled}
        hitSlop={hitSlop}
        accessibilityRole="button"
        accessibilityLabel={accessibilityLabel}
        accessibilityState={{ disabled, selected: active }}
        style={({ pressed }) => [
          styles.buttonInner,
          sizeStyle,
          {
            borderRadius: radius,
            backgroundColor: destructive
              ? palette.destructive
              : palette.primary,
          },
          pressed && !disabled ? styles.pressed : undefined,
          disabled ? styles.disabled : undefined,
          style,
          contentStyle,
        ]}
      >
        {icon}
        {label ? (
          <Text
            numberOfLines={1}
            style={[
              styles.buttonLabel,
              compact ? styles.buttonLabelCompact : undefined,
              { color: palette.primaryText },
            ]}
          >
            {label}
          </Text>
        ) : null}
        {trailing}
      </Pressable>
    );
  }

  if (
    variant === "ghost" ||
    ((variant === "nav" || (inNativeHeader && isIconOnly)) && !nativeLiquidGlass)
  ) {
    const ghostTextColor = destructive
      ? palette.destructive
      : active
        ? palette.controlActiveText
        : palette.text;
    return (
      <Pressable
        onPress={handlePress}
        onLongPress={onLongPress ? handleLongPress : undefined}
        disabled={disabled}
        hitSlop={hitSlop}
        accessibilityRole="button"
        accessibilityLabel={accessibilityLabel}
        accessibilityState={{ disabled, selected: active }}
        style={({ pressed }) => [
          styles.buttonInner,
          sizeStyle,
          {
            borderRadius: radius,
            backgroundColor: active
              ? palette.controlActiveBg
              : pressed && !disabled
                ? palette.controlBg
                : "transparent",
          },
          disabled ? styles.disabled : undefined,
          style,
          contentStyle,
        ]}
      >
        {icon}
        {label ? (
          <Text
            numberOfLines={1}
            style={[
              styles.buttonLabel,
              compact ? styles.buttonLabelCompact : undefined,
              { color: ghostTextColor },
            ]}
          >
            {label}
          </Text>
        ) : null}
        {trailing}
      </Pressable>
    );
  }

  // On iOS 26+, default and "nav" buttons always render native Liquid Glass;
  // on Android / older iOS, only explicitly `floating` buttons use floating chrome.
  if (nativeLiquidGlass || floating) {
    const floatingTint =
      Platform.OS === "ios"
        ? destructive
          ? palette.iosGlassDestructiveTint
          : active
            ? palette.iosGlassActiveTint
            : undefined
        : destructive
          ? palette.controlDestructiveBg
          : active
            ? palette.controlActiveBg
            : palette.floatingBg;

    const floatingTextColor = destructive
      ? palette.destructive
      : active
        ? palette.controlActiveText
        : palette.text;

    return (
      <Pressable
        onPress={handlePress}
        onLongPress={onLongPress ? handleLongPress : undefined}
        disabled={disabled}
        hitSlop={hitSlop}
        accessibilityRole="button"
        accessibilityLabel={accessibilityLabel}
        accessibilityState={{ disabled, selected: active }}
        style={({ pressed }) => [
          !nativeLiquidGlass && pressed && !disabled
            ? styles.pressed
            : undefined,
          disabled ? styles.disabled : undefined,
          style,
        ]}
      >
        <GlassSurface
          floating
          isInteractive={!disabled}
          tintColor={floatingTint}
          borderRadius={radius}
          style={[styles.buttonInner, sizeStyle, contentStyle]}
        >
          {icon}
          {label ? (
            <Text
              numberOfLines={1}
              style={[
                styles.buttonLabel,
                compact ? styles.buttonLabelCompact : undefined,
                { color: floatingTextColor },
              ]}
            >
              {label}
            </Text>
          ) : null}
          {trailing}
        </GlassSurface>
      </Pressable>
    );
  }

  // Android & iOS < 26 inline flat tactile pill (zero elevation shadow bleed)
  const bg = destructive
    ? palette.controlDestructiveBg
    : active
      ? palette.controlActiveBg
      : palette.controlBg;

  const borderColor = destructive
    ? palette.controlDestructiveBorder
    : active
      ? palette.controlActiveBorder
      : palette.controlBorder;

  const borderWidth = active || destructive ? 1 : StyleSheet.hairlineWidth;

  const textColor = destructive
    ? palette.destructive
    : active
      ? palette.controlActiveText
      : palette.text;

  return (
    <Pressable
      onPress={handlePress}
      onLongPress={onLongPress ? handleLongPress : undefined}
      disabled={disabled}
      hitSlop={hitSlop}
      accessibilityRole="button"
      accessibilityLabel={accessibilityLabel}
      accessibilityState={{ disabled, selected: active }}
      style={({ pressed }) => [
        styles.buttonInner,
        sizeStyle,
        {
          borderRadius: radius,
          backgroundColor: bg,
          borderColor,
          borderWidth,
        },
        pressed && !disabled ? styles.pressed : undefined,
        disabled ? styles.disabled : undefined,
        style,
        contentStyle,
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
      {trailing}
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
  nativeHeaderInner: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "center",
    gap: 4,
    paddingHorizontal: 8,
    minHeight: 34,
  },
  nativeHeaderIconOnly: {
    width: 34,
    height: 34,
    paddingHorizontal: 0,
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
  dockCapsule: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 8,
    paddingVertical: 5,
    gap: 4,
    ...Platform.select({
      android: { elevation: 5 },
      default: {},
    }),
  },
  dockAction: {
    width: 48,
    height: 42,
    borderRadius: 999,
    alignItems: "center",
    justifyContent: "center",
  },
  dockActionPressed: {
    opacity: 0.82,
    transform: [{ scale: 0.94 }],
  },
});
