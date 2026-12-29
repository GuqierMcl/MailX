import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { withTitleBar } from '@/test/title-bar'
import { emailQuery } from './format'
import { loadMailTree } from './mail-tree'
import { Workbench } from './workbench'

async function renderWorkbench(client = createMockClient()) {
  render(withTitleBar(<Workbench client={client} />))
  await screen.findByRole('list', { name: '邮件列表' })
  return client
}

async function openPalette() {
  await userEvent.click(screen.getByRole('button', { name: '搜索邮件' }))
  const input = await screen.findByRole('combobox')
  return { input, palette: screen.getByRole('dialog') }
}

describe('global cross-folder mail search', () => {
  it('finds messages in custom folders, sent, server archive and local folders from Inbox while excluding Junk and Trash', async () => {
    const client = createMockClient()
    const localFolder = await client.createLocalFolder('离线资料')
    const inboxPage = await client.listEmails(emailQuery({
      folderRole: 'inbox', text: '停水通知', limit: 10, archive: 'include', snooze: 'include',
    }))
    const localSavedTarget = inboxPage.items[0]!
    await client.saveEmailsToLocal([localSavedTarget.id], localFolder.id, false)

    // Move an inbox message to Trash so Trash exclusion is exercised too.
    const bookClubPage = await client.listEmails(emailQuery({
      folderRole: 'inbox', text: '十一月书单投票', limit: 10, archive: 'include', snooze: 'include',
    }))
    const trashTarget = bookClubPage.items[0]!
    const trashFolder = (await client.listFolders(trashTarget.accountId)).find((f) => f.role === 'trash')!
    await client.moveEmails([trashTarget.id], trashFolder.id)

    await renderWorkbench(client)

    // Searching in Inbox does not find a message filed in a custom folder ("clients/east").
    const { input, palette } = await openPalette()
    await userEvent.type(input, '合同续签')
    expect(within(palette).getByRole('option', { name: '在 收件箱 中搜索「合同续签」' })).toBeInTheDocument()
    const allOption = within(palette).getByRole('option', { name: '在 全部邮件 中搜索「合同续签」' })
    expect(allOption).toBeInTheDocument()
    await userEvent.click(allOption)

    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(await screen.findByRole('heading', { level: 1, name: '全部邮件' })).toBeInTheDocument()
    const list = await screen.findByRole('list', { name: '邮件列表' })
    expect(list).toHaveTextContent('合同续签的几点意见')
    const trigger = screen.getByRole('button', { name: '搜索邮件' })
    expect(trigger).toHaveTextContent('全部邮件')
    expect(trigger).toHaveTextContent('合同续签')

    // Clearing search returns smoothly to the underlying Inbox heading.
    await userEvent.click(screen.getByRole('button', { name: '清除搜索' }))
    expect(await screen.findByRole('heading', { level: 1, name: '收件箱' })).toBeInTheDocument()

    // Toggle the scope pill to 全部邮件 to verify Sent, Server Archive, Local Folders, and Junk/Trash exclusion.
    const second = await openPalette()
    const scopeGroup = within(second.palette).getByRole('group', { name: '搜索范围' })
    await userEvent.click(within(scopeGroup).getByRole('button', { name: '全部邮件' }))
    expect(within(scopeGroup).getByRole('button', { name: '全部邮件' })).toHaveAttribute('aria-pressed', 'true')

    // Server archive message.
    await userEvent.type(second.input, '年度体检')
    expect(await within(second.palette).findByRole('option', { name: /年度体检预约通知/ })).toBeInTheDocument()

    // Sent message (including local-only sent copy).
    await userEvent.clear(second.input)
    await userEvent.type(second.input, '周五评审')
    const sentPreview = await within(second.palette).findByRole('option', { name: /周五评审安排/ })
    expect(sentPreview).toHaveTextContent('已发送')

    // Local folder copy shows the local folder badge alongside the inbox copy.
    await userEvent.clear(second.input)
    await userEvent.type(second.input, '停水')
    await waitFor(() => {
      const options = within(second.palette).getAllByRole('option', { name: /停水通知/ })
      expect(options.some((node) => node.textContent?.includes('离线资料'))).toBe(true)
    })

    // Junk message is excluded from All mail.
    await userEvent.clear(second.input)
    await userEvent.type(second.input, 'iPhone')
    expect(await within(second.palette).findByText('没有匹配的邮件、邮箱或命令')).toBeInTheDocument()

    // Trash message is excluded from All mail.
    await userEvent.clear(second.input)
    await userEvent.type(second.input, '十一月书单投票')
    expect(await within(second.palette).findByText('没有匹配的邮件、邮箱或命令')).toBeInTheDocument()
  })

  it('switches live preview when arrowing onto the alternate scope option and keeps preview items stable on further ArrowDown', async () => {
    await renderWorkbench()
    const { input, palette } = await openPalette()

    // "合同续签" only exists in a custom folder, not in Inbox.
    await userEvent.type(input, '合同续签')
    expect(await within(palette).findByText('没有匹配的邮件、邮箱或命令')).toBeInTheDocument()

    // ArrowDown highlights "在 全部邮件 中搜索「合同续签」" and switches live preview to All mail.
    await userEvent.keyboard('{ArrowDown}')
    expect(within(palette).getByRole('option', { selected: true })).toHaveAccessibleName('在 全部邮件 中搜索「合同续签」')
    const previewRow = await within(palette).findByRole('option', { name: /合同续签的几点意见/ })
    expect(previewRow).toBeInTheDocument()
    expect(previewRow).toHaveTextContent('华东')

    // Pressing ArrowDown once more moves onto the previewed email without snapping back to Inbox.
    await userEvent.keyboard('{ArrowDown}')
    expect(within(palette).getByRole('option', { selected: true })).toHaveAccessibleName(/合同续签的几点意见/)
    await userEvent.keyboard('{Enter}')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(await screen.findByRole('heading', { level: 2, name: '合同续签的几点意见' })).toBeInTheDocument()
    expect(screen.getByRole('heading', { level: 1, name: '全部邮件' })).toBeInTheDocument()
  })

  it('remembers preferred scope across palette reopens while keeping Junk/Trash defaulted to current folder and hiding Empty Trash in global search', async () => {
    const client = createMockClient()
    const { accounts, folders } = await loadMailTree(client)
    const personal = accounts.find((account) => account.displayName === '个人邮箱')!
    const personalTrash = folders.find((f) => f.accountId === personal.id && f.role === 'trash')!
    const trashEmail = (await client.listEmails(emailQuery({
      accountIds: [personalTrash.accountId], folderRole: 'inbox', text: '十一月书单投票', limit: 10, archive: 'include', snooze: 'include',
    }))).items[0]!
    await client.moveEmails([trashEmail.id], personalTrash.id)

    await renderWorkbench(client)

    // Save "全部邮件" as preferred scope via the scope toggle pill.
    const first = await openPalette()
    const group = within(first.palette).getByRole('group', { name: '搜索范围' })
    await userEvent.click(within(group).getByRole('button', { name: '全部邮件' }))
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())

    // Title-bar inactive placeholder reflects the remembered scope in Inbox.
    expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('在 全部邮件 中搜索')

    // Reopening the palette in Inbox defaults to All mail.
    const reopened = await openPalette()
    const reopenedGroup = within(reopened.palette).getByRole('group', { name: '搜索范围' })
    expect(within(reopenedGroup).getByRole('button', { name: '全部邮件' })).toHaveAttribute('aria-pressed', 'true')

    // Jump to the account's Trash folder.
    await userEvent.type(reopened.input, '个人邮箱 已删除')
    await userEvent.click(await within(reopened.palette).findByRole('option', { name: '个人邮箱 · 已删除' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    expect(await screen.findByRole('heading', { level: 1, name: '已删除' })).toBeInTheDocument()

    // Inside Trash, Empty Trash is shown, and search defaults to Trash even though All mail is saved as preference.
    expect(screen.getByRole('button', { name: '清空废纸篓' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('在 个人邮箱 · 已删除 中搜索')
    const inTrash = await openPalette()
    const trashGroup = within(inTrash.palette).getByRole('group', { name: '搜索范围' })
    expect(within(trashGroup).getByRole('button', { name: '个人邮箱 · 已删除' })).toHaveAttribute('aria-pressed', 'true')

    // Applying a search in All mail while standing on Trash hides the Empty Trash button.
    await userEvent.type(inTrash.input, '合同续签')
    await userEvent.click(within(inTrash.palette).getByRole('option', { name: '在 全部邮件 中搜索「合同续签」' }))
    expect(await screen.findByRole('heading', { level: 1, name: '全部邮件' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '清空废纸篓' })).not.toBeInTheDocument()
  })

  it('supports keyboard Enter on the scope toggle pill without submitting the active command item', async () => {
    await renderWorkbench()
    const { palette } = await openPalette()
    const scopeGroup = within(palette).getByRole('group', { name: '搜索范围' })
    const allButton = within(scopeGroup).getByRole('button', { name: '全部邮件' })
    allButton.focus()
    await userEvent.keyboard('{Enter}')
    // Dialog remains open and scope switches to All mail.
    expect(screen.getByRole('dialog')).toBeInTheDocument()
    expect(allButton).toHaveAttribute('aria-pressed', 'true')
  })

  it('allows opening a sender contact view from a Global Search result and shows scope switch for date-only searches', async () => {
    await renderWorkbench()
    const { palette } = await openPalette()

    // Apply a date-only search ("最近 7 天") in Inbox: non-empty list still offers one-click expansion to All mail.
    await userEvent.click(within(palette).getByRole('option', { name: '最近 7 天' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
    await userEvent.click(await screen.findByRole('button', { name: '在全部邮件中搜索' }))
    expect(await screen.findByRole('heading', { level: 1, name: '全部邮件' })).toBeInTheDocument()

    // Right-click a custom-folder result ("旅行", hoursAgo: 2) in All mail and open its sender's contact view.
    const list = await screen.findByRole('list', { name: '邮件列表' })
    const row = within(list).getByRole('button', { name: /中国国际航空/ })
    await userEvent.pointer({ keys: '[MouseRight]', target: row })
    await userEvent.click(await screen.findByRole('menuitem', { name: '查看此联系人的邮件' }))
    expect(await screen.findByRole('heading', { level: 1, name: '中国国际航空' })).toBeInTheDocument()
  })

  it('offers one-click scope expansion from empty results and scope narrowing from the search hint bar', async () => {
    await renderWorkbench()
    const { input } = await openPalette()
    await userEvent.type(input, '合同续签{Enter}')

    // Inbox has no matches; the empty state offers one-click expansion to All mail.
    expect(await screen.findByText('没有匹配的邮件')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '在全部邮件中搜索' }))

    expect(await screen.findByRole('heading', { level: 1, name: '全部邮件' })).toBeInTheDocument()
    const list = await screen.findByRole('list', { name: '邮件列表' })
    expect(list).toHaveTextContent('合同续签的几点意见')

    // The search hint bar offers narrowing back to Inbox.
    await userEvent.click(screen.getByRole('button', { name: '仅在 收件箱 中搜索' }))
    expect(await screen.findByRole('heading', { level: 1, name: '收件箱' })).toBeInTheDocument()
    expect(await screen.findByText('没有匹配的邮件')).toBeInTheDocument()

    // Switching to another sidebar view while an All mail search is active narrows to that view while preserving the query.
    await userEvent.click(screen.getByRole('button', { name: '在全部邮件中搜索' }))
    expect(await screen.findByRole('heading', { level: 1, name: '全部邮件' })).toBeInTheDocument()
    const nav = screen.getByRole('navigation', { name: '邮箱导航' })
    await userEvent.click(within(nav).getByRole('button', { name: '已发送' }))
    expect(await screen.findByRole('heading', { level: 1, name: '已发送' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '搜索邮件' })).toHaveTextContent('合同续签')
    expect(screen.getByRole('button', { name: '搜索邮件' })).not.toHaveTextContent('全部邮件')
  })

  it('does not keep stale non-clickable rows during search changes and opens a search result on the first click after Enter', async () => {
    const client = createMockClient()
    const baseSettings = await client.getSettings()
    await client.updateSettings({ mail: { ...baseSettings.settings.mail, inboxView: 'simple' } })
    const listEmails = client.listEmails.bind(client)
    let release!: () => void
    const gate = new Promise<void>((resolve) => { release = resolve })
    vi.spyOn(client, 'listEmails').mockImplementation(async (query) => {
      if (query.text === '路线图' && query.limit !== 8) await gate
      return listEmails(query)
    })

    try {
      await renderWorkbench(client)
      // Open a different email first so the reading pane has existing content.
      const initialList = screen.getByRole('list', { name: '邮件列表' })
      await userEvent.click(within(initialList).getByText('停水通知'))
      expect(await screen.findByRole('heading', { level: 2, name: /停水通知/ })).toBeInTheDocument()

      // Open the search palette and confirm its overlay disables pointer events while closing.
      const { input } = await openPalette()
      const overlay = document.querySelector('[data-slot="dialog-overlay"]')
      expect(overlay).toHaveClass('data-closed:pointer-events-none')

      // Apply the search with Enter while the list query is still in flight.
      await userEvent.type(input, '路线图{Enter}')
      await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())
      // Previous non-search rows must not remain on screen as stale pointer-events-none placeholders.
      await waitFor(() => expect(screen.queryByRole('list', { name: '邮件列表' })).not.toBeInTheDocument())

      // Once the search query resolves, the very first click opens the message in the reading pane.
      await act(async () => { release() })
      const searchList = await screen.findByRole('list', { name: '邮件列表' })
      expect(searchList).not.toHaveAttribute('aria-busy')
      await userEvent.click(within(searchList).getByRole('button', { name: /第三季度产品路线图评审/ }))
      expect(await screen.findByRole('heading', { level: 2, name: '第三季度产品路线图评审' })).toBeInTheDocument()
    } finally {
      await act(async () => { release() })
    }
  })
})
