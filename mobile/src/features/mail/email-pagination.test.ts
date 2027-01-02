import { afterEach, describe, expect, test } from "bun:test";
import { InfiniteQueryObserver, QueryClient } from "@tanstack/react-query";
import type { EmailPage, EmailSummary } from "@mailx/generated/accounts";
import { unwrapApiResult } from "../../lib/api-result";
import { retainSelectedIds, selectAllRowMemberIds } from "../../lib/mail-card-helpers";
import { emailPagination } from "./email-pagination";

const listKey = ["emails", { unread: true, limit: 40 }];
const searchKey = ["emails", "search", { text: "invoice", limit: 40 }];
const cleanup: Array<() => void> = [];
afterEach(() => {
  for (const dispose of cleanup.splice(0)) dispose();
});

function page(id: string, nextCursor: string | null = null): EmailPage {
  return {
    items: [{ id } as EmailSummary],
    nextCursor,
    coverage: {
      headersComplete: true, windowCapped: false, bodiesComplete: true,
      historyReachedEnd: true, indexedBodies: 0, syncedAfter: null, syncedBefore: null,
    },
  };
}

function fail(field = "cursorGrouping", code = "validation"): never {
  return unwrapApiResult(JSON.stringify({
    ok: false, requestId: "test", error: { code, field, message: "changed" },
  }));
}

function setup(
  load: (cursor: string | null, call: number) => EmailPage | Promise<EmailPage>,
  key: readonly unknown[] = listKey,
  enabled = true,
  onPagesLoaded?: (pages: readonly EmailPage[]) => void,
) {
  const client = new QueryClient({ defaultOptions: { queries: { retryDelay: 0 } } });
  const cursors: (string | null)[] = [];
  const view = emailPagination(
    client, key, enabled,
    async (cursor) => load(cursor, cursors.push(cursor)),
    onPagesLoaded,
  );
  const observer = new InfiniteQueryObserver(client, view.options);
  const unsubscribe = view.subscribe(() => {});
  const unmount = observer.subscribe(() => {});
  const result = () => observer.getCurrentResult();
  const next = () => observer.fetchNextPage({ cancelRefetch: false });
  function settle() {
    if (!result().isFetching) return Promise.resolve();
    return new Promise<void>((resolve) => {
      const stop = observer.subscribe((state) => {
        if (!state.isFetching) {
          stop();
          resolve();
        }
      });
    });
  }
  const dispose = () => {
    unsubscribe();
    unmount();
  };
  cleanup.push(() => { dispose(); client.clear(); });
  return { client, cursors, view, observer, result, next, settle, dispose };
}

