import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Platform,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import type {
  Account,
  ErrorCode,
  OAuthSignInResult,
  RouteInput,
} from "@mailx/generated/accounts";

import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  FormTextFieldRow,
  SettingsGroup,
} from "@/components/settings/SettingsPrimitives";
import {
  nextDevicePollDelayMs,
  suggestedMicrosoftEntryForError,
  type MobileOAuthProviderId,
} from "@/features/accounts/oauth-helpers";
import { formatMobileError } from "@/lib/errors";
import {
  MailxApiError,
  mobileClient,
  type MobileOAuthDeviceStart,
} from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

type OAuthPhase =
  | "idle"
  | "launchingBrowser"
  | "verifying"
  | "deviceWaiting"
  | "needsMailbox"
  | "confirmingMailbox"
  | "verified";

interface BaseProps {
  providerId: MobileOAuthProviderId;
  onSessionActiveChange?: (active: boolean) => void;
}

export interface MobileOAuthCreateCardProps extends BaseProps {
  mode: "create";
  getRouteInput: () => RouteInput | null;
  onVerified: (sessionId: string, emailAddress: string) => void;
  onReset: () => void;
  onSwitchProvider: (targetId: MobileOAuthProviderId) => void;
  consumedSessionId?: string | null;
}

export interface MobileOAuthReauthCardProps extends BaseProps {
  mode: "reauthorize";
  account: Account;
  onReauthorized: (updated: Account) => Promise<void> | void;
}

export type MobileOAuthSignInCardProps =
  | MobileOAuthCreateCardProps
  | MobileOAuthReauthCardProps;

function extractErrorCode(error: unknown): ErrorCode | null {
  if (error instanceof MailxApiError) {
    return error.code;
  }
  return null;
}

