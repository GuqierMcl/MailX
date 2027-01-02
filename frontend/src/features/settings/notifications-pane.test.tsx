import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { LifecycleContext } from '@/features/lifecycle/lifecycle-context'
import type { LifecycleClient, LifecycleSnapshot } from '@/features/lifecycle/lifecycle-client'
import { SettingsDialog } from './settings-dialog'

// jsdom has no Tauri webview; each test says which shell it wants to present.
const hostSupports = vi.hoisted(() => vi.fn((): boolean => true))
vi.mock('@/lib/host', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/host')>()), supports: hostSupports }))

const work = exampleAccount()
const home = exampleAccount({ id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb', displayName: '个人', emailAddress: 'lin@x.io' })

function renderPane(client = testClient([work, home]), host?: Partial<LifecycleSnapshot>) {
  client.listFolders.mockResolvedValue([])
  const dialog = <SettingsDialog client={client} target={{ section: 'notifications' }} onClose={() => undefined} />
  if (host === undefined) render(dialog)
  else {
    const lifecycle: LifecycleClient = {
      getSnapshot: vi.fn(), onSnapshot: vi.fn(), resolveClose: vi.fn(), quit: vi.fn(), cancelQuit: vi.fn(),
      confirmQuit: vi.fn(), confirmBackgroundRelease: vi.fn(), cancelBackgroundRelease: vi.fn(), onDesktopAction: vi.fn(), setDesktopReady: vi.fn(),
    }
    const snapshot: LifecycleSnapshot = { revision: 0, platform: 'windows', backgroundAvailable: true, badgeAvailable: true, trayFlashAvailable: true, closeRequestId: null, releaseRequestId: null, quitRequestId: null, quitting: false, quitTimedOut: false, ...host }
    render(<LifecycleContext.Provider value={{ client: lifecycle, snapshot }}>{dialog}</LifecycleContext.Provider>)
  }
  return { client, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

const lastNotifications = (client: ReturnType<typeof testClient>) =>
  client.updateSettings.mock.lastCall?.[0].notifications
const lastBadge = (client: ReturnType<typeof testClient>) =>
  client.updateSettings.mock.lastCall?.[0].badge

describe('notification settings', () => {
  it('lists account notification controls in the saved display order', async () => {
    const client = testClient([work, home])
    await client.updateSettings({ layout: { accountOrder: [home.id, work.id] } })
    const { dialog } = renderPane(client)
    const group = await within(dialog).findByRole('group', { name: '按账号' })
    const homeControl = await within(group).findByRole('switch', { name: home.displayName })
    const workControl = within(group).getByRole('switch', { name: work.displayName })
    const switches = within(group).getAllByRole('switch').filter((element) => element === homeControl || element === workControl)
    expect(switches).toEqual([homeControl, workControl])
  })

  it('starts on, with previews, quiet while in front and the system sound', async () => {
    const { dialog } = renderPane()
    expect(await within(dialog).findByRole('switch', { name: '收到新邮件时提醒我' })).toBeChecked()
    expect(within(dialog).getByRole('switch', { name: '显示通知内容' })).toBeChecked()
    expect(within(dialog).getByRole('switch', { name: '正在使用时也通知' })).not.toBeChecked()
    expect(within(dialog).getByRole('combobox', { name: '提示音' })).toHaveTextContent('系统默认')
    // The system sound is the system's to play: nothing to preview here.
    expect(within(dialog).queryByRole('button', { name: '试听' })).not.toBeInTheDocument()
  })

  it('saves the whole section with each change and disables the rest when turned off', async () => {
    const { client, dialog } = renderPane()
    await userEvent.click(await within(dialog).findByRole('switch', { name: '正在使用时也通知' }))
    expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, whenFocused: true })

    await userEvent.click(within(dialog).getByRole('switch', { name: '收到新邮件时提醒我' }))
    expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, whenFocused: true, enabled: false })
    // Base UI switches are spans: disabled shows as aria-disabled.
    await waitFor(() => expect(within(dialog).getByRole('switch', { name: '显示通知内容' })).toHaveAttribute('aria-disabled', 'true'))
    expect(within(dialog).getByRole('button', { name: '发送测试通知' })).toBeDisabled()
  })

  it('selects priority-only notification scope', async () => {
    const { client, dialog } = renderPane()
    const scopeTrigger = await within(dialog).findByRole('combobox', { name: '新邮件通知范围' })
    expect(scopeTrigger).toHaveTextContent('全部新邮件')
    await userEvent.click(scopeTrigger)
    await userEvent.click(await screen.findByRole('option', { name: '仅优先发件人' }))
    expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, scope: 'priorityOnly', priorityOnly: true })
  })

  it('plays a chosen MailX sound right away and offers to play it again', async () => {
    const { client, dialog } = renderPane()
    await userEvent.click(await within(dialog).findByRole('combobox', { name: '提示音' }))
    await userEvent.click(await screen.findByRole('option', { name: '清铃' }))
    expect(lastNotifications(client)?.sound).toBe('chime')
    expect(client.previewSound).toHaveBeenCalledWith('chime')
    await userEvent.click(await within(dialog).findByRole('button', { name: '试听' }))
    expect(client.previewSound).toHaveBeenCalledTimes(2)

    // Choosing silence or the system sound plays nothing here.
    await userEvent.click(within(dialog).getByRole('combobox', { name: '提示音' }))
    await userEvent.click(await screen.findByRole('option', { name: '无声' }))
    expect(lastNotifications(client)?.sound).toBe('none')
    expect(client.previewSound).toHaveBeenCalledTimes(2)
  })

  it('mutes and unmutes single accounts by id', async () => {
    const { client, dialog } = renderPane()
    const group = await within(dialog).findByRole('group', { name: '按账号' })
    const personal = await within(group).findByRole('switch', { name: '个人' })
    expect(personal).toBeChecked()
    await userEvent.click(personal)
    expect(lastNotifications(client)?.mutedAccounts).toEqual([home.id])
    await waitFor(() => expect(personal).not.toBeChecked())
    await userEvent.click(within(group).getByRole('switch', { name: '工作邮箱' }))
    expect(lastNotifications(client)?.mutedAccounts).toEqual([work.id, home.id].sort())
    await userEvent.click(personal)
    expect(lastNotifications(client)?.mutedAccounts).toEqual([work.id])
  })

  it('hides the app icon badge where the host cannot show one', async () => {
    const { dialog } = renderPane(testClient([work, home]), { badgeAvailable: false })
    await within(dialog).findByRole('switch', { name: '收到新邮件时提醒我' })
    expect(within(dialog).queryByRole('switch', { name: '显示角标' })).not.toBeInTheDocument()
    expect(within(dialog).queryByRole('group', { name: '计入的账号' })).not.toBeInTheDocument()
  })

  it('turns the app icon badge off and on and saves which accounts it counts', async () => {
    const { client, dialog } = renderPane(testClient([work, home]), {})
    const show = await within(dialog).findByRole('switch', { name: '显示角标' })
    expect(show).toBeChecked()
    const group = await within(dialog).findByRole('group', { name: '计入的账号' })
    const personal = await within(group).findByRole('switch', { name: '个人' })
    expect(personal).toBeChecked()

    await userEvent.click(personal)
    expect(lastBadge(client)).toEqual({ ...DEFAULT_BADGE, excludedAccounts: [home.id] })
    // Notification muting is a separate list.
    expect(lastNotifications(client)).toBeUndefined()
    await waitFor(() => expect(personal).not.toBeChecked())
    await userEvent.click(within(group).getByRole('switch', { name: '工作邮箱' }))
    expect(lastBadge(client)?.excludedAccounts).toEqual([work.id, home.id].sort())
    await userEvent.click(personal)
    expect(lastBadge(client)?.excludedAccounts).toEqual([work.id])

    await userEvent.click(show)
    expect(lastBadge(client)).toEqual({ ...DEFAULT_BADGE, enabled: false, excludedAccounts: [work.id] })
    await waitFor(() => expect(personal).toHaveAttribute('aria-disabled', 'true'))
  })

  it('offers a tray flash on Windows: off at first, saved with the section, disabled with notifications', async () => {
    const { client, dialog } = renderPane(testClient([work, home]), {})
    const flash = await within(dialog).findByRole('switch', { name: '托盘图标闪烁' })
    expect(flash).not.toBeChecked()
    expect(within(dialog).getByText('在任务栏图标上显示未读邮件数，托盘图标显示蓝点。')).toBeInTheDocument()
    await userEvent.click(flash)
    expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, trayFlash: true })
    await waitFor(() => expect(flash).toBeChecked())
    await userEvent.click(within(dialog).getByRole('switch', { name: '收到新邮件时提醒我' }))
    await waitFor(() => expect(flash).toHaveAttribute('aria-disabled', 'true'))
  })

  it('shows the Windows set together in a browser preview without a host', async () => {
    const { dialog } = renderPane()
    expect(await within(dialog).findByRole('switch', { name: '托盘图标闪烁' })).toBeInTheDocument()
    expect(within(dialog).getByText('在任务栏图标上显示未读邮件数，托盘图标显示蓝点。')).toBeInTheDocument()
  })

  it('hides the tray flash where the tray cannot flash while keeping macOS quick actions available', async () => {
    const { dialog } = renderPane(testClient([work, home]), { platform: 'macos', trayFlashAvailable: false })
    await within(dialog).findByRole('switch', { name: '显示角标' })
    expect(within(dialog).queryByRole('switch', { name: '托盘图标闪烁' })).not.toBeInTheDocument()
    expect(within(dialog).getByRole('group', { name: '通知快捷操作' })).toBeInTheDocument()
    expect(within(dialog).getByText('在应用图标上显示未读邮件数。')).toBeInTheDocument()
  })

  it('offers blinking for mail and reminders on Linux with a tray host', async () => {
    const { client, dialog } = renderPane(testClient([work, home]), { platform: 'linux', trayFlashAvailable: true })
    const flash = await within(dialog).findByRole('switch', { name: '托盘图标闪烁' })
    expect(flash).not.toBeChecked()
    expect(within(dialog).getByRole('switch', { name: '提醒到期时闪烁托盘图标' })).toBeChecked()
    expect(within(dialog).getAllByText(/托盘图标每半秒明灭交替/)).toHaveLength(2)
    expect(within(dialog).queryByRole('group', { name: '通知快捷操作' })).not.toBeInTheDocument()
    await userEvent.click(flash)
    expect(lastNotifications(client)?.trayFlash).toBe(true)
  })

  it('hides notification quick actions and tray attention on Linux without a tray host', async () => {
    const { dialog } = renderPane(testClient([work, home]), { platform: 'linux', trayFlashAvailable: false })
    await within(dialog).findByRole('switch', { name: '显示角标' })
    expect(within(dialog).queryByRole('switch', { name: '托盘图标闪烁' })).not.toBeInTheDocument()
    expect(within(dialog).queryByRole('switch', { name: '提醒到期时闪烁托盘图标' })).not.toBeInTheDocument()
    expect(within(dialog).queryByRole('group', { name: '通知快捷操作' })).not.toBeInTheDocument()
  })

  it('configures macOS notification quick actions with star, read, and archive enabled by default', async () => {
    const { client, dialog } = renderPane(testClient([work, home]), { platform: 'macos', trayFlashAvailable: false })
    const group = await within(dialog).findByRole('group', { name: '通知快捷操作' })
    const star = within(group).getByRole('checkbox', { name: '星标' })
    const read = within(group).getByRole('checkbox', { name: '已读' })
    const archive = within(group).getByRole('checkbox', { name: '归档' })
    const del = within(group).getByRole('checkbox', { name: '删除' })

    expect(star).toBeChecked()
    expect(read).toBeChecked()
    expect(archive).toBeChecked()
    expect(del).not.toBeChecked()

    await userEvent.click(del)
    expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, actions: ['star', 'read', 'archive', 'delete'] })
    await waitFor(() => expect(del).toBeChecked())

    await userEvent.click(within(dialog).getByRole('switch', { name: '收到新邮件时提醒我' }))
    await waitFor(() => expect(star).toHaveAttribute('aria-disabled', 'true'))
  })

  it('configures Windows notification quick actions with star, read, and archive enabled by default', async () => {
    const { client, dialog } = renderPane(testClient([work, home]), { platform: 'windows' })
    const group = await within(dialog).findByRole('group', { name: '通知快捷操作' })
    const star = within(group).getByRole('checkbox', { name: '星标' })
    const read = within(group).getByRole('checkbox', { name: '已读' })
    const archive = within(group).getByRole('checkbox', { name: '归档' })
    const del = within(group).getByRole('checkbox', { name: '删除' })

    expect(star).toBeChecked()
    expect(read).toBeChecked()
    expect(archive).toBeChecked()
    expect(del).not.toBeChecked()

    await userEvent.click(del)
    expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, actions: ['star', 'read', 'archive', 'delete'] })
    await waitFor(() => expect(del).toBeChecked())

    await userEvent.click(archive)
    expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, actions: ['star', 'read', 'delete'] })
    await waitFor(() => expect(archive).not.toBeChecked())

    await userEvent.click(within(dialog).getByRole('switch', { name: '收到新邮件时提醒我' }))
    await waitFor(() => expect(star).toHaveAttribute('aria-disabled', 'true'))
  })

  it('sends a test notification and says whether it went out', async () => {
    const { client, dialog } = renderPane()
    await userEvent.click(await within(dialog).findByRole('button', { name: '发送测试通知' }))
    expect(client.testNotification).toHaveBeenCalledTimes(1)
    expect(await within(dialog).findByText('已发送')).toBeInTheDocument()

    client.testNotification.mockRejectedValueOnce(new Error('denied'))
    await userEvent.click(within(dialog).getByRole('button', { name: '发送测试通知' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('发送失败')
  })

  it('adapts notification controls for the Web host without desktop sound selectors', async () => {
    hostSupports.mockImplementation(() => false)
    try {
      const { dialog } = renderPane()
      await within(dialog).findByRole('switch', { name: '显示通知内容' })
      expect(within(dialog).getByText('浏览器通知权限')).toBeInTheDocument()
      expect(within(dialog).getByText('标签页未读提示')).toBeInTheDocument()
      expect(within(dialog).queryByRole('button', { name: '发送测试通知' })).not.toBeInTheDocument()
      expect(within(dialog).queryByRole('button', { name: '试听' })).not.toBeInTheDocument()
      expect(within(dialog).queryByRole('combobox', { name: '提示音' })).not.toBeInTheDocument()
      expect(within(dialog).getByRole('combobox', { name: '新邮件通知范围' })).toBeInTheDocument()
    } finally {
      hostSupports.mockImplementation(() => true)
    }
  })

  it('puts the previous value back when saving fails', async () => {
    const client = testClient([work, home])
    client.updateSettings.mockRejectedValueOnce(new Error('disk full'))
    const { dialog } = renderPane(client)
    const preview = await within(dialog).findByRole('switch', { name: '显示通知内容' })
    await userEvent.click(preview)
    await waitFor(() => expect(preview).toBeChecked())
    const group = within(dialog).getByRole('group', { name: '新邮件通知' })
    expect(within(group).getByRole('alert')).toHaveTextContent('设置保存失败')
    await userEvent.click(preview)
    await waitFor(() => expect(preview).not.toBeChecked())
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
  })

  it('switches notification scope between all, mainList, and priorityOnly while keeping priorityOnly synced', async () => {
    const { client, dialog } = renderPane(testClient([work, home]))
    const scopeTrigger = await within(dialog).findByRole('combobox', { name: '新邮件通知范围' })
    expect(scopeTrigger).toHaveTextContent('全部新邮件')

    await userEvent.click(scopeTrigger)
    await userEvent.click(await screen.findByRole('option', { name: '仅主列表新邮件' }))
    await waitFor(() => expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, scope: 'mainList', priorityOnly: false }))

    await userEvent.click(scopeTrigger)
    await userEvent.click(await screen.findByRole('option', { name: '仅优先发件人' }))
    await waitFor(() => expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, scope: 'priorityOnly', priorityOnly: true }))
  })

  it('shows muted sender count and jumps straight to the Contacts muted tab, including repeated jumps', async () => {
    const client = testClient([work, home])
    client.listFolders.mockResolvedValue([])
    const first = render(<SettingsDialog client={client} target={{ section: 'notifications' }} onClose={() => undefined} />)
    const firstDialog = screen.getByRole('dialog', { name: '设置' })
    expect(await within(firstDialog).findByText('为特定发件人单独关闭新邮件通知。')).toBeInTheDocument()
    first.unmount()

    await client.updateSettings({
      notifications: { ...DEFAULT_NOTIFICATIONS, mutedSenders: ['digest@example.com', 'alerts@example.com'] },
    })
    const { rerender } = render(<SettingsDialog client={client} target={{ section: 'notifications' }} onClose={() => undefined} />)
    const dialog = screen.getByRole('dialog', { name: '设置' })
    expect(await within(dialog).findByText('已静音 2 位发件人的新邮件通知。')).toBeInTheDocument()

    await userEvent.click(within(dialog).getByRole('button', { name: '管理静音发件人' }))
    expect(await within(dialog).findByRole('heading', { name: '规则' })).toBeInTheDocument()
    expect(await within(dialog).findByRole('tab', { name: /静音通知/ })).toHaveAttribute('aria-selected', 'true')

    // Switch away to Priority while ContactsPane remains mounted, then re-target muted externally.
    await userEvent.click(within(dialog).getByRole('tab', { name: /优先/ }))
    expect(within(dialog).getByRole('tab', { name: /优先/ })).toHaveAttribute('aria-selected', 'true')
    rerender(<SettingsDialog client={client} target={{ section: 'contacts', contactsTab: 'muted' }} onClose={() => undefined} />)
    expect(await within(dialog).findByRole('tab', { name: /静音通知/ })).toHaveAttribute('aria-selected', 'true')
  })

  it('explains per-account notification muting and toggles mutedAccounts', async () => {
    const { client, dialog } = renderPane(testClient([work, home]))
    expect(await within(dialog).findByText('关闭后，该账号的新邮件将不再弹出系统通知、提醒验证码或触发托盘闪烁。')).toBeInTheDocument()
    expect(within(dialog).getByText('仅控制未读角标统计哪些账号，不会静音新邮件系统通知。')).toBeInTheDocument()
    const byAccount = within(dialog).getByRole('group', { name: '按账号' })
    const workSwitch = within(byAccount).getByRole('switch', { name: /工作/ })
    expect(workSwitch).toBeChecked()
    await userEvent.click(workSwitch)
    await waitFor(() => expect(lastNotifications(client)).toEqual({ ...DEFAULT_NOTIFICATIONS, mutedAccounts: [work.id] }))
  })
})
