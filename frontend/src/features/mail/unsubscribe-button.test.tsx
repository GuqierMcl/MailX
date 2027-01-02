import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import type { EmailDetail } from '@/generated/accounts'
import { describeUnsubscribe } from './unsubscribe-utils'
import { EmailView } from './email-view'
import { ConversationView } from './conversation-view'
import { createBodyDownloadQueue } from './body-download-queue'

let forceThrowUnsubscribe = false

vi.mock('./unsubscribe-button', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./unsubscribe-button')>()
  return {
    ...actual,
    UnsubscribeButton: (props: React.ComponentProps<typeof actual.UnsubscribeButton>) => {
      if (forceThrowUnsubscribe) throw new Error('unsubscribe render failure')
      return <actual.UnsubscribeButton {...props} />
    },
  }
})

function sampleEmail(overrides: Partial<EmailDetail> = {}): EmailDetail {
  return {
    summary: {
      id: 'msg-1',
      accountId: 'acc-1',
      folderId: 'inbox-1',
      subject: 'Weekly Digest #42',
      from: { name: 'Weekly Digest', address: 'digest@news.example.com' },
      receivedAt: '2026-12-08T08:00:00Z',
      preview: 'Top stories this week',
      bodyState: 'ready',
      previewState: 'ready',
      offlineState: 'offlineReady',
      isRead: false,
      isStarred: false,
      hasAttachment: false,
      pendingChanges: false,
      matchSnippet: null,
      senderGroup: null,
      to: { addresses: [{ name: 'Me', address: 'me@example.com' }], total: 1 },
      localOnly: false,
      archived: false,
    },
    to: [{ name: 'Me', address: 'me@example.com' }],
    cc: [],
    replyTo: [],
    receivedAs: null,
    bodyFailure: null,
    body: {
      text: 'Hello reader, this is the digest body.',
      hasHtml: false,
      truncated: false,
      remoteImagesBlocked: 0,
    },
    attachments: [],
    unsubscribe: {
      webUrl: 'https://news.example.com/unsubscribe?token=abc',
      mailtoUrl: 'mailto:unsub@news.example.com?subject=unsubscribe',
    },
    ...overrides,
  }
}

afterEach(() => {
  forceThrowUnsubscribe = false
  vi.restoreAllMocks()
})

describe('describeUnsubscribe', () => {
  it('prefers https over mailto, and mailto over unencrypted http', () => {
    expect(describeUnsubscribe({
      webUrl: 'https://news.example.com/optout',
      mailtoUrl: 'mailto:leave@news.example.com',
    })).toMatchObject({
      primary: 'web',
      web: { host: 'news.example.com', isHttp: false },
      mailto: { recipient: 'leave@news.example.com' },
    })

    expect(describeUnsubscribe({
      webUrl: 'http://news.example.com/optout',
      mailtoUrl: 'mailto:leave@news.example.com',
    })).toMatchObject({
      primary: 'mailto',
      web: { host: 'news.example.com', isHttp: true },
      mailto: { recipient: 'leave@news.example.com' },
    })

    expect(describeUnsubscribe({
      webUrl: 'javascript:alert(1)',
      mailtoUrl: 'mailto:',
    })).toBeNull()
  })
})

