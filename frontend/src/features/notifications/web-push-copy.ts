import { toast } from '@/components/ui/toast'
import { removeAsUser } from '@/features/mail/own-removals'
import { getActiveCsrfToken, instanceRpc, withNotificationTimeout } from '@/features/web-auth/auth-api'
import type { VerificationCodeCopyOutcome } from '@/generated/accounts'
import { t } from '@/i18n'
import { beginClipboardCopy, writePushClipboard } from '@/lib/clipboard'
import { currentWebVerificationCode, dispatchWebVerificationCopied } from '@/lib/http-client'
import type { MailxClient } from '@/lib/mailx-client'

type CopyTarget = { emailId: string; recognitionId: string }
type Preparation = { emailId: string | null; recognitionId: string | null; pending?: boolean; expiresAt?: number }
type CopyRequest = { displayId: string; controller: AbortController; action: 'copy' | 'offer'; openMail: () => void }

class ReceiptTimeout extends Error {}
class FocusLost extends Error {}

function pollDelay(signal: AbortSignal) {
  return new Promise<void>((resolve, reject) => {
    const cancel = () => {
      window.clearTimeout(timer)
      reject(signal.reason)
    }
    const timer = window.setTimeout(() => {
      signal.removeEventListener('abort', cancel)
      resolve()
    }, 500)
    signal.addEventListener('abort', cancel, { once: true })
  })
}

async function waitForReceipt(signal: AbortSignal, read: (active: AbortSignal) => Promise<Preparation>) {
  // Include the initial round trip. A slow first reply must not reset the budget.
  const deadline = Date.now() + 12_000
  let expiresAt = Infinity
  let checking: string | undefined
  try {
    let reply = await withNotificationTimeout(signal, read, deadline - Date.now())
    while (reply.pending === true) {
      if (reply.emailId !== null || reply.recognitionId !== null || typeof reply.expiresAt !== 'number'
        || !Number.isSafeInteger(reply.expiresAt) || (checking !== undefined && reply.expiresAt !== expiresAt)) {
        throw new Error('Invalid pending receipt')
      }
      expiresAt = reply.expiresAt
      const remaining = Math.min(deadline, expiresAt) - Date.now()
      if (remaining <= 0) break
      checking ??= toast.info(t('notifications:pushCopyWaiting'), { timeout: 0 })
      reply = await withNotificationTimeout(signal, async active => {
        await pollDelay(active)
        active.throwIfAborted()
        if (Date.now() >= Math.min(deadline, expiresAt)) throw new ReceiptTimeout()
        return read(active)
      }, remaining)
    }
    if (Date.now() >= Math.min(deadline, expiresAt)) throw new ReceiptTimeout()
    return reply
  } catch (error) {
    if (Date.now() >= expiresAt) throw new Error('Push action expired', { cause: error })
    if (Date.now() >= deadline) throw new ReceiptTimeout('Pending push receipt', { cause: error })
    throw error
  } finally {
    if (checking !== undefined) toast.close(checking)
  }
}

function focused() {
  return document.visibilityState === 'visible' && document.hasFocus()
}

function confirmed(emailId: string, result?: VerificationCodeCopyOutcome) {
  if (result?.emailId !== emailId || typeof result.markedRead !== 'boolean') return false
  if (result.cleanup !== 'queued') {
    return result.deletion === null && ['disabled', 'unavailable', 'failed'].includes(result.cleanup)
  }
  const deletion = result.deletion
  return !!deletion?.batchId && deletion.permanent === false && Number.isFinite(Date.parse(deletion.undoUntil))
}

/** The worker passes an opaque ID. The code is read only for an explicit
 * copy action, never from a URL, a worker message or a persisted page cache. */
