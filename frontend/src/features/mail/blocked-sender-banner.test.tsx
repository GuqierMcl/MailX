import { afterEach, describe, expect, it, vi } from 'vitest'
import userEvent from '@testing-library/user-event'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import { TooltipProvider } from '@/components/ui/tooltip'
import { testClient } from '@/features/accounts/test-fixtures'
import type { EmailDetail } from '@/generated/accounts'
import { BlockedSenderBanner } from './blocked-sender-banner'
import { BodyDocument } from './body-document'
import { EmailView } from './email-view'

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, convertFileSrc: () => 'mailx-body://localhost/' }))

function emailDetail(overrides: Partial<EmailDetail['summary']> = {}, html = true): EmailDetail {
  return {
    summary: {
      id: 'blocked-1',
      accountId: 'acc-1',
      folderId: 'junk',
      subject: '可疑来信主题',
      from: { name: 'Spam Sender', address: 'spam@example.com' },
      to: { addresses: [{ name: 'Me', address: 'me@example.com' }], total: 1 },
      localOnly: false,
      archived: false,
      preview: '预览',
      receivedAt: '2026-10-20T00:00:00Z',
      isRead: false,
      isStarred: false,
      hasAttachment: false,
      bodyState: 'ready',
      previewState: 'ready',
      offlineState: 'offlineReady',
      pendingChanges: false,
      matchSnippet: null,
      senderGroup: null,
      isPriority: false,
      isBlocked: true,
      ...overrides,
    },
    to: [{ name: 'Me', address: 'me@example.com' }],
    cc: [],
    replyTo: [],
    attachments: [],
    receivedAs: null,
    bodyFailure: null,
    body: {
      text: '邮件正文内容',
      hasHtml: html,
      truncated: false,
      remoteImagesBlocked: html ? 2 : 0,
    },
  }
}

afterEach(() => vi.restoreAllMocks())

describe('blocked sender banner, image isolation, and reading-first boundary', () => {
  it('renders BlockedSenderBanner inside EmailView and triggers unblock', async () => {
    const client = testClient()
    const onUnblock = vi.fn()
    const detail = emailDetail({}, false)

    render(
      <TooltipProvider>
        <EmailView
          client={client}
          email={detail}
          loading={false}
          error={null}
          downloading={false}
          onDownload={vi.fn()}
          onFlag={vi.fn()}
          onClose={vi.fn()}
          onRespond={vi.fn()}
          addressActions={{
            isBlocked: () => true,
            onUnblock,
          }}
        />
      </TooltipProvider>,
    )

    expect(screen.getByText('已屏蔽此发件人 · 已拦截远程图片')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '解除屏蔽' }))
    expect(onUnblock).toHaveBeenCalledWith({ name: 'Spam Sender', address: 'spam@example.com' })
  })

  it('forces remote images blocked even when security.remoteImages is automatic', async () => {
    const client = testClient()
    const initial = await client.getSettings()
    client.getSettings.mockResolvedValue({
      ...initial,
      settings: { ...initial.settings, security: { remoteImages: 'automatic', senderAvatars: false } },
    })
    client.prepareBody.mockResolvedValue({ documentToken: 'tok-blocked' })

    render(<BodyDocument client={client} emailId="blocked-1" hasRemoteImages forceBlockRemoteImages />)
    const frame = await screen.findByTitle('邮件 HTML 正文')
    fireEvent.load(frame)

    await waitFor(() => expect(client.prepareBody).toHaveBeenCalledWith('blocked-1', false))
    expect(screen.queryByLabelText('远程图片提示')).not.toBeInTheDocument()
  })

  it('isolates failures in the contactCard boundary without breaking subject, body, or close action', async () => {
    const client = testClient()
    const detail = emailDetail({ isBlocked: false, isPriority: false }, false)
    const onClose = vi.fn()
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {})

    try {
      render(
        <TooltipProvider>
          <EmailView
            client={client}
            email={detail}
            loading={false}
            error={null}
            downloading={false}
            onDownload={vi.fn()}
            onFlag={vi.fn()}
            onClose={onClose}
            onRespond={vi.fn()}
            addressActions={{
              isBlocked: () => {
                throw new Error('sender rule addon boom')
              },
              isPriority: () => {
                throw new Error('priority rule boom')
              },
            }}
          />
        </TooltipProvider>,
      )

      expect(screen.getByText('可疑来信主题')).toBeInTheDocument()
      expect(screen.getByText('邮件正文内容')).toBeInTheDocument()
      expect(screen.queryByText('已屏蔽此发件人 · 已拦截远程图片')).not.toBeInTheDocument()
      await waitFor(() => expect(client.reportUiFailure).toHaveBeenCalledWith('contactCard'))
      await userEvent.click(screen.getByRole('button', { name: '关闭邮件' }))
      expect(onClose).toHaveBeenCalledTimes(1)
    } finally {
      spy.mockRestore()
    }
  })

  it('renders standalone BlockedSenderBanner cleanly', () => {
    render(<BlockedSenderBanner onUnblock={vi.fn()} />)
    expect(screen.getByRole('status')).toHaveTextContent('已屏蔽此发件人 · 已拦截远程图片')
    expect(screen.getByRole('button', { name: '解除屏蔽' })).toBeInTheDocument()
  })
})
