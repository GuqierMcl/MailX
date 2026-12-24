import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import type { EmailDetail, EmailSummary, VerificationCodeStatus } from '@/generated/accounts'
import { testClient } from '@/features/accounts/test-fixtures'
import { TooltipProvider } from '@/components/ui/tooltip'
import { t } from '@/i18n'
import { EmailCard } from './email-card'
import { EmailView } from './email-view'
import { EmailList } from './email-list'
import { testViewport } from '@/test/viewport'
import type { VerificationCodes } from './use-verification-codes'

vi.mock('./body-document', () => ({
  BodyDocument: ({ banner }: { banner?: React.ReactNode }) => <div data-testid="html-reader">{banner}<iframe title="mail body" /></div>,
  BodySkeleton: () => <div>loading body</div>,
}))

function email(overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    id: 'otp', accountId: 'a', folderId: 'inbox', subject: 'Your verification code',
    from: { name: 'Example', address: 'login@example.test' }, to: { addresses: [], total: 0 },
    receivedAt: '2025-01-01T00:00:00Z', preview: '', isRead: false, isStarred: true,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false,
    localOnly: false, archived: false, matchSnippet: null, senderGroup: null, ...overrides,
  }
}

const ready = (emailId = 'otp'): VerificationCodeStatus => ({ emailId, state: 'ready', code: '001234', recognitionId: `recognition-${emailId}` })
function controls(status: VerificationCodeStatus | undefined = ready()): VerificationCodes {
  return { status: () => status, requestVisible: vi.fn(), copy: vi.fn().mockResolvedValue(undefined), busy: () => false, copied: () => false }
}

function cardProps(verification = controls()) {
  return { email: email(), sentView: false, account: null, selected: false, previewLines: 'one' as const,
    index: 0, count: 1, style: {}, ref: null, verification,
    onFlag: vi.fn(), onArchive: vi.fn(), canArchive: () => true, onDelete: vi.fn(), onSelect: vi.fn() }
}