export function handlePushCopy(client: MailxClient, token: string, { displayId, controller, action, openMail }: CopyRequest) {
  const { signal } = controller
  const current = () => !signal.aborted && getActiveCsrfToken() === token

  const read = (active: AbortSignal) => instanceRpc<Preparation>(
    token, { command: 'instance_prepare_web_push_copy', input: { displayId } }, active)

  async function prepare(interrupted?: () => boolean): Promise<CopyTarget> {
    const reply = interrupted ? await waitForReceipt(signal, read) : await read(signal)
    const { emailId, recognitionId } = reply
    if (!current() || reply.pending || typeof emailId !== 'string' || !emailId || typeof recognitionId !== 'string' || !recognitionId) {
      throw new Error('Push action unavailable')
    }
    if (interrupted?.()) throw new FocusLost()
    return { emailId, recognitionId }
  }

  async function checkedCode({ emailId, recognitionId }: CopyTarget) {
    const code = await withNotificationTimeout(signal, active => currentWebVerificationCode(client, emailId, recognitionId, active))
    signal.throwIfAborted()
    // The grant or the short-lived action may have expired during the lookup.
    const latest = await prepare()
    if (latest.emailId !== emailId || latest.recognitionId !== recognitionId) {
      throw new Error('Push action unavailable')
    }
    return code
  }

  function unavailable() {
    if (!current()) return
    const id = toast.error(t('notifications:copyCodeUnavailable'), {
      description: t('notifications:copyCodeOpenMail'),
      action: { label: t('mail:openMessage'), onClick: () => { if (current()) openMail() } },
    })
    signal.addEventListener('abort', () => toast.close(id), { once: true })
  }

  function offer(retry = false) {
    if (!current()) return
    let clicked = false
    const id = toast.info(t(retry ? 'notifications:pushCopyTimeout' : 'notifications:pushCopyPrompt'), {
      timeout: 20_000,
      action: { label: t(retry ? 'notifications:pushCopyRetry' : 'notifications:copyVerificationCode'), onClick: () => {
        if (clicked || !current()) return
        clicked = true
        void copy(false)
      } },
    })
    signal.addEventListener('abort', () => toast.close(id), { once: true })
  }

  function failed(error: unknown) {
    if (error instanceof ReceiptTimeout) return offer(true)
    if (error instanceof FocusLost) return offer()
    unavailable()
  }

  async function copy(fromWorker: boolean) {
    if (!focused()) return unavailable()
    const stopWatching = beginClipboardCopy(controller)
    // A tab that lost and regained focus while waiting must not overwrite a
    // newer clipboard selection, even if it is in the foreground again.
    let interrupted = false
    const interrupt = () => { interrupted = true }
    window.addEventListener('blur', interrupt)
    document.addEventListener('visibilitychange', interrupt)
    let target: CopyTarget
    try {
      const pending = prepare(() => interrupted || !focused())
      const text = pending.then(checkedCode).then(code => {
        if (!current()) throw new Error('Copy interrupted')
        if (interrupted || !focused()) throw new FocusLost()
        return code
      })
      const copied = await writePushClipboard(text, fromWorker)
      if (!copied) return fromWorker || interrupted ? offer() : unavailable()
      target = await pending
    } catch (error) {
      return failed(error)
    } finally {
      stopWatching()
      window.removeEventListener('blur', interrupt)
      document.removeEventListener('visibilitychange', interrupt)
    }

    // Once written, a later notification click must not cancel completion or
    // suppress its undo button. The RPC still requires the original session.
    const { emailId, recognitionId } = target
    try {
      const outcome = await removeAsUser(client, mail => mail.id === emailId,
        () => instanceRpc<VerificationCodeCopyOutcome>(token, {
          command: 'instance_complete_web_push_copy', input: { displayId, recognitionId },
        }, undefined, result => confirmed(emailId, result)),
        result => !!result.deletion)
      dispatchWebVerificationCopied(client, outcome)
    } catch {
      if (getActiveCsrfToken() === token) toast.error(t('notifications:pushCopyUnconfirmed'))
    }
  }

  if (action === 'copy' && focused()) void copy(true)
  else void prepare(() => false).then(() => offer(), failed)
}
