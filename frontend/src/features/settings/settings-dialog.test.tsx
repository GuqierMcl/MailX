import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import * as host from '@/lib/host'
import { DEFAULT_APPEARANCE } from '@/lib/appearance'
import { MailxClientError, type MailxClient } from '@/lib/mailx-client'
import { SettingsDialog, type SettingsTarget } from './settings-dialog'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { DEFAULT_NOW } from '@/features/now/modules/defaults'
import { DEFAULT_LAYOUT } from '@/features/shell/layout-defaults'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { WebSessionContext, type WebSession } from '@/features/web-auth/web-instance-security-context'
import { i18n } from '@/i18n'

function renderDialog(client = testClient(), target: SettingsTarget = { section: 'appearance' }) {
  const onClose = vi.fn()
  render(<SettingsDialog client={client} target={target} onClose={onClose} />)
  return { client, onClose, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

afterEach(() => {
  localStorage.clear()
  document.documentElement.classList.remove('dark')
  void i18n.changeLanguage('zh-CN')
})

describe('settings dialog', () => {
  it('offers all remote image policies on the security page and saves only that section', async () => {
    const { client, dialog } = renderDialog(testClient(), { section: 'security' })
    const select = await within(dialog).findByRole('combobox', { name: '邮件里的网络图片' })
    expect(select).toHaveTextContent('每次询问')
    await userEvent.click(select)
    expect(await screen.findByRole('option', { name: '自动加载' })).toBeInTheDocument()
    await userEvent.click(await screen.findByRole('option', { name: '永不加载' }))
    await waitFor(() => expect(select).toHaveTextContent('永不加载'))
    expect(client.updateSettings).toHaveBeenCalledWith({ security: { remoteImages: 'never', senderAvatars: true, trustedImageSenders: [], trustedImageDomains: [] } })
  })

  it('shows what the assistant may do and the custom instructions on the AI page', async () => {
    const client = testClient()
    client.aiState.mockResolvedValue({ connections: [], defaultModel: null, translationModel: null, route: { kind: 'direct' }, proxyPasswordSet: false })
    const { dialog } = renderDialog(client, { section: 'ai' })
    for (const name of ['整理邮件', 'AI 创建的草稿', '发送邮件']) expect(await within(dialog).findByRole('combobox', { name })).toBeInTheDocument()
    expect(within(dialog).getByRole('textbox', { name: '自定义指令' })).toBeInTheDocument()
  })

  it('enables sender avatar lookups by default and lets the user turn them off', async () => {
    const { client } = renderDialog(testClient(), { section: 'security' })
    const toggle = await screen.findByRole('switch', { name: '显示发件人头像' })
    expect(toggle).toBeChecked()
    await userEvent.click(toggle)
    expect(client.updateSettings).toHaveBeenLastCalledWith({ security: { remoteImages: 'ask', senderAvatars: false, trustedImageSenders: [], trustedImageDomains: [] } })
  })

  it('adds, validates, and removes trusted remote-image senders and domains on the security page', async () => {
    const { client, dialog } = renderDialog(testClient(), { section: 'security' })
    const input = await within(dialog).findByRole('textbox', { name: '添加已信任的发件人或域名' })
    const addButton = within(dialog).getByRole('button', { name: '添加' })

    // Invalid input shows validation feedback and does not save.
    await userEvent.type(input, 'not valid')
    await userEvent.click(addButton)
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('请输入完整的邮箱地址')
    expect(client.updateSettings).not.toHaveBeenCalled()

    // Adding a sender persists trustedImageSenders.
    await userEvent.clear(input)
    await userEvent.type(input, 'Alice@Example.com')
    await userEvent.click(addButton)
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      security: { remoteImages: 'ask', senderAvatars: true, trustedImageSenders: ['alice@example.com'], trustedImageDomains: [] },
    }))
    expect(await within(dialog).findByText('alice@example.com')).toBeInTheDocument()

    // Adding a domain strips leading @ and persists trustedImageDomains.
    await userEvent.type(input, '@News.Example.org')
    await userEvent.click(addButton)
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      security: { remoteImages: 'ask', senderAvatars: true, trustedImageSenders: ['alice@example.com'], trustedImageDomains: ['news.example.org'] },
    }))
    expect(await within(dialog).findByText('@news.example.org')).toBeInTheDocument()

    // Removing entries updates settings cleanly.
    await userEvent.click(within(dialog).getByRole('button', { name: '移除 @news.example.org' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      security: { remoteImages: 'ask', senderAvatars: true, trustedImageSenders: ['alice@example.com'], trustedImageDomains: [] },
    }))
    await userEvent.click(within(dialog).getByRole('button', { name: '移除 alice@example.com' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      security: { remoteImages: 'ask', senderAvatars: true, trustedImageSenders: [], trustedImageDomains: [] },
    }))
  })

  it('clears the image cache on request and reports the result', async () => {
    const { client } = renderDialog(testClient(), { section: 'security' })
    await userEvent.click(await screen.findByRole('button', { name: '清除缓存' }))
    expect(client.clearImageCache).toHaveBeenCalledTimes(1)
    expect(await screen.findByText('已清除')).toBeInTheDocument()
  })

  it('says so when the image cache could not be cleared', async () => {
    const client = testClient()
    client.clearImageCache.mockRejectedValue(new Error('io'))
    renderDialog(client, { section: 'security' })
    await userEvent.click(await screen.findByRole('button', { name: '清除缓存' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('清除失败')
  })

  it('shows a visible title and keeps navigation on narrow windows', () => {
    const { dialog } = renderDialog()
    expect(within(dialog).getByRole('heading', { name: '设置' })).toBeVisible()
    for (const name of ['外观', '收信', '发信', '增强', '翻译', '规则', '分类', '标签', '本机存储', '离线存储', '隐私与安全', '关于']) expect(within(dialog).getByRole('button', { name })).toBeInTheDocument()
    const mailGroup = within(dialog).getByTestId('settings-nav-group-mail')
    const mailNavLabels = within(mailGroup).getAllByRole('button').map((button) => button.textContent)
    expect(mailNavLabels).toEqual(['收信', '发信', '增强', '翻译', '规则', '分类', '标签', '本机存储', '离线存储', '隐私与安全', '邮件加密'])
    // Signatures live on the Compose page, and About is the entry at the foot of the navigation.
    expect(within(dialog).queryByRole('button', { name: '签名' })).not.toBeInTheDocument()
    expect(within(dialog).queryByRole('button', { name: '安全性' })).not.toBeInTheDocument()
    const nav = within(dialog).getByRole('navigation', { name: '设置' })
    expect(within(nav).queryByRole('button', { name: '关于' })).not.toBeInTheDocument()
  })

  it('opens About from the MailX name and version at the foot of the navigation', async () => {
    const client = testClient()
    render(<UpdaterProvider client={client}><SettingsDialog client={client} target={{ section: 'general' }} onClose={() => undefined} /></UpdaterProvider>)
    const dialog = screen.getByRole('dialog', { name: '设置' })
    const about = within(dialog).getByRole('button', { name: '关于' })
    expect(about).toHaveTextContent('MailX')
    expect(about).not.toHaveAttribute('aria-current')
    await userEvent.click(about)
    expect(within(dialog).getByRole('heading', { name: '关于' })).toBeInTheDocument()
    expect(about).toHaveAttribute('aria-current', 'page')
  })

  it('shows the signatures below the sending settings on the 发信 page', async () => {
    const { dialog } = renderDialog(testClient(), { section: 'compose' })
    expect(await within(dialog).findByText('我的签名')).toBeInTheDocument()
    expect(within(dialog).getByRole('radiogroup', { name: '写信打开方式' })).toBeInTheDocument()
  })

  it('starts on the page chosen under 启动时打开 with a segmented control', async () => {
    const { client } = renderDialog(testClient(), { section: 'general' })
    const group = await screen.findByRole('radiogroup', { name: '启动时打开' })
    await waitFor(() => expect(within(group).getByRole('radio', { name: '收件箱' })).toBeChecked())
    await waitFor(() => expect(within(group).getByRole('radio', { name: '此刻' })).not.toHaveAttribute('aria-disabled', 'true'))
    await userEvent.click(within(group).getByRole('radio', { name: '此刻' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: expect.objectContaining({ startupView: 'now' }) }))
  })

  it('saves the compose window choice with a segmented control', async () => {
    const { client } = renderDialog(testClient(), { section: 'compose' })
    const group = await screen.findByRole('radiogroup', { name: '写信打开方式' })
    expect(within(group).getByRole('radio', { name: '新窗口' })).toBeChecked()
    await userEvent.click(within(group).getByRole('radio', { name: '阅读区内' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'inline', autoSaveContacts: false, autoSaveContactsPromptDismissed: false, collapseHeader: true, signatureDivider: true } }))
  })

  it('places verification-code cleanup on the mail enhancements page in the mail group', async () => {
    const { dialog } = renderDialog(testClient(), { section: 'general' })
    expect(within(dialog).queryByRole('switch', { name: '复制验证码后移到已删除' })).not.toBeInTheDocument()
    const mailGroup = within(dialog).getByTestId('settings-nav-group-mail')
    await userEvent.click(within(mailGroup).getByRole('button', { name: '增强' }))
    expect(within(dialog).getByRole('heading', { name: '增强' })).toBeInTheDocument()
    expect(await within(dialog).findByRole('switch', { name: '复制验证码后移到已删除' })).not.toBeChecked()
  })

  it('has a 发信 section with the default sender account and the undo window', async () => {
    const rows = [exampleAccount(), exampleAccount({ id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', displayName: '个人邮箱', emailAddress: 'me@example.com' })]
    const client = testClient(rows)
    client.listFolders.mockResolvedValue([])
    const { dialog } = renderDialog(client, { section: 'compose' })
    expect(within(dialog).getByRole('button', { name: '发信' })).toBeInTheDocument()

    const sender = await within(dialog).findByRole('combobox', { name: '默认发件账号' })
    expect(sender).toHaveTextContent('自动')
    await userEvent.click(sender)
    await userEvent.click(await screen.findByRole('option', { name: /个人邮箱/ }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ compose: { defaultAccountId: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', undoSendSeconds: 0, openMode: 'window', autoSaveContacts: false, autoSaveContactsPromptDismissed: false, collapseHeader: true, signatureDivider: true } }))

    await userEvent.click(sender)
    await userEvent.click(await screen.findByRole('option', { name: '自动' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window', autoSaveContacts: false, autoSaveContactsPromptDismissed: false, collapseHeader: true, signatureDivider: true } }))

    const undo = within(dialog).getByRole('combobox', { name: '撤销发送' })
    expect(undo).toHaveTextContent('关闭（立即发送）')
    await userEvent.click(undo)
    for (const name of ['5 秒', '10 秒', '20 秒', '30 秒', '60 秒']) expect(await screen.findByRole('option', { name })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('option', { name: '20 秒' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ compose: { defaultAccountId: '', undoSendSeconds: 20, openMode: 'window', autoSaveContacts: false, autoSaveContactsPromptDismissed: false, collapseHeader: true, signatureDivider: true } }))
    await waitFor(() => expect(undo).toHaveTextContent('20 秒'))
  })

  it('rolls the undo choice back when the core refuses it', async () => {
    const client = testClient()
    client.updateSettings.mockRejectedValue(new MailxClientError({ code: 'validation', field: 'compose.undoSendSeconds', message: '不支持的撤销时间。' }))
    renderDialog(client, { section: 'compose' })
    const undo = await screen.findByRole('combobox', { name: '撤销发送' })
    await userEvent.click(undo)
    await userEvent.click(await screen.findByRole('option', { name: '10 秒' }))
    expect(await screen.findByText('设置保存失败')).toBeInTheDocument()
    await waitFor(() => expect(undo).toHaveTextContent('关闭（立即发送）'))
  })

  it('saves the macOS window material choice and rolls back a failed change', async () => {
    const client = testClient()
    const supports = host.supports
    const capability = vi.spyOn(host, 'supports').mockImplementation((name) => name === 'windowTranslucency' || supports(name))
    try {
      renderDialog(client, { section: 'appearance' })
      const toggle = await screen.findByRole('switch', { name: '毛玻璃效果' })
      expect(toggle).toBeChecked()
      await userEvent.click(toggle)
      expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: { ...DEFAULT_APPEARANCE, windowTranslucency: false } })
      await waitFor(() => expect(toggle).not.toBeChecked())
      client.updateSettings.mockRejectedValue(new MailxClientError({ code: 'validation', field: 'appearance.windowTranslucency', message: '保存失败' }))
      await userEvent.click(toggle)
      expect(await screen.findByText('未能保存设置')).toBeInTheDocument()
      await waitFor(() => expect(toggle).not.toBeChecked())
    } finally {
      capability.mockRestore()
    }
  })

  it('saves appearance choices through the client', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    await userEvent.click(await screen.findByRole('radio', { name: '深色' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: { ...DEFAULT_APPEARANCE, theme: 'dark' } })
    expect(await screen.findByRole('radio', { name: '深色' })).toBeChecked()
    expect(screen.queryByRole('switch', { name: '毛玻璃效果' })).not.toBeInTheDocument()

    const appIconGroup = screen.getByRole('radiogroup', { name: '应用图标' })
    expect(within(appIconGroup).getByRole('radio', { name: '黑色' })).toBeChecked()
    await userEvent.click(within(appIconGroup).getByRole('radio', { name: '白色' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: expect.objectContaining({ theme: 'dark', appIcon: 'light' }) })
    await waitFor(() => expect(within(appIconGroup).getByRole('radio', { name: '白色' })).toBeChecked())
    await userEvent.click(within(appIconGroup).getByRole('radio', { name: '黑色' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: expect.objectContaining({ theme: 'dark', appIcon: 'dark' }) })

    await userEvent.click(screen.getByRole('radio', { name: '紫' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: expect.objectContaining({ theme: 'dark', appIcon: 'dark', accentColor: '#7c3aed' }) })
  })

  it('picks an installed family and clears back to the default', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    await userEvent.click(await screen.findByRole('button', { name: '界面字体' }))
    await userEvent.type(await screen.findByPlaceholderText('搜索字体'), 'Noto Serif SC')
    await userEvent.click(await screen.findByRole('option', { name: 'Noto Serif SC' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, interfaceFont: 'Noto Serif SC' },
    })
    expect(await screen.findByRole('button', { name: '界面字体' })).toHaveTextContent('Noto Serif SC')

    await userEvent.click(await screen.findByRole('button', { name: '界面字体' }))
    await userEvent.click(await screen.findByRole('option', { name: '默认字体' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({ appearance: DEFAULT_APPEARANCE })
  })

  it('accepts a font list typed into the picker when the family is not installed', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    await userEvent.click(await screen.findByRole('button', { name: '界面字体' }))
    await userEvent.type(await screen.findByPlaceholderText('搜索字体'), 'Missing Font, Georgia')
    await userEvent.click(await screen.findByRole('option', { name: /Missing Font, Georgia/ }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, interfaceFont: 'Missing Font, Georgia' },
    })
  })

  it('falls back to a name field when the host cannot list installed fonts', async () => {
    const client = testClient()
    client.listSystemFonts.mockRejectedValue(new Error('unavailable'))
    renderDialog(client, { section: 'appearance' })
    const input = await screen.findByLabelText('界面字体')
    expect(input.tagName).toBe('INPUT')
    await userEvent.type(input, 'Georgia{Enter}')
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, interfaceFont: 'Georgia' },
    })
  })

  it('saves the mail body font separately from the interface font', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    await userEvent.click(await screen.findByRole('button', { name: '邮件字体' }))
    await userEvent.type(await screen.findByPlaceholderText('搜索字体'), 'Georgia')
    await userEvent.click(await screen.findByRole('option', { name: 'Georgia' }))
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, mailFont: 'Georgia' },
    })
  })

  it('steps interface and mail font sizes independently within their bounds and resets each', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })

    const uiSpin = await screen.findByRole('spinbutton', { name: '界面字号' })
    const mailSpin = screen.getByRole('spinbutton', { name: '邮件字号' })
    expect(uiSpin).toHaveAttribute('aria-valuenow', '16')
    expect(mailSpin).toHaveAttribute('aria-valuenow', '14')
    expect(screen.getByRole('button', { name: '恢复默认界面字号' })).toBeDisabled()
    expect(screen.getByRole('button', { name: '恢复默认邮件字号' })).toBeDisabled()

    await userEvent.click(screen.getByRole('button', { name: '增大界面字号' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, interfaceFontSize: 17, mailFontSize: 14 },
    }))
    expect(screen.getByRole('spinbutton', { name: '界面字号' })).toHaveAttribute('aria-valuenow', '17')
    expect(screen.getByRole('spinbutton', { name: '邮件字号' })).toHaveAttribute('aria-valuenow', '14')

    // Keyboard End jumps straight to the 20px ceiling and disables the + button.
    const activeUiSpin = screen.getByRole('spinbutton', { name: '界面字号' })
    activeUiSpin.focus()
    await userEvent.keyboard('{End}')
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, interfaceFontSize: 20, mailFontSize: 14 },
    }))
    expect(screen.getByRole('button', { name: '增大界面字号' })).toBeDisabled()

    // Adjust mail font size independently down to its 12px floor.
    const activeMailSpin = screen.getByRole('spinbutton', { name: '邮件字号' })
    activeMailSpin.focus()
    await userEvent.keyboard('{Home}')
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, interfaceFontSize: 20, mailFontSize: 12 },
    }))
    expect(screen.getByRole('button', { name: '减小邮件字号' })).toBeDisabled()

    // Reset buttons restore each default independently.
    await userEvent.click(screen.getByRole('button', { name: '恢复默认界面字号' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, interfaceFontSize: 16, mailFontSize: 12 },
    }))
    await userEvent.click(screen.getByRole('button', { name: '恢复默认邮件字号' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: DEFAULT_APPEARANCE,
    }))
  })

  it('saves the mail body dark mode choice', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    const group = await screen.findByRole('radiogroup', { name: '深色模式下的邮件' })
    await userEvent.click(within(group).getByRole('radio', { name: '始终白底' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, mailTheme: 'light' },
    }))
  })

  it('offers list density options, default by default', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    const group = await screen.findByRole('radiogroup', { name: '列表密度' })
    expect(within(group).getByRole('radio', { name: '标准' })).toBeChecked()
    for (const name of ['紧凑', '宽松']) expect(within(group).getByRole('radio', { name })).toBeInTheDocument()
    await userEvent.click(within(group).getByRole('radio', { name: '紧凑' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, listDensity: 'compact' },
    }))
  })

  it('offers optional list dividers, off by default, and updates the live preview', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    const toggle = await screen.findByRole('switch', { name: '显示分割线' })
    expect(toggle).not.toBeChecked()
    expect(document.querySelectorAll('[data-slot="mail-list-divider"]')).toHaveLength(0)

    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, listDividers: true },
    })
    const dividers = document.querySelectorAll('[data-slot="mail-list-divider"]')
    expect(dividers).toHaveLength(2)
    expect(dividers[0]).toHaveAttribute('data-hidden')
    expect(dividers[1]).not.toHaveAttribute('data-hidden')
  })

  it('offers list preview lines, one by default', async () => {
    const client = testClient()
    renderDialog(client, { section: 'appearance' })
    const group = await screen.findByRole('radiogroup', { name: '邮件预览行数' })
    expect(within(group).getByRole('radio', { name: '1 行' })).toBeChecked()
    for (const name of ['不显示', '2 行', '3 行']) expect(within(group).getByRole('radio', { name })).toBeInTheDocument()
    await userEvent.click(within(group).getByRole('radio', { name: '3 行' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, previewLines: 'three' },
    }))
  })

  it('offers conversation order with the newest at the bottom by default', async () => {
    const client = testClient()
    renderDialog(client, { section: 'receiving' })
    const group = await screen.findByRole('radiogroup', { name: '对话内的邮件顺序' })
    await waitFor(() => expect(within(group).getByRole('radio', { name: '最新在下' })).toBeChecked())
    await userEvent.click(within(group).getByRole('radio', { name: '最新在上' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, threadOrder: 'newestFirst' },
    }))
  })

  it('enables date grouping with Monday by default and remembers a different week start when disabled', async () => {
    const { client } = renderDialog()
    const toggle = await screen.findByRole('switch', { name: '按日期分组' })
    const weekStart = screen.getByRole('combobox', { name: '每周第一天' })
    expect(toggle).toBeChecked()
    expect(weekStart).toHaveTextContent('周一')

    await userEvent.click(weekStart)
    expect(await screen.findAllByRole('option')).toHaveLength(7)
    await userEvent.click(screen.getByRole('option', { name: '周日' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, weekStartsOn: 'sunday' },
    }))
    await userEvent.click(toggle)
    await waitFor(() => expect(weekStart).toBeDisabled())
    expect(weekStart).toHaveTextContent('周日')
    expect(client.updateSettings).toHaveBeenLastCalledWith({
      appearance: { ...DEFAULT_APPEARANCE, weekStartsOn: 'sunday', groupByDate: false },
    })
  })

  it('starts with split view and patches only the reading mode', async () => {
    const { client } = renderDialog()
    const layout = await screen.findByRole('radiogroup', { name: '邮件布局' })
    expect(within(layout).getByRole('radio', { name: '分屏视图' })).toBeChecked()
    await userEvent.click(within(layout).getByRole('radio', { name: '单栏视图' }))
    await waitFor(() => expect(within(layout).getByRole('radio', { name: '单栏视图' })).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ layout: { readingMode: 'single' } })
  })

  it('restores the previous reading mode if the save fails', async () => {
    const client = testClient()
    client.updateSettings.mockRejectedValue(new Error('io'))
    renderDialog(client)
    const layout = await screen.findByRole('radiogroup', { name: '邮件布局' })
    await userEvent.click(within(layout).getByRole('radio', { name: '单栏视图' }))
    expect(await screen.findByRole('alert')).toHaveTextContent('未能保存设置')
    expect(within(layout).getByRole('radio', { name: '分屏视图' })).toBeChecked()
  })

  it('keeps a rejected font list in the field with an error', async () => {
    const client = testClient()
    vi.mocked(client.updateSettings).mockRejectedValue(
      new MailxClientError({ code: 'validation', message: '输入内容无效。', field: 'appearance.interfaceFont' }),
    )
    renderDialog(client, { section: 'appearance' })
    await userEvent.click(await screen.findByRole('button', { name: '界面字体' }))
    await userEvent.type(await screen.findByPlaceholderText('搜索字体'), 'Bad;Font')
    await userEvent.click(await screen.findByRole('option', { name: /Bad;Font/ }))
    expect(await screen.findByText(/字体名里有不能使用的字符/)).toBeInTheDocument()
    const input = screen.getByLabelText('界面字体')
    expect(input).toHaveValue('Bad;Font')
    expect(input).toHaveAttribute('aria-invalid', 'true')
  })

  it('explains a settings file that had to be moved aside', async () => {
    const client = testClient()
    vi.mocked(client.getSettings).mockResolvedValue({ effectiveLocale: 'zh-CN', revision: 0, settings: { profiles: { profiles: [], activeProfileId: null, shortcutSlots: [] }, general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: false, showMenuBarUnreadCount: false, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true }, network: { route: { kind: 'system' } }, mail: DEFAULT_MAIL_SETTINGS, appearance: DEFAULT_APPEARANCE, security: { remoteImages: 'ask', senderAvatars: false }, layout: DEFAULT_LAYOUT, notifications: DEFAULT_NOTIFICATIONS, badge: DEFAULT_BADGE, now: DEFAULT_NOW, compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window' }, mcp: { enabled: false, allowTrash: false, readHtml: false, maxConnections: 32, excludedAccounts: [] }, assistant: { enabled: true, model: null, consented: null, excludedAccounts: [], organize: 'direct' as const, aiDrafts: 'direct' as const, send: 'confirm' as const, instructions: '', saveHistory: true, readHtml: false, summary: { auto: false, senders: [], style: 'brief' as const, language: { mode: 'interface' as const }, collapsed: false }, actionItems: { autoExtract: false, promptDismissed: false } }, translation: { provider: null, microsoftRegion: '', route: { kind: 'direct' }, targetLanguage: 'auto', suggest: true, neverSuggest: [], alwaysTranslate: [], includeQuotes: false, comparisonLayout: 'inline', comparisonStyle: 'quote', consentedProvider: null, consentedAi: null } }, stored: false, recovered: true })
    renderDialog(client, { section: 'appearance' })
    expect(await screen.findByText(/settings\.json\.bak/)).toBeInTheDocument()
  })

  it('lets the user configure the global default history sync window', async () => {
    const client = testClient()
    renderDialog(client, { section: 'receiving' })
    const select = await screen.findByRole('combobox', { name: '邮件列表同步范围' })
    expect(select).toHaveTextContent('最近 30 天')
    await userEvent.click(select)
    await userEvent.click(await screen.findByRole('option', { name: '最近 90 天' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({
      mail: { ...DEFAULT_MAIL_SETTINGS, syncWindow: 'days90' },
    }))
  })

  it('resets detail scrollTop to zero when switching sections from sidebar', async () => {
    const { dialog } = renderDialog(testClient(), { section: 'appearance' })
    await within(dialog).findByText('强调色')
    const scroller = dialog.querySelector<HTMLElement>('[data-slot="settings-detail-scroll"]')!
    scroller.scrollTop = 320
    expect(scroller.scrollTop).toBe(320)

    await userEvent.click(within(dialog).getByRole('button', { name: '通用' }))
    expect(within(dialog).getByRole('heading', { name: '通用' })).toBeInTheDocument()
    expect(scroller.scrollTop).toBe(0)
  })

  it('does not reset scrollTop to zero during a search anchor jump', async () => {
    const scrollIntoView = vi.spyOn(Element.prototype, 'scrollIntoView')
    const { dialog } = renderDialog(testClient(), { section: 'general' })
    const scroller = dialog.querySelector<HTMLElement>('[data-slot="settings-detail-scroll"]')!
    scroller.scrollTop = 240

    const input = within(dialog).getByRole('combobox', { name: '搜索设置' })
    await userEvent.type(input, '邮件字号')
    await userEvent.click(dialog.querySelector<HTMLElement>('[data-settings-search-option="appearance.mailFontSize"]')!)
    expect(within(dialog).getByRole('heading', { name: '外观' })).toBeInTheDocument()
    const target = await waitFor(() => {
      const element = dialog.querySelector<HTMLElement>('[data-settings-anchor="appearance.mailFontSize"]')
      expect(element).not.toBeNull()
      return element!
    })
    await waitFor(() => expect(target).toHaveClass('settings-anchor-flash'))
    expect(scrollIntoView.mock.contexts).toContain(target)
    expect(scroller.scrollTop).toBe(240)

    await userEvent.keyboard('{Escape}')
    expect(scroller.scrollTop).toBe(240)

    await userEvent.click(within(dialog).getByRole('button', { name: '通用' }))
    expect(scroller.scrollTop).toBe(0)
  })
})

describe('settings search', () => {
  function renderSearch({ client = testClient(), target = { section: 'general' }, searchName = '搜索设置' }: {
    client?: MailxClient
    target?: SettingsTarget
    searchName?: string
  } = {}) {
    const onClose = vi.fn()
    render(<SettingsDialog client={client} target={target} onClose={onClose} />)
    const dialog = screen.getByRole('dialog')
    const input = within(dialog).getByRole('combobox', { name: searchName })
    return { client, onClose, dialog, input }
  }

  it('sits above the settings navigation and matches titles, descriptions and categories in Chinese', async () => {
    const { dialog, input } = renderSearch()
    const appGroup = within(dialog).getByTestId('settings-nav-group-app')
    expect(input.compareDocumentPosition(appGroup) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0)
    expect(input).toHaveAttribute('aria-expanded', 'false')
    expect(input).not.toHaveAttribute('aria-controls')

    await userEvent.type(input, '默认连接方式')
    let options = within(dialog).getAllByRole('option')
    expect(options.some((option) => option.textContent?.includes('默认连接方式') && option.textContent?.includes('应用 › 网络'))).toBe(true)

    await userEvent.clear(input)
    await userEvent.type(input, '显示语言')
    options = within(dialog).getAllByRole('option')
    expect(options.some((option) => option.textContent?.includes('语言') && option.textContent?.includes('应用 › 通用'))).toBe(true)

    await userEvent.clear(input)
    await userEvent.type(input, '网络')
    options = within(dialog).getAllByRole('option')
    expect(options.some((option) => option.textContent?.includes('应用 › 网络'))).toBe(true)

    // The English wording stays searchable in the Chinese interface.
    await userEvent.clear(input)
    await userEvent.type(input, 'language')
    options = within(dialog).getAllByRole('option')
    expect(options.some((option) => option.textContent?.includes('语言'))).toBe(true)
  })

  it('matches English settings and cross-matches the Chinese wording', async () => {
    await act(async () => { await i18n.changeLanguage('en') })
    const { dialog, input } = renderSearch({ searchName: 'Search settings' })

    await userEvent.type(input, 'language')
    let options = within(dialog).getAllByRole('option')
    expect(options.some((option) => option.textContent?.includes('Language') && option.textContent?.includes('App › General'))).toBe(true)

    await userEvent.clear(input)
    await userEvent.type(input, '语言')
    options = within(dialog).getAllByRole('option')
    expect(options.some((option) => option.textContent?.includes('Language'))).toBe(true)
  })

  it('matches Chinese setting names by Pinyin initials through the shared matcher', async () => {
    const { dialog, input } = renderSearch()
    await userEvent.type(input, 'djk')
    const option = within(dialog).getAllByRole('option').find((item) => item.textContent?.includes('单键快捷键'))
    expect(option).toBeDefined()
    expect(option).toHaveTextContent('应用 › 快捷键')
    expect(within(option!).getByText('单键快', { selector: 'mark' })).toBeInTheDocument()
  })

  it('moves through results with the arrow keys and opens the active one on Enter', async () => {
    const { dialog, input } = renderSearch()
    await userEvent.type(input, '快捷键')

    const listbox = within(dialog).getByRole('listbox', { name: '设置搜索结果' })
    const initialOptions = within(dialog).getAllByRole('option')
    expect(initialOptions.length).toBeGreaterThanOrEqual(2)
    expect(input).toHaveAttribute('aria-expanded', 'true')
    expect(input).toHaveAttribute('aria-controls', listbox.id)
    expect(input).toHaveAttribute('aria-activedescendant', initialOptions[0].id)
    expect(initialOptions[0]).toHaveAttribute('aria-selected', 'true')
    expect(within(dialog).getByTestId('settings-search-status')).toHaveTextContent(`找到 ${initialOptions.length} 项设置`)

    await userEvent.keyboard('{ArrowDown}')
    let options = within(dialog).getAllByRole('option')
    expect(options[1]).toHaveAttribute('aria-selected', 'true')
    expect(options[0]).toHaveAttribute('aria-selected', 'false')
    expect(input).toHaveAttribute('aria-activedescendant', options[1].id)

    await userEvent.keyboard('{ArrowUp}')
    expect(input).toHaveAttribute('aria-activedescendant', within(dialog).getAllByRole('option')[0].id)

    await userEvent.keyboard('{ArrowDown}')
    options = within(dialog).getAllByRole('option')
    expect(options[1]).toHaveAttribute('data-settings-search-option', 'shortcuts.list')
    await userEvent.keyboard('{Enter}')

    expect(within(dialog).getByRole('heading', { name: '快捷键' })).toBeInTheDocument()
    expect(input).toHaveValue('快捷键')
    expect(input).toHaveAttribute('aria-expanded', 'true')
    expect(input).toHaveAttribute('aria-activedescendant', within(dialog).getAllByRole('option')[1].id)
    const target = await waitFor(() => {
      const element = dialog.querySelector<HTMLElement>('[data-settings-anchor="shortcuts.list"]')
      expect(element).not.toBeNull()
      return element!
    })
    await waitFor(() => expect(target).toHaveClass('settings-anchor-flash'))
  })

  it('clears on Escape without closing the dialog, changing the section or losing navigation scroll', async () => {
    const { dialog, input, onClose } = renderSearch({ target: { section: 'general' } })
    const nav = within(dialog).getByRole('navigation', { name: '设置' })
    Object.defineProperty(nav, 'scrollTop', { configurable: true, writable: true, value: 120 })

    await userEvent.type(input, '语言')
    expect(input).toHaveAttribute('aria-expanded', 'true')
    expect(nav).toHaveAttribute('aria-hidden', 'true')
    expect(nav).toHaveAttribute('inert')
    expect(within(dialog).getByRole('heading', { name: '通用' })).toBeInTheDocument()

    await userEvent.keyboard('{Escape}')
    expect(input).toHaveValue('')
    expect(input).toHaveAttribute('aria-expanded', 'false')
    expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()
    expect(nav).not.toHaveAttribute('aria-hidden')
    expect(nav).not.toHaveAttribute('inert')
    expect(nav.scrollTop).toBe(120)
    expect(within(dialog).getByRole('navigation', { name: '设置' })).toBe(nav)
    expect(within(dialog).getByRole('heading', { name: '通用' })).toBeInTheDocument()
    expect(onClose).not.toHaveBeenCalled()
  })

  it('shows an explicit empty state and restores the navigation from the clear button', async () => {
    const { dialog, input } = renderSearch()
    await userEvent.type(input, 'zzzzzz')

    const empty = within(dialog).getByTestId('settings-search-empty')
    expect(empty).toHaveTextContent('无匹配设置')
    expect(within(dialog).queryByRole('listbox')).not.toBeInTheDocument()
    expect(within(dialog).getByTestId('settings-search-status')).toHaveTextContent('无匹配设置')
    expect(input).toHaveAttribute('aria-expanded', 'true')

    await userEvent.click(within(dialog).getByRole('button', { name: '清空搜索' }))
    expect(input).toHaveValue('')
    expect(input).toHaveFocus()
    expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()
    expect(within(dialog).getByRole('navigation', { name: '设置' })).toBeInTheDocument()
  })

  it('jumps to the matched setting, scrolls it into view and flashes it once', async () => {
    const scrollIntoView = vi.spyOn(Element.prototype, 'scrollIntoView')
    const { dialog, input } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(input, '邮件字号')
    const option = within(dialog).getAllByRole('option').find((item) => item.textContent?.includes('邮件字号'))
    expect(option).toBeDefined()
    await userEvent.click(option!)

    expect(within(dialog).getByRole('heading', { name: '外观' })).toBeInTheDocument()
    expect(input).toHaveValue('邮件字号')
    const target = await waitFor(() => {
      const element = dialog.querySelector<HTMLElement>('[data-settings-anchor="appearance.mailFontSize"]')
      expect(element).not.toBeNull()
      return element!
    })
    await waitFor(() => expect(target).toHaveClass('settings-anchor-flash'))
    expect(scrollIntoView.mock.contexts).toContain(target)
    await waitFor(() => expect(target).not.toHaveClass('settings-anchor-flash'), { timeout: 3000 })
  })

  it('keeps the query and the results after a click so the next match is one click away (#982)', async () => {
    const { dialog, input, onClose } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(input, '静音')
    const option = (id: string) => dialog.querySelector<HTMLElement>(`[data-settings-search-option="${id}"]`)!
    const flashed = (id: string) => waitFor(() => (
      expect(dialog.querySelector(`[data-settings-anchor="${id}"]`)).toHaveClass('settings-anchor-flash')
    ))

    await userEvent.click(option('notifications.mutedSenders'))
    await flashed('notifications.mutedSenders')
    expect(input).toHaveValue('静音')
    expect(option('notifications.mutedSenders')).toHaveAttribute('aria-selected', 'true')

    // A screen reader clicks without hovering first.
    fireEvent.click(option('contacts.muted'))
    expect(within(dialog).getByRole('heading', { name: '规则' })).toBeInTheDocument()
    await flashed('contacts.muted')
    expect(input).toHaveValue('静音')
    expect(option('contacts.muted')).toHaveAttribute('aria-selected', 'true')

    // The same result can be located again after scrolling away.
    dialog.querySelector('[data-settings-anchor="contacts.muted"]')!.classList.remove('settings-anchor-flash')
    await userEvent.click(option('contacts.muted'))
    await flashed('contacts.muted')

    await userEvent.keyboard('{Escape}')
    expect(input).toHaveValue('')
    expect(within(dialog).getByRole('navigation', { name: '设置' })).not.toHaveAttribute('inert')
    expect(within(dialog).getByRole('heading', { name: '规则' })).toBeInTheDocument()
    expect(onClose).not.toHaveBeenCalled()
  })

  it('clears expanded search on Escape even after focus moves into the setting pane', async () => {
    const { dialog, input, onClose } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(input, '静音')
    await userEvent.click(dialog.querySelector<HTMLElement>('[data-settings-search-option="contacts.muted"]')!)
    const mutedTab = await within(dialog).findByRole('tab', { name: /静音/ })
    await userEvent.click(mutedTab)
    expect(input).not.toHaveFocus()
    expect(input).toHaveValue('静音')

    await userEvent.keyboard('{Escape}')
    expect(input).toHaveValue('')
    expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()
    expect(within(dialog).getByRole('navigation', { name: '设置' })).not.toHaveAttribute('inert')
    expect(onClose).not.toHaveBeenCalled()

    await userEvent.keyboard('{Escape}')
    expect(onClose).toHaveBeenCalledOnce()
  })

  it('switches tabs between consecutive results of one tabbed page', async () => {
    const { dialog, input } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(input, '发件人')
    for (const [id, name] of [['contacts.priority', /优先/], ['contacts.blocked', /已屏蔽/]] as const) {
      await userEvent.click(dialog.querySelector<HTMLElement>(`[data-settings-search-option="${id}"]`)!)
      await waitFor(() => expect(within(dialog).getByRole('tab', { name })).toHaveAttribute('aria-selected', 'true'))
    }
    expect(input).toHaveValue('发件人')
  })

  it('ends the search when a link inside the page opens another one', async () => {
    const { dialog, input } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(input, '静音发件人')
    await userEvent.click(dialog.querySelector<HTMLElement>('[data-settings-search-option="notifications.mutedSenders"]')!)
    await userEvent.click(await within(dialog).findByRole('button', { name: '管理静音发件人' }))

    expect(within(dialog).getByRole('heading', { name: '规则' })).toBeInTheDocument()
    expect(input).toHaveValue('')
    expect(within(dialog).getByRole('navigation', { name: '设置' })).not.toHaveAttribute('inert')
  })

  it('folds the results away after a pick in narrow windows, where they would cover the setting', async () => {
    const original = window.matchMedia
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query === '(max-width: 767px)', media: query, addEventListener: vi.fn(), removeEventListener: vi.fn(),
    }))
    try {
      const { dialog, input, onClose } = renderSearch({ target: { section: 'general' } })
      const nav = within(dialog).getByRole('navigation', { name: '设置' })
      const option = (id: string) => dialog.querySelector<HTMLElement>(`[data-settings-search-option="${id}"]`)!
      const expectFolded = () => {
        expect(input).toHaveValue('邮件字')
        expect(input).toHaveAttribute('aria-expanded', 'false')
        expect(input).not.toHaveAttribute('aria-controls')
        expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()
        expect(nav).not.toHaveAttribute('inert')
      }
      await userEvent.type(input, '邮件字')
      await userEvent.click(option('appearance.mailFontSize'))
      expect(within(dialog).getByRole('heading', { name: '外观' })).toBeInTheDocument()
      expectFolded()

      // Enter must not jump again while no result is visible.
      const target = dialog.querySelector('[data-settings-anchor="appearance.mailFontSize"]')
      await waitFor(() => expect(target).toHaveClass('settings-anchor-flash'))
      const scroll = vi.spyOn(Element.prototype, 'scrollIntoView')
      scroll.mockClear()
      await userEvent.keyboard('{Enter}')
      expect(scroll).not.toHaveBeenCalled()
      expectFolded()

      await userEvent.click(input)
      expect(within(dialog).getByTestId('settings-search-panel')).toBeInTheDocument()
      await userEvent.click(option('appearance.mailFont'))
      expectFolded()

      // The first arrow key only brings the results back, at the one picked last.
      await userEvent.keyboard('{ArrowDown}')
      expect(option('appearance.mailFont')).toHaveAttribute('aria-selected', 'true')
      await userEvent.keyboard('{Enter}')
      expectFolded()

      await userEvent.keyboard('{Escape}')
      expect(input).toHaveValue('')
      expect(onClose).not.toHaveBeenCalled()
    } finally {
      window.matchMedia = original
    }
  })

  it('switches to the matching tab when a result lives in a tabbed page', async () => {
    const { dialog, input } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(input, '优先')
    const option = await waitFor(() => {
      const element = dialog.querySelector<HTMLElement>('[data-settings-search-option="contacts.priority"]')
      expect(element).not.toBeNull()
      return element!
    })
    await userEvent.click(option)

    expect(within(dialog).getByRole('heading', { name: '规则' })).toBeInTheDocument()
    await waitFor(() => expect(within(dialog).getByRole('tab', { name: /优先/ })).toHaveAttribute('aria-selected', 'true'))
    const target = await waitFor(() => {
      const element = dialog.querySelector<HTMLElement>('[data-settings-anchor="contacts.priority"]')
      expect(element).not.toBeNull()
      return element!
    })
    await waitFor(() => expect(target).toHaveClass('settings-anchor-flash'))
  })

  it('keeps results in a bounded overlay covering the narrow nav strip directly below the search header', async () => {
    const { dialog, input } = renderSearch()
    await userEvent.type(input, '设置')
    const panel = within(dialog).getByTestId('settings-search-panel')
    expect(panel).toHaveClass('absolute', 'top-0', 'overflow-y-auto', 'md:inset-0')
    expect(panel.className).toContain('max-h-[min(60dvh,22rem,calc(100dvh-8rem))]')
    expect(panel.previousElementSibling?.tagName).toBe('NAV')
    expect(dialog).toHaveClass('overflow-hidden')
    expect(dialog.querySelector('nav')).toBeInTheDocument()
  })

  it('auto-expands a folded SettingsDisclosure when jumping to a nested setting', async () => {
    const scrollIntoView = vi.spyOn(Element.prototype, 'scrollIntoView')
    const { dialog, input } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(input, '模型目录')
    const option = await waitFor(() => {
      const element = dialog.querySelector<HTMLElement>('[data-settings-search-option="ai.catalog"]')
      expect(element).not.toBeNull()
      return element!
    })
    await userEvent.click(option)

    expect(within(dialog).getByRole('heading', { name: 'AI' })).toBeInTheDocument()
    const target = await waitFor(() => {
      const element = dialog.querySelector<HTMLElement>('[data-settings-anchor="ai.catalog"]')
      expect(element).not.toBeNull()
      return element!
    })
    await waitFor(() => expect(target).toHaveClass('settings-anchor-flash'))
    expect(scrollIntoView.mock.contexts).toContain(target)
  })

  it('includes Web Account and Server settings only when a self-hosted Web session is active', async () => {
    const { dialog: desktopDialog, input: desktopInput } = renderSearch({ target: { section: 'general' } })
    await userEvent.type(desktopInput, '两步验证')
    expect(desktopDialog.querySelector('[data-settings-search-option="webAccount.totp"]')).toBeNull()
    await userEvent.clear(desktopInput)
    await userEvent.type(desktopInput, 'trustedProxies')
    expect(desktopDialog.querySelector('[data-settings-search-option="server.trustedProxies"]')).toBeNull()

    const session: WebSession = {
      owner: { email: 'owner@example.test', displayName: 'Owner', totpEnabled: false },
      instanceId: 'inst-1',
      sessionGeneration: 1,
      loginMethod: 'local',
      expiresAt: Math.floor(Date.now() / 1000) + 3600,
      updateSession: vi.fn(),
      notifyOtherTabs: vi.fn(),
      onLoggedOut: vi.fn(),
    }
    render(
      <WebSessionContext.Provider value={session}>
        <SettingsDialog client={testClient()} target={{ section: 'general' }} onClose={vi.fn()} />
      </WebSessionContext.Provider>,
    )
    const dialogs = screen.getAllByRole('dialog')
    const webDialog = dialogs[dialogs.length - 1]
    const webInput = within(webDialog).getByRole('combobox', { name: '搜索设置' })

    await userEvent.type(webInput, '两步验证')
    expect(webDialog.querySelector('[data-settings-search-option="webAccount.totp"]')).not.toBeNull()

    await userEvent.clear(webInput)
    await userEvent.type(webInput, '反向代理')
    expect(webDialog.querySelector('[data-settings-search-option="server.trustedProxies"]')).not.toBeNull()
  })
})
