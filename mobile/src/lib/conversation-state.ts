import type {
  EmailSummary,
  ThreadExpand,
  ThreadOrder,
} from "@mailx/generated/accounts";

export type ReaderViewMode = "single" | "thread";

/** Mobile memory cap on simultaneously mounted WebView body cards. */
export const MAX_MOBILE_EXPANDED_CARDS = 4;

/** Minimum consecutive collapsed non-boundary rows before folding into one pill. */
export const MIN_FOLDED_MIDDLE_RUN = 3;

export type ThreadStreamItem =
  | { kind: "message"; message: EmailSummary; index: number }
  | { kind: "hidden"; messages: EmailSummary[]; startIndex: number };

/**
 * Computes initial expanded card IDs in recency order (oldest expanded first,
 * anchor last so it is never the first evicted).
 *
 * Mobile defaults to expanding unread messages + the entry/latest anchor,
 * bounded to `MAX_MOBILE_EXPANDED_CARDS` to keep active WebViews lightweight.
 */
export function initialMobileExpandedOrder(
  messages: readonly EmailSummary[],
  entryId: string,
  preferEntry = true,
  maxExpanded = MAX_MOBILE_EXPANDED_CARDS,
  threadExpand: ThreadExpand = "unreadAndLatest",
): string[] {
  if (messages.length === 0) return [];
  if (messages.length === 1) return [messages[0].id];

  const cap = Math.max(1, maxExpanded);
  const hasEntry = messages.some((msg) => msg.id === entryId);
  const anchorId =
    preferEntry && hasEntry ? entryId : messages[messages.length - 1].id;

  const unreadNonAnchor = messages
    .filter((msg) => !msg.isRead && msg.id !== anchorId)
    .slice(-Math.max(0, cap - 1))
    .map((msg) => msg.id);

  if (threadExpand === "all" && unreadNonAnchor.length + 1 < cap) {
    const picked = new Set<string>([...unreadNonAnchor, anchorId]);
    const remainingSlots = cap - picked.size;
    const extraReadIds = messages
      .filter((msg) => !picked.has(msg.id))
      .slice(-remainingSlots)
      .map((msg) => msg.id);
    const expandedNonAnchorSet = new Set<string>([
      ...unreadNonAnchor,
      ...extraReadIds,
    ]);
    const orderedNonAnchor = messages
      .filter((msg) => expandedNonAnchorSet.has(msg.id))
      .map((msg) => msg.id);
    return [...orderedNonAnchor, anchorId].slice(-cap);
  }

  return [...unreadNonAnchor, anchorId].slice(-cap);
}

/**
 * Toggles a card's expanded state while enforcing the mobile WebView concurrency cap.
 * Expanding a new card beyond `maxExpanded` evicts the oldest expanded card.
 */
export function toggleMobileExpandedCard(
  expandedOrder: readonly string[],
  targetId: string,
  maxExpanded = MAX_MOBILE_EXPANDED_CARDS,
): string[] {
  const existingIndex = expandedOrder.indexOf(targetId);
  if (existingIndex >= 0) {
    return [
      ...expandedOrder.slice(0, existingIndex),
      ...expandedOrder.slice(existingIndex + 1),
    ];
  }
  const cap = Math.max(1, maxExpanded);
  const next = [...expandedOrder, targetId];
  return next.length > cap ? next.slice(next.length - cap) : next;
}

/** Ensures `targetId` is expanded and moved to most-recently-expanded position. */
export function ensureMobileCardExpanded(
  expandedOrder: readonly string[],
  targetId: string,
  maxExpanded = MAX_MOBILE_EXPANDED_CARDS,
): string[] {
  const without = expandedOrder.filter((id) => id !== targetId);
  const cap = Math.max(1, maxExpanded);
  const next = [...without, targetId];
  return next.length > cap ? next.slice(next.length - cap) : next;
}

export function orderThreadMessages(
  messages: readonly EmailSummary[],
  order: ThreadOrder,
): EmailSummary[] {
  return order === "newestFirst" ? [...messages].reverse() : [...messages];
}

/**
 * Builds the visible conversation stream, folding runs of `>= 3` consecutive
 * collapsed non-boundary middle messages into a single reveal pill.
 */
