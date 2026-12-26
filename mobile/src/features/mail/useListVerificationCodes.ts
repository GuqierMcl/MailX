import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Platform } from "react-native";
import { useQueries, useQueryClient } from "@tanstack/react-query";
import * as Haptics from "expo-haptics";
import { useTranslation } from "react-i18next";

import type {
  EmailSummary,
  VerificationCodeStatus,
} from "@mailx/generated/accounts";

import { mobileClient } from "@/lib/mobile-client";
import { useMailxApp } from "@/state/app-context";

const COPIED_DURATION_MS = 2000;
const MAX_VISIBLE_TARGETS = 16;

export interface VerificationTarget {
  emailId: string;
  bodyState: EmailSummary["bodyState"];
}

export interface ReadyVerificationCode {
  code: string;
  recognitionId: string;
}

export function readyVerificationCode(
  status: VerificationCodeStatus | undefined,
): ReadyVerificationCode | null {
  return status?.state === "ready" && status.code && status.recognitionId
    ? { code: status.code, recognitionId: status.recognitionId }
    : null;
}

export interface ListVerificationCodesController {
  status: (emailId: string) => VerificationCodeStatus | undefined;
  copy: (emailId: string, recognitionId: string) => Promise<void>;
  busy: (emailId: string) => boolean;
  copied: (emailId: string, recognitionId: string) => boolean;
  requestVisible: (targets: VerificationTarget[]) => void;
  /** Changes when OTP statuses, busy state, or copied state change (for FlashList extraData). */
  versionKey: string;
}

function createRequestLimiter(maxConcurrent = 2) {
  let active = 0;
  const queue: (() => void)[] = [];
  const pump = () => {
    while (active < maxConcurrent && queue.length > 0) {
      queue.shift()?.();
    }
  };
  return <T,>(work: () => Promise<T>, signal?: AbortSignal): Promise<T> =>
    new Promise((resolve, reject) => {
      queue.push(() => {
        if (signal?.aborted) {
          reject(new Error("Aborted"));
          return;
        }
        active += 1;
        void Promise.resolve()
          .then(() => {
            if (signal?.aborted) throw new Error("Aborted");
            return work();
          })
          .then(resolve, reject)
          .finally(() => {
            active -= 1;
            pump();
          });
      });
      pump();
    });
}

/**
 * List-level verification code controller mirroring Desktop `useVerificationCodes`:
 * queries visible non-localOnly rows through a 2-concurrency limiter (Rust core
 * short-circuits non-candidate subjects without network fetches) and handles
 * one-tap copy, clipboard write, haptics, and optional mark-read / trash + undo.
 */
