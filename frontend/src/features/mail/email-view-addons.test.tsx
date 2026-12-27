import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { TooltipProvider } from '@/components/ui/tooltip'
import type { EmailDetail } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { EmailView } from './email-view'

const addonFailure = vi.hoisted(() => ({ contactCard: false, addressList: false }))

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
    AddressListRow: (props: Parameters<typeof actual.AddressListRow>[0]) => {
      if (addonFailure.addressList) throw new Error('address list bug')
      return <actual.AddressListRow {...props} />
    },
  }
})
vi.mock('./selectable-address-list', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./selectable-address-list')>()
  return {
    SelectableAddressList: (props: Parameters<typeof actual.SelectableAddressList>[0]) => {
      if (addonFailure.addressList) throw new Error('address list bug')
      return <actual.SelectableAddressList {...props} />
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

  it('keeps the header and body readable when the expanded address details fail', async () => {
    addonFailure.addressList = true
    try {
      const client = testClient([exampleAccount()])
      const detail: EmailDetail = {
        ...email(),
        to: [{ name: 'Bob', address: 'bob@example.com' }],
        cc: [{ name: 'Carol', address: 'carol@example.com' }],
      }
      render(<TooltipProvider><EmailView client={client} email={detail} providerId={null} loading={false} error={null} downloading={false}
        onDownload={vi.fn()} onFlag={vi.fn()} onClose={vi.fn()} onRespond={vi.fn()} /></TooltipProvider>)
      await userEvent.click(screen.getByRole('button', { name: '展开收件人详情' }))
      expect(screen.getByRole('heading', { name: '生日快乐' })).toBeInTheDocument()
      expect(screen.getByText('今天(11月22日)是你的生日')).toBeInTheDocument()
      expect(screen.getByRole('button', { name: '回复' })).toBeInTheDocument()
      expect(screen.queryByText('抄送')).not.toBeInTheDocument()
      await waitFor(() => {
        expect(client.reportUiFailure).toHaveBeenCalledWith('readingPane')
      })
    } finally {
      addonFailure.addressList = false
    }
  })
})
