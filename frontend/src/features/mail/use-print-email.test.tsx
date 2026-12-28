import { describe, expect, it, vi, beforeEach } from 'vitest'
import { act, renderHook } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import type { EmailSummary, OpenPgpMessageResult } from '@/generated/accounts'
import { testClient } from '@/features/accounts/test-fixtures'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { MailxClientError } from '@/lib/mailx-client'
import { openPgpKeys } from '@/lib/query-client'
import * as host from '@/lib/host'
import { rememberSessionImageGrant } from './remote-image-trust'
import { MAX_PRINT_MESSAGES, usePrintEmail } from './use-print-email'

function makeSummary(id: string, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    id,
    accountId: 'acc-1',
    folderId: 'fld-inbox',
    subject: `Subject ${id}`,
    from: { name: 'Alice', address: 'alice@example.com' },
    to: { addresses: [{ name: 'Bob', address: 'bob@example.com' }], total: 1 },
    preview: 'Hello',
    receivedAt: '2026-04-01T10:00:00Z',
    isRead: true,
    isStarred: false,
    hasAttachment: false,
    bodyState: 'ready',
    previewState: 'ready',
    offlineState: 'offlineReady',
    pendingChanges: false,
    archived: false,
    localOnly: false,
    matchSnippet: null,
    senderGroup: null,
    ...overrides,
  }
}

function makeWrapper(queryClient: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  }
}

