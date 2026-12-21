import React, {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  ActivityIndicator,
  Alert,
  BackHandler,
  Keyboard,
  KeyboardAvoidingView,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import * as DocumentPicker from "expo-document-picker";
import * as Haptics from "expo-haptics";
import * as ImagePicker from "expo-image-picker";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";

import type {
  Draft,
  DraftAttachmentSummary,
  DraftKind,
  MailAddress,
} from "@mailx/generated/accounts";

import { GlassButton } from "@/components/glass/GlassPrimitives";
import { ComposeEditorBoundary } from "@/features/compose/ComposeEditorBoundary";
import { ComposeToolbar } from "@/features/compose/ComposeToolbar";
import {
  EMPTY_EDITOR_FORMATS,
  type ActiveEditorFormats,
  type MailBodyEditorHandle,
} from "@/features/compose/editor-types";
import MailBodyDomEditor from "@/features/compose/MailBodyDomEditor";
import {
  RecipientField,
  type RecipientFieldHandle,
} from "@/features/compose/RecipientField";
import {
  buildSenderOptions,
  canAccountSend,
  extractCurrentSignatureId,
  formatBytes,
  isDraftUntouchedOrBlank,
  isValidEmailAddress,
  mentionsAttachmentWithoutFiles,
  parseRecipientInput,
  recipientsSignatureKey,
  type SenderOption,
} from "@/lib/compose-helpers";
import { formatMobileError } from "@/lib/errors";
import {
  generateUuidV4,
  MailxApiError,
  mobileClient,
  type MobileAttachmentFileInput,
} from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";
import { useMailxTheme } from "@/theme/theme-context";

type ComposeRouteParams = {
  draftId?: string;
  mode?: DraftKind;
  emailId?: string;
  accountId?: string;
  to?: string;
};

export default function ComposeScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { t } = useTranslation();
  const { palette, isDark } = useMailxTheme();
  const queryClient = useQueryClient();
  const { accounts, settings, showToast } = useMailxApp();

  const rawParams = useLocalSearchParams<ComposeRouteParams>();
  const paramDraftId =
    typeof rawParams.draftId === "string" ? rawParams.draftId : undefined;
  const paramMode: DraftKind =
    rawParams.mode === "reply" ||
    rawParams.mode === "replyAll" ||
    rawParams.mode === "forward"
      ? rawParams.mode
      : "new";
  const paramEmailId =
    typeof rawParams.emailId === "string" ? rawParams.emailId : undefined;
  const paramAccountId =
    typeof rawParams.accountId === "string" ? rawParams.accountId : undefined;
  const paramTo = typeof rawParams.to === "string" ? rawParams.to : undefined;

  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [draftId, setDraftId] = useState<string | null>(null);
  const [draftKind, setDraftKind] = useState<DraftKind>(paramMode);
  const [accountId, setAccountId] = useState<string>("");
  const [senderAddress, setSenderAddress] = useState<string | null>(null);
  const [to, setTo] = useState<MailAddress[]>([]);
  const [cc, setCc] = useState<MailAddress[]>([]);
  const [bcc, setBcc] = useState<MailAddress[]>([]);
  const [ccExpanded, setCcExpanded] = useState(false);
  const [subject, setSubject] = useState("");
  const [bodyHtml, setBodyHtml] = useState("<p></p>");
  const [initialEditorHtml, setInitialEditorHtml] = useState("<p></p>");
  const [attachments, setAttachments] = useState<DraftAttachmentSummary[]>([]);
  const [untouchedFingerprint, setUntouchedFingerprint] = useState<string | null>(
    null,
  );
  const [formats, setFormats] =
    useState<ActiveEditorFormats>(EMPTY_EDITOR_FORMATS);

  const [saving, setSaving] = useState(false);
  const [sending, setSending] = useState(false);
  const [attaching, setAttaching] = useState(false);
  const [closing, setClosing] = useState(false);
  const [senderModalOpen, setSenderModalOpen] = useState(false);
  const [keyboardVisible, setKeyboardVisible] = useState(false);
  const [androidKeyboardHeight, setAndroidKeyboardHeight] = useState(0);

  const editorRef = useRef<MailBodyEditorHandle | null>(null);
  const toRef = useRef<RecipientFieldHandle | null>(null);
  const ccRef = useRef<RecipientFieldHandle | null>(null);
  const bccRef = useRef<RecipientFieldHandle | null>(null);
  const subjectRef = useRef<React.ComponentRef<typeof TextInput> | null>(null);

  const initPromiseRef = useRef<{ key: string; promise: Promise<Draft> } | null>(
    null,
  );
  const accountsRef = useRef(accounts);
  accountsRef.current = accounts;
  const defaultAccountIdRef = useRef(
    settings?.settings.compose.defaultAccountId ?? null,
  );
  defaultAccountIdRef.current =
    settings?.settings.compose.defaultAccountId ?? null;
  const tRef = useRef(t);
  tRef.current = t;

  const createdInSessionRef = useRef(!paramDraftId);
  const initialRecipientsKeyRef = useRef<string | undefined>(undefined);
  const revisionRef = useRef<number>(0);
  const editSeqRef = useRef(0);
  const savedSeqRef = useRef(0);
  const hasModifiedRef = useRef(false);
  const senderOrSigModifiedRef = useRef(false);
  const finalizedRef = useRef(false);
  const saveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mutationChainRef = useRef<Promise<unknown>>(Promise.resolve());

  // Always-fresh ref mirror for async flush/close/send operations
  const stateRef = useRef({
    draftId: null as string | null,
    draftKind: paramMode as DraftKind,
    accountId: "",
    senderAddress: null as string | null,
    to: [] as MailAddress[],
    cc: [] as MailAddress[],
    bcc: [] as MailAddress[],
    subject: "",
    bodyHtml: "<p></p>",
    attachments: [] as DraftAttachmentSummary[],
    untouchedFingerprint: null as string | null,
  });

  stateRef.current = {
    draftId,
    draftKind,
    accountId,
    senderAddress,
    to,
    cc,
    bcc,
    subject,
    bodyHtml,
    attachments,
    untouchedFingerprint,
  };

  // Track virtual keyboard visibility (and height on Android edge-to-edge)
  useEffect(() => {
    const showEvent =
      Platform.OS === "ios" ? "keyboardWillShow" : "keyboardDidShow";
    const hideEvent =
      Platform.OS === "ios" ? "keyboardWillHide" : "keyboardDidHide";
    const showSub = Keyboard.addListener(showEvent, (e) => {
      setKeyboardVisible(true);
      if (Platform.OS === "android") {
        setAndroidKeyboardHeight(e.endCoordinates?.height ?? 0);
      }
    });
    const hideSub = Keyboard.addListener(hideEvent, () => {
      setKeyboardVisible(false);
      if (Platform.OS === "android") {
        setAndroidKeyboardHeight(0);
      }
    });
    return () => {
      showSub.remove();
      hideSub.remove();
    };
  }, []);

  const identitiesQuery = useQuery({
    queryKey: ["identities"],
    queryFn: () => mobileClient.identitiesList(),
  });

  const signaturesQuery = useQuery({
    queryKey: ["signatures"],
    queryFn: () => mobileClient.signaturesList(),
  });

  const attachmentPolicyQuery = useQuery({
    queryKey: ["attachmentPolicy", accountId],
    queryFn: () => mobileClient.attachmentPolicy(accountId),
    enabled: Boolean(accountId),
  });

  const senderOptions = useMemo(
    () =>
      buildSenderOptions(accounts, identitiesQuery.data ?? [], {
        accountId,
        senderAddress,
      }),
    [accountId, accounts, identitiesQuery.data, senderAddress],
  );

  const currentSenderOption = useMemo<SenderOption | null>(() => {
    if (senderOptions.length === 0) return null;
    const exact = senderOptions.find(
      (opt) =>
        opt.accountId === accountId &&
        (opt.senderAddress ?? null) === (senderAddress ?? null),
    );
    if (exact) return exact;
    const byAccount = senderOptions.find((opt) => opt.accountId === accountId);
    return byAccount ?? senderOptions[0];
  }, [accountId, senderAddress, senderOptions]);

  const applyDraftFromCore = useCallback((draft: Draft, syncEditor: boolean) => {
    revisionRef.current = draft.revision;
    setDraftId(draft.id);
    setDraftKind(draft.kind);
    setAccountId(draft.accountId);
    setSenderAddress(draft.senderAddress);
    setTo(draft.to);
    setCc(draft.cc);
    setBcc(draft.bcc);
    if (draft.cc.length > 0 || draft.bcc.length > 0) {
      setCcExpanded(true);
    }
    setSubject(draft.subject);
    setBodyHtml(draft.bodyHtml || "<p></p>");
    setAttachments(draft.attachments);
    setUntouchedFingerprint(draft.untouchedFingerprint);
    if (syncEditor) {
      setInitialEditorHtml(draft.bodyHtml || "<p></p>");
      editorRef.current?.replaceHtml(draft.bodyHtml || "<p></p>");
    }
  }, []);

  // Initialize or load draft once per route key (safe under React 19 StrictMode)
  useEffect(() => {
    const routeKey = `${paramDraftId ?? ""}|${paramMode}|${paramEmailId ?? ""}|${paramAccountId ?? ""}|${paramTo ?? ""}`;
    let cancelled = false;
    setLoading(true);
    setLoadError(null);

    if (!initPromiseRef.current || initPromiseRef.current.key !== routeKey) {
      const openDraft = async (): Promise<Draft> => {
        if (paramDraftId) {
          return mobileClient.draftGet(paramDraftId);
        }
        if (
          paramEmailId &&
          (paramMode === "reply" ||
            paramMode === "replyAll" ||
            paramMode === "forward")
        ) {
          return mobileClient.draftCreateFrom({
            emailId: paramEmailId,
            kind: paramMode,
            clientMutationId: generateUuidV4(),
          });
        }
        const sendableAccounts = accountsRef.current.filter(canAccountSend);
        const preferred =
          paramAccountId &&
          sendableAccounts.some((acc) => acc.id === paramAccountId)
            ? paramAccountId
            : defaultAccountIdRef.current &&
                sendableAccounts.some(
                  (acc) => acc.id === defaultAccountIdRef.current,
                )
              ? defaultAccountIdRef.current
              : sendableAccounts[0]?.id ?? null;
        const initialTo = paramTo ? parseRecipientInput(paramTo) : [];
        return mobileClient.draftCreate({
          accountId: preferred,
          to: initialTo,
          cc: [],
          bcc: [],
          subject: "",
          bodyHtml: "",
          clientMutationId: generateUuidV4(),
        });
      };
      initPromiseRef.current = { key: routeKey, promise: openDraft() };
    }

    void initPromiseRef.current.promise
      .then((draft) => {
        if (cancelled) return;
        initialRecipientsKeyRef.current = recipientsSignatureKey(
          draft.to,
          draft.cc,
          draft.bcc,
        );
        applyDraftFromCore(draft, true);
        setLoading(false);
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
      })
      .catch((error: unknown) => {
        if (cancelled) return;
        setLoadError(formatMobileError(error, tRef.current));
        setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [
    applyDraftFromCore,
    paramAccountId,
    paramDraftId,
    paramEmailId,
    paramMode,
    paramTo,
    queryClient,
  ]);

  /**
   * Serializes all draft mutations (`draftUpdate`, `attachmentsAddFiles`,
   * `attachmentRemove`, `draftApplySignature`) so revision numbers never race.
   */
  const enqueueDraftOp = useCallback(
    <T,>(op: () => Promise<T>): Promise<T> => {
      const next = mutationChainRef.current.then(op, op);
      mutationChainRef.current = next.catch(() => undefined);
      return next;
    },
    [],
  );

  const flushSave = useCallback(
    async (overrides?: {
      to?: MailAddress[];
      cc?: MailAddress[];
      bcc?: MailAddress[];
      accountId?: string;
      senderAddress?: string | null;
    }): Promise<Draft | null> => {
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      if (finalizedRef.current) return null;

      return enqueueDraftOp(async () => {
        if (!stateRef.current.draftId || finalizedRef.current) return null;

        setSaving(true);
        let latestUpdated: Draft | null = null;
        let pendingOverrides = overrides;
        try {
          // Loop until every edit typed during an in-flight save has been persisted.
          while (!finalizedRef.current) {
            const snap = stateRef.current;
            if (!snap.draftId) break;
            const seqAtStart = editSeqRef.current;
            const needsSave =
              pendingOverrides !== undefined || seqAtStart > savedSeqRef.current;
            if (!needsSave) break;

            const targetTo = pendingOverrides?.to ?? snap.to;
            const targetCc = pendingOverrides?.cc ?? snap.cc;
            const targetBcc = pendingOverrides?.bcc ?? snap.bcc;
            const targetAccountId = pendingOverrides?.accountId ?? snap.accountId;
            const targetSenderAddress =
              pendingOverrides?.senderAddress !== undefined
                ? pendingOverrides.senderAddress
                : snap.senderAddress;
            pendingOverrides = undefined;

            const runUpdate = async (expectedRevision: number) =>
              mobileClient.draftUpdate({
                id: snap.draftId!,
                expectedRevision,
                accountId: targetAccountId || null,
                senderAddress: targetSenderAddress,
                to: targetTo,
                cc: targetCc,
                bcc: targetBcc,
                subject: snap.subject,
                bodyHtml: snap.bodyHtml,
              });

            let updated: Draft;
            try {
              updated = await runUpdate(revisionRef.current);
            } catch (error: unknown) {
              if (
                error instanceof MailxApiError &&
                error.code === "conflict"
              ) {
                const latest = await mobileClient.draftGet(snap.draftId);
                revisionRef.current = latest.revision;
                updated = await runUpdate(latest.revision);
              } else {
                throw error;
              }
            }
            revisionRef.current = updated.revision;
            savedSeqRef.current = Math.max(savedSeqRef.current, seqAtStart);
            setUntouchedFingerprint(updated.untouchedFingerprint);
            latestUpdated = updated;
          }
          if (latestUpdated) {
            void queryClient.invalidateQueries({ queryKey: ["drafts"] });
          }
          return latestUpdated;
        } finally {
          setSaving(false);
        }
      });
    },
    [enqueueDraftOp, queryClient],
  );

  const scheduleAutoSave = useCallback(() => {
    editSeqRef.current += 1;
    hasModifiedRef.current = true;
    if (saveTimerRef.current) {
      clearTimeout(saveTimerRef.current);
    }
    saveTimerRef.current = setTimeout(() => {
      saveTimerRef.current = null;
      void flushSave().catch(() => undefined);
    }, 600);
  }, [flushSave]);

  useEffect(() => {
    return () => {
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
      }
    };
  }, []);

  const commitAllPendingRecipients = useCallback(() => {
    const nextTo = toRef.current ? toRef.current.commitPending() : stateRef.current.to;
    const nextCc = ccRef.current ? ccRef.current.commitPending() : stateRef.current.cc;
    const nextBcc = bccRef.current ? bccRef.current.commitPending() : stateRef.current.bcc;
    return { nextTo, nextCc, nextBcc };
  }, []);

  const handleClose = useCallback(async () => {
    if (closing || sending) return;
    setClosing(true);
    Keyboard.dismiss();

    try {
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const snap = stateRef.current;
      if (!snap.draftId) {
        router.back();
        return;
      }

      const { nextTo, nextCc, nextBcc } = commitAllPendingRecipients();
      const untouched = isDraftUntouchedOrBlank(
        {
          kind: snap.draftKind,
          subject: snap.subject,
          bodyHtml: snap.bodyHtml,
          to: nextTo,
          cc: nextCc,
          bcc: nextBcc,
          attachments: snap.attachments,
          untouchedFingerprint: snap.untouchedFingerprint,
        },
        initialRecipientsKeyRef.current,
      );

      if (
        createdInSessionRef.current &&
        untouched &&
        !senderOrSigModifiedRef.current
      ) {
        finalizedRef.current = true;
        await enqueueDraftOp(() => mobileClient.draftDelete(snap.draftId!));
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
        router.back();
        return;
      }

      const recipientsChanged =
        nextTo !== snap.to || nextCc !== snap.cc || nextBcc !== snap.bcc;
      const hasUnsavedChanges =
        editSeqRef.current > savedSeqRef.current || recipientsChanged;
      if (hasUnsavedChanges) {
        await flushSave({ to: nextTo, cc: nextCc, bcc: nextBcc });
      }
      if (
        hasModifiedRef.current ||
        hasUnsavedChanges ||
        senderOrSigModifiedRef.current
      ) {
        showToast(
          t("compose:savedToDrafts", { defaultValue: "Saved to Drafts" }),
        );
      }
      router.back();
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
      router.back();
    } finally {
      setClosing(false);
    }
  }, [
    closing,
    commitAllPendingRecipients,
    enqueueDraftOp,
    flushSave,
    queryClient,
    router,
    sending,
    showToast,
    t,
  ]);

  // Intercept Android hardware back so drafts auto-save or clean up cleanly
  useEffect(() => {
    if (Platform.OS !== "android") return;
    const sub = BackHandler.addEventListener("hardwareBackPress", () => {
      void handleClose();
      return true;
    });
    return () => sub.remove();
  }, [handleClose]);

  const handleDiscard = useCallback(() => {
    const snap = stateRef.current;
    if (!snap.draftId || sending || closing) return;

    const executeDiscard = async () => {
      setClosing(true);
      finalizedRef.current = true;
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      try {
        await enqueueDraftOp(() => mobileClient.draftDelete(snap.draftId!));
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
        showToast(t("compose:discarded", { defaultValue: "Draft discarded" }));
        router.back();
      } catch (error: unknown) {
        finalizedRef.current = false;
        showToast(formatMobileError(error, t));
      } finally {
        setClosing(false);
      }
    };

    const committed = commitAllPendingRecipients();
    const untouched = isDraftUntouchedOrBlank(
      {
        kind: snap.draftKind,
        subject: snap.subject,
        bodyHtml: snap.bodyHtml,
        to: committed.nextTo,
        cc: committed.nextCc,
        bcc: committed.nextBcc,
        attachments: snap.attachments,
        untouchedFingerprint: snap.untouchedFingerprint,
      },
      initialRecipientsKeyRef.current,
    );

    if (untouched && !senderOrSigModifiedRef.current) {
      void executeDiscard();
      return;
    }

    Alert.alert(
      t("compose:discardTitle", { defaultValue: "Discard draft?" }),
      t("compose:discardMessage", {
        defaultValue: "This unsent draft will be permanently removed.",
      }),
      [
        {
          text: t("common:cancel", { defaultValue: "Cancel" }),
          style: "cancel",
        },
        {
          text: t("compose:discard", { defaultValue: "Discard" }),
          style: "destructive",
          onPress: () => void executeDiscard(),
        },
      ],
    );
  }, [closing, enqueueDraftOp, queryClient, router, sending, showToast, t]);

  const handleSelectSender = useCallback(
    async (option: SenderOption) => {
      setSenderModalOpen(false);
      if (
        option.accountId === stateRef.current.accountId &&
        (option.senderAddress ?? null) ===
          (stateRef.current.senderAddress ?? null)
      ) {
        return;
      }
      const previousAccountId = stateRef.current.accountId;
      const previousSenderAddress = stateRef.current.senderAddress;
      const previousHtml = stateRef.current.bodyHtml;
      setAccountId(option.accountId);
      setSenderAddress(option.senderAddress);

      try {
        const updated = await flushSave({
          accountId: option.accountId,
          senderAddress: option.senderAddress,
        });
        senderOrSigModifiedRef.current = true;
        if (updated && updated.bodyHtml !== previousHtml) {
          setBodyHtml(updated.bodyHtml || "<p></p>");
          setUntouchedFingerprint(updated.untouchedFingerprint);
          editorRef.current?.replaceHtml(updated.bodyHtml || "<p></p>");
        }
      } catch (error: unknown) {
        setAccountId(previousAccountId);
        setSenderAddress(previousSenderAddress);
        showToast(formatMobileError(error, t));
      }
    },
    [flushSave, showToast, t],
  );

  const handleSelectSignature = useCallback(
    async (signatureId: string | null) => {
      if (!stateRef.current.draftId) return;
      senderOrSigModifiedRef.current = true;
      try {
        if (editSeqRef.current > savedSeqRef.current) {
          await flushSave();
        }
        const updated = await enqueueDraftOp(async () => {
          const id = stateRef.current.draftId!;
          try {
            return await mobileClient.draftApplySignature({
              draftId: id,
              expectedRevision: revisionRef.current,
              signatureId,
            });
          } catch (error: unknown) {
            if (
              error instanceof MailxApiError &&
              error.code === "conflict"
            ) {
              const latest = await mobileClient.draftGet(id);
              revisionRef.current = latest.revision;
              return mobileClient.draftApplySignature({
                draftId: id,
                expectedRevision: latest.revision,
                signatureId,
              });
            }
            throw error;
          }
        });
        revisionRef.current = updated.revision;
        setBodyHtml(updated.bodyHtml || "<p></p>");
        setAttachments(updated.attachments);
        setUntouchedFingerprint(updated.untouchedFingerprint);
        editorRef.current?.replaceHtml(updated.bodyHtml || "<p></p>");
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      }
    },
    [enqueueDraftOp, flushSave, queryClient, showToast, t],
  );

  const attachFilesToDraft = useCallback(
    async (files: MobileAttachmentFileInput[]) => {
      if (!stateRef.current.draftId || files.length === 0) return;
      setAttaching(true);
      try {
        if (editSeqRef.current > savedSeqRef.current) {
          await flushSave();
        }
        const updated = await enqueueDraftOp(async () => {
          const id = stateRef.current.draftId!;
          return mobileClient.attachmentsAddFiles({
            draftId: id,
            expectedRevision: revisionRef.current,
            files,
          });
        });
        hasModifiedRef.current = true;
        revisionRef.current = updated.revision;
        setAttachments(updated.attachments);
        setUntouchedFingerprint(updated.untouchedFingerprint);
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
      } catch (error: unknown) {
        // Reload draft in case some files succeeded before one failed
        if (stateRef.current.draftId) {
          void mobileClient
            .draftGet(stateRef.current.draftId)
            .then((latest) => {
              revisionRef.current = latest.revision;
              setAttachments(latest.attachments);
            })
            .catch(() => undefined);
        }
        showToast(formatMobileError(error, t));
      } finally {
        setAttaching(false);
      }
    },
    [enqueueDraftOp, flushSave, queryClient, showToast, t],
  );

  const handlePickFile = useCallback(async () => {
    try {
      const result = await DocumentPicker.getDocumentAsync({
        multiple: true,
        copyToCacheDirectory: true,
      });
      if (result.canceled || !result.assets?.length) return;
      const files: MobileAttachmentFileInput[] = result.assets
        .filter((asset) => Boolean(asset.uri))
        .map((asset) => ({
          path: asset.uri,
          fileName: asset.name ?? null,
        }));
      await attachFilesToDraft(files);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  }, [attachFilesToDraft, showToast, t]);

  const handlePickPhoto = useCallback(async () => {
    try {
      const perm = await ImagePicker.requestMediaLibraryPermissionsAsync();
      if (!perm.granted) {
        showToast(
          t("compose:photoPermissionDenied", {
            defaultValue:
              "Photo library access was denied. Enable it in system settings.",
          }),
        );
        return;
      }
      const result = await ImagePicker.launchImageLibraryAsync({
        mediaTypes: ["images"],
        allowsMultipleSelection: true,
        quality: 0.9,
      });
      if (result.canceled || !result.assets?.length) return;
      const files: MobileAttachmentFileInput[] = result.assets
        .filter((asset) => Boolean(asset.uri))
        .map((asset) => ({
          path: asset.uri,
          fileName: asset.fileName ?? null,
        }));
      await attachFilesToDraft(files);
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  }, [attachFilesToDraft, showToast, t]);

  const handleRemoveAttachment = useCallback(
    async (attachmentId: string) => {
      if (!stateRef.current.draftId) return;
      try {
        if (editSeqRef.current > savedSeqRef.current) {
          await flushSave();
        }
        const updated = await enqueueDraftOp(async () => {
          const id = stateRef.current.draftId!;
          try {
            return await mobileClient.attachmentRemove({
              draftId: id,
              attachmentId,
              expectedRevision: revisionRef.current,
            });
          } catch (error: unknown) {
            if (
              error instanceof MailxApiError &&
              error.code === "conflict"
            ) {
              const latest = await mobileClient.draftGet(id);
              revisionRef.current = latest.revision;
              return mobileClient.attachmentRemove({
                draftId: id,
                attachmentId,
                expectedRevision: latest.revision,
              });
            }
            throw error;
          }
        });
        revisionRef.current = updated.revision;
        setAttachments(updated.attachments);
        setUntouchedFingerprint(updated.untouchedFingerprint);
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      }
    },
    [enqueueDraftOp, flushSave, queryClient, showToast, t],
  );

  const executeQueueSend = useCallback(
    async (finalRecipients: {
      nextTo: MailAddress[];
      nextCc: MailAddress[];
      nextBcc: MailAddress[];
    }) => {
      if (!stateRef.current.draftId || sending) return;
      setSending(true);
      Keyboard.dismiss();

      try {
        await flushSave({
          to: finalRecipients.nextTo,
          cc: finalRecipients.nextCc,
          bcc: finalRecipients.nextBcc,
        });

        const queued = await enqueueDraftOp(() =>
          mobileClient.outboxQueueSend({
            draftId: stateRef.current.draftId!,
            expectedRevision: revisionRef.current,
            clientMutationId: generateUuidV4(),
          }),
        );

        finalizedRef.current = true;
        if (Platform.OS === "ios") {
          void Haptics.notificationAsync(
            Haptics.NotificationFeedbackType.Success,
          );
        }
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
        void queryClient.invalidateQueries({ queryKey: ["outbox"] });
        void queryClient.invalidateQueries({ queryKey: ["emails"] });
        void queryClient.invalidateQueries({ queryKey: ["folders"] });

        const notBeforeMs = Date.parse(queued.notBefore);
        const undoRemainingMs = Number.isFinite(notBeforeMs)
          ? notBeforeMs - Date.now()
          : 0;

        router.back();

        if (undoRemainingMs > 800) {
          showToast(t("compose:sending", { defaultValue: "Sending…" }), {
            undoLabel: t("common:undo", { defaultValue: "Undo" }),
            durationMs: Math.min(undoRemainingMs, 30000),
            onUndo: async () => {
              try {
                const cancelled = await mobileClient.outboxCancel(queued.id);
                void queryClient.invalidateQueries({ queryKey: ["outbox"] });
                void queryClient.invalidateQueries({ queryKey: ["drafts"] });
                if (cancelled.draftId) {
                  router.push({
                    pathname: "/compose",
                    params: { draftId: cancelled.draftId },
                  });
                }
              } catch (error: unknown) {
                showToast(formatMobileError(error, t));
              }
            },
          });
        } else {
          showToast(
            t("compose:queued", { defaultValue: "Queued for sending" }),
          );
        }
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      } finally {
        setSending(false);
      }
    },
    [enqueueDraftOp, flushSave, queryClient, router, sending, showToast, t],
  );

  const handleSend = useCallback(() => {
    if (sending || closing || attaching || !stateRef.current.draftId) return;

    const committed = commitAllPendingRecipients();
    const allRecipients = [
      ...committed.nextTo,
      ...committed.nextCc,
      ...committed.nextBcc,
    ];
    if (allRecipients.length === 0) {
      showToast(
        t("compose:noRecipients", {
          defaultValue: "Please add at least one recipient.",
        }),
      );
      toRef.current?.focus();
      return;
    }

    const invalid = allRecipients.find(
      (item) => !isValidEmailAddress(item.address),
    );
    if (invalid) {
      showToast(
        t("compose:invalidRecipient", {
          address: invalid.address,
          defaultValue: `Invalid email address: ${invalid.address}`,
        }),
      );
      return;
    }

    const nonInlineCount = stateRef.current.attachments.filter(
      (att) => !att.inline,
    ).length;
    const missingSubject = stateRef.current.subject.trim() === "";
    const missingAttachment = mentionsAttachmentWithoutFiles(
      stateRef.current.bodyHtml,
      nonInlineCount,
    );

    const checkAttachmentAndSend = () => {
      if (missingAttachment) {
        Alert.alert(
          t("compose:missingAttachmentTitle", {
            defaultValue: "Forgot an attachment?",
          }),
          t("compose:missingAttachmentMessage", {
            defaultValue:
              "You mentioned an attachment, but no files are attached. Send anyway?",
          }),
          [
            {
              text: t("common:cancel", { defaultValue: "Cancel" }),
              style: "cancel",
            },
            {
              text: t("compose:sendAnyway", { defaultValue: "Send anyway" }),
              onPress: () => void executeQueueSend(committed),
            },
          ],
        );
        return;
      }
      void executeQueueSend(committed);
    };

    if (missingSubject) {
      Alert.alert(
        t("compose:emptySubjectTitle", {
          defaultValue: "Send without a subject?",
        }),
        t("compose:emptySubjectMessage", {
          defaultValue: "This message has no subject. Send anyway?",
        }),
        [
          {
            text: t("common:cancel", { defaultValue: "Cancel" }),
            style: "cancel",
          },
          {
            text: t("compose:sendAnyway", { defaultValue: "Send anyway" }),
            onPress: checkAttachmentAndSend,
          },
        ],
      );
      return;
    }

    checkAttachmentAndSend();
  }, [
    attaching,
    closing,
    commitAllPendingRecipients,
    executeQueueSend,
    sending,
    showToast,
    t,
  ]);

  const nonInlineAttachments = useMemo(
    () => attachments.filter((att) => !att.inline),
    [attachments],
  );

  const totalAttachmentBytes = useMemo(
    () => nonInlineAttachments.reduce((sum, item) => sum + item.size, 0),
    [nonInlineAttachments],
  );

  const currentSignatureId = useMemo(
    () => extractCurrentSignatureId(bodyHtml),
    [bodyHtml],
  );

  const headerTitle = useMemo(() => {
    switch (draftKind) {
      case "reply":
        return t("compose:titleReply", { defaultValue: "Reply" });
      case "replyAll":
        return t("compose:titleReplyAll", { defaultValue: "Reply All" });
      case "forward":
        return t("compose:titleForward", { defaultValue: "Forward" });
      default:
        return t("compose:titleNew", { defaultValue: "New Message" });
    }
  }, [draftKind, t]);

  const editorPalette = useMemo(
    () => ({
      surface: palette.surface,
      surfaceMuted: palette.surfaceMuted,
      text: palette.text,
      textMuted: palette.textMuted,
      textSubtle: palette.textSubtle,
      primary: palette.primary,
      border: palette.border,
    }),
    [palette],
  );

  const topPad = Platform.OS === "ios" ? 12 : insets.top + 8;

  if (loading) {
    return (
      <View style={[styles.centered, { backgroundColor: palette.surface }]}>
        <ActivityIndicator size="large" color={palette.primary} />
      </View>
    );
  }

  if (loadError) {
    return (
      <View
        style={[
          styles.centered,
          styles.errorPad,
          { backgroundColor: palette.surface },
        ]}
      >
        <Ionicons
          name="alert-circle-outline"
          size={40}
          color={palette.destructive}
        />
        <Text style={[styles.errorText, { color: palette.textMuted }]}>
          {loadError}
        </Text>
        <GlassButton
          compact
          onPress={() => router.back()}
          label={t("common:close", { defaultValue: "Close" })}
          accessibilityLabel={t("common:close", { defaultValue: "Close" })}
        />
      </View>
    );
  }

  return (
    <KeyboardAvoidingView
      style={[
        styles.container,
        {
          backgroundColor: palette.surface,
          paddingBottom: Platform.OS === "android" ? androidKeyboardHeight : 0,
        },
      ]}
      behavior={Platform.OS === "ios" ? "padding" : undefined}
      keyboardVerticalOffset={Platform.OS === "ios" ? 44 : 0}
    >
      {/* Top Modal Header */}
      <View
        style={[
          styles.topBar,
          {
            paddingTop: topPad,
            borderBottomColor: palette.listDivider,
            backgroundColor: palette.surface,
          },
        ]}
      >
        <GlassButton
          compact
          disabled={closing || sending}
          onPress={() => void handleClose()}
          accessibilityLabel={t("common:close", { defaultValue: "Close" })}
          icon={<Ionicons name="close" size={20} color={palette.text} />}
        />

        <View style={styles.titleBlock}>
          <Text
            style={[styles.titleText, { color: palette.text }]}
            numberOfLines={1}
          >
            {headerTitle}
          </Text>
          {saving ? (
            <Text style={[styles.savingText, { color: palette.textSubtle }]}>
              {t("compose:saving", { defaultValue: "Saving…" })}
            </Text>
          ) : null}
        </View>

        <View style={styles.topRightActions}>
          <GlassButton
            compact
            disabled={closing || sending}
            onPress={handleDiscard}
            accessibilityLabel={t("compose:discard", {
              defaultValue: "Discard",
            })}
            icon={
              <Ionicons
                name="trash-outline"
                size={18}
                color={palette.textMuted}
              />
            }
          />
          <GlassButton
            compact
            active
            disabled={sending || closing || attaching}
            onPress={handleSend}
            label={t("compose:send", { defaultValue: "Send" })}
            accessibilityLabel={t("compose:send", { defaultValue: "Send" })}
            icon={
              sending ? (
                <ActivityIndicator size="small" color={palette.primary} />
              ) : (
                <Ionicons
                  name="paper-plane"
                  size={15}
                  color={palette.primary}
                />
              )
            }
          />
        </View>
      </View>

      {/* Scrollable progressive header + rich-text body */}
      <ScrollView
        style={styles.scroll}
        contentContainerStyle={styles.scrollContent}
        keyboardShouldPersistTaps="handled"
        keyboardDismissMode="interactive"
      >
        <RecipientField
          ref={toRef}
          label={t("compose:to", { defaultValue: "To" })}
          recipients={to}
          onChange={(next) => {
            setTo(next);
            scheduleAutoSave();
          }}
          placeholder={t("compose:recipientPlaceholder", {
            defaultValue: "Enter email address",
          })}
          collapsible={!ccExpanded}
          onSubmitNext={() => {
            if (ccExpanded) {
              ccRef.current?.focus();
            } else {
              subjectRef.current?.focus();
            }
          }}
          rightAccessory={
            !ccExpanded ? (
              <Pressable
                onPress={() => setCcExpanded(true)}
                hitSlop={8}
                style={[
                  styles.ccToggleBtn,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <Text
                  style={[styles.ccToggleText, { color: palette.textMuted }]}
                >
                  {t("compose:ccBcc", { defaultValue: "Cc/Bcc" })}
                </Text>
              </Pressable>
            ) : null
          }
        />

        {ccExpanded ? (
          <>
            <RecipientField
              ref={ccRef}
              label={t("compose:cc", { defaultValue: "Cc" })}
              recipients={cc}
              onChange={(next) => {
                setCc(next);
                scheduleAutoSave();
              }}
              collapsible
              onSubmitNext={() => bccRef.current?.focus()}
            />
            <RecipientField
              ref={bccRef}
              label={t("compose:bcc", { defaultValue: "Bcc" })}
              recipients={bcc}
              onChange={(next) => {
                setBcc(next);
                scheduleAutoSave();
              }}
              collapsible
              onSubmitNext={() => subjectRef.current?.focus()}
            />
          </>
        ) : null}

        {/* From row: interactive picker when multiple accounts/identities exist, quiet otherwise */}
        {currentSenderOption ? (
          <Pressable
            disabled={senderOptions.length <= 1}
            onPress={() => setSenderModalOpen(true)}
            style={[
              styles.fieldRow,
              { borderBottomColor: palette.listDivider },
            ]}
          >
            <Text style={[styles.fieldLabel, { color: palette.textSubtle }]}>
              {t("compose:from", { defaultValue: "From" })}
            </Text>
            <Text
              style={[
                styles.fromValue,
                {
                  color:
                    senderOptions.length > 1
                      ? palette.text
                      : palette.textMuted,
                },
              ]}
              numberOfLines={1}
            >
              {currentSenderOption.address}
            </Text>
            {senderOptions.length > 1 ? (
              <Ionicons
                name="chevron-down"
                size={16}
                color={palette.textSubtle}
              />
            ) : null}
          </Pressable>
        ) : null}

        {/* Subject row */}
        <View
          style={[
            styles.fieldRow,
            { borderBottomColor: palette.listDivider },
          ]}
        >
          <Text style={[styles.fieldLabel, { color: palette.textSubtle }]}>
            {t("compose:subject", { defaultValue: "Subject" })}
          </Text>
          <TextInput
            ref={subjectRef}
            value={subject}
            onChangeText={(text) => {
              setSubject(text);
              scheduleAutoSave();
            }}
            placeholder={t("compose:subjectPlaceholder", {
              defaultValue: "Subject",
            })}
            placeholderTextColor={palette.textSubtle}
            returnKeyType="next"
            onSubmitEditing={() => editorRef.current?.focusEditor()}
            style={[styles.subjectInput, { color: palette.text }]}
          />
        </View>

        {/* Horizontal attachment strip */}
        {nonInlineAttachments.length > 0 || attaching ? (
          <View
            style={[
              styles.attachmentsSection,
              { borderBottomColor: palette.listDivider },
            ]}
          >
            <ScrollView
              horizontal
              showsHorizontalScrollIndicator={false}
              keyboardShouldPersistTaps="handled"
              contentContainerStyle={styles.attachmentsStrip}
            >
              {attaching ? (
                <View
                  style={[
                    styles.attChip,
                    {
                      backgroundColor: palette.surfaceMuted,
                      borderColor: palette.border,
                    },
                  ]}
                >
                  <ActivityIndicator size="small" color={palette.primary} />
                  <Text
                    style={[styles.attName, { color: palette.textMuted }]}
                    numberOfLines={1}
                  >
                    {t("compose:attaching", {
                      defaultValue: "Attaching files…",
                    })}
                  </Text>
                </View>
              ) : null}

              {nonInlineAttachments.map((att) => (
                <View
                  key={att.id}
                  style={[
                    styles.attChip,
                    {
                      backgroundColor: palette.surfaceMuted,
                      borderColor: palette.border,
                    },
                  ]}
                >
                  <Ionicons
                    name="document-attach-outline"
                    size={15}
                    color={palette.primary}
                  />
                  <View style={styles.attMeta}>
                    <Text
                      style={[styles.attName, { color: palette.text }]}
                      numberOfLines={1}
                    >
                      {att.fileName}
                    </Text>
                    <Text
                      style={[styles.attSize, { color: palette.textSubtle }]}
                    >
                      {formatBytes(att.size)}
                    </Text>
                  </View>
                  <Pressable
                    onPress={() => void handleRemoveAttachment(att.id)}
                    hitSlop={6}
                    accessibilityLabel={t("compose:removeAttachment", {
                      defaultValue: "Remove attachment",
                    })}
                  >
                    <Ionicons
                      name="close-circle"
                      size={17}
                      color={palette.textSubtle}
                    />
                  </Pressable>
                </View>
              ))}
            </ScrollView>

            {attachmentPolicyQuery.data && nonInlineAttachments.length > 1 ? (
              <Text style={[styles.attPolicyHint, { color: palette.textSubtle }]}>
                {formatBytes(totalAttachmentBytes)} /{" "}
                {formatBytes(attachmentPolicyQuery.data.maxTotalBytes)}
              </Text>
            ) : null}
          </View>
        ) : null}

        {/* TipTap DOM Rich-Text Body Editor (wrapped in fallback error boundary) */}
        <ComposeEditorBoundary
          getFallbackHtml={() => stateRef.current.bodyHtml}
          placeholder={t("compose:bodyPlaceholder", {
            defaultValue: "Write your message…",
          })}
          textColor={palette.text}
          placeholderColor={palette.textSubtle}
          onFallbackChange={(html) => {
            setBodyHtml(html);
            scheduleAutoSave();
          }}
        >
          <MailBodyDomEditor
            ref={editorRef}
            dom={{
              matchContents: true,
              scrollEnabled: false,
              useExpoDOMWebView: true,
              unstable_useExpoModulesBridge: false,
              style: {
                minHeight: 260,
                backgroundColor: "transparent",
              },
            }}
            initialHtml={initialEditorHtml}
            draftKind={draftKind}
            placeholder={t("compose:bodyPlaceholder", {
              defaultValue: "Write your message…",
            })}
            expandQuoteLabel={t("compose:expandQuote", {
              defaultValue: "Show quoted text",
            })}
            isDark={isDark}
            palette={editorPalette}
            onBodyChange={(html) => {
              setBodyHtml(html);
              scheduleAutoSave();
            }}
            onFormatStateChange={setFormats}
          />
        </ComposeEditorBoundary>
      </ScrollView>

      {/* Single-Row Keyboard Toolbar */}
      <ComposeToolbar
        formats={formats}
        keyboardVisible={keyboardVisible}
        attaching={attaching}
        signatures={signaturesQuery.data?.signatures ?? []}
        currentSignatureId={currentSignatureId}
        onToggleBold={() => editorRef.current?.toggleBold()}
        onToggleItalic={() => editorRef.current?.toggleItalic()}
        onToggleUnderline={() => editorRef.current?.toggleUnderline()}
        onToggleStrike={() => editorRef.current?.toggleStrike()}
        onSetHeading={(level) => editorRef.current?.setHeading(level)}
        onToggleBulletList={() => editorRef.current?.toggleBulletList()}
        onToggleOrderedList={() => editorRef.current?.toggleOrderedList()}
        onToggleBlockquote={() => editorRef.current?.toggleBlockquote()}
        onApplyLink={(url) => editorRef.current?.setLink(url)}
        onUnsetLink={() => editorRef.current?.unsetLink()}
        onClearFormatting={() => editorRef.current?.clearFormatting()}
        onSelectSignature={(sigId) => void handleSelectSignature(sigId)}
        onPickFile={() => void handlePickFile()}
        onPickPhoto={() => void handlePickPhoto()}
        onDismissKeyboard={() => {
          Keyboard.dismiss();
          editorRef.current?.blurEditor();
        }}
      />

      {/* Sender / Alias Picker Modal */}
      <Modal
        visible={senderModalOpen}
        transparent
        animationType="slide"
        onRequestClose={() => setSenderModalOpen(false)}
      >
        <Pressable
          style={styles.sheetScrim}
          onPress={() => setSenderModalOpen(false)}
        >
          <Pressable
            style={[
              styles.sheetCard,
              {
                backgroundColor: palette.surface,
                paddingBottom: Math.max(insets.bottom, 16) + 8,
              },
            ]}
            onPress={() => undefined}
          >
            <View style={styles.sheetHeader}>
              <Text style={[styles.sheetTitle, { color: palette.text }]}>
                {t("compose:chooseSender", { defaultValue: "Choose sender" })}
              </Text>
              <Pressable onPress={() => setSenderModalOpen(false)} hitSlop={8}>
                <Ionicons name="close" size={20} color={palette.textMuted} />
              </Pressable>
            </View>
            <ScrollView style={styles.sheetList}>
              {senderOptions.map((option) => {
                const selected = option.key === currentSenderOption?.key;
                return (
                  <Pressable
                    key={option.key}
                    onPress={() => void handleSelectSender(option)}
                    style={[
                      styles.sheetRow,
                      selected
                        ? { backgroundColor: palette.selectionBg }
                        : undefined,
                    ]}
                  >
                    <View style={styles.sheetRowText}>
                      <Text
                        style={[
                          styles.sheetRowPrimary,
                          {
                            color: selected ? palette.primary : palette.text,
                          },
                        ]}
                        numberOfLines={1}
                      >
                        {option.address}
                      </Text>
                      <Text
                        style={[
                          styles.sheetRowSecondary,
                          { color: palette.textSubtle },
                        ]}
                        numberOfLines={1}
                      >
                        {option.accountName}
                      </Text>
                    </View>
                    {selected ? (
                      <Ionicons
                        name="checkmark"
                        size={18}
                        color={palette.primary}
                      />
                    ) : null}
                  </Pressable>
                );
              })}
            </ScrollView>
          </Pressable>
        </Pressable>
      </Modal>
    </KeyboardAvoidingView>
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
  errorPad: {
    paddingHorizontal: 28,
  },
  errorText: {
    fontSize: 15,
    textAlign: "center",
  },
  topBar: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 14,
    paddingBottom: 10,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 10,
  },
  titleBlock: {
    flex: 1,
    alignItems: "center",
  },
  titleText: {
    fontSize: 16,
    fontWeight: "700",
  },
  savingText: {
    fontSize: 11,
    marginTop: 1,
  },
  topRightActions: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
  },
  scroll: {
    flex: 1,
  },
  scrollContent: {
    flexGrow: 1,
    paddingBottom: 24,
  },
  fieldRow: {
    flexDirection: "row",
    alignItems: "center",
    minHeight: 46,
    paddingHorizontal: 16,
    paddingVertical: 8,
    borderBottomWidth: StyleSheet.hairlineWidth,
    gap: 8,
  },
  fieldLabel: {
    fontSize: 14,
    fontWeight: "500",
    minWidth: 46,
  },
  fromValue: {
    flex: 1,
    fontSize: 15,
  },
  subjectInput: {
    flex: 1,
    fontSize: 16,
    fontWeight: "500",
    paddingVertical: 4,
  },
  ccToggleBtn: {
    paddingHorizontal: 8,
    paddingVertical: 4,
    borderRadius: 8,
  },
  ccToggleText: {
    fontSize: 12,
    fontWeight: "600",
  },
  attachmentsSection: {
    borderBottomWidth: StyleSheet.hairlineWidth,
    paddingVertical: 8,
  },
  attachmentsStrip: {
    paddingHorizontal: 16,
    gap: 8,
    alignItems: "center",
  },
  attChip: {
    flexDirection: "row",
    alignItems: "center",
    paddingHorizontal: 10,
    paddingVertical: 6,
    borderRadius: 12,
    borderWidth: StyleSheet.hairlineWidth,
    gap: 7,
    maxWidth: 220,
  },
  attMeta: {
    flexShrink: 1,
  },
  attName: {
    fontSize: 13,
    fontWeight: "600",
  },
  attSize: {
    fontSize: 11,
  },
  attPolicyHint: {
    fontSize: 11,
    paddingHorizontal: 16,
    marginTop: 4,
  },
  sheetScrim: {
    flex: 1,
    backgroundColor: "rgba(0, 0, 0, 0.36)",
    justifyContent: "flex-end",
  },
  sheetCard: {
    borderTopLeftRadius: 20,
    borderTopRightRadius: 20,
    paddingTop: 14,
    maxHeight: "60%",
  },
  sheetHeader: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 18,
    paddingBottom: 10,
  },
  sheetTitle: {
    fontSize: 16,
    fontWeight: "700",
  },
  sheetList: {
    paddingHorizontal: 12,
  },
  sheetRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 12,
    paddingVertical: 12,
    borderRadius: 12,
    gap: 10,
  },
  sheetRowText: {
    flex: 1,
    gap: 2,
  },
  sheetRowPrimary: {
    fontSize: 15,
    fontWeight: "600",
  },
  sheetRowSecondary: {
    fontSize: 12,
  },
});
