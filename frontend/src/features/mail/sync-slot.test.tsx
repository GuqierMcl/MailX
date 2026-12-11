import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, exampleFolderSyncState, exampleSyncState } from '@/features/accounts/test-fixtures'
import type { AccountSyncState, Folder } from '@/generated/accounts'
import { TooltipProvider } from '@/components/ui/tooltip'
import { MailSidebar } from './mail-sidebar'

const account = exampleAccount()
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'INBOX', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 3, totalCount: 9, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}

function Harness({ sync, onRefresh }: { sync: AccountSyncState | undefined; onRefresh: (accountId: string) => Promise<void> }) {
  return (
    <TooltipProvider>
      <MailSidebar
        accounts={[account]}
        folders={[inbox]}
        loading={false}
        syncStates={sync ? { [account.id]: sync } : {}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()} onCompose={vi.fn()} draftCount={0} outboxCount={0}
        onRefresh={onRefresh}
      />
    </TooltipProvider>
  )
}

function sidebar(sync: AccountSyncState | undefined, onRefresh = vi.fn().mockResolvedValue(undefined)) {
  render(<Harness sync={sync} onRefresh={onRefresh} />)
  return onRefresh
}

const accountRow = () => screen.getByTitle(account.emailAddress).closest('li')!
const accountHeader = () => accountRow().querySelector<HTMLElement>('[data-slot="account-row-header"]')!
/** The top 收件箱 row; the account tree starts collapsed. */
const folderRow = () => screen.getByRole('button', { name: '收件箱' }).closest('li')!
const syncSlot = () => within(accountRow().querySelector<HTMLElement>('[data-slot="account-sync"]')!)