describe('verification code quick actions', () => {
  it('requests only visible individual rows, excluding offscreen pinned rows', async () => {
    testViewport.height = 600
    const verification = controls()
    const emails = Array.from({ length: 500 }, (_, index) => email({ id: `mail-${index}`, subject: `subject ${index}` }))
    emails[1] = email({ id: 'group', senderGroup: { address: 'login@example.test', total: 2, unread: 1 } })
    emails[2] = email({ id: 'local', localOnly: true })
    render(<EmailList title="Inbox" emails={emails} accounts={null} loading={false}
      syncStatus={{ phase: 'idle', failure: null, windowCapped: false }} hasMore={false} loadingMore={false}
      refreshing={false} stale={false} loadMoreError={null} error={null} filter="all" search=""
      selectedId="mail-0" previewLines="one" onFilterChange={vi.fn()} onSelect={vi.fn()} onLoadMore={vi.fn()}
      verification={verification} />)
    await waitFor(() => expect(verification.requestVisible).toHaveBeenCalled())
    const last = () => vi.mocked(verification.requestVisible).mock.calls.at(-1)![0]
    expect(last().length).toBeGreaterThan(0)
    expect(last().length).toBeLessThan(12)
    expect(last().some(({ emailId }) => emailId === 'group' || emailId === 'local')).toBe(false)
    const viewport = document.querySelector<HTMLElement>('[data-slot="scroll-area-viewport"]')!
    await act(async () => { viewport.scrollTop = 30000; viewport.dispatchEvent(new Event('scroll')) })
    await waitFor(() => expect(last().some(({ emailId }) => emailId === 'mail-0')).toBe(false))
    expect(screen.getByText('subject 0')).toBeInTheDocument()
  })
  it('shows a persistent inline code chip in the preview row, keeps all standard hover actions, and does not open or mark read', async () => {
    const props = cardProps()
    render(<TooltipProvider><EmailCard {...props} email={email({ preview: 'Use 001234 to sign in' })} /></TooltipProvider>)
    const row = screen.getByRole('listitem')
    const preview = row.querySelector('[data-slot="email-preview-row"]') as HTMLElement
    const chip = within(preview).getByRole('button', { name: t('mail:verificationCopyCode', { code: '001234' }) })
    expect(chip).toHaveAttribute('data-slot', 'email-verification-chip')
    expect(chip).toHaveAttribute('data-armed')
    expect(chip).toHaveAttribute('data-tone', 'unread')
    expect(chip).toHaveClass('font-mono')
    expect(chip).toHaveTextContent('001234')
    expect(chip.parentElement?.closest('button[data-email-id]')).toBeNull()
    expect(within(row).getByLabelText(t('mail:starred'))).toBeInTheDocument()

    fireEvent.click(chip)
    expect(props.verification.copy).toHaveBeenCalledWith('otp', 'recognition-otp')
    expect(props.onFlag).not.toHaveBeenCalled()
    expect(props.onSelect).not.toHaveBeenCalled()

    // Hovering still exposes all four standard quick actions instead of replacing them.
    fireEvent.mouseEnter(row)
    await waitFor(() => expect(row.querySelector('[data-slot="email-quick-actions"]')).toHaveAttribute('data-armed'))
    expect(within(row).getByRole('button', { name: t('mail:unstar') })).toBeInTheDocument()
    expect(within(row).getByRole('button', { name: t('mail:markRead') })).toBeInTheDocument()
    expect(within(row).getByRole('button', { name: t('mail:archive') })).toBeInTheDocument()
    expect(within(row).getByRole('button', { name: t('mail:delete') })).toBeInTheDocument()
  })

  it('uses muted styling on read mail and preserves code text in the copied state', () => {
    const verification = controls()
    const props = cardProps(verification)
    const { rerender } = render(<TooltipProvider><EmailCard {...props} email={email({ isRead: true })} /></TooltipProvider>)
    const readChip = screen.getByRole('button', { name: t('mail:verificationCopyCode', { code: '001234' }) })
    expect(readChip).toHaveAttribute('data-tone', 'muted')

    verification.copied = () => true
    rerender(<TooltipProvider><EmailCard {...props} email={email({ isRead: false })} /></TooltipProvider>)
    const copiedChip = screen.getByRole('button', { name: `${t('mail:verificationCopiedShort')} 001234` })
    expect(copiedChip).toHaveAttribute('data-tone', 'copied')
    expect(copiedChip).toHaveAttribute('data-copied')
    expect(copiedChip).toHaveTextContent('001234')
  })

  it('guards against misclicks for 200ms when recognition arrives asynchronously after mount', () => {
    vi.useFakeTimers()
    try {
      const props = cardProps(controls(undefined))
      props.verification.status = () => undefined
      const { rerender } = render(<TooltipProvider><EmailCard {...props} /></TooltipProvider>)
      expect(screen.queryByRole('button', { name: /001234/ })).not.toBeInTheDocument()

      props.verification.status = () => ready()
      rerender(<TooltipProvider><EmailCard {...props} /></TooltipProvider>)
      const chip = screen.getByRole('button', { name: t('mail:verificationCopyCode', { code: '001234' }) })
      expect(chip).not.toHaveAttribute('data-armed')
      expect(chip).toHaveClass('pointer-events-none')

      act(() => { vi.advanceTimersByTime(199) })
      expect(chip).not.toHaveAttribute('data-armed')

      act(() => { vi.advanceTimersByTime(1) })
      expect(chip).toHaveAttribute('data-armed')
      expect(chip).not.toHaveClass('pointer-events-none')
    } finally {
      vi.useRealTimers()
    }
  })

  it('falls back to the trailing edge of the subject row when previewLines is none', () => {
    const props = cardProps()
    const { rerender } = render(
      <TooltipProvider><EmailCard {...props} previewLines="none" email={email({ offlineState: 'offlineReady' })} /></TooltipProvider>,
    )
    const row = screen.getByRole('listitem')
    expect(row.querySelector('[data-slot="email-preview-row"]')).toBeNull()
    expect(row.querySelector('[data-slot="email-subject-row"] [data-slot="email-verification-chip-spacer"]')).toBeInTheDocument()
    const chipWithOffline = screen.getByRole('button', { name: t('mail:verificationCopyCode', { code: '001234' }) })
    expect(chipWithOffline).toHaveClass('right-5')
    expect(chipWithOffline.parentElement?.closest('button[data-email-id]')).toBeNull()

    rerender(
      <TooltipProvider><EmailCard {...props} previewLines="none" email={email({ offlineState: 'headersOnly' })} /></TooltipProvider>,
    )
    const chipWithoutOffline = screen.getByRole('button', { name: t('mail:verificationCopyCode', { code: '001234' }) })
    expect(chipWithoutOffline).toHaveClass('right-0')
  })

  it.each(['group', 'category', 'selection', 'local'] as const)('never exposes the inline code chip on a %s row', (kind) => {
    const props = cardProps()
    const item = kind === 'group'
      ? email({ senderGroup: { address: 'login@example.test', total: 3, unread: 2 } })
      : kind === 'category'
        ? email({ categoryGroup: { category: 'notifications', total: 4, unread: 2, senders: ['Example'] } })
        : kind === 'local'
          ? email({ localOnly: true })
          : email()
    render(<TooltipProvider><EmailCard {...props} email={item} selectionMode={kind === 'selection'} /></TooltipProvider>)
    expect(screen.queryByRole('button', { name: /001234/ })).not.toBeInTheDocument()
    expect(screen.getByRole('listitem').querySelector('[data-slot="email-verification-chip"]')).toBeNull()
  })

  it('absorbs clicks while busy without duplicating copy or opening the message row', () => {
    const verification = controls()
    verification.busy = () => true
    const props = cardProps(verification)
    render(<TooltipProvider><EmailCard {...props} email={email({ preview: 'Use 001234 to sign in' })} /></TooltipProvider>)
    const chip = screen.getByRole('button', { name: t('mail:verificationCopying') })
    expect(chip).toHaveAttribute('aria-disabled', 'true')
    expect(chip).not.toHaveClass('pointer-events-none')
    fireEvent.click(chip)
    expect(verification.copy).not.toHaveBeenCalled()
    expect(props.onSelect).not.toHaveBeenCalled()
  })

  it('keeps the message row readable and operable if verification status or chip rendering throws', () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined)
    try {
      const reportFailure = vi.fn()
      const verification: VerificationCodes = {
        ...controls(),
        status: () => { throw new Error('verification status bug') },
        reportFailure,
      }
      const props = cardProps(verification)
      render(<TooltipProvider><EmailCard {...props} email={email({ preview: 'Use 001234 to sign in' })} /></TooltipProvider>)
      const row = screen.getByRole('listitem')
      expect(within(row).getByText('Example')).toBeInTheDocument()
      expect(within(row).getByText('Your verification code')).toBeInTheDocument()
      expect(within(row).getByText('Use 001234 to sign in')).toBeInTheDocument()
      expect(row.querySelector('[data-slot="email-verification-chip"]')).toBeNull()
      expect(reportFailure).toHaveBeenCalledTimes(1)
      expect(reportFailure).toHaveBeenCalledWith('verificationCode')
      fireEvent.click(within(row).getByText('Your verification code'))
      expect(props.onSelect).toHaveBeenCalled()
    } finally {
      consoleError.mockRestore()
    }
  })
})

