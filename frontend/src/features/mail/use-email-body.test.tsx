import { StrictMode, type ReactNode } from 'react'
import { QueryClientProvider } from '@tanstack/react-query'
import { act, renderHook, waitFor } from '@testing-library/react'
import { describe, expect, it, vi } from 'vitest'
import type { Account, EmailDetail, Folder } from '@/generated/accounts'
import { exampleAccount, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { createQueryClient, mailKeys } from '@/lib/query-client'
import type { MailxClient } from '@/lib/mailx-client'
import { clearRemovedAccount } from './account-removal'
import { BODY_AUTO_RETRY_COOLDOWN_MS, bodyIdentity, canRefetchEmailBody, useConversationCardBody, useEmailBody, usePrefetchEmail } from './use-email-body'
import { createBodyDownloadQueue } from './body-download-queue'

const account = exampleAccount()
const state = exampleSyncState()
function mail(id = 'one', ready = false): EmailDetail {
  return {
    summary: { id, accountId: account.id, folderId: 'inbox', subject: id, from: { name: null, address: 'test@example.com' },
      receivedAt: '2026-10-20T00:00:00Z', isRead: false, isStarred: false, pendingChanges: false, matchSnippet: null, senderGroup: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, hasAttachment: false,
      bodyState: ready ? 'ready' : 'missing', previewState: ready ? 'ready' : 'missing', offlineState: ready ? 'offlineReady' : 'headersOnly', preview: ready ? 'cached preview' : '' },
    to: [], cc: [], replyTo: [], attachments: [], receivedAs: null, bodyFailure: null,
    body: ready ? { text: 'cached text', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } : null,
  }
}
function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => { resolve = done })
  return { promise, resolve }
}
function setup() {
  const client = testClient([account])
  client.getEmail.mockImplementation(async (id) => mail(id))
  const cache = createQueryClient()
  const wrapper = ({ children }: { children: ReactNode }) => <StrictMode><QueryClientProvider client={cache}>{children}</QueryClientProvider></StrictMode>
  return { client, cache, wrapper }
}