describe('account sync indicator', () => {
  it('keeps automatic sync silent and preserves the unread count', () => {
    sidebar(exampleSyncState({
      accountId: account.id, mailboxSourceId: account.mailboxSourceId, phase: 'syncing',
      folders: [exampleFolderSyncState('inbox', { phase: 'syncing' })],
    }))
    expect(syncSlot().getByText('3')).toBeInTheDocument()
    expect(syncSlot().queryByRole('status')).not.toBeInTheDocument()
    const refresh = syncSlot().getByRole('button', { name: `正在同步 ${account.displayName}` })
    expect(refresh).toHaveAttribute('aria-disabled', 'true')
    expect(refresh.querySelector('svg')).not.toHaveClass('animate-spin')
  })

  it('keeps automatic rounds silent across syncing and idle transitions', () => {
    const state = (phase: 'syncing' | 'idle') =>
      exampleSyncState({ accountId: account.id, mailboxSourceId: account.mailboxSourceId, phase })
    const view = render(<Harness sync={state('syncing')} onRefresh={vi.fn().mockResolvedValue(undefined)} />)
    expect(screen.queryByRole('status', { name: '正在同步' })).not.toBeInTheDocument()
    view.rerender(<Harness sync={state('idle')} onRefresh={vi.fn().mockResolvedValue(undefined)} />)
    expect(screen.queryByRole('status', { name: '正在同步' })).not.toBeInTheDocument()
  })

  it('animates a manual refresh through completion in the shared slot without animating the next automatic round', async () => {
    const onRefresh = vi.fn().mockResolvedValue(undefined)
    const state = (phase: AccountSyncState['phase'], sequence: number) => exampleSyncState({ phase, sequence })
    const view = render(<Harness sync={state('idle', 1)} onRefresh={onRefresh} />)
    await userEvent.click(syncSlot().getByRole('button', { name: `立即同步 ${account.displayName}` }))
    expect(onRefresh).toHaveBeenCalledOnce()
    expect(syncSlot().getByRole('button')).toHaveAttribute('aria-disabled', 'true')
    view.rerender(<Harness sync={state('syncing', 2)} onRefresh={onRefresh} />)
    expect((await syncSlot().findByRole('status', { name: '正在同步' })).querySelector('svg')).toHaveClass('animate-spin')
    // The spinner takes the count's place until the refresh ends.
    expect(accountRow().querySelector('[data-slot="account-sync"]')).toHaveClass('[--show:1]')
    await userEvent.click(syncSlot().getByRole('button'))
    expect(onRefresh).toHaveBeenCalledOnce()

    view.rerender(<Harness sync={state('idle', 3)} onRefresh={onRefresh} />)
    await waitFor(() => expect(syncSlot().queryByRole('status')).not.toBeInTheDocument(), { timeout: 1500 })
    expect(syncSlot().getByRole('button')).toHaveAttribute('aria-disabled', 'false')
    view.rerender(<Harness sync={state('syncing', 4)} onRefresh={onRefresh} />)
    expect(syncSlot().queryByRole('status')).not.toBeInTheDocument()
    expect(syncSlot().getByText('3')).toBeVisible()
    expect(accountRow().querySelector('[data-slot="account-sync"]')).toHaveClass('[--show:0]')
  })

  it('uses an overlay fade instead of reserved right padding when resting with unread mail', () => {
    sidebar(exampleSyncState({ accountId: account.id, mailboxSourceId: account.mailboxSourceId, phase: 'idle' }))
    const row = screen.getByTitle(account.emailAddress)
    expect(row.style.paddingRight).toBe('')
    expect(row).toHaveClass('pr-2!')
    expect(within(row).getByText(account.displayName)).toHaveClass('sidebar-account-name')
    expect(accountHeader()).toHaveAttribute('data-fade-rest', '')
    expect(accountHeader().style.getPropertyValue('--account-fade-rest')).toBe('max(1.125rem, calc(1ch + 0.375rem))')
    expect(accountHeader().style.getPropertyValue('--account-fade-active')).toBe('max(1.125rem, calc(1ch + 0.375rem))')
    // Count and refresh button sit in the same box: the button covers it.
    expect(syncSlot().getByRole('button')).toHaveClass('absolute', 'inset-0')
  })

  it('keeps full name width at rest when unread is zero and no failure is visible', () => {
    render(
      <TooltipProvider>
        <MailSidebar
          accounts={[account]}
          folders={[{ ...inbox, unreadCount: 0 }]}
          loading={false}
          syncStates={{ [account.id]: exampleSyncState({ accountId: account.id, mailboxSourceId: account.mailboxSourceId, phase: 'idle' }) }}
          mailbox={{ kind: 'unified', role: 'inbox' }}
          onSelect={vi.fn()}
          onOpenAccounts={vi.fn()}
          onOpenSettings={vi.fn()} onCompose={vi.fn()} draftCount={0} outboxCount={0}
          onRefresh={vi.fn().mockResolvedValue(undefined)}
        />
      </TooltipProvider>,
    )
    const row = screen.getByTitle(account.emailAddress)
    expect(row.style.paddingRight).toBe('')
    expect(accountHeader()).not.toHaveAttribute('data-fade-rest')
    expect(accountHeader().style.getPropertyValue('--account-fade-rest')).toBe('')
    expect(accountHeader().style.getPropertyValue('--account-fade-active')).toBe('1.125rem')
  })

  it('marks data-sync-active while manually refreshing and clears fade vars for failure without unread', async () => {
    const onRefresh = vi.fn().mockResolvedValue(undefined)
    const failedSync = exampleSyncState({
      accountId: account.id,
      mailboxSourceId: account.mailboxSourceId,
      phase: 'failed',
      sequence: 1,
      failureSince: '2026-01-01T00:00:00Z',
      failure: { code: 'network', message: 'Network error', detail: null, willRetry: false },
    })
    const view = render(
      <TooltipProvider>
        <MailSidebar
          accounts={[account]}
          folders={[{ ...inbox, unreadCount: 0 }]}
          loading={false}
          syncStates={{ [account.id]: failedSync }}
          mailbox={{ kind: 'unified', role: 'inbox' }}
          onSelect={vi.fn()}
          onOpenAccounts={vi.fn()}
          onOpenSettings={vi.fn()} onCompose={vi.fn()} draftCount={0} outboxCount={0}
          onRefresh={onRefresh}
        />
      </TooltipProvider>,
    )
    expect(accountHeader()).toHaveAttribute('data-fade-rest', '')
    expect(accountHeader().style.getPropertyValue('--account-fade-rest')).toBe('1.125rem')
    expect(accountHeader().style.getPropertyValue('--account-fade-active')).toBe('2.625rem')

    await userEvent.click(syncSlot().getByRole('button', { name: `立即同步 ${account.displayName}` }))
    view.rerender(
      <TooltipProvider>
        <MailSidebar
          accounts={[account]}
          folders={[{ ...inbox, unreadCount: 0 }]}
          loading={false}
          syncStates={{ [account.id]: { ...failedSync, phase: 'syncing', sequence: 2 } }}
          mailbox={{ kind: 'unified', role: 'inbox' }}
          onSelect={vi.fn()}
          onOpenAccounts={vi.fn()}
          onOpenSettings={vi.fn()} onCompose={vi.fn()} draftCount={0} outboxCount={0}
          onRefresh={onRefresh}
        />
      </TooltipProvider>,
    )
    const slotEl = accountRow().querySelector('[data-slot="account-sync"]')!
    await waitFor(() => expect(slotEl).toHaveAttribute('data-sync-active', ''), { timeout: 1500 })

    view.rerender(
      <TooltipProvider>
        <MailSidebar
          accounts={[account]}
          folders={[{ ...inbox, unreadCount: 0 }]}
          loading={false}
          syncStates={{ [account.id]: { ...failedSync, phase: 'idle', failure: null, sequence: 3 } }}
          mailbox={{ kind: 'unified', role: 'inbox' }}
          onSelect={vi.fn()}
          onOpenAccounts={vi.fn()}
          onOpenSettings={vi.fn()} onCompose={vi.fn()} draftCount={0} outboxCount={0}
          onRefresh={onRefresh}
        />
      </TooltipProvider>,
    )
    await waitFor(() => expect(slotEl).not.toHaveAttribute('data-sync-active'), { timeout: 1500 })
  })

  it('exposes background sync and the last successful sync on hover and focus without restarting it', async () => {
    const onRefresh = sidebar(exampleSyncState({ phase: 'syncing' }))
    const refresh = syncSlot().getByRole('button', { name: `正在同步 ${account.displayName}` })
    await userEvent.hover(refresh)
    expect(await screen.findByText(/^最近同步成功：/)).toBeInTheDocument()
    await userEvent.click(refresh)
    expect(onRefresh).not.toHaveBeenCalled()
    await userEvent.unhover(refresh)
    act(() => { refresh.blur(); refresh.focus() })
    expect(await screen.findByText(`正在同步 ${account.displayName}`)).toBeInTheDocument()
    expect(refresh.querySelector('svg')).not.toHaveClass('animate-spin')
  })

  it('refreshes only that account from its own row', async () => {
    const onRefresh = sidebar(exampleSyncState({ accountId: account.id, mailboxSourceId: account.mailboxSourceId, phase: 'idle' }))
    await userEvent.click(within(accountRow()).getByRole('button', { name: `立即同步 ${account.displayName}` }))
    expect(onRefresh).toHaveBeenCalledTimes(1)
    expect(onRefresh).toHaveBeenCalledWith(account.id)
  })

  it('keeps folder rows and the unified inbox free of spinners and refresh buttons', () => {
    sidebar(exampleSyncState({
      accountId: account.id, mailboxSourceId: account.mailboxSourceId, phase: 'syncing',
      folders: [exampleFolderSyncState('inbox', { phase: 'syncing' })],
    }))
    expect(within(folderRow()).getByText('3')).toBeInTheDocument()
    expect(within(folderRow()).queryByRole('button', { name: /同步/ })).not.toBeInTheDocument()
    expect(within(folderRow()).queryByRole('status')).not.toBeInTheDocument()
    // A busy account exposes a static, unavailable action for status inspection.
    expect(screen.queryAllByRole('button', { name: /立即同步/ })).toHaveLength(0)
    expect(screen.getAllByRole('button', { name: /正在同步/ })).toHaveLength(1)
  })

  it('shows exactly one refresh button, on the account row, when idle', () => {
    sidebar(exampleSyncState({ accountId: account.id, mailboxSourceId: account.mailboxSourceId, phase: 'idle' }))
    expect(screen.getAllByRole('button', { name: /立即同步/ })).toHaveLength(1)
    expect(within(folderRow()).queryByRole('button', { name: /同步/ })).not.toBeInTheDocument()
  })
})