export function buildMobileThreadStream(
  orderedMessages: readonly EmailSummary[],
  expandedSet: ReadonlySet<string>,
  showAllMiddle: boolean,
  collapseLongThreads = true,
): ThreadStreamItem[] {
  if (orderedMessages.length === 0) return [];
  if (
    showAllMiddle ||
    !collapseLongThreads ||
    orderedMessages.length <= 4
  ) {
    return orderedMessages.map((message, index) => ({
      kind: "message",
      message,
      index,
    }));
  }

  const keep = new Array<boolean>(orderedMessages.length).fill(false);
  keep[0] = true;
  keep[orderedMessages.length - 1] = true;
  for (let i = 0; i < orderedMessages.length; i += 1) {
    if (expandedSet.has(orderedMessages[i].id)) {
      keep[i] = true;
      if (i > 0) keep[i - 1] = true;
      if (i + 1 < orderedMessages.length) keep[i + 1] = true;
    }
  }

  const items: ThreadStreamItem[] = [];
  let i = 0;
  while (i < orderedMessages.length) {
    if (keep[i]) {
      items.push({ kind: "message", message: orderedMessages[i], index: i });
      i += 1;
      continue;
    }
    const start = i;
    while (i < orderedMessages.length && !keep[i]) i += 1;
    const run = orderedMessages.slice(start, i);
    if (run.length >= MIN_FOLDED_MIDDLE_RUN) {
      items.push({ kind: "hidden", messages: run, startIndex: start });
    } else {
      for (let offset = 0; offset < run.length; offset += 1) {
        items.push({
          kind: "message",
          message: run[offset],
          index: start + offset,
        });
      }
    }
  }
  return items;
}

export function resolveInitialActiveMessageId(
  messages: readonly EmailSummary[],
  expandedSet: ReadonlySet<string>,
  entryId: string,
): string {
  const firstUnreadExpanded = messages.find(
    (msg) => expandedSet.has(msg.id) && !msg.isRead,
  );
  if (firstUnreadExpanded) return firstUnreadExpanded.id;
  if (messages.some((msg) => msg.id === entryId)) return entryId;
  return messages[messages.length - 1]?.id ?? entryId;
}

export function neighborMessageAfterRemoval(
  messages: readonly EmailSummary[],
  removedId: string,
  order: ThreadOrder,
): EmailSummary | null {
  const ordered = orderThreadMessages(messages, order);
  const idx = ordered.findIndex((msg) => msg.id === removedId);
  if (idx < 0) {
    return ordered[ordered.length - 1] ?? null;
  }
  const after = ordered.slice(idx + 1).find((msg) => msg.id !== removedId);
  if (after) return after;
  const before = ordered.slice(0, idx).filter((msg) => msg.id !== removedId);
  return before[before.length - 1] ?? null;
}

const SUBJECT_PREFIX_RE = /^(?:(?:re|fw|fwd|回复|答复|转发)\s*[:：]\s*)+/iu;

export function normalizeSubjectForComparison(subject: string): string {
  return subject
    .trim()
    .replace(SUBJECT_PREFIX_RE, "")
    .replace(/\s+/g, " ")
    .trim()
    .toLowerCase();
}

export function getDistinctCardSubject(
  cardSubject: string,
  threadTitle: string,
): string | null {
  const trimmed = cardSubject.trim();
  if (!trimmed) return null;
  const normCard = normalizeSubjectForComparison(trimmed);
  const normThread = normalizeSubjectForComparison(threadTitle);
  if (!normCard || normCard === normThread) return null;
  return trimmed;
}

const MAX_HEIGHT_CACHE_ENTRIES = 200;
const bodyHeightCache = new Map<string, number>();

export function makeBodyHeightCacheKey(
  emailId: string,
  darkMode: boolean,
  loadRemoteImages: boolean,
  foldQuotes = true,
): string {
  const base = `${emailId}:${darkMode ? "d" : "l"}:${loadRemoteImages ? "img" : "noimg"}`;
  return foldQuotes ? base : `${base}:expanded`;
}

export function getCachedMobileBodyHeight(key: string): number | null {
  const value = bodyHeightCache.get(key);
  if (value === undefined) return null;
  // Refresh LRU recency
  bodyHeightCache.delete(key);
  bodyHeightCache.set(key, value);
  return value;
}

