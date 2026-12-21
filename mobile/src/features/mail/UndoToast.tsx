import React, { useState } from "react";
import { StyleSheet, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import { GlassButton, GlassSurface } from "@/components/glass/GlassPrimitives";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

export function UndoToast({ bottomOffset = 16 }: { bottomOffset?: number }) {
  const { undoToast, dismissToast } = useMailxApp();
  const { palette } = useMailxTheme();
  const { t } = useTranslation();
  const insets = useSafeAreaInsets();
  const [busy, setBusy] = useState(false);

  if (!undoToast) return null;

  const handleUndo = async () => {
    if (!undoToast.onUndo || busy) return;
    const activeId = undoToast.id;
    setBusy(true);
    try {
      await undoToast.onUndo();
    } finally {
      setBusy(false);
      dismissToast(activeId);
    }
  };

  return (
    <View
      pointerEvents="box-none"
      style={[
        styles.wrapper,
        { bottom: Math.max(insets.bottom, 12) + bottomOffset },
      ]}
    >
      <GlassSurface borderRadius={22} style={styles.toast}>
        <Text
          style={[styles.message, { color: palette.text }]}
          numberOfLines={2}
        >
          {undoToast.message}
        </Text>
        {undoToast.onUndo ? (
          <GlassButton
            compact
            active
            disabled={busy}
            onPress={() => void handleUndo()}
            label={
              undoToast.undoLabel ??
              t("common:undo", { defaultValue: "Undo" })
            }
            accessibilityLabel={
              undoToast.undoLabel ??
              t("common:undo", { defaultValue: "Undo" })
            }
          />
        ) : null}
      </GlassSurface>
    </View>
  );
}

const styles = StyleSheet.create({
  wrapper: {
    position: "absolute",
    left: 16,
    right: 16,
    zIndex: 50,
    alignItems: "center",
  },
  toast: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 12,
    paddingVertical: 10,
    paddingLeft: 16,
    paddingRight: 10,
    width: "100%",
    maxWidth: 480,
  },
  message: {
    flex: 1,
    fontSize: 14,
    fontWeight: "500",
  },
});
