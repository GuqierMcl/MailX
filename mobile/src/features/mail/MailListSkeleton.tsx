import React, { useEffect } from "react";
import { StyleSheet, View, type DimensionValue } from "react-native";
import Animated, {
  Easing,
  useAnimatedStyle,
  useSharedValue,
  withRepeat,
  withTiming,
} from "react-native-reanimated";

import { useMailxTheme } from "@/theme/theme-context";

const SKELETON_ROWS: {
  sender: DimensionValue;
  subject: DimensionValue;
  preview: DimensionValue;
}[] = [
  { sender: "38%", subject: "74%", preview: "92%" },
  { sender: "46%", subject: "62%", preview: "85%" },
  { sender: "32%", subject: "80%", preview: "88%" },
  { sender: "42%", subject: "68%", preview: "79%" },
  { sender: "36%", subject: "76%", preview: "90%" },
  { sender: "44%", subject: "64%", preview: "83%" },
];

/**
 * Calm mail-row placeholder list shown during initial folder load or first
 * account fetch instead of a bare centered spinner.
 */
export function MailListSkeleton() {
  const { palette } = useMailxTheme();
  const pulse = useSharedValue(0.46);

  useEffect(() => {
    pulse.value = withRepeat(
      withTiming(0.84, {
        duration: 950,
        easing: Easing.inOut(Easing.ease),
      }),
      -1,
      true,
    );
  }, [pulse]);

  const pulseStyle = useAnimatedStyle(() => ({
    opacity: pulse.value,
  }));

  return (
    <Animated.View
      style={[styles.container, pulseStyle]}
      accessible={false}
      pointerEvents="none"
    >
      {SKELETON_ROWS.map((row, idx) => (
        <View key={idx} style={styles.row}>
          <View
            style={[styles.avatar, { backgroundColor: palette.controlBg }]}
          />
          <View style={styles.content}>
            <View style={styles.topLine}>
              <View
                style={[
                  styles.senderBar,
                  { width: row.sender, backgroundColor: palette.controlBg },
                ]}
              />
              <View
                style={[styles.dateBar, { backgroundColor: palette.controlBg }]}
              />
            </View>
            <View
              style={[
                styles.subjectBar,
                { width: row.subject, backgroundColor: palette.controlBg },
              ]}
            />
            <View
              style={[
                styles.previewBar,
                { width: row.preview, backgroundColor: palette.controlBg },
              ]}
            />
          </View>
        </View>
      ))}
    </Animated.View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
    paddingTop: 8,
  },
  row: {
    flexDirection: "row",
    alignItems: "center",
    paddingVertical: 12,
    paddingLeft: 26,
    paddingRight: 16,
    gap: 12,
    minHeight: 86,
  },
  avatar: {
    width: 38,
    height: 38,
    borderRadius: 19,
  },
  content: {
    flex: 1,
    gap: 8,
  },
  topLine: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
  },
  senderBar: {
    height: 13,
    borderRadius: 6,
  },
  dateBar: {
    width: 42,
    height: 11,
    borderRadius: 5,
  },
  subjectBar: {
    height: 12,
    borderRadius: 6,
  },
  previewBar: {
    height: 11,
    borderRadius: 5,
  },
});
