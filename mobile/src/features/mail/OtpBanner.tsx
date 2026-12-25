import React, { useEffect, useRef, useState } from "react";
import { Platform, StyleSheet, Text, View } from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import { GlassButton } from "@/components/glass/GlassPrimitives";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

/**
 * Isolated verification code banner (ui-design.md + verification-codes.md).
 * Always render inside <FailureBoundary area="otpBanner"> so any failure hides
 * cleanly without affecting the email header or body.
 */
export function OtpBanner({
  emailId,
  onEmailTrashed,
}: {
  emailId: string;
  onEmailTrashed?: () => void;
}) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const { settings, showToast } = useMailxApp();
  const queryClient = useQueryClient();
  const [copied, setCopied] = useState(false);
  const [busy, setBusy] = useState(false);
  const copiedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (copiedTimerRef.current) {
        clearTimeout(copiedTimerRef.current);
        copiedTimerRef.current = null;
      }
    },
    [],
  );

  const statusQuery = useQuery({
    queryKey: ["otpStatus", emailId],
    queryFn: () => mobileClient.verificationCodeStatus(emailId, true),
    retry: false,
  });

  const data = statusQuery.data;
  if (!data || data.state !== "ready" || !data.code || !data.recognitionId) {
    return null;
  }

  const handleCopy = async () => {
    if (busy || !data.recognitionId) return;
    setBusy(true);
    try {
      const trashAfterCopy =
        settings?.settings.mail.trashVerificationMailAfterCopy ?? false;
      const markReadAfterCopy =
        settings?.settings.mail.markVerificationMailReadAfterCopy ?? false;
      const res = await mobileClient.verificationCodeCopy(
        emailId,
        data.recognitionId,
        trashAfterCopy,
        markReadAfterCopy,
      );
      mobileClient.copyToClipboard(res.code);
      if (Platform.OS === "ios") {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      }
      setCopied(true);
      if (copiedTimerRef.current) {
        clearTimeout(copiedTimerRef.current);
      }
      copiedTimerRef.current = setTimeout(() => {
        copiedTimerRef.current = null;
        setCopied(false);
      }, 1800);

      if (res.outcome.cleanup === "queued" && res.outcome.deletion) {
        const batchId = res.outcome.deletion.batchId;
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        showToast(
          t("mail:verificationCode.copiedAndTrashed", {
            defaultValue: "Code copied and moved to Trash",
          }),
          {
            onUndo: async () => {
              await mobileClient.verificationCodeUndoDelete(batchId);
              void queryClient.invalidateQueries({ queryKey: ["emails"] });
              void queryClient.invalidateQueries({ queryKey: ["folders"] });
            },
          },
        );
        onEmailTrashed?.();
      } else if (res.outcome.markedRead) {
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        void queryClient.invalidateQueries({ queryKey: ["folders"] });
        void queryClient.invalidateQueries({ queryKey: ["emailDetail", emailId] });
        void queryClient.invalidateQueries({ queryKey: ["conversation", emailId] });
      }
    } catch {
      // Reading-first: silently fall back without disrupting reading.
    } finally {
      setBusy(false);
    }
  };

  return (
    <View
      style={[
        styles.banner,
        {
          backgroundColor: palette.controlActiveBg,
        },
      ]}
    >
      <View style={styles.left}>
        <Text style={[styles.label, { color: palette.textMuted }]}>
          {t("mail:verificationCode.label", {
            defaultValue: "Verification code",
          })}
        </Text>
        <Text
          selectable
          style={[styles.code, { color: palette.text }]}
        >
          {data.code}
        </Text>
      </View>

      <GlassButton
        compact
        active={!copied}
        disabled={busy}
        onPress={() => void handleCopy()}
        accessibilityLabel={
          copied
            ? t("mail:verificationCode.copied", { defaultValue: "Copied" })
            : t("mail:verificationCode.copy", { defaultValue: "Copy code" })
        }
        icon={
          <Ionicons
            name={copied ? "checkmark" : "copy-outline"}
            size={17}
            color={copied ? palette.offlineGreen : palette.primary}
          />
        }
      />
    </View>
  );
}

const styles = StyleSheet.create({
  banner: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
    marginHorizontal: 14,
    marginBottom: 10,
    paddingHorizontal: 14,
    paddingVertical: 10,
    borderRadius: 14,
  },
  left: {
    flexDirection: "row",
    alignItems: "baseline",
    gap: 8,
    flex: 1,
    minWidth: 0,
  },
  label: {
    fontSize: 13,
    fontWeight: "500",
  },
  code: {
    fontSize: 18,
    fontWeight: "700",
    fontFamily: Platform.OS === "ios" ? "Menlo" : "monospace",
    letterSpacing: 1,
  },
});
