import React from "react";
import {
  Image,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  TextInput,
  View,
  type TextInputProps,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import type { MobileMailProvider } from "@/features/accounts/providers";
import { useMailxTheme } from "@/theme/theme-context";

export type SettingsIoniconName = keyof typeof Ionicons.glyphMap;

export interface SettingsGroupProps {
  title?: string;
  footer?: string;
  footerTone?: "default" | "warning" | "danger";
  cardPadding?: number;
  children: React.ReactNode;
}

/**
 * Inset rounded surface group aligned with Settings Level-1 & iOS/Android
 * grouped form geometry (no full-bleed 1px row dividers).
 */
export function SettingsGroup({
  title,
  footer,
  footerTone = "default",
  cardPadding = 6,
  children,
}: SettingsGroupProps) {
  const { palette } = useMailxTheme();
  const footerColor =
    footerTone === "danger"
      ? palette.destructive
      : footerTone === "warning"
        ? palette.warning
        : palette.textMuted;

  return (
    <View style={styles.groupBlock}>
      {title ? (
        <Text style={[styles.groupTitle, { color: palette.textSubtle }]}>
          {title}
        </Text>
      ) : null}
      <View
        style={[
          styles.groupCard,
          { backgroundColor: palette.surface, padding: cardPadding },
        ]}
      >
        {children}
      </View>
      {footer ? (
        <Text style={[styles.groupFooter, { color: footerColor }]}>
          {footer}
        </Text>
      ) : null}
    </View>
  );
}

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  destructive?: boolean;
}

export interface SettingsSegmentedRowProps<T extends string> {
  label?: string;
  subtitle?: string;
  value: T;
  options: readonly SegmentedOption<T>[];
  onChange: (value: T) => void;
}

/**
 * Equal-width inset segmented control for 2-3 short enum options.
 * Uses flat elevation-free surfaces so Android and iOS stay equally crisp.
 */
export function SettingsSegmentedRow<T extends string>({
  label,
  subtitle,
  value,
  options,
  onChange,
}: SettingsSegmentedRowProps<T>) {
  const { palette } = useMailxTheme();

  return (
    <View style={styles.segmentedBlock}>
      {label ? (
        <View style={styles.segmentedHeader}>
          <Text style={[styles.rowLabel, { color: palette.text }]}>{label}</Text>
          {subtitle ? (
            <Text style={[styles.rowSubtitle, { color: palette.textSubtle }]}>
              {subtitle}
            </Text>
          ) : null}
        </View>
      ) : null}
      <View
        style={[
          styles.segmentedTrack,
          { backgroundColor: palette.surfaceMuted },
        ]}
      >
        {options.map((opt) => {
          const active = opt.value === value;
          const activeBg = opt.destructive
            ? palette.controlDestructiveBg
            : palette.isDark
              ? palette.controlActiveBg
              : palette.surface;
          const activeBorder = opt.destructive
            ? palette.controlDestructiveBorder
            : palette.isDark
              ? palette.controlActiveBorder
              : palette.cardBorder;
          const activeText = opt.destructive
            ? palette.destructive
            : palette.isDark
              ? palette.controlActiveText
              : palette.text;

          return (
            <Pressable
              key={opt.value}
              onPress={() => {
                if (active) return;
                if (Platform.OS === "ios") {
                  void Haptics.selectionAsync();
                }
                onChange(opt.value);
              }}
              accessibilityRole="radio"
              accessibilityState={{ checked: active }}
              accessibilityLabel={opt.label}
              style={({ pressed }) => [
                styles.segmentedItem,
                active
                  ? {
                      backgroundColor: activeBg,
                      borderColor: activeBorder,
                    }
                  : pressed
                    ? { backgroundColor: palette.rowPressBg }
                    : undefined,
              ]}
            >
              <Text
                numberOfLines={1}
                style={[
                  styles.segmentedItemText,
                  {
                    color: active ? activeText : palette.textMuted,
                    fontWeight: active ? "600" : "500",
                  },
                ]}
              >
                {opt.label}
              </Text>
            </Pressable>
          );
        })}
      </View>
    </View>
  );
}

export interface SettingsValueRowProps {
  label: string;
  subtitle?: string;
  valueLabel: string;
  icon?: SettingsIoniconName;
  iconColor?: string;
  leading?: React.ReactNode;
  trailingIcon?: "expand" | "forward";
  disabled?: boolean;
  onPress: () => void;
}

/**
 * Interactive settings row for 4+ options or rich choices; opens a
 * `SettingsPickerSheet` on tap, or a secondary action sheet when `trailingIcon="forward"`.
 */
