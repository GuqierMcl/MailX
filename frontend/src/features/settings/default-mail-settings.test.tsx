import { act, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { MailxClientError } from '@/lib/mailx-client'
import { DefaultMailSettings } from './default-mail-settings'

describe('default email app settings', () => {
  it('shows set-default button when not default and updates to current default on direct set', async () => {
    const client = testClient()
    render(<DefaultMailSettings client={client} />)
    const button = await screen.findByRole('button', { name: '设为默认' })
    await waitFor(() => expect(button).toBeEnabled())
    await userEvent.click(button)
    expect(client.setDefaultMailClient).toHaveBeenCalledOnce()
    expect(await screen.findByText('已设为默认')).toBeInTheDocument()
  })

  it('opens system settings with a guidance note on Windows and refreshes on window focus', async () => {
    const client = testClient()
    client.getDefaultMailClient.mockResolvedValue({
      isDefault: false,
      available: true,
      opensSystemSettings: true,
    })
    client.setDefaultMailClient.mockResolvedValue({
      isDefault: false,
      available: true,
      opensSystemSettings: true,
    })
    render(<DefaultMailSettings client={client} />)
    const button = await screen.findByRole('button', { name: '在系统设置中设为默认…' })
    await waitFor(() => expect(button).toBeEnabled())
    await userEvent.click(button)
    expect(await screen.findByText(/已在系统设置中打开/)).toBeInTheDocument()

    client.getDefaultMailClient.mockResolvedValue({
      isDefault: true,
      available: true,
      opensSystemSettings: true,
    })
    act(() => { window.dispatchEvent(new Event('focus')) })
    expect(await screen.findByText('已设为默认')).toBeInTheDocument()
    expect(screen.queryByText(/已在系统设置中打开/)).not.toBeInTheDocument()
  })

  it('reports unreadable status as unknown and allows retry', async () => {
    const client = testClient()
    client.getDefaultMailClient.mockRejectedValue(new Error('OS error'))
    render(<DefaultMailSettings client={client} />)
    expect(await screen.findByText('当前状态无法确认。')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '设为默认' })).toBeDisabled()
    client.getDefaultMailClient.mockResolvedValue({
      isDefault: true,
      available: true,
      opensSystemSettings: false,
    })
    await userEvent.click(screen.getByRole('button', { name: '重试' }))
    expect(await screen.findByText('已设为默认')).toBeInTheDocument()
  })

  it('re-reads actual state after a failed update and displays controlled error text', async () => {
    const client = testClient()
    client.setDefaultMailClient.mockImplementation(async () => {
      client.getDefaultMailClient.mockResolvedValue({
        isDefault: false,
        available: true,
        opensSystemSettings: false,
      })
      throw new MailxClientError({ code: 'storageUnavailable', field: 'defaultMail', message: '/private/raw OS path' })
    })
    render(<DefaultMailSettings client={client} />)
    const button = await screen.findByRole('button', { name: '设为默认' })
    await waitFor(() => expect(button).toBeEnabled())
    await userEvent.click(button)
    expect(await screen.findByText('无法更改默认邮件应用')).toBeInTheDocument()
    expect(screen.queryByText(/raw OS path/)).not.toBeInTheDocument()

    // Once the user completes the change in OS Settings and focuses the window,
    // the stale mutation error disappears.
    client.getDefaultMailClient.mockResolvedValue({
      isDefault: true,
      available: true,
      opensSystemSettings: false,
    })
    act(() => { window.dispatchEvent(new Event('focus')) })
    expect(await screen.findByText('已设为默认')).toBeInTheDocument()
    expect(screen.queryByText('无法更改默认邮件应用')).not.toBeInTheDocument()
  })

  it('disables registration action when unavailable in development or preview', async () => {
    const client = testClient()
    client.getDefaultMailClient.mockResolvedValue({
      isDefault: false,
      available: false,
      opensSystemSettings: false,
    })
    render(<DefaultMailSettings client={client} />)
    expect(await screen.findByText(/请在安装后的 MailX 中设置默认邮件应用/)).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '设为默认' })).toBeDisabled()
  })
})