describe('usePrintEmail', () => {
  beforeEach(() => {
    vi.restoreAllMocks()
  })

  it('downloads uncached bodies on demand and forwards translation, session image grant, and OpenPGP flags', async () => {
    vi.spyOn(host, 'currentHost').mockReturnValue('desktop')
    const client = testClient()
    client.fetchBody.mockResolvedValue({
      summary: makeSummary('m-1'),
      to: [],
      cc: [],
      receivedAs: null,
      replyTo: [],
      body: { text: 'Hello', hasHtml: true, remoteImagesBlocked: 0, truncated: false },
      bodyFailure: null,
      attachments: [],
    })
    const queryClient = new QueryClient()
    const decryptedResult: OpenPgpMessageResult = {
      status: 'decrypted',
      message: {
        encryption: 'pgpMime',
        decryptedWith: 'FINGERPRINT',
        subject: 'Secret',
        text: 'Decrypted text',
        hasHtml: true,
        hasUnencryptedText: false,
        truncated: false,
        attachments: [],
        signature: { kind: 'unsigned' },
      },
    }
    queryClient.setQueryData(openPgpKeys.message('m-pgp'), decryptedResult)
    rememberSessionImageGrant(client, 'm-1')

    const { result } = renderHook(
      () => usePrintEmail({
        client,
        securitySettings: { remoteImages: 'ask', senderAvatars: true, trustedImageSenders: [], trustedImageDomains: [] },
        getActiveTranslation: () => ({
          emailId: 'm-1',
          translation: {
            available: true,
            translationVisible: true,
            comparing: true,
            comparisonLayout: 'inline',
            comparisonStyle: 'quote',
            status: {
              targetLanguage: 'zh-Hans',
              translation: {
                provider: 'ai',
                sourceLanguage: 'en',
                subject: '译文主题',
                partial: false,
              },
            },
          } as never,
        }),
      }),
      { wrapper: makeWrapper(queryClient) },
    )

    await act(async () => {
      await result.current.printMessages([
        makeSummary('m-1', { bodyState: 'missing' }),
        makeSummary('m-pgp', { bodyState: 'ready' }),
      ])
    })

    expect(client.fetchBody).toHaveBeenCalledTimes(1)
    expect(client.fetchBody).toHaveBeenCalledWith('m-1')
    expect(client.printEmails).toHaveBeenCalledWith([
      {
        emailId: 'm-1',
        loadRemoteImages: true,
        translation: 'zh-Hans',
        comparisonLayout: 'inline',
        comparisonStyle: 'quote',
        openpgpDecrypted: false,
      },
      {
        emailId: 'm-pgp',
        loadRemoteImages: false,
        translation: null,
        comparisonLayout: null,
        comparisonStyle: null,
        openpgpDecrypted: true,
      },
    ])
  })

  it('refuses printing a single undecrypted OpenPGP message when secret key is missing', async () => {
    vi.spyOn(host, 'currentHost').mockReturnValue('desktop')
    const client = testClient()
    const queryClient = new QueryClient()
    const lockedResult: OpenPgpMessageResult = {
      status: 'noSecretKey',
      encryption: 'pgpMime',
      recipientKeyIds: ['ABCDEF'],
    }
    queryClient.setQueryData(openPgpKeys.message('m-locked'), lockedResult)

    const { result } = renderHook(
      () => usePrintEmail({ client }),
      { wrapper: makeWrapper(queryClient) },
    )

    await act(async () => {
      await result.current.printMessages([makeSummary('m-locked')])
    })

    expect(client.printEmails).not.toHaveBeenCalled()
  })

  it('opens a blank tab synchronously on browser hosts and navigates to bodyPrintUrl', async () => {
    vi.spyOn(host, 'currentHost').mockReturnValue('browser')
    const replace = vi.fn()
    const close = vi.fn()
    const fakePopup = {
      opener: window,
      closed: false,
      close,
      location: { replace },
    } as unknown as Window
    const openSpy = vi.spyOn(window, 'open').mockReturnValue(fakePopup)
    const client = testClient()
    client.printEmails.mockResolvedValue({ printToken: 'tok-abc' })
    const queryClient = new QueryClient()

    const { result } = renderHook(
      () => usePrintEmail({ client }),
      { wrapper: makeWrapper(queryClient) },
    )

    await act(async () => {
      await result.current.printMessages([makeSummary('m-web')])
    })

    expect(openSpy).toHaveBeenCalledWith('about:blank', '_blank')
    expect(fakePopup.opener).toBeNull()
    expect(replace).toHaveBeenCalledWith(expect.stringContaining('/body/print/tok-abc'))
    expect(close).not.toHaveBeenCalled()
  })

  it('rejects printing more than MAX_PRINT_MESSAGES without opening a popup or fetching bodies', async () => {
    vi.spyOn(host, 'currentHost').mockReturnValue('browser')
    const openSpy = vi.spyOn(window, 'open')
    const toastSpy = vi.spyOn(toast, 'error').mockImplementation(() => '')
    const client = testClient()
    const queryClient = new QueryClient()
    const targets = Array.from({ length: MAX_PRINT_MESSAGES + 1 }, (_, i) =>
      makeSummary(`m-${i}`, { bodyState: 'missing' }),
    )

    const { result } = renderHook(
      () => usePrintEmail({ client }),
      { wrapper: makeWrapper(queryClient) },
    )

    await act(async () => {
      await result.current.printMessages(targets)
    })

    expect(openSpy).not.toHaveBeenCalled()
    expect(client.fetchBody).not.toHaveBeenCalled()
    expect(client.printEmails).not.toHaveBeenCalled()
    expect(toastSpy).toHaveBeenCalledWith(t('mail:printTooManyMessages', { max: MAX_PRINT_MESSAGES }))
  })

  it('does not flash a browser popup for cached noSecretKey and maps backend openPgpDecryptFailed to cannotPrintEncrypted', async () => {
    vi.spyOn(host, 'currentHost').mockReturnValue('browser')
    const openSpy = vi.spyOn(window, 'open')
    const toastSpy = vi.spyOn(toast, 'error').mockImplementation(() => '')
    const client = testClient()
    const queryClient = new QueryClient()
    const lockedCached: OpenPgpMessageResult = {
      status: 'noSecretKey',
      encryption: 'pgpMime',
      recipientKeyIds: ['ABCDEF'],
    }
    queryClient.setQueryData(openPgpKeys.message('m-cached-locked'), lockedCached)

    const { result } = renderHook(
      () => usePrintEmail({ client }),
      { wrapper: makeWrapper(queryClient) },
    )

    await act(async () => {
      await result.current.printMessages([makeSummary('m-cached-locked')])
    })
    expect(openSpy).not.toHaveBeenCalled()
    expect(toastSpy).toHaveBeenCalledWith(t('mail:cannotPrintEncrypted'))

    // Uncached single encrypted email where backend rejects with openPgpDecryptFailed
    toastSpy.mockClear()
    const close = vi.fn()
    openSpy.mockReturnValue({
      opener: window,
      closed: false,
      close,
      location: { replace: vi.fn() },
    } as unknown as Window)
    client.printEmails.mockRejectedValue(
      new MailxClientError({ code: 'openPgpDecryptFailed', message: 'decrypt failed', field: null }),
    )

    await act(async () => {
      await result.current.printMessages([makeSummary('m-uncached-locked')])
    })
    expect(close).toHaveBeenCalled()
    expect(toastSpy).toHaveBeenCalledWith(t('mail:cannotPrintEncrypted'))
  })
})
