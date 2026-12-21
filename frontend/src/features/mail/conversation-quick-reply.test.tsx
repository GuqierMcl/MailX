import { render, screen, waitFor } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import type { EmailDetail } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { createBodyDownloadQueue } from './body-download-queue'
import { ConversationView } from './conversation-view'
import { DEFAULT_MAIL_SETTINGS } from './mail-defaults'

function sampleEmail(): EmailDetail {
  const account = exampleAccount()
  return {
    summary: {
      senderGroup: null,
      id: 'mail-1',
      accountId: account.id,
      folderId: 'inbox',
      subject: '项目汇报',
      from: { name: 'Lin', address: 'lin@example.com' },
      receivedAt: '2026-12-08T08:00:00Z',
      isRead: true,
      isStarred: false,
      pendingChanges: false,
      matchSnippet: null,
      to: { addresses: [{ name: 'Me', address: 'me@example.com' }], total: 1 },
      localOnly: false,
      archived: false,
      hasAttachment: false,
      bodyState: 'ready',
      previewState: 'ready',
      offlineState: 'offlineReady',
      preview: '收到。',
    },
    to: [{ name: 'Me', address: 'me@example.com' }],
    cc: [],
    replyTo: [],
    receivedAs: null,
    bodyFailure: null,
    attachments: [],
    body: { text: '收到，谢谢。', hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
  }
}

function mount(client: ReturnType<typeof testClient>) {
  const email = sampleEmail()
  client.getEmail.mockResolvedValue(email)
  return render(
    <ConversationView
      page={{ messages: [email.summary], possiblyIncomplete: false }}
      entryId="mail-1"
      activeMessageId="mail-1"
      activeBody={{
        email,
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
}

describe('conversation card quick reply bar', () => {
  it('shows by default and disappears once the setting is turned off', async () => {
    const on = testClient([exampleAccount()])
    const first = mount(on)
    expect(await screen.findByText('收到，谢谢。')).toBeInTheDocument()
    await waitFor(() => expect(on.getSettings).toHaveBeenCalled())
    expect(await screen.findByRole('button', { name: '回复此邮件' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '转发此邮件' })).toBeInTheDocument()
    first.unmount()

    const off = testClient([exampleAccount()])
    await off.updateSettings({ mail: { ...DEFAULT_MAIL_SETTINGS, quickReplyBar: false } })
    mount(off)
    expect(await screen.findByText('收到，谢谢。')).toBeInTheDocument()
    await waitFor(() => expect(off.getSettings).toHaveBeenCalled())
    expect(screen.queryByRole('button', { name: '回复此邮件' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '转发此邮件' })).not.toBeInTheDocument()
  })
})