export function MobileOAuthSignInCard(props: MobileOAuthSignInCardProps) {
  const { t } = useTranslation();
  const { palette } = useMailxTheme();
  const { showToast } = useMailxApp();

  const [phase, setPhase] = useState<OAuthPhase>("idle");
  const [devicePrompt, setDevicePrompt] =
    useState<MobileOAuthDeviceStart | null>(null);
  const [mailboxInput, setMailboxInput] = useState("");
  const [verifiedEmail, setVerifiedEmail] = useState<string | null>(null);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [errorCode, setErrorCode] = useState<ErrorCode | null>(null);

  const activeSessionRef = useRef<string | null>(null);
  const consumedSessionRef = useRef<string | null>(null);
  const flowGenerationRef = useRef(0);
  const confirmSubmittingRef = useRef(false);
  const mountedRef = useRef(true);

  const consumedProp =
    props.mode === "create" ? (props.consumedSessionId ?? null) : null;
  useEffect(() => {
    if (consumedProp) {
      consumedSessionRef.current = consumedProp;
      if (activeSessionRef.current === consumedProp) {
        activeSessionRef.current = null;
      }
    }
  }, [consumedProp]);

  const cancelActiveSession = useCallback((silent = true) => {
    flowGenerationRef.current += 1;
    confirmSubmittingRef.current = false;
    mobileClient.cancelWebAuthSession();
    const sid = activeSessionRef.current;
    activeSessionRef.current = null;
    if (sid && sid !== consumedSessionRef.current) {
      void mobileClient.oauthCancel(sid).catch(() => {
        if (!silent) {
          // Best-effort server-side session cleanup.
        }
      });
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      cancelActiveSession(true);
    };
  }, [cancelActiveSession]);

  // Notify parent when an OAuth session is in flight or verified so route edits lock cleanly.
  const onSessionActiveChange = props.onSessionActiveChange;
  useEffect(() => {
    onSessionActiveChange?.(phase !== "idle");
  }, [onSessionActiveChange, phase]);

  // Reset card state when mode, provider, or target account changes.
  const reauthAccountId = props.mode === "reauthorize" ? props.account.id : null;
  const resetKey = `${props.mode}:${props.providerId}:${reauthAccountId ?? ""}`;
  const prevResetKeyRef = useRef<string>(resetKey);
  useEffect(() => {
    if (prevResetKeyRef.current !== resetKey) {
      prevResetKeyRef.current = resetKey;
      cancelActiveSession(true);
      setPhase("idle");
      setDevicePrompt(null);
      setMailboxInput("");
      setVerifiedEmail(null);
      setErrorText(null);
      setErrorCode(null);
    }
  }, [resetKey, cancelActiveSession]);

  const handleCreateOutcome = useCallback(
    (sessionId: string, result: OAuthSignInResult) => {
      if (!mountedRef.current) return;
      if (result.kind === "verified") {
        setDevicePrompt(null);
        setVerifiedEmail(result.emailAddress);
        setPhase("verified");
        setErrorText(null);
        setErrorCode(null);
        if (Platform.OS === "ios") {
          void Haptics.notificationAsync(
            Haptics.NotificationFeedbackType.Success,
          );
        }
        if (props.mode === "create") {
          props.onVerified(sessionId, result.emailAddress);
        }
      } else {
        setDevicePrompt(null);
        setMailboxInput(result.suggestion ?? "");
        setPhase("needsMailbox");
        setErrorText(null);
        setErrorCode(null);
      }
    },
    [props],
  );

  const handleReauthSuccess = useCallback(
    async (updated: Account) => {
      activeSessionRef.current = null;
      if (!mountedRef.current) return;
      setDevicePrompt(null);
      setPhase("idle");
      setErrorText(null);
      setErrorCode(null);
      if (Platform.OS === "ios") {
        void Haptics.notificationAsync(
          Haptics.NotificationFeedbackType.Success,
        );
      }
      if (props.mode === "reauthorize") {
        await props.onReauthorized(updated);
      }
    },
    [props],
  );

  const handleError = useCallback(
    (err: unknown) => {
      if (!mountedRef.current) return;
      setErrorText(formatMobileError(err, t));
      setErrorCode(extractErrorCode(err));
      setDevicePrompt(null);
      setPhase("idle");
      activeSessionRef.current = null;
    },
    [t],
  );

  // Plan A (Primary): Native system auth session (`ASWebAuthenticationSession` / Custom Tabs + `mailx://oauth/callback`)
  const handleBrowserSignIn = async () => {
    setErrorText(null);
    setErrorCode(null);

    let route: RouteInput | null = null;
    if (props.mode === "create") {
      route = props.getRouteInput();
      if (!route) return;
    }

    cancelActiveSession(true);
    const generation = ++flowGenerationRef.current;
    let startedSessionId: string | null = null;
    setPhase("launchingBrowser");

    try {
      const started =
        props.mode === "create"
          ? await mobileClient.oauthBeginMobile({
              providerId: props.providerId,
              route: route!,
            })
          : await mobileClient.oauthReauthorizeMobile({
              providerId: props.providerId,
              accountId: props.account.id,
              expectedRevision: props.account.revision,
            });

      startedSessionId = started.sessionId;
      if (!mountedRef.current || flowGenerationRef.current !== generation) {
        void mobileClient.oauthCancel(started.sessionId).catch(() => undefined);
        return;
      }

      activeSessionRef.current = started.sessionId;
      const authResult = await mobileClient.openWebAuthSession(
        started.authorizationUrl,
        "mailx",
      );

      if (
        !mountedRef.current ||
        flowGenerationRef.current !== generation ||
        activeSessionRef.current !== started.sessionId
      ) {
        void mobileClient.oauthCancel(started.sessionId).catch(() => undefined);
        return;
      }

      if (authResult.type === "cancel") {
        activeSessionRef.current = null;
        void mobileClient.oauthCancel(started.sessionId).catch(() => undefined);
        setPhase("idle");
        return;
      }

      setPhase("verifying");
      await mobileClient.oauthDeliverCallback(started.sessionId, authResult.url);
      if (
        !mountedRef.current ||
        flowGenerationRef.current !== generation ||
        activeSessionRef.current !== started.sessionId
      ) {
        void mobileClient.oauthCancel(started.sessionId).catch(() => undefined);
        return;
      }

      if (props.mode === "create") {
        const signInResult = await mobileClient.oauthFinish(started.sessionId);
        if (
          !mountedRef.current ||
          flowGenerationRef.current !== generation ||
          activeSessionRef.current !== started.sessionId
        ) {
          return;
        }
        handleCreateOutcome(started.sessionId, signInResult);
      } else {
        const updated = await mobileClient.oauthReauthorizeFinish(
          started.sessionId,
        );
        if (
          !mountedRef.current ||
          flowGenerationRef.current !== generation ||
          activeSessionRef.current !== started.sessionId
        ) {
          return;
        }
        await handleReauthSuccess(updated);
      }
    } catch (err: unknown) {
      if (startedSessionId && startedSessionId !== consumedSessionRef.current) {
        if (activeSessionRef.current === startedSessionId) {
          activeSessionRef.current = null;
        }
        void mobileClient.oauthCancel(startedSessionId).catch(() => undefined);
      }
      if (!mountedRef.current || flowGenerationRef.current !== generation) {
        return;
      }
      handleError(err);
    }
  };

  // Plan B (Fallback): RFC 8628 Device Authorization Grant
  const handleDeviceCodeSignIn = async () => {
    setErrorText(null);
    setErrorCode(null);

    let route: RouteInput | null = null;
    if (props.mode === "create") {
      route = props.getRouteInput();
      if (!route) return;
    }

    cancelActiveSession(true);
    const generation = ++flowGenerationRef.current;
    let startedSessionId: string | null = null;
    setPhase("deviceWaiting");

    try {
      const started =
        props.mode === "create"
          ? await mobileClient.oauthBeginDevice({
              providerId: props.providerId,
              route: route!,
            })
          : await mobileClient.oauthReauthorizeDevice({
              providerId: props.providerId,
              accountId: props.account.id,
              expectedRevision: props.account.revision,
            });

      startedSessionId = started.sessionId;
      if (!mountedRef.current || flowGenerationRef.current !== generation) {
        void mobileClient.oauthCancel(started.sessionId).catch(() => undefined);
        return;
      }

      activeSessionRef.current = started.sessionId;
      setDevicePrompt(started);

      const delayMs = nextDevicePollDelayMs(started.intervalSecs);
      while (
        mountedRef.current &&
        flowGenerationRef.current === generation &&
        activeSessionRef.current === started.sessionId
      ) {
        if (props.mode === "create") {
          const outcome = await mobileClient.oauthPoll(started.sessionId);
          if (
            !mountedRef.current ||
            flowGenerationRef.current !== generation ||
            activeSessionRef.current !== started.sessionId
          ) {
            return;
          }
          if (outcome.status === "complete") {
            handleCreateOutcome(started.sessionId, outcome.result);
            return;
          }
        } else {
          const outcome = await mobileClient.oauthReauthorizePoll(
            started.sessionId,
          );
          if (
            !mountedRef.current ||
            flowGenerationRef.current !== generation ||
            activeSessionRef.current !== started.sessionId
          ) {
            return;
          }
          if (outcome.status === "complete") {
            await handleReauthSuccess(outcome.account);
            return;
          }
        }

        await new Promise((resolve) => setTimeout(resolve, delayMs));
      }
    } catch (err: unknown) {
      if (startedSessionId && startedSessionId !== consumedSessionRef.current) {
        if (activeSessionRef.current === startedSessionId) {
          activeSessionRef.current = null;
        }
        void mobileClient.oauthCancel(startedSessionId).catch(() => undefined);
      }
      if (!mountedRef.current || flowGenerationRef.current !== generation) {
        return;
      }
      handleError(err);
    }
  };

  const handleConfirmMailbox = async () => {
    if (confirmSubmittingRef.current) return;
    const sid = activeSessionRef.current;
    const trimmed = mailboxInput.trim();
    if (!sid || !trimmed || !trimmed.includes("@")) {
      setErrorText(
        t("accounts:emailRequired", {
          defaultValue: "Please enter a valid email address.",
        }),
      );
      setErrorCode(null);
      return;
    }

    const generation = flowGenerationRef.current;
    confirmSubmittingRef.current = true;
    setErrorText(null);
    setErrorCode(null);
    setPhase("confirmingMailbox");
    try {
      const result = await mobileClient.oauthConfirmMailbox({
        sessionId: sid,
        emailAddress: trimmed,
      });
      if (
        !mountedRef.current ||
        flowGenerationRef.current !== generation ||
        activeSessionRef.current !== sid
      ) {
        return;
      }
      handleCreateOutcome(sid, result);
    } catch (err: unknown) {
      if (
        !mountedRef.current ||
        flowGenerationRef.current !== generation ||
        activeSessionRef.current !== sid
      ) {
        return;
      }
      const code = extractErrorCode(err);
      setErrorText(formatMobileError(err, t));
      setErrorCode(code);
      if (code === "oauthSessionExpired") {
        activeSessionRef.current = null;
        setPhase("idle");
      } else {
        setPhase("needsMailbox");
      }
    } finally {
      if (flowGenerationRef.current === generation) {
        confirmSubmittingRef.current = false;
      }
    }
  };

  const handleCancelOrReset = () => {
    cancelActiveSession(true);
    setDevicePrompt(null);
    setMailboxInput("");
    setVerifiedEmail(null);
    setErrorText(null);
    setErrorCode(null);
    setPhase("idle");
    if (props.mode === "create") {
      props.onReset();
    }
  };

  const suggestedProvider =
    props.mode === "create"
      ? suggestedMicrosoftEntryForError(errorCode)
      : null;

  const isBusy = phase === "launchingBrowser" || phase === "verifying";

  return (
    <SettingsGroup
      title={
        props.mode === "reauthorize"
          ? t("accounts:oauthReauthSectionTitle", {
              defaultValue: "Microsoft Authorization",
            })
          : t("accounts:oauthSignInSectionTitle", {
              defaultValue: "Microsoft Sign-In",
            })
      }
      cardPadding={14}
    >
      {phase === "verified" && verifiedEmail ? (
        <View style={styles.verifiedRow}>
          <Ionicons
            name="checkmark-circle"
            size={22}
            color={palette.offlineGreen}
          />
          <View style={styles.flex1}>
            <Text style={[styles.verifiedTitle, { color: palette.text }]}>
              {t("accounts:oauthVerifiedTitle", {
                defaultValue: "Signed in",
              })}
            </Text>
            <Text
              selectable
              style={[styles.verifiedEmail, { color: palette.textMuted }]}
              numberOfLines={1}
            >
              {verifiedEmail}
            </Text>
          </View>
          <GlassButton
            compact
            onPress={handleCancelOrReset}
            label={t("accounts:oauthChangeAccount", {
              defaultValue: "Change",
            })}
            accessibilityLabel={t("accounts:oauthChangeAccount", {
              defaultValue: "Change",
            })}
          />
        </View>
      ) : phase === "needsMailbox" || phase === "confirmingMailbox" ? (
        <View style={styles.block}>
          <Text style={[styles.sectionCopy, { color: palette.textMuted }]}>
            {t("accounts:oauthNeedsMailboxPrompt", {
              defaultValue:
                "Sign-in succeeded, but Microsoft did not return a confirmed mailbox address. Enter your mailbox address below to verify access without signing in again.",
            })}
          </Text>
          <View
            style={[
              styles.inlineFieldWrap,
              { backgroundColor: palette.surfaceMuted },
            ]}
          >
            <FormTextFieldRow
              label={t("accounts:emailAddress", { defaultValue: "Email" })}
              value={mailboxInput}
              onChangeText={setMailboxInput}
              placeholder={
                props.providerId === "microsoft-work"
                  ? "you@company.com"
                  : "you@outlook.com"
              }
              keyboardType="email-address"
            />
          </View>
          <View style={styles.actionRow}>
            <GlassButton
              disabled={phase === "confirmingMailbox"}
              onPress={handleCancelOrReset}
              label={t("common:cancel", { defaultValue: "Cancel" })}
              accessibilityLabel={t("common:cancel", {
                defaultValue: "Cancel",
              })}
              style={styles.flex1}
            />
            <GlassButton
              variant="primary"
              disabled={phase === "confirmingMailbox"}
              onPress={() => void handleConfirmMailbox()}
              label={
                phase === "confirmingMailbox"
                  ? t("accounts:oauthVerifying", {
                      defaultValue: "Verifying…",
                    })
                  : t("accounts:oauthConfirmMailboxBtn", {
                      defaultValue: "Verify mailbox",
                    })
              }
              accessibilityLabel={t("accounts:oauthConfirmMailboxBtn", {
                defaultValue: "Verify mailbox",
              })}
              icon={
                phase === "confirmingMailbox" ? (
                  <ActivityIndicator
                    size="small"
                    color={palette.primaryText}
                  />
                ) : undefined
              }
              style={styles.flexPrimary}
            />
          </View>
        </View>
      ) : phase === "deviceWaiting" ? (
        <View style={styles.block}>
          {!devicePrompt ? (
            <View style={styles.loadingRow}>
              <ActivityIndicator size="small" color={palette.primary} />
              <Text
                style={[
                  styles.sectionCopy,
                  styles.flex1,
                  { color: palette.textMuted },
                ]}
              >
                {t("accounts:oauthRequestingDeviceCode", {
                  defaultValue: "Requesting device authorization code…",
                })}
              </Text>
              <GlassButton
                compact
                variant="ghost"
                onPress={handleCancelOrReset}
                label={t("common:cancel", { defaultValue: "Cancel" })}
                accessibilityLabel={t("common:cancel", {
                  defaultValue: "Cancel",
                })}
              />
            </View>
          ) : (
            <>
              <Text style={[styles.sectionCopy, { color: palette.textMuted }]}>
                {t("accounts:oauthDeviceInstructions", {
                  url: devicePrompt.verificationUri,
                  defaultValue: `Copy the code below, open ${devicePrompt.verificationUri} in your browser, and complete Microsoft sign-in.`,
                })}
              </Text>
              <View
                style={[
                  styles.codeBox,
                  {
                    backgroundColor: palette.surfaceMuted,
                    borderColor: palette.border,
                  },
                ]}
              >
                <Text
                  selectable
                  style={[styles.userCodeText, { color: palette.text }]}
                >
                  {devicePrompt.userCode}
                </Text>
              </View>
              <View style={styles.actionRow}>
                <GlassButton
                  onPress={() => {
                    mobileClient.copyToClipboard(devicePrompt.userCode);
                    showToast(
                      t("accounts:oauthCodeCopied", {
                        defaultValue: "Authorization code copied",
                      }),
                    );
                  }}
                  label={t("accounts:oauthCopyCode", {
                    defaultValue: "Copy code",
                  })}
                  accessibilityLabel={t("accounts:oauthCopyCode", {
                    defaultValue: "Copy code",
                  })}
                  style={styles.flex1}
                />
                <GlassButton
                  variant="primary"
                  onPress={() => {
                    const target =
                      devicePrompt.verificationUriComplete ||
                      devicePrompt.verificationUri;
                    void mobileClient.openExternalUrl(target).then((opened) => {
                      if (!opened) {
                        mobileClient.copyToClipboard(target);
                        showToast(
                          t("settings:mobile.aboutLinkCopied", {
                            defaultValue: "Link copied to clipboard",
                          }),
                        );
                      }
                    });
                  }}
                  label={t("accounts:oauthOpenVerifyPage", {
                    defaultValue: "Open page",
                  })}
                  accessibilityLabel={t("accounts:oauthOpenVerifyPage", {
                    defaultValue: "Open page",
                  })}
                  style={styles.flexPrimary}
                />
              </View>
              <View style={styles.pollingRow}>
                <ActivityIndicator size="small" color={palette.primary} />
                <Text
                  style={[styles.pollingText, { color: palette.textSubtle }]}
                >
                  {t("accounts:oauthWaitingForApproval", {
                    defaultValue: "Waiting for authorization to complete…",
                  })}
                </Text>
                <GlassButton
                  compact
                  variant="ghost"
                  onPress={handleCancelOrReset}
                  label={t("common:cancel", { defaultValue: "Cancel" })}
                  accessibilityLabel={t("common:cancel", {
                    defaultValue: "Cancel",
                  })}
                />
              </View>
            </>
          )}
        </View>
      ) : (
        <View style={styles.block}>
          <GlassButton
            variant="primary"
            disabled={isBusy}
            onPress={() => void handleBrowserSignIn()}
            label={
              phase === "launchingBrowser"
                ? t("accounts:oauthOpeningBrowser", {
                    defaultValue: "Opening Microsoft…",
                  })
                : phase === "verifying"
                  ? t("accounts:oauthVerifying", {
                      defaultValue: "Verifying…",
                    })
                  : props.mode === "reauthorize"
                    ? t("accounts:oauthReauthorizeButton", {
                        defaultValue: "Sign in again with Microsoft",
                      })
                    : t("accounts:oauthSignInButton", {
                        defaultValue: "Sign in with Microsoft",
                      })
            }
            accessibilityLabel={
              props.mode === "reauthorize"
                ? t("accounts:oauthReauthorizeButton", {
                    defaultValue: "Sign in again with Microsoft",
                  })
                : t("accounts:oauthSignInButton", {
                    defaultValue: "Sign in with Microsoft",
                  })
            }
            icon={
              isBusy ? (
                <ActivityIndicator size="small" color={palette.primaryText} />
              ) : undefined
            }
          />
          <GlassButton
            disabled={isBusy}
            onPress={() => void handleDeviceCodeSignIn()}
            label={t("accounts:oauthDeviceFallbackButton", {
              defaultValue: "Use device code",
            })}
            accessibilityLabel={t("accounts:oauthDeviceFallbackButton", {
              defaultValue: "Use device code",
            })}
          />
          <Text style={[styles.hintText, { color: palette.textSubtle }]}>
            {t("accounts:oauthDeviceFallbackHint", {
              defaultValue:
                "Device code lets you complete sign-in in any browser if the system sign-in sheet is unavailable.",
            })}
          </Text>
        </View>
      )}

      {errorText ? (
        <View
          style={[
            styles.errorBox,
            { backgroundColor: palette.destructiveBg },
          ]}
        >
          <View style={styles.errorHeaderRow}>
            <Ionicons
              name="alert-circle-outline"
              size={18}
              color={palette.destructive}
            />
            <Text
              selectable
              style={[styles.errorText, { color: palette.destructive }]}
            >
              {errorText}
            </Text>
          </View>
          {suggestedProvider && props.mode === "create" ? (
            <GlassButton
              compact
              onPress={() => props.onSwitchProvider(suggestedProvider)}
              label={
                suggestedProvider === "microsoft-personal"
                  ? t("accounts:oauthSwitchToOutlook", {
                      defaultValue: "Switch to Outlook",
                    })
                  : t("accounts:oauthSwitchToM365", {
                      defaultValue: "Switch to Microsoft 365",
                    })
              }
              accessibilityLabel={
                suggestedProvider === "microsoft-personal"
                  ? t("accounts:oauthSwitchToOutlook", {
                      defaultValue: "Switch to Outlook",
                    })
                  : t("accounts:oauthSwitchToM365", {
                      defaultValue: "Switch to Microsoft 365",
                    })
              }
              style={styles.switchBtn}
            />
          ) : null}
        </View>
      ) : null}
    </SettingsGroup>
  );
}

