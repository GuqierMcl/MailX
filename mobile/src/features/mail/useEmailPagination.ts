import { useMemo, useSyncExternalStore } from "react";
import { hashKey, useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import type { EmailListQuery, EmailPage } from "@mailx/generated/accounts";
import { mobileClient } from "@/lib/mobile-client";
import { emailPagination } from "./email-pagination";

export function useEmailPagination(
  source: "list" | "search",
  filters: Omit<EmailListQuery, "cursor">,
  enabled: boolean,
  onPagesLoaded?: (pages: readonly EmailPage[]) => void,
) {
  const client = useQueryClient();
  const key = source === "list" ? ["emails", filters] : ["emails", "search", filters];
  // Equivalent filters can be rebuilt when the mailbox context refreshes.
  // Keep the same recovery budget as long as the query itself is unchanged.
  const view = hashKey(key);
  const pagination = useMemo(
    () => emailPagination(
      client, key, enabled,
      (cursor) => mobileClient.emailsList({ ...filters, cursor }),
      onPagesLoaded,
    ),
    [client, enabled, view, onPagesLoaded],
  );
  const { phase, canAct, beginAction } = useSyncExternalStore(
    pagination.subscribe,
    pagination.snapshot,
  );
  const query = useInfiniteQuery(pagination.options);
  const stopped = phase === "stopped";
  const recoveryFailed = phase === "restarting" && query.isError;

  return {
    data: query.data,
    isLoading: query.isLoading,
    isFetchingNextPage: query.isFetchingNextPage,
    isError: query.isError,
    error: query.error,
    canAct,
    beginAction,
    recovering: phase !== "ready",
    stopped,
    recoveryFailed,
    retry: phase === "ready" ? () => query.refetch() : pagination.retry,
    loadMore() {
      if (canAct() && query.hasNextPage && !query.isFetching) {
        void query.fetchNextPage({ cancelRefetch: false });
      }
    },
  };
}
