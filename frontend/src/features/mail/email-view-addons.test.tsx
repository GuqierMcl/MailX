import { render, screen, waitFor } from '@/test/render'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import type { EmailDetail } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { EmailView } from './email-view'

// Stand-ins for add-ons with a bug: each throws while rendering.
vi.mock('./verification-code-bar', () => ({ VerificationCodeBar: () => { throw new Error('verification bug') } }))
vi.mock('./action-items/action-items-bar', () => ({
  ActionItemsBar: () => { throw new Error('action items bug') },
  ActionItemsPromptBanner: () => null,
}))

function email(): EmailDetail {
  return {
    summary: {
      senderGroup: null,
      id: 'mail-1', accountId: 'a', folderId: 'inbox', subject: '生日快乐',
      from: { name: null, address: 'sender@example.com' }, receivedAt: '2026-11-29T07:58:31Z',
      isRead: true, isStarred: false, pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false,
      hasAttachment: false, bodyState: 'ready', previewState: 'ready', preview: '',
    },
    to: [], cc: [], replyTo: [], attachments: [],
    body: { hasHtml: false, text: '今天(11月22日)是你的生日', truncated: false, remoteImagesBlocked: 0 } as never,
    receivedAs: null, bodyFailure: null,
  }
}

describe('add-ons of the reader', () => {
  beforeEach(() => { vi.spyOn(console, 'error').mockImplementation(() => undefined) })
  afterEach(() => { vi.restoreAllMocks() })

  it('keep the header and body readable when they fail, and log which one failed', async () => {
    const client = testClient([exampleAccount()])
    render(<TooltipProvider><EmailView client={client} email={email()} providerId={null} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
    expect(screen.getByRole('heading', { name: '生日快乐' })).toBeInTheDocument()
    expect(screen.getByText('今天(11月22日)是你的生日')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
    await waitFor(() => {
      expect(client.reportUiFailure).toHaveBeenCalledWith('verificationCode')
      expect(client.reportUiFailure).toHaveBeenCalledWith('actionItems')
    })
  })
})
