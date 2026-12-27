import React, { useEffect, useMemo, useState } from "react";
import {
  ActivityIndicator,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import type { MailTag } from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import {
  buildTagToggleDiff,
  computeTagCheckState,
  getTagPillColors,
  nextTagColor,
  parseHexRgb,
  type TagTargetLike,
} from "@/lib/mail-card-helpers";
import { formatMobileError } from "@/lib/errors";
import { useMailxTheme } from "@/theme/theme-context";
import {
  DEFAULT_TAG_COLOR_HEX,
  TAG_COLOR_PRESETS,
  TAG_STARTER_COLORS,
} from "@/theme/tokens";

export interface TagPickerSheetProps {
  visible: boolean;
  onClose: () => void;
  tags: readonly MailTag[];
  targets: readonly TagTargetLike[];
  onApplyDiff: (addTagIds: string[], removeTagIds: string[]) => Promise<void>;
  onCreateAndApply: (name: string, color: string) => Promise<void>;
}

export function TagPickerSheet({
  visible,
  onClose,
  tags,
  targets,
  onApplyDiff,
  onCreateAndApply,
}: TagPickerSheetProps) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();

  const [query, setQuery] = useState("");
  const [pickedColor, setPickedColor] = useState<string | null>(null);
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);

  useEffect(() => {
    if (!visible) return;
    setQuery("");
    setPickedColor(null);
    setBusyKey(null);
    setErrorText(null);
  }, [visible]);

  const trimmed = query.trim();
  const lowered = trimmed.toLowerCase();

  const filtered = useMemo(
    () =>
      lowered
        ? tags.filter((tag) => tag.name.toLowerCase().includes(lowered))
        : [...tags],
    [tags, lowered],
  );

  const exactExists = useMemo(
    () =>
      Boolean(lowered) &&
      tags.some((tag) => tag.name.toLowerCase() === lowered),
    [tags, lowered],
  );

  const canCreate = trimmed.length > 0 && trimmed.length <= 64 && !exactExists;
  const createColor = pickedColor ?? nextTagColor(tags);
  const showStarters = tags.length === 0 && trimmed.length === 0;

  const starterPresets = useMemo(
    () => [
      {
        key: "toReply",
        name: t("mail:tags.starterToReply", { defaultValue: "To Reply" }),
        color: TAG_STARTER_COLORS.toReply,
      },
      {
        key: "toDo",
        name: t("mail:tags.starterToDo", { defaultValue: "To Do" }),
        color: TAG_STARTER_COLORS.toDo,
      },
      {
        key: "followUp",
        name: t("mail:tags.starterFollowUp", { defaultValue: "Follow Up" }),
        color: TAG_STARTER_COLORS.followUp,
      },
    ],
    [t],
  );

  const handleToggle = async (tag: MailTag) => {
    if (busyKey !== null || targets.length === 0) return;
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    const { addTagIds, removeTagIds } = buildTagToggleDiff(tag.id, targets);
    setBusyKey(tag.id);
    setErrorText(null);
    try {
      await onApplyDiff(addTagIds, removeTagIds);
    } catch (error: unknown) {
      setErrorText(formatMobileError(error, t));
    } finally {
      setBusyKey(null);
    }
  };

  const handleCreate = async (name: string, color: string) => {
    if (busyKey !== null || targets.length === 0) return;
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    setBusyKey(`create:${name}`);
    setErrorText(null);
    try {
      await onCreateAndApply(name, color);
      setQuery("");
      setPickedColor(null);
    } catch (error: unknown) {
      setErrorText(formatMobileError(error, t));
    } finally {
      setBusyKey(null);
    }
  };

  return (
    <BottomSheetModal
      visible={visible}
      onClose={onClose}
      title={t("mail:tags.title", { defaultValue: "Tags" })}
      closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      cardStyle={styles.card}
    >
      <View style={styles.body}>
        <View
          style={[
            styles.searchBox,
            {
              backgroundColor: palette.controlBg,
              borderColor: palette.controlBorder,
            },
          ]}
        >
          <Ionicons name="search" size={16} color={palette.textSubtle} />
          <TextInput
            value={query}
            onChangeText={(next) => {
              setQuery(next);
              if (errorText) setErrorText(null);
            }}
            maxLength={64}
            placeholder={t("mail:tags.searchPlaceholder", {
              defaultValue: "Search or create tag…",
            })}
            placeholderTextColor={palette.textSubtle}
            style={[styles.searchInput, { color: palette.text }]}
            returnKeyType="done"
          />
          {query.length > 0 ? (
            <Pressable
              onPress={() => setQuery("")}
              hitSlop={8}
              accessibilityLabel={t("common:clear", { defaultValue: "Clear" })}
            >
              <Ionicons
                name="close-circle"
                size={16}
                color={palette.textSubtle}
              />
            </Pressable>
          ) : null}
        </View>

        {showStarters ? (
          <View style={styles.starterBlock}>
            <Text style={[styles.starterHint, { color: palette.textMuted }]}>
              {t("mail:tags.starterHint", {
                defaultValue: "Quick starter tags",
              })}
            </Text>
            <View style={styles.starterRow}>
              {starterPresets.map((preset) => {
                const colors = getTagPillColors(preset.color, palette.isDark);
                return (
                  <Pressable
                    key={preset.key}
                    disabled={busyKey !== null}
                    onPress={() => void handleCreate(preset.name, preset.color)}
                    style={({ pressed }) => [
                      styles.starterPill,
                      {
                        backgroundColor: colors.bg,
                        opacity: pressed || busyKey !== null ? 0.65 : 1,
                      },
                    ]}
                  >
                    <View
                      style={[
                        styles.colorDotSmall,
                        { backgroundColor: colors.dot },
                      ]}
                    />
                    <Text
                      style={[styles.starterPillText, { color: colors.text }]}
                    >
                      {preset.name}
                    </Text>
                  </Pressable>
                );
              })}
            </View>
          </View>
        ) : null}

        {filtered.length > 0 ? (
          <ScrollView
            style={styles.scrollList}
            contentContainerStyle={styles.scrollListContent}
            keyboardShouldPersistTaps="handled"
          >
            {filtered.map((tag) => {
              const checkState = computeTagCheckState(tag.id, targets);
              const isBusy = busyKey === tag.id;
              const dotColor = parseHexRgb(tag.color)
                ? tag.color.trim()
                : DEFAULT_TAG_COLOR_HEX;
              return (
                <Pressable
                  key={tag.id}
                  disabled={busyKey !== null}
                  onPress={() => void handleToggle(tag)}
                  style={({ pressed }) => [
                    styles.tagRow,
                    pressed
                      ? { backgroundColor: palette.surfaceMuted }
                      : undefined,
                  ]}
                >
                  <View
                    style={[
                      styles.checkbox,
                      checkState === "unchecked"
                        ? {
                            borderColor: palette.border,
                            backgroundColor: palette.surface,
                          }
                        : {
                            borderColor: palette.primary,
                            backgroundColor: palette.primary,
                          },
                    ]}
                  >
                    {checkState === "checked" ? (
                      <Ionicons
                        name="checkmark"
                        size={13}
                        color={palette.onBrand}
                      />
                    ) : checkState === "indeterminate" ? (
                      <Ionicons
                        name="remove"
                        size={13}
                        color={palette.onBrand}
                      />
                    ) : null}
                  </View>
                  <View
                    style={[styles.colorDot, { backgroundColor: dotColor }]}
                  />
                  <Text
                    style={[styles.tagRowName, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {tag.name}
                  </Text>
                  {isBusy ? (
                    <ActivityIndicator size="small" color={palette.primary} />
                  ) : null}
                </Pressable>
              );
            })}
          </ScrollView>
        ) : !showStarters && !canCreate ? (
          <Text style={[styles.emptyText, { color: palette.textSubtle }]}>
            {t("mail:tags.empty", { defaultValue: "No matching tags" })}
          </Text>
        ) : null}

        {canCreate ? (
          <View
            style={[
              styles.createSection,
              { borderTopColor: palette.listDivider },
            ]}
          >
            <View style={styles.swatchRow}>
              {TAG_COLOR_PRESETS.map((hex) => {
                const selected = hex === createColor.toLowerCase();
                return (
                  <Pressable
                    key={hex}
                    disabled={busyKey !== null}
                    onPress={() => setPickedColor(hex)}
                    style={[
                      styles.swatch,
                      { backgroundColor: hex },
                      selected
                        ? [
                            styles.swatchSelected,
                            { borderColor: palette.text },
                          ]
                        : undefined,
                    ]}
                  >
                    {selected ? (
                      <Ionicons
                        name="checkmark"
                        size={12}
                        color={palette.onBrand}
                      />
                    ) : null}
                  </Pressable>
                );
              })}
            </View>
            <Pressable
              disabled={busyKey !== null}
              onPress={() => void handleCreate(trimmed, createColor)}
              style={({ pressed }) => [
                styles.createActionRow,
                {
                  backgroundColor: pressed
                    ? palette.controlActiveBg
                    : palette.controlBg,
                },
              ]}
            >
              <Ionicons name="add" size={18} color={palette.primary} />
              <View
                style={[styles.colorDot, { backgroundColor: createColor }]}
              />
              <Text
                style={[styles.createActionText, { color: palette.text }]}
                numberOfLines={1}
              >
                {t("mail:tags.createNamed", {
                  name: trimmed,
                  defaultValue: `Create tag "${trimmed}"`,
                })}
              </Text>
            </Pressable>
          </View>
        ) : null}

        {errorText ? (
          <Text style={[styles.errorText, { color: palette.destructive }]}>
            {errorText}
          </Text>
        ) : null}
      </View>
    </BottomSheetModal>
  );
}

export interface TagFormSheetProps {
  visible: boolean;
  mode: "create" | "edit";
  initialName?: string;
  initialColor?: string;
  existingTags?: readonly Pick<MailTag, "color">[];
  onClose: () => void;
  onSubmit: (values: { name: string; color: string }) => Promise<void>;
}

export function TagFormSheet({
  visible,
  mode,
  initialName = "",
  initialColor,
  existingTags = [],
  onClose,
  onSubmit,
}: TagFormSheetProps) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();

  const [name, setName] = useState(initialName);
  const [color, setColor] = useState(
    initialColor ?? nextTagColor(existingTags),
  );
  const [saving, setSaving] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);

  useEffect(() => {
    if (!visible) return;
    setName(initialName);
    setColor(initialColor ?? nextTagColor(existingTags));
    setSaving(false);
    setErrorText(null);
  }, [visible, initialName, initialColor, existingTags]);

  const normalizedColor = color.trim().toLowerCase();
  const isCustomHex =
    Boolean(parseHexRgb(normalizedColor)) &&
    !TAG_COLOR_PRESETS.includes(normalizedColor);

  const handleSave = async (
    closeThen: (afterClose?: () => void) => void,
  ) => {
    const trimmed = name.trim();
    if (!trimmed || saving) return;
    setSaving(true);
    setErrorText(null);
    try {
      await onSubmit({
        name: trimmed,
        color: parseHexRgb(normalizedColor)
          ? normalizedColor
          : DEFAULT_TAG_COLOR_HEX,
      });
      closeThen();
    } catch (error: unknown) {
      setErrorText(formatMobileError(error, t));
    } finally {
      setSaving(false);
    }
  };

  return (
    <BottomSheetModal
      visible={visible}
      onClose={onClose}
      title={
        mode === "edit"
          ? t("mail:tags.editTagTitle", { defaultValue: "Edit tag" })
          : t("mail:tags.newTagTitle", { defaultValue: "New tag" })
      }
      closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      cardStyle={styles.card}
    >
      {({ closeThen }) => (
        <View style={styles.formBody}>
          <TextInput
            value={name}
            onChangeText={(next) => {
              setName(next);
              if (errorText) setErrorText(null);
            }}
            maxLength={64}
            placeholder={t("mail:tags.namePlaceholder", {
              defaultValue: "Tag name",
            })}
            placeholderTextColor={palette.textSubtle}
            style={[
              styles.formInput,
              {
                backgroundColor: palette.controlBg,
                borderColor: palette.controlBorder,
                color: palette.text,
              },
            ]}
          />

          <Text style={[styles.formLabel, { color: palette.textMuted }]}>
            {t("mail:tags.colorLabel", { defaultValue: "Tag color" })}
          </Text>

          <View style={styles.swatchRow}>
            {TAG_COLOR_PRESETS.map((hex) => {
              const selected = hex === normalizedColor;
              return (
                <Pressable
                  key={hex}
                  disabled={saving}
                  onPress={() => setColor(hex)}
                  style={[
                    styles.swatchLarge,
                    { backgroundColor: hex },
                    selected
                      ? [styles.swatchSelected, { borderColor: palette.text }]
                      : undefined,
                  ]}
                >
                  {selected ? (
                    <Ionicons
                      name="checkmark"
                      size={14}
                      color={palette.onBrand}
                    />
                  ) : null}
                </Pressable>
              );
            })}
            {isCustomHex ? (
              <View
                style={[
                  styles.swatchLarge,
                  styles.swatchSelected,
                  {
                    backgroundColor: normalizedColor,
                    borderColor: palette.text,
                  },
                ]}
              >
                <Ionicons name="checkmark" size={14} color={palette.onBrand} />
              </View>
            ) : null}
          </View>

          {errorText ? (
            <Text style={[styles.errorText, { color: palette.destructive }]}>
              {errorText}
            </Text>
          ) : null}

          <View style={styles.formActions}>
            <Pressable
              disabled={saving}
              onPress={() => closeThen()}
              style={[
                styles.formSecondaryBtn,
                {
                  backgroundColor: palette.controlBg,
                  borderColor: palette.controlBorder,
                },
              ]}
            >
              <Text style={[styles.formBtnText, { color: palette.text }]}>
                {t("common:cancel", { defaultValue: "Cancel" })}
              </Text>
            </Pressable>
            <Pressable
              disabled={saving || !name.trim()}
              onPress={() => void handleSave(closeThen)}
              style={[
                styles.formPrimaryBtn,
                {
                  backgroundColor: palette.primary,
                  opacity: saving || !name.trim() ? 0.5 : 1,
                },
              ]}
            >
              <Text style={[styles.formBtnText, { color: palette.onBrand }]}>
                {saving
                  ? t("common:saving", { defaultValue: "Saving…" })
                  : t("common:save", { defaultValue: "Save" })}
              </Text>
            </Pressable>
          </View>
        </View>
      )}
    </BottomSheetModal>
  );
}

