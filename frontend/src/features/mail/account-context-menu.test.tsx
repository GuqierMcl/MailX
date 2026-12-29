import { fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

async function renderWorkbench(navCollapsed = false) {
  const client = createMockClient()
  if (navCollapsed) await client.updateSettings({ layout: { navCollapsed: true } })
  const refreshSync = vi.spyOn(client, 'refreshSync')
  const createDraft = vi.spyOn(client, 'createDraft')
  const updateProfile = vi.spyOn(client, 'updateProfile')
  render(withTitleBar(<Workbench client={client} />))
  await screen.findByRole('list', { name: '邮件列表' })
  return {
    client,
    refreshSync,
    createDraft,
    updateProfile,
    nav: within(screen.getByRole('navigation', { name: '邮箱导航' })),
  }
}

describe('sidebar account context menu', () => {
  it('syncs, composes from account, copies address, changes color, and opens account settings from the expanded sidebar', async () => {
    const user = userEvent.setup()
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })

    const { client, refreshSync, createDraft, updateProfile, nav } = await renderWorkbench(false)
    const [work, personal] = await client.listAccounts()
    const row = nav.getByRole('button', { name: work.displayName })

    // 1. Sync now
    fireEvent.contextMenu(row)
    const menu = await screen.findByRole('menu', { name: `${work.displayName} 的邮箱菜单` })
    await user.click(within(menu).getByRole('menuitem', { name: '立即同步' }))
    expect(refreshSync).toHaveBeenCalledWith(work.id)

    // 2. Compose from a specific (non-first) account
    const personalRow = nav.getByRole('button', { name: personal.displayName })
    fireEvent.contextMenu(personalRow)
    const personalMenu = await screen.findByRole('menu', { name: `${personal.displayName} 的邮箱菜单` })
    await user.click(within(personalMenu).getByRole('menuitem', { name: '用此邮箱写邮件' }))
    await waitFor(() => expect(createDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: personal.id })))

    // 3. Copy email address
    fireEvent.contextMenu(row)
    const copyMenu = await screen.findByRole('menu', { name: `${work.displayName} 的邮箱菜单` })
    await user.click(within(copyMenu).getByRole('menuitem', { name: '复制邮箱地址' }))
    expect(writeText).toHaveBeenCalledWith(work.emailAddress)

    // 4. Change identification color via submenu
    fireEvent.contextMenu(row)
    const colorMenu = await screen.findByRole('menu', { name: `${work.displayName} 的邮箱菜单` })
    await user.click(within(colorMenu).getByRole('menuitem', { name: '标识颜色' }))
    const redOption = await screen.findByRole('menuitemradio', { name: '红' })
    fireEvent.click(redOption)
    await waitFor(() => expect(updateProfile).toHaveBeenCalledWith({
      accountId: work.id,
      profile: {
        displayName: work.displayName,
        color: '#dc2626',
        senderName: work.senderName,
        useProviderIcon: work.useProviderIcon,
        syncWindow: work.syncWindow,
        syncInterval: work.syncInterval,
        offlineWindow: work.offlineWindow,
      },
    }))

    // 5. Open account settings pre-selected on the right-clicked account
    fireEvent.contextMenu(personalRow)
    const settingsMenu = await screen.findByRole('menu', { name: `${personal.displayName} 的邮箱菜单` })
    await user.click(within(settingsMenu).getByRole('menuitem', { name: '邮箱设置…' }))
    const dialog = await screen.findByRole('dialog')
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue(personal.displayName)
  })

  it('opens the same account context menu from the collapsed icon rail without triggering the folder dropdown', async () => {
    const user = userEvent.setup()
    const { client, refreshSync, nav } = await renderWorkbench(true)
    const [work] = await client.listAccounts()

    const railButton = nav.getByRole('button', { name: new RegExp(`^${work.displayName}`) })
    fireEvent.contextMenu(railButton)
    const menu = await screen.findByRole('menu', { name: `${work.displayName} 的邮箱菜单` })
    expect(within(menu).getByRole('menuitem', { name: '立即同步' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '用此邮箱写邮件' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '复制邮箱地址' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '标识颜色' })).toBeInTheDocument()
    expect(within(menu).getByRole('menuitem', { name: '邮箱设置…' })).toBeInTheDocument()

    await user.click(within(menu).getByRole('menuitem', { name: '立即同步' }))
    expect(refreshSync).toHaveBeenCalledWith(work.id)
  })
})