export function SettingsValueRow({
  label,
  subtitle,
  valueLabel,
  icon,
  iconColor,
  leading,
  trailingIcon = "expand",
  disabled = false,
  onPress,
}: SettingsValueRowProps) {
  const { palette } = useMailxTheme();

  return (
    <Pressable
      disabled={disabled}
      onPress={() => {
        if (Platform.OS === "ios") {
          void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
        }
        onPress();
      }}
      accessibilityRole="button"
      accessibilityState={{ disabled }}
      accessibilityLabel={valueLabel ? `${label}, ${valueLabel}` : label}
      style={({ pressed }) => [
        styles.valueRow,
        pressed ? { backgroundColor: palette.rowPressBg } : undefined,
        disabled ? { opacity: 0.5 } : undefined,
      ]}
    >
      <View style={styles.valueRowLeft}>
        {leading ? (
          leading
        ) : icon ? (
          <View
            style={[
              styles.rowIconBadge,
              { backgroundColor: palette.surfaceMuted },
            ]}
          >
            <Ionicons
              name={icon}
              size={17}
              color={iconColor ?? palette.textMuted}
            />
          </View>
        ) : null}
        <View style={styles.valueRowTextCol}>
          <Text
            style={[styles.rowLabel, { color: palette.text }]}
            numberOfLines={1}
          >
            {label}
          </Text>
          {subtitle ? (
            <Text
              style={[styles.rowSubtitle, { color: palette.textSubtle }]}
              numberOfLines={2}
            >
              {subtitle}
            </Text>
          ) : null}
        </View>
      </View>
      <View style={styles.valueRowRight}>
        {valueLabel ? (
          <Text
            style={[styles.valueLabel, { color: palette.textMuted }]}
            numberOfLines={1}
          >
            {valueLabel}
          </Text>
        ) : null}
        <Ionicons
          name={trailingIcon === "forward" ? "chevron-forward" : "chevron-expand"}
          size={15}
          color={palette.textSubtle}
        />
      </View>
    </Pressable>
  );
}

export interface SettingsSwitchRowProps {
  label: string;
  subtitle?: string;
  value: boolean;
  disabled?: boolean;
  onValueChange: (next: boolean) => void;
}

export function SettingsSwitchRow({
  label,
  subtitle,
  value,
  disabled = false,
  onValueChange,
}: SettingsSwitchRowProps) {
  const { palette } = useMailxTheme();

  return (
    <View style={[styles.switchRow, disabled ? { opacity: 0.55 } : undefined]}>
      <View style={styles.switchTextCol}>
        <Text style={[styles.rowLabel, { color: palette.text }]}>{label}</Text>
        {subtitle ? (
          <Text style={[styles.rowSubtitle, { color: palette.textSubtle }]}>
            {subtitle}
          </Text>
        ) : null}
      </View>
      <Switch
        value={value}
        disabled={disabled}
        onValueChange={onValueChange}
        trackColor={{ false: palette.controlBg, true: palette.primary }}
      />
    </View>
  );
}

export interface FormTextFieldRowProps {
  label: string;
  value: string;
  onChangeText: (text: string) => void;
  placeholder?: string;
  secureTextEntry?: boolean;
  keyboardType?: TextInputProps["keyboardType"];
  autoCapitalize?: TextInputProps["autoCapitalize"];
  returnKeyType?: TextInputProps["returnKeyType"];
  onSubmitEditing?: () => void;
  trailing?: React.ReactNode;
}

/**
 * Clean borderless inline form row (fixed left label + right input).
 */
export function FormTextFieldRow({
  label,
  value,
  onChangeText,
  placeholder,
  secureTextEntry = false,
  keyboardType,
  autoCapitalize = "none",
  returnKeyType,
  onSubmitEditing,
  trailing,
}: FormTextFieldRowProps) {
  const { palette } = useMailxTheme();

  return (
    <View style={styles.formFieldRow}>
      <Text
        style={[styles.formFieldLabel, { color: palette.textMuted }]}
        numberOfLines={1}
      >
        {label}
      </Text>
      <TextInput
        value={value}
        onChangeText={onChangeText}
        placeholder={placeholder}
        placeholderTextColor={palette.textSubtle}
        secureTextEntry={secureTextEntry}
        keyboardType={keyboardType}
        autoCapitalize={autoCapitalize}
        autoCorrect={false}
        spellCheck={false}
        returnKeyType={returnKeyType}
        onSubmitEditing={onSubmitEditing}
        style={[styles.formFieldInput, { color: palette.text }]}
      />
      {trailing}
    </View>
  );
}

export interface SettingsPickerOption<T extends string | number> {
  value: T;
  label: string;
  description?: string;
  icon?: SettingsIoniconName;
  iconColor?: string;
  leading?: React.ReactNode;
  destructive?: boolean;
}