describe('junk folder badge', () => {
  const junk: Folder = { ...inbox, id: 'junk', name: 'Junk', role: 'junk', unreadCount: 6, totalCount: 9, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0 }

  // Junk is under 更多, open here so its row can be inspected.
  function renderWith(folders: Folder[], mailbox: Parameters<typeof MailSidebar>[0]['mailbox'] = { kind: 'unified', role: 'junk' }) {
    render(
      <TooltipProvider>
        <MailSidebar accounts={[account]} folders={folders} loading={false} syncStates={{}} mailbox={mailbox}
          onSelect={vi.fn()} onOpenAccounts={vi.fn()} onOpenSettings={vi.fn()} onCompose={vi.fn()} draftCount={0} outboxCount={0} onRefresh={vi.fn()} />
      </TooltipProvider>,
    )
  }

  it('shows a dot instead of a number and keeps junk out of the account and inbox totals', () => {
    renderWith([inbox, junk])
    const junkRow = screen.getByRole('button', { name: '垃圾邮件' }).closest('li')!
    expect(within(junkRow).getByLabelText('有未读邮件')).toBeInTheDocument()
    expect(within(junkRow).queryByText('6')).not.toBeInTheDocument()
    // Inbox 3 unread: the account row and the top inbox show 3, not 9.
    expect(within(syncSlot().getByText('3').closest('[data-slot="account-sync"]') as HTMLElement).queryByText('9')).not.toBeInTheDocument()
    expect(within(folderRow()).getByText('3')).toBeInTheDocument()
  })

  it('shows nothing for junk with no unread mail and no number for an unread-only junk account', () => {
    renderWith([inbox, { ...junk, unreadCount: 0 }])
    const junkRow = screen.getByRole('button', { name: '垃圾邮件' }).closest('li')!
    expect(within(junkRow).queryByLabelText('有未读邮件')).not.toBeInTheDocument()
    expect(within(junkRow).queryByText('0')).not.toBeInTheDocument()
  })

  it('keeps a junk folder with unknown counts as "pending", not a dot or a number', () => {
    renderWith([inbox, { ...junk, countsKnown: false }])
    const junkRow = screen.getByRole('button', { name: '垃圾邮件' }).closest('li')!
    expect(within(junkRow).queryByLabelText('有未读邮件')).not.toBeInTheDocument()
  })

  it('ordinary folders still show their number', () => {
    renderWith([inbox, junk])
    const inboxRow = screen.getByRole('button', { name: '收件箱' }).closest('li')!
    expect(within(inboxRow).getByText('3')).toBeInTheDocument()
  })
})
