import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react'
import { useQueries, useQueryClient } from '@tanstack/react-query'
import type { EmailSummary, UiArea, VerificationCodeCopyOutcome, VerificationCodeStatus } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { mailKeys, verificationCodeKeys } from '@/lib/query-client'
import { reportFailureTo } from '@/lib/report-failure'
import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { toast } from '@/components/ui/toast'
import { forgetUserRemovals, removeAsUser } from './own-removals'

const COPIED_MS = 2000

export type VerificationTarget = { emailId: string; bodyState: EmailSummary['bodyState'] }
export type ReadyVerificationCode = { code: string; recognitionId: string }

export function readyVerificationCode(status: VerificationCodeStatus | undefined): ReadyVerificationCode | null {
  return status?.state === 'ready' && status.code && status.recognitionId
    ? { code: status.code, recognitionId: status.recognitionId } : null
}

export type VerificationCodes = {
  status: (emailId: string) => VerificationCodeStatus | undefined
  requestVisible: (targets: VerificationTarget[]) => void
  copy: (emailId: string, recognitionId: string) => Promise<void>
  busy: (emailId: string) => boolean
  copied: (emailId: string, recognitionId: string) => boolean
  reportFailure?: (area: UiArea) => void
}

/** Queued requests whose rows disappeared are discarded before IPC starts. */
export function codeRequestLimiter(limit = 2) {
  let active = 0
  const waiting: (() => void)[] = []
  const pump = () => {
    while (active < limit && waiting.length > 0) waiting.shift()!()
  }
  return <T,>(work: () => Promise<T>, signal: AbortSignal): Promise<T> => new Promise((resolve, reject) => {
    waiting.push(() => {
      if (signal.aborted) {
        reject(new DOMException('Aborted', 'AbortError'))
        return
      }
      active += 1
      void Promise.resolve().then(() => {
        if (signal.aborted) throw new DOMException('Aborted', 'AbortError')
        return work()
      }).then(resolve, reject).finally(() => { active -= 1; pump() })
    })
    pump()
  })
}

