import React, { useState } from "react";
import { Image, StyleSheet, Text, View } from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery } from "@tanstack/react-query";

import { FailureBoundary } from "@/components/FailureBoundary";
import {
  getAvatarInitial,
  getTintedAvatarColors,
  normalizeAvatarLookupAddress,
  resolveSenderAvatarDisplay,
} from "@/lib/avatar";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

export interface SenderAvatarProps {
  accountId: string | null | undefined;
  address: string | null | undefined;
  label: string;
  seed: string;
  size: number;
  fontSize?: number;
  selected?: boolean;
}

function StaticAvatarFallback({
  label,
  seed,
  size,
  fontSize,
  selected,
}: Pick<
  SenderAvatarProps,
  "label" | "seed" | "size" | "fontSize" | "selected"
>) {
  const { palette } = useMailxTheme();
  const colors = getTintedAvatarColors(seed, palette.isDark);
  const resolvedFontSize = fontSize ?? Math.round(size * 0.4);

  return (
    <View
      style={[
        styles.circle,
        {
          width: size,
          height: size,
          borderRadius: size / 2,
          backgroundColor: selected ? palette.primary : colors.bg,
        },
      ]}
    >
      {selected ? (
        <Ionicons
          name="checkmark"
          size={Math.round(size * 0.48)}
          color={palette.onBrand}
        />
      ) : (
        <Text
          style={[
            styles.initial,
            { color: colors.fg, fontSize: resolvedFontSize },
          ]}
        >
          {getAvatarInitial(label)}
        </Text>
      )}
    </View>
  );
}

function SenderAvatarInner({
  accountId,
  address,
  label,
  seed,
  size,
  fontSize,
  selected = false,
}: SenderAvatarProps) {
  const { settings } = useMailxApp();
  const { palette } = useMailxTheme();
  const enabled = settings
    ? (settings.settings.security.senderAvatars ?? true)
    : false;
  const normalizedAddress = normalizeAvatarLookupAddress(address);
  const [failedUri, setFailedUri] = useState<string | null>(null);

  const avatarQuery = useQuery({
    queryKey: ["avatar", accountId ?? "", normalizedAddress ?? ""],
    queryFn: () => mobileClient.avatarGet(accountId!, normalizedAddress!),
    enabled: enabled && Boolean(accountId) && Boolean(normalizedAddress),
    staleTime: 60 * 60 * 1000,
    gcTime: 60 * 60 * 1000,
    retry: false,
  });

  const display = resolveSenderAvatarDisplay({
    enabled,
    selected,
    avatar: avatarQuery.data,
    failedUri,
    label,
    seed,
    isDark: palette.isDark,
  });

  const circleBase = {
    width: size,
    height: size,
    borderRadius: size / 2,
  };

  if (display.mode === "selected") {
    return (
      <View
        style={[
          styles.circle,
          circleBase,
          { backgroundColor: palette.primary },
        ]}
      >
        <Ionicons
          name="checkmark"
          size={Math.round(size * 0.48)}
          color={palette.onBrand}
        />
      </View>
    );
  }

  if (display.mode === "image") {
    if (display.kind === "icon") {
      const inset = Math.max(4, Math.round(size * 0.16));
      const innerSize = Math.max(12, size - inset * 2);
      return (
        <View
          style={[
            styles.circle,
            styles.iconCircle,
            circleBase,
            {
              backgroundColor: palette.logoBadgeBg,
              borderColor: palette.border,
            },
          ]}
        >
          <Image
            source={{ uri: display.uri }}
            resizeMode="contain"
            onError={() => setFailedUri(display.uri)}
            style={{ width: innerSize, height: innerSize }}
          />
        </View>
      );
    }

    return (
      <View
        style={[
          styles.circle,
          circleBase,
          { backgroundColor: palette.surfaceMuted },
        ]}
      >
        <Image
          source={{ uri: display.uri }}
          resizeMode="cover"
          onError={() => setFailedUri(display.uri)}
          style={{ width: size, height: size }}
        />
      </View>
    );
  }

  return (
    <View
      style={[
        styles.circle,
        circleBase,
        { backgroundColor: display.colors.bg },
      ]}
    >
      <Text
        style={[
          styles.initial,
          {
            color: display.colors.fg,
            fontSize: fontSize ?? Math.round(size * 0.4),
          },
        ]}
      >
        {display.initial}
      </Text>
    </View>
  );
}

/**
 * Shared sender/recipient avatar component aligned with Desktop's `SenderAvatar`:
 * - Renders Gravatar photos (`cover`) and domain site icons (`contain` on neutral white backing)
 * - Gated via `settings.security.senderAvatars` (waits until settings hydrate, defaults to on)
 * - Reading-first isolated via `FailureBoundary` + `onError` URI fallback
 */
export function SenderAvatar(props: SenderAvatarProps) {
  return (
    <FailureBoundary
      area="senderAvatar"
      fallback={
        <StaticAvatarFallback
          label={props.label}
          seed={props.seed}
          size={props.size}
          fontSize={props.fontSize}
          selected={props.selected}
        />
      }
    >
      <SenderAvatarInner {...props} />
    </FailureBoundary>
  );
}

const styles = StyleSheet.create({
  circle: {
    alignItems: "center",
    justifyContent: "center",
    overflow: "hidden",
    flexShrink: 0,
  },
  iconCircle: {
    borderWidth: StyleSheet.hairlineWidth,
  },
  initial: {
    fontWeight: "600",
  },
});
