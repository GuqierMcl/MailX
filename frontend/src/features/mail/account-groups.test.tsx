import { QueryClientProvider } from '@tanstack/react-query'
import { cleanup, fireEvent, render, renderHook, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import { exampleAccount, exampleSyncState } from '@/features/accounts/test-fixtures'
import type { Account, AccountGroup, AccountSyncState, Folder, MailProfile } from '@/generated/accounts'
import { createMockClient } from '@/lib/mock-client'
import { createQueryClient, mailKeys } from '@/lib/query-client'
import { withTitleBar } from '@/test/title-bar'
import {
  MAX_ACCOUNT_GROUPS,
  accountGroupStorageKey,
  dissolveAccountGroup,
  dissolveAllAccountGroups,
  moveAccountToGroup,
  planProviderAutoGroups,
  providerClusterForAccount,
  reconcileUndoAccountGroupState,
  reorderGroupMembers,
  reorderTopLevelAccountTree,
  resolveAccountTree,
  syncAccountTreeWithAccountOrder,
} from './account-groups'
import { shouldConfirmMarkScopeRead, useMarkScopeRead } from './use-mark-scope-read'
import { AccountGroupDialog } from './account-group-dialog'
import { MailRail } from './mail-rail'
import { MailSidebar } from './mail-sidebar'
import { Workbench } from './workbench'

afterEach(() => {
  localStorage.clear()
  vi.restoreAllMocks()
})

function makeAccount(overrides: Partial<Account> & { id: string; displayName: string; emailAddress: string }): Account {
  const base = exampleAccount()
  return {
    ...base,
    mailboxSourceId: `src-${overrides.id}`,
    color: null,
    providerId: null,
    useProviderIcon: true,
    ...overrides,
  }
}

function makeInbox(accountId: string, unreadCount = 0, overrides: Partial<Folder> = {}): Folder {
  return {
    id: `inbox-${accountId}`,
    accountId,
    parentId: null,
    name: 'INBOX',
    role: 'inbox',
    origin: 'remote',
    selectable: true,
    countsKnown: true,
    unreadCount,
    totalCount: unreadCount,
    archivedCount: 0,
    archivedUnreadCount: 0,
    ...overrides,
  }
}

async function renderWorkbench(client = createMockClient()) {
  render(withTitleBar(<Workbench client={client} />))
  await screen.findByRole('list', { name: '邮件列表' })
  return within(screen.getByRole('navigation', { name: '邮箱导航' }))
}

function layoutClasses(el: Element): string[] {
  return (el.getAttribute('class') ?? '')
    .split(/\s+/)
    .filter((token) => (
      token.startsWith('ml-')
      || token.startsWith('mr-')
      || token.startsWith('pl-')
      || token.startsWith('pr-')
      || token.startsWith('px-')
      || token.startsWith('gap-')
      || token.startsWith('w-[')
    ))
    .sort()
}

describe('sidebar account groups (#1052)', () => {
  it('keeps AccountBar strictly out-of-flow so colored and uncolored rows align identically', () => {
    const a1 = makeAccount({ id: '00000000-0000-4000-8000-000000000001', displayName: '有色组内', emailAddress: 'a1@example.test', color: '#dc2626' })
    const a2 = makeAccount({ id: '00000000-0000-4000-8000-000000000002', displayName: '无色组内', emailAddress: 'a2@example.test', color: null })
    const a3 = makeAccount({ id: '00000000-0000-4000-8000-000000000003', displayName: '有色顶层', emailAddress: 'a3@example.test', color: '#16a34a' })
    const a4 = makeAccount({ id: '00000000-0000-4000-8000-000000000004', displayName: '无色顶层', emailAddress: 'a4@example.test', color: null })
    const coloredGroup: AccountGroup = {
      id: '10000000-0000-4000-8000-000000000001',
      name: '有色分组',
      color: '#2563eb',
      accountIds: [a1.id, a2.id],
    }
    const plainGroup: AccountGroup = {
      id: '10000000-0000-4000-8000-000000000002',
      name: '无色分组',
      color: null,
      accountIds: [],
    }
    localStorage.setItem('mailx.sidebar.expanded', JSON.stringify([accountGroupStorageKey(coloredGroup.id)]))

    const accounts = [a1, a2, a3, a4]
    const folders = accounts.map((acc) => makeInbox(acc.id, 1))
    const treeOrder = [`group:${coloredGroup.id}`, `group:${plainGroup.id}`, `account:${a3.id}`, `account:${a4.id}`]

    const { container } = render(
      <MailSidebar
        accounts={accounts}
        folders={folders}
        loading={false}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[coloredGroup, plainGroup]}
        accountTreeOrder={treeOrder}
        onUpdateAccountGroups={vi.fn()}
      />,
    )

    // Group rows: colored bar must be absolute left-0 outside the menu button flex flow.
    const coloredGroupHeader = container.querySelector(`[data-slot="account-group-header"][data-group-id="${coloredGroup.id}"]`)!
    const plainGroupHeader = container.querySelector(`[data-slot="account-group-header"][data-group-id="${plainGroup.id}"]`)!
    const coloredGroupBar = coloredGroupHeader.querySelector<HTMLElement>('[data-slot="account-bar"]')!
    const coloredGroupBtn = coloredGroupHeader.querySelector<HTMLElement>('[data-sidebar="menu-button"]')!
    const plainGroupBtn = plainGroupHeader.querySelector<HTMLElement>('[data-sidebar="menu-button"]')!

    expect(coloredGroupBar).toHaveClass('absolute', 'left-0', 'pointer-events-none')
    expect(coloredGroupBtn).not.toContainElement(coloredGroupBar)
    expect(plainGroupHeader.querySelector('[data-slot="account-bar"]')).toBeNull()
    expect(layoutClasses(coloredGroupBtn)).toEqual(layoutClasses(plainGroupBtn))
    expect(coloredGroupBtn.querySelector('.sidebar-account-name')).toBeTruthy()
    expect(plainGroupBtn.querySelector('.sidebar-account-name')).toBeTruthy()

    // Grouped account list container must add zero horizontal indentation.
    const groupList = container.querySelector('[data-slot="account-group-list"]')!
    expect(groupList).toBeTruthy()
    expect(groupList.className).not.toMatch(/\b(?:pl|ml|px)-/)

    // Grouped and top-level account rows: colored vs uncolored buttons & arrow triggers must match identically.
    const headerByName = (name: string) => (
      [...container.querySelectorAll('[data-slot="account-row-header"]')]
        .find((el) => el.textContent?.includes(name))!
    )
    expect(layoutClasses(headerByName('有色组内').querySelector('[data-sidebar="menu-button"]')!)).toEqual(
      layoutClasses(headerByName('有色顶层').querySelector('[data-sidebar="menu-button"]')!),
    )
    for (const [coloredName, plainName] of [['有色组内', '无色组内'], ['有色顶层', '无色顶层']] as const) {
      const coloredHeader = headerByName(coloredName)
      const plainHeader = headerByName(plainName)
      const coloredBar = coloredHeader.querySelector<HTMLElement>('[data-slot="account-bar"]')!
      const coloredBtn = coloredHeader.querySelector<HTMLElement>('[data-sidebar="menu-button"]')!
      const plainBtn = plainHeader.querySelector<HTMLElement>('[data-sidebar="menu-button"]')!
      const coloredArrow = coloredHeader.querySelector('button[aria-label*="展开"], button[aria-label*="收起"]')!
      const plainArrow = plainHeader.querySelector('button[aria-label*="展开"], button[aria-label*="收起"]')!

      expect(coloredBar).toHaveClass('absolute', 'left-0', 'top-1/2', 'h-3.5', '-translate-y-1/2', 'pointer-events-none')
      expect(coloredBtn).not.toContainElement(coloredBar)
      expect(plainHeader.querySelector('[data-slot="account-bar"]')).toBeNull()
      expect(layoutClasses(coloredBtn)).toEqual(layoutClasses(plainBtn))
      expect(coloredArrow).toHaveClass('absolute', 'left-[0.6875rem]')
      expect(plainArrow).toHaveClass('absolute', 'left-[0.6875rem]')
    }

    // MailRail: colored vs uncolored collapsed group tiles & account tiles keep AccountBar out of flow.
    localStorage.removeItem('mailx.sidebar.expanded')
    const { container: railContainer } = render(
      <MailRail
        accounts={accounts}
        folders={folders}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[coloredGroup, plainGroup]}
        accountTreeOrder={treeOrder}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    const coloredRailGroupBtn = railContainer.querySelector(`[data-slot="rail-account-group"][data-group-id="${coloredGroup.id}"]`)!
    const plainRailGroupBtn = railContainer.querySelector(`[data-slot="rail-account-group"][data-group-id="${plainGroup.id}"]`)!
    const coloredRailBar = coloredRailGroupBtn.parentElement!.querySelector<HTMLElement>('[data-slot="account-bar"]')!
    expect(coloredRailBar).toHaveClass('absolute', 'left-0', 'pointer-events-none')
    expect(coloredRailGroupBtn).not.toContainElement(coloredRailBar)
    expect(coloredRailGroupBtn).toHaveClass('size-8')
    expect(plainRailGroupBtn).toHaveClass('size-8')
    expect(layoutClasses(coloredRailGroupBtn)).toEqual(layoutClasses(plainRailGroupBtn))
  })

  it('hides all account group entry points with a single account and reveals them with multiple accounts', async () => {
    const singleClient = createMockClient()
    const [first] = await singleClient.listAccounts()
    const baseList = singleClient.listAccounts.bind(singleClient)
    singleClient.listAccounts = async () => (await baseList()).filter((acc) => acc.id === first.id || acc.authentication.kind === 'local')

    const singleNav = await renderWorkbench(singleClient)
    expect(singleNav.queryByTestId('mailboxes-section-more')).not.toBeInTheDocument()
    expect(document.querySelector('[data-slot="mailboxes-section-more"]')).toBeNull()
    fireEvent.contextMenu(singleNav.getByRole('button', { name: first.displayName }))
    const singleAccountMenu = await screen.findByRole('menu')
    expect(within(singleAccountMenu).queryByText('账号分组')).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())

    fireEvent.contextMenu(singleNav.getByText('邮箱'))
    expect(screen.queryByText('新建账号分组…')).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())

    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    expect(await screen.findByRole('dialog')).toBeInTheDocument()
    expect(screen.queryByRole('option', { name: /新建账号分组/ })).not.toBeInTheDocument()
    expect(screen.queryByRole('option', { name: /按服务商自动分组/ })).not.toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())

    cleanup()
    // Multi-account workbench reveals header `···`, section context menu, account submenu, and palette entries.
    const multiClient = createMockClient()
    await renderWorkbench(multiClient)
    await waitFor(() => expect(document.querySelector('[data-slot="mailboxes-section-more"]')).toBeTruthy())
    const moreButton = document.querySelector<HTMLButtonElement>('[data-slot="mailboxes-section-more"]')!
    await userEvent.click(moreButton)
    const headerMenu = await screen.findByRole('menu')
    expect(within(headerMenu).getByRole('menuitem', { name: '新建账号分组…' })).toBeInTheDocument()
    expect(within(headerMenu).getByRole('menuitem', { name: '按服务商自动分组' })).toBeInTheDocument()
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())

    await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
    expect(await screen.findByRole('option', { name: /新建账号分组/ })).toBeInTheDocument()
  })

  it('creates groups with multi-select members and migrates accounts across groups via AccountGroupDialog', async () => {
    const a1 = makeAccount({ id: '00000000-0000-4000-8000-000000000011', displayName: '工作一', emailAddress: 'w1@example.test' })
    const a2 = makeAccount({ id: '00000000-0000-4000-8000-000000000012', displayName: '工作二', emailAddress: 'w2@example.test' })
    const existingGroup: AccountGroup = {
      id: '20000000-0000-4000-8000-000000000001',
      name: '旧分组',
      color: null,
      accountIds: [a1.id],
    }
    const onSubmit = vi.fn()

    render(
      <AccountGroupDialog
        open
        mode="create"
        accounts={[a1, a2]}
        allGroups={[existingGroup]}
        onClose={vi.fn()}
        onSubmit={onSubmit}
      />,
    )

    expect(screen.getByText('已在「旧分组」')).toBeInTheDocument()
    await userEvent.type(screen.getByPlaceholderText('分组名称（例如：工作、个人）'), '  新分组  ')
    await userEvent.click(screen.getByRole('radio', { name: '蓝' }))
    await userEvent.click(screen.getByText('工作一'))
    await userEvent.click(screen.getByText('工作二'))
    await userEvent.click(screen.getByRole('button', { name: '创建' }))

    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith({
      name: '新分组',
      color: '#2563eb',
      accountIds: [a1.id, a2.id],
    }))

    // Verify mutual exclusion migration helper moves a1 cleanly from existingGroup into the new group.
    const migrated = moveAccountToGroup({
      allRemoteAccounts: [a1, a2],
      accountGroups: [existingGroup, { id: '20000000-0000-4000-8000-000000000002', name: '新分组', color: '#2563eb', accountIds: [] }],
      accountTreeOrder: [`group:${existingGroup.id}`, `group:20000000-0000-4000-8000-000000000002`, `account:${a2.id}`],
      accountId: a1.id,
      targetGroupId: '20000000-0000-4000-8000-000000000002',
    })
    expect(migrated.accountGroups[0].accountIds).toEqual([])
    expect(migrated.accountGroups[1].accountIds).toEqual([a1.id])
    expect(migrated.accountOrder).toEqual([a1.id, a2.id])
  })

  it('aggregates collapsed unread counts, red/amber problems, active-child highlight, and toggles without navigating', async () => {
    const stopped = makeAccount({
      id: '00000000-0000-4000-8000-000000000021',
      displayName: '故障邮箱',
      emailAddress: 'stop@example.test',
    })
    const retrying = makeAccount({
      id: '00000000-0000-4000-8000-000000000022',
      displayName: '重试邮箱',
      emailAddress: 'retry@example.test',
    })
    const groupStop: AccountGroup = { id: '30000000-0000-4000-8000-000000000001', name: '紧急组', color: null, accountIds: [stopped.id, retrying.id] }
    const groupRetry: AccountGroup = { id: '30000000-0000-4000-8000-000000000002', name: '重试组', color: null, accountIds: [retrying.id] }
    const stoppedSync: AccountSyncState = {
      ...exampleSyncState({ accountId: stopped.id }),
      phase: 'failed',
      failure: { code: 'authentication', message: 'Authentication failed', willRetry: false, detail: null },
    }
    const retryingSync: AccountSyncState = {
      ...exampleSyncState({ accountId: retrying.id }),
      phase: 'failed',
      failure: { code: 'network', message: 'Network error', willRetry: true, detail: null },
      failureSince: '2026-01-01T00:00:00.000Z',
    }
    const onSelect = vi.fn()
    const folders = [makeInbox(stopped.id, 3), makeInbox(retrying.id, 4)]

    const { rerender } = render(
      <MailSidebar
        accounts={[stopped, retrying]}
        folders={folders}
        loading={false}
        syncStates={{ [stopped.id]: stoppedSync, [retrying.id]: retryingSync }}
        mailbox={{ kind: 'folder', folder: folders[0] }}
        onSelect={onSelect}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[groupStop]}
        accountTreeOrder={[`group:${groupStop.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )

    const headerBtn = screen.getByRole('button', { name: '紧急组' })
    // External jump into a member folder auto-expands the group once for the session.
    expect(headerBtn).toHaveAttribute('aria-expanded', 'true')
    await userEvent.click(headerBtn)
    expect(headerBtn).toHaveAttribute('aria-expanded', 'false')
    expect(onSelect).not.toHaveBeenCalled()

    const unreadBadge = document.querySelector('[data-slot="account-group-unread"]')!
    expect(unreadBadge).toHaveTextContent('7')
    const problemIcon = document.querySelector('[data-slot="account-group-problem"]')!
    expect(problemIcon).toHaveAttribute('data-problem', 'stopped')
    expect(problemIcon).toHaveClass('text-destructive')
    expect(problemIcon.getAttribute('aria-label')).toContain('故障邮箱')
    expect(problemIcon.getAttribute('aria-label')).toContain('重试邮箱')
    expect(headerBtn).toHaveClass('bg-sidebar-accent/70')

    // Click and Enter toggle fold only; never call onSelect.
    await userEvent.click(headerBtn)
    expect(headerBtn).toHaveAttribute('aria-expanded', 'true')
    expect(onSelect).not.toHaveBeenCalled()
    headerBtn.focus()
    await userEvent.keyboard('{Enter}')
    expect(headerBtn).toHaveAttribute('aria-expanded', 'false')
    expect(onSelect).not.toHaveBeenCalled()

    // Retrying-only group shows amber indicator.
    rerender(
      <MailSidebar
        accounts={[retrying]}
        folders={[folders[1]]}
        loading={false}
        syncStates={{ [retrying.id]: retryingSync }}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={onSelect}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[groupRetry]}
        accountTreeOrder={[`group:${groupRetry.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    const retryIcon = document.querySelector('[data-slot="account-group-problem"]')!
    expect(retryIcon).toHaveAttribute('data-problem', 'retrying')
    expect(retryIcon).toHaveClass('text-amber-500')
  })

  it('filters groups by active MailProfile, hides 0-member groups silently, and shows empty groups under All Accounts', () => {
    const a1 = makeAccount({ id: '00000000-0000-4000-8000-000000000031', displayName: 'A1', emailAddress: 'a1@example.test' })
    const a2 = makeAccount({ id: '00000000-0000-4000-8000-000000000032', displayName: 'A2', emailAddress: 'a2@example.test' })
    const emptyGroup: AccountGroup = { id: '40000000-0000-4000-8000-000000000001', name: '空分组', color: null, accountIds: [] }
    const hiddenGroup: AccountGroup = { id: '40000000-0000-4000-8000-000000000002', name: '个人组', color: null, accountIds: [a2.id] }
    const workProfile: MailProfile = { id: 'p1', name: 'Work', color: '#2563eb', accountIds: [a1.id], defaultSenderAccountId: null }

    const allTree = resolveAccountTree({
      allRemoteAccounts: [a1, a2],
      visibleAccountIds: null,
      accountGroups: [emptyGroup, hiddenGroup],
      accountTreeOrder: [`group:${emptyGroup.id}`, `group:${hiddenGroup.id}`, `account:${a1.id}`],
    })
    expect(allTree.visibleNodes.map((n) => n.key)).toEqual([`group:${emptyGroup.id}`, `group:${hiddenGroup.id}`, `account:${a1.id}`])

    const filteredTree = resolveAccountTree({
      allRemoteAccounts: [a1, a2],
      visibleAccountIds: new Set(workProfile.accountIds),
      accountGroups: [emptyGroup, hiddenGroup],
      accountTreeOrder: [`group:${emptyGroup.id}`, `group:${hiddenGroup.id}`, `account:${a1.id}`],
    })
    expect(filteredTree.visibleNodes.map((n) => n.key)).toEqual([`account:${a1.id}`])

    // In Workbench-like "All Accounts" where allRemoteAccounts === remoteAccounts and profileScopeKey="all",
    // empty groups must stay rendered!
    localStorage.setItem('mailx.sidebar.expanded', JSON.stringify([accountGroupStorageKey(emptyGroup.id)]))
    const { rerender } = render(
      <MailSidebar
        profileScopeKey="all"
        accounts={[a1, a2]}
        allRemoteAccounts={[a1, a2]}
        folders={[makeInbox(a1.id), makeInbox(a2.id)]}
        loading={false}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[emptyGroup, hiddenGroup]}
        accountTreeOrder={[`group:${emptyGroup.id}`, `group:${hiddenGroup.id}`, `account:${a1.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    expect(screen.getByRole('button', { name: '空分组' })).toBeInTheDocument()
    expect(document.querySelector('[data-slot="account-group-empty-hint"]')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '个人组' })).toBeInTheDocument()

    // Switching to work profile hides both 0-visible-member groups without mutating settings.
    rerender(
      <MailSidebar
        profileScopeKey={workProfile.id}
        accounts={[a1]}
        allRemoteAccounts={[a1, a2]}
        folders={[makeInbox(a1.id)]}
        loading={false}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[emptyGroup, hiddenGroup]}
        accountTreeOrder={[`group:${emptyGroup.id}`, `group:${hiddenGroup.id}`, `account:${a1.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    expect(screen.queryByRole('button', { name: '空分组' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '个人组' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'A1' })).toBeInTheDocument()
  })

  it('dissolves a group via a non-destructive menu item with 5s Undo toast', async () => {
    const a1 = makeAccount({ id: '00000000-0000-4000-8000-000000000041', displayName: '成员甲', emailAddress: 'm1@example.test' })
    const a2 = makeAccount({ id: '00000000-0000-4000-8000-000000000042', displayName: '成员乙', emailAddress: 'm2@example.test' })
    const group: AccountGroup = { id: '50000000-0000-4000-8000-000000000001', name: '待解散', color: null, accountIds: [a1.id, a2.id] }
    const toastSpy = vi.spyOn(toast, 'success')
    const onUpdateAccountGroups = vi.fn().mockResolvedValue(undefined)

    render(
      <MailSidebar
        accounts={[a1, a2]}
        folders={[makeInbox(a1.id), makeInbox(a2.id)]}
        loading={false}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[group]}
        accountTreeOrder={[`group:${group.id}`]}
        onUpdateAccountGroups={onUpdateAccountGroups}
      />,
    )

    await userEvent.click(screen.getByRole('button', { name: '待解散 分组操作' }))
    const dissolveItem = await screen.findByRole('menuitem', { name: '解散此分组' })
    expect(dissolveItem).not.toHaveAttribute('data-variant', 'destructive')
    await userEvent.click(dissolveItem)

    await waitFor(() => expect(onUpdateAccountGroups).toHaveBeenCalledWith({
      accountGroups: [],
      accountTreeOrder: [],
      accountOrder: [a1.id, a2.id],
    }))

    expect(toastSpy).toHaveBeenCalled()
    const dissolveToast = toastSpy.mock.calls.at(-1)?.[1]
    expect(dissolveToast?.timeout).toBe(5000)
    expect(dissolveToast?.action?.label).toBe('撤销')
    dissolveToast?.action?.onClick()
    await waitFor(() => expect(onUpdateAccountGroups).toHaveBeenLastCalledWith({
      accountGroups: [group],
      accountTreeOrder: [`group:${group.id}`],
      accountOrder: [a1.id, a2.id],
    }))

    // Verify in-place slot preservation directly (last group clears treeOrder while keeping flat accountOrder;
    // when another group remains, released accounts expand into the dissolved group slot).
    const a3 = makeAccount({ id: '00000000-0000-4000-8000-000000000043', displayName: '成员丙', emailAddress: 'm3@example.test' })
    const { nextState: lastDissolved } = dissolveAccountGroup({
      allRemoteAccounts: [a3, a1, a2],
      accountGroups: [group],
      accountTreeOrder: [`account:${a3.id}`, `group:${group.id}`],
      groupId: group.id,
    })
    expect(lastDissolved.accountTreeOrder).toEqual([])
    expect(lastDissolved.accountOrder).toEqual([a3.id, a1.id, a2.id])

    const otherGroup: AccountGroup = { id: '50000000-0000-4000-8000-000000000002', name: '保留组', color: null, accountIds: [a3.id] }
    const { nextState: partialDissolved } = dissolveAccountGroup({
      allRemoteAccounts: [a3, a1, a2],
      accountGroups: [group, otherGroup],
      accountTreeOrder: [`group:${group.id}`, `group:${otherGroup.id}`],
      groupId: group.id,
    })
    expect(partialDissolved.accountTreeOrder).toEqual([`account:${a1.id}`, `account:${a2.id}`, `group:${otherGroup.id}`])
  })

  it('auto-groups ungrouped accounts by provider family and lowercase @domain with >= 2 threshold', () => {
    const accounts = [
      makeAccount({ id: '00000000-0000-4000-8000-000000000051', displayName: 'N1', emailAddress: 'a@163.com', providerId: 'netease163' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000052', displayName: 'N2', emailAddress: 'b@126.com', providerId: 'netease126' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000053', displayName: 'N3', emailAddress: 'c@yeah.net', providerId: 'neteaseYeah' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000054', displayName: 'M1', emailAddress: 'd@outlook.com', providerId: 'microsoft-personal' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000055', displayName: 'M2', emailAddress: 'e@corp.com', providerId: 'microsoft-work' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000056', displayName: 'A1', emailAddress: 'f@aliyun.com', providerId: 'aliyun' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000057', displayName: 'A2', emailAddress: 'g@company.cn', providerId: 'aliyun-qiye' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000058', displayName: 'F1', emailAddress: 'h@feishu.cn', providerId: 'feishu' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000059', displayName: 'F2', emailAddress: 'i@larksuite.com', providerId: 'lark' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000060', displayName: 'C1', emailAddress: 'j@Acme.Org', providerId: null }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000061', displayName: 'C2', emailAddress: 'k@acme.org', providerId: 'pop3' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000062', displayName: 'Solo', emailAddress: 'solo@gmail.com', providerId: 'gmail' }),
      makeAccount({ id: '00000000-0000-4000-8000-000000000063', displayName: 'Grouped', emailAddress: 'g@gmail.com', providerId: 'gmail' }),
    ]
    const existingGroup: AccountGroup = {
      id: '60000000-0000-4000-8000-000000000001',
      name: '手动组',
      color: null,
      accountIds: ['00000000-0000-4000-8000-000000000063'],
    }

    expect(providerClusterForAccount({ providerId: 'exchange-self-hosted', emailAddress: 'u@Corp.Example' })).toEqual({
      key: 'domain:corp.example',
      name: 'corp.example',
    })

    let seq = 0
    const plan = planProviderAutoGroups({
      allRemoteAccounts: accounts,
      accountGroups: [existingGroup],
      accountTreeOrder: [`group:${existingGroup.id}`],
      createId: () => `70000000-0000-4000-8000-00000000000${++seq}`,
    })

    expect(plan.newGroups.map((g) => ({ name: g.name, count: g.accountIds.length }))).toEqual([
      { name: '网易邮箱', count: 3 },
      { name: '微软邮箱', count: 2 },
      { name: '阿里邮箱', count: 2 },
      { name: '飞书邮箱', count: 2 },
      { name: 'acme.org', count: 2 },
    ])
    // Singleton Gmail account stays flat; already-grouped Gmail account stays in existingGroup.
    expect(plan.nextState.accountTreeOrder).toContain('account:00000000-0000-4000-8000-000000000062')
    expect(plan.nextState.accountGroups.find((g) => g.id === existingGroup.id)?.accountIds).toEqual([
      '00000000-0000-4000-8000-000000000063',
    ])
  })

  it('concentrates collapsed groups into a 32x32 MailRail tile with member/folder dropdown and expands cleanly', async () => {
    const a1 = makeAccount({ id: '00000000-0000-4000-8000-000000000071', displayName: '工作甲', emailAddress: 'w1@example.test' })
    const a2 = makeAccount({ id: '00000000-0000-4000-8000-000000000072', displayName: '工作乙', emailAddress: 'w2@example.test' })
    const group: AccountGroup = { id: '80000000-0000-4000-8000-000000000001', name: '项目组', color: '#2563eb', accountIds: [a1.id, a2.id] }
    const folders = [makeInbox(a1.id, 2), makeInbox(a2.id, 5)]

    const { rerender } = render(
      <MailRail
        accounts={[a1, a2]}
        folders={folders}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[group]}
        accountTreeOrder={[`group:${group.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )

    const tile = document.querySelector<HTMLButtonElement>(`[data-slot="rail-account-group"][data-group-id="${group.id}"]`)!
    expect(tile).toHaveClass('size-8')
    expect(tile.querySelector('.bg-primary')).toBeInTheDocument()
    fireEvent.click(tile)
    const menu = await screen.findByRole('menu')
    expect(within(menu).getByText('工作甲')).toBeInTheDocument()
    expect(within(menu).getByText('工作乙')).toBeInTheDocument()

    // Expanding the group renders individual member account buttons instead of the collapsed tile.
    localStorage.setItem('mailx.sidebar.expanded', JSON.stringify([accountGroupStorageKey(group.id)]))
    window.dispatchEvent(new Event('mailx:sidebar-expanded'))
    rerender(
      <MailRail
        accounts={[a1, a2]}
        folders={folders}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[group]}
        accountTreeOrder={[`group:${group.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    await waitFor(() => expect(document.querySelector(`[data-slot="rail-account-group"][data-group-id="${group.id}"]`)).toBeNull())
    expect(screen.getByRole('button', { name: /^工作甲/ })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /^工作乙/ })).toBeInTheDocument()
  })

  it('deduplicates mailboxes context menu, uses Account group label, and avoids cold-start empty group flash', async () => {
    const a1 = makeAccount({ id: '00000000-0000-4000-8000-000000000081', displayName: '甲', emailAddress: 'j1@example.test' })
    const a2 = makeAccount({ id: '00000000-0000-4000-8000-000000000082', displayName: '乙', emailAddress: 'j2@example.test' })
    const group: AccountGroup = { id: '90000000-0000-4000-8000-000000000001', name: '常用组', color: null, accountIds: [a1.id, a2.id] }
    localStorage.setItem('mailx.sidebar.expanded', JSON.stringify([accountGroupStorageKey(group.id)]))

    // Cold-start loading with empty accounts must not flash empty group hint.
    const { rerender } = render(
      <MailSidebar
        accounts={[]}
        folders={[]}
        loading
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[group]}
        accountTreeOrder={[`group:${group.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    expect(document.querySelector('[data-slot="account-group-empty-hint"]')).toBeNull()
    expect(screen.queryByRole('button', { name: '常用组' })).not.toBeInTheDocument()

    // Loaded state: header `···` uses non-colliding label and section context menu renders each item exactly once.
    rerender(
      <MailSidebar
        accounts={[a1, a2]}
        folders={[makeInbox(a1.id), makeInbox(a2.id)]}
        loading={false}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[group]}
        accountTreeOrder={[`group:${group.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    const moreBtn = document.querySelector<HTMLButtonElement>('[data-slot="mailboxes-section-more"]')!
    expect(moreBtn).toHaveAttribute('aria-label', '账号分组操作')
    fireEvent.contextMenu(screen.getByText('邮箱'))
    const menu = await screen.findByRole('menu')
    for (const label of ['新建账号分组…', '按服务商自动分组', '全部展开分组', '全部收起分组', '解散全部分组']) {
      expect(within(menu).getAllByRole('menuitem', { name: label })).toHaveLength(1)
    }
  })

  it('preserves hidden MailProfile groups on dissolve-all, keeps slot positions, and hides empty section', () => {
    const w1 = makeAccount({ id: '00000000-0000-4000-8000-000000000091', displayName: 'W1', emailAddress: 'w1@example.test' })
    const w2 = makeAccount({ id: '00000000-0000-4000-8000-000000000092', displayName: 'W2', emailAddress: 'w2@example.test' })
    const p1 = makeAccount({ id: '00000000-0000-4000-8000-000000000093', displayName: 'P1', emailAddress: 'p1@example.test' })
    const p2 = makeAccount({ id: '00000000-0000-4000-8000-000000000094', displayName: 'P2', emailAddress: 'p2@example.test' })
    const workGroup: AccountGroup = { id: 'a0000000-0000-4000-8000-000000000001', name: '工作组', color: null, accountIds: [w1.id, w2.id] }
    const personalGroup: AccountGroup = { id: 'a0000000-0000-4000-8000-000000000002', name: '个人组', color: null, accountIds: [p1.id, p2.id] }

    const dissolved = dissolveAllAccountGroups({
      allRemoteAccounts: [w1, w2, p1, p2],
      visibleAccountIds: new Set([w1.id, w2.id]),
      accountGroups: [workGroup, personalGroup],
      accountTreeOrder: [`group:${personalGroup.id}`, `group:${workGroup.id}`],
    })
    expect(dissolved.accountGroups).toEqual([personalGroup])
    expect(dissolved.accountTreeOrder).toEqual([
      `group:${personalGroup.id}`,
      `account:${w1.id}`,
      `account:${w2.id}`,
    ])

    // Slot-preserving member reorder and top-level reorder.
    const mixedGroup: AccountGroup = { id: 'a0000000-0000-4000-8000-000000000003', name: '混合', color: null, accountIds: [p1.id, w1.id, p2.id, w2.id] }
    const reorderedMembers = reorderGroupMembers({
      allRemoteAccounts: [p1, w1, p2, w2],
      accountGroups: [mixedGroup],
      accountTreeOrder: [`group:${mixedGroup.id}`],
      groupId: mixedGroup.id,
      reorderedVisibleAccountIds: [w2.id, w1.id],
    })
    expect(reorderedMembers.accountGroups[0].accountIds).toEqual([p1.id, w2.id, p2.id, w1.id])

    const reorderedTop = reorderTopLevelAccountTree({
      allRemoteAccounts: [w1, w2, p1, p2],
      accountGroups: [personalGroup],
      accountTreeOrder: [`account:${w1.id}`, `group:${personalGroup.id}`, `account:${w2.id}`],
      reorderedVisibleKeys: [`account:${w2.id}`, `account:${w1.id}`],
    })
    expect(reorderedTop.accountTreeOrder).toEqual([
      `account:${w2.id}`,
      `group:${personalGroup.id}`,
      `account:${w1.id}`,
    ])

    // Profile with zero visible accounts hides Mailboxes section header completely.
    render(
      <MailSidebar
        profileScopeKey="empty-profile"
        accounts={[]}
        allRemoteAccounts={[p1, p2]}
        folders={[]}
        loading={false}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[personalGroup]}
        accountTreeOrder={[`group:${personalGroup.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    expect(screen.queryByText('邮箱')).not.toBeInTheDocument()
  })

  it('reconciles 5s Undo snapshots against live accounts, clears empty treeOrder, and syncs AccountsDialog reorder', () => {
    const a = makeAccount({ id: '00000000-0000-4000-8000-000000000101', displayName: 'A', emailAddress: 'a@example.test' })
    const b = makeAccount({ id: '00000000-0000-4000-8000-000000000102', displayName: 'B', emailAddress: 'b@example.test' })
    const c = makeAccount({ id: '00000000-0000-4000-8000-000000000103', displayName: 'C', emailAddress: 'c@example.test' })
    const group: AccountGroup = { id: 'b0000000-0000-4000-8000-000000000001', name: '组', color: null, accountIds: [a.id, b.id] }

    // Undo after `a` deleted and `c` added must never resurrect `a` and must keep `c`.
    const reconciled = reconcileUndoAccountGroupState({
      snapshot: {
        accountGroups: [group],
        accountTreeOrder: [`group:${group.id}`],
        accountOrder: [a.id, b.id],
      },
      liveRemoteAccounts: [b, c],
    })
    expect(reconciled.accountGroups[0].accountIds).toEqual([b.id])
    expect(reconciled.accountOrder).toEqual([b.id, c.id])
    expect(reconciled.accountTreeOrder).toEqual([`group:${group.id}`, `account:${c.id}`])

    // Dissolving all groups clears accountTreeOrder to [].
    const flat = dissolveAllAccountGroups({
      allRemoteAccounts: [a, b, c],
      accountGroups: [group],
      accountTreeOrder: [`group:${group.id}`, `account:${c.id}`],
    })
    expect(flat).toEqual({
      accountGroups: [],
      accountTreeOrder: [],
      accountOrder: [a.id, b.id, c.id],
    })

    // Syncing flat reorder from AccountsDialog updates group member order and top-level tree order.
    const synced = syncAccountTreeWithAccountOrder({
      allRemoteAccounts: [a, b, c],
      accountOrder: [c.id, b.id, a.id],
      accountGroups: [group],
      accountTreeOrder: [`group:${group.id}`, `account:${c.id}`],
    })
    expect(synced.accountGroups[0].accountIds).toEqual([b.id, a.id])
    expect(synced.accountTreeOrder).toEqual([`account:${c.id}`, `group:${group.id}`])
    expect(synced.accountOrder).toEqual([c.id, b.id, a.id])
  })

  it('keeps expanded empty and non-empty groups manageable in MailRail and always confirms multi-account mark-read', async () => {
    const a1 = makeAccount({ id: '00000000-0000-4000-8000-000000000111', displayName: '成员一', emailAddress: 'm1@example.test' })
    const a2 = makeAccount({ id: '00000000-0000-4000-8000-000000000112', displayName: '成员二', emailAddress: 'm2@example.test' })
    const emptyGroup: AccountGroup = { id: 'c0000000-0000-4000-8000-000000000001', name: '空组', color: null, accountIds: [] }
    const activeGroup: AccountGroup = { id: 'c0000000-0000-4000-8000-000000000002', name: '展开组', color: null, accountIds: [a1.id, a2.id] }
    localStorage.setItem('mailx.sidebar.expanded', JSON.stringify([
      accountGroupStorageKey(emptyGroup.id),
      accountGroupStorageKey(activeGroup.id),
    ]))

    render(
      <MailRail
        accounts={[a1, a2]}
        folders={[makeInbox(a1.id, 1), makeInbox(a2.id, 1)]}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[emptyGroup, activeGroup]}
        accountTreeOrder={[`group:${emptyGroup.id}`, `group:${activeGroup.id}`]}
        onUpdateAccountGroups={vi.fn()}
        onDissolveAllAccountGroups={vi.fn()}
      />,
    )

    // Expanded empty group must still render its tile in MailRail.
    expect(document.querySelector(`[data-slot="rail-account-group"][data-group-id="${emptyGroup.id}"]`)).toBeInTheDocument()

    // Right-clicking a member of an expanded group offers Collapse/Edit/Dissolve inside the Account Group submenu.
    fireEvent.contextMenu(screen.getByRole('button', { name: /^成员一/ }))
    const accountMenu = await screen.findByRole('menu')
    fireEvent.pointerMove(within(accountMenu).getByRole('menuitem', { name: '账号分组' }))
    fireEvent.click(within(accountMenu).getByRole('menuitem', { name: '账号分组' }))
    const collapseItem = await screen.findByRole('menuitem', { name: '收起此分组' })
    expect(screen.getByRole('menuitem', { name: '编辑分组…' })).toBeInTheDocument()
    expect(screen.getByRole('menuitem', { name: '解散此分组' })).toBeInTheDocument()
    await userEvent.click(collapseItem)
    await waitFor(() => expect(document.querySelector(`[data-slot="rail-account-group"][data-group-id="${activeGroup.id}"]`)).toBeInTheDocument())

    // Multi-account group mark-all-read always confirms even when alwaysConfirm is omitted.
    expect(shouldConfirmMarkScopeRead({
      scope: { kind: 'accounts', accountIds: [a1.id, a2.id] },
      label: '展开组',
      unreadCount: 2,
      countsKnown: true,
    })).toBe(true)
  })

  it('caps provider auto-grouping at MAX_ACCOUNT_GROUPS and renders only inline dialog error on save failure', async () => {
    const existingGroups: AccountGroup[] = Array.from({ length: MAX_ACCOUNT_GROUPS }, (_, i) => ({
      id: `d0000000-0000-4000-8000-${String(i + 1).padStart(12, '0')}`,
      name: `Group ${i + 1}`,
      color: null,
      accountIds: [],
    }))
    const g1 = makeAccount({ id: '00000000-0000-4000-8000-000000000121', displayName: 'G1', emailAddress: 'g1@gmail.com', providerId: 'gmail' })
    const g2 = makeAccount({ id: '00000000-0000-4000-8000-000000000122', displayName: 'G2', emailAddress: 'g2@gmail.com', providerId: 'gmail' })
    const cappedPlan = planProviderAutoGroups({
      allRemoteAccounts: [g1, g2],
      accountGroups: existingGroups,
      accountTreeOrder: existingGroups.map((group) => `group:${group.id}`),
    })
    expect(cappedPlan.newGroups).toHaveLength(0)

    const toastErrSpy = vi.spyOn(toast, 'error')
    render(
      <AccountGroupDialog
        open
        mode="create"
        accounts={[g1, g2]}
        allGroups={[]}
        onClose={vi.fn()}
        onSubmit={async () => { throw new Error('Save failed') }}
      />,
    )
    await userEvent.type(screen.getByPlaceholderText('分组名称（例如：工作、个人）'), '测试组')
    await userEvent.click(screen.getByRole('button', { name: '创建' }))
    expect(await screen.findByRole('alert')).toBeInTheDocument()
    expect(toastErrSpy).not.toHaveBeenCalled()
  })

  it('suppresses unhydrated MailRail group tiles during cold-start loading and invalidates caches on zero-change markScopeRead', async () => {
    const group: AccountGroup = {
      id: 'e0000000-0000-4000-8000-000000000001',
      name: '冷启动分组',
      color: '#2563eb',
      accountIds: [],
    }
    const { container, rerender } = render(
      <MailRail
        loading
        accounts={[]}
        folders={[]}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[group]}
        accountTreeOrder={[`group:${group.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    expect(container.querySelector(`[data-slot="rail-account-group"][data-group-id="${group.id}"]`)).toBeNull()

    rerender(
      <MailRail
        loading={false}
        accounts={[]}
        folders={[]}
        syncStates={{}}
        mailbox={{ kind: 'unified', role: 'inbox' }}
        onSelect={vi.fn()}
        onOpenAccounts={vi.fn()}
        onOpenSettings={vi.fn()}
        onCompose={vi.fn()}
        draftCount={0}
        outboxCount={0}
        onRefresh={async () => undefined}
        accountGroups={[group]}
        accountTreeOrder={[`group:${group.id}`]}
        onUpdateAccountGroups={vi.fn()}
      />,
    )
    expect(container.querySelector(`[data-slot="rail-account-group"][data-group-id="${group.id}"]`)).toBeInTheDocument()

    // Successful markScopeRead invalidates mail tree/list caches even when changedCount === 0.
    const client = createMockClient()
    const markSpy = vi.spyOn(client, 'markScopeRead').mockResolvedValue({ changedCount: 0 })
    const queryClient = createQueryClient()
    const invalidateSpy = vi.spyOn(queryClient, 'invalidateQueries')
    const { result } = renderHook(() => useMarkScopeRead(client), {
      wrapper: ({ children }) => <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>,
    })

    result.current.requestMarkScopeRead({
      scope: { kind: 'account', accountId: '00000000-0000-4000-8000-000000000201' },
      label: 'Test Account',
      unreadCount: 0,
      countsKnown: true,
      alwaysConfirm: false,
    })

    await waitFor(() => expect(markSpy).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: mailKeys.tree() }))
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: mailKeys.emailLists() })
  })
})