/** The list, current reader and background notification results share one UI controller. */
export function useVerificationCodes(client: MailxClient, reader: EmailSummary | null, sourceIdentity: string, onHidden: (email: { id: string }) => void): VerificationCodes {
  const queryClient = useQueryClient()
  const webSession = useContext(WebInstanceSecurityContext) !== null
  const [visible, setVisible] = useState<VerificationTarget[]>([])
  const limit = useMemo(() => codeRequestLimiter(), [])
  const busyRef = useRef(new Set<string>())
  const [busyIds, setBusyIds] = useState(new Set<string>())
  const [copiedIds, setCopiedIds] = useState(new Set<string>())
  const timers = useRef(new Map<string, ReturnType<typeof setTimeout>>())
  useEffect(() => {
    const pending = timers.current
    return () => { pending.forEach(clearTimeout) }
  }, [])
  const requestVisible = useCallback((next: VerificationTarget[]) => {
    setVisible((current) => JSON.stringify(current) === JSON.stringify(next) ? current : next)
  }, [])
  const targets = useMemo(() => {
    const wanted = new Map(visible.map((target) => [target.emailId, { ...target, allowFetch: true }]))
    if (reader && !reader.localOnly) wanted.set(reader.id, {
      emailId: reader.id, bodyState: reader.bodyState,
      // The ordinary reader already downloads a missing body. A list request
      // may fetch independently, but opening alone doesn't duplicate that work.
      allowFetch: wanted.get(reader.id)?.allowFetch ?? false,
    })
    return [...wanted.values()]
  }, [visible, reader])
  const queries = useQueries({
    queries: targets.map((target) => ({
      queryKey: [...verificationCodeKeys.email(target.emailId), sourceIdentity, target.bodyState, target.allowFetch],
      queryFn: ({ signal }: { signal: AbortSignal }) => limit(() => client.getVerificationCode(target.emailId, target.allowFetch), signal),
      staleTime: 30_000,
      gcTime: 5 * 60_000,
      retry: false,
      refetchOnWindowFocus: true,
    })),
  })
  // Keyed on actual ready recognition payload fields (not `dataUpdatedAt`) so:
  // 1) same-millisecond updates when `bodyState`/`allowFetch` changes never collide, and
  // 2) non-OTP emails resolving to `notFound` keep `readyStatusesKey === ""`, preserving
  //    `statuses` and `VerificationCodes` identity so `ReaderAddons` does not re-render the list.
  let readyStatusesKey = ''
  for (let i = 0; i < targets.length; i += 1) {
    const data = queries[i]?.data
    const ready = readyVerificationCode(data)
    if (ready) {
      readyStatusesKey += `${targets[i]!.emailId}\x00${ready.code}\x00${ready.recognitionId}\x1f`
    }
  }
  const statuses = useMemo(() => {
    const next = new Map<string, VerificationCodeStatus>()
    for (let i = 0; i < targets.length; i += 1) {
      const data = queries[i]?.data
      if (data && readyVerificationCode(data)) {
        next.set(targets[i]!.emailId, data)
      }
    }
    return next
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `readyStatusesKey` and `sourceIdentity` track all ready recognition results
  }, [readyStatusesKey, sourceIdentity])

  const refresh = useCallback((ids?: string[]) => {
    const relevant = ids?.length ? ids : undefined
    void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
    void queryClient.invalidateQueries({ queryKey: mailKeys.all, predicate: (query) => query.queryKey[1] === 'email' && (!relevant || relevant.includes(String(query.queryKey[2]))) })
    void queryClient.invalidateQueries({ queryKey: verificationCodeKeys.all, predicate: (query) => !relevant || relevant.includes(String(query.queryKey[1])) })
  }, [queryClient])
  const undo = useCallback(async (batchId: string) => {
    try {
      await client.undoVerificationCodeDelete(batchId)
      forgetUserRemovals(client)
      refresh()
    } catch (error) {
      toast.error(t('mail:undoDeleteFailed'), { description: errorText(error) })
    }
  }, [client, refresh])
  const finish = useCallback((outcome: VerificationCodeCopyOutcome, announce: boolean) => {
    if (outcome.cleanup === 'queued' && outcome.deletion) {
      onHidden({ id: outcome.emailId })
      refresh([outcome.emailId])
    } else if (outcome.markedRead) {
      void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
      void queryClient.invalidateQueries({ queryKey: mailKeys.all, predicate: (query) => query.queryKey[1] === 'email' && String(query.queryKey[2]) === outcome.emailId })
    }
    if (!announce) return
    if (outcome.cleanup === 'queued' && outcome.deletion) {
      const deletion = outcome.deletion
      const expiresAt = Date.parse(deletion.undoUntil)
      const duration = expiresAt - Date.now()
      if (webSession && (!Number.isFinite(duration) || duration <= 0)) return
      const timing = webSession
        ? { expiresAt }
        : { timeout: Number.isFinite(duration) ? Math.max(0, Math.min(duration, 60_000)) : 0 }
      toast.info(t('mail:verificationCopiedAndTrashed'), {
        ...timing,
        action: { label: t('mail:undo'), onClick: () => void undo(deletion.batchId) },
      })
    } else if (outcome.cleanup === 'unavailable') toast.info(t('mail:verificationCopiedKept'))
    else if (outcome.cleanup === 'failed') toast.error(t('mail:verificationCleanupFailed'))
    else toast.info(t('mail:verificationCopied'))
  }, [onHidden, queryClient, refresh, undo, webSession])
  useEffect(() => client.onVerificationCodeChanged(({ emailIds }) => refresh(emailIds)), [client, refresh])
  useEffect(() => client.onVerificationCodeCopied((outcome) => {
    const focused = document.visibilityState === 'visible' && document.hasFocus()
    // Web push completion is local to the initiating tab. Keep its undo
    // available until the original deadline if the tab blurred during the RPC.
    const queuedHere = webSession && outcome.cleanup === 'queued'
    finish(outcome, queuedHere || focused)
  }), [client, finish, webSession])

  const copy = useCallback(async (emailId: string, recognitionId: string) => {
    if (busyRef.current.has(emailId)) return
    busyRef.current.add(emailId)
    setBusyIds(new Set(busyRef.current))
    try {
      const outcome = await removeAsUser(client, ({ id }) => id === emailId,
        () => client.copyVerificationCode(emailId, recognitionId), ({ deletion }) => deletion !== null)
      finish(outcome, true)
      const key = `${emailId}:${recognitionId}`
      setCopiedIds((current) => new Set(current).add(key))
      const previous = timers.current.get(key)
      if (previous) clearTimeout(previous)
      timers.current.set(key, setTimeout(() => {
        timers.current.delete(key)
        setCopiedIds((current) => { const next = new Set(current); next.delete(key); return next })
      }, COPIED_MS))
    } catch (error) {
      if (webSession && error instanceof DOMException && error.name === 'AbortError') return
      toast.error(t('mail:verificationCopyFailed'), { description: errorText(error) })
      void queryClient.invalidateQueries({ queryKey: verificationCodeKeys.email(emailId) })
    } finally {
      busyRef.current.delete(emailId)
      setBusyIds(new Set(busyRef.current))
    }
  }, [client, finish, queryClient, webSession])
  const reportFailure = useMemo(() => reportFailureTo(client), [client])
  // A stable result: it is published to the list, the Now page and the reader only when it changed.
  return useMemo((): VerificationCodes => ({
    status: (emailId) => {
      const status = statuses.get(emailId)
      return status?.emailId === emailId ? status : undefined
    }, requestVisible, copy,
    busy: (emailId) => busyIds.has(emailId),
    copied: (emailId, recognitionId) => copiedIds.has(`${emailId}:${recognitionId}`),
    reportFailure,
  }), [statuses, requestVisible, copy, busyIds, copiedIds, reportFailure])
}
