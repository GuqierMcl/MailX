import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { TooltipProvider } from '@/components/ui/tooltip'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { EmailDetail, EmailHeaderInsights, EmailSummary, Folder } from '@/generated/accounts'
import { EmailView } from './email-view'
import { MessageHeadersDialog } from './message-headers-dialog'

const account = exampleAccount({ emailAddress: 'work@example.com' })
const inbox: Folder = {
  id: 'inbox',
  accountId: account.id,
  parentId: null,
  name: 'INBOX',
  role: 'inbox',
  selectable: true,
  countsKnown: true,
  unreadCount: 0,
  totalCount: 1,
  archivedCount: 0,
  origin: 'remote',
  archivedUnreadCount: 0,
}

function makeSummary(overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    id: 'msg-hdr-1',
    accountId: account.id,
    folderId: inbox.id,
    subject: 'Delivery Check',
    from: { name: 'Alice', address: 'alice@gmail.com' },
    to: { addresses: [{ name: 'Me', address: 'work@example.com' }], total: 1 },
    preview: 'Hello from abroad',
    receivedAt: '2026-12-23T10:15:30.000Z',
    isRead: true,
    isStarred: false,
    hasAttachment: false,
    bodyState: 'ready',
    previewState: 'ready',
    offlineState: 'offlineReady',
    pendingChanges: false,
    localOnly: false,
    archived: false,
    matchSnippet: null,
    senderGroup: null,
    ...overrides,
  }
}

