import React, { useEffect, useState } from "react";
import {
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type { Signature } from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import { allowedMailLinkUrl } from "@/lib/compose-helpers";
import { useMailxTheme } from "@/theme/theme-context";

import type { ActiveEditorFormats } from "./editor-types";

export interface ComposeToolbarProps {
  formats: ActiveEditorFormats;
  keyboardVisible: boolean;
  attaching: boolean;
  signatures: Signature[];
  currentSignatureId: string | null;
  onToggleBold: () => void;
  onToggleItalic: () => void;
  onToggleUnderline: () => void;
  onToggleStrike: () => void;
  onSetHeading: (level: 0 | 1 | 2 | 3) => void;
  onToggleBulletList: () => void;
  onToggleOrderedList: () => void;
  onToggleBlockquote: () => void;
  onApplyLink: (url: string) => void;
  onUnsetLink: () => void;
  onClearFormatting: () => void;
  onSelectSignature: (signatureId: string | null) => void;
  onManageSignatures?: () => void;
  onPickFile: () => void;
  onPickPhoto: () => void;
  onInsertInlineImage?: () => void;
  canInsertInlineImage?: boolean;
  onTakePhoto: () => void;
  onDismissKeyboard: () => void;
}

export function ComposeToolbar({
  formats,
  keyboardVisible,
  attaching,
  signatures,
  currentSignatureId,
  onToggleBold,
  onToggleItalic,
  onToggleUnderline,
  onToggleStrike,
  onSetHeading,
  onToggleBulletList,
  onToggleOrderedList,
  onToggleBlockquote,
  onApplyLink,
  onUnsetLink,
  onClearFormatting,
  onSelectSignature,
  onManageSignatures,
  onPickFile,
  onPickPhoto,
  onInsertInlineImage,
  canInsertInlineImage = false,
  onTakePhoto,
  onDismissKeyboard,
}: ComposeToolbarProps) {
  const { palette } = useMailxTheme();
  const { t } = useTranslation();
  const insets = useSafeAreaInsets();

  const [formatSheetOpen, setFormatSheetOpen] = useState(false);
  const [linkModalOpen, setLinkModalOpen] = useState(false);
  const [photoSheetOpen, setPhotoSheetOpen] = useState(false);
  const [linkInput, setLinkInput] = useState("");
  const [linkError, setLinkError] = useState<string | null>(null);

  useEffect(() => {
    if (linkModalOpen) {
      setLinkInput(formats.linkHref ?? "https://");
      setLinkError(null);
    }
  }, [linkModalOpen, formats.linkHref]);

  const handleSaveLink = () => {
    const trimmed = linkInput.trim();
    if (!allowedMailLinkUrl(trimmed)) {
      setLinkError(
        t("compose:linkModal.invalidUrl", {
          defaultValue:
            "Enter a valid link starting with http://, https://, or mailto:.",
        }),
      );
      return;
    }
    onApplyLink(trimmed);
    setLinkModalOpen(false);
  };

  return (
    <View
      style={[
        styles.root,
        {
          backgroundColor: palette.surface,
          borderTopColor: palette.border,
          paddingBottom: keyboardVisible ? 0 : Math.max(insets.bottom, 8),
        },
      ]}
    >
      {/* Secondary Aa formatting + signature drawer panel */}
      {formatSheetOpen ? (
        <View
          style={[
            styles.secondaryPanel,
            {
              backgroundColor: palette.surface,
              borderBottomColor: palette.listDivider,
            },
          ]}
        >
          {/* Heading level & inline formatting row */}
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            keyboardShouldPersistTaps="handled"
            contentContainerStyle={styles.panelRow}
          >
            {(
              [
                {
                  level: 0 as const,
                  label: t("compose:format.body", { defaultValue: "Body" }),
                },
                { level: 1 as const, label: "H1" },
                { level: 2 as const, label: "H2" },
                { level: 3 as const, label: "H3" },
              ] as const
            ).map((item) => {
              const active = formats.headingLevel === item.level;
              return (
                <Pressable
                  key={item.label}
                  onPress={() => onSetHeading(item.level)}
                  style={[
                    styles.panelChip,
                    {
                      backgroundColor: active
                        ? palette.controlActiveBg
                        : palette.surfaceMuted,
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.panelChipText,
                      { color: active ? palette.controlActiveText : palette.text },
                    ]}
                  >
                    {item.label}
                  </Text>
                </Pressable>
              );
            })}

            <View
              style={[styles.divider, { backgroundColor: palette.listDivider }]}
            />

            <Pressable
              onPress={onToggleItalic}
              style={[
                styles.panelChip,
                {
                  backgroundColor: formats.italic
                    ? palette.controlActiveBg
                    : palette.surfaceMuted,
                },
              ]}
              accessibilityLabel={t("compose:format.italic", {
                defaultValue: "Italic",
              })}
            >
              <Text
                style={[
                  styles.panelChipText,
                  styles.italicText,
                  {
                    color: formats.italic
                      ? palette.controlActiveText
                      : palette.text,
                  },
                ]}
              >
                I
              </Text>
            </Pressable>

            <Pressable
              onPress={onToggleUnderline}
              style={[
                styles.panelChip,
                {
                  backgroundColor: formats.underline
                    ? palette.controlActiveBg
                    : palette.surfaceMuted,
                },
              ]}
              accessibilityLabel={t("compose:format.underline", {
                defaultValue: "Underline",
              })}
            >
              <Text
                style={[
                  styles.panelChipText,
                  styles.underlineText,
                  {
                    color: formats.underline
                      ? palette.controlActiveText
                      : palette.text,
                  },
                ]}
              >
                U
              </Text>
            </Pressable>

            <Pressable
              onPress={onToggleStrike}
              style={[
                styles.panelChip,
                {
                  backgroundColor: formats.strike
                    ? palette.controlActiveBg
                    : palette.surfaceMuted,
                },
              ]}
              accessibilityLabel={t("compose:format.strike", {
                defaultValue: "Strikethrough",
              })}
            >
              <Text
                style={[
                  styles.panelChipText,
                  styles.strikeText,
                  {
                    color: formats.strike
                      ? palette.controlActiveText
                      : palette.text,
                  },
                ]}
              >
                S
              </Text>
            </Pressable>

            <Pressable
              onPress={onToggleOrderedList}
              style={[
                styles.panelChip,
                {
                  backgroundColor: formats.orderedList
                    ? palette.controlActiveBg
                    : palette.surfaceMuted,
                },
              ]}
              accessibilityLabel={t("compose:format.orderedList", {
                defaultValue: "Numbered list",
              })}
            >
              <Text
                style={[
                  styles.panelChipText,
                  {
                    color: formats.orderedList
                      ? palette.controlActiveText
                      : palette.text,
                  },
                ]}
              >
                1.
              </Text>
            </Pressable>

            <Pressable
              onPress={onToggleBlockquote}
              style={[
                styles.panelChip,
                {
                  backgroundColor: formats.blockquote
                    ? palette.controlActiveBg
                    : palette.surfaceMuted,
                },
              ]}
              accessibilityLabel={t("compose:format.blockquote", {
                defaultValue: "Quote",
              })}
            >
              <Text
                style={[
                  styles.panelChipText,
                  {
                    color: formats.blockquote
                      ? palette.controlActiveText
                      : palette.text,
                  },
                ]}
              >
                “ ”
              </Text>
            </Pressable>

            <Pressable
              onPress={onClearFormatting}
              style={[
                styles.panelChip,
                {
                  backgroundColor: palette.surfaceMuted,
                },
              ]}
              accessibilityLabel={t("compose:format.clear", {
                defaultValue: "Clear formatting",
              })}
            >
              <Text
                style={[styles.panelChipText, { color: palette.textMuted }]}
              >
                {t("compose:format.clear", { defaultValue: "Clear" })}
              </Text>
            </Pressable>
          </ScrollView>

          {/* Signature switcher + quick link to signature settings */}
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            keyboardShouldPersistTaps="handled"
            contentContainerStyle={[styles.panelRow, styles.sigRow]}
          >
            <Text style={[styles.sigLabel, { color: palette.textSubtle }]}>
              {t("compose:signature.label", { defaultValue: "Signature" })}
            </Text>
            <Pressable
              onPress={() => onSelectSignature(null)}
              style={[
                styles.panelChip,
                {
                  backgroundColor:
                    currentSignatureId === null
                      ? palette.controlActiveBg
                      : palette.surfaceMuted,
                },
              ]}
            >
              <Text
                style={[
                  styles.panelChipText,
                  {
                    color:
                      currentSignatureId === null
                        ? palette.controlActiveText
                        : palette.textMuted,
                  },
                ]}
              >
                {t("compose:signature.none", { defaultValue: "No signature" })}
              </Text>
            </Pressable>
            {signatures.map((sig) => {
              const active = currentSignatureId === sig.id;
              return (
                <Pressable
                  key={sig.id}
                  onPress={() => onSelectSignature(sig.id)}
                  style={[
                    styles.panelChip,
                    {
                      backgroundColor: active
                        ? palette.controlActiveBg
                        : palette.surfaceMuted,
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.panelChipText,
                      {
                        color: active ? palette.controlActiveText : palette.text,
                      },
                    ]}
                    numberOfLines={1}
                  >
                    {sig.name}
                  </Text>
                </Pressable>
              );
            })}
            {onManageSignatures ? (
              <Pressable
                onPress={() => {
                  setFormatSheetOpen(false);
                  onManageSignatures();
                }}
                style={[
                  styles.panelChip,
                  { backgroundColor: palette.surfaceMuted },
                ]}
                accessibilityRole="button"
                accessibilityLabel={t("compose:signature.manage", {
                  defaultValue: "Manage…",
                })}
              >
                <Text
                  style={[styles.panelChipText, { color: palette.primary }]}
                >
                  {t("compose:signature.manage", { defaultValue: "Manage…" })}
                </Text>
              </Pressable>
            ) : null}
          </ScrollView>
        </View>
      ) : null}

      {/* Primary single-row toolbar */}
      <View style={styles.barRow}>
        <View style={styles.cluster}>
          <Pressable
            onPress={() => setFormatSheetOpen((v) => !v)}
            style={[
              styles.toolBtn,
              formatSheetOpen
                ? { backgroundColor: palette.controlActiveBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.more", {
              defaultValue: "Formatting & signature",
            })}
          >
            <Text
              style={[
                styles.aaText,
                {
                  color: formatSheetOpen
                    ? palette.controlActiveText
                    : palette.text,
                },
              ]}
            >
              Aa
            </Text>
          </Pressable>

          <Pressable
            onPress={onToggleBold}
            style={[
              styles.toolBtn,
              formats.bold
                ? { backgroundColor: palette.controlActiveBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.bold", {
              defaultValue: "Bold",
            })}
          >
            <Text
              style={[
                styles.boldText,
                {
                  color: formats.bold
                    ? palette.controlActiveText
                    : palette.text,
                },
              ]}
            >
              B
            </Text>
          </Pressable>

          <Pressable
            onPress={onToggleBulletList}
            style={[
              styles.toolBtn,
              formats.bulletList
                ? { backgroundColor: palette.controlActiveBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.bulletList", {
              defaultValue: "Bullet list",
            })}
          >
            <Ionicons
              name="list-outline"
              size={20}
              color={
                formats.bulletList ? palette.controlActiveText : palette.text
              }
            />
          </Pressable>

          <Pressable
            onPress={() => setLinkModalOpen(true)}
            style={[
              styles.toolBtn,
              formats.link
                ? { backgroundColor: palette.controlActiveBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.link", {
              defaultValue: "Link",
            })}
          >
            <Ionicons
              name="link-outline"
              size={20}
              color={formats.link ? palette.controlActiveText : palette.text}
            />
          </Pressable>
        </View>

        <View style={styles.cluster}>
          <Pressable
            disabled={attaching}
            onPress={onPickFile}
            style={[styles.toolBtn, attaching ? styles.disabledBtn : undefined]}
            accessibilityLabel={t("compose:attachFile", {
              defaultValue: "Attach file",
            })}
          >
            <Ionicons
              name="attach-outline"
              size={21}
              color={palette.text}
            />
          </Pressable>

          <Pressable
            disabled={attaching}
            onPress={() => {
              if (canInsertInlineImage && onInsertInlineImage) {
                setPhotoSheetOpen(true);
              } else {
                onPickPhoto();
              }
            }}
            style={[styles.toolBtn, attaching ? styles.disabledBtn : undefined]}
            accessibilityLabel={t("compose:attachPhoto", {
              defaultValue: "Photo",
            })}
          >
            <Ionicons name="image-outline" size={20} color={palette.text} />
          </Pressable>

          <Pressable
            disabled={attaching}
            onPress={onTakePhoto}
            style={[styles.toolBtn, attaching ? styles.disabledBtn : undefined]}
            accessibilityLabel={t("compose:attachCamera", {
              defaultValue: "Take photo",
            })}
          >
            <Ionicons name="camera-outline" size={20} color={palette.text} />
          </Pressable>

          {keyboardVisible ? (
            <Pressable
              onPress={onDismissKeyboard}
              style={styles.toolBtn}
              accessibilityLabel={t("compose:format.dismissKeyboard", {
                defaultValue: "Dismiss keyboard",
              })}
            >
              <Ionicons
                name="chevron-down-outline"
                size={20}
                color={palette.textMuted}
              />
            </Pressable>
          ) : null}
        </View>
      </View>

      {/* Photo Insert Mode Sheet: inline cid: vs regular attachment */}
      <BottomSheetModal
        visible={photoSheetOpen}
        onClose={() => setPhotoSheetOpen(false)}
        title={t("compose:photoPickerTitle", { defaultValue: "Add photo" })}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      >
        {({ closeThen }) => (
          <View style={styles.photoSheetList}>
            <Pressable
              onPress={() => closeThen(() => onInsertInlineImage?.())}
              style={({ pressed }) => [
                styles.photoSheetRow,
                {
                  backgroundColor: pressed
                    ? palette.rowPressBg
                    : palette.surfaceMuted,
                },
              ]}
            >
              <Ionicons
                name="image-outline"
                size={20}
                color={palette.primary}
              />
              <View style={styles.photoSheetTextCol}>
                <Text style={[styles.photoSheetTitle, { color: palette.text }]}>
                  {t("compose:insertInlineImage", {
                    defaultValue: "Insert into message body",
                  })}
                </Text>
                <Text
                  style={[
                    styles.photoSheetSubtitle,
                    { color: palette.textSubtle },
                  ]}
                >
                  {t("compose:insertInlineImageHint", {
                    defaultValue: "Display directly inside the email text",
                  })}
                </Text>
              </View>
            </Pressable>
            <Pressable
              onPress={() => closeThen(() => onPickPhoto())}
              style={({ pressed }) => [
                styles.photoSheetRow,
                {
                  backgroundColor: pressed
                    ? palette.rowPressBg
                    : palette.surfaceMuted,
                },
              ]}
            >
              <Ionicons
                name="attach-outline"
                size={20}
                color={palette.textMuted}
              />
              <View style={styles.photoSheetTextCol}>
                <Text style={[styles.photoSheetTitle, { color: palette.text }]}>
                  {t("compose:attachAsFile", {
                    defaultValue: "Attach as file",
                  })}
                </Text>
                <Text
                  style={[
                    styles.photoSheetSubtitle,
                    { color: palette.textSubtle },
                  ]}
                >
                  {t("compose:attachAsFileHint", {
                    defaultValue: "Send as a downloadable attachment",
                  })}
                </Text>
              </View>
            </Pressable>
          </View>
        )}
      </BottomSheetModal>

      {/* Link URL Sheet (unified BottomSheetModal) */}
      <BottomSheetModal
        visible={linkModalOpen}
        onClose={() => setLinkModalOpen(false)}
        title={t("compose:linkModal.title", { defaultValue: "Insert Link" })}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      >
        {() => (
          <View style={styles.linkSheetBody}>
              <View
                style={[
                  styles.linkInputWrap,
                  {
                    backgroundColor: palette.surfaceMuted,
                    borderColor: linkError
                      ? palette.destructive
                      : "transparent",
                    borderWidth: linkError ? 1 : 0,
                  },
                ]}
              >
                <TextInput
                  value={linkInput}
                  onChangeText={(text) => {
                    setLinkInput(text);
                    if (linkError) setLinkError(null);
                  }}
                  placeholder={t("compose:linkModal.placeholder", {
                    defaultValue:
                      "https://example.com or mailto:user@example.com",
                  })}
                  placeholderTextColor={palette.textSubtle}
                  autoCapitalize="none"
                  autoCorrect={false}
                  keyboardType="url"
                  autoFocus
                  returnKeyType="done"
                  onSubmitEditing={handleSaveLink}
                  style={[styles.linkInput, { color: palette.text }]}
                />
              </View>
              {linkError ? (
                <Text
                  style={[styles.linkError, { color: palette.destructive }]}
                >
                  {linkError}
                </Text>
              ) : null}

              <View style={styles.linkSheetActions}>
                {formats.link ? (
                  <GlassButton
                    destructive
                    onPress={() => {
                      onUnsetLink();
                      setLinkModalOpen(false);
                    }}
                    label={t("compose:linkModal.remove", {
                      defaultValue: "Remove link",
                    })}
                    accessibilityLabel={t("compose:linkModal.remove", {
                      defaultValue: "Remove link",
                    })}
                    style={styles.linkActionRemove}
                  />
                ) : null}
                <GlassButton
                  variant="primary"
                  onPress={handleSaveLink}
                  label={t("compose:linkModal.apply", {
                    defaultValue: "Apply",
                  })}
                  accessibilityLabel={t("compose:linkModal.apply", {
                    defaultValue: "Apply",
                  })}
                  style={styles.linkActionApply}
                />
              </View>
          </View>
        )}
      </BottomSheetModal>
    </View>
  );
}

const styles = StyleSheet.create({
  root: {
    borderTopWidth: StyleSheet.hairlineWidth,
  },
  secondaryPanel: {
    borderBottomWidth: StyleSheet.hairlineWidth,
    paddingVertical: 8,
    gap: 6,
  },
  panelRow: {
    paddingHorizontal: 12,
    alignItems: "center",
    gap: 6,
  },
  sigRow: {
    paddingTop: 2,
  },
  sigLabel: {
    fontSize: 12,
    fontWeight: "600",
    marginRight: 2,
  },
  panelChip: {
    paddingHorizontal: 11,
    paddingVertical: 6,
    borderRadius: 10,
    minWidth: 34,
    alignItems: "center",
    justifyContent: "center",
    elevation: 0,
  },
  panelChipText: {
    fontSize: 13,
    fontWeight: "600",
    maxWidth: 140,
  },
  italicText: {
    fontStyle: "italic",
  },
  underlineText: {
    textDecorationLine: "underline",
  },
  strikeText: {
    textDecorationLine: "line-through",
  },
  divider: {
    width: StyleSheet.hairlineWidth,
    height: 18,
    marginHorizontal: 4,
  },
  barRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    height: 48,
    paddingHorizontal: 10,
    paddingVertical: 0,
  },
  cluster: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
  },
  toolBtn: {
    width: 38,
    height: 36,
    borderRadius: 10,
    alignItems: "center",
    justifyContent: "center",
  },
  disabledBtn: {
    opacity: 0.45,
  },
  aaText: {
    fontSize: 15,
    fontWeight: "700",
  },
  boldText: {
    fontSize: 16,
    fontWeight: "800",
  },
  linkSheetBody: {
    paddingHorizontal: 16,
    paddingBottom: 12,
    gap: 12,
  },
  linkInputWrap: {
    borderRadius: 12,
    paddingHorizontal: 12,
    height: 44,
    justifyContent: "center",
  },
  linkInput: {
    fontSize: 15,
    paddingVertical: 0,
  },
  linkError: {
    fontSize: 12.5,
    paddingHorizontal: 4,
  },
  linkSheetActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingTop: 2,
  },
  linkActionRemove: {
    flex: 1,
  },
  linkActionApply: {
    flex: 1.4,
  },
  photoSheetList: {
    paddingHorizontal: 16,
    paddingBottom: 12,
    gap: 10,
  },
  photoSheetRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 14,
    paddingVertical: 13,
    borderRadius: 14,
  },
  photoSheetTextCol: {
    flex: 1,
    gap: 2,
  },
  photoSheetTitle: {
    fontSize: 15,
    fontWeight: "600",
  },
  photoSheetSubtitle: {
    fontSize: 12.5,
  },
});