describe('verification code reader notice', () => {
  it.each([false, true])('uses the expanded message identity for %s HTML body', async (hasHtml) => {
    const verification = controls()
    verification.status = (id) => ready(id)
    const detail = (id: string): EmailDetail => ({ summary: email({ id, isRead: true, archived: true }), body: { text: 'Body', hasHtml, truncated: false, remoteImagesBlocked: 0 }, receivedAs: null, bodyFailure: null, to: [], cc: [], replyTo: [], attachments: [] })
    const props = { client: testClient(), email: detail('first'), verification, loading: false, error: null, downloading: false,
      onDownload: vi.fn(), onFlag: vi.fn(), onClose: vi.fn(), onRespond: vi.fn() }
    const { rerender } = render(<TooltipProvider><EmailView {...props} /></TooltipProvider>)
    const notice = screen.getByRole('status', { name: t('mail:verificationCodeBar') })
    expect(within(notice).getByText('001234')).toHaveClass('font-mono')
    expect(notice.closest('iframe')).toBeNull()
    fireEvent.click(within(notice).getByRole('button', { name: t('mail:verificationCopy') }))
    expect(verification.copy).toHaveBeenLastCalledWith('first', 'recognition-first')
    rerender(<TooltipProvider><EmailView {...props} email={detail('second')} /></TooltipProvider>)
    fireEvent.click(screen.getByRole('button', { name: t('mail:verificationCopy') }))
    expect(verification.copy).toHaveBeenLastCalledWith('second', 'recognition-second')
  })
})
