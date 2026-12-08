import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { MailEnhancementsPane } from './mail-enhancements-pane'

describe('mail enhancement settings', () => {
  it('lets desktop users opt in to background inbox downloads', async () => {
    const client = { ...testClient(), onInboxBodiesCached: () => () => undefined }
    const { unmount } = render(<MailEnhancementsPane client={client} />)
    const name = '提前下载近期收件箱邮件'
    const toggle = screen.getByRole('switch', { name })
    await waitFor(() => expect(toggle).toBeEnabled())
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, prefetchInboxBodies: true },
    })
    unmount()
    render(<MailEnhancementsPane client={client} />)
    await waitFor(() => expect(screen.getByRole('switch', { name })).toBeChecked())
  })

  it('saves each swipe direction independently and restores it when settings reopen', async () => {
    const client = testClient()
    const { unmount } = render(<MailEnhancementsPane client={client} />)
    const left = screen.getByRole('combobox', { name: '左滑' })
    await waitFor(() => expect(left).toBeEnabled())
    await userEvent.click(left)
    await userEvent.click(await screen.findByRole('option', { name: 'AI 翻译' }))
    await waitFor(() => expect(left).toHaveTextContent('AI 翻译'))
    unmount()
    render(<MailEnhancementsPane client={client} />)
    await waitFor(() => expect(screen.getByRole('combobox', { name: '左滑' })).toHaveTextContent('AI 翻译'))
    expect(screen.getByRole('combobox', { name: '右滑' })).toHaveTextContent('切换已读 / 未读')
  })

  it('opts into automatic copying independently of notifications and cleanup', async () => {
    const client = testClient()
    const initial = await client.getSettings()
    await client.updateSettings({ notifications: { ...initial.settings.notifications, enabled: false, showPreview: false } })
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '收到验证码后自动复制' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).toBeChecked())
    const settings = (await client.getSettings()).settings
    expect(settings.mail.autoCopyVerificationCodes).toBe(true)
    expect(settings.mail.trashVerificationMailAfterCopy).toBe(false)
    expect(settings.notifications.enabled).toBe(false)
    expect(settings.notifications.showPreview).toBe(false)
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
  })

  it('keeps automatic copying off when saving fails', async () => {
    const client = testClient()
    client.updateSettings.mockRejectedValueOnce(new Error('save failed'))
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '收到验证码后自动复制' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    await userEvent.click(toggle)
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(toggle).not.toBeChecked()
    expect((await client.getSettings()).settings.mail.autoCopyVerificationCodes).toBe(false)
  })

  it('defaults verification cleanup off and saves it independently of notifications', async () => {
    const client = testClient()
    const initial = await client.getSettings()
    await client.updateSettings({ notifications: { ...initial.settings.notifications, enabled: false } })
    client.updateSettings.mockClear()
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '复制验证码后移到已删除' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).not.toBeChecked()
    expect(screen.getByText(/不会永久删除/)).toBeInTheDocument()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, trashVerificationMailAfterCopy: true } })
    expect((await client.getSettings()).settings.notifications.enabled).toBe(false)
  })

  it('keeps verification cleanup off when saving fails', async () => {
    const client = testClient()
    client.updateSettings.mockRejectedValueOnce(new Error('save failed'))
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '复制验证码后移到已删除' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    await userEvent.click(toggle)
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(toggle).not.toBeChecked()
    expect((await client.getSettings()).settings.mail.trashVerificationMailAfterCopy).toBe(false)
  })

  it('defaults auto-mark-as-read on and persists turning it off across reopens', async () => {
    const client = testClient()
    const { unmount } = render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '打开邮件时自动标为已读' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, autoMarkAsRead: false } })
    unmount()
    render(<MailEnhancementsPane client={client} />)
    await waitFor(() => expect(screen.getByRole('switch', { name: '打开邮件时自动标为已读' })).not.toBeChecked())
  })

  it('keeps auto-mark-as-read on when saving fails', async () => {
    const client = testClient()
    client.updateSettings.mockRejectedValueOnce(new Error('save failed'))
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '打开邮件时自动标为已读' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    await userEvent.click(toggle)
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(toggle).toBeChecked()
    expect((await client.getSettings()).settings.mail.autoMarkAsRead).toBe(true)
  })

  it('defaults mark-read-on-archive-or-delete off and persists turning it on across reopens', async () => {
    const client = testClient()
    const { unmount } = render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '归档或删除时自动标为已读' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, markReadOnArchiveOrDelete: true } })
    unmount()
    render(<MailEnhancementsPane client={client} />)
    await waitFor(() => expect(screen.getByRole('switch', { name: '归档或删除时自动标为已读' })).toBeChecked())
  })

  it('keeps mark-read-on-archive-or-delete off when saving fails', async () => {
    const client = testClient()
    client.updateSettings.mockRejectedValueOnce(new Error('save failed'))
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '归档或删除时自动标为已读' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    await userEvent.click(toggle)
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(toggle).not.toBeChecked()
    expect((await client.getSettings()).settings.mail.markReadOnArchiveOrDelete).toBe(false)
  })

  it('defaults focusedInbox on and unreadCountsMainListOnly off and persists changes', async () => {
    const client = testClient()
    render(<MailEnhancementsPane client={client} />)
    const focused = await screen.findByRole('switch', { name: '启用聚焦收件箱' })
    const mainOnly = screen.getByRole('switch', { name: '未读计数仅统计主列表' })
    await waitFor(() => expect(focused).not.toBeDisabled())
    expect(focused).toBeChecked()
    expect(mainOnly).not.toBeChecked()

    await userEvent.click(focused)
    await waitFor(() => expect(focused).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, focusedInbox: false } })

    await userEvent.click(mainOnly)
    await waitFor(() => expect(mainOnly).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, focusedInbox: false, unreadCountsMainListOnly: true },
    })
  })

})
