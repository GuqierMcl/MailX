import {
  hashKey,
  infiniteQueryOptions,
  type InfiniteData,
  type QueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import type { EmailPage } from "@mailx/generated/accounts";
import { collectSelectedMembers } from "../../lib/mail-card-helpers";
import { MailxApiError } from "../../lib/api-result";

function regrouped(error: unknown): boolean {
  return (
    error instanceof MailxApiError &&
    error.code === "validation" &&
    error.field === "cursorGrouping"
  );
}

// Each mounted list/search owns its recovery budget. A preview patch is not a
// successful fetch and must not rearm it or hide a failed continuation.
export function emailPagination(
  client: QueryClient,
  queryKey: QueryKey,
  enabled: boolean,
  load: (cursor: string | null) => Promise<EmailPage>,
  onPagesLoaded?: (pages: readonly EmailPage[]) => void,
) {
  const hash = hashKey(queryKey);
  let restarted = false;
  let onChange: (() => void) | undefined;
  let current = snapshot("ready");

  // An action opened on an older page (including a native confirmation)
  // must never become valid again, even if the same IDs return on page one.
  function snapshot(phase: "ready" | "restarting" | "stopped") {
    let pending: Map<string, { accountId: string; folderId: string }> | undefined;

    function canAct(ids?: readonly string[]): boolean {
      if (!enabled || !onChange || phase !== "ready" || current.canAct !== canAct) {
        return false;
      }
      if (!ids) return true;
      const data = client.getQueryData<InfiniteData<EmailPage>>(queryKey);
      if (!data || ids.length === 0) return false;
      const rows = data.pages.flatMap((page) => page.items);
      return collectSelectedMembers(rows, new Set(ids)).length === ids.length;
    }

    // Only the pending prompt or sheet owns these targets. Earlier actions
    // on unrelated messages must not invalidate a newer confirmation.
    function beginAction(ids: readonly string[]) {
      if (!canAct(ids)) return;
      const data = client.getQueryData<InfiniteData<EmailPage>>(queryKey);
      if (!data) return;
      const rows = data.pages.flatMap((page) => page.items);
      const targets = new Map(collectSelectedMembers(rows, new Set(ids)).map(
        ({ id, accountId, folderId }) => [id, { accountId, folderId }] as const,
      ));
      pending = targets;
      return () => {
        if (pending !== targets || !canAct()) return false;
        const latest = client.getQueryData<InfiniteData<EmailPage>>(queryKey);
        return !!latest && !lostTarget(latest.pages);
      };
    }

    function lostTarget(pages: readonly EmailPage[]) {
      if (!pending) return false;
      const rows = pages.flatMap((page) => page.items);
      const members = collectSelectedMembers(rows, new Set(pending.keys()));
      return members.length !== pending.size || members.some((member) => {
        const original = pending?.get(member.id);
        return original?.folderId !== member.folderId || original.accountId !== member.accountId;
      });
    }
    return { phase, canAct, beginAction, lostTarget };
  }

  const options = infiniteQueryOptions({
    queryKey,
    enabled: () => enabled && current.phase !== "stopped",
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) => {
      if (signal.aborted) throw new Error("Query cancelled");
      return load(pageParam);
    },
    getNextPageParam: (page) => page.nextCursor ?? undefined,
    retry: (count, error) => !regrouped(error) && count < 1,
  });

  function restart(stop = false) {
    current = snapshot(stop ? "stopped" : "restarting");
    onChange?.();
    // Dropping the old pages also limits a background refetch to page one.
    return client.resetQueries({ queryKey, exact: true });
  }

  function subscribe(notify: () => void) {
    onChange = notify;
    const unsubscribe = client.getQueryCache().subscribe((event) => {
      if (!enabled || event.type !== "updated" || event.query.queryHash !== hash) return;
      const { action } = event;
      const data = event.query.state.data as InfiniteData<EmailPage> | undefined;
      if (action.type === "error" && data?.pages.length && regrouped(action.error)) {
        // A second invalidation disables the query before discarding its data.
        void restart(restarted);
        restarted = true;
      } else if (action.type === "success" && !action.manual && data) {
        if (data.pages.length > 1) restarted = false;
        // A normal sync can also remove selected messages from any loaded page.
        onPagesLoaded?.(data.pages);
        if (current.phase === "restarting" || current.lostTarget(data.pages)) {
          current = snapshot("ready");
          notify();
        }
      }
    });
    return () => {
      onChange = undefined;
      unsubscribe();
    };
  }

  return {
    options,
    subscribe,
    snapshot: () => current,
    retry() {
      if (!onChange || client.getQueryState(queryKey)?.fetchStatus !== "idle") return;
      restarted = false;
      return restart();
    },
  };
}