describe('quick unsubscribe in EmailView', () => {
  it('shows inline unsubscribe beside sender, confirms domain/URL before opening browser, and offers mailto fallback', async () => {
    const client = testClient()
    const onMailto = vi.fn()
    render(
      <EmailView
        client={client}
        email={sampleEmail()}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        onMailto={onMailto}
      />,
    )

    const trigger = screen.getByRole('button', { name: '退订' })
    expect(client.openExternalLink).not.toHaveBeenCalled()
    await userEvent.click(trigger)

    expect(await screen.findByText('前往网页退订？')).toBeInTheDocument()
    expect(screen.getByText(/将使用系统浏览器打开来自 news\.example\.com 的退订页面/)).toBeInTheDocument()
    expect(screen.getByText('https://news.example.com/unsubscribe?token=abc')).toBeInTheDocument()

    // Secondary mailto action opens prefilled draft instead of browser.
    await userEvent.click(screen.getByRole('button', { name: '改用邮件退订' }))
    expect(onMailto).toHaveBeenCalledExactlyOnceWith('mailto:unsub@news.example.com?subject=unsubscribe')
    expect(client.openExternalLink).not.toHaveBeenCalled()

    // Reopen and confirm browser open.
    await userEvent.click(trigger)
    await userEvent.click(await screen.findByRole('button', { name: '在浏览器中打开' }))
    await waitFor(() => expect(client.openExternalLink).toHaveBeenCalledExactlyOnceWith('https://news.example.com/unsubscribe?token=abc'))
  })

  it('opens prefilled draft for mailto-only unsubscribe headers and hides trigger when absent or own sender', async () => {
    const client = testClient()
    const onMailto = vi.fn()
    const { rerender } = render(
      <EmailView
        client={client}
        email={sampleEmail({ unsubscribe: { webUrl: null, mailtoUrl: 'mailto:stop@example.com?subject=leave' } })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        onMailto={onMailto}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    expect(await screen.findByText('写邮件退订？')).toBeInTheDocument()
    expect(screen.getByText(/stop@example\.com/)).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '打开退订草稿' }))
    expect(onMailto).toHaveBeenCalledExactlyOnceWith('mailto:stop@example.com?subject=leave')

    // Absent unsubscribe hides button.
    rerender(
      <EmailView
        client={client}
        email={sampleEmail({ unsubscribe: undefined })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        onMailto={onMailto}
      />,
    )
    expect(screen.queryByRole('button', { name: '退订' })).not.toBeInTheDocument()

    // Own sender hides button even if unsubscribe header exists.
    rerender(
      <EmailView
        client={client}
        email={sampleEmail()}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        onMailto={onMailto}
        addressActions={{ isOwnAddress: (address) => address === 'digest@news.example.com' }}
      />,
    )
    expect(screen.queryByRole('button', { name: '退订' })).not.toBeInTheDocument()
  })

  it('requires inspecting the unencrypted http URL and warning before opening when switching from mailto primary', async () => {
    const client = testClient()
    const onMailto = vi.fn()
    render(
      <EmailView
        client={client}
        email={sampleEmail({
          unsubscribe: {
            webUrl: 'http://tracker.example.com/unsub?id=9',
            mailtoUrl: 'mailto:leave@good.example.com',
          },
        })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        onMailto={onMailto}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    expect(await screen.findByText('写邮件退订？')).toBeInTheDocument()
    // Switching to web link must first show the web confirmation + HTTP warning, NOT open browser immediately.
    await userEvent.click(screen.getByRole('button', { name: '改用网页退订' }))
    expect(client.openExternalLink).not.toHaveBeenCalled()
    expect(await screen.findByText('前往网页退订？')).toBeInTheDocument()
    expect(screen.getByText('http://tracker.example.com/unsub?id=9')).toBeInTheDocument()
    expect(screen.getByText('此退订链接未加密（http://）。')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '在浏览器中打开' }))
    await waitFor(() => expect(client.openExternalLink).toHaveBeenCalledExactlyOnceWith('http://tracker.example.com/unsub?id=9'))
  })

  it('isolates failures in UnsubscribeButton under FailureBoundary without breaking reading or basic actions', async () => {
    const errorSpy = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    forceThrowUnsubscribe = true
    const client = testClient()
    const onRespond = vi.fn()

    render(
      <EmailView
        client={client}
        email={sampleEmail()}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={onRespond}
      />,
    )

    expect(screen.getByText('Weekly Digest #42')).toBeInTheDocument()
    expect(screen.getByText('Hello reader, this is the digest body.')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '退订' })).not.toBeInTheDocument()
    await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('readingPane'))
    errorSpy.mockRestore()
  })
})

