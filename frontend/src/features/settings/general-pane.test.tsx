import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { LifecycleContext } from '@/features/lifecycle/lifecycle-context'
import type { LifecycleClient, LifecycleSnapshot } from '@/features/lifecycle/lifecycle-client'
import { GeneralPane } from './general-pane'

// jsdom has no Tauri webview; each test says which shell it wants to present.
const hostSupports = vi.hoisted(() => vi.fn((): boolean => true))
vi.mock('@/lib/host', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/host')>()), supports: hostSupports }))

function show(patch: Partial<LifecycleSnapshot> = {}, desktop = true) {
  hostSupports.mockImplementation(() => desktop)
  const client = testClient()
  const lifecycle: LifecycleClient = {
    getSnapshot: vi.fn(), onSnapshot: vi.fn(), resolveClose: vi.fn(),
    quit: vi.fn().mockResolvedValue(undefined), cancelQuit: vi.fn(), confirmQuit: vi.fn(),
    confirmBackgroundRelease: vi.fn(), cancelBackgroundRelease: vi.fn(),
    onDesktopAction: vi.fn(), setDesktopReady: vi.fn(),
  }
  const snapshot: LifecycleSnapshot = { revision: 0, platform: 'windows', backgroundAvailable: true, badgeAvailable: true, trayFlashAvailable: true, closeRequestId: null, releaseRequestId: null, quitRequestId: null, quitting: false, quitTimedOut: false, ...patch }
  render(<LifecycleContext.Provider value={{ client: lifecycle, snapshot }}><GeneralPane client={client} /></LifecycleContext.Provider>)
  return { client, lifecycle }
}

describe('general window behavior settings', () => {
  it('defaults to asking and saves a close preference while preserving other general settings', async () => {
    const { client, lifecycle } = show()
    const select = await screen.findByRole('combobox', { name: '关闭主窗口时' })
    await waitFor(() => expect(select).not.toBeDisabled())
    expect(select).toHaveTextContent('每次询问')
    await userEvent.click(select)
    await userEvent.click(await screen.findByRole('option', { name: '最小化到系统托盘' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'background', releaseUiInBackground: false, showMenuBarIcon: true, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } }))
    expect(lifecycle.resolveClose).not.toHaveBeenCalled()
    expect(lifecycle.quit).not.toHaveBeenCalled()
    await waitFor(() => expect(select).not.toBeDisabled())
    await userEvent.click(select)
    await userEvent.click(await screen.findByRole('option', { name: '每次询问' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: true, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } }))
  })

  it('saves which page opens at startup', async () => {
    const { client } = show()
    const group = await screen.findByRole('radiogroup', { name: '启动时打开' })
    const inbox = within(group).getByRole('radio', { name: '收件箱' })
    await waitFor(() => expect(inbox).not.toBeDisabled())
    expect(inbox).toBeChecked()
    await userEvent.click(within(group).getByRole('radio', { name: '此刻' }))
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: true, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'now', downloadDirectory: null, askDownloadLocation: true } }))
  })

  it('toggles releasing UI memory in background and disables it when background is unavailable', async () => {
    const { client } = show()
    const toggle = await screen.findByRole('switch', { name: '后台节能模式' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).not.toBeChecked()
    await userEvent.click(toggle)
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: true, showMenuBarIcon: true, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } }))
  })

  it('keeps Linux graphics compatibility off by default and independent of tray availability', async () => {
    const { client } = show({ platform: 'linux', backgroundAvailable: false })
    const toggle = await screen.findByRole('switch', { name: '图形兼容模式' })
    await waitFor(() => expect(toggle).not.toHaveAttribute('aria-disabled', 'true'))
    expect(toggle).not.toBeChecked()
    expect(screen.getByText(/完全退出并重新启动 MailX/)).toBeInTheDocument()
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ general: expect.objectContaining({ linuxGraphicsCompatibility: true, releaseUiInBackground: false }) })
    await userEvent.click(toggle)
    await waitFor(() => expect(toggle).not.toBeChecked())
    expect(client.updateSettings).toHaveBeenLastCalledWith({ general: expect.objectContaining({ linuxGraphicsCompatibility: false }) })
  })

  it.each(['windows', 'macos'] as const)('hides Linux graphics compatibility on %s', async platform => {
    show({ platform })
    await screen.findByRole('switch', { name: '后台节能模式' })
    expect(screen.queryByRole('switch', { name: '图形兼容模式' })).not.toBeInTheDocument()
  })

  it('disables background hiding when Linux has no available tray', async () => {
    show({ platform: 'linux', backgroundAvailable: false })
    const select = await screen.findByRole('combobox', { name: '关闭主窗口时' })
    await waitFor(() => expect(select).not.toBeDisabled())
    expect(screen.getByText(/当前无法使用系统托盘/)).toBeInTheDocument()
    await userEvent.click(select)
    expect(await screen.findByRole('option', { name: '最小化到系统托盘' })).toHaveAttribute('aria-disabled', 'true')
    expect(screen.getByRole('option', { name: '退出应用' })).not.toHaveAttribute('aria-disabled', 'true')
  })

  it('offers a separate macOS menu bar preference without requiring it for background activity', async () => {
    const { client } = show({ platform: 'macos' })
    const toggle = await screen.findByRole('switch', { name: '在菜单栏显示 MailX' })
    await waitFor(() => expect(toggle).not.toBeDisabled())
    expect(toggle).toBeChecked()
    const hideDock = screen.getByRole('switch', { name: '后台运行时从 Dock 隐藏' })
    const unreadCount = screen.getByRole('switch', { name: '在菜单栏显示未读邮件数' })
    expect(hideDock).not.toBeChecked()
    expect(unreadCount).toBeChecked()
    await userEvent.click(unreadCount)
    await waitFor(() => expect(unreadCount).not.toBeChecked())
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: true, showMenuBarUnreadCount: false, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } }))
    await userEvent.click(unreadCount)
    await waitFor(() => expect(unreadCount).toBeChecked())
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: true, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } }))
    await userEvent.click(hideDock)
    await waitFor(() => expect(hideDock).toBeChecked())
    await userEvent.click(toggle)
    await waitFor(() => expect(hideDock).toHaveAttribute('aria-disabled', 'true'))
    expect(hideDock).not.toBeChecked()
    expect(unreadCount).toHaveAttribute('aria-disabled', 'true')
    expect(unreadCount).not.toBeChecked()
    await waitFor(() => expect(client.updateSettings).toHaveBeenLastCalledWith({ general: { language: 'zh-CN', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: false, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } }))
    await userEvent.click(toggle)
    await waitFor(() => expect(unreadCount).toBeChecked())
    expect(hideDock).not.toBeChecked()
    const select = screen.getByRole('combobox', { name: '关闭主窗口时' })
    await waitFor(() => expect(select).not.toBeDisabled())
    await userEvent.click(select)
    expect(await screen.findByRole('option', { name: '关闭窗口并继续运行' })).toBeInTheDocument()
  })

  it('offers explicit quit even without a tray and bypasses the close choice', async () => {
    const { lifecycle } = show({ platform: 'linux', backgroundAvailable: false })
    await userEvent.click(await screen.findByRole('button', { name: '退出 MailX' }))
    expect(lifecycle.quit).toHaveBeenCalledOnce()
    expect(lifecycle.resolveClose).not.toHaveBeenCalled()
    expect(screen.queryByRole('switch', { name: '在菜单栏显示 MailX' })).not.toBeInTheDocument()
  })

  it('keeps sibling controls enabled while a general setting save is in flight', async () => {
    const { client } = show({ platform: 'macos' })
    const releaseSwitch = await screen.findByRole('switch', { name: '后台节能模式' })
    const menuBarSwitch = screen.getByRole('switch', { name: '在菜单栏显示 MailX' })
    const languageSelect = screen.getByRole('combobox', { name: '语言' })
    await waitFor(() => expect(releaseSwitch).not.toHaveAttribute('aria-disabled', 'true'))

    const originalUpdate = client.updateSettings.getMockImplementation()!
    let releaseSave!: () => void
    client.updateSettings.mockImplementationOnce(async (patch) => {
      await new Promise<void>((resolve) => { releaseSave = resolve })
      return originalUpdate(patch)
    })

    await userEvent.click(releaseSwitch)
    await waitFor(() => expect(client.updateSettings).toHaveBeenCalledTimes(1))
    expect(menuBarSwitch).not.toHaveAttribute('aria-disabled', 'true')
    expect(languageSelect).not.toBeDisabled()
    expect(releaseSwitch).not.toHaveAttribute('aria-disabled', 'true')

    releaseSave()
    await waitFor(() => expect(releaseSwitch).toBeChecked())
  })

  it('hides the autostart group on a browser host', async () => {
    show({}, false)
    await screen.findByRole('combobox', { name: '语言' })
    expect(screen.queryByRole('switch', { name: '开机自启动' })).not.toBeInTheDocument()
    expect(screen.getByText('窗口与后台运行')).toBeInTheDocument()
  })
})