describe("mail pagination after regrouping", () => {
  for (const key of [listKey, searchKey]) {
    test(key === listKey ? "list replaces old pages" : "search replaces old pages", async () => {
      const { client, observer, cursors, result, next, settle, view } = setup((cursor, call) => {
        if (!cursor) return call === 1 ? page("old", "A") : page("new", "C");
        if (cursor === "A") return page("second", "B");
        if (cursor === "C") return page("last");
        return fail();
      }, key);
      const other = key === listKey ? searchKey : listKey;
      client.setQueryData(other, "untouched");
      await observer.refetch();
      await next();
      await next();
      await settle();
      expect(view.snapshot().phase).toBe("ready");
      expect(result().data?.pageParams).toEqual([null]);
      expect(result().data?.pages).toEqual([page("new", "C")]);
      await next();
      expect(cursors).toEqual([null, "A", "B", null, "C"]);
      expect(result().hasNextPage).toBe(false);
      expect(client.getQueryData(other)).toBe("untouched");
    });
  }

  test("stops at the second invalidation until manual refresh", async () => {
    const { client, observer, cursors, view, result, next, settle } = setup((cursor, call) =>
      cursor ? fail() : page("fresh", call === 1 ? "A" : "B"),
    );
    await observer.refetch();
    await next();
    await settle();
    expect(view.snapshot().phase).toBe("ready");
    await next();
    await client.invalidateQueries({ queryKey: ["emails"] });
    expect(view.snapshot().phase).toBe("stopped");
    expect(cursors).toEqual([null, "A", null, "B"]);
    expect(result().data).toBeUndefined();
    await view.retry();
    expect(cursors).toEqual([null, "A", null, "B", null]);
    expect(view.snapshot().phase).toBe("ready");
  });

  test("one successful continuation restores the recovery budget", async () => {
    const { observer, cursors, view, next, settle } = setup((cursor, call) => {
      if (!cursor) return page("first", call === 1 ? "A" : "B");
      return cursor === "B" ? page("second", "C") : fail();
    });
    await observer.refetch();
    await next();
    await settle();
    await next();
    await next();
    await settle();
    expect(cursors).toEqual([null, "A", null, "B", "C", null]);
    expect(view.snapshot().phase).toBe("ready");
  });

  test("multi-page background refresh restarts only at page one", async () => {
    const { observer, cursors, result, next, settle } = setup((cursor, call) => {
      if (call === 4) return fail();
      return cursor ? page("second") : page(String(call), "next");
    });
    await observer.refetch();
    await next();
    await observer.refetch();
    await settle();
    expect(cursors).toEqual([null, "next", null, "next", null]);
    expect(result().data?.pages).toEqual([page("5", "next")]);
  });

  test("duplicate end events and sync invalidation share the pending restart", async () => {
    const pending = Promise.withResolvers<EmailPage>();
    const { observer, cursors, view, next, client } = setup((cursor, call) => {
      if (cursor) return fail();
      return call === 1 ? page("one", "more") : pending.promise;
    });
    await observer.refetch();
    await Promise.all([next(), next()]);
    expect(view.snapshot().phase).toBe("restarting");
    const sync = client.invalidateQueries({ queryKey: ["emails"] });
    pending.resolve(page("replacement"));
    await sync;
    expect(cursors).toEqual([null, "more", null]);
    expect(view.snapshot().phase).toBe("ready");
  });

  test("API field and code must both match, ordinary failures retain one retry", async () => {
    for (const failure of [
      () => fail("limit"), () => fail("cursorGrouping", "internal"),
      () => { throw new Error("cursorGrouping"); },
    ]) {
      const { observer, cursors, view, result, next } = setup((cursor) =>
        cursor ? failure() : page("first", "A"),
      );
      await observer.refetch();
      await next();
      expect(cursors).toEqual([null, "A", "A"]);
      expect(view.snapshot().phase).toBe("ready");
      expect(result().isFetchNextPageError).toBe(true);
    }
  });

  test("a late response cannot restore a discarded view", async () => {
    const pending = Promise.withResolvers<EmailPage>();
    const { client, observer, next, dispose, view } = setup((cursor) =>
      cursor ? pending.promise : page("original", "A"),
    );
    await observer.refetch();
    const request = next();
    dispose();
    client.setQueryData(searchKey, "new view");
    pending.resolve(page("late"));
    await request;
    expect(view.snapshot().phase).toBe("ready");
    expect(client.getQueryData(searchKey)).toBe("new view");
    expect(client.getQueryData(listKey)).toEqual({
      pageParams: [null], pages: [page("original", "A")],
    });
  });

  test("failed restarts retain no stale results and allow a manual retry", async () => {
    const { observer, cursors, view, result, next, settle } = setup((cursor, call) => {
      if (cursor) return fail();
      if (call === 3 || call === 4) throw new Error("offline");
      return page(String(call), "next");
    });
    await observer.refetch();
    await next();
    await settle();
    expect(result().isError).toBe(true);
    expect(result().data).toBeUndefined();
    await Promise.all([view.retry(), view.retry()]);
    expect(cursors).toEqual([null, "next", null, null, null]);
    expect(view.snapshot().phase).toBe("ready");
  });

  test("invalidates confirmations and pending actions even when the ID returns", async () => {
    const pending = Promise.withResolvers<EmailPage>();
    let ids = new Set<string>();
    const { view, observer, next, settle, dispose } = setup(
      (cursor, call) => {
        if (cursor) return fail();
        return call === 1 ? page("same", "A") : pending.promise;
      },
      listKey, true,
      (pages) => { ids = retainSelectedIds(pages.flatMap((p) => p.items), ids); },
    );
    await observer.refetch();
    ids = new Set(["same", "missing"]);
    const confirm = view.snapshot().canAct;
    expect(confirm(["same"])).toBe(true);
    expect(confirm(["same", "missing"])).toBe(false);
    expect(confirm([])).toBe(false);
    await next();
    const during = view.snapshot().canAct;
    expect(confirm()).toBe(false);
    expect(during()).toBe(false);
    pending.resolve(page("same"));
    await settle();
    expect([...ids]).toEqual(["same"]);
    expect(confirm(["same"])).toBe(false);
    expect(during()).toBe(false);
    const fresh = view.snapshot().canAct;
    expect(fresh(["same"])).toBe(true);
    dispose();
    expect(fresh(["same"])).toBe(false);
  });

  test("sync reconciles the full selection across pages before a new action", async () => {
    let ids = new Set<string>();
    const { client, next, settle, view, cursors } = setup(
      (cursor, call) => {
        if (cursor) return page("second");
        const first = page("same", "next");
        first.items.push(...page(call === 1 ? "gone" : "new").items);
        return call > 4 ? { ...first, items: [], nextCursor: null } : first;
      },
      listKey, true,
      (pages) => {
        if (ids.size) ids = retainSelectedIds(pages.flatMap((p) => p.items), ids);
      },
    );
    await settle();
    await next();
    ids = new Set(["same", "gone", "second"]);
    const previous = [...ids];
    const confirm = view.snapshot().canAct;
    expect(confirm(previous)).toBe(true);
    await client.invalidateQueries({ queryKey: ["emails"] });
    expect(cursors).toEqual([null, "next", null, "next"]);
    expect(confirm(previous)).toBe(false);
    expect([...ids]).toEqual(["same", "second"]);
    expect(view.snapshot().canAct([...ids])).toBe(true);
    await client.invalidateQueries({ queryKey: ["emails"] });
    expect(ids.size).toBe(0);
    expect(view.snapshot().canAct([...ids])).toBe(false);
  });

  for (const key of [listKey, searchKey]) {
    const source = key === listKey ? "list" : "search";
    test(source + " never restores a confirmation after its target leaves and returns", async () => {
      const { client, settle, view } = setup((_, call) => {
        const first = page("same");
        first.items.push(...page(call === 2 ? "new" : "gone").items);
        return first;
      }, key);
      await settle();
      const ids = key === listKey ? ["same", "gone"] : ["gone"];
      const confirm = view.snapshot().beginAction(ids);
      expect(confirm?.()).toBe(true);
      await client.invalidateQueries({ queryKey: ["emails"] });
      await client.invalidateQueries({ queryKey: ["emails"] });
      expect(confirm?.()).toBe(false);
      expect(view.snapshot().canAct(ids)).toBe(true);
    });
  }

  test("unrelated list changes preserve a pending action", async () => {
    const { client, settle, view } = setup((_, call) => {
      const first = page("same");
      first.items.push(...page(String(call)).items);
      return first;
    });
    await settle();
    const previous = view.snapshot().beginAction(["1"]);
    const confirm = view.snapshot().beginAction(["same"]);
    expect(previous?.()).toBe(false);
    expect(confirm?.()).toBe(true);
    await client.invalidateQueries({ queryKey: ["emails"] });
    expect(confirm?.()).toBe(true);
  });

  test("thread regrouping never selects the new representative or extra members", () => {
    const thread = {
      id: "new", threadGroup: { members: [{ id: "new" }, { id: "kept" }] },
    } as EmailSummary;
    const selected = new Set(["old", "kept", "absent"]);
    const retained = retainSelectedIds([thread], selected);
    expect([...retained]).toEqual(["kept"]);
    expect([...retainSelectedIds(page("kept").items, retained)]).toEqual(["kept"]);
    expect(retainSelectedIds(page("new").items, retained).size).toBe(0);
    expect(retainSelectedIds([], selected).size).toBe(0);
    const rows = Array.from({ length: 501 }, (_, i) => page(String(i)).items[0]);
    expect(selectAllRowMemberIds(rows).size).toBe(500);
  });

  test("stale selection cannot become a partial delete on a cache update", async () => {
    const { client, observer, view } = setup(() => page("previous"));
    await observer.refetch();
    const confirm = view.snapshot().canAct;
    client.setQueryData(listKey, { pages: [page("now")], pageParams: [null] });
    expect(confirm(["previous"])).toBe(false);
    expect(confirm(["previous", "now"])).toBe(false);
    expect(confirm(["now"])).toBe(true);
  });

  test("does not restart on initial errors, or fetch when disabled", async () => {
    const idle = setup(() => fail(), listKey, false);
    const active = setup(() => fail());
    await active.observer.refetch();
    expect(idle.cursors).toEqual([]);
    expect(active.cursors).toEqual([null]);
    expect(active.result().isError).toBe(true);
  });
});

for (const key of [listKey, searchKey]) {
  test('changing folder invalidates a pending confirmation in ' + (key === listKey ? 'list' : 'search'), async () => {
    const { client, view, settle } = setup((_, call) => {
      const row = page('same');
      row.items[0] = { ...row.items[0]!, accountId: 'single', folderId: call === 2 ? 'projects' : 'work' };
      return row;
    }, key);
    await settle();
    const confirm = view.snapshot().beginAction(['same']);
    expect(confirm?.()).toBe(true);
    await client.invalidateQueries({ queryKey: ['emails'] });
    expect(confirm?.()).toBe(false);
    await client.invalidateQueries({ queryKey: ['emails'] });
    expect(confirm?.()).toBe(false);
    expect(view.snapshot().beginAction(['same'])?.()).toBe(true);
  });
}
