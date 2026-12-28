import React, { useEffect, useMemo, useState } from "react";
import {
  Platform,
  Pressable,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import type { WeekStartsOn } from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import { GlassButton, GlassPillGroup } from "@/components/glass/GlassPrimitives";
import { formatScheduledWakeTime } from "@/lib/date-groups";
import {
  buildScheduleSendPresets,
  validateScheduleSendDate,
  type ScheduleSendPresetId,
} from "@/lib/schedule-send-presets";
import {
  atLocalTime,
  buildSnoozeMonthGrid,
  combineDayAndMinutes,
  formatMinutesAsTime,
  localDayKey,
} from "@/lib/snooze-presets";
import { useMailxTheme } from "@/theme/theme-context";

export interface ScheduleSendSheetProps {
  visible: boolean;
  onClose: () => void;
  weekStartsOn?: WeekStartsOn;
  onPickDate: (date: Date) => void;
}

const TIME_SLOTS = [
  { key: "morning", minutes: 9 * 60 },
  { key: "afternoon", minutes: 14 * 60 },
  { key: "evening", minutes: 20 * 60 },
] as const;

function presetLabel(
  id: ScheduleSendPresetId,
  t: (k: string, opts?: Record<string, unknown>) => string,
): string {
  switch (id) {
    case "laterToday":
      return t("compose:schedule.laterToday", { defaultValue: "Later today" });
    case "tomorrowMorning":
      return t("compose:schedule.tomorrowMorning", {
        defaultValue: "Tomorrow morning",
      });
    case "tomorrowAfternoon":
      return t("compose:schedule.tomorrowAfternoon", {
        defaultValue: "Tomorrow afternoon",
      });
    case "nextMondayMorning":
      return t("compose:schedule.nextMondayMorning", {
        defaultValue: "Next Monday",
      });
  }
}

export function ScheduleSendSheet({
  visible,
  onClose,
  weekStartsOn = "monday",
  onPickDate,
}: ScheduleSendSheetProps) {
  const { t, i18n } = useTranslation();
  const { palette } = useMailxTheme();
  const locale = i18n.language || "zh-CN";

  const [openedAt, setOpenedAt] = useState(() => new Date());
  const [mode, setMode] = useState<"presets" | "custom">("presets");
  const [monthCursor, setMonthCursor] = useState(() => {
    const now = new Date();
    return new Date(now.getFullYear(), now.getMonth(), 1);
  });
  const [selectedDay, setSelectedDay] = useState(() =>
    localDayKey(atLocalTime(new Date(), 1, 9, 0)),
  );
  const [timeMinutes, setTimeMinutes] = useState(9 * 60);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    if (!visible) return;
    const now = new Date();
    const initial = atLocalTime(now, 1, 9, 0);
    setOpenedAt(now);
    setMode("presets");
    setProblem(null);
    setMonthCursor(new Date(initial.getFullYear(), initial.getMonth(), 1));
    setSelectedDay(localDayKey(initial));
    setTimeMinutes(initial.getHours() * 60 + initial.getMinutes());
  }, [visible]);

  const presets = useMemo(() => buildScheduleSendPresets(openedAt), [openedAt]);

  const gridYear = monthCursor.getFullYear();
  const gridMonth = monthCursor.getMonth();
  const { weekdayStartDate, cells } = useMemo(
    () => buildSnoozeMonthGrid(gridYear, gridMonth, weekStartsOn, openedAt),
    [gridYear, gridMonth, weekStartsOn, openedAt],
  );

  const monthTitle = useMemo(() => {
    const d = new Date(gridYear, gridMonth, 1, 12, 0, 0, 0);
    try {
      return d.toLocaleDateString(locale, { month: "long", year: "numeric" });
    } catch {
      return `${gridYear}-${gridMonth + 1}`;
    }
  }, [gridYear, gridMonth, locale]);

  const weekdayLabels = useMemo(() => {
    return Array.from({ length: 7 }, (_, index) => {
      const d = new Date(
        weekdayStartDate.getFullYear(),
        weekdayStartDate.getMonth(),
        weekdayStartDate.getDate() + index,
        12,
      );
      try {
        return d.toLocaleDateString(locale, { weekday: "narrow" });
      } catch {
        return String(index + 1);
      }
    });
  }, [weekdayStartDate, locale]);

  const commitDate = (
    date: Date,
    closeThen: (afterClose?: () => void) => void,
  ) => {
    const issue = validateScheduleSendDate(date);
    if (issue === "past") {
      setProblem(
        t("compose:schedule.pastError", {
          defaultValue: "Choose a time in the future",
        }),
      );
      return;
    }
    if (issue === "tooFar") {
      setProblem(
        t("compose:schedule.tooFarError", {
          defaultValue: "Scheduled time cannot be more than a year ahead",
        }),
      );
      return;
    }
    if (Platform.OS === "ios") {
      void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light);
    }
    setProblem(null);
    closeThen(() => onPickDate(date));
  };

  return (
    <BottomSheetModal
      visible={visible}
      onClose={onClose}
      title={t("compose:schedule.title", { defaultValue: "Schedule send" })}
      closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      cardStyle={styles.card}
    >
      {({ closeThen }) =>
        mode === "presets" ? (
          <View style={styles.list}>
            {presets.map((preset) => (
              <Pressable
                key={preset.id}
                onPress={() => commitDate(preset.date, closeThen)}
                style={({ pressed }) => [
                  styles.row,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <View style={styles.rowLeft}>
                  <Ionicons
                    name="time-outline"
                    size={19}
                    color={palette.primary}
                  />
                  <Text style={[styles.rowLabel, { color: palette.text }]}>
                    {presetLabel(preset.id, t)}
                  </Text>
                </View>
                <Text style={[styles.rowHint, { color: palette.textMuted }]}>
                  {formatScheduledWakeTime(
                    preset.date.toISOString(),
                    locale,
                    openedAt,
                  )}
                </Text>
              </Pressable>
            ))}

            <Pressable
              onPress={() => {
                setProblem(null);
                setMode("custom");
              }}
              style={({ pressed }) => [
                styles.row,
                pressed ? { backgroundColor: palette.surfaceMuted } : undefined,
              ]}
            >
              <View style={styles.rowLeft}>
                <Ionicons
                  name="calendar-outline"
                  size={19}
                  color={palette.textMuted}
                />
                <Text style={[styles.rowLabel, { color: palette.text }]}>
                  {t("compose:schedule.customTime", {
                    defaultValue: "Pick date & time…",
                  })}
                </Text>
              </View>
              <Ionicons
                name="chevron-forward"
                size={16}
                color={palette.textSubtle}
              />
            </Pressable>

            {problem ? (
              <Text style={[styles.errorText, { color: palette.destructive }]}>
                {problem}
              </Text>
            ) : null}
          </View>
        ) : (
          <View style={styles.customWrap}>
            <View style={styles.monthHeader}>
              <Pressable
                onPress={() => {
                  setProblem(null);
                  setMode("presets");
                }}
                hitSlop={8}
                accessibilityLabel={t("common:back", { defaultValue: "Back" })}
                style={[
                  styles.navIconBtn,
                  { backgroundColor: palette.controlBg },
                ]}
              >
                <Ionicons name="chevron-back" size={18} color={palette.text} />
              </Pressable>

              <Text style={[styles.monthTitle, { color: palette.text }]}>
                {monthTitle}
              </Text>

              <View style={styles.monthNavGroup}>
                <Pressable
                  onPress={() =>
                    setMonthCursor(new Date(gridYear, gridMonth - 1, 1))
                  }
                  hitSlop={6}
                  style={[
                    styles.navIconBtn,
                    { backgroundColor: palette.controlBg },
                  ]}
                >
                  <Ionicons
                    name="chevron-back"
                    size={16}
                    color={palette.textMuted}
                  />
                </Pressable>
                <Pressable
                  onPress={() =>
                    setMonthCursor(new Date(gridYear, gridMonth + 1, 1))
                  }
                  hitSlop={6}
                  style={[
                    styles.navIconBtn,
                    { backgroundColor: palette.controlBg },
                  ]}
                >
                  <Ionicons
                    name="chevron-forward"
                    size={16}
                    color={palette.textMuted}
                  />
                </Pressable>
              </View>
            </View>

            <View style={styles.weekRow}>
              {weekdayLabels.map((lbl, idx) => (
                <View key={`${idx}-${lbl}`} style={styles.weekCell}>
                  <Text
                    style={[styles.weekLabel, { color: palette.textSubtle }]}
                  >
                    {lbl}
                  </Text>
                </View>
              ))}
            </View>

            <View style={styles.calendarGrid}>
              {cells.map((cell) => {
                const isSelected = cell.key === selectedDay;
                return (
                  <Pressable
                    key={cell.key}
                    disabled={cell.past}
                    onPress={() => {
                      setSelectedDay(cell.key);
                      setProblem(null);
                    }}
                    style={styles.dayCellWrap}
                  >
                    <View
                      style={[
                        styles.dayCellCircle,
                        isSelected
                          ? { backgroundColor: palette.primary }
                          : undefined,
                      ]}
                    >
                      <Text
                        style={[
                          styles.dayCellText,
                          {
                            color: isSelected
                              ? palette.onBrand
                              : cell.past
                                ? palette.textSubtle
                                : cell.inMonth
                                  ? palette.text
                                  : palette.textMuted,
                            opacity: cell.past ? 0.4 : cell.inMonth ? 1 : 0.65,
                            fontWeight: isSelected ? "700" : "500",
                          },
                        ]}
                      >
                        {cell.dayNumber}
                      </Text>
                    </View>
                  </Pressable>
                );
              })}
            </View>

            <View style={styles.timeSlotRow}>
              <GlassPillGroup spacing={6}>
                {TIME_SLOTS.map((slot) => (
                  <GlassButton
                    key={slot.key}
                    compact
                    active={timeMinutes === slot.minutes}
                    onPress={() => {
                      setTimeMinutes(slot.minutes);
                      setProblem(null);
                    }}
                    label={t(`mail:snooze.${slot.key}`, {
                      defaultValue: formatMinutesAsTime(slot.minutes),
                    })}
                    accessibilityLabel={formatMinutesAsTime(slot.minutes)}
                  />
                ))}
              </GlassPillGroup>
            </View>

            <View style={styles.timeStepperRow}>
              <Pressable
                onPress={() => {
                  setTimeMinutes((m) => (m - 15 + 1440) % 1440);
                  setProblem(null);
                }}
                style={[
                  styles.stepperBtn,
                  {
                    backgroundColor: palette.controlBg,
                    borderColor: palette.controlBorder,
                  },
                ]}
              >
                <Ionicons name="remove" size={18} color={palette.text} />
              </Pressable>

              <Text style={[styles.timeDisplay, { color: palette.text }]}>
                {formatMinutesAsTime(timeMinutes)}
              </Text>

              <Pressable
                onPress={() => {
                  setTimeMinutes((m) => (m + 15) % 1440);
                  setProblem(null);
                }}
                style={[
                  styles.stepperBtn,
                  {
                    backgroundColor: palette.controlBg,
                    borderColor: palette.controlBorder,
                  },
                ]}
              >
                <Ionicons name="add" size={18} color={palette.text} />
              </Pressable>

              <View style={styles.applySpacer} />

              <GlassButton
                compact
                variant="primary"
                onPress={() => {
                  const candidate = combineDayAndMinutes(
                    selectedDay,
                    timeMinutes,
                  );
                  if (!candidate) {
                    setProblem(
                      t("compose:schedule.pastError", {
                        defaultValue: "Choose a time in the future",
                      }),
                    );
                    return;
                  }
                  commitDate(candidate, closeThen);
                }}
                label={t("compose:schedule.confirm", {
                  defaultValue: "Schedule send",
                })}
                accessibilityLabel={t("compose:schedule.confirm", {
                  defaultValue: "Schedule send",
                })}
              />
            </View>

            {problem ? (
              <Text style={[styles.errorText, { color: palette.destructive }]}>
                {problem}
              </Text>
            ) : null}
          </View>
        )
      }
    </BottomSheetModal>
  );
}

const styles = StyleSheet.create({
  card: {
    paddingHorizontal: 14,
  },
  list: {
    gap: 2,
    paddingBottom: 6,
  },
  row: {
    minHeight: 48,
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
  rowLabel: {
    fontSize: 15,
    fontWeight: "500",
  },
  rowHint: {
    fontSize: 13,
    fontVariant: ["tabular-nums"],
  },
  errorText: {
    fontSize: 12,
    paddingHorizontal: 12,
    paddingTop: 4,
  },
  customWrap: {
    gap: 10,
    paddingBottom: 8,
  },
  monthHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 4,
  },
  monthTitle: {
    fontSize: 15,
    fontWeight: "600",
  },
  monthNavGroup: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
  },
  navIconBtn: {
    width: 32,
    height: 32,
    borderRadius: 16,
    alignItems: "center",
    justifyContent: "center",
  },
  weekRow: {
    flexDirection: "row",
  },
  weekCell: {
    width: "14.285%",
    alignItems: "center",
    paddingVertical: 2,
  },
  weekLabel: {
    fontSize: 11,
    fontWeight: "600",
  },
  calendarGrid: {
    flexDirection: "row",
    flexWrap: "wrap",
  },
  dayCellWrap: {
    width: "14.285%",
    height: 36,
    alignItems: "center",
    justifyContent: "center",
  },
  dayCellCircle: {
    width: 32,
    height: 32,
    borderRadius: 16,
    alignItems: "center",
    justifyContent: "center",
  },
  dayCellText: {
    fontSize: 13,
    fontVariant: ["tabular-nums"],
  },
  timeSlotRow: {
    alignItems: "center",
    paddingTop: 2,
  },
  timeStepperRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 4,
    paddingTop: 2,
  },
  stepperBtn: {
    width: 36,
    height: 36,
    borderRadius: 10,
    borderWidth: StyleSheet.hairlineWidth,
    alignItems: "center",
    justifyContent: "center",
  },
  timeDisplay: {
    minWidth: 56,
    textAlign: "center",
    fontSize: 16,
    fontWeight: "700",
    fontVariant: ["tabular-nums"],
  },
  applySpacer: {
    flex: 1,
  },
});
