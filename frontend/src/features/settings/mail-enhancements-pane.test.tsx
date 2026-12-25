import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { MailEnhancementsPane } from './mail-enhancements-pane'

describe('mail enhancement settings', () => {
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

  it('defaults marking verification mail read off and saves it independently of notifications and cleanup', async () => {
    const client = testClient()
    const initial = await client.getSettings()
    await client.updateSettings({ notifications: { ...initial.settings.notifications, enabled: false } })
    client.updateSettings.mockClear()
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '复制验证码后标为已读' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, markVerificationMailReadAfterCopy: true } })
    const saved = (await client.getSettings()).settings
    expect(saved.mail.markVerificationMailReadAfterCopy).toBe(true)
    expect(saved.mail.trashVerificationMailAfterCopy).toBe(false)
    expect(saved.notifications.enabled).toBe(false)
  })

  it('keeps marking verification mail read off when saving fails', async () => {
    const client = testClient()
    client.updateSettings.mockRejectedValueOnce(new Error('save failed'))
    render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '复制验证码后标为已读' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    await userEvent.click(toggle)
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    expect(toggle).not.toBeChecked()
    expect((await client.getSettings()).settings.mail.markVerificationMailReadAfterCopy).toBe(false)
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

  it('defaults the bottom quick reply bar on and persists turning it off', async () => {
    const client = testClient()
    const { unmount } = render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '在邮件卡片底部显示「回复 / 全部回复 / 转发」' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, quickReplyBar: false } })
    unmount()
    render(<MailEnhancementsPane client={client} />)
    await waitFor(() => expect(screen.getByRole('switch', { name: '在邮件卡片底部显示「回复 / 全部回复 / 转发」' })).not.toBeChecked())
  })

  it('defaults action items detection on and persists turning it off', async () => {
    const client = testClient()
    const { unmount } = render(<MailEnhancementsPane client={client} />)
    const toggle = await screen.findByRole('switch', { name: '在邮件正文中高亮日期和待办' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ mail: { ...DEFAULT_MAIL_SETTINGS, detectActionItems: false } })
    unmount()
    render(<MailEnhancementsPane client={client} />)
    await waitFor(() => expect(screen.getByRole('switch', { name: '在邮件正文中高亮日期和待办' })).not.toBeChecked())
  })
})
