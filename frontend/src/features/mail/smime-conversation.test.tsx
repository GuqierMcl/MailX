import { render, screen } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { EmailDetail } from '@/generated/accounts'
import { ConversationView } from './conversation-view'
import { createBodyDownloadQueue } from './body-download-queue'

function smimeEmail(id: string, subject: string): EmailDetail {
  return {
    summary: {
      id,
      accountId: 'acc-1',
      folderId: 'inbox-1',
      subject,
      from: { name: 'Sender', address: 'sender@example.com' },
      receivedAt: '2026-12-08T08:00:00Z',
      preview: '',
      bodyState: 'ready',
      previewState: 'ready',
      offlineState: 'offlineReady',
      isRead: true,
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
    body: { text: null, hasHtml: false, truncated: false, remoteImagesBlocked: 0 },
    attachments: [],
    smimeProtected: true,
  }
}

describe('S/MIME in ConversationView', () => {
  it('decrypts every S/MIME card in an expanded thread', async () => {
    const client = testClient([exampleAccount()])
    const first = smimeEmail('mail-1', 'Encrypted thread')
    const second = smimeEmail('mail-2', 'Re: Encrypted thread')
    client.getEmail.mockImplementation(async (id) => (id === 'mail-2' ? second : first))
    client.processSmimeMessage.mockImplementation(async (id) => ({
      status: 'decrypted',
      message: {
        rawMimeBase64: '',
        subject: null,
        text: id === 'mail-2' ? '解密后的回复' : '解密后的原文',
        html: null,
        attachments: [],
        attachmentCount: 0,
        signature: { status: 'unsigned' },
      },
    }))

    render(
      <ConversationView
        page={{ messages: [first.summary, second.summary], possiblyIncomplete: false }}
        entryId="mail-1"
        activeMessageId="mail-1"
        activeBody={{
          email: first,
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

    expect(await screen.findByText('解密后的原文')).toBeInTheDocument()
    expect(await screen.findByText('解密后的回复')).toBeInTheDocument()
  })
})
