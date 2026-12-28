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
import { useQuery } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import type { Folder } from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import {
  accountFolderIcon,
  accountFolderLabel,
  flattenMoveDestinationFolders,
} from "@/lib/folder-tree";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxTheme } from "@/theme/theme-context";

export function MoveFolderModal({
  visible,
  accountId,
  excludeFolderId,
  onSelectFolder,
  onClose,
}: {
  visible: boolean;
  accountId: string | null;
  excludeFolderId?: string | null;
  onSelectFolder: (folder: Folder) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const [filterText, setFilterText] = useState("");

  useEffect(() => {
    if (!visible) {
      setFilterText("");
    }
  }, [visible]);

  const foldersQuery = useQuery({
    queryKey: ["folders", accountId],
    queryFn: () => mobileClient.foldersList(accountId!),
    enabled: visible && Boolean(accountId),
  });

  const flattened = useMemo(
    () =>
      flattenMoveDestinationFolders(foldersQuery.data ?? [], excludeFolderId),
    [excludeFolderId, foldersQuery.data],
  );

  const normalizedQuery = filterText.trim().toLowerCase();
  const visibleItems = useMemo(() => {
    if (!normalizedQuery) return flattened;
    return flattened.filter((item) => {
      const localized = accountFolderLabel(item.folder, t).toLowerCase();
      return (
        localized.includes(normalizedQuery) ||
        item.folder.name.toLowerCase().includes(normalizedQuery)
      );
    });
  }, [flattened, normalizedQuery, t]);

  const hasMovableTargets = flattened.some((item) => !item.isCurrent);

  return (
    <BottomSheetModal
      visible={visible}
      onClose={onClose}
      title={t("mail:actions.moveToFolder", { defaultValue: "Move to folder" })}
      closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      cardStyle={styles.sheetCard}
    >
      {({ closeThen }) => (
        <View style={styles.body}>
          {flattened.length > 6 ? (
            <View
              style={[
                styles.searchWrap,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              <Ionicons
                name="search"
                size={16}
                color={palette.textSubtle}
              />
              <TextInput
                value={filterText}
                onChangeText={setFilterText}
                placeholder={t("mail:moveSheet.filterPlaceholder", {
                  defaultValue: "Filter folders…",
                })}
                placeholderTextColor={palette.textSubtle}
                autoCapitalize="none"
                autoCorrect={false}
                style={[styles.searchInput, { color: palette.text }]}
              />
              {filterText.length > 0 ? (
                <Pressable
                  onPress={() => setFilterText("")}
                  hitSlop={8}
                  accessibilityRole="button"
                  accessibilityLabel={t("common:clear", {
                    defaultValue: "Clear",
                  })}
                >
                  <Ionicons
                    name="close-circle"
                    size={16}
                    color={palette.textSubtle}
                  />
                </Pressable>
              ) : null}
            </View>
          ) : null}

          {foldersQuery.isLoading ? (
            <View style={styles.centered}>
              <ActivityIndicator color={palette.primary} />
            </View>
          ) : !hasMovableTargets || visibleItems.length === 0 ? (
            <View style={styles.centered}>
              <Ionicons
                name="folder-open-outline"
                size={30}
                color={palette.textSubtle}
              />
              <Text style={[styles.emptyText, { color: palette.textMuted }]}>
                {t("mail:noTargetFolders", {
                  defaultValue: "No destination folders available",
                })}
              </Text>
            </View>
          ) : (
            <ScrollView
              style={styles.scroll}
              contentContainerStyle={styles.scrollContent}
              keyboardShouldPersistTaps="handled"
              showsVerticalScrollIndicator={false}
            >
              <View
                style={[
                  styles.tray,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                {visibleItems.map((item) => {
                  const label = accountFolderLabel(item.folder, t);
                  const iconName = accountFolderIcon(item.folder.role);
                  const indent = Math.min(item.depth, 4) * 16;

                  return (
                    <Pressable
                      key={item.folder.id}
                      disabled={item.isCurrent}
                      onPress={() => {
                        if (Platform.OS === "ios") {
                          void Haptics.impactAsync(
                            Haptics.ImpactFeedbackStyle.Light,
                          );
                        }
                        closeThen(() => onSelectFolder(item.folder));
                      }}
                      accessibilityRole="button"
                      accessibilityState={{ disabled: item.isCurrent }}
                      accessibilityLabel={label}
                      style={({ pressed }) => [
                        styles.folderRow,
                        { paddingLeft: 12 + indent },
                        item.isCurrent
                          ? { opacity: 0.55 }
                          : pressed
                            ? { backgroundColor: palette.rowPressBg }
                            : undefined,
                      ]}
                    >
                      <View
                        style={[
                          styles.iconBadge,
                          { backgroundColor: palette.surface },
                        ]}
                      >
                        <Ionicons
                          name={iconName}
                          size={17}
                          color={
                            item.isCurrent
                              ? palette.textSubtle
                              : palette.primary
                          }
                        />
                      </View>
                      <Text
                        style={[
                          styles.folderName,
                          {
                            color: item.isCurrent
                              ? palette.textMuted
                              : palette.text,
                          },
                        ]}
                        numberOfLines={1}
                      >
                        {label}
                      </Text>
                      {item.isCurrent ? (
                        <View
                          style={[
                            styles.currentPill,
                            { backgroundColor: palette.surface },
                          ]}
                        >
                          <Text
                            style={[
                              styles.currentPillText,
                              { color: palette.textSubtle },
                            ]}
                          >
                            {t("mail:moveSheet.currentBadge", {
                              defaultValue: "Current",
                            })}
                          </Text>
                        </View>
                      ) : null}
                    </Pressable>
                  );
                })}
              </View>
            </ScrollView>
          )}
        </View>
      )}
    </BottomSheetModal>
  );
}

const styles = StyleSheet.create({
  sheetCard: {
    maxHeight: "74%",
  },
  body: {
    paddingHorizontal: 14,
    paddingBottom: 6,
    gap: 10,
  },
  searchWrap: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    height: 38,
    paddingHorizontal: 12,
    borderRadius: 12,
  },
  searchInput: {
    flex: 1,
    fontSize: 15,
    paddingVertical: 0,
  },
  centered: {
    paddingVertical: 36,
    alignItems: "center",
    justifyContent: "center",
    gap: 8,
  },
  emptyText: {
    fontSize: 14,
    textAlign: "center",
  },
  scroll: {
    maxHeight: 360,
  },
  scrollContent: {
    paddingBottom: 4,
  },
  tray: {
    borderRadius: 16,
    padding: 6,
    gap: 2,
  },
  folderRow: {
    minHeight: 46,
    paddingRight: 12,
    paddingVertical: 9,
    borderRadius: 12,
    flexDirection: "row",
    alignItems: "center",
    gap: 11,
  },
  iconBadge: {
    width: 30,
    height: 30,
    borderRadius: 9,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  folderName: {
    fontSize: 15,
    fontWeight: "500",
    flex: 1,
  },
  currentPill: {
    paddingHorizontal: 8,
    paddingVertical: 3,
    borderRadius: 8,
  },
  currentPillText: {
    fontSize: 11.5,
    fontWeight: "600",
  },
});