export function setCachedMobileBodyHeight(key: string, height: number): void {
  if (!Number.isFinite(height) || height <= 0) return;
  const normalized = Math.max(36, Math.ceil(height));
  if (bodyHeightCache.has(key)) {
    bodyHeightCache.delete(key);
  } else if (bodyHeightCache.size >= MAX_HEIGHT_CACHE_ENTRIES) {
    const oldestKey = bodyHeightCache.keys().next().value;
    if (oldestKey !== undefined) {
      bodyHeightCache.delete(oldestKey);
    }
  }
  bodyHeightCache.set(key, normalized);
}

export function clearMobileBodyHeightCacheForTest(): void {
  bodyHeightCache.clear();
}

export const MIN_MOBILE_BODY_HEIGHT = 40;
export const MAX_MOBILE_BODY_HEIGHT = 16_000;
export const MOBILE_HEIGHT_DRIFT_WINDOW_MS = 2000;

export type MobileHeightGuardResult =
  | { accept: false }
  | { accept: true; height: number; locked: boolean };

/**
 * Guards an auto-sized mobile WebView body against layout feedback loops:
 * 1. Ignores `<= 1px` sub-pixel jitter.
 * 2. Detects `A <-> B` oscillation (3 full cycles) and locks at `Math.max(a, b)`.
 * 3. Detects rapid constant-step monotonic runaway drift (8 consecutive samples
 *    within `MOBILE_HEIGHT_DRIFT_WINDOW_MS`) without false-triggering on slow
 *    multi-image loads.
 * 4. Unlocks on container width change (`noteWidthChange`) and resets on
 *    document reload (`reset`).
 */
export function createMobileHeightGuard(now: () => number = () => Date.now()) {
  let history: { height: number; at: number }[] = [];
  let current: number | null = null;
  let locked = false;

  return {
    reset() {
      history = [];
      current = null;
      locked = false;
    },
    noteWidthChange() {
      locked = false;
      history = current !== null ? [{ height: current, at: now() }] : [];
    },
    isLocked() {
      return locked;
    },
    accept(next: number): MobileHeightGuardResult {
      if (locked) return { accept: false };
      if (!Number.isFinite(next) || next <= 0) return { accept: false };
      const normalized = Math.max(
        MIN_MOBILE_BODY_HEIGHT,
        Math.min(MAX_MOBILE_BODY_HEIGHT, Math.ceil(next)),
      );
      if (current !== null && Math.abs(normalized - current) <= 1) {
        return { accept: false };
      }

      const ts = now();
      history.push({ height: normalized, at: ts });
      if (history.length > 12) history.shift();

      // Check A -> B -> A -> B -> A -> B oscillation (3 full cycles, <=1px rounding tolerance).
      if (history.length >= 6) {
        const tail = history.slice(-6).map((item) => item.height);
        const [a, b, c, d, e, f] = tail;
        if (
          Math.abs(a - c) <= 1 &&
          Math.abs(c - e) <= 1 &&
          Math.abs(b - d) <= 1 &&
          Math.abs(d - f) <= 1 &&
          Math.abs(a - b) > 1
        ) {
          const settled = Math.max(a, b, c, d, e, f);
          current = settled;
          locked = true;
          return { accept: true, height: settled, locked: true };
        }
      }

      // Check rapid constant-step linear runaway growth within MOBILE_HEIGHT_DRIFT_WINDOW_MS.
      if (history.length >= 8) {
        const tail = history.slice(-8);
        const span = tail[tail.length - 1].at - tail[0].at;
        if (span <= MOBILE_HEIGHT_DRIFT_WINDOW_MS) {
          const deltas: number[] = [];
          let allPositive = true;
          for (let i = 1; i < tail.length; i += 1) {
            const delta = tail[i].height - tail[i - 1].height;
            if (delta <= 0) {
              allPositive = false;
              break;
            }
            deltas.push(delta);
          }
          if (allPositive) {
            const minDelta = Math.min(...deltas);
            const maxDelta = Math.max(...deltas);
            if (maxDelta - minDelta <= 4) {
              current = normalized;
              locked = true;
              return { accept: true, height: normalized, locked: true };
            }
          }
        }
      }

      current = normalized;
      return { accept: true, height: normalized, locked: false };
    },
  };
}