export function useListVerificationCodes(
  enabled: boolean,
): ListVerificationCodesController {
  const { t } = useTranslation();
  const { settings, showToast } = useMailxApp();
  const queryClient = useQueryClient();

  const [visibleTargets, setVisibleTargets] = useState<VerificationTarget[]>(
    [],
  );
  const [busyIds, setBusyIds] = useState<Set<string>>(() => new Set());
  const [copiedKeys, setCopiedKeys] = useState<Set<string>>(() => new Set());

  const limiter = useMemo(() => createRequestLimiter(2), []);
  const busyRef = useRef<Set<string>>(new Set());
  const unmountedRef = useRef(false);
  const timersRef = useRef<Map<string, ReturnType<typeof setTimeout>>>(
    new Map(),
  );

  useEffect(() => {
    unmountedRef.current = false;
    const timers = timersRef.current;
    return () => {
      unmountedRef.current = true;
      timers.forEach((timer) => clearTimeout(timer));
      timers.clear();
    };
  }, []);

  const requestVisible = useCallback((next: VerificationTarget[]) => {
    const capped = next.slice(0, MAX_VISIBLE_TARGETS);
    setVisibleTargets((current) => {
      if (
        current.length === capped.length &&
        current.every(
          (item, idx) =>
            item.emailId === capped[idx]?.emailId &&
            item.bodyState === capped[idx]?.bodyState,
        )
      ) {
        return current;
      }
      return capped;
    });
  }, []);

  const queries = useQueries({
    queries: enabled
      ? visibleTargets.map((target) => ({
          queryKey: ["otpStatus", target.emailId, target.bodyState],
          queryFn: ({ signal }: { signal: AbortSignal }) =>
            limiter(
              () => mobileClient.verificationCodeStatus(target.emailId, true),
              signal,
            ),
          staleTime: 30_000,
          gcTime: 5 * 60_000,
          retry: false,
        }))
      : [],
  });

  const dataKey = queries
    .map((q) => `${q.dataUpdatedAt}:${q.data?.state ?? ""}`)
    .join("|");

  const statusMap = useMemo(() => {
    const map = new Map<string, VerificationCodeStatus | undefined>();
    visibleTargets.forEach((target, idx) => {
      map.set(target.emailId, queries[idx]?.data);
    });
    return map;
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `dataKey` tracks query result changes
  }, [visibleTargets, dataKey]);

  const invalidateAfterCopy = useCallback(
    (emailId?: string) => {
      void queryClient.invalidateQueries({ queryKey: ["emails"] });
      void queryClient.invalidateQueries({ queryKey: ["folders"] });
      void queryClient.invalidateQueries({ queryKey: ["tags"] });
      void queryClient.invalidateQueries({ queryKey: ["conversation"] });
      if (emailId) {
        void queryClient.invalidateQueries({
          queryKey: ["emailDetail", emailId],
        });
      }
    },
    [queryClient],
  );

  const copy = useCallback(
    async (emailId: string, recognitionId: string) => {
      if (busyRef.current.has(emailId)) return;
      busyRef.current.add(emailId);
      setBusyIds(new Set(busyRef.current));

      try {
        const trashAfterCopy =
          settings?.settings.mail.trashVerificationMailAfterCopy ?? false;
        const markReadAfterCopy =
          settings?.settings.mail.markVerificationMailReadAfterCopy ?? false;
        const res = await mobileClient.verificationCodeCopy(
          emailId,
          recognitionId,
          trashAfterCopy,
          markReadAfterCopy,
        );
        mobileClient.copyToClipboard(res.code);
        if (Platform.OS === "ios") {
          void Haptics.notificationAsync(
            Haptics.NotificationFeedbackType.Success,
          );
        }

        if (!unmountedRef.current) {
          const key = `${emailId}:${recognitionId}`;
          const existingTimer = timersRef.current.get(key);
          if (existingTimer) clearTimeout(existingTimer);
          setCopiedKeys((prev) => {
            const next = new Set(prev);
            next.add(key);
            return next;
          });
          timersRef.current.set(
            key,
            setTimeout(() => {
              timersRef.current.delete(key);
              if (unmountedRef.current) return;
              setCopiedKeys((prev) => {
                if (!prev.has(key)) return prev;
                const next = new Set(prev);
                next.delete(key);
                return next;
              });
            }, COPIED_DURATION_MS),
          );
        }

        if (res.outcome.cleanup === "queued" && res.outcome.deletion) {
          const batchId = res.outcome.deletion.batchId;
          invalidateAfterCopy(emailId);
          showToast(
            t("mail:verificationCode.copiedAndTrashed", {
              defaultValue: "Code copied and moved to Trash",
            }),
            {
              onUndo: async () => {
                await mobileClient.verificationCodeUndoDelete(batchId);
                invalidateAfterCopy(emailId);
              },
            },
          );
        } else {
          if (res.outcome.markedRead) {
            invalidateAfterCopy(emailId);
          }
          showToast(
            t("mail:verificationCode.copiedToast", {
              code: res.code,
              defaultValue: `Copied code ${res.code}`,
            }),
          );
        }
      } catch {
        // Reading-first: silently absorb failures so mail list browsing stays uninterrupted.
      } finally {
        busyRef.current.delete(emailId);
        if (!unmountedRef.current) {
          setBusyIds(new Set(busyRef.current));
        }
      }
    },
    [invalidateAfterCopy, settings, showToast, t],
  );

  const status = useCallback(
    (emailId: string) => statusMap.get(emailId),
    [statusMap],
  );
  const busy = useCallback((emailId: string) => busyIds.has(emailId), [busyIds]);
  const copied = useCallback(
    (emailId: string, recognitionId: string) =>
      copiedKeys.has(`${emailId}:${recognitionId}`),
    [copiedKeys],
  );

  const versionKey = `${dataKey}#${Array.from(busyIds).join(",")}#${Array.from(copiedKeys).join(",")}`;

  return useMemo(
    () => ({
      status,
      copy,
      busy,
      copied,
      requestVisible,
      versionKey,
    }),
    [status, copy, busy, copied, requestVisible, versionKey],
  );
}
