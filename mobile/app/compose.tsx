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
  Image,
  Keyboard,
  KeyboardAvoidingView,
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
  DraftSignatureSelection,
  MailAddress,
} from "@mailx/generated/accounts";

import { BottomSheetModal } from "@/components/BottomSheetModal";
import { GlassButton } from "@/components/glass/GlassPrimitives";
import {
  SettingsPickerSheet,
  type SettingsPickerOption,
} from "@/components/settings/SettingsPrimitives";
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
import { ScheduleSendSheet } from "@/features/compose/ScheduleSendSheet";
import {
  classifyAttachmentKind,
  formatMiddleEllipsisFilename,
  getAttachmentVisuals,
} from "@/lib/avatar";
import {
  buildSenderOptions,
  canAccountSend,
  classifyAttachmentQuotaTone,
  ensureCidImagesPresentInHtml,
  extractCurrentSignatureId,
  formatBytes,
  formatRecipientEditableText,
  isDraftUntouchedOrBlank,
  isValidEmailAddress,
  mentionsAttachmentWithoutFiles,
  mergeUserAuthoredLeadIntoSwitchedDraft,
  moveRecipientBetweenBuckets,
  parseRecipientInput,
  recipientsSignatureKey,
  type RecipientBucket,
  type SenderOption,
} from "@/lib/compose-helpers";
import { formatMobileError } from "@/lib/errors";
import {
  generateUuidV4,
  MailxApiError,
  mobileClient,
  type MobileAttachmentFileInput,
} from "@/lib/mobile-client";
import { validateScheduleSendDate } from "@/lib/schedule-send-presets";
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
  const { accounts, settings, showToast, announceQueuedSend, setScope } =
    useMailxApp();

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
  const isNewBlankDraft =
    !paramDraftId &&
    !(
      paramEmailId &&
      (paramMode === "reply" ||
        paramMode === "replyAll" ||
        paramMode === "forward")
    );

  const initialPreferredAccountId = useMemo(() => {
    if (!isNewBlankDraft) return "";
    const sendableAccounts = accounts.filter(canAccountSend);
    const defaultId = settings?.settings.compose.defaultAccountId ?? null;
    if (
      paramAccountId &&
      sendableAccounts.some((acc) => acc.id === paramAccountId)
    ) {
      return paramAccountId;
    }
    if (defaultId && sendableAccounts.some((acc) => acc.id === defaultId)) {
      return defaultId;
    }
    return sendableAccounts[0]?.id ?? "";
  }, [
    accounts,
    isNewBlankDraft,
    paramAccountId,
    settings?.settings.compose.defaultAccountId,
  ]);

  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [draftId, setDraftId] = useState<string | null>(null);
  const [draftKind, setDraftKind] = useState<DraftKind>(paramMode);
  const [sourceEmailId, setSourceEmailId] = useState<string | null>(
    paramEmailId ?? null,
  );
  const [accountId, setAccountId] = useState<string>(initialPreferredAccountId);
  const [senderAddress, setSenderAddress] = useState<string | null>(null);
  const [to, setTo] = useState<MailAddress[]>(() =>
    isNewBlankDraft && paramTo ? parseRecipientInput(paramTo) : [],
  );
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

  const [domMounted, setDomMounted] = useState(false);
  const [editorReady, setEditorReady] = useState(false);
  const [domLoadFailed, setDomLoadFailed] = useState(false);
  const [editorContentHeight, setEditorContentHeight] = useState(280);
  const [saving, setSaving] = useState(false);
  const [sending, setSending] = useState(false);
  const [attaching, setAttaching] = useState(false);
  const [closing, setClosing] = useState(false);
  const [senderModalOpen, setSenderModalOpen] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [scheduleSheetOpen, setScheduleSheetOpen] = useState(false);
  const [kindPickerOpen, setKindPickerOpen] = useState(false);
  const [switchingKind, setSwitchingKind] = useState(false);
  const [activeChip, setActiveChip] = useState<{
    bucket: RecipientBucket;
    index: number;
    recipient: MailAddress;
  } | null>(null);
  const [localAttachmentUriById, setLocalAttachmentUriById] = useState<
    Record<string, string>
  >({});
  const localAttachmentUriByIdRef = useRef<Record<string, string>>({});
  localAttachmentUriByIdRef.current = localAttachmentUriById;
  const [previewingAttachmentId, setPreviewingAttachmentId] = useState<
    string | null
  >(null);
  const [keyboardVisible, setKeyboardVisible] = useState(false);
  const [androidKeyboardHeight, setAndroidKeyboardHeight] = useState(0);
  const [iosKeyboardOffset, setIosKeyboardOffset] = useState(44);

  const containerRef = useRef<React.ComponentRef<typeof View> | null>(null);
  const insetsBottomRef = useRef(insets.bottom);
  insetsBottomRef.current = insets.bottom;
  const editorRef = useRef<MailBodyEditorHandle | null>(null);
  const pendingBodyFocusRef = useRef(false);
  const bodyModifiedRef = useRef(false);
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
  const cidPreviewsRef = useRef<Record<string, string>>({});
  const loadingCidsRef = useRef<Set<string>>(new Set());
  const hydratedDraftIdRef = useRef<string | null>(null);

  // Always-fresh ref mirror for async flush/close/send operations
  const stateRef = useRef({
    draftId: null as string | null,
    draftKind: paramMode as DraftKind,
    sourceEmailId: (paramEmailId ?? null) as string | null,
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
    sourceEmailId,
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

  // Defer heavy WebView mount past the initial modal slide-up frames for 60fps open
  useEffect(() => {
    let active = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const rafId = requestAnimationFrame(() => {
      timer = setTimeout(() => {
        if (active) setDomMounted(true);
      }, 120);
    });
    return () => {
      active = false;
      cancelAnimationFrame(rafId);
      if (timer) clearTimeout(timer);
    };
  }, []);

  // Track virtual keyboard visibility & exact edge-to-edge overlap on Android
  useEffect(() => {
    const showEvent =
      Platform.OS === "ios" ? "keyboardWillShow" : "keyboardDidShow";
    const hideEvent =
      Platform.OS === "ios" ? "keyboardWillHide" : "keyboardDidHide";
    const showSub = Keyboard.addListener(showEvent, (e) => {
      setKeyboardVisible(true);
      if (Platform.OS === "android") {
        const fallbackHeight = Math.max(
          0,
          Math.round((e.endCoordinates?.height ?? 0) + insetsBottomRef.current),
        );
        const screenY = e.endCoordinates?.screenY ?? 0;
        if (containerRef.current && screenY > 0) {
          containerRef.current.measureInWindow((_x, winY, _w, winH) => {
            if (winH > 0) {
              const exactOverlap = Math.max(
                0,
                Math.round(winY + winH - screenY),
              );
              setAndroidKeyboardHeight(exactOverlap);
            } else {
              setAndroidKeyboardHeight(fallbackHeight);
            }
          });
        } else {
          setAndroidKeyboardHeight(fallbackHeight);
        }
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
    setSourceEmailId(draft.sourceEmailId);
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
        if (cancelled) {
          if (
            createdInSessionRef.current &&
            !hasModifiedRef.current &&
            !finalizedRef.current
          ) {
            void mobileClient.draftDelete(draft.id).catch(() => undefined);
          }
          return;
        }
        initialRecipientsKeyRef.current = recipientsSignatureKey(
          draft.to,
          draft.cc,
          draft.bcc,
        );
        if (isNewBlankDraft && hasModifiedRef.current) {
          revisionRef.current = draft.revision;
          setDraftId(draft.id);
          setDraftKind(draft.kind);
          setSourceEmailId(draft.sourceEmailId);
          setUntouchedFingerprint(draft.untouchedFingerprint);
          if (!senderOrSigModifiedRef.current) {
            setAccountId(draft.accountId);
            setSenderAddress(draft.senderAddress);
          }
          if (!bodyModifiedRef.current) {
            const nextHtml = draft.bodyHtml || "<p></p>";
            setBodyHtml(nextHtml);
            setInitialEditorHtml(nextHtml);
            editorRef.current?.replaceHtml(nextHtml);
          }
          setLoading(false);
          scheduleAutoSaveRef.current();
        } else {
          applyDraftFromCore(draft, true);
          setLoading(false);
        }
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
    isNewBlankDraft,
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

  const hydrateInlinePreviews = useCallback(
    async (targetDraftId: string, attachmentList: DraftAttachmentSummary[]) => {
      if (hydratedDraftIdRef.current !== targetDraftId) {
        hydratedDraftIdRef.current = targetDraftId;
        cidPreviewsRef.current = {};
        loadingCidsRef.current.clear();
      }
      const pending = attachmentList.filter(
        (att) =>
          att.inline &&
          Boolean(att.contentId) &&
          !(att.contentId! in cidPreviewsRef.current) &&
          !loadingCidsRef.current.has(att.contentId!),
      );
      if (pending.length === 0) {
        return;
      }
      pending.forEach((att) => loadingCidsRef.current.add(att.contentId!));
      const results = await Promise.allSettled(
        pending.map(async (att) => {
          const preview = await mobileClient.inlineImagePreviewDataUri(
            targetDraftId,
            att.id,
          );
          return { cid: att.contentId!, dataUri: preview.dataUri };
        }),
      );
      const loaded: Record<string, string> = {};
      for (const item of pending) {
        loadingCidsRef.current.delete(item.contentId!);
      }
      for (const res of results) {
        if (
          res.status === "fulfilled" &&
          res.value.dataUri.startsWith("data:image/")
        ) {
          loaded[res.value.cid] = res.value.dataUri;
        }
      }
      if (
        hydratedDraftIdRef.current !== targetDraftId ||
        Object.keys(loaded).length === 0
      ) {
        return;
      }
      cidPreviewsRef.current = { ...cidPreviewsRef.current, ...loaded };
      editorRef.current?.upsertCidPreviews(JSON.stringify(loaded));
    },
    [],
  );

  useEffect(() => {
    if (!draftId || attachments.length === 0) return;
    void hydrateInlinePreviews(draftId, attachments);
  }, [attachments, draftId, hydrateInlinePreviews]);

  const flushSave = useCallback(
    async (overrides?: {
      to?: MailAddress[];
      cc?: MailAddress[];
      bcc?: MailAddress[];
      accountId?: string;
      senderAddress?: string | null;
      bodyHtml?: string;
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
            const targetBodyHtml =
              pendingOverrides?.bodyHtml !== undefined
                ? pendingOverrides.bodyHtml
                : snap.bodyHtml;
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
                bodyHtml: targetBodyHtml,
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

  const scheduleAutoSaveRef = useRef(scheduleAutoSave);
  scheduleAutoSaveRef.current = scheduleAutoSave;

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
        const prevIds = new Set(
          stateRef.current.attachments.map((att) => att.id),
        );
        const updated = await enqueueDraftOp(async () => {
          const id = stateRef.current.draftId!;
          return mobileClient.attachmentsAddFiles({
            draftId: id,
            expectedRevision: revisionRef.current,
            files,
          });
        });
        const addedNonInline = updated.attachments.filter(
          (att) => !att.inline && !prevIds.has(att.id),
        );
        if (addedNonInline.length > 0) {
          setLocalAttachmentUriById((prev) => {
            const next = { ...prev };
            addedNonInline.forEach((att, idx) => {
              const matched = files[idx];
              if (matched?.path) {
                next[att.id] = matched.path;
              }
            });
            return next;
          });
        }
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

  const handleInsertInlinePhoto = useCallback(async () => {
    if (!stateRef.current.draftId) return;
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
      if (files.length === 0) return;

      setAttaching(true);
      try {
        if (editSeqRef.current > savedSeqRef.current) {
          await flushSave();
        }
        const draftIdAtStart = stateRef.current.draftId!;
        const added = await enqueueDraftOp(async () => {
          try {
            return await mobileClient.inlineImagesAddFiles({
              draftId: draftIdAtStart,
              expectedRevision: revisionRef.current,
              files,
            });
          } catch (error: unknown) {
            if (
              error instanceof MailxApiError &&
              error.code === "conflict"
            ) {
              const latest = await mobileClient.draftGet(draftIdAtStart);
              revisionRef.current = latest.revision;
              return mobileClient.inlineImagesAddFiles({
                draftId: draftIdAtStart,
                expectedRevision: latest.revision,
                files,
              });
            }
            throw error;
          }
        });

        hasModifiedRef.current = true;
        bodyModifiedRef.current = true;
        revisionRef.current = added.draft.revision;
        setAttachments(added.draft.attachments);
        setUntouchedFingerprint(added.draft.untouchedFingerprint);

        // Hydrate data URIs before inserting nodes so previews appear immediately.
        const previewResults = await Promise.allSettled(
          added.inserted.map(async (img) => {
            const preview = await mobileClient.inlineImagePreviewDataUri(
              draftIdAtStart,
              img.attachmentId,
            );
            return { cid: img.contentId, dataUri: preview.dataUri };
          }),
        );
        const loadedPreviews: Record<string, string> = {};
        for (const res of previewResults) {
          if (
            res.status === "fulfilled" &&
            res.value.dataUri.startsWith("data:image/")
          ) {
            loadedPreviews[res.value.cid] = res.value.dataUri;
          }
        }
        if (Object.keys(loadedPreviews).length > 0) {
          cidPreviewsRef.current = {
            ...cidPreviewsRef.current,
            ...loadedPreviews,
          };
          editorRef.current?.upsertCidPreviews(JSON.stringify(loadedPreviews));
        }

        editorRef.current?.insertInlineImages(JSON.stringify(added.inserted));

        // Persist the new `cid:` tags in draft.bodyHtml immediately so core's
        // inline-image cleanup never drops them if another attachment is added next.
        const guaranteedHtml = ensureCidImagesPresentInHtml(
          stateRef.current.bodyHtml,
          added.inserted,
        );
        if (guaranteedHtml !== stateRef.current.bodyHtml) {
          setBodyHtml(guaranteedHtml);
        }
        await flushSave({ bodyHtml: guaranteedHtml });
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
      } catch (error: unknown) {
        if (
          error instanceof MailxApiError &&
          error.code === "unsupportedImage"
        ) {
          setAttaching(false);
          await attachFilesToDraft(files);
          showToast(
            t("compose:inlineUnsupportedAttachedAsFile", {
              defaultValue:
                "This image format cannot be embedded inline; added as a regular attachment instead.",
            }),
          );
          return;
        }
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
    } catch (error: unknown) {
      showToast(formatMobileError(error, t));
    }
  }, [attachFilesToDraft, enqueueDraftOp, flushSave, queryClient, showToast, t]);

  const handleTakePhoto = useCallback(async () => {
    try {
      const perm = await ImagePicker.requestCameraPermissionsAsync();
      if (!perm.granted) {
        showToast(
          t("compose:cameraPermissionDenied", {
            defaultValue:
              "Camera access was denied. Enable it in system settings.",
          }),
        );
        return;
      }
      const result = await ImagePicker.launchCameraAsync({
        mediaTypes: ["images"],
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
    } catch {
      showToast(
        t("compose:cameraUnavailable", {
          defaultValue:
            "Camera is unavailable on this device. Choose from photos or files instead.",
        }),
      );
    }
  }, [attachFilesToDraft, showToast, t]);

  const handlePreviewAttachment = useCallback(
    async (att: DraftAttachmentSummary) => {
      const currentDraftId = stateRef.current.draftId;
      if (!currentDraftId || previewingAttachmentId) return;
      setPreviewingAttachmentId(att.id);
      try {
        const exported = await mobileClient.draftAttachmentExportToCache(
          currentDraftId,
          att.id,
        );
        await mobileClient.previewFile(exported.path);
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      } finally {
        setPreviewingAttachmentId(null);
      }
    },
    [previewingAttachmentId, showToast, t],
  );

  const handleManageSignatures = useCallback(async () => {
    try {
      if (editSeqRef.current > savedSeqRef.current) {
        await flushSave();
      }
    } catch {
      // Navigate even if background draft flush failed
    }
    router.push({
      pathname: "/settings/[section]",
      params: { section: "compose" },
    });
  }, [flushSave, router]);

  const executeSwitchDraftKind = useCallback(
    async (
      targetKind: "reply" | "replyAll" | "forward",
      carryOverFiles: MobileAttachmentFileInput[],
    ) => {
      const snap = stateRef.current;
      if (!snap.sourceEmailId || !snap.draftId || switchingKind) return;
      setSwitchingKind(true);
      if (saveTimerRef.current) {
        clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      try {
        const finalDraft = await enqueueDraftOp(async () => {
          const current = stateRef.current;
          const oldDraftId = current.draftId!;
          const oldBodyHtml = current.bodyHtml;
          const oldKind = current.draftKind;
          const currentAccId = current.accountId;
          const currentSenderAddr = current.senderAddress;
          const manualSigSelection: DraftSignatureSelection | undefined =
            senderOrSigModifiedRef.current
              ? (() => {
                  const sigId = extractCurrentSignatureId(oldBodyHtml);
                  return sigId
                    ? { mode: "specific", signatureId: sigId }
                    : { mode: "none" };
                })()
              : undefined;

          const created = await mobileClient.draftCreateFrom({
            emailId: current.sourceEmailId!,
            kind: targetKind,
            clientMutationId: generateUuidV4(),
            ...(currentSenderAddr ? { senderAddress: currentSenderAddr } : {}),
            ...(manualSigSelection ? { signature: manualSigSelection } : {}),
          });

          const mergedHtml = mergeUserAuthoredLeadIntoSwitchedDraft(
            oldBodyHtml,
            oldKind,
            created.bodyHtml,
          );
          let nextDraft = created;
          if (
            mergedHtml !== created.bodyHtml ||
            (currentAccId && currentAccId !== created.accountId)
          ) {
            nextDraft = await mobileClient.draftUpdate({
              id: created.id,
              expectedRevision: created.revision,
              accountId: currentAccId || created.accountId,
              senderAddress: currentSenderAddr,
              to: created.to,
              cc: created.cc,
              bcc: created.bcc,
              subject: created.subject,
              bodyHtml: mergedHtml,
            });
          }

          if (carryOverFiles.length > 0) {
            const beforeIds = new Set(nextDraft.attachments.map((a) => a.id));
            nextDraft = await mobileClient.attachmentsAddFiles({
              draftId: nextDraft.id,
              expectedRevision: nextDraft.revision,
              files: carryOverFiles,
            });
            const reattached = nextDraft.attachments.filter(
              (a) => !a.inline && !beforeIds.has(a.id),
            );
            const nextUriMap: Record<string, string> = {};
            reattached.forEach((att, idx) => {
              const matched = carryOverFiles[idx];
              if (matched?.path) nextUriMap[att.id] = matched.path;
            });
            setLocalAttachmentUriById(nextUriMap);
          } else {
            setLocalAttachmentUriById({});
          }

          await mobileClient.draftDelete(oldDraftId).catch(() => undefined);
          return nextDraft;
        });

        initialRecipientsKeyRef.current = recipientsSignatureKey(
          finalDraft.to,
          finalDraft.cc,
          finalDraft.bcc,
        );
        createdInSessionRef.current = true;
        editSeqRef.current = 0;
        savedSeqRef.current = 0;
        applyDraftFromCore(finalDraft, true);
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      } finally {
        setSwitchingKind(false);
      }
    },
    [applyDraftFromCore, enqueueDraftOp, queryClient, showToast, switchingKind, t],
  );

  const handleSwitchDraftKind = useCallback(
    (targetKind: "reply" | "replyAll" | "forward") => {
      const snap = stateRef.current;
      if (
        !snap.sourceEmailId ||
        !snap.draftId ||
        targetKind === snap.draftKind ||
        switchingKind
      ) {
        return;
      }
      commitAllPendingRecipients();
      const userAdded = snap.attachments.filter(
        (att) => att.origin === "user" && !att.inline,
      );
      const cachedFiles: MobileAttachmentFileInput[] = [];
      let uncachedCount = 0;
      for (const att of userAdded) {
        const uri = localAttachmentUriByIdRef.current[att.id];
        if (uri) {
          cachedFiles.push({ path: uri, fileName: att.fileName });
        } else {
          uncachedCount += 1;
        }
      }
      if (uncachedCount > 0) {
        Alert.alert(
          t("compose:switchModeConfirmTitle", {
            defaultValue: "Switch compose mode?",
          }),
          t("compose:switchModeConfirmMessage", {
            defaultValue:
              "Switching mode rebuilds the quoted message and forwarded attachments. Manually added attachments from an earlier session will need to be re-attached.",
          }),
          [
            {
              text: t("common:cancel", { defaultValue: "Cancel" }),
              style: "cancel",
            },
            {
              text: t("compose:switchModeConfirmAction", {
                defaultValue: "Switch",
              }),
              onPress: () => void executeSwitchDraftKind(targetKind, cachedFiles),
            },
          ],
        );
        return;
      }
      void executeSwitchDraftKind(targetKind, cachedFiles);
    },
    [commitAllPendingRecipients, executeSwitchDraftKind, switchingKind, t],
  );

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
        setLocalAttachmentUriById((prev) => {
          if (!(attachmentId in prev)) return prev;
          const next = { ...prev };
          delete next[attachmentId];
          return next;
        });
        void queryClient.invalidateQueries({ queryKey: ["drafts"] });
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      }
    },
    [enqueueDraftOp, flushSave, queryClient, showToast, t],
  );

  const executeQueueSend = useCallback(
    async (
      finalRecipients: {
        nextTo: MailAddress[];
        nextCc: MailAddress[];
        nextBcc: MailAddress[];
      },
      scheduledAt?: string,
    ) => {
      if (!stateRef.current.draftId || sending) return;
      if (scheduledAt) {
        const issue = validateScheduleSendDate(new Date(scheduledAt));
        if (issue === "past") {
          showToast(
            t("compose:schedule.pastError", {
              defaultValue: "Choose a time in the future",
            }),
          );
          return;
        }
        if (issue === "tooFar") {
          showToast(
            t("compose:schedule.tooFarError", {
              defaultValue: "Scheduled time cannot be more than a year ahead",
            }),
          );
          return;
        }
      }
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
            ...(scheduledAt ? { scheduledAt } : {}),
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

        router.back();

        announceQueuedSend(queued, {
          onReopenDraft: (reopenId) => {
            router.push({
              pathname: "/compose",
              params: { draftId: reopenId },
            });
          },
          onOpenOutbox: () => {
            setScope({ kind: "outbox" });
            router.replace("/");
          },
        });
      } catch (error: unknown) {
        showToast(formatMobileError(error, t));
      } finally {
        setSending(false);
      }
    },
    [
      announceQueuedSend,
      enqueueDraftOp,
      flushSave,
      queryClient,
      router,
      sending,
      setScope,
      showToast,
      t,
    ],
  );

  const validateRecipientsForSend = useCallback(() => {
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
      return null;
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
      return null;
    }

    return committed;
  }, [commitAllPendingRecipients, showToast, t]);

  const confirmSubjectAndAttachmentsThenSend = useCallback(
    (
      committed: {
        nextTo: MailAddress[];
        nextCc: MailAddress[];
        nextBcc: MailAddress[];
      },
      scheduledAt?: string,
    ) => {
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
                text: t("compose:addAttachmentNow", {
                  defaultValue: "Add attachment",
                }),
                onPress: () => void handlePickFile(),
              },
              {
                text: t("compose:sendAnyway", { defaultValue: "Send anyway" }),
                onPress: () => void executeQueueSend(committed, scheduledAt),
              },
              {
                text: t("common:cancel", { defaultValue: "Cancel" }),
                style: "cancel",
              },
            ],
          );
          return;
        }
        void executeQueueSend(committed, scheduledAt);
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
    },
    [executeQueueSend, handlePickFile, t],
  );

  const handleSend = useCallback(() => {
    if (sending || closing || attaching || !stateRef.current.draftId) return;
    const committed = validateRecipientsForSend();
    if (!committed) return;
    confirmSubjectAndAttachmentsThenSend(committed);
  }, [
    attaching,
    closing,
    confirmSubjectAndAttachmentsThenSend,
    sending,
    validateRecipientsForSend,
  ]);

  const handleOpenScheduleSend = useCallback(() => {
    if (sending || closing || attaching || !stateRef.current.draftId) return;
    const committed = validateRecipientsForSend();
    if (!committed) return;
    Keyboard.dismiss();
    setScheduleSheetOpen(true);
  }, [attaching, closing, sending, validateRecipientsForSend]);

  const nonInlineAttachments = useMemo(
    () => attachments.filter((att) => !att.inline),
    [attachments],
  );

  const inlineAttachments = useMemo(
    () => attachments.filter((att) => att.inline),
    [attachments],
  );

  const totalAttachmentBytes = useMemo(
    () => attachments.reduce((sum, item) => sum + item.size, 0),
    [attachments],
  );

  const currentSignatureId = useMemo(
    () => extractCurrentSignatureId(bodyHtml),
    [bodyHtml],
  );

  const excludedAddresses = useMemo(() => {
    const set = new Set<string>();
    for (const item of [...to, ...cc, ...bcc]) {
      const lower = item.address.trim().toLowerCase();
      if (lower) set.add(lower);
    }
    if (currentSenderOption?.address) {
      set.add(currentSenderOption.address.trim().toLowerCase());
    }
    return set;
  }, [bcc, cc, currentSenderOption?.address, to]);

  const canSwitchReplyKind =
    Boolean(sourceEmailId) &&
    (draftKind === "reply" ||
      draftKind === "replyAll" ||
      draftKind === "forward");

  const composeKindOptions = useMemo<
    SettingsPickerOption<"reply" | "replyAll" | "forward">[]
  >(
    () => [
      {
        value: "reply",
        label: t("compose:titleReply", { defaultValue: "Reply" }),
        description: t("compose:switchModeReplyDesc", {
          defaultValue: "Reply only to the sender",
        }),
        icon: "arrow-undo-outline",
        iconColor: palette.primary,
      },
      {
        value: "replyAll",
        label: t("compose:titleReplyAll", { defaultValue: "Reply All" }),
        description: t("compose:switchModeReplyAllDesc", {
          defaultValue: "Reply to sender and all recipients",
        }),
        icon: "people-outline",
        iconColor: palette.primary,
      },
      {
        value: "forward",
        label: t("compose:titleForward", { defaultValue: "Forward" }),
        description: t("compose:switchModeForwardDesc", {
          defaultValue: "Forward message with original attachments",
        }),
        icon: "arrow-redo-outline",
        iconColor: palette.primary,
      },
    ],
    [palette.primary, t],
  );

  const handleEditActiveChip = useCallback(
    (chip: { bucket: RecipientBucket; index: number; recipient: MailAddress }) => {
      const text = formatRecipientEditableText(chip.recipient);
      if (chip.bucket === "to") {
        setTo((prev) => prev.filter((_, i) => i !== chip.index));
      } else if (chip.bucket === "cc") {
        setCcExpanded(true);
        setCc((prev) => prev.filter((_, i) => i !== chip.index));
      } else {
        setCcExpanded(true);
        setBcc((prev) => prev.filter((_, i) => i !== chip.index));
      }
      scheduleAutoSave();
      requestAnimationFrame(() => {
        if (chip.bucket === "to") toRef.current?.editText(text);
        else if (chip.bucket === "cc") ccRef.current?.editText(text);
        else bccRef.current?.editText(text);
      });
    },
    [scheduleAutoSave],
  );

  const handleMoveActiveChip = useCallback(
    (
      chip: { bucket: RecipientBucket; index: number; recipient: MailAddress },
      target: RecipientBucket,
    ) => {
      const next = moveRecipientBetweenBuckets(
        { to: stateRef.current.to, cc: stateRef.current.cc, bcc: stateRef.current.bcc },
        chip.bucket,
        chip.index,
        target,
      );
      setTo(next.to);
      setCc(next.cc);
      setBcc(next.bcc);
      if (target === "cc" || target === "bcc") {
        setCcExpanded(true);
      }
      scheduleAutoSave();
    },
    [scheduleAutoSave],
  );

  const handleRemoveActiveChip = useCallback(
    (chip: { bucket: RecipientBucket; index: number }) => {
      if (chip.bucket === "to") {
        setTo((prev) => prev.filter((_, i) => i !== chip.index));
      } else if (chip.bucket === "cc") {
        setCc((prev) => prev.filter((_, i) => i !== chip.index));
      } else {
        setBcc((prev) => prev.filter((_, i) => i !== chip.index));
      }
      scheduleAutoSave();
    },
    [scheduleAutoSave],
  );

  const attachmentQuotaTone = useMemo(
    () =>
      classifyAttachmentQuotaTone(
        totalAttachmentBytes,
        attachmentPolicyQuery.data?.maxTotalBytes ?? 0,
      ),
    [attachmentPolicyQuery.data?.maxTotalBytes, totalAttachmentBytes],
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
  const bodyPlaceholderText = t("compose:bodyPlaceholder", {
    defaultValue: "Write your message…",
  });
  const canSubmitSend =
    Boolean(draftId) && !loading && !sending && !closing && !attaching;
  const fieldsLoading = loading && !isNewBlankDraft;
  const showNativePlaceholderOverlay =
    !editorReady && !domLoadFailed && !loadError;

  // Watchdog: fall back to native plain-text input if WebView DOM never becomes ready
  useEffect(() => {
    if (!domMounted || fieldsLoading || editorReady || domLoadFailed) {
      return;
    }
    const watchdog = setTimeout(() => {
      setDomLoadFailed(true);
    }, 5000);
    return () => clearTimeout(watchdog);
  }, [domLoadFailed, domMounted, editorReady, fieldsLoading]);

  return (
    <View
      ref={containerRef}
      style={[styles.container, { backgroundColor: palette.surface }]}
      onLayout={() => {
        if (Platform.OS === "ios") {
          containerRef.current?.measureInWindow((_x, y) => {
            if (Number.isFinite(y) && y >= 0) {
              setIosKeyboardOffset(Math.round(y));
            }
          });
        }
      }}
    >
    <KeyboardAvoidingView
      style={[
        styles.container,
        {
          backgroundColor: palette.surface,
          paddingBottom: Platform.OS === "android" ? androidKeyboardHeight : 0,
        },
      ]}
      behavior={Platform.OS === "ios" ? "padding" : undefined}
      keyboardVerticalOffset={Platform.OS === "ios" ? iosKeyboardOffset : 0}
    >
      {/* Top Modal Header */}
      <View
        style={[
          styles.topBar,
          {
            paddingTop: topPad,
            backgroundColor: palette.surface,
          },
        ]}
      >
        <GlassButton
          compact
          variant="nav"
          disabled={closing || sending}
          onPress={() => void handleClose()}
          accessibilityLabel={t("common:close", { defaultValue: "Close" })}
          icon={<Ionicons name="close" size={20} color={palette.text} />}
        />

        <View style={styles.titleBlock}>
          {canSwitchReplyKind ? (
            <Pressable
              disabled={closing || sending || switchingKind || loading}
              onPress={() => {
                Keyboard.dismiss();
                setKindPickerOpen(true);
              }}
              accessibilityRole="button"
              accessibilityLabel={t("compose:switchModeTitle", {
                defaultValue: "Switch reply or forward mode",
              })}
              style={({ pressed }) => [
                styles.titleSwitchPill,
                pressed
                  ? { backgroundColor: palette.surfaceMuted }
                  : undefined,
              ]}
            >
              <Text
                style={[styles.titleText, { color: palette.text }]}
                numberOfLines={1}
              >
                {headerTitle}
              </Text>
              <Ionicons
                name="chevron-down"
                size={14}
                color={palette.textMuted}
              />
            </Pressable>
          ) : (
            <Text
              style={[styles.titleText, { color: palette.text }]}
              numberOfLines={1}
            >
              {headerTitle}
            </Text>
          )}
          {switchingKind ? (
            <Text style={[styles.savingText, { color: palette.textSubtle }]}>
              {t("compose:switchingMode", { defaultValue: "Switching…" })}
            </Text>
          ) : saving ? (
            <Text style={[styles.savingText, { color: palette.textSubtle }]}>
              {t("compose:saving", { defaultValue: "Saving…" })}
            </Text>
          ) : fieldsLoading ? (
            <Text style={[styles.savingText, { color: palette.textSubtle }]}>
              {t("compose:preparingDraft", { defaultValue: "Preparing…" })}
            </Text>
          ) : null}
        </View>

        <View style={styles.topRightActions}>
          <GlassButton
            compact
            variant="nav"
            disabled={closing || sending || !draftId}
            onPress={() => {
              Keyboard.dismiss();
              setMoreMenuOpen(true);
            }}
            accessibilityLabel={t("compose:moreActions", {
              defaultValue: "More actions",
            })}
            icon={
              <Ionicons
                name="ellipsis-horizontal"
                size={19}
                color={palette.textMuted}
              />
            }
          />

          <GlassButton
            compact
            variant="primary"
            disabled={!canSubmitSend}
            onPress={handleSend}
            onLongPress={handleOpenScheduleSend}
            accessibilityLabel={t("compose:send", { defaultValue: "Send" })}
            icon={
              sending ? (
                <ActivityIndicator size="small" color={palette.primaryText} />
              ) : (
                <Ionicons
                  name="paper-plane"
                  size={16}
                  color={palette.primaryText}
                />
              )
            }
          />
        </View>
      </View>

      {loadError ? (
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
      ) : (
        <>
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
          excludedAddresses={excludedAddresses}
          onPressChip={(index, recipient) =>
            setActiveChip({ bucket: "to", index, recipient })
          }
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
              <GlassButton
                compact
                variant="ghost"
                onPress={() => setCcExpanded(true)}
                label={t("compose:ccBcc", { defaultValue: "Cc/Bcc" })}
                accessibilityLabel={t("compose:ccBcc", {
                  defaultValue: "Cc/Bcc",
                })}
              />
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
              excludedAddresses={excludedAddresses}
              onPressChip={(index, recipient) =>
                setActiveChip({ bucket: "cc", index, recipient })
              }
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
              excludedAddresses={excludedAddresses}
              onPressChip={(index, recipient) =>
                setActiveChip({ bucket: "bcc", index, recipient })
              }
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

              {nonInlineAttachments.map((att) => {
                const kind = classifyAttachmentKind(
                  att.fileName,
                  att.mediaType,
                );
                const visuals = getAttachmentVisuals(kind, isDark);
                const localThumbUri =
                  kind === "image" ? localAttachmentUriById[att.id] : undefined;
                const displayFilename = formatMiddleEllipsisFilename(
                  att.fileName,
                  24,
                );
                const isPreviewing = previewingAttachmentId === att.id;
                return (
                  <View
                    key={att.id}
                    style={[
                      styles.attChip,
                      {
                        backgroundColor: palette.surfaceMuted,
                      },
                    ]}
                  >
                    <Pressable
                      disabled={isPreviewing}
                      onPress={() => void handlePreviewAttachment(att)}
                      accessibilityRole="button"
                      accessibilityLabel={t("compose:previewAttachment", {
                        name: att.fileName,
                        defaultValue: `Preview ${att.fileName}`,
                      })}
                      style={({ pressed }) => [
                        styles.attPreviewPress,
                        pressed ? { opacity: 0.72 } : undefined,
                      ]}
                    >
                      {isPreviewing ? (
                        <View
                          style={[
                            styles.attIconBadge,
                            { backgroundColor: visuals.bg },
                          ]}
                        >
                          <ActivityIndicator
                            size="small"
                            color={visuals.fg}
                          />
                        </View>
                      ) : localThumbUri ? (
                        <Image
                          source={{ uri: localThumbUri }}
                          style={styles.attThumb}
                          resizeMode="cover"
                        />
                      ) : (
                        <View
                          style={[
                            styles.attIconBadge,
                            { backgroundColor: visuals.bg },
                          ]}
                        >
                          <Ionicons
                            name={visuals.iconName}
                            size={17}
                            color={visuals.fg}
                          />
                        </View>
                      )}
                      <View style={styles.attMeta}>
                        <Text
                          style={[styles.attName, { color: palette.text }]}
                          numberOfLines={1}
                        >
                          {displayFilename}
                        </Text>
                        <Text
                          style={[styles.attSize, { color: palette.textSubtle }]}
                          numberOfLines={1}
                        >
                          {att.origin === "forwarded"
                            ? `${formatBytes(att.size)} · ${t(
                                "compose:forwardedAttachmentBadge",
                                { defaultValue: "Forwarded" },
                              )}`
                            : formatBytes(att.size)}
                        </Text>
                      </View>
                    </Pressable>
                    <Pressable
                      onPress={() => void handleRemoveAttachment(att.id)}
                      hitSlop={6}
                      accessibilityRole="button"
                      accessibilityLabel={t("compose:removeAttachment", {
                        defaultValue: "Remove attachment",
                      })}
                    >
                      <Ionicons
                        name="close-circle"
                        size={18}
                        color={palette.textSubtle}
                      />
                    </Pressable>
                  </View>
                );
              })}
            </ScrollView>

            {attachmentPolicyQuery.data && nonInlineAttachments.length >= 1 ? (
              <Text
                style={[
                  styles.attPolicyHint,
                  {
                    color:
                      attachmentQuotaTone === "destructive"
                        ? palette.destructive
                        : attachmentQuotaTone === "warning"
                          ? palette.warning
                          : palette.textSubtle,
                  },
                ]}
              >
                {t("compose:attachmentQuota", {
                  count: nonInlineAttachments.length,
                  used: formatBytes(totalAttachmentBytes),
                  max: formatBytes(attachmentPolicyQuery.data.maxTotalBytes),
                  defaultValue: `${nonInlineAttachments.length} attachment(s) · ${formatBytes(totalAttachmentBytes)} / ${formatBytes(attachmentPolicyQuery.data.maxTotalBytes)}`,
                })}
              </Text>
            ) : null}
          </View>
        ) : attachmentPolicyQuery.data &&
          inlineAttachments.length > 0 &&
          attachmentQuotaTone !== "normal" ? (
          <View
            style={[
              styles.attachmentsSection,
              { borderBottomColor: palette.listDivider },
            ]}
          >
            <Text
              style={[
                styles.attPolicyHint,
                {
                  color:
                    attachmentQuotaTone === "destructive"
                      ? palette.destructive
                      : palette.warning,
                },
              ]}
            >
              {t("compose:inlineImageQuota", {
                count: inlineAttachments.length,
                used: formatBytes(totalAttachmentBytes),
                max: formatBytes(attachmentPolicyQuery.data.maxTotalBytes),
                defaultValue: `${inlineAttachments.length} inline image(s) · ${formatBytes(totalAttachmentBytes)} / ${formatBytes(attachmentPolicyQuery.data.maxTotalBytes)}`,
              })}
            </Text>
          </View>
        ) : null}

        {/* TipTap DOM Rich-Text Body Editor (deferred past modal slide transition for 60fps open) */}
        <View style={styles.bodyEditorWrap}>
          {showNativePlaceholderOverlay ? (
            <Pressable
              onPress={() => {
                pendingBodyFocusRef.current = true;
                if (editorReady) {
                  editorRef.current?.focusEditor();
                }
              }}
              style={[
                styles.nativeBodyOverlay,
                { backgroundColor: palette.surface },
              ]}
            >
              {fieldsLoading ? (
                <View style={styles.inlineBodyLoader}>
                  <ActivityIndicator size="small" color={palette.primary} />
                </View>
              ) : (
                <Text
                  style={[
                    styles.nativeBodyPlaceholder,
                    { color: palette.textSubtle },
                  ]}
                >
                  {bodyPlaceholderText}
                </Text>
              )}
            </Pressable>
          ) : null}

          {domMounted && !fieldsLoading ? (
            <ComposeEditorBoundary
              forceFallback={domLoadFailed}
              getFallbackHtml={() => stateRef.current.bodyHtml}
              placeholder={bodyPlaceholderText}
              textColor={palette.text}
              placeholderColor={palette.textSubtle}
              onFallbackChange={(html) => {
                bodyModifiedRef.current = true;
                setEditorReady(true);
                setBodyHtml(html);
                scheduleAutoSave();
              }}
            >
              <MailBodyDomEditor
                ref={editorRef}
                dom={{
                  scrollEnabled: false,
                  useExpoDOMWebView: true,
                  unstable_useExpoModulesBridge: false,
                  keyboardDisplayRequiresUserAction: false,
                  onError: () => setDomLoadFailed(true),
                  onHttpError: () => setDomLoadFailed(true),
                  containerStyle: {
                    width: "100%",
                    minHeight: editorContentHeight,
                  },
                  style: {
                    width: "100%",
                    height: editorContentHeight,
                    backgroundColor: "transparent",
                  },
                }}
                initialHtml={initialEditorHtml}
                draftKind={draftKind}
                placeholder={bodyPlaceholderText}
                expandQuoteLabel={t("compose:expandQuote", {
                  defaultValue: "Show quoted text",
                })}
                isDark={isDark}
                palette={editorPalette}
                onBodyChange={(html) => {
                  bodyModifiedRef.current = true;
                  setBodyHtml(html);
                  scheduleAutoSave();
                }}
                onFormatStateChange={setFormats}
                onContentHeightChange={(nextHeight) => {
                  const clamped = Math.max(280, Math.ceil(nextHeight));
                  setEditorContentHeight((prev) =>
                    Math.abs(prev - clamped) >= 2 ? clamped : prev,
                  );
                }}
                onEditorReady={() => {
                  setEditorReady(true);
                  if (Object.keys(cidPreviewsRef.current).length > 0) {
                    editorRef.current?.upsertCidPreviews(
                      JSON.stringify(cidPreviewsRef.current),
                    );
                  }
                  if (
                    stateRef.current.bodyHtml &&
                    stateRef.current.bodyHtml !== "<p></p>" &&
                    stateRef.current.bodyHtml !== initialEditorHtml
                  ) {
                    editorRef.current?.replaceHtml(stateRef.current.bodyHtml);
                  }
                  if (pendingBodyFocusRef.current) {
                    pendingBodyFocusRef.current = false;
                    editorRef.current?.focusEditor();
                  }
                }}
              />
            </ComposeEditorBoundary>
          ) : null}
        </View>
      </ScrollView>

      {/* Single-Row Keyboard Toolbar */}
      <ComposeToolbar
        formats={formats}
        keyboardVisible={keyboardVisible}
        attaching={attaching || !draftId}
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
        onManageSignatures={() => void handleManageSignatures()}
        onPickFile={() => void handlePickFile()}
        onPickPhoto={() => void handlePickPhoto()}
        onInsertInlineImage={() => void handleInsertInlinePhoto()}
        canInsertInlineImage={!domLoadFailed}
        onTakePhoto={() => void handleTakePhoto()}
        onDismissKeyboard={() => {
          Keyboard.dismiss();
          editorRef.current?.blurEditor();
        }}
      />
        </>
      )}

      {/* Compose Overflow Actions Sheet (decouples destructive discard from Send) */}
      <BottomSheetModal
        visible={moreMenuOpen}
        onClose={() => setMoreMenuOpen(false)}
        title={t("compose:moreActions", { defaultValue: "More actions" })}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      >
        {({ closeThen }) => (
          <View style={styles.sheetList}>
            {canSwitchReplyKind ? (
              <Pressable
                onPress={() => closeThen(() => setKindPickerOpen(true))}
                style={({ pressed }) => [
                  styles.sheetRow,
                  pressed
                    ? { backgroundColor: palette.surfaceMuted }
                    : undefined,
                ]}
              >
                <View style={styles.sheetActionLeft}>
                  <Ionicons
                    name="swap-horizontal-outline"
                    size={19}
                    color={palette.primary}
                  />
                  <Text
                    style={[styles.sheetRowPrimary, { color: palette.text }]}
                  >
                    {t("compose:switchModeMenuAction", {
                      defaultValue: "Switch reply / forward mode…",
                    })}
                  </Text>
                </View>
              </Pressable>
            ) : null}
            <Pressable
              onPress={() => closeThen(() => handleOpenScheduleSend())}
              style={({ pressed }) => [
                styles.sheetRow,
                pressed
                  ? { backgroundColor: palette.surfaceMuted }
                  : undefined,
              ]}
            >
              <View style={styles.sheetActionLeft}>
                <Ionicons
                  name="time-outline"
                  size={19}
                  color={palette.primary}
                />
                <Text
                  style={[styles.sheetRowPrimary, { color: palette.text }]}
                >
                  {t("compose:schedule.menuAction", {
                    defaultValue: "Schedule send…",
                  })}
                </Text>
              </View>
            </Pressable>
            <Pressable
              onPress={() => closeThen(() => void handleClose())}
              style={({ pressed }) => [
                styles.sheetRow,
                pressed
                  ? { backgroundColor: palette.surfaceMuted }
                  : undefined,
              ]}
            >
              <View style={styles.sheetActionLeft}>
                <Ionicons
                  name="document-text-outline"
                  size={19}
                  color={palette.text}
                />
                <Text
                  style={[styles.sheetRowPrimary, { color: palette.text }]}
                >
                  {t("compose:saveAndClose", {
                    defaultValue: "Save draft & close",
                  })}
                </Text>
              </View>
            </Pressable>
            <Pressable
              onPress={() => closeThen(() => handleDiscard())}
              style={({ pressed }) => [
                styles.sheetRow,
                pressed
                  ? { backgroundColor: palette.destructiveBg }
                  : undefined,
              ]}
            >
              <View style={styles.sheetActionLeft}>
                <Ionicons
                  name="trash-outline"
                  size={19}
                  color={palette.destructive}
                />
                <Text
                  style={[
                    styles.sheetRowPrimary,
                    { color: palette.destructive },
                  ]}
                >
                  {t("compose:discard", { defaultValue: "Discard" })}
                </Text>
              </View>
            </Pressable>
          </View>
        )}
      </BottomSheetModal>

      <ScheduleSendSheet
        visible={scheduleSheetOpen}
        onClose={() => setScheduleSheetOpen(false)}
        weekStartsOn={settings?.settings.appearance.weekStartsOn ?? "monday"}
        onPickDate={(date) => {
          setScheduleSheetOpen(false);
          const committed = validateRecipientsForSend();
          if (!committed) return;
          confirmSubjectAndAttachmentsThenSend(committed, date.toISOString());
        }}
      />

      {/* Switch Reply / Reply All / Forward Mode Sheet */}
      {canSwitchReplyKind ? (
        <SettingsPickerSheet<"reply" | "replyAll" | "forward">
          visible={kindPickerOpen}
          onClose={() => setKindPickerOpen(false)}
          title={t("compose:switchModeTitle", {
            defaultValue: "Switch compose mode",
          })}
          subtitle={t("compose:switchModeSubtitle", {
            defaultValue: "Your written text will be preserved.",
          })}
          value={
            draftKind === "replyAll" || draftKind === "forward"
              ? draftKind
              : "reply"
          }
          options={composeKindOptions}
          closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
          onSelect={(nextKind) => handleSwitchDraftKind(nextKind)}
        />
      ) : null}

      {/* Recipient Chip Action Sheet */}
      <BottomSheetModal
        visible={activeChip !== null}
        onClose={() => setActiveChip(null)}
        title={
          activeChip?.recipient.name?.trim() ||
          activeChip?.recipient.address ||
          ""
        }
        subtitle={
          activeChip?.recipient.name?.trim()
            ? activeChip.recipient.address
            : undefined
        }
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      >
        {({ closeThen }) => {
          if (!activeChip) return null;
          const chip = activeChip;
          const validAddr = isValidEmailAddress(chip.recipient.address);
          const otherBuckets: RecipientBucket[] = (
            ["to", "cc", "bcc"] as const
          ).filter((b) => b !== chip.bucket);
          const bucketLabel = (b: RecipientBucket) =>
            b === "to"
              ? t("compose:recipientSheet.moveToTo", {
                  defaultValue: "Move to To",
                })
              : b === "cc"
                ? t("compose:recipientSheet.moveToCc", {
                    defaultValue: "Move to Cc",
                  })
                : t("compose:recipientSheet.moveToBcc", {
                    defaultValue: "Move to Bcc",
                  });
          return (
            <View style={styles.recipientSheetBody}>
              <View
                style={[
                  styles.recipientAddressCard,
                  {
                    backgroundColor: validAddr
                      ? palette.surfaceMuted
                      : palette.destructiveBg,
                  },
                ]}
              >
                <Text
                  selectable
                  style={[
                    styles.recipientFullAddress,
                    {
                      color: validAddr ? palette.text : palette.destructive,
                    },
                  ]}
                >
                  {chip.recipient.address}
                </Text>
                {!validAddr ? (
                  <Text
                    style={[
                      styles.recipientInvalidHint,
                      { color: palette.destructive },
                    ]}
                  >
                    {t("compose:recipientSheet.invalidAddress", {
                      defaultValue: "This email address format looks invalid.",
                    })}
                  </Text>
                ) : null}
              </View>

              <View
                style={[
                  styles.senderTray,
                  { backgroundColor: palette.surfaceMuted },
                ]}
              >
                <Pressable
                  onPress={() =>
                    closeThen(() => {
                      mobileClient.copyToClipboard(chip.recipient.address);
                      showToast(
                        t("compose:recipientSheet.copiedToast", {
                          defaultValue: "Email address copied",
                        }),
                      );
                    })
                  }
                  style={({ pressed }) => [
                    styles.sheetRow,
                    pressed
                      ? { backgroundColor: palette.rowPressBg }
                      : undefined,
                  ]}
                >
                  <View style={styles.sheetActionLeft}>
                    <Ionicons
                      name="copy-outline"
                      size={19}
                      color={palette.primary}
                    />
                    <Text
                      style={[styles.sheetRowPrimary, { color: palette.text }]}
                    >
                      {t("compose:recipientSheet.copyAddress", {
                        defaultValue: "Copy email address",
                      })}
                    </Text>
                  </View>
                </Pressable>

                <Pressable
                  onPress={() => closeThen(() => handleEditActiveChip(chip))}
                  style={({ pressed }) => [
                    styles.sheetRow,
                    pressed
                      ? { backgroundColor: palette.rowPressBg }
                      : undefined,
                  ]}
                >
                  <View style={styles.sheetActionLeft}>
                    <Ionicons
                      name="create-outline"
                      size={19}
                      color={palette.primary}
                    />
                    <Text
                      style={[styles.sheetRowPrimary, { color: palette.text }]}
                    >
                      {t("compose:recipientSheet.editAddress", {
                        defaultValue: "Edit address",
                      })}
                    </Text>
                  </View>
                </Pressable>

                {otherBuckets.map((targetBucket) => (
                  <Pressable
                    key={targetBucket}
                    onPress={() =>
                      closeThen(() => handleMoveActiveChip(chip, targetBucket))
                    }
                    style={({ pressed }) => [
                      styles.sheetRow,
                      pressed
                        ? { backgroundColor: palette.rowPressBg }
                        : undefined,
                    ]}
                  >
                    <View style={styles.sheetActionLeft}>
                      <Ionicons
                        name="swap-horizontal-outline"
                        size={19}
                        color={palette.textMuted}
                      />
                      <Text
                        style={[
                          styles.sheetRowPrimary,
                          { color: palette.text },
                        ]}
                      >
                        {bucketLabel(targetBucket)}
                      </Text>
                    </View>
                  </Pressable>
                ))}

                <Pressable
                  onPress={() => closeThen(() => handleRemoveActiveChip(chip))}
                  style={({ pressed }) => [
                    styles.sheetRow,
                    pressed
                      ? { backgroundColor: palette.destructiveBg }
                      : undefined,
                  ]}
                >
                  <View style={styles.sheetActionLeft}>
                    <Ionicons
                      name="trash-outline"
                      size={19}
                      color={palette.destructive}
                    />
                    <Text
                      style={[
                        styles.sheetRowPrimary,
                        { color: palette.destructive },
                      ]}
                    >
                      {t("compose:recipientSheet.remove", {
                        defaultValue: "Remove recipient",
                      })}
                    </Text>
                  </View>
                </Pressable>
              </View>
            </View>
          );
        }}
      </BottomSheetModal>

      {/* Sender / Alias Picker Modal */}
      <BottomSheetModal
        visible={senderModalOpen}
        onClose={() => setSenderModalOpen(false)}
        title={t("compose:chooseSender", { defaultValue: "Choose sender" })}
        closeAccessibilityLabel={t("common:close", { defaultValue: "Close" })}
      >
        {({ closeThen }) => (
          <ScrollView
            style={styles.sheetList}
            contentContainerStyle={styles.senderSheetContent}
            showsVerticalScrollIndicator={false}
          >
            <View
              style={[
                styles.senderTray,
                { backgroundColor: palette.surfaceMuted },
              ]}
            >
              {senderOptions.map((option) => {
                const selected = option.key === currentSenderOption?.key;
                return (
                  <Pressable
                    key={option.key}
                    onPress={() =>
                      closeThen(() => void handleSelectSender(option))
                    }
                    accessibilityRole="radio"
                    accessibilityState={{ checked: selected }}
                    style={({ pressed }) => [
                      styles.sheetRow,
                      selected
                        ? {
                            backgroundColor: palette.isDark
                              ? palette.selectionBg
                              : palette.surface,
                            borderColor: palette.controlActiveBorder,
                          }
                        : pressed
                          ? { backgroundColor: palette.rowPressBg }
                          : undefined,
                    ]}
                  >
                    <View style={styles.sheetRowText}>
                      <Text
                        style={[
                          styles.sheetRowPrimary,
                          {
                            color: palette.text,
                            fontWeight: selected ? "600" : "500",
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
                    <View
                      style={[
                        styles.senderRadioCircle,
                        selected
                          ? {
                              backgroundColor: palette.primary,
                              borderColor: palette.primary,
                            }
                          : { borderColor: palette.border },
                      ]}
                    >
                      {selected ? (
                        <Ionicons
                          name="checkmark"
                          size={14}
                          color={palette.onBrand}
                        />
                      ) : null}
                    </View>
                  </Pressable>
                );
              })}
            </View>
          </ScrollView>
        )}
      </BottomSheetModal>
    </KeyboardAvoidingView>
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
    gap: 10,
  },
  titleBlock: {
    flex: 1,
    alignItems: "center",
  },
  titleSwitchPill: {
    flexDirection: "row",
    alignItems: "center",
    gap: 4,
    paddingHorizontal: 10,
    paddingVertical: 4,
    borderRadius: 999,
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
  bodyEditorWrap: {
    position: "relative",
    width: "100%",
    minHeight: 280,
    flexGrow: 1,
  },
  nativeBodyOverlay: {
    position: "absolute",
    top: 0,
    left: 0,
    right: 0,
    minHeight: 280,
    paddingHorizontal: 16,
    paddingTop: 14,
    zIndex: 2,
  },
  nativeBodyPlaceholder: {
    fontSize: 16,
    lineHeight: 24,
  },
  inlineBodyLoader: {
    paddingTop: 28,
    alignItems: "center",
  },
  sheetActionLeft: {
    flexDirection: "row",
    alignItems: "center",
    gap: 12,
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
    paddingLeft: 8,
    paddingRight: 8,
    paddingVertical: 7,
    borderRadius: 14,
    gap: 8,
    maxWidth: 248,
    elevation: 0,
  },
  attPreviewPress: {
    flexDirection: "row",
    alignItems: "center",
    gap: 8,
    flexShrink: 1,
  },
  attIconBadge: {
    width: 34,
    height: 34,
    borderRadius: 9,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
  },
  attThumb: {
    width: 34,
    height: 34,
    borderRadius: 9,
    flexShrink: 0,
  },
  attMeta: {
    flexShrink: 1,
  },
  attName: {
    fontSize: 13.5,
    fontWeight: "600",
  },
  attSize: {
    fontSize: 11.5,
    marginTop: 1,
  },
  attPolicyHint: {
    fontSize: 12,
    fontWeight: "500",
    paddingHorizontal: 16,
    marginTop: 6,
    fontVariant: ["tabular-nums"],
  },
  recipientSheetBody: {
    paddingHorizontal: 14,
    paddingBottom: 8,
    gap: 12,
  },
  recipientAddressCard: {
    borderRadius: 14,
    paddingHorizontal: 14,
    paddingVertical: 11,
    gap: 4,
  },
  recipientFullAddress: {
    fontSize: 14.5,
    fontWeight: "600",
  },
  recipientInvalidHint: {
    fontSize: 12.5,
    fontWeight: "500",
  },
  sheetList: {
    paddingHorizontal: 14,
  },
  senderSheetContent: {
    paddingTop: 2,
    paddingBottom: 6,
  },
  senderTray: {
    borderRadius: 16,
    padding: 6,
    gap: 4,
  },
  sheetRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 12,
    paddingVertical: 11,
    borderRadius: 12,
    borderWidth: 1,
    borderColor: "transparent",
    gap: 10,
  },
  senderRadioCircle: {
    width: 22,
    height: 22,
    borderRadius: 11,
    borderWidth: 1.5,
    alignItems: "center",
    justifyContent: "center",
    flexShrink: 0,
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