describe('quick unsubscribe in ConversationView', () => {
  it('opens unsubscribe dialog from an expanded incoming card without collapsing it, and hides trigger on own replies', async () => {
    const client = testClient()
    const incoming = sampleEmail({
      summary: {
        ...sampleEmail().summary,
        id: 'thread-in',
        from: { name: 'Weekly Digest', address: 'digest@news.example.com' },
      },
      body: { text: 'Incoming newsletter message.', hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
    })
    const ownReply = sampleEmail({
      summary: {
        ...sampleEmail().summary,
        id: 'thread-own',
        from: { name: 'Me', address: 'me@example.com' },
        receivedAt: '2026-12-08T09:00:00Z',
      },
      body: { text: 'My own reply.', hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
    })
    client.getEmail.mockImplementation(async (id) => (id === 'thread-own' ? ownReply : incoming))

    render(
      <ConversationView
        page={{ messages: [incoming.summary, ownReply.summary], possiblyIncomplete: false }}
        entryId="thread-in"
        activeMessageId="thread-in"
        activeBody={{
          email: incoming,
          loading: false,
          error: null,
          downloading: false,
          onDownload: vi.fn(),
          onRetryDetail: vi.fn(),
        }}
        identity="acc-1:thread-1"
        selfAddress="me@example.com"
        providerId={null}
        folders={[]}
        client={client}
        downloadQueue={createBodyDownloadQueue()}
        threadOrder="oldestFirst"
        onModeChange={vi.fn()}
        onActivate={vi.fn()}
        onClose={vi.fn()}
        onFlag={vi.fn()}
        onMarkRead={vi.fn()}
        onRespond={vi.fn()}
        onRequestPreviews={vi.fn()}
      />,
    )

    // Only the incoming message shows 退订 (not the own reply even though ownReply also carried unsubscribe metadata).
    const triggers = await screen.findAllByRole('button', { name: '退订' })
    expect(triggers).toHaveLength(1)

    await userEvent.click(triggers[0])
    expect(await screen.findByText('前往网页退订？')).toBeInTheDocument()
    // Card remains expanded and readable behind the dialog.
    expect(screen.getByText('Incoming newsletter message.')).toBeInTheDocument()
  })
})

describe('RFC 8058 One-Click unsubscribe in EmailView', () => {
  it('sends one-click POST, marks unsubscribed, and runs optional archive cleanup', async () => {
    const client = testClient()
    client.unsubscribeOneClick.mockResolvedValue({
      status: 'completed',
      httpStatus: 200,
      failure: null,
      unsubscribedAt: '2026-12-08T10:00:00.000Z',
    })
    client.cleanupSubscriptions.mockResolvedValue({
      action: 'archive',
      changedCount: 5,
      skippedNoTrashCount: 0,
      archiveUndoToken: 'undo-1',
      deletion: null,
    })

    render(
      <EmailView
        client={client}
        email={sampleEmail({
          unsubscribe: {
            webUrl: 'https://news.example.com/unsubscribe?token=abc',
            mailtoUrl: 'mailto:unsub@news.example.com?subject=unsubscribe',
            oneClick: true,
          },
        })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        onMailto={vi.fn()}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    expect(await screen.findByText('一键退订此发件人？')).toBeInTheDocument()
    expect(screen.getByText(/MailX 将通过当前账号的网络或代理向 news\.example\.com 发送加密的 HTTPS 退订请求/)).toBeInTheDocument()
    await userEvent.click(screen.getByRole('radio', { name: '归档' }))
    await userEvent.click(screen.getByRole('button', { name: '一键退订' }))

    await waitFor(() => expect(client.unsubscribeOneClick).toHaveBeenCalledExactlyOnceWith({
      accountId: 'acc-1',
      senderAddress: 'digest@news.example.com',
      emailId: 'msg-1',
    }))
    await waitFor(() => expect(client.cleanupSubscriptions).toHaveBeenCalledExactlyOnceWith({
      targets: [{ accountId: 'acc-1', senderAddress: 'digest@news.example.com' }],
      action: 'archive',
    }))
    expect(client.openExternalLink).not.toHaveBeenCalled()
  })

  it('shows browser confirmation and block-sender fallback on requiresBrowserFallback or targetBlocked', async () => {
    const client = testClient()
    client.unsubscribeOneClick.mockResolvedValueOnce({
      status: 'requiresBrowserFallback',
      httpStatus: 302,
      failure: null,
      unsubscribedAt: null,
    })
    const onBlock = vi.fn()

    const { rerender } = render(
      <EmailView
        client={client}
        email={sampleEmail({
          unsubscribe: {
            webUrl: 'https://news.example.com/unsubscribe?token=abc',
            mailtoUrl: null,
            oneClick: true,
          },
        })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        addressActions={{ onBlock }}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    await userEvent.click(await screen.findByRole('button', { name: '一键退订' }))
    expect(await screen.findByText('需要在浏览器中确认退订')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '在浏览器中打开' }))
    await waitFor(() => expect(client.openExternalLink).toHaveBeenCalledExactlyOnceWith('https://news.example.com/unsubscribe?token=abc'))

    // When target is blocked by SSRF guard, browser open button is suppressed and block sender stays available.
    client.unsubscribeOneClick.mockResolvedValueOnce({
      status: 'failed',
      httpStatus: null,
      failure: 'targetBlocked',
      unsubscribedAt: null,
    })
    rerender(
      <EmailView
        client={client}
        email={sampleEmail({
          unsubscribe: {
            webUrl: 'https://news.example.com/unsubscribe?token=abc',
            mailtoUrl: null,
            oneClick: true,
          },
        })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        addressActions={{ onBlock }}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    await userEvent.click(await screen.findByRole('button', { name: '一键退订' }))
    expect(await screen.findByText('一键退订未能完成')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '在浏览器中打开' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '屏蔽发件人' }))
    expect(onBlock).toHaveBeenCalledWith({ name: 'Weekly Digest', address: 'digest@news.example.com' })
  })

  it('allows optional manual mark after opening a legacy web unsubscribe link', async () => {
    const client = testClient()
    render(
      <EmailView
        client={client}
        email={sampleEmail()}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    const checkbox = await screen.findByRole('checkbox', { name: '打开后标记为已退订' })
    expect(checkbox).not.toBeChecked()
    await userEvent.click(checkbox)
    await userEvent.click(screen.getByRole('button', { name: '在浏览器中打开' }))
    await waitFor(() => expect(client.setSubscriptionState).toHaveBeenCalledExactlyOnceWith({
      accountId: 'acc-1',
      senderAddress: 'digest@news.example.com',
      state: 'unsubscribed',
      method: 'manualMarked',
    }))
  })

  it('invokes addressActions.onSubscriptionCleanedUp on archive and ignores stale one-click responses after switching messages', async () => {
    const client = testClient()
    let resolveFirst: ((value: { status: 'completed'; httpStatus: number; failure: null; unsubscribedAt: string }) => void) | null = null
    client.unsubscribeOneClick.mockImplementationOnce(() => new Promise((resolve) => {
      resolveFirst = resolve
    }))
    const onCleanedUp = vi.fn()

    const { rerender } = render(
      <EmailView
        client={client}
        email={sampleEmail({
          unsubscribe: {
            webUrl: 'https://news.example.com/unsubscribe?token=abc',
            mailtoUrl: null,
            oneClick: true,
          },
        })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        addressActions={{ onSubscriptionCleanedUp: onCleanedUp }}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    await userEvent.click(screen.getByRole('radio', { name: '归档' }))
    await userEvent.click(await screen.findByRole('button', { name: '一键退订' }))
    await waitFor(() => expect(client.unsubscribeOneClick).toHaveBeenCalledTimes(1))

    // Switch to another email before the first request settles.
    rerender(
      <EmailView
        client={client}
        email={sampleEmail({
          summary: {
            ...sampleEmail().summary,
            id: 'msg-2',
            from: { name: 'Other Digest', address: 'other@news.example.com' },
          },
          unsubscribe: {
            webUrl: 'https://other.example.com/unsubscribe?token=xyz',
            mailtoUrl: null,
            oneClick: true,
          },
        })}
        loading={false}
        error={null}
        downloading={false}
        onDownload={vi.fn()}
        onFlag={vi.fn()}
        onClose={vi.fn()}
        onRespond={vi.fn()}
        addressActions={{ onSubscriptionCleanedUp: onCleanedUp }}
      />,
    )

    resolveFirst!({ status: 'completed', httpStatus: 200, failure: null, unsubscribedAt: '2026-12-08T10:00:00.000Z' })
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(client.cleanupSubscriptions).not.toHaveBeenCalled()
    expect(onCleanedUp).not.toHaveBeenCalled()

    // Completing on the new message triggers archive cleanup and forwards onSubscriptionCleanedUp.
    client.unsubscribeOneClick.mockResolvedValueOnce({
      status: 'completed',
      httpStatus: 200,
      failure: null,
      unsubscribedAt: '2026-12-08T10:01:00.000Z',
    })
    client.cleanupSubscriptions.mockResolvedValueOnce({
      action: 'archive',
      changedCount: 3,
      skippedNoTrashCount: 0,
      archiveUndoToken: 'undo-2',
      deletion: null,
    })
    await userEvent.click(screen.getByRole('button', { name: '退订' }))
    await userEvent.click(screen.getByRole('radio', { name: '归档' }))
    await userEvent.click(await screen.findByRole('button', { name: '一键退订' }))
    await waitFor(() => expect(onCleanedUp).toHaveBeenCalledExactlyOnceWith('archive', 'acc-1', 'other@news.example.com'))
  })
})
