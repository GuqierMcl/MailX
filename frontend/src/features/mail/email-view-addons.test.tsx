import { render, screen, waitFor } from '@/test/render'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import type { EmailDetail } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { EmailView } from './email-view'

const addonFailure = vi.hoisted(() => ({ contactCard: false }))

// Stand-ins for add-ons with a bug: each throws while rendering.
vi.mock('./verification-code-bar', () => ({ VerificationCodeBar: () => { throw new Error('verification bug') } }))
vi.mock('./address-popover', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./address-popover')>()
  return {
    ...actual,
    AddressChip: (props: Parameters<typeof actual.AddressChip>[0]) => {
      if (addonFailure.contactCard) throw new Error('contact card bug')
      return <actual.AddressChip {...props} />
    },
  }
})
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
      hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', preview: '',
    },
    to: [], cc: [], replyTo: [], attachments: [],
    body: { hasHtml: false, text: '今天(11月22日)是你的生日', truncated: false, remoteImagesBlocked: 0 } as never,
    receivedAs: null, bodyFailure: null,
  }
}

describe('add-ons of the reader', () => {
  beforeEach(() => { vi.spyOn(console, 'error').mockImplementation(() => undefined) })
  afterEach(() => { vi.restoreAllMocks() })

  it('shows the received alias only when the message matched one', () => {
    const client = testClient([exampleAccount()])
    const view = (detail: EmailDetail) => (
      <TooltipProvider><EmailView client={client} email={detail} providerId={null} loading={false} error={null} downloading={false}
        onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>
    )
    const { rerender } = render(view({ ...email(), receivedAs: 'sales@example.com' }))
    expect(screen.getByText('发给 sales@example.com')).toBeInTheDocument()
    rerender(view(email()))
    expect(screen.queryByText(/^发给 /)).not.toBeInTheDocument()
  })

  it('keep the header and body readable when they fail, and log which one failed', async () => {
    const client = testClient([exampleAccount()])
    const detail = email()
    Object.defineProperty(detail, 'receivedAs', { get: () => { throw new Error('alias hint failed') } })
    render(<TooltipProvider><EmailView client={client} email={detail} providerId={null} loading={false} error={null} downloading={false}
      onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
    expect(screen.getByRole('heading', { name: '生日快乐' })).toBeInTheDocument()
    expect(screen.getByText('今天(11月22日)是你的生日')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
    await waitFor(() => {
      expect(client.reportUiFailure).toHaveBeenCalledWith('verificationCode')
      expect(client.reportUiFailure).toHaveBeenCalledWith('readingPane')
      expect(client.reportUiFailure).toHaveBeenCalledWith('actionItems')
    })
  })

  it('keeps static sender address, subject, and body readable when contactCard fails', async () => {
    addonFailure.contactCard = true
    try {
      const client = testClient([exampleAccount()])
      render(<TooltipProvider><EmailView client={client} email={email()} providerId={null} loading={false} error={null} downloading={false}
        onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
      expect(screen.getByRole('heading', { name: '生日快乐' })).toBeInTheDocument()
      expect(screen.getByText('sender@example.com')).toBeInTheDocument()
      expect(screen.getByText('今天(11月22日)是你的生日')).toBeInTheDocument()
      expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
      await waitFor(() => {
        expect(client.reportUiFailure).toHaveBeenCalledWith('contactCard')
      })
    } finally {
      addonFailure.contactCard = false
    }
  })
})