export interface SettingsPickerSheetProps<T extends string | number> {
  visible: boolean;
  onClose: () => void;
  title: string;
  subtitle?: string;
  value: T;
  options: readonly SettingsPickerOption<T>[];
  onSelect: (value: T) => void;
  closeAccessibilityLabel?: string;
}

/**
 * Crafted bottom single-select picker sheet with an inset option tray,
 * semantic icon badges, optional subtitles, and filled-circle radio checkmarks.
 */
export function SettingsPickerSheet<T extends string | number>({
  visible,
  onClose,
  title,
  subtitle,
  value,
  options,
  onSelect,
  closeAccessibilityLabel,
}: SettingsPickerSheetProps<T>) {
  const { palette } = useMailxTheme();

  return (
    <BottomSheetModal
      visible={visible}
      onClose={onClose}
      title={title}
      subtitle={subtitle}
      closeAccessibilityLabel={closeAccessibilityLabel}
    >
      {({ closeThen }) => (
        <ScrollView
          style={styles.pickerScroll}
          contentContainerStyle={styles.pickerScrollContent}
          showsVerticalScrollIndicator={false}
        >
          <View
            style={[
              styles.pickerTray,
              { backgroundColor: palette.surfaceMuted },
            ]}
          >
            {options.map((opt) => {
              const selected = opt.value === value;
              const activeBorder = opt.destructive
                ? palette.controlDestructiveBorder
                : palette.controlActiveBorder;
              const activeBg = palette.isDark
                ? opt.destructive
                  ? palette.controlDestructiveBg
                  : palette.selectionBg
                : palette.surface;
              const radioFill = opt.destructive
                ? palette.destructive
                : palette.primary;

              return (
                <Pressable
                  key={String(opt.value)}
                  onPress={() => {
                    if (Platform.OS === "ios") {
                      void Haptics.selectionAsync();
                    }
                    onSelect(opt.value);
                    closeThen();
                  }}
                  accessibilityRole="radio"
                  accessibilityState={{ checked: selected }}
                  accessibilityLabel={
                    opt.description ? `${opt.label}, ${opt.description}` : opt.label
                  }
                  style={({ pressed }) => [
                    styles.pickerOption,
                    selected
                      ? {
                          backgroundColor: activeBg,
                          borderColor: activeBorder,
                        }
                      : pressed
                        ? { backgroundColor: palette.rowPressBg }
                        : undefined,
                  ]}
                >
                  <View style={styles.pickerOptionLeft}>
                    {opt.leading ? (
                      opt.leading
                    ) : opt.icon ? (
                      <View
                        style={[
                          styles.pickerIconBadge,
                          {
                            backgroundColor: selected
                              ? opt.destructive
                                ? palette.controlDestructiveBg
                                : palette.controlActiveBg
                              : palette.surface,
                          },
                        ]}
                      >
                        <Ionicons
                          name={opt.icon}
                          size={18}
                          color={
                            opt.iconColor ??
                            (opt.destructive
                              ? palette.destructive
                              : selected
                                ? palette.primary
                                : palette.textMuted)
                          }
                        />
                      </View>
                    ) : null}

                    <View style={styles.pickerOptionTextCol}>
                      <Text
                        style={[
                          styles.pickerOptionLabel,
                          {
                            color: opt.destructive
                              ? palette.destructive
                              : palette.text,
                            fontWeight: selected ? "600" : "500",
                          },
                        ]}
                        numberOfLines={1}
                      >
                        {opt.label}
                      </Text>
                      {opt.description ? (
                        <Text
                          style={[
                            styles.pickerOptionDesc,
                            { color: palette.textMuted },
                          ]}
                          numberOfLines={2}
                        >
                          {opt.description}
                        </Text>
                      ) : null}
                    </View>
                  </View>

                  <View
                    style={[
                      styles.radioCircle,
                      selected
                        ? {
                            backgroundColor: radioFill,
                            borderColor: radioFill,
                          }
                        : {
                            borderColor: palette.border,
                          },
                    ]}
                  >
                    {selected ? (
                      <Ionicons
                        name="checkmark"
                        size={14}
                        color={palette.onBrand}
                      />
                    ) : null}
                  </View>
                </Pressable>
              );
            })}
          </View>
        </ScrollView>
      )}
    </BottomSheetModal>
  );
}

export interface ProviderLogoBadgeProps {
  provider: MobileMailProvider;
  accountColor?: string | null;
  showColorDot?: boolean;
  size?: number;
}

/**
 * Consistent rounded-squircle backing badge for official provider logos
 * so transparent PNG marks stay clean on both light and dark themes.
 */