const styles = StyleSheet.create({
  card: {
    paddingHorizontal: 16,
  },
  body: {
    gap: 10,
    paddingBottom: 8,
  },
  searchBox: {
    height: 40,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 12,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  searchInput: {
    flex: 1,
    fontSize: 15,
    paddingVertical: 0,
  },
  starterBlock: {
    gap: 8,
    paddingVertical: 4,
  },
  starterHint: {
    fontSize: 12,
    fontWeight: "500",
  },
  starterRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    gap: 8,
  },
  starterPill: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    paddingHorizontal: 12,
    paddingVertical: 7,
    borderRadius: 10,
  },
  starterPillText: {
    fontSize: 13,
    fontWeight: "600",
  },
  scrollList: {
    maxHeight: 260,
  },
  scrollListContent: {
    gap: 2,
  },
  tagRow: {
    minHeight: 44,
    paddingHorizontal: 8,
    paddingVertical: 8,
    borderRadius: 10,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  checkbox: {
    width: 20,
    height: 20,
    borderRadius: 6,
    borderWidth: 1.5,
    alignItems: "center",
    justifyContent: "center",
  },
  colorDot: {
    width: 10,
    height: 10,
    borderRadius: 5,
  },
  colorDotSmall: {
    width: 7,
    height: 7,
    borderRadius: 3.5,
  },
  tagRowName: {
    flex: 1,
    fontSize: 15,
    fontWeight: "500",
  },
  emptyText: {
    fontSize: 13,
    textAlign: "center",
    paddingVertical: 14,
  },
  createSection: {
    borderTopWidth: StyleSheet.hairlineWidth,
    paddingTop: 10,
    gap: 10,
  },
  swatchRow: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 10,
  },
  swatch: {
    width: 24,
    height: 24,
    borderRadius: 12,
    alignItems: "center",
    justifyContent: "center",
  },
  swatchLarge: {
    width: 28,
    height: 28,
    borderRadius: 14,
    alignItems: "center",
    justifyContent: "center",
  },
  swatchSelected: {
    borderWidth: 2,
  },
  createActionRow: {
    minHeight: 44,
    borderRadius: 12,
    paddingHorizontal: 12,
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  createActionText: {
    flex: 1,
    fontSize: 14,
    fontWeight: "600",
  },
  errorText: {
    fontSize: 12,
  },
  formBody: {
    gap: 12,
    paddingBottom: 8,
  },
  formInput: {
    height: 44,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 12,
    fontSize: 15,
  },
  formLabel: {
    fontSize: 12,
    fontWeight: "600",
  },
  formActions: {
    flexDirection: "row",
    justifyContent: "flex-end",
    gap: 10,
    paddingTop: 4,
  },
  formSecondaryBtn: {
    height: 40,
    paddingHorizontal: 16,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  formPrimaryBtn: {
    height: 40,
    paddingHorizontal: 20,
    borderRadius: 12,
    alignItems: "center",
    justifyContent: "center",
  },
  formBtnText: {
    fontSize: 14,
    fontWeight: "600",
  },
});
