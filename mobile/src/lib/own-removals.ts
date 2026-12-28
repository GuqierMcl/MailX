import type { EmailSummary, ThreadOrder } from "@mailx/generated/accounts";

import { neighborMessageAfterRemoval } from "@/lib/conversation-state";

export const OWN_REMOVAL_TTL_MS = 60_000;

export function rememberUserRemovedIds(
  store: Map<string, number>,
  ids: readonly string[],
  nowMs = Date.now(),
): void {
  for (const [id, expiresAt] of store.entries()) {
    if (expiresAt <= nowMs) {
      store.delete(id);
    }
  }
  for (const id of ids) {
    if (id) {
      store.set(id, nowMs + OWN_REMOVAL_TTL_MS);
    }
  }
}

export function wasRemovedByUser(
  store: ReadonlyMap<string, number>,
  id: string,
  nowMs = Date.now(),
): boolean {
  const expiresAt = store.get(id);
  return expiresAt !== undefined && expiresAt > nowMs;
}

export type SyncLossResolution =
  | { action: "stay" }
  | { action: "switch"; nextId: string; notifyServerRemoved: boolean }
  | { action: "close"; notifyServerRemoved: boolean };

/**
 * Mirrors PR #857 reader sync-loss resolution:
 * - If the active message is still present (not reported missing), stay put.
 * - If gone on the server (not removed by the user in MailX), switch to a
 *   neighbor in the conversation when one remains or close the reader, and
 *   surface a single quiet explanation toast.
 * - If removed by the user's own action, never show a spurious server-removal toast.
 */
export function resolveReaderAfterSyncLoss(args: {
  activeId: string;
  activeMissing: boolean;
  previousThreadMessages: readonly EmailSummary[];
  latestThreadMessages: readonly EmailSummary[];
  removedByUser: boolean;
  threadOrder?: ThreadOrder;
}): SyncLossResolution {
  const {
    activeId,
    activeMissing,
    previousThreadMessages,
    latestThreadMessages,
    removedByUser,
    threadOrder = "oldestFirst",
  } = args;
  if (!activeId || !activeMissing) {
    return { action: "stay" };
  }
  const survivingIds = new Set(latestThreadMessages.map((m) => m.id));
  const candidateFromPrevious = neighborMessageAfterRemoval(
    previousThreadMessages,
    activeId,
    threadOrder,
  );
  if (candidateFromPrevious && survivingIds.has(candidateFromPrevious.id)) {
    return {
      action: "switch",
      nextId: candidateFromPrevious.id,
      notifyServerRemoved: !removedByUser,
    };
  }
  const fallbackSurviving = latestThreadMessages.find((m) => m.id !== activeId);
  if (fallbackSurviving) {
    return {
      action: "switch",
      nextId: fallbackSurviving.id,
      notifyServerRemoved: !removedByUser,
    };
  }
  return {
    action: "close",
    notifyServerRemoved: !removedByUser,
  };
}
