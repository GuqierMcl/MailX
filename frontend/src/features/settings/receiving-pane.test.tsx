import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { DEFAULT_APPEARANCE } from '@/lib/appearance'
import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { ReceivingPane } from './receiving-pane'

const hostSupports = vi.hoisted(() => vi.fn((): boolean => true))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  supports: hostSupports,
}))

function show(client = testClient(), desktop = true) {
  hostSupports.mockImplementation(() => desktop)
  const view = render(<ReceivingPane client={client} />)
  return { client, ...view }
}

describe('receiving settings', () => {
  it('allows turning off the local star notice', async () => {
    const { client } = show()
    const toggle = await screen.findByRole('switch', { name: '星标仅保存在本机时提醒我' })
    await waitFor(() => expect(toggle).toBeEnabled())
    expect(toggle).toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, showLocalStarNotice: false } })
  })

  it('defaults inboxView to focused and unreadCountsMainListOnly off and persists changes', async () => {
    const { client } = show()
    const viewGroup = await screen.findByRole('radiogroup', { name: '默认收件箱视图' })
    const focused = within(viewGroup).getByRole('radio', { name: /聚焦列表/ })
    const simple = within(viewGroup).getByRole('radio', { name: /简洁列表/ })
    const mainOnly = screen.getByRole('switch', { name: '未读计数仅统计主列表' })
    await waitFor(() => expect(focused).not.toHaveAttribute('aria-disabled', 'true'))
    expect(focused).toBeChecked()
    expect(simple).not.toBeChecked()
    expect(mainOnly).not.toBeChecked()

    await userEvent.click(simple)
    await waitFor(() => expect(simple).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, inboxView: 'simple' } })

    await userEvent.click(mainOnly)
    await waitFor(() => expect(mainOnly).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, inboxView: 'simple', unreadCountsMainListOnly: true },
    })
  })

  it('defaults syncInterval to minute1 and persists changes', async () => {
    const { client, unmount } = show()
    const select = await screen.findByRole('combobox', { name: '检查新邮件频率' })
    await waitFor(() => expect(select).toBeEnabled())
    expect(select).toHaveTextContent('每 1 分钟')

    await userEvent.click(select)
    await userEvent.click(await screen.findByRole('option', { name: '每 30 秒' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, syncInterval: 'seconds30' },
    }))

    unmount()
    show(client)
    await waitFor(() => expect(screen.getByRole('combobox', { name: '检查新邮件频率' })).toHaveTextContent('每 30 秒'))
  })

  it('defaults offlineWindow to off, persists range changes, hints when exceeding syncWindow, and toggles the offline marker', async () => {
    const { client, unmount } = show()
    const offlineSelect = await screen.findByRole('combobox', { name: '提前下载离线邮件' })
    const offlineMarker = screen.getByRole('switch', { name: '显示离线标记' })
    await waitFor(() => expect(offlineSelect).toBeEnabled())
    expect(offlineSelect).toHaveTextContent('仅打开时加载')
    expect(offlineMarker).toBeChecked()

    await userEvent.click(offlineSelect)
    await userEvent.click(await screen.findByRole('option', { name: '最近 90 天' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, offlineWindow: 'days90' },
    }))
    expect(await screen.findByText(/仅下载各账号已同步到本机的邮件/)).toBeInTheDocument()

    await userEvent.click(offlineMarker)
    await waitFor(() => expect(offlineMarker).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, showOfflineMarker: false },
    })

    unmount()
    show(client)
    await waitFor(() => expect(screen.getByRole('combobox', { name: '提前下载离线邮件' })).toHaveTextContent('最近 90 天'))
    expect(screen.getByRole('switch', { name: '显示离线标记' })).not.toBeChecked()
  })

  it('defaults auto-mark-as-read to immediately, persists delay or never, toggles mark-read-on-archive-or-delete, and rolls back failed saves', async () => {
    const { client, unmount } = show()
    const autoRead = await screen.findByRole('combobox', { name: '打开邮件时自动标为已读' })
    const markOnMove = screen.getByRole('switch', { name: '归档或删除时自动标为已读' })
    await waitFor(() => expect(autoRead).toBeEnabled())
    expect(autoRead).toHaveTextContent('立即')
    expect(markOnMove).not.toBeChecked()

    await userEvent.click(autoRead)
    await userEvent.click(await screen.findByRole('option', { name: '2 秒后' }))
    await waitFor(() => expect(autoRead).toHaveTextContent('2 秒后'))
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, autoMarkAsRead: true, autoMarkAsReadDelaySeconds: 2 },
    })

    await userEvent.click(autoRead)
    await userEvent.click(await screen.findByRole('option', { name: '从不（手动标记）' }))
    await waitFor(() => expect(autoRead).toHaveTextContent('从不（手动标记）'))
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, autoMarkAsRead: false, autoMarkAsReadDelaySeconds: 2 },
    })

    await userEvent.click(markOnMove)
    await waitFor(() => expect(markOnMove).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, autoMarkAsRead: false, autoMarkAsReadDelaySeconds: 2, markReadOnArchiveOrDelete: true },
    })

    client.updateSettings.mockRejectedValueOnce(new Error('save failed'))
    await userEvent.click(autoRead)
    await userEvent.click(await screen.findByRole('option', { name: '3 秒后' }))
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(autoRead).toHaveTextContent('从不（手动标记）')

    unmount()
    show(client)
    await waitFor(() => expect(screen.getByRole('combobox', { name: '打开邮件时自动标为已读' })).toHaveTextContent('从不（手动标记）'))
    expect(screen.getByRole('switch', { name: '归档或删除时自动标为已读' })).toBeChecked()
  })

  it('saves conversation order and attachment display mode with live preview', async () => {
    const { client } = show()
    const orderGroup = await screen.findByRole('radiogroup', { name: '对话内的邮件顺序' })
    await waitFor(() => expect(within(orderGroup).getByRole('radio', { name: '最新在下' })).toBeChecked())
    await userEvent.click(within(orderGroup).getByRole('radio', { name: '最新在上' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst' },
    }))

    const expandGroup = screen.getByRole('radiogroup', { name: '默认展开邮件' })
    expect(within(expandGroup).getByRole('radio', { name: '全部邮件' })).toBeChecked()
    await userEvent.click(within(expandGroup).getByRole('radio', { name: '未读与最新' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst', threadExpand: 'unreadAndLatest' },
    }))

    const collapseSwitch = screen.getByRole('switch', { name: '折叠长对话的中间邮件' })
    expect(collapseSwitch).toBeChecked()
    await userEvent.click(collapseSwitch)
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst', threadExpand: 'unreadAndLatest', collapseLongThreads: false },
    }))

    const foldQuotesGroup = screen.getByRole('radiogroup', { name: '折叠回复中引用的原文' })
    expect(within(foldQuotesGroup).getByRole('radio', { name: '始终折叠' })).toBeChecked()
    await userEvent.click(within(foldQuotesGroup).getByRole('radio', { name: '仅对话视图' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst', threadExpand: 'unreadAndLatest', collapseLongThreads: false, foldQuotedReplies: 'conversationOnly' },
    }))
    await userEvent.click(within(foldQuotesGroup).getByRole('radio', { name: '从不折叠' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst', threadExpand: 'unreadAndLatest', collapseLongThreads: false, foldQuotedReplies: 'never' },
    }))

    // Turning conversation view off disables the long-thread middle-folding switch,
    // while the quote-folding mode control stays enabled.
    const modeGroup = screen.getByRole('radiogroup', { name: '对话视图' })
    await userEvent.click(within(modeGroup).getByRole('radio', { name: '关闭' }))
    await waitFor(() => expect(collapseSwitch).toHaveAttribute('aria-disabled', 'true'))
    expect(within(foldQuotesGroup).getByRole('radio', { name: '始终折叠' })).not.toBeDisabled()
    await userEvent.click(within(modeGroup).getByRole('radio', { name: '列表和阅读区' }))
    await waitFor(() => expect(collapseSwitch).not.toHaveAttribute('aria-disabled', 'true'))

    const posGroup = screen.getByRole('radiogroup', { name: '附件位置' })
    expect(within(posGroup).getByRole('radio', { name: '正文下方' })).toBeChecked()
    await userEvent.click(within(posGroup).getByRole('radio', { name: '正文上方' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst', threadExpand: 'unreadAndLatest', collapseLongThreads: false, foldQuotedReplies: 'never', attachmentPosition: 'top' },
    }))

    const attachGroup = screen.getByRole('radiogroup', { name: '附件显示方式' })
    expect(within(attachGroup).getByRole('radio', { name: '完整列表' })).toBeChecked()
    await userEvent.click(within(attachGroup).getByRole('radio', { name: '紧凑' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst', threadExpand: 'unreadAndLatest', collapseLongThreads: false, foldQuotedReplies: 'never', attachmentPosition: 'top', attachmentDisplay: 'compact' },
    }))
    expect(screen.getByRole('button', { name: '查看全部' })).toBeInTheDocument()
  })

  it('picks, toggles per-file prompting, and clears the default attachment download folder', async () => {
    const { client } = show()
    const askSwitch = await screen.findByRole('switch', { name: '每次下载前询问保存位置' })
    const chooseButton = screen.getByRole('button', { name: '选择文件夹…' })
    await waitFor(() => expect(chooseButton).not.toBeDisabled())
    expect(screen.getByText('未设置，下载附件时每次询问保存位置。')).toBeInTheDocument()
    expect(askSwitch).toBeChecked()
    expect(askSwitch).toHaveAttribute('aria-disabled', 'true')
    expect(screen.queryByRole('button', { name: '清除' })).not.toBeInTheDocument()

    await userEvent.click(chooseButton)
    expect(client.pickDownloadDirectory).toHaveBeenCalledOnce()
    expect(await screen.findByText('/Users/test/Downloads')).toBeInTheDocument()
    await waitFor(() => expect(askSwitch).not.toBeChecked())
    expect(askSwitch).not.toHaveAttribute('aria-disabled', 'true')

    await userEvent.click(askSwitch)
    await waitFor(() => expect(askSwitch).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      general: expect.objectContaining({
        downloadDirectory: '/Users/test/Downloads',
        askDownloadLocation: true,
      }),
    })

    await userEvent.click(screen.getByRole('button', { name: '清除' }))
    expect(client.clearDownloadDirectory).toHaveBeenCalledOnce()
    expect(await screen.findByText('未设置，下载附件时每次询问保存位置。')).toBeInTheDocument()
    await waitFor(() => expect(askSwitch).toHaveAttribute('aria-disabled', 'true'))
    expect(askSwitch).toBeChecked()
  })

  it('hides the desktop download folder controls on a browser host while keeping attachment display', async () => {
    show(testClient(), false)
    await screen.findByRole('radiogroup', { name: '附件显示方式' })
    expect(screen.queryByRole('button', { name: '选择文件夹…' })).not.toBeInTheDocument()
    expect(screen.queryByRole('switch', { name: '每次下载前询问保存位置' })).not.toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '提前下载离线邮件' })).toBeInTheDocument()
  })

  it('shows a centered load error with retry when settings fail to load', async () => {
    const client = testClient()
    client.getSettings.mockRejectedValueOnce(new Error('disk offline'))
    show(client)
    expect(await screen.findByText('无法读取设置')).toBeInTheDocument()
    expect(screen.queryByRole('radiogroup', { name: '默认收件箱视图' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    const viewGroup = await screen.findByRole('radiogroup', { name: '默认收件箱视图' })
    expect(within(viewGroup).getByRole('radio', { name: /聚焦列表/ })).toBeChecked()
  })

  it('persists conversationMode, subjectChangeThreading, and conversationDeleteSent and disables sub-options when conversation view is off', async () => {
    const { client } = show()
    const modeGroup = await screen.findByRole('radiogroup', { name: '对话视图' })
    const subjectGroup = screen.getByRole('radiogroup', { name: '修改主题时' })
    const deleteSentGroup = screen.getByRole('radiogroup', { name: '删除含已发送的对话时' })
    const orderGroup = screen.getByRole('radiogroup', { name: '对话内的邮件顺序' })
    const expandGroup = screen.getByRole('radiogroup', { name: '默认展开邮件' })

    await waitFor(() => expect(within(modeGroup).getByRole('radio', { name: '列表和阅读区' })).toBeChecked())
    expect(within(subjectGroup).getByRole('radio', { name: '保持同一对话' })).toBeChecked()
    expect(within(deleteSentGroup).getByRole('radio', { name: '每次询问' })).toBeChecked()

    await userEvent.click(within(modeGroup).getByRole('radio', { name: '仅阅读区' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, conversationMode: 'readerOnly' },
    }))

    await userEvent.click(within(subjectGroup).getByRole('radio', { name: '拆分为新对话' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, subjectChangeThreading: 'split' },
    }))

    await userEvent.click(within(deleteSentGroup).getByRole('radio', { name: '一并删除' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, subjectChangeThreading: 'split', conversationDeleteSent: 'includeSent' },
    }))

    await userEvent.click(within(modeGroup).getByRole('radio', { name: '关闭' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, conversationMode: 'off' },
    }))
    expect(within(subjectGroup).getByRole('radio', { name: '拆分为新对话' })).toHaveAttribute('aria-disabled', 'true')
    expect(within(deleteSentGroup).getByRole('radio', { name: '一并删除' })).toHaveAttribute('aria-disabled', 'true')
    expect(within(orderGroup).getByRole('radio', { name: '最新在下' })).toHaveAttribute('aria-disabled', 'true')
    expect(within(expandGroup).getByRole('radio', { name: '全部邮件' })).toHaveAttribute('aria-disabled', 'true')
  })
})
