import { describe, expect, test } from "bun:test";

import {
  isMobileOAuthProviderId,
  isOAuthCallbackSystemPath,
  nextDevicePollDelayMs,
  suggestedMicrosoftEntryForError,
} from "./oauth-helpers";

describe("mobile OAuth helpers", () => {
  test("recognizes supported Microsoft mobile OAuth provider IDs", () => {
    expect(isMobileOAuthProviderId("microsoft-personal")).toBe(true);
    expect(isMobileOAuthProviderId("microsoft-work")).toBe(true);
    expect(isMobileOAuthProviderId("gmail")).toBe(false);
    expect(isMobileOAuthProviderId(null)).toBe(false);
    expect(isMobileOAuthProviderId(undefined)).toBe(false);
  });

  test("identifies OAuth callback system paths without intercepting normal routes", () => {
    expect(
      isOAuthCallbackSystemPath("mailx://oauth/callback?code=abc&state=123"),
    ).toBe(true);
    expect(
      isOAuthCallbackSystemPath("MAILX://OAUTH/CALLBACK?code=abc#"),
    ).toBe(true);
    expect(isOAuthCallbackSystemPath("/oauth/callback?code=abc")).toBe(true);
    expect(isOAuthCallbackSystemPath("oauth/callback?error=access_denied")).toBe(
      true,
    );
    expect(isOAuthCallbackSystemPath("mailx://oauth/callback-other")).toBe(
      false,
    );
    expect(isOAuthCallbackSystemPath("/accounts/add")).toBe(false);
    expect(isOAuthCallbackSystemPath("")).toBe(false);
  });

  test("maps wrong Microsoft account entry errors to the alternate provider", () => {
    expect(suggestedMicrosoftEntryForError("oauthUsePersonalEntry")).toBe(
      "microsoft-personal",
    );
    expect(suggestedMicrosoftEntryForError("oauthUseOrganizationEntry")).toBe(
      "microsoft-work",
    );
    expect(suggestedMicrosoftEntryForError("oauthNetwork")).toBeNull();
    expect(suggestedMicrosoftEntryForError(null)).toBeNull();
  });

  test("computes bounded device poll cadence delay", () => {
    expect(nextDevicePollDelayMs(5)).toBe(1000);
    expect(nextDevicePollDelayMs(10)).toBe(6000);
    expect(nextDevicePollDelayMs(1)).toBe(1000);
  });
});
