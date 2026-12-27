import React, { useMemo } from "react";
import {
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import type { MailTag } from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  formatSidebarTagCounts,
  getTagPillColors,
} from "@/lib/mail-card-helpers";
import {
  countActiveMailListFilters,
  toggleMailFilterTagId,
  type MailListFilters,
} from "@/lib/search-query";
import type { MailboxScope } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

export interface MailFilterSheetProps {
  visible: boolean;
  onClose: () => void;
  scope: MailboxScope;
  filters: MailListFilters;
  tags: readonly MailTag[];
  onChange: (next: MailListFilters) => void;
  onReset: () => void;
}

export function MailFilterSheet({
  visible,
  onClose,
  scope,
  filters,
  tags,
  onChange,
  onReset,
}: MailFilterSheetProps) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();

  const excludedTagId = scope.kind === "tag" ? scope.tagId : null;
  const availableTags = useMemo(
    () =>
      excludedTagId ? tags.filter((tag) => tag.id !== excludedTagId) : tags,
    [excludedTagId, tags],
  );

  const activeCount = useMemo(
    () => countActiveMailListFilters(filters, scope),
    [filters, scope],
  );

  const triggerHaptic = () => {
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
  };

  return (
    <BottomSheetModal
      visible={visible}
      onClose={onClose}
      title={t("mail:filterSheet.title", { defaultValue: "Filter mail" })}
      closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      cardStyle={styles.card}
    >
      <View style={styles.content}>
        <Text style={[styles.sectionTitle, { color: palette.textSubtle }]}>
          {t("mail:filterSheet.statusSection", {
            defaultValue: "Status & attributes",
          })}
        </Text>

        <View style={styles.listGroup}>
          {scope.kind !== "unread" ? (
            <Pressable
              onPress={() => {
                triggerHaptic();
                onChange({ ...filters, unreadOnly: !filters.unreadOnly });
              }}
              accessibilityRole="checkbox"
              accessibilityState={{ checked: filters.unreadOnly }}
              style={({ pressed }) => [
                styles.row,
                filters.unreadOnly
                  ? { backgroundColor: palette.selectionBg }
                  : pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
              ]}
            >
              <View style={styles.rowLeft}>
                <Ionicons
                  name="mail-unread-outline"
                  size={19}
                  color={palette.unreadDot}
                />
                <Text
                  style={[
                    styles.rowLabel,
                    {
                      color: filters.unreadOnly
                        ? palette.primary
                        : palette.text,
                      fontWeight: filters.unreadOnly ? "600" : "500",
                    },
                  ]}
                >
                  {t("mail:filterSheet.unreadOnly", {
                    defaultValue: "Unread only",
                  })}
                </Text>
              </View>
              {filters.unreadOnly ? (
                <Ionicons name="checkmark" size={19} color={palette.primary} />
              ) : null}
            </Pressable>
          ) : null}

          {scope.kind !== "starred" ? (
            <Pressable
              onPress={() => {
                triggerHaptic();
                onChange({ ...filters, starredOnly: !filters.starredOnly });
              }}
              accessibilityRole="checkbox"
              accessibilityState={{ checked: filters.starredOnly }}
              style={({ pressed }) => [
                styles.row,
                filters.starredOnly
                  ? { backgroundColor: palette.selectionBg }
                  : pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
              ]}
            >
              <View style={styles.rowLeft}>
                <Ionicons
                  name={filters.starredOnly ? "star" : "star-outline"}
                  size={19}
                  color={palette.starAmber}
                />
                <Text
                  style={[
                    styles.rowLabel,
                    {
                      color: filters.starredOnly
                        ? palette.primary
                        : palette.text,
                      fontWeight: filters.starredOnly ? "600" : "500",
                    },
                  ]}
                >
                  {t("mail:filterSheet.starredOnly", {
                    defaultValue: "Starred only",
                  })}
                </Text>
              </View>
              {filters.starredOnly ? (
                <Ionicons name="checkmark" size={19} color={palette.primary} />
              ) : null}
            </Pressable>
          ) : null}

          <Pressable
            onPress={() => {
              triggerHaptic();
              onChange({
                ...filters,
                hasAttachmentOnly: !filters.hasAttachmentOnly,
              });
            }}
            accessibilityRole="checkbox"
            accessibilityState={{ checked: filters.hasAttachmentOnly }}
            style={({ pressed }) => [
              styles.row,
              filters.hasAttachmentOnly
                ? { backgroundColor: palette.selectionBg }
                : pressed
                  ? { backgroundColor: palette.surfaceMuted }
                  : undefined,
            ]}
          >
            <View style={styles.rowLeft}>
              <Ionicons
                name="attach-outline"
                size={20}
                color={
                  filters.hasAttachmentOnly
                    ? palette.primary
                    : palette.textMuted
                }
              />
              <Text
                style={[
                  styles.rowLabel,
                  {
                    color: filters.hasAttachmentOnly
                      ? palette.primary
                      : palette.text,
                    fontWeight: filters.hasAttachmentOnly ? "600" : "500",
                  },
                ]}
              >
                {t("mail:filterSheet.hasAttachmentOnly", {
                  defaultValue: "Has attachments",
                })}
              </Text>
            </View>
            {filters.hasAttachmentOnly ? (
              <Ionicons name="checkmark" size={19} color={palette.primary} />
            ) : null}
          </Pressable>
        </View>

        {availableTags.length > 0 ? (
          <>
            <Text
              style={[
                styles.sectionTitle,
                styles.tagsSectionTitle,
                { color: palette.textSubtle },
              ]}
            >
              {t("mail:filterSheet.tagsSection", {
                defaultValue: "Tags (match all)",
              })}
            </Text>

            <ScrollView
              style={styles.tagScroll}
              contentContainerStyle={styles.listGroup}
              showsVerticalScrollIndicator={false}
            >
              {availableTags.map((tag) => {
                const selected = filters.tagIds.includes(tag.id);
                const dotColor = getTagPillColors(
                  tag.color,
                  palette.isDark,
                ).dot;
                const counts = formatSidebarTagCounts(
                  tag.unreadCount,
                  tag.totalCount,
                );
                const countLabel = counts.unreadText
                  ? `${counts.unreadText} ${counts.totalText ?? ""}`.trim()
                  : counts.totalText;
                return (
                  <Pressable
                    key={tag.id}
                    onPress={() => {
                      triggerHaptic();
                      onChange({
                        ...filters,
                        tagIds: toggleMailFilterTagId(filters.tagIds, tag.id),
                      });
                    }}
                    accessibilityRole="checkbox"
                    accessibilityState={{ checked: selected }}
                    style={({ pressed }) => [
                      styles.row,
                      selected
                        ? { backgroundColor: palette.selectionBg }
                        : pressed
                          ? { backgroundColor: palette.surfaceMuted }
                          : undefined,
                    ]}
                  >
                    <View style={styles.rowLeft}>
                      <View
                        style={[styles.tagDot, { backgroundColor: dotColor }]}
                      />
                      <Text
                        style={[
                          styles.rowLabel,
                          {
                            color: selected ? palette.primary : palette.text,
                            fontWeight: selected ? "600" : "500",
                          },
                        ]}
                        numberOfLines={1}
                      >
                        {tag.name}
                      </Text>
                    </View>
                    <View style={styles.rowRight}>
                      {countLabel ? (
                        <Text
                          style={[
                            styles.countText,
                            { color: palette.textSubtle },
                          ]}
                        >
                          {countLabel}
                        </Text>
                      ) : null}
                      {selected ? (
                        <Ionicons
                          name="checkmark"
                          size={19}
                          color={palette.primary}
                        />
                      ) : null}
                    </View>
                  </Pressable>
                );
              })}
            </ScrollView>
          </>
        ) : null}

        <View style={styles.footerRow}>
          {activeCount > 0 ? (
            <GlassButton
              onPress={() => {
                triggerHaptic();
                onReset();
              }}
              label={t("mail:filterSheet.reset", { defaultValue: "Clear all" })}
              accessibilityLabel={t("mail:filterSheet.reset", {
                defaultValue: "Clear all",
              })}
              style={styles.footerBtn}
            />
          ) : null}
          <GlassButton
            variant="primary"
            onPress={onClose}
            label={t("common:done", { defaultValue: "Done" })}
            accessibilityLabel={t("common:done", { defaultValue: "Done" })}
            style={styles.footerBtn}
          />
        </View>
      </View>
    </BottomSheetModal>
  );
}

const styles = StyleSheet.create({
  card: {
    paddingHorizontal: 14,
  },
  content: {
    paddingBottom: 6,
  },
  sectionTitle: {
    fontSize: 12,
    fontWeight: "600",
    paddingHorizontal: 12,
    paddingTop: 2,
    paddingBottom: 6,
  },
  tagsSectionTitle: {
    paddingTop: 12,
  },
  listGroup: {
    gap: 2,
  },
  tagScroll: {
    maxHeight: 230,
  },
  row: {
    minHeight: 46,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
  },
  rowLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
    flex: 1,
    minWidth: 0,
  },
  rowRight: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    flexShrink: 0,
  },
  rowLabel: {
    fontSize: 15,
    flexShrink: 1,
  },
  tagDot: {
    width: 10,
    height: 10,
    borderRadius: 5,
    marginHorizontal: 4,
    flexShrink: 0,
  },
  countText: {
    fontSize: 12,
    fontVariant: ["tabular-nums"],
  },
  footerRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingTop: 14,
    paddingHorizontal: 4,
  },
  footerBtn: {
    flex: 1,
  },
});
