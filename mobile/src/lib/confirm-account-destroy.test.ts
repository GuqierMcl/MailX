import { expect, test } from "bun:test";
import { MailxClientError } from "@mailx/frontend-lib/core-rpc-client";
import { MailxApiError, unwrapApiResult } from "./api-result";
import { confirmAccountDestroy } from "./confirm-account-destroy";

const warning = {
  code: "authoritativeDestroyConfirmationRequired" as const,
  field: null,
  message: "",
  affectedCount: 7,
};

for (const origin of ["native", "client"]) {
  test(origin + " confirms the original request exactly once", async () => {
    const attempts: boolean[] = [];
    const confirmed = await confirmAccountDestroy(new AbortController().signal, async (flag) => {
      attempts.push(flag);
      if (flag) return;
      if (origin === "client") throw new MailxClientError(warning);
      unwrapApiResult(JSON.stringify({ ok: false, requestId: "r", error: warning }));
    }, async (count) => count === 7);
    expect(confirmed).toBe(true);
    expect(attempts).toEqual([false, true]);
  });
}

test("cancel, dismissal, or changing the form prevents a destructive retry", async () => {
  for (const stale of [false, true]) {
    const edit = new AbortController();
    const attempts: boolean[] = [];
    const saved = await confirmAccountDestroy(edit.signal, async (flag) => {
      attempts.push(flag);
      throw new MailxApiError(warning, "r");
    }, async () => {
      if (stale) edit.abort();
      return stale;
    });
    expect(saved).toBe(false);
    expect(attempts).toEqual([false]);
  }
});

test("never retries unrelated failures, malformed counts or revision conflicts", async () => {
  for (const failure of [
    new MailxApiError({ ...warning, code: "conflict" }, "r"),
    new MailxClientError({ ...warning, affectedCount: 0 }),
    new MailxApiError({ ...warning, affectedCount: undefined }, "r"),
    new Error("unknown"),
  ]) {
    let asked = false;
    expect(await confirmAccountDestroy(new AbortController().signal, async () => {
      throw failure;
    }, async () => { asked = true; return true; }).catch((error: unknown) => error)).toBe(failure);
    expect(asked).toBe(false);
  }
  let calls = 0;
  const conflict = new MailxClientError({ ...warning, code: "conflict" });
  expect(await confirmAccountDestroy(new AbortController().signal, async (flag) => {
    calls++;
    throw flag ? conflict : new MailxClientError(warning);
  }, async () => true).catch((error: unknown) => error)).toBe(conflict);
  expect(calls).toBe(2);
});
