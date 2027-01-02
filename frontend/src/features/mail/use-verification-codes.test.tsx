import { useEffect } from 'react'
import { useQueryClient, type QueryClient } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { WebInstanceSecurityContext } from '@/features/web-auth/web-instance-security-context'
import { t } from '@/i18n'
import { mailKeys } from '@/lib/query-client'
import type { EmailSummary, VerificationCodeCopyOutcome } from '@/generated/accounts'
import { removedByUser } from './own-removals'
import { codeRequestLimiter, useVerificationCodes, type VerificationCodes, type VerificationTarget } from './use-verification-codes'

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((complete) => { resolve = complete })
  return { promise, resolve }
}

const target: VerificationTarget = { emailId: 'otp', bodyState: 'missing' }
const targets = [target]
const otp = { id: 'otp', folderId: 'inbox' }
const result: VerificationCodeCopyOutcome = { emailId: 'otp', accountId: 'a', markedRead: false, cleanup: 'disabled', deletion: null }
function Harness({ client, onHidden, visible = targets, reader = null, capture, onQueryClient }: {
  client: ReturnType<typeof testClient>; onHidden: (email: { id: string }) => void; visible?: VerificationTarget[]
  reader?: EmailSummary | null; capture?: (controller: VerificationCodes) => void; onQueryClient?: (qc: QueryClient) => void
}) {
  const queryClient = useQueryClient()
  const codes = useVerificationCodes(client, reader, 'source', onHidden)
  const request = codes.requestVisible
  useEffect(() => { request(visible) }, [request, visible])
  useEffect(() => { capture?.(codes) }, [capture, codes])
  useEffect(() => { onQueryClient?.(queryClient) }, [onQueryClient, queryClient])
  return <>
    <span data-testid="code-state">{codes.status('otp')?.state ?? 'pending'}</span>
    <button disabled={codes.busy('otp')} onClick={() => void codes.copy('otp', 'recognition')}>copy</button>
    <Toaster />
  </>
}