function makeDetail(summary = makeSummary()): EmailDetail {
  return {
    summary,
    to: [{ name: 'Me', address: 'work@example.com' }],
    cc: [],
    replyTo: [],
    attachments: [],
    receivedAs: null,
    bodyFailure: null,
    body: { text: 'Readable body content', hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
  }
}

const GMAIL_INSIGHTS: EmailHeaderInsights = {
  available: true,
  senderDate: {
    sentAtUtc: '2026-12-23T10:15:25.000Z',
    senderLocalTime: '2026-12-23 02:15:25',
    utcOffsetMinutes: -480,
    utcOffsetLabel: 'UTC-08:00',
    localZoneKnown: true,
  },
  auth: {
    authservId: 'mx.work.example',
    spf: { status: 'pass', detail: 'alice@gmail.com' },
    dkim: { status: 'pass', detail: 'gmail.com' },
    dmarc: { status: 'pass', detail: 'gmail.com' },
  },
  origin: {
    kind: 'providerRelay',
    clientIp: null,
    clientIpHeader: null,
    relayProvider: 'Google Mail',
    relayHost: 'mail-sor-f41.google.com',
  },
  hops: [
    {
      hop: 1,
      fromHost: 'mail-sor-f41.google.com',
      byHost: 'mx.work.example',
      withProtocol: 'ESMTPS',
      ip: '209.85.220.41',
      timestampUtc: '2026-12-23T10:15:28.000Z',
    },
    {
      hop: 2,
      fromHost: 'mx.work.example',
      byHost: 'store.work.example',
      withProtocol: 'LMTP',
      ip: null,
      timestampUtc: '2026-12-23T10:15:30.000Z',
    },
  ],
  hopsTruncated: false,
  messageId: '<msg-hdr-1@mail.gmail.com>',
  returnPath: '<alice@gmail.com>',
  userAgent: null,
  rawHeaders: [
    'Authentication-Results: mx.work.example; spf=pass; dkim=pass; dmarc=pass',
    'Received: from mail-sor-f41.google.com by mx.work.example',
    'Date: Tue, 23 Dec 2026 02:15:25 -0800',
    'Message-ID: <msg-hdr-1@mail.gmail.com>',
  ].join('\n'),
  rawHeadersTruncated: false,
}

afterEach(() => vi.restoreAllMocks())

describe('Email header insights and MessageHeadersDialog', () => {
  it('shows sender timezone and honest provider relay note in expanded details and opens the searchable headers dialog', async () => {
    const client = testClient([account])
    client.getEmailHeaderInsights.mockResolvedValue(GMAIL_INSIGHTS)
    const user = userEvent.setup()
    const writeText = vi.fn().mockResolvedValue(undefined)
    const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
    if (navigator.clipboard) {
      vi.spyOn(navigator.clipboard, 'writeText').mockImplementation(writeText)
    } else {
      Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    }

    try {
      render(
        <TooltipProvider>
          <EmailView
            client={client}
            email={makeDetail()}
            accounts={[account]}
            folders={[inbox]}
            loading={false}
            error={null}
            downloading={false}
            onDownload={vi.fn()}
            onFlag={vi.fn()}
            onClose={vi.fn()}
            onRespond={vi.fn()}
          />
          <Toaster />
        </TooltipProvider>,
      )

      // Expand header details grid -> lazily fetches offline header insights.
      expect(client.getEmailHeaderInsights).not.toHaveBeenCalled()
      await user.click(screen.getByRole('button', { name: '展开收件人详情' }))

      expect(await screen.findByText('2026-12-23 02:15 (UTC-08:00)')).toBeInTheDocument()
      expect(screen.getByText('经由 Google Mail 投递（未公开客户端 IP）')).toBeInTheDocument()

      // Open full headers dialog via inline button.
      await user.click(screen.getByRole('button', { name: '查看邮件头' }))
      const dialog = await screen.findByRole('dialog', { name: '邮件头与投递来源' })
      expect(within(dialog).getByText('经由 Google Mail 邮件服务投递')).toBeInTheDocument()
      expect(within(dialog).getByText(/未在信头中公开客户端网络 IP/)).toBeInTheDocument()
      expect(within(dialog).getByText('由接收服务器 mx.work.example 校验')).toBeInTheDocument()
      expect(within(dialog).getByText('+2s')).toBeInTheDocument()

      // Filter raw headers and copy all headers.
      const filterInput = within(dialog).getByPlaceholderText('筛选邮件头字段或内容…')
      await user.type(filterInput, 'Message-ID')
      const pre = dialog.querySelector('[data-slot="raw-headers-pre"]')
      expect(pre).toHaveTextContent('Message-ID: <msg-hdr-1@mail.gmail.com>')
      expect(pre).not.toHaveTextContent('Authentication-Results')

      await user.click(within(dialog).getByRole('button', { name: '复制全部邮件头' }))
      await waitFor(() => expect(writeText).toHaveBeenCalledWith(GMAIL_INSIGHTS.rawHeaders))
      writeText.mockRejectedValueOnce(new Error('unavailable'))
      await user.click(within(dialog).getByRole('button', { name: '复制 Message-ID' }))
      expect(await screen.findByText('无法复制到剪贴板', { selector: 'h2' })).toBeVisible()
      expect(screen.queryByText('已复制 Message-ID')).not.toBeInTheDocument()
    } finally {
      if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard)
    }
  })

  it('displays client submitting IP disclaimer and offers download action when body is not cached yet', async () => {
    const client = testClient([account])
    const onDownload = vi.fn()
    const user = userEvent.setup()

    client.getEmailHeaderInsights.mockResolvedValueOnce({
      ...GMAIL_INSIGHTS,
      origin: {
        kind: 'clientIp',
        clientIp: '113.87.12.34',
        clientIpHeader: 'X-Originating-IP',
        relayProvider: 'QQ Mail',
        relayHost: 'smtp.qq.com',
      },
    })

    const { rerender } = render(
      <MessageHeadersDialog
        open
        onOpenChange={vi.fn()}
        client={client}
        summary={makeSummary()}
      />,
    )
    const dialog = await screen.findByRole('dialog', { name: '邮件头与投递来源' })
    expect(await within(dialog).findByText('记录到客户端提交 IP：113.87.12.34')).toBeInTheDocument()
    expect(within(dialog).getByText('来源字段：X-Originating-IP')).toBeInTheDocument()
    expect(within(dialog).getByText(/仅反映提交邮件时的网络出口地址/)).toBeInTheDocument()

    // Uncached body -> prompts download without erroring.
    client.getEmailHeaderInsights.mockResolvedValueOnce({
      available: false,
      senderDate: null,
      auth: { authservId: null, spf: null, dkim: null, dmarc: null },
      origin: { kind: 'unavailable', clientIp: null, clientIpHeader: null, relayProvider: null, relayHost: null },
      hops: [],
      hopsTruncated: false,
      messageId: null,
      returnPath: null,
      userAgent: null,
      rawHeaders: '',
      rawHeadersTruncated: false,
    })
    rerender(
      <MessageHeadersDialog
        open
        onOpenChange={vi.fn()}
        client={client}
        summary={makeSummary({ id: 'msg-uncached', bodyState: 'missing' })}
        onDownload={onDownload}
      />,
    )
    const downloadButton = await screen.findByRole('button', { name: '下载邮件内容' })
    await user.click(downloadButton)
    expect(onDownload).toHaveBeenCalledTimes(1)
  })

  it('keeps headers, recipient details, and email body readable when header insights fails (reading-first)', async () => {
    const client = testClient([account])
    client.getEmailHeaderInsights.mockRejectedValue(new Error('header parse failure'))
    const user = userEvent.setup()

    render(
      <TooltipProvider>
        <EmailView
          client={client}
          email={makeDetail()}
          accounts={[account]}
          folders={[inbox]}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
        />
      </TooltipProvider>,
    )

    expect(screen.getByText('Delivery Check')).toBeInTheDocument()
    expect(screen.getByText('Readable body content')).toBeInTheDocument()
    await user.click(screen.getByRole('button', { name: '展开收件人详情' }))
    expect(screen.getByText('收件人')).toBeInTheDocument()
    expect(screen.getByText('位置')).toBeInTheDocument()
    expect(screen.getByText('Readable body content')).toBeInTheDocument()
  })
})