export function ProviderLogoBadge({
  provider,
  accountColor,
  showColorDot = false,
  size = 38,
}: ProviderLogoBadgeProps) {
  const { palette } = useMailxTheme();
  const radius = Math.round(size * 0.28);
  const logoSize = Math.round(size * 0.66);

  return (
    <View style={[styles.badgeWrap, { width: size, height: size }]}>
      {provider.logo ? (
        <View
          style={[
            styles.logoBacking,
            {
              width: size,
              height: size,
              borderRadius: radius,
              backgroundColor: palette.logoBadgeBg,
              borderColor: palette.cardBorder,
            },
          ]}
        >
          <Image
            source={provider.logo}
            style={[
              { width: logoSize, height: logoSize },
              provider.logoShape === "launcher"
                ? { borderRadius: Math.round(logoSize * 0.22) }
                : undefined,
            ]}
            resizeMode="contain"
          />
        </View>
      ) : (
        <View
          style={[
            styles.logoBacking,
            {
              width: size,
              height: size,
              borderRadius: radius,
              backgroundColor: accountColor || palette.controlActiveBg,
              borderColor: palette.cardBorder,
            },
          ]}
        >
          <Ionicons
            name={showColorDot ? "mail" : "server-outline"}
            size={Math.round(size * 0.48)}
            color={accountColor ? palette.onBrand : palette.primary}
          />
        </View>
      )}
      {showColorDot && accountColor ? (
        <View
          style={[
            styles.badgeColorDot,
            {
              backgroundColor: accountColor,
              borderColor: palette.surface,
            },
          ]}
        />
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  groupBlock: {
    gap: 8,
  },
  groupTitle: {
    fontSize: 12.5,
    fontWeight: "600",
    paddingHorizontal: 10,
    letterSpacing: 0.2,
  },
  groupCard: {
    borderRadius: 18,
    gap: 2,
  },
  groupFooter: {
    fontSize: 12.5,
    lineHeight: 18,
    paddingHorizontal: 10,
  },
  segmentedBlock: {
    paddingHorizontal: 10,
    paddingVertical: 10,
    gap: 10,
  },
  segmentedHeader: {
    gap: 2,
  },
  segmentedTrack: {
    flexDirection: "row",
    alignItems: "center",
    padding: 3,
    borderRadius: 11,
    gap: 3,
    minHeight: 38,
  },
  segmentedItem: {
    flex: 1,
    minHeight: 32,
    borderRadius: 8.5,
    paddingHorizontal: 6,
    paddingVertical: 6,
    alignItems: "center",
    justifyContent: "center",
    borderWidth: 1,
    borderColor: "transparent",
  },
  segmentedItemText: {
    fontSize: 13.5,
  },
  valueRow: {
    minHeight: 50,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
  },
  valueRowLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 11,
    flex: 1,
    minWidth: 0,
  },
  valueRowTextCol: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  valueRowRight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    flexShrink: 1,
    maxWidth: "46%",
  },
  rowIconBadge: {
    width: 30,
    height: 30,
    borderRadius: 9,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  rowLabel: {
    fontSize: 15.5,
    fontWeight: "500",
  },
  rowSubtitle: {
    fontSize: 12.5,
    lineHeight: 17,
  },
  valueLabel: {
    fontSize: 14.5,
    flexShrink: 1,
  },
  switchRow: {
    minHeight: 50,
    paddingHorizontal: 12,
    paddingVertical: 8,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
  },
  switchTextCol: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  formFieldRow: {
    minHeight: 50,
    paddingHorizontal: 12,
    borderRadius: 12,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  formFieldLabel: {
    width: 96,
    fontSize: 14.5,
    fontWeight: "500",
    flexShrink: 0,
  },
  formFieldInput: {
    flex: 1,
    fontSize: 15.5,
    paddingVertical: 11,
  },
  pickerScroll: {
    flexGrow: 0,
  },
  pickerScrollContent: {
    paddingHorizontal: 14,
    paddingTop: 2,
    paddingBottom: 6,
  },
  pickerTray: {
    borderRadius: 16,
    padding: 6,
    gap: 4,
  },
  pickerOption: {
    minHeight: 50,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
    borderWidth: 1,
    borderColor: "transparent",
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
  },
  pickerOptionLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    flex: 1,
    minWidth: 0,
  },
  pickerIconBadge: {
    width: 32,
    height: 32,
    borderRadius: 9,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  pickerOptionTextCol: {
    flex: 1,
    minWidth: 0,
    gap: 2,
  },
  pickerOptionLabel: {
    fontSize: 15.5,
  },
  pickerOptionDesc: {
    fontSize: 12.5,
    lineHeight: 17,
  },
  radioCircle: {
    width: 22,
    height: 22,
    borderRadius: 11,
    borderWidth: 1.5,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  badgeWrap: {
    position: "relative",
    flexShrink: 0,
  },
  logoBacking: {
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  badgeColorDot: {
    position: "absolute",
    right: -2,
    bottom: -2,
    width: 11,
    height: 11,
    borderRadius: 5.5,
    borderWidth: 2,
  },
});
