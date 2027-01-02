import { MailxClientError } from "@mailx/frontend-lib/core-rpc-client";
import { MailxApiError } from "./api-result";

// The caller captures the request once, including its expected revision.
// Only the connection/remove RPC may be retried. Never replay profile writes.
export async function confirmAccountDestroy(
  signal: AbortSignal,
  submit: (confirmed: boolean) => Promise<unknown>,
  ask: (affected: number) => Promise<boolean>,
): Promise<boolean> {
  if (signal.aborted) return false;
  try {
    await submit(false);
    return true;
  } catch (error) {
    const failure = error instanceof MailxClientError ? error.failure
      : error instanceof MailxApiError ? error : null;
    if (failure?.code !== "authoritativeDestroyConfirmationRequired") throw error;
    const count = failure.affectedCount;
    if (!count || !Number.isSafeInteger(count) || count < 1) throw error;
    if (signal.aborted || !(await ask(count)) || signal.aborted) return false;
    await submit(true);
    return true;
  }
}
