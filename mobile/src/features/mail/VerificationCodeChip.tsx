import React, { useEffect, useState } from "react";
import { Platform, Pressable, StyleSheet, Text } from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useTranslation } from "react-i18next";

import {
  readyVerificationCode,
  type ListVerificationCodesController,
} from "@/features/mail/useListVerificationCodes";
import { useMailxTheme } from "@/theme/theme-context";

const ARM_DELAY_MS = 200;

export interface VerificationCodeChipProps {
  emailId: string;
  isRead: boolean;
  verification: ListVerificationCodesController;
}

/**
 * Compact monospace quick-copy verification code micro-chip rendered as a
 * sibling flex item inside `MailRow` (never nested inside `<Text>`).
 * Always wrap inside `<FailureBoundary key={emailId} area="verificationCodeChip">`.
 */
export function VerificationCodeChip({
  emailId,
  isRead,
  verification,
}: VerificationCodeChipProps) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const code = readyVerificationCode(verification.status(emailId));
  const key = code ? `${emailId}:${code.recognitionId}` : null;

  // Codes already ready when this row binds to `emailId` arm immediately;
  // codes arriving asynchronously wait 200ms so an in-flight row tap opens the email.
  const [armState, setArmState] = useState<{
    emailId: string;
    armedKey: string | null;
  }>(() => ({ emailId, armedKey: key }));

  if (
    armState.emailId !== emailId ||
    (key === null && armState.armedKey !== null)
  ) {
    setArmState({ emailId, armedKey: key });
  }

  const armed =
    key !== null &&
    (armState.emailId !== emailId ? true : armState.armedKey === key);

  useEffect(() => {
    if (!key || armed) return;
    const timer = setTimeout(() => {
      setArmState((current) =>
        current.emailId === emailId ? { emailId, armedKey: key } : current,
      );
    }, ARM_DELAY_MS);
    return () => clearTimeout(timer);
  }, [armed, emailId, key]);

  if (!code) {
    return null;
  }

  const isBusy = verification.busy(emailId);
  const isCopied = verification.copied(emailId, code.recognitionId);

  const bgColor = isCopied
    ? palette.isDark
      ? "rgba(52, 211, 153, 0.22)"
      : "rgba(16, 185, 129, 0.14)"
    : !isRead
      ? palette.controlActiveBg
      : palette.isDark
        ? "rgba(255, 255, 255, 0.10)"
        : "rgba(17, 24, 39, 0.07)";

  const fgColor = isCopied
    ? palette.isDark
      ? "#6EE7B7"
      : "#047857"
    : !isRead
      ? palette.controlActiveText
      : palette.textMuted;

  return (
    <Pressable
      onPress={(ev) => {
        ev.stopPropagation?.();
        if (isBusy) return;
        void verification.copy(emailId, code.recognitionId);
      }}
      disabled={isBusy}
      hitSlop={6}
      pointerEvents={armed ? "auto" : "none"}
      accessibilityRole="button"
      accessibilityLabel={
        isCopied
          ? `${t("mail:verificationCode.copied", { defaultValue: "Copied" })} ${code.code}`
          : `${t("mail:verificationCode.copy", { defaultValue: "Copy code" })} ${code.code}`
      }
      style={({ pressed }) => [
        styles.chip,
        { backgroundColor: bgColor },
        pressed && !isBusy ? styles.pressed : undefined,
        isBusy ? styles.busy : undefined,
      ]}
    >
      <Ionicons
        name={isCopied ? "checkmark" : "copy-outline"}
        size={11}
        color={fgColor}
      />
      <Text style={[styles.codeText, { color: fgColor }]} numberOfLines={1}>
        {code.code}
      </Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  chip: {
    height: 18,
    paddingHorizontal: 6,
    borderRadius: 5,
    flexDirection: "row",
    alignItems: "center",
    gap: 3.5,
    flexShrink: 0,
  },
  codeText: {
    fontSize: 11,
    fontWeight: "600",
    fontFamily: Platform.OS === "ios" ? "Menlo" : "monospace",
    fontVariant: ["tabular-nums"],
    letterSpacing: 0.3,
  },
  pressed: {
    opacity: 0.72,
  },
  busy: {
    opacity: 0.55,
  },
});
