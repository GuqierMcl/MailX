import React, { useEffect, useState } from "react";
import {
  Modal,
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
  onPickFile: () => void;
  onPickPhoto: () => void;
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
  onPickFile,
  onPickPhoto,
  onDismissKeyboard,
}: ComposeToolbarProps) {
  const { palette } = useMailxTheme();
  const { t } = useTranslation();
  const insets = useSafeAreaInsets();

  const [formatSheetOpen, setFormatSheetOpen] = useState(false);
  const [linkModalOpen, setLinkModalOpen] = useState(false);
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
          paddingBottom: keyboardVisible ? 4 : Math.max(insets.bottom, 6),
        },
      ]}
    >
      {/* Secondary Aa formatting + signature drawer panel */}
      {formatSheetOpen ? (
        <View
          style={[
            styles.secondaryPanel,
            {
              backgroundColor: palette.canvas,
              borderBottomColor: palette.listDivider,
            },
          ]}
        >
          {/* Heading level row */}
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
                        ? palette.selectionBg
                        : palette.surface,
                      borderColor: active
                        ? palette.selectionBorder
                        : palette.border,
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.panelChipText,
                      { color: active ? palette.primary : palette.text },
                    ]}
                  >
                    {item.label}
                  </Text>
                </Pressable>
              );
            })}

            <View style={[styles.divider, { backgroundColor: palette.border }]} />

            <Pressable
              onPress={onToggleItalic}
              style={[
                styles.panelChip,
                {
                  backgroundColor: formats.italic
                    ? palette.selectionBg
                    : palette.surface,
                  borderColor: formats.italic
                    ? palette.selectionBorder
                    : palette.border,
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
                  { color: formats.italic ? palette.primary : palette.text },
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
                    ? palette.selectionBg
                    : palette.surface,
                  borderColor: formats.underline
                    ? palette.selectionBorder
                    : palette.border,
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
                  { color: formats.underline ? palette.primary : palette.text },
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
                    ? palette.selectionBg
                    : palette.surface,
                  borderColor: formats.strike
                    ? palette.selectionBorder
                    : palette.border,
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
                  { color: formats.strike ? palette.primary : palette.text },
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
                    ? palette.selectionBg
                    : palette.surface,
                  borderColor: formats.orderedList
                    ? palette.selectionBorder
                    : palette.border,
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
                      ? palette.primary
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
                    ? palette.selectionBg
                    : palette.surface,
                  borderColor: formats.blockquote
                    ? palette.selectionBorder
                    : palette.border,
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
                    color: formats.blockquote ? palette.primary : palette.text,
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
                  backgroundColor: palette.surface,
                  borderColor: palette.border,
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

          {/* Lightweight signature switcher (when saved signatures exist or active signature can be cleared) */}
          {signatures.length > 0 || currentSignatureId ? (
            <ScrollView
              horizontal
              showsHorizontalScrollIndicator={false}
              keyboardShouldPersistTaps="handled"
              contentContainerStyle={[styles.panelRow, styles.sigRow]}
            >
              <Text style={[styles.sigLabel, { color: palette.textSubtle }]}>
                {t("compose:signature.label", { defaultValue: "Signature" })}:
              </Text>
              <Pressable
                onPress={() => onSelectSignature(null)}
                style={[
                  styles.panelChip,
                  {
                    backgroundColor:
                      currentSignatureId === null
                        ? palette.selectionBg
                        : palette.surface,
                    borderColor:
                      currentSignatureId === null
                        ? palette.selectionBorder
                        : palette.border,
                  },
                ]}
              >
                <Text
                  style={[
                    styles.panelChipText,
                    {
                      color:
                        currentSignatureId === null
                          ? palette.primary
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
                          ? palette.selectionBg
                          : palette.surface,
                        borderColor: active
                          ? palette.selectionBorder
                          : palette.border,
                      },
                    ]}
                  >
                    <Text
                      style={[
                        styles.panelChipText,
                        { color: active ? palette.primary : palette.text },
                      ]}
                      numberOfLines={1}
                    >
                      {sig.name}
                    </Text>
                  </Pressable>
                );
              })}
            </ScrollView>
          ) : null}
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
                ? { backgroundColor: palette.selectionBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.more", {
              defaultValue: "Formatting & signature",
            })}
          >
            <Text
              style={[
                styles.aaText,
                { color: formatSheetOpen ? palette.primary : palette.text },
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
                ? { backgroundColor: palette.selectionBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.bold", {
              defaultValue: "Bold",
            })}
          >
            <Text
              style={[
                styles.boldText,
                { color: formats.bold ? palette.primary : palette.text },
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
                ? { backgroundColor: palette.selectionBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.bulletList", {
              defaultValue: "Bullet list",
            })}
          >
            <Ionicons
              name="list-outline"
              size={20}
              color={formats.bulletList ? palette.primary : palette.text}
            />
          </Pressable>

          <Pressable
            onPress={() => setLinkModalOpen(true)}
            style={[
              styles.toolBtn,
              formats.link
                ? { backgroundColor: palette.selectionBg }
                : undefined,
            ]}
            accessibilityLabel={t("compose:format.link", {
              defaultValue: "Link",
            })}
          >
            <Ionicons
              name="link-outline"
              size={20}
              color={formats.link ? palette.primary : palette.text}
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
            onPress={onPickPhoto}
            style={[styles.toolBtn, attaching ? styles.disabledBtn : undefined]}
            accessibilityLabel={t("compose:attachPhoto", {
              defaultValue: "Attach photo",
            })}
          >
            <Ionicons name="image-outline" size={20} color={palette.text} />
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

      {/* Compact Link URL Modal */}
      <Modal
        visible={linkModalOpen}
        transparent
        animationType="fade"
        onRequestClose={() => setLinkModalOpen(false)}
      >
        <Pressable
          style={styles.modalScrim}
          onPress={() => setLinkModalOpen(false)}
        >
          <Pressable
            style={[
              styles.modalCard,
              {
                backgroundColor: palette.surface,
                borderColor: palette.border,
              },
            ]}
            onPress={() => undefined}
          >
            <Text style={[styles.modalTitle, { color: palette.text }]}>
              {t("compose:linkModal.title", { defaultValue: "Insert Link" })}
            </Text>
            <TextInput
              value={linkInput}
              onChangeText={(text) => {
                setLinkInput(text);
                if (linkError) setLinkError(null);
              }}
              placeholder={t("compose:linkModal.placeholder", {
                defaultValue: "https://example.com or mailto:user@example.com",
              })}
              placeholderTextColor={palette.textSubtle}
              autoCapitalize="none"
              autoCorrect={false}
              keyboardType="url"
              autoFocus
              returnKeyType="done"
              onSubmitEditing={handleSaveLink}
              style={[
                styles.linkInput,
                {
                  color: palette.text,
                  backgroundColor: palette.surfaceMuted,
                  borderColor: linkError ? palette.destructive : palette.border,
                },
              ]}
            />
            {linkError ? (
              <Text style={[styles.linkError, { color: palette.destructive }]}>
                {linkError}
              </Text>
            ) : null}

            <View style={styles.modalActions}>
              {formats.link ? (
                <Pressable
                  onPress={() => {
                    onUnsetLink();
                    setLinkModalOpen(false);
                  }}
                  style={styles.modalActionBtn}
                >
                  <Text
                    style={[
                      styles.modalActionText,
                      { color: palette.destructive },
                    ]}
                  >
                    {t("compose:linkModal.remove", {
                      defaultValue: "Remove link",
                    })}
                  </Text>
                </Pressable>
              ) : (
                <View />
              )}
              <View style={styles.modalRightActions}>
                <Pressable
                  onPress={() => setLinkModalOpen(false)}
                  style={styles.modalActionBtn}
                >
                  <Text
                    style={[
                      styles.modalActionText,
                      { color: palette.textMuted },
                    ]}
                  >
                    {t("common:cancel", { defaultValue: "Cancel" })}
                  </Text>
                </Pressable>
                <Pressable
                  onPress={handleSaveLink}
                  style={[
                    styles.modalPrimaryBtn,
                    { backgroundColor: palette.primary },
                  ]}
                >
                  <Text style={styles.modalPrimaryText}>
                    {t("compose:linkModal.apply", { defaultValue: "Apply" })}
                  </Text>
                </Pressable>
              </View>
            </View>
          </Pressable>
        </Pressable>
      </Modal>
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
    paddingHorizontal: 10,
    paddingVertical: 5,
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    minWidth: 34,
    alignItems: "center",
    justifyContent: "center",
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
    paddingHorizontal: 10,
    paddingVertical: 6,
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
  modalScrim: {
    flex: 1,
    backgroundColor: "rgba(0, 0, 0, 0.42)",
    justifyContent: "center",
    paddingHorizontal: 24,
  },
  modalCard: {
    borderRadius: 16,
    borderWidth: StyleSheet.hairlineWidth,
    padding: 16,
    gap: 12,
  },
  modalTitle: {
    fontSize: 16,
    fontWeight: "700",
  },
  linkInput: {
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 12,
    paddingVertical: 10,
    fontSize: 15,
  },
  linkError: {
    fontSize: 12,
  },
  modalActions: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    marginTop: 4,
  },
  modalRightActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  modalActionBtn: {
    paddingHorizontal: 8,
    paddingVertical: 8,
  },
  modalActionText: {
    fontSize: 14,
    fontWeight: "600",
  },
  modalPrimaryBtn: {
    paddingHorizontal: 14,
    paddingVertical: 8,
    borderRadius: 10,
  },
  modalPrimaryText: {
    color: "#ffffff",
    fontSize: 14,
    fontWeight: "600",
  },
});
