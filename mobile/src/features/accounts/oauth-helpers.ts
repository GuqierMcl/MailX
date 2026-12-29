import type { ErrorCode } from "@mailx/generated/accounts";

export type MobileOAuthProviderId = "microsoft-personal" | "microsoft-work";

export function isMobileOAuthProviderId(
  providerId: string | null | undefined,
): providerId is MobileOAuthProviderId {
  return (
    providerId === "microsoft-personal" || providerId === "microsoft-work"
  );
}

/**
 * Matches system deep-link paths corresponding to `mailx://oauth/callback`
 * so Expo Router does not navigate away from `/accounts/add` when Android
 * delivers the OAuth redirect Intent to `MainActivity`.
 */
export function isOAuthCallbackSystemPath(rawPath: string): boolean {
  const trimmed = rawPath.trim();
  if (!trimmed) return false;
  const lower = trimmed.toLowerCase();
  if (lower.startsWith("mailx://oauth/callback")) {
    const rest = lower.slice("mailx://oauth/callback".length);
    return rest === "" || rest.startsWith("?") || rest.startsWith("#") || rest === "/";
  }
  const normalized = lower.startsWith("/") ? lower : `/${lower}`;
  if (normalized.startsWith("/oauth/callback")) {
    const rest = normalized.slice("/oauth/callback".length);
    return rest === "" || rest.startsWith("?") || rest.startsWith("#") || rest === "/";
  }
  return false;
}

/**
 * Returns the recommended alternate Microsoft entry when the user picked the
 * personal entry with a work/school account (or vice versa).
 */
export function suggestedMicrosoftEntryForError(
  code: ErrorCode | null | undefined,
): MobileOAuthProviderId | null {
  if (code === "oauthUsePersonalEntry") return "microsoft-personal";
  if (code === "oauthUseOrganizationEntry") return "microsoft-work";
  return null;
}

/**
 * Computes the client-side delay between bounded 5-second Rust device-code
 * poll calls so total cadence respects the provider's requested interval.
 */
export function nextDevicePollDelayMs(intervalSecs: number): number {
  const safeInterval = Number.isFinite(intervalSecs) ? Math.max(2, intervalSecs) : 5;
  return Math.max(1000, (safeInterval - 4) * 1000);
}
