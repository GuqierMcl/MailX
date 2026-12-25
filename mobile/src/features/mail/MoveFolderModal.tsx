import React from "react";
import {
  ActivityIndicator,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery } from "@tanstack/react-query";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type { Folder } from "@mailx/generated/accounts";

import { GlassButton } from "@/components/glass/GlassPrimitives";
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
  const insets = useSafeAreaInsets();

  const foldersQuery = useQuery({
    queryKey: ["folders", accountId],
    queryFn: () => mobileClient.foldersList(accountId!),
    enabled: visible && Boolean(accountId),
  });

  const destinations = (foldersQuery.data ?? []).filter(
    (folder) => folder.selectable && folder.id !== excludeFolderId,
  );

  return (
    <Modal
      visible={visible}
      animationType="slide"
      presentationStyle="pageSheet"
      onRequestClose={onClose}
    >
      <View
        style={[
          styles.container,
          {
            backgroundColor: palette.canvas,
            paddingTop: Platform.OS === "android" ? insets.top + 12 : 18,
          },
        ]}
      >
        <View style={styles.header}>
          <Text style={[styles.title, { color: palette.text }]}>
            {t("mail:actions.moveToFolder", { defaultValue: "Move to folder" })}
          </Text>
          <GlassButton
            compact
            variant="nav"
            onPress={onClose}
            accessibilityLabel={t("common:cancel", { defaultValue: "Cancel" })}
            icon={<Ionicons name="close" size={19} color={palette.text} />}
          />
        </View>

        {foldersQuery.isLoading ? (
          <View style={styles.centered}>
            <ActivityIndicator color={palette.primary} />
          </View>
        ) : destinations.length === 0 ? (
          <View style={styles.centered}>
            <Text style={{ color: palette.textMuted }}>
              {t("mail:noTargetFolders", {
                defaultValue: "No destination folders available",
              })}
            </Text>
          </View>
        ) : (
          <ScrollView
            contentContainerStyle={[
              styles.list,
              { paddingBottom: Math.max(insets.bottom, 16) + 24 },
            ]}
          >
            {destinations.map((folder) => (
              <Pressable
                key={folder.id}
                onPress={() => onSelectFolder(folder)}
                style={({ pressed }) => [
                  styles.folderRow,
                  {
                    backgroundColor: pressed
                      ? palette.surfaceMuted
                      : palette.surface,
                  },
                ]}
              >
                <Ionicons
                  name="folder-outline"
                  size={19}
                  color={palette.primary}
                />
                <Text
                  style={[styles.folderName, { color: palette.text }]}
                  numberOfLines={1}
                >
                  {folder.name}
                </Text>
              </Pressable>
            ))}
          </ScrollView>
        )}
      </View>
    </Modal>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    paddingTop: 18,
    paddingHorizontal: 16,
  },
  header: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    marginBottom: 16,
  },
  title: {
    fontSize: 18,
    fontWeight: "700",
  },
  centered: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
  },
  list: {
    gap: 8,
    paddingBottom: 32,
  },
  folderRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    paddingHorizontal: 14,
    paddingVertical: 14,
    borderRadius: 14,
  },
  folderName: {
    fontSize: 15,
    fontWeight: "500",
    flex: 1,
  },
});
