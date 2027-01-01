import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { expandAccount } from '@/test/sidebar'
import { searchFor } from '@/test/search'
import { withTitleBar } from '@/test/title-bar'
import { LifecycleProvider } from '@/features/lifecycle/lifecycle-provider'
import { createPreviewLifecycleClient } from '@/features/lifecycle/lifecycle-client'
import { emailQuery } from './format'
import { Workbench } from './workbench'
import { invokeAppMenuCommand } from '@/features/app-menu/commands'

async function renderWorkbench() {
  render(withTitleBar(<Workbench client={createMockClient()} />))
  const list = await screen.findByRole('list', { name: '邮件列表' })
  return { list }
}

describe('workbench', () => {
  it('handles desktop menu forwarding after readiness and blocks it while a modal is open', async () => {
    const client = createMockClient()
    const lifecycle = createPreviewLifecycleClient('macos', client)
    const subscribe = vi.spyOn(lifecycle, 'onDesktopAction')
    const setReady = vi.spyOn(lifecycle, 'setDesktopReady')
    render(<LifecycleProvider client={lifecycle}>{withTitleBar(<Workbench client={client} />)}</LifecycleProvider>)
    await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(setReady).toHaveBeenCalledWith(true))
    const dispatch = subscribe.mock.calls[0][0]

    act(() => dispatch('settings'))
    const settings = await screen.findByRole('dialog', { name: '设置' })
    act(() => dispatch({ menuCommand: 'accounts' }))
    expect(settings).toBeInTheDocument()
    expect(screen.queryByRole('dialog', { name: '邮箱账号', hidden: true })).not.toBeInTheDocument()

    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(settings).not.toBeInTheDocument())
    act(() => dispatch({ menuCommand: 'accounts' }))
    expect(await screen.findByRole('dialog', { name: '邮箱账号' })).toBeInTheDocument()
  })

  it('dispatches message commands to picked mail and disables commands with no target', async () => {
    const client = createMockClient()
    const setFlags = vi.spyOn(client, 'setFlags')
    render(withTitleBar(<Workbench client={client} />))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    expect(invokeAppMenuCommand('reply')).toBe(false)
    expect(invokeAppMenuCommand('delete')).toBe(false)

    await userEvent.click(screen.getByRole('button', { name: '选择' }))
    expect(invokeAppMenuCommand('toggleStar')).toBe(false)
    const row = within(list).getAllByRole('listitem')[0]
    await userEvent.click(row)
    expect(invokeAppMenuCommand('reply')).toBe(false)
    await act(async () => { expect(invokeAppMenuCommand('toggleStar')).toBe(true) })
    expect(setFlags).toHaveBeenCalledWith([expect.any(String)], 'starred', expect.any(Boolean))
  })

  it('refreshes every account from beside the sidebar toggle, including with the sidebar folded', async () => {
    const accounts = [exampleAccount(), exampleAccount({ id: 'account-b', mailboxSourceId: 'source-b' })]
    const client = testClient(accounts)
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('navigation', { name: '邮箱导航' })
    const toggle = screen.getByRole('button', { name: '收起侧边栏' })
    const picker = await screen.findByRole('button', { name: '切换邮箱分组，当前为全部账号' })
    const refresh = screen.getByRole('button', { name: '立即同步全部账号' })
    expect(within(toggle.parentElement!).getAllByRole('button')).toEqual([toggle, picker, refresh])

    await userEvent.click(toggle)
    expect(screen.getByRole('button', { name: '展开侧边栏' })).toBeInTheDocument()
    await userEvent.click(refresh)
    await userEvent.click(refresh)
    await waitFor(() => expect(client.refreshSync.mock.calls).toEqual(accounts.map((account) => [account.id])))
    expect(refresh).toHaveAccessibleName('正在同步全部账号')
    expect(refresh).toHaveAttribute('aria-disabled', 'true')
  })

  it('uses the saved sidebar order while a new draft still resolves its original default account', async () => {
    const opened: string[] = []
    const client = createMockClient({ onOpenComposer: (draft) => { opened.push(draft.accountId) } })
    const accounts = await client.listAccounts()
    const reverse = [...accounts].reverse()
    await client.updateSettings({ layout: { accountOrder: reverse.map((account) => account.id) } })
    render(withTitleBar(<Workbench client={client} />))
    const sidebar = within(await screen.findByRole('navigation', { name: '邮箱导航' }))
    await sidebar.findByRole('button', { name: accounts[0].displayName })
    const accountButtons = sidebar.getAllByRole('button').filter((button) => accounts.some((account) => button.title === account.emailAddress))
    expect(accountButtons.map((button) => button.title)).toEqual(reverse.map((account) => account.emailAddress))
    await userEvent.click(sidebar.getByRole('button', { name: '写邮件' }))
    await waitFor(() => expect(opened).toEqual([accounts[0].id]))
  })

  it('opens on the unified inbox across accounts and shows the selected message', async () => {
    const { list } = await renderWorkbench()
    expect(screen.getByRole('heading', { name: '收件箱' })).toBeInTheDocument()
    const header = screen.getByRole('heading', { name: '收件箱' }).parentElement!.parentElement!
    expect(within(header).getByText('全部账号')).toBeInTheDocument()
    const rows = within(list).getAllByRole('listitem')
    // A view that spans accounts names each message's mailbox, after the sender.
    expect(within(list).getAllByText('工作邮箱').length).toBeGreaterThan(0)
    expect(within(list).getAllByText('个人邮箱').length).toBeGreaterThan(0)
    expect(within(list).queryByText('lin.wei@example.com')).not.toBeInTheDocument()

    const roadmap = rows.find((row) => within(row).queryByText('第三季度产品路线图评审'))!
    await userEvent.click(roadmap)
    expect(roadmap).toHaveAttribute('aria-current', 'true')
    expect(await screen.findByRole('heading', { level: 2, name: '第三季度产品路线图评审' })).toBeInTheDocument()
    expect(screen.getByRole('region', { name: '附件' })).toHaveTextContent('Q3 路线图草稿.pdf')
  })

  it('uses the saved swipe actions in an account folder and the Starred list', async () => {
    const client = createMockClient()
    const { settings } = await client.getSettings()
    await client.updateSettings({ mail: { ...settings.mail, swipeLeft: 'star', swipeRight: 'none' } })
    const setFlag = vi.spyOn(client, 'setFlag')
    render(withTitleBar(<Workbench client={client} />))
    await expandAccount('个人邮箱')
    await userEvent.click(screen.getByRole('button', { name: '旅行' }))
    const subject = '您的行程单：北京 — 上海 11月2日'
    const row = (await screen.findByText(subject)).closest<HTMLElement>('[role="listitem"]')!
    expect(row).not.toHaveAttribute('data-swipe-right')
    fireEvent(window, new CustomEvent('mailx:trackpad-phase', { detail: { phase: 'begin' } }))
    fireEvent.wheel(row, { deltaX: 160, cancelable: true })
    expect(row).toHaveAttribute('data-swipe-armed')
    expect(setFlag).not.toHaveBeenCalled()
    fireEvent(window, new CustomEvent('mailx:trackpad-phase', { detail: { phase: 'end' } }))
    const id = row.getAttribute('data-swipe-id')
    await waitFor(() => expect(setFlag).toHaveBeenCalledWith(id, 'starred', true))

    await userEvent.click(screen.getByRole('button', { name: '星标' }))
    await screen.findByRole('heading', { name: '星标' })
    const starred = (await screen.findByText(subject)).closest<HTMLElement>('[role="listitem"]')!
    await waitFor(() => expect(starred).toHaveAttribute('data-swipe-left', 'mail:unstar'))
    fireEvent.wheel(starred, { deltaX: 160, cancelable: true })
    const unstar = await within(starred).findByRole('button', { name: '取消星标' })
    await waitFor(() => expect(unstar).not.toHaveAttribute('inert'))
    expect(setFlag).toHaveBeenCalledTimes(1)
    await userEvent.click(unstar)
    await waitFor(() => expect(setFlag).toHaveBeenCalledWith(id, 'starred', false))
  })

  it('keeps permanent deletion behind the Trash confirmation when swiping', async () => {
    const client = createMockClient()
    const { settings } = await client.getSettings()
    await client.updateSettings({ mail: { ...settings.mail, swipeRight: 'delete' } })
    const [message] = (await client.listEmails(emailQuery({ folderRole: 'inbox', limit: 1 }))).items
    const trash = (await client.listFolders(message.accountId)).find((folder) => folder.role === 'trash')!
    await client.moveEmails([message.id], trash.id)
    const remove = vi.spyOn(client, 'deleteEmails')
    render(withTitleBar(<Workbench client={client} />))
    await userEvent.click(await screen.findByRole('button', { name: '更多' }))
    await userEvent.click(screen.getByRole('button', { name: '已删除' }))
    await screen.findByRole('heading', { name: '已删除' })
    const row = (await screen.findByText(message.subject)).closest<HTMLElement>('[role="listitem"]')!
    expect(row).not.toHaveAttribute('data-swipe-left') // local archive is inbox-only
    fireEvent(window, new CustomEvent('mailx:trackpad-phase', { detail: { phase: 'begin' } }))
    fireEvent.wheel(row, { deltaX: -160, cancelable: true })
    fireEvent(window, new CustomEvent('mailx:trackpad-phase', { detail: { phase: 'end' } }))
    const confirmation = await screen.findByRole('alertdialog')
    expect(remove).not.toHaveBeenCalled()
    await userEvent.click(within(confirmation).getByRole('button', { name: '取消' }))
    expect(remove).not.toHaveBeenCalled()
  })

  it('narrows to one folder, filters unread and searches', async () => {
    await renderWorkbench()
    const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
    const sentRow = screen.getByRole('button', { name: '已发送' }).closest('li')!
    await userEvent.click(within(sentRow).getByRole('button', { name: '展开已发送的各账号' }))
    await userEvent.click(within(sentRow).getByRole('button', { name: '工作邮箱' }))
    expect(screen.getByRole('heading', { name: '已发送' })).toBeInTheDocument()
    await waitFor(() => expect(rows()).toHaveLength(8)) // three server copies (two replies in the mock thread), four older replies for the Now page chart, plus the mock's local-only copy

    await userEvent.click(screen.getByRole('button', { name: '收件箱' }))
    await userEvent.click(screen.getByRole('button', { name: '筛选邮件' }))
    await userEvent.click(await screen.findByRole('menuitemcheckbox', { name: '仅看未读' }))
    await waitFor(() => {
      for (const row of rows()) expect(within(row).getByLabelText('未读')).toBeInTheDocument()
    })

    await searchFor('不存在的关键词')
    expect(await screen.findByText('没有匹配的邮件')).toBeInTheDocument()
    expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument()
  })

  it('collects unread mail from both accounts, including rule folders and server archives', async () => {
    const client = createMockClient()
    const [archive] = (await client.listEmails(emailQuery({ folderRole: 'archive' }))).items
    await client.setFlag(archive.id, 'read', false)
    const [local, snoozed] = (await client.listEmails(emailQuery({ folderRole: 'inbox', unread: true }))).items
    await client.archiveEmails([local.id])
    await client.snoozeEmails([snoozed.id], new Date(Date.now() + 3600_000).toISOString())
    render(withTitleBar(<Workbench client={client} />))
    await screen.findByRole('list', { name: '邮件列表' })
    await userEvent.click(screen.getByRole('button', { name: '未读' }))
    const list = within(screen.getByRole('list', { name: '邮件列表' }))
    expect(await list.findByText('合同续签的几点意见')).toBeInTheDocument()
    expect(list.getByText(/您的行程单/)).toBeInTheDocument()
    expect(list.getByText(archive.subject)).toBeInTheDocument()
    expect(list.queryByText(/恭喜您获得/)).not.toBeInTheDocument()
    expect(list.queryByText(local.subject)).not.toBeInTheDocument()
    expect(list.queryByText(snoozed.subject)).not.toBeInTheDocument()
  })

  it.each([
    ['inbox unread filter', 'filter'],
    ['sidebar unread view', 'sidebar'],
  ] as const)('keeps mail opened from %s listed once read, until the view changes', async (_label, mode) => {
    const enter = async () => {
      if (mode === 'filter') {
        await userEvent.click(screen.getByRole('button', { name: '筛选邮件' }))
        await userEvent.click(await screen.findByRole('menuitemcheckbox', { name: '仅看未读' }))
      } else {
        await userEvent.click(screen.getByRole('button', { name: '未读' }))
      }
    }
    const client = createMockClient()
    let writtenBack: Parameters<typeof client.onFlagWriteBack>[0] | undefined
    client.onFlagWriteBack = (listener) => { writtenBack = listener; return () => undefined }
    const listEmails = vi.spyOn(client, 'listEmails')
    render(withTitleBar(<Workbench client={client} />))
    const rows = () => within(screen.getByRole('list', { name: '邮件列表' })).getAllByRole('listitem')
    await screen.findByRole('list', { name: '邮件列表' })
    await enter()
    await waitFor(() => {
      for (const row of rows()) expect(within(row).getByLabelText('未读')).toBeInTheDocument()
    })
    const unreadCount = rows().length
    const first = rows()[0]
    const messageButton = first.querySelector('[data-email-id]')!
    const messageId = messageButton.getAttribute('data-email-id')!
    await userEvent.click(first)
    await waitFor(() => expect(within(rows()[0]).queryByLabelText('未读')).not.toBeInTheDocument())

    // The write-back refetches the list; the opened message stays, now read.
    act(() => writtenBack?.({ localOnlyStars: 0 } as Parameters<NonNullable<typeof writtenBack>>[0]))
    await waitFor(() => expect(listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ unread: true, keepIds: expect.any(Array) })))
    expect(rows()).toHaveLength(unreadCount)
    expect(rows()[0].querySelector('[data-email-id]')).toHaveAttribute('data-email-id', messageId)
    expect(rows()[0]).toHaveAttribute('aria-current', 'true')

    // Leaving the view lets it go.
    await userEvent.click(mode === 'filter' ? screen.getByRole('button', { name: '清除筛选' }) : within(screen.getByRole('navigation', { name: '邮箱导航' })).getAllByRole('button', { name: '收件箱' })[0])
    await enter()
    await waitFor(() => expect(rows()).toHaveLength(unreadCount - 1))
  })

  it('opens general settings from the sidebar', async () => {
    await renderWorkbench()
    await userEvent.click(screen.getByRole('button', { name: '设置' }))
    expect(await screen.findByRole('dialog', { name: '设置' })).toBeInTheDocument()
    expect(await screen.findByRole('combobox', { name: '语言' })).toBeInTheDocument()
  })

  it('opens the account manager from the sidebar and lists accounts beside the form', async () => {
    await renderWorkbench()
    await userEvent.click(screen.getByRole('button', { name: '账号' }))
    const dialog = await screen.findByRole('dialog', { name: '邮箱账号' })
    expect(await within(dialog).findByLabelText('账号名称')).toBeInTheDocument()
    expect(within(dialog).getAllByRole('button', { name: '添加账号' }).length).toBeGreaterThan(0)
  })

  it('opens the embedded add-account flow on the method step when there are no accounts', async () => {
    render(withTitleBar(<Workbench client={testClient()} />))
    await userEvent.click(await screen.findByRole('button', { name: '开始使用' }))
    expect(screen.queryByLabelText('邮箱地址')).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('radio', { name: /IMAP\/SMTP/ }))
    await userEvent.click(screen.getByRole('button', { name: '下一步' }))
    expect(screen.getByLabelText('邮箱地址')).toHaveValue('')
  })

  it('lets users change a remembered close choice before adding an account', async () => {
    const client = testClient()
    const current = await client.getSettings()
    await client.updateSettings({ general: { ...current.settings.general, closeBehavior: 'background' } })
    const lifecycle = createPreviewLifecycleClient('macos', client)
    render(<LifecycleProvider client={lifecycle}>{withTitleBar(<Workbench client={client} />)}</LifecycleProvider>)

    await screen.findByRole('button', { name: '开始使用' })
    await userEvent.click(screen.getByRole('button', { name: '设置' }))
    const dialog = await screen.findByRole('dialog', { name: '设置' })
    const select = await within(dialog).findByRole('combobox', { name: '关闭主窗口时' })
    expect(select).toHaveTextContent('关闭窗口并继续运行')
    expect(within(dialog).getByRole('switch', { name: '在菜单栏显示 MailX' })).toBeChecked()
    await userEvent.click(select)
    await userEvent.click(await screen.findByRole('option', { name: '每次询问' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { ...current.settings.general, closeBehavior: 'ask' } }))
  })
  it('opens an unread message without re-reading the loaded list', async () => {
    const client = createMockClient()
    const listEmails = vi.spyOn(client, 'listEmails')
    const setFlag = vi.spyOn(client, 'setFlag')
    const [unread] = (await client.listEmails(emailQuery({ folderRole: 'inbox', unread: true }))).items
    expect(unread).toBeDefined()
    render(withTitleBar(<Workbench client={client} />))
    const list = await screen.findByRole('list', { name: '邮件列表' })
    await waitFor(() => expect(listEmails).toHaveBeenCalled())
    const row = within(list).getAllByRole('listitem').find((item) => within(item).queryByText(unread!.subject))
    expect(row).toBeDefined()
    const baseline = listEmails.mock.calls.length
    await userEvent.click(row!)
    await waitFor(() => expect(setFlag).toHaveBeenCalledWith(unread!.id, 'read', true))
    // Let the coalesced change window pass: the local echo must not trigger a list read.
    await new Promise((resolve) => setTimeout(resolve, 250))
    expect(listEmails.mock.calls.length).toBe(baseline)
  })
})