describe('verification code requests', () => {
  it('runs at most two requests and skips a queued row removed before it starts', async () => {
    const run = codeRequestLimiter()
    const one = deferred<number>(), two = deferred<number>()
    const first = run(() => one.promise, new AbortController().signal)
    const second = run(() => two.promise, new AbortController().signal)
    const canceled = new AbortController()
    const queued = vi.fn(async () => 3)
    const third = run(queued, canceled.signal).catch((error: unknown) => error)
    expect(queued).not.toHaveBeenCalled()
    canceled.abort()
    one.resolve(1)
    expect(await first).toBe(1)
    expect(await third).toBeInstanceOf(DOMException)
    expect(queued).not.toHaveBeenCalled()
    two.resolve(2)
    expect(await second).toBe(2)
  })

  it('recognizes visible rows independently of notification settings and reruns when the body arrives', async () => {
    const client = testClient()
    const onHidden = vi.fn()
    const { rerender } = render(<Harness client={client} onHidden={onHidden} />)
    await waitFor(() => expect(client.getVerificationCode).toHaveBeenCalledWith('otp', true))
    expect(client.getSettings).not.toHaveBeenCalled()
    const ready: VerificationTarget[] = [{ ...target, bodyState: 'ready' }]
    rerender(<Harness client={client} onHidden={onHidden} visible={ready} />)
    await waitFor(() => expect(client.getVerificationCode).toHaveBeenCalledTimes(2))
  })

  it('publishes same-millisecond recognition updates without keeping a stale status map', async () => {
    vi.useFakeTimers({ now: new Date('2026-10-20T00:00:00.000Z'), toFake: ['Date'] })
    try {
      const client = testClient()
      const onHidden = vi.fn()
      client.getVerificationCode
        .mockResolvedValueOnce({ emailId: 'otp', state: 'notFound', code: null, recognitionId: null })
        .mockResolvedValueOnce({ emailId: 'otp', state: 'ready', code: '654321', recognitionId: 'rec-same-ms' })
      let latestCodes: VerificationCodes | undefined
      const { rerender } = render(
        <Harness client={client} onHidden={onHidden} capture={(next) => { latestCodes = next }} />,
      )
      await waitFor(() => expect(client.getVerificationCode).toHaveBeenCalledTimes(1))
      const afterNotFound = latestCodes
      expect(afterNotFound?.status('otp')).toBeUndefined()

      // Resolve the next query key at the exact same Date.now() millisecond.
      rerender(
        <Harness
          client={client}
          onHidden={onHidden}
          visible={[{ emailId: 'otp', bodyState: 'ready' }]}
          capture={(next) => { latestCodes = next }}
        />,
      )
      await waitFor(() => expect(latestCodes?.status('otp')?.code).toBe('654321'))
      expect(latestCodes?.status('otp')?.recognitionId).toBe('rec-same-ms')
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('shared copy outcomes', () => {
  it('clears the busy state quietly when another Web copy supersedes the lookup', async () => {
    const client = testClient(), onHidden = vi.fn()
    client.copyVerificationCode.mockRejectedValue(new DOMException('Superseded', 'AbortError'))
    render(<WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
      <Harness client={client} onHidden={onHidden} />
    </WebInstanceSecurityContext.Provider>)
    const copy = screen.getByRole('button', { name: 'copy' })
    fireEvent.click(copy)
    await waitFor(() => expect(copy).toBeEnabled())
    expect(client.copyVerificationCode).toHaveBeenCalledOnce()
    expect(onHidden).not.toHaveBeenCalled()
    expect(screen.queryByText(t('mail:verificationCopyFailed'))).not.toBeInTheDocument()
  })

  it.each(['invalid', 'expired'])('skips an %s undo deadline after a manual Web copy', async deadline => {
    const client = testClient(), onHidden = vi.fn()
    const undoUntil = deadline === 'invalid' ? 'invalid' : new Date(Date.now() - 1).toISOString()
    client.copyVerificationCode.mockResolvedValue({ ...result, cleanup: 'queued',
      deletion: { batchId: 'batch', undoUntil, permanent: false, skippedIds: [] } })
    render(<WebInstanceSecurityContext.Provider value={{ csrfToken: 'token' }}>
      <Harness client={client} onHidden={onHidden} />
    </WebInstanceSecurityContext.Provider>)
    fireEvent.click(screen.getByRole('button', { name: 'copy' }))
    await waitFor(() => expect(onHidden).toHaveBeenCalledOnce())
    expect(screen.queryByRole('button', { name: t('mail:undo') })).not.toBeInTheDocument()
  })

  it('applies a background notification cleanup without copying a second time', async () => {
    const client = testClient(), onHidden = vi.fn()
    let copied: (outcome: VerificationCodeCopyOutcome) => void = () => undefined
    client.onVerificationCodeCopied.mockImplementation((listener) => { copied = listener; return () => undefined })
    render(<Harness client={client} onHidden={onHidden} />)
    await waitFor(() => expect(client.onVerificationCodeCopied).toHaveBeenCalled())
    act(() => copied({ ...result, cleanup: 'queued', deletion: { batchId: 'background', undoUntil: new Date(Date.now() + 5000).toISOString(), permanent: false, skippedIds: [] } }))
    expect(onHidden).toHaveBeenCalledWith({ id: 'otp' })
    expect(client.copyVerificationCode).not.toHaveBeenCalled()
    expect(client.deleteEmails).not.toHaveBeenCalled()
  })
  it('announces an automatic copy like a manual one and keeps the mail', async () => {
    const client = testClient(), onHidden = vi.fn()
    const focus = vi.spyOn(document, 'hasFocus').mockReturnValue(true)
    let copied: (outcome: VerificationCodeCopyOutcome) => void = () => undefined
    client.onVerificationCodeCopied.mockImplementation((listener) => { copied = listener; return () => undefined })
    render(<Harness client={client} onHidden={onHidden} />)
    await waitFor(() => expect(client.onVerificationCodeCopied).toHaveBeenCalled())
    act(() => copied(result))
    expect(await screen.findByText(t('mail:verificationCopied'))).toBeInTheDocument()
    expect(onHidden).not.toHaveBeenCalled()
    expect(client.copyVerificationCode).not.toHaveBeenCalled()
    focus.mockRestore()
  })
  it('waits for clipboard success, prevents duplicate clicks, then offers deletion undo', async () => {
    const client = testClient()
    const onHidden = vi.fn()
    const pending = deferred<VerificationCodeCopyOutcome>()
    client.copyVerificationCode.mockReturnValue(pending.promise)
    let codes: VerificationCodes | undefined
    const capture = (next: VerificationCodes) => { codes = next }
    render(<Harness client={client} onHidden={onHidden} capture={capture} />)
    await waitFor(() => expect(codes).toBeDefined())
    act(() => { void codes!.copy('otp', 'recognition'); void codes!.copy('otp', 'recognition') })
    expect(client.copyVerificationCode).toHaveBeenCalledTimes(1)
    expect(onHidden).not.toHaveBeenCalled()
    // The core may hide the mail before it answers; that is not the server's doing.
    expect(removedByUser(client, otp)).toBe(true)
    await act(async () => pending.resolve({ ...result, cleanup: 'queued', deletion: { batchId: 'batch', undoUntil: new Date(Date.now() + 5000).toISOString(), permanent: false, skippedIds: [] } }))
    await waitFor(() => expect(onHidden).toHaveBeenCalledWith({ id: 'otp' }))
    fireEvent.click(await screen.findByRole('button', { name: t('mail:undo') }))
    await waitFor(() => expect(client.undoVerificationCodeDelete).toHaveBeenCalledWith('batch'))
    await waitFor(() => expect(removedByUser(client, otp)).toBe(false))
    expect(client.deleteEmails).not.toHaveBeenCalled()
  })

  it.each(['unavailable', 'failed'] as const)('reports copied but retained for %s cleanup', async (cleanup) => {
    const client = testClient(), onHidden = vi.fn()
    client.copyVerificationCode.mockResolvedValue({ ...result, cleanup })
    render(<Harness client={client} onHidden={onHidden} />)
    fireEvent.click(screen.getByRole('button', { name: 'copy' }))
    expect((await screen.findAllByText(t(cleanup === 'failed' ? 'mail:verificationCleanupFailed' : 'mail:verificationCopiedKept')))[0]).toBeInTheDocument()
    expect(onHidden).not.toHaveBeenCalled()
    expect(removedByUser(client, otp)).toBe(false)
  })

  it('leaves the email alone when copying fails', async () => {
    const client = testClient(), onHidden = vi.fn()
    client.copyVerificationCode.mockRejectedValue(new Error('clipboard unavailable'))
    render(<Harness client={client} onHidden={onHidden} />)
    fireEvent.click(screen.getByRole('button', { name: 'copy' }))
    expect((await screen.findAllByText(t('mail:verificationCopyFailed')))[0]).toBeInTheDocument()
    expect(onHidden).not.toHaveBeenCalled()
    expect(client.deleteEmails).not.toHaveBeenCalled()
  })

  it('refreshes mail queries without hiding the email when copy marks it read', async () => {
    const client = testClient(), onHidden = vi.fn()
    client.copyVerificationCode.mockResolvedValue({ ...result, markedRead: true })
    let qc: QueryClient | undefined
    render(<Harness client={client} onHidden={onHidden} onQueryClient={(next) => { qc = next }} />)
    await waitFor(() => expect(qc).toBeDefined())
    const invalidate = vi.spyOn(qc!, 'invalidateQueries')
    fireEvent.click(screen.getByRole('button', { name: 'copy' }))
    expect((await screen.findAllByText(t('mail:verificationCopied')))[0]).toBeInTheDocument()
    expect(onHidden).not.toHaveBeenCalled()
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.emailLists() })
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.tree() })
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.conversations() })
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.overviews() })
    expect(invalidate).toHaveBeenCalledWith(expect.objectContaining({ queryKey: mailKeys.all }))
  })

  it('refreshes mail queries silently on unfocused background copy that marks mail read', async () => {
    const client = testClient(), onHidden = vi.fn()
    const focus = vi.spyOn(document, 'hasFocus').mockReturnValue(false)
    let copied: (outcome: VerificationCodeCopyOutcome) => void = () => undefined
    client.onVerificationCodeCopied.mockImplementation((listener) => { copied = listener; return () => undefined })
    let qc: QueryClient | undefined
    render(<Harness client={client} onHidden={onHidden} onQueryClient={(next) => { qc = next }} />)
    await waitFor(() => expect(qc).toBeDefined())
    await waitFor(() => expect(client.onVerificationCodeCopied).toHaveBeenCalled())
    const invalidate = vi.spyOn(qc!, 'invalidateQueries')
    act(() => copied({ ...result, markedRead: true }))
    expect(onHidden).not.toHaveBeenCalled()
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.emailLists() })
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.tree() })
    expect(invalidate).toHaveBeenCalledWith({ queryKey: mailKeys.overviews() })
    expect(screen.queryByText(t('mail:verificationCopied'))).not.toBeInTheDocument()
    focus.mockRestore()
  })
})