const styles = StyleSheet.create({
  block: {
    gap: 10,
  },
  flex1: {
    flex: 1,
    minWidth: 0,
  },
  flexPrimary: {
    flex: 1.25,
    minWidth: 0,
  },
  sectionCopy: {
    fontSize: 13.5,
    lineHeight: 20,
  },
  hintText: {
    fontSize: 12,
    lineHeight: 17,
    textAlign: "center",
    paddingHorizontal: 6,
  },
  actionRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  loadingRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingVertical: 8,
  },
  codeBox: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 14,
    paddingVertical: 14,
    paddingHorizontal: 16,
    alignItems: "center",
    justifyContent: "center",
    elevation: 0,
  },
  userCodeText: {
    fontSize: 24,
    fontWeight: "700",
    letterSpacing: 3,
    fontVariant: ["tabular-nums"],
  },
  pollingRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    paddingTop: 2,
  },
  pollingText: {
    flex: 1,
    fontSize: 12.5,
    lineHeight: 17,
  },
  inlineFieldWrap: {
    borderRadius: 12,
    overflow: "hidden",
    elevation: 0,
  },
  verifiedRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  verifiedTitle: {
    fontSize: 14.5,
    fontWeight: "600",
  },
  verifiedEmail: {
    fontSize: 13.5,
    marginTop: 1,
  },
  errorBox: {
    marginTop: 10,
    paddingHorizontal: 12,
    paddingVertical: 10,
    borderRadius: 12,
    gap: 8,
    elevation: 0,
  },
  errorHeaderRow: {
    flexDirection: "row",
    alignItems: "flex-start",
    gap: 8,
  },
  errorText: {
    flex: 1,
    fontSize: 13,
    lineHeight: 18.5,
    fontWeight: "500",
  },
  switchBtn: {
    alignSelf: "flex-start",
  },
});
