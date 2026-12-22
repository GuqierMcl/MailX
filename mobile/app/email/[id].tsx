import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  ActivityIndicator,
  Alert,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Stack, useLocalSearchParams, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  AttachmentSummary,
  Folder,
  MailAddress,
} from "@mailx/generated/accounts";

import { FailureBoundary } from "@/components/FailureBoundary";
import { GlassButton, GlassPillGroup } from "@/components/glass/GlassPrimitives";
import { MoveFolderModal } from "@/features/mail/MoveFolderModal";
import { OtpBanner } from "@/features/mail/OtpBanner";
import { UndoToast } from "@/features/mail/UndoToast";
import { formatBytes } from "@/lib/date-groups";
import { formatMobileError } from "@/lib/errors";
import {
  bodyOriginPrefixForPlatform,
  MailxApiError,
  mobileClient,
  type PreparedMobileBody,
} from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";
import { MailxBodyView } from "../../modules/mailx-core-bridge";

function formatAddress(addr: MailAddress): string {
  return addr.name?.trim() ? `${addr.name.trim()} <${addr.address}>` : addr.address;
}

export default function EmailReaderScreen() {
  const { id: rawId } = useLocalSearchParams<{ id: string }>();
  const initialId = rawId ? decodeURIComponent(rawId) : "";
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t, i18n } = useTranslation();
  const { palette, mailBodyDark } = useMailxTheme();
  const { settings, showToast } = useMailxApp();
  const queryClient = useQueryClient();

  const [activeEmailId, setActiveEmailId] = useState(initialId);
  const [loadRemoteImages, setLoadRemoteImages] = useState(false);
  const [prepared, setPrepared] = useState<PreparedMobileBody | null>(null);
  const [bodyBusy, setBodyBusy] = useState(false);
  const [bodyError, setBodyError] = useState<string | null>(null);
  const [attachmentBusyId, setAttachmentBusyId] = useState<string | null>(null);
  const [moreModalVisible, setMoreModalVisible] = useState(false);
  const [moveModalVisible, setMoveModalVisible] = useState(false);

  const activeTokenRef = useRef<string | null>(null);

  useEffect(() => {
    setActiveEmailId(initialId);
  }, [initialId]);

  const detailQuery = useQuery({
    queryKey: ["emailDetail", activeEmailId],
    queryFn: () => mobileClient.emailGet(activeEmailId),
    enabled: Boolean(activeEmailId),
  });

  const conversationQuery = useQuery({
    queryKey: ["conversation", activeEmailId],
    queryFn: () => mobileClient.mailConversation(activeEmailId),
    enabled: Boolean(activeEmailId),
  });

  const detail = detailQuery.data ?? null;
  const summary = detail?.summary ?? null;

  // Auto-mark read when opening an unread message
  useEffect(() => {
    if (!summary || summary.isRead || summary.localOnly) return;
    void mobileClient
      .emailSetFlag(summary.id, "read", true)
      .then(() => {
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        void queryClient.invalidateQueries({ queryKey: ["folders"] });
        void queryClient.invalidateQueries({
          queryKey: ["emailDetail", summary.id],
        });
      })
      .catch(() => undefined);
  }, [summary?.id, summary?.isRead, summary?.localOnly, queryClient]);

  // Fetch body if needed and prepare isolated mailx-body:// document token
  useEffect(() => {
    if (!activeEmailId) return;
    let cancelled = false;

    const releasePrevious = () => {
      if (activeTokenRef.current) {
        const old = activeTokenRef.current;
        activeTokenRef.current = null;
        void mobileClient.emailReleaseBody(old).catch(() => undefined);
      }
    };

    const run = async () => {
      setBodyBusy(true);
      setBodyError(null);
      releasePrevious();

      try {
        let current = await mobileClient.emailGet(activeEmailId);
        if (current.summary.bodyState !== "ready") {
          current = await mobileClient.emailFetchBody(activeEmailId);
          queryClient.setQueryData(["emailDetail", activeEmailId], current);
        }
        if (cancelled) return;

        const prep = await mobileClient.emailPrepareBody({
          emailId: activeEmailId,
          loadRemoteImages,
          originPrefix: bodyOriginPrefixForPlatform(Platform.OS),
          darkMode: mailBodyDark,
        });
        if (cancelled) {
          void mobileClient.emailReleaseBody(prep.token).catch(() => undefined);
          return;
        }
        activeTokenRef.current = prep.token;
        setPrepared(prep);
      } catch (error: unknown) {
        if (!cancelled) {
          setBodyError(formatMobileError(error, t));
        }
      } finally {
        if (!cancelled) {
          setBodyBusy(false);
        }
      }
    };

    void run();

    return () => {
      cancelled = true;
      releasePrevious();
    };
  }, [activeEmailId, loadRemoteImages, mailBodyDark, queryClient, t]);

  const invalidateAll = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: ["emails"] });
    void queryClient.invalidateQueries({ queryKey: ["folders"] });
    void queryClient.invalidateQueries({
      queryKey: ["emailDetail", activeEmailId],
    });
  }, [queryClient, activeEmailId]);

  const handleToggleFlag = async (flag: "read" | "starred") => {
    if (!summary) return;
    try {
      const nextValue = flag === "read" ? !summary.isRead : !summary.isStarred;
      await mobileClient.emailSetFlag(summary.id, flag, nextValue);
      invalidateAll();
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleArchive = async () => {
    if (!summary) return;
    try {
      const outcome = summary.archived
        ? await mobileClient.emailUnarchive([summary.id])
        : await mobileClient.emailArchive([summary.id]);
      invalidateAll();
      showToast(
        summary.archived
          ? t("mail:movedToInbox", { defaultValue: "Moved to Inbox" })
          : t("mail:archivedSuccess", { defaultValue: "Archived" }),
        outcome.undoToken
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoArchive(outcome.undoToken!);
                invalidateAll();
              },
            }
          : undefined,
      );
      router.back();
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleDelete = async (confirmedPermanent = false) => {
    if (!summary) return;
    try {
      const res = await mobileClient.emailDelete([summary.id], {
        confirmedPermanent,
      });
      invalidateAll();
      showToast(
        res.permanent
          ? t("mail:deletedPermanently", { defaultValue: "Deleted permanently" })
          : t("mail:movedToTrash", { defaultValue: "Moved to Trash" }),
        res.permanent
          ? undefined
          : {
              onUndo: async () => {
                await mobileClient.emailUndoDelete(res.batchId);
                invalidateAll();
              },
            },
      );
      router.back();
    } catch (error: unknown) {
      if (
        error instanceof MailxApiError &&
        error.code === "confirmationRequired"
      ) {
        Alert.alert(
          t("mail:permanentDeleteTitle", {
            defaultValue: "Delete permanently?",
          }),
          t("mail:permanentDeleteMessage", {
            defaultValue: "This message cannot be recovered after permanent deletion.",
          }),
          [
            {
              text: t("common:cancel", { defaultValue: "Cancel" }),
              style: "cancel",
            },
            {
              text: t("mail:actions.delete", { defaultValue: "Delete" }),
              style: "destructive",
              onPress: () => void handleDelete(true),
            },
          ],
        );
        return;
      }
      showToast(formatMobileError(error, t));
    }
  };

  const handleMove = async (target: Folder) => {
    setMoveModalVisible(false);
    if (!summary) return;
    try {
      const moved = await mobileClient.emailMove([summary.id], target.id);
      invalidateAll();
      showToast(
        t("mail:movedToFolder", {
          folder: target.name,
          defaultValue: `Moved to ${target.name}`,
        }),
        moved.undoable
          ? {
              onUndo: async () => {
                await mobileClient.emailUndoMove(moved.batchId);
                invalidateAll();
              },
            }
          : undefined,
      );
      router.back();
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleLinkPress = async (emailId: string, token: string, index: number) => {
    try {
      const { url } = await mobileClient.emailResolveLink(emailId, token, index);
      Alert.alert(
        t("mail:openExternalLinkTitle", { defaultValue: "Open link?" }),
        url,
        [
          {
            text: t("common:cancel", { defaultValue: "Cancel" }),
            style: "cancel",
          },
          {
            text: t("common:copy", { defaultValue: "Copy" }),
            onPress: () => {
              mobileClient.copyToClipboard(url);
              showToast(t("common:copied", { defaultValue: "Copied" }));
            },
          },
          {
            text: t("common:open", { defaultValue: "Open" }),
            onPress: () => void mobileClient.openExternalUrl(url),
          },
        ],
      );
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  };

  const handleAttachment = async (
    att: AttachmentSummary,
    mode: "preview" | "share",
  ) => {
    if (!summary || attachmentBusyId) return;
    setAttachmentBusyId(att.id);
    try {
      const exported = await mobileClient.attachmentExportToCache(
        summary.id,
        att.id,
      );
      const ok =
        mode === "preview"
          ? await mobileClient.previewFile(exported.path)
          : await mobileClient.shareFile(exported.path);
      if (!ok) {
        showToast(
          t("mail:attachmentOpenFailed", {
            defaultValue: "Unable to open attachment",
          }),
        );
      }
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    } finally {
      setAttachmentBusyId(null);
    }
  };

  const visibleAttachments = (detail?.attachments ?? []).filter(
    (att) => !att.isInline,
  );
  const remotePolicy = settings?.settings.security.remoteImages ?? "ask";
  const showRemoteBanner =
    remotePolicy === "ask" &&
    !loadRemoteImages &&
    (detail?.body?.remoteImagesBlocked ?? 0) > 0;

  const threadMessages = conversationQuery.data?.messages ?? [];

  return (
    <View style={[styles.container, { backgroundColor: palette.surface }]}>
      <Stack.Screen
        options={{
          title: "",
          headerStyle: { backgroundColor: palette.surface },
          headerTintColor: palette.text,
        }}
      />

      {/* Compact email header */}
      {summary ? (
        <View style={styles.headerBlock}>
          <Text style={[styles.subject, { color: palette.text }]}>
            {summary.subject?.trim() ||
              t("mail:noSubject", { defaultValue: "(No subject)" })}
          </Text>
          <View style={styles.metaRow}>
            <Text
              style={[styles.sender, { color: palette.text }]}
              numberOfLines={1}
            >
              {formatAddress(summary.from)}
            </Text>
            <Text style={[styles.dateText, { color: palette.textSubtle }]}>
              {new Date(summary.receivedAt).toLocaleString(
                i18n.language.startsWith("zh") ? "zh-CN" : "en-US",
                {
                  month: "short",
                  day: "numeric",
                  hour: "2-digit",
                  minute: "2-digit",
                  hour12: false,
                },
              )}
            </Text>
          </View>
          {detail && detail.to.length > 0 ? (
            <Text
              style={[styles.recipients, { color: palette.textMuted }]}
              numberOfLines={1}
            >
              {t("mail:to", { defaultValue: "To" })}:{" "}
              {detail.to.map((r) => r.name || r.address).join(", ")}
            </Text>
          ) : null}
        </View>
      ) : null}

      {/* Conversation thread switcher (reading-first isolated) */}
      <FailureBoundary area="threadSwitcher">
        {threadMessages.length > 1 ? (
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={styles.threadStrip}
            style={styles.threadStripWrap}
          >
            {threadMessages.map((msg, idx) => {
              const active = msg.id === activeEmailId;
              return (
                <Pressable
                  key={msg.id}
                  onPress={() => {
                    setLoadRemoteImages(false);
                    setActiveEmailId(msg.id);
                  }}
                  style={[
                    styles.threadChip,
                    {
                      backgroundColor: active
                        ? palette.selectionBg
                        : palette.surfaceMuted,
                      borderColor: active
                        ? palette.selectionBorder
                        : palette.border,
                    },
                  ]}
                >
                  <Text
                    style={[
                      styles.threadChipText,
                      { color: active ? palette.primary : palette.textMuted },
                    ]}
                    numberOfLines={1}
                  >
                    #{idx + 1} {msg.from.name || msg.from.address}
                  </Text>
                </Pressable>
              );
            })}
          </ScrollView>
        ) : null}
      </FailureBoundary>

      {/* Verification code banner (reading-first isolated) */}
      {summary ? (
        <FailureBoundary area="otpBanner">
          <OtpBanner
            emailId={summary.id}
            onEmailTrashed={() => router.back()}
          />
        </FailureBoundary>
      ) : null}

      {/* Remote images gated prompt */}
      {showRemoteBanner ? (
        <View
          style={[
            styles.infoBanner,
            { backgroundColor: palette.surfaceMuted },
          ]}
        >
          <Text style={[styles.infoText, { color: palette.textMuted }]}>
            {t("mail:remoteImagesBlocked", {
              defaultValue: "Remote images are blocked to protect your privacy.",
            })}
          </Text>
          <GlassButton
            compact
            active
            onPress={() => setLoadRemoteImages(true)}
            label={t("mail:loadRemoteImages", { defaultValue: "Load" })}
            accessibilityLabel={t("mail:loadRemoteImages", {
              defaultValue: "Load remote images",
            })}
          />
        </View>
      ) : null}

      {/* Attachments strip */}
      {visibleAttachments.length > 0 ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={styles.attachmentsStrip}
          style={styles.attachmentsWrap}
        >
          {visibleAttachments.map((att) => {
            const busy = attachmentBusyId === att.id;
            return (
              <View
                key={att.id}
                style={[
                  styles.attachmentChip,
                  {
                    backgroundColor: palette.surfaceMuted,
                    borderColor: palette.border,
                  },
                ]}
              >
                <Pressable
                  onPress={() => void handleAttachment(att, "preview")}
                  style={styles.attachmentMain}
                >
                  {busy ? (
                    <ActivityIndicator size="small" color={palette.primary} />
                  ) : (
                    <Ionicons
                      name="document-attach-outline"
                      size={16}
                      color={palette.primary}
                    />
                  )}
                  <View style={styles.attachmentTextWrap}>
                    <Text
                      style={[styles.attachmentName, { color: palette.text }]}
                      numberOfLines={1}
                    >
                      {att.filename}
                    </Text>
                    <Text
                      style={[
                        styles.attachmentSize,
                        { color: palette.textSubtle },
                      ]}
                    >
                      {formatBytes(att.size)}
                    </Text>
                  </View>
                </Pressable>
                <Pressable
                  onPress={() => void handleAttachment(att, "share")}
                  hitSlop={8}
                  accessibilityLabel={t("common:share", {
                    defaultValue: "Share",
                  })}
                >
                  <Ionicons
                    name="share-outline"
                    size={16}
                    color={palette.textMuted}
                  />
                </Pressable>
              </View>
            );
          })}
        </ScrollView>
      ) : null}

      {/* Isolated WKWebView body */}
      <View style={styles.bodyContainer}>
        {bodyBusy && !prepared ? (
          <View style={styles.centered}>
            <ActivityIndicator color={palette.primary} />
          </View>
        ) : bodyError ? (
          <View style={[styles.centered, { paddingHorizontal: 28 }]}>
            <Text style={[styles.errorText, { color: palette.textMuted }]}>
              {bodyError}
            </Text>
            <GlassButton
              compact
              active
              onPress={() => {
                setBodyError(null);
                setActiveEmailId((id) => id);
              }}
              label={t("common:retry", { defaultValue: "Retry" })}
              accessibilityLabel={t("common:retry", { defaultValue: "Retry" })}
            />
          </View>
        ) : (
          <MailxBodyView
            style={styles.webView}
            bodyUrl={prepared?.bodyUrl ?? null}
            darkMode={mailBodyDark}
            bottomInset={insets.bottom + 88}
            onLinkPress={(ev) => {
              const { emailId, token, index } = ev.nativeEvent;
              void handleLinkPress(emailId, token, index);
            }}
            onBodyError={(ev) => {
              setBodyError(ev.nativeEvent.message);
            }}
          />
        )}
      </View>

      {/* Floating Liquid Glass bottom action dock (5 ergonomic actions) */}
      {summary ? (
        <View
          pointerEvents="box-none"
          style={[
            styles.floatingDock,
            { bottom: Math.max(insets.bottom, 12) + 8 },
          ]}
        >
          <GlassPillGroup spacing={10}>
            <GlassButton
              disabled={bodyBusy}
              onPress={() =>
                router.push({
                  pathname: "/compose",
                  params: { mode: "reply", emailId: summary.id },
                })
              }
              accessibilityLabel={t("mail:actions.reply", {
                defaultValue: "Reply",
              })}
              icon={
                <Ionicons
                  name="arrow-undo-outline"
                  size={20}
                  color={palette.primary}
                />
              }
            />
            <GlassButton
              disabled={bodyBusy}
              onPress={() =>
                router.push({
                  pathname: "/compose",
                  params: { mode: "forward", emailId: summary.id },
                })
              }
              accessibilityLabel={t("mail:actions.forward", {
                defaultValue: "Forward",
              })}
              icon={
                <Ionicons
                  name="arrow-redo-outline"
                  size={20}
                  color={palette.text}
                />
              }
            />
            <GlassButton
              onPress={() => void handleArchive()}
              accessibilityLabel={
                summary.archived
                  ? t("mail:actions.unarchive", { defaultValue: "Unarchive" })
                  : t("mail:actions.archive", { defaultValue: "Archive" })
              }
              icon={
                <Ionicons
                  name="archive-outline"
                  size={20}
                  color={palette.archiveTeal}
                />
              }
            />
            <GlassButton
              destructive
              onPress={() => void handleDelete(false)}
              accessibilityLabel={t("mail:actions.delete", {
                defaultValue: "Delete",
              })}
              icon={
                <Ionicons
                  name="trash-outline"
                  size={20}
                  color={palette.destructive}
                />
              }
            />
            <GlassButton
              onPress={() => setMoreModalVisible(true)}
              accessibilityLabel={t("mail:actions.more", {
                defaultValue: "More actions",
              })}
              icon={
                <Ionicons
                  name="ellipsis-horizontal"
                  size={20}
                  color={palette.text}
                />
              }
            />
          </GlassPillGroup>
        </View>
      ) : null}

      <UndoToast bottomOffset={76} />

      {/* Secondary More Actions Sheet (Reply All, Move, Star, Unread) */}
      <Modal
        visible={moreModalVisible}
        transparent
        animationType="slide"
        onRequestClose={() => setMoreModalVisible(false)}
      >
        <Pressable
          style={styles.moreScrim}
          onPress={() => setMoreModalVisible(false)}
        >
          <Pressable
            style={[
              styles.moreSheet,
              {
                backgroundColor: palette.surface,
                paddingBottom: Math.max(insets.bottom, 16) + 8,
              },
            ]}
            onPress={() => undefined}
          >
            {summary ? (
              <>
                <Pressable
                  disabled={bodyBusy}
                  onPress={() => {
                    setMoreModalVisible(false);
                    router.push({
                      pathname: "/compose",
                      params: { mode: "replyAll", emailId: summary.id },
                    });
                  }}
                  style={[styles.moreRow, bodyBusy ? { opacity: 0.45 } : undefined]}
                >
                  <Ionicons
                    name="people-outline"
                    size={20}
                    color={palette.primary}
                  />
                  <Text style={[styles.moreLabel, { color: palette.text }]}>
                    {t("mail:actions.replyAll", { defaultValue: "Reply All" })}
                  </Text>
                </Pressable>

                <Pressable
                  onPress={() => {
                    setMoreModalVisible(false);
                    setMoveModalVisible(true);
                  }}
                  style={styles.moreRow}
                >
                  <Ionicons
                    name="folder-outline"
                    size={20}
                    color={palette.moveIndigo}
                  />
                  <Text style={[styles.moreLabel, { color: palette.text }]}>
                    {t("mail:actions.moveToFolder", {
                      defaultValue: "Move to folder",
                    })}
                  </Text>
                </Pressable>

                <Pressable
                  onPress={() => {
                    setMoreModalVisible(false);
                    void handleToggleFlag("starred");
                  }}
                  style={styles.moreRow}
                >
                  <Ionicons
                    name={summary.isStarred ? "star" : "star-outline"}
                    size={20}
                    color={
                      summary.isStarred ? palette.starAmber : palette.textMuted
                    }
                  />
                  <Text style={[styles.moreLabel, { color: palette.text }]}>
                    {summary.isStarred
                      ? t("mail:actions.unstar", { defaultValue: "Unstar" })
                      : t("mail:actions.star", { defaultValue: "Star" })}
                  </Text>
                </Pressable>

                <Pressable
                  onPress={() => {
                    setMoreModalVisible(false);
                    void handleToggleFlag("read");
                  }}
                  style={styles.moreRow}
                >
                  <Ionicons
                    name={
                      summary.isRead
                        ? "mail-unread-outline"
                        : "mail-open-outline"
                    }
                    size={20}
                    color={palette.textMuted}
                  />
                  <Text style={[styles.moreLabel, { color: palette.text }]}>
                    {summary.isRead
                      ? t("mail:actions.markUnread", {
                          defaultValue: "Mark unread",
                        })
                      : t("mail:actions.markRead", {
                          defaultValue: "Mark read",
                        })}
                  </Text>
                </Pressable>
              </>
            ) : null}
          </Pressable>
        </Pressable>
      </Modal>

      <MoveFolderModal
        visible={moveModalVisible}
        accountId={summary?.accountId ?? null}
        excludeFolderId={summary?.folderId ?? null}
        onSelectFolder={(folder) => void handleMove(folder)}
        onClose={() => setMoveModalVisible(false)}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  centered: {
    flex: 1,
    alignItems: "center",
    justifyContent: "center",
    gap: 12,
  },
  headerBlock: {
    paddingHorizontal: 16,
    paddingTop: 6,
    paddingBottom: 10,
    gap: 4,
  },
  subject: {
    fontSize: 20,
    fontWeight: "700",
    lineHeight: 26,
  },
  metaRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 8,
  },
  sender: {
    flex: 1,
    fontSize: 14,
    fontWeight: "600",
  },
  dateText: {
    fontSize: 12,
  },
  recipients: {
    fontSize: 12,
  },
  threadStripWrap: {
    flexGrow: 0,
    marginBottom: 8,
  },
  threadStrip: {
    paddingHorizontal: 16,
    gap: 8,
  },
  threadChip: {
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    maxWidth: 180,
  },
  threadChipText: {
    fontSize: 12,
    fontWeight: "600",
  },
  infoBanner: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    gap: 10,
    marginHorizontal: 14,
    marginBottom: 8,
    paddingHorizontal: 12,
    paddingVertical: 8,
    borderRadius: 12,
  },
  infoText: {
    flex: 1,
    fontSize: 12,
  },
  attachmentsWrap: {
    flexGrow: 0,
    marginBottom: 8,
  },
  attachmentsStrip: {
    paddingHorizontal: 14,
    gap: 8,
  },
  attachmentChip: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingHorizontal: 10,
    paddingVertical: 7,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    maxWidth: 230,
  },
  attachmentMain: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    flexShrink: 1,
  },
  attachmentTextWrap: {
    flexShrink: 1,
  },
  attachmentName: {
    fontSize: 12,
    fontWeight: "600",
  },
  attachmentSize: {
    fontSize: 11,
  },
  bodyContainer: {
    flex: 1,
  },
  webView: {
    flex: 1,
  },
  errorText: {
    fontSize: 14,
    textAlign: "center",
  },
  floatingDock: {
    position: "absolute",
    left: 0,
    right: 0,
    alignItems: "center",
    zIndex: 40,
  },
  moreScrim: {
    flex: 1,
    backgroundColor: "rgba(0, 0, 0, 0.36)",
    justifyContent: "flex-end",
  },
  moreSheet: {
    borderTopLeftRadius: 20,
    borderTopRightRadius: 20,
    paddingTop: 12,
    paddingHorizontal: 14,
  },
  moreRow: {
    flexDirection: "row",
    alignItems: "center",
    gap: 14,
    paddingHorizontal: 10,
    paddingVertical: 14,
    borderRadius: 12,
  },
  moreLabel: {
    fontSize: 15,
    fontWeight: "600",
  },
});