describe('on-demand body queries', () => {
  it('withdraws a download immediately when its account is removed before the next tree render', async () => {
    const { client, cache, wrapper } = setup()
    const listeners = new Set<Parameters<MailxClient['onAccountRemoved']>[0]>()
    client.onAccountRemoved.mockImplementation((listener) => { listeners.add(listener); return () => { listeners.delete(listener) } })
    const download = deferred<EmailDetail>()
    client.fetchBody.mockReturnValue(download.promise)
    const { result } = renderHook(() => useEmailBody(client, mail().summary, [account], { [account.id]: state }), { wrapper })
    await waitFor(() => expect(client.fetchBody).toHaveBeenCalledTimes(1))
    await act(async () => {
      const report = { accountId: account.id, draftIds: [], credentialsPending: false }
      listeners.forEach((listener) => listener(report))
      clearRemovedAccount(cache, report)
      download.resolve(mail('one', true))
    })
    expect(result.current.identity).toBe('')
    expect(cache.getQueriesData({ queryKey: mailKeys.email('one') }).some(([, data]) => (data as EmailDetail | undefined)?.body?.text === 'cached text')).toBe(false)
  })

  it.each(['network', 'providerPolicy'] as const)('downloads once in StrictMode, preserves %s without automatic retries, and keeps a manual retry over old headers', async (bodyFailure) => {
    const { client, wrapper } = setup()
    client.fetchBody.mockResolvedValueOnce({ ...mail(), summary: { ...mail().summary, bodyState: 'failed' }, bodyFailure })
    const { result, rerender } = renderHook(({ id }) => useEmailBody(client, { id, accountId: account.id }, [account], { [account.id]: state }), { wrapper, initialProps: { id: 'one' } })
    await waitFor(() => expect(result.current.email?.bodyFailure).toBe(bodyFailure))
    rerender({ id: 'two' })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('failed'))
    rerender({ id: 'one' })
    await waitFor(() => expect(result.current.email?.bodyFailure).toBe(bodyFailure))
    expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(1)
    client.fetchBody.mockResolvedValue(mail('one', true))
    act(() => { result.current.download(); result.current.download() })
    await waitFor(() => expect(result.current.email?.body?.text).toBe('cached text'))
    expect(result.current.email?.summary.bodyState).toBe('ready')
    expect(result.current.email?.summary.preview).toBe('cached preview')
    expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(2)
  })

  it('cancels an older detail refetch before writing the downloaded result', async () => {
    const { client, cache, wrapper } = setup()
    const download = deferred<EmailDetail>()
    client.fetchBody.mockReturnValue(download.promise)
    const { result } = renderHook(() => useEmailBody(client, { id: 'one', accountId: account.id }, [account], { [account.id]: state }), { wrapper })
    await waitFor(() => expect(client.fetchBody).toHaveBeenCalledTimes(1))
    const stale = deferred<EmailDetail>()
    client.getEmail.mockReturnValue(stale.promise)
    void cache.invalidateQueries({ queryKey: mailKeys.email('one') })
    await waitFor(() => expect(client.getEmail).toHaveBeenCalledTimes(2))
    await act(async () => download.resolve(mail('one', true)))
    await waitFor(() => expect(result.current.email?.body).not.toBeNull())
    await act(async () => stale.resolve(mail()))
    expect(result.current.email?.summary.bodyState).toBe('ready')
  })

  it.each(['revision', 'source', 'generation'] as const)('discards a late download after %s changes', async (change) => {
    const { client, cache, wrapper } = setup()
    const old = deferred<EmailDetail>()
    client.fetchBody.mockReturnValueOnce(old.promise).mockResolvedValue({ ...mail('one', true), body: { text: 'current', hasHtml: false, truncated: false, remoteImagesBlocked: 0 } })
    const { result, rerender } = renderHook(({ account: current, sync }) => useEmailBody(client, mail().summary, [current], { [current.id]: sync }), { wrapper, initialProps: { account, sync: state } })
    await waitFor(() => expect(client.fetchBody).toHaveBeenCalledTimes(1))
    const next = { ...account, revision: change === 'revision' ? account.revision + 1 : account.revision, mailboxSourceId: change === 'source' ? 'replacement' : account.mailboxSourceId }
    rerender({ account: next, sync: { ...state, mailboxSourceId: next.mailboxSourceId, generation: change === 'generation' ? 2 : state.generation } })
    await waitFor(() => expect(result.current.email?.body?.text).toBe('current'))
    await act(async () => old.resolve(mail('one', true)))
    expect(result.current.email?.body?.text).toBe('current')
    expect(cache.getQueryData<EmailDetail>([...mailKeys.email('one'), bodyIdentity(account, state)])?.body).toBeNull()
  })

  it('keeps different messages independent while downloads overlap', async () => {
    const { client, wrapper } = setup()
    const first = deferred<EmailDetail>()
    client.fetchBody.mockImplementation((id) => id === 'one' ? first.promise : Promise.resolve(mail(id, true)))
    const { result, rerender } = renderHook(({ id }) => useEmailBody(client, { id, accountId: account.id }, [account], { [account.id]: state }), { wrapper, initialProps: { id: 'one' } })
    await waitFor(() => expect(client.fetchBody).toHaveBeenCalledTimes(1))
    rerender({ id: 'two' })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('ready'))
    await act(async () => first.resolve(mail('one', true)))
    expect(result.current.email?.summary.id).toBe('two')
    rerender({ id: 'one' })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('ready'))
    expect(client.fetchBody).toHaveBeenCalledTimes(2)
  })

  it('shows the message\'s own flags, so a message missing from every list still reads correctly', async () => {
    const { client, wrapper } = setup()
    client.getEmail.mockImplementation(async (id) => ({
      ...mail(id, true), summary: { ...mail(id, true).summary, isRead: true, isStarred: true, pendingChanges: true },
    }))
    const { result } = renderHook(() => useEmailBody(client, { id: 'only-here', accountId: account.id }, [account], { [account.id]: state }), { wrapper })
    await waitFor(() => expect(result.current.email).not.toBeNull())
    expect(result.current.email?.summary).toMatchObject({ isRead: true, isStarred: true, pendingChanges: true })
  })

  it('opens nothing without a message', () => {
    const { client, wrapper } = setup()
    const { result } = renderHook(() => useEmailBody(client, null, [account], { [account.id]: state }), { wrapper })
    expect(result.current.email).toBeNull()
    expect(client.getEmail).not.toHaveBeenCalled()
    expect(client.warmBodySession).not.toHaveBeenCalled()
  })

  it('opens a prefetched message from the cache without reading it again', async () => {
    const { client, wrapper } = setup()
    client.getEmail.mockImplementation(async (id) => mail(id, true))
    const { result } = renderHook(() => {
      const prefetch = usePrefetchEmail(client, [account], { [account.id]: state })
      return { prefetch }
    }, { wrapper })
    await act(async () => { result.current.prefetch({ id: 'one', accountId: account.id }) })
    await waitFor(() => expect(client.getEmail).toHaveBeenCalledTimes(1))
    // A message of an unknown account is not read.
    await act(async () => { result.current.prefetch({ id: 'other', accountId: 'gone' }) })
    expect(client.getEmail).toHaveBeenCalledTimes(1)

    const opened = renderHook(() => useEmailBody(client, { id: 'one', accountId: account.id }, [account], { [account.id]: state }), { wrapper })
    expect(opened.result.current.email?.body?.text).toBe('cached text')
    expect(client.getEmail).toHaveBeenCalledTimes(1)
    expect(client.fetchBody).not.toHaveBeenCalled()
  })

  it('hints a connection warm-up only once the opened body is ready, never for a local copy', async () => {
    const { client, wrapper } = setup()
    const download = deferred<EmailDetail>()
    client.fetchBody.mockReturnValue(download.promise)
    const { result, rerender } = renderHook(({ id }) => useEmailBody(client, { id, accountId: account.id }, [account], { [account.id]: state }), { wrapper, initialProps: { id: 'one' } })
    await waitFor(() => expect(client.fetchBody).toHaveBeenCalledTimes(1))
    // A missing body is downloaded, not warmed.
    expect(client.warmBodySession).not.toHaveBeenCalled()
    await act(async () => { download.resolve(mail('one', true)) })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('ready'))
    await waitFor(() => expect(client.warmBodySession).toHaveBeenCalledWith('one'))

    client.warmBodySession.mockClear()
    client.getEmail.mockImplementation(async (id) => {
      const local = mail(id, true)
      return { ...local, summary: { ...local.summary, localOnly: true } }
    })
    rerender({ id: 'local-sent:copy' })
    await waitFor(() => expect(result.current.email?.summary.id).toBe('local-sent:copy'))
    expect(client.warmBodySession).not.toHaveBeenCalled()
  })

  it('keeps failed body attempts locked during cooldown and retries transient failures after it', async () => {
    const { client, wrapper } = setup()
    let oneState = mail('one')
    client.getEmail.mockImplementation(async (id) => id === 'one' ? oneState : mail('two', true))
    let now = 1_000
    const clock = vi.spyOn(Date, 'now').mockImplementation(() => now)
    client.fetchBody
      .mockImplementation(async (id) => {
        if (id !== 'one') return mail(id, true)
        if (oneState.summary.bodyState === 'missing') {
          oneState = { ...oneState, summary: { ...oneState.summary, bodyState: 'failed' } }
          throw new Error('temporary network failure')
        }
        oneState = mail('one', true)
        return oneState
      })
    const { result, rerender } = renderHook(({ id }) => useEmailBody(client, { id, accountId: account.id }, [account], { [account.id]: state }), { wrapper, initialProps: { id: 'one' } })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('failed'))
    expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(1)
    now += BODY_AUTO_RETRY_COOLDOWN_MS - 1
    rerender({ id: 'two' })
    await waitFor(() => expect(result.current.email?.summary.id).toBe('two'))
    rerender({ id: 'one' })
    await waitFor(() => expect(result.current.email?.summary.id).toBe('one'))
    expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(1)
    now += BODY_AUTO_RETRY_COOLDOWN_MS
    rerender({ id: 'two' })
    await waitFor(() => expect(result.current.email?.summary.id).toBe('two'))
    rerender({ id: 'one' })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('ready'))
    expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(2)
    clock.mockRestore()
  })

  it.each(['providerPolicy', 'authentication', 'tooLarge', 'corrupt'] as const)('does not automatically retry %s after cooldown', async (bodyFailure) => {
    const { client, wrapper } = setup()
    let now = 5_000
    const clock = vi.spyOn(Date, 'now').mockImplementation(() => now)
    try {
      client.fetchBody.mockResolvedValue({ ...mail(), summary: { ...mail().summary, bodyState: 'failed' }, bodyFailure })
      const { result, rerender } = renderHook(({ id }) => useEmailBody(client, { id, accountId: account.id }, [account], { [account.id]: state }), { wrapper, initialProps: { id: 'one' } })
      await waitFor(() => expect(result.current.email?.bodyFailure).toBe(bodyFailure))
      now += BODY_AUTO_RETRY_COOLDOWN_MS
      rerender({ id: 'two' })
      rerender({ id: 'one' })
      await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('failed'))
      expect(client.fetchBody).toHaveBeenCalledTimes(1)
    } finally {
      clock.mockRestore()
    }
  })

  it.each(['reader', 'conversation card'] as const)('keeps a failed body and its retry in the %s when the core has no trace of the failure', async (where) => {
    const { client, cache, wrapper } = setup()
    client.fetchBody.mockRejectedValueOnce(new Error('the call never reached the core'))
    const queue = createBodyDownloadQueue()
    const { result } = renderHook(() => {
      const reader = useEmailBody(client, where === 'reader' ? mail().summary : null, [account], { [account.id]: state })
      const card = useConversationCardBody({ client, message: mail().summary, identity: bodyIdentity(account, state), queue, enabled: where !== 'reader', priority: 1 })
      return where === 'reader' ? reader : card
    }, { wrapper })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('failed'))

    // A sync has it read again: the star is new, the body is still `missing` to the core.
    client.getEmail.mockImplementation(async (id) => ({ ...mail(id), summary: { ...mail(id).summary, isStarred: true } }))
    await act(async () => { await cache.invalidateQueries({ queryKey: mailKeys.email('one') }) })
    await waitFor(() => expect(result.current.email?.summary.isStarred).toBe(true))
    expect(result.current.email?.summary.bodyState).toBe('failed')
    expect(client.fetchBody).toHaveBeenCalledTimes(1)

    client.fetchBody.mockResolvedValue(mail('one', true))
    act(() => result.current.download())
    await waitFor(() => expect(result.current.email?.body?.text).toBe('cached text'))
    // Once it is there, what the core says counts again.
    client.getEmail.mockImplementation(async (id) => mail(id))
    client.fetchBody.mockReturnValue(new Promise(() => undefined))
    await act(async () => { await cache.invalidateQueries({ queryKey: mailKeys.email('one') }) })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('missing'))
  })

  it('applies attempt cooldown and transient recovery to conversation cards across unmount and remount', async () => {
    const { client, wrapper } = setup()
    let oneState = mail('one')
    client.getEmail.mockImplementation(async (id) => id === 'one' ? oneState : mail('two', true))
    let now = 10_000
    const clock = vi.spyOn(Date, 'now').mockImplementation(() => now)
    try {
      client.fetchBody
        .mockImplementation(async (id) => {
          if (id !== 'one') return mail(id, true)
          if (oneState.summary.bodyState === 'missing') {
            oneState = { ...oneState, summary: { ...oneState.summary, bodyState: 'failed' }, bodyFailure: 'network' }
            return oneState
          }
          oneState = mail('one', true)
          return oneState
        })
      const queue = createBodyDownloadQueue()
      const props = { client, message: { id: 'one', accountId: account.id }, identity: bodyIdentity(account, state), queue, enabled: true, priority: 1 }

      const first = renderHook(() => useConversationCardBody(props), { wrapper })
      await waitFor(() => expect(first.result.current.email?.summary.bodyState).toBe('failed'))
      expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(1)
      first.unmount()

      now += BODY_AUTO_RETRY_COOLDOWN_MS - 1
      const duringCooldown = renderHook(() => useConversationCardBody(props), { wrapper })
      await waitFor(() => expect(duringCooldown.result.current.email?.summary.bodyState).toBe('failed'))
      expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(1)
      duringCooldown.unmount()

      now += 1
      const afterCooldown = renderHook(() => useConversationCardBody(props), { wrapper })
      await waitFor(() => expect(afterCooldown.result.current.email?.summary.bodyState).toBe('ready'))
      expect(client.fetchBody.mock.calls.filter(([id]) => id === 'one')).toHaveLength(2)
      afterCooldown.unmount()
    } finally {
      clock.mockRestore()
    }
  })

  it('refetches a ready body with force=true, increments reloadVersion on success, and preserves it on failure', async () => {
    const { client, wrapper } = setup()
    client.getEmail.mockResolvedValue(mail('one', true))
    client.fetchBody
      .mockResolvedValueOnce({
        ...mail('one', true),
        body: { text: 'freshly reloaded', hasHtml: true, truncated: false, remoteImagesBlocked: 0 },
      })
      .mockResolvedValueOnce({
        ...mail('one', true),
        body: { text: 'freshly reloaded', hasHtml: true, truncated: false, remoteImagesBlocked: 0 },
        bodyFailure: 'network',
      })
      .mockRejectedValueOnce(new Error('transport down'))

    const { result } = renderHook(() => useEmailBody(client, mail('one', true).summary, [account], { [account.id]: state }), { wrapper })
    await waitFor(() => expect(result.current.email?.body?.text).toBe('cached text'))
    expect(result.current.reloadVersion).toBe(0)

    act(() => result.current.refetch())
    await waitFor(() => expect(result.current.email?.body?.text).toBe('freshly reloaded'))
    expect(client.fetchBody).toHaveBeenLastCalledWith('one', { force: true })
    expect(result.current.reloadVersion).toBe(1)

    // A transient backend failure during forced refetch keeps the ready body clean and intact.
    act(() => result.current.refetch())
    await waitFor(() => expect(client.fetchBody).toHaveBeenCalledTimes(2))
    expect(result.current.email?.summary.bodyState).toBe('ready')
    expect(result.current.email?.body?.text).toBe('freshly reloaded')
    expect(result.current.email?.bodyFailure).toBeNull()
    expect(result.current.reloadVersion).toBe(1)

    // An IPC/transport rejection during forced refetch also preserves the cached ready body.
    act(() => result.current.refetch())
    await waitFor(() => expect(client.fetchBody).toHaveBeenCalledTimes(3))
    expect(result.current.email?.summary.bodyState).toBe('ready')
    expect(result.current.email?.body?.text).toBe('freshly reloaded')
  })

  it('allows body refetch only for remote-linked IMAP and EWS messages', () => {
    const remoteFolder: Folder = {
      id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
      origin: 'remote', selectable: true, countsKnown: true, totalCount: 1, unreadCount: 0,
      archivedCount: 0, archivedUnreadCount: 0,
    }
    const localFolder: Folder = { ...remoteFolder, id: 'local-f', origin: 'local' }
    const accountBase = { ...account } as Record<string, unknown>
    delete accountBase.imap
    delete accountBase.smtp
    const pop3Account: Account = {
      ...accountBase,
      id: 'acc-pop3',
      backend: 'pop3',
      pop3: { host: 'pop.example.com', port: 995, tls: 'implicit', username: 'test@example.com' },
      smtp: null,
      authentication: { kind: 'pop3', pop3: { credentialConfigured: true, trust: 'trusted', generation: 1 }, smtp: null },
      serverCopyPolicy: { mode: 'keepForever', keepDays: null },
      firstSyncMarkHistoryRead: false,
      firstSyncCompletedAt: null,
    } as unknown as Account
    const localAccount: Account = {
      ...accountBase,
      id: 'acc-local',
      backend: 'local',
      authentication: { kind: 'local' },
    } as unknown as Account
    const ewsAccount: Account = {
      ...accountBase,
      id: 'acc-ews',
      backend: 'ews',
      ews: { url: 'https://mail.example.com/EWS/Exchange.asmx', username: 'test@example.com' },
    } as unknown as Account
    const graphAccount: Account = {
      ...accountBase,
      id: 'acc-graph',
      backend: 'graph',
    } as unknown as Account

    const base = mail('one', true).summary
    expect(canRefetchEmailBody(base, [account], [remoteFolder])).toBe(true)
    expect(canRefetchEmailBody({ ...base, accountId: ewsAccount.id }, [ewsAccount], [{ ...remoteFolder, accountId: ewsAccount.id }])).toBe(true)
    expect(canRefetchEmailBody({ ...base, accountId: graphAccount.id }, [graphAccount], [{ ...remoteFolder, accountId: graphAccount.id }])).toBe(true)
    expect(canRefetchEmailBody({ ...base, localOnly: true }, [account], [remoteFolder])).toBe(false)
    expect(canRefetchEmailBody({ ...base, folderId: 'local-f' }, [account], [localFolder])).toBe(false)
    expect(canRefetchEmailBody({ ...base, accountId: pop3Account.id }, [pop3Account], [{ ...remoteFolder, accountId: pop3Account.id }])).toBe(false)
    expect(canRefetchEmailBody({ ...base, accountId: localAccount.id }, [localAccount], [{ ...remoteFolder, accountId: localAccount.id }])).toBe(false)
  })

  it('does not auto-retry parse failures on open, and sends force: true on explicit Retry', async () => {
    const { client, wrapper } = setup()
    const failedParse: EmailDetail = {
      ...mail('one', false),
      summary: { ...mail('one', false).summary, bodyState: 'failed', offlineState: 'headersOnly' },
      bodyFailure: 'parse',
    }
    client.getEmail.mockResolvedValue(failedParse)
    client.fetchBody.mockResolvedValueOnce(mail('one', true))
    const { result } = renderHook(() => useEmailBody(client, { id: 'one', accountId: account.id }, [account], { [account.id]: state }), { wrapper })
    await waitFor(() => expect(result.current.email?.bodyFailure).toBe('parse'))
    expect(client.fetchBody).not.toHaveBeenCalled()

    await act(async () => { result.current.download() })
    await waitFor(() => expect(result.current.email?.summary.bodyState).toBe('ready'))
    expect(client.fetchBody).toHaveBeenCalledWith('one', { force: true })
  })
})
