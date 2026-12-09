import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { SyncBackupPane } from './sync-backup-pane'

describe('SyncBackupPane', () => {
  it('renders status, defaults secrets sync to off, and switches backends cleanly', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    expect(await screen.findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')

    // Sensitive credentials switch MUST default to off.
    const secretsSwitch = screen.getByRole('switch', { name: /同步敏感凭据/ })
    expect(secretsSwitch).toHaveAttribute('aria-checked', 'false')

    // WebDAV shows Server URL; switching to GitHub Gist hides WebDAV HTTP/cert options.
    expect(screen.getByLabelText('服务器地址')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('radio', { name: 'GitHub Gist' }))
    expect(screen.queryByLabelText('服务器地址')).not.toBeInTheDocument()
    expect(screen.getByLabelText('访问令牌（Token）')).toBeInTheDocument()
    expect(screen.queryByText('信任指定服务器证书')).not.toBeInTheDocument()
  })

  it('requires explicit confirmation before enabling unencrypted HTTP on self-hosted WebDAV', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    const urlInput = await screen.findByLabelText('服务器地址')
    await userEvent.type(urlInput, 'http://192.168.1.5/dav/')

    const httpSwitch = await screen.findByRole('switch', { name: /允许不加密的 HTTP 连接/ })
    expect(httpSwitch).toHaveAttribute('aria-checked', 'false')

    await userEvent.click(httpSwitch)
    // Confirmation dialog appears; switch stays off until user confirms.
    expect(await screen.findByText('确认允许不加密 HTTP 连接')).toBeInTheDocument()
    expect(httpSwitch).toHaveAttribute('aria-checked', 'false')

    await userEvent.click(screen.getByRole('button', { name: '我了解风险，确认开启' }))
    await waitFor(() => expect(httpSwitch).toHaveAttribute('aria-checked', 'true'))
    expect(screen.getByTestId('e2ee-dangerous-badge')).toBeInTheDocument()
  })

  it('saves config, unlocks vault, and runs local encrypted backup export/import flows', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    await userEvent.type(await screen.findByLabelText('服务器地址'), 'https://dav.example.com/dav/')
    await userEvent.click(screen.getByRole('button', { name: '保存配置' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('待解锁'))

    // Initialize vault with passphrase
    await userEvent.type(screen.getByLabelText('同步密码'), 'my-strong-passphrase')
    await userEvent.type(screen.getByLabelText('确认同步密码'), 'my-strong-passphrase')
    await userEvent.click(screen.getByRole('button', { name: '启用加密同步' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))

    // Run immediate sync
    await userEvent.click(screen.getByRole('button', { name: '立即同步' }))
    expect(await screen.findByText('已完成加密同步。')).toBeInTheDocument()

    // Local `.mailxbak` export dialog
    await userEvent.click(screen.getByRole('button', { name: '导出备份…' }))
    const passInput = await screen.findByPlaceholderText('输入备份加密密码')
    const confirmInput = screen.getByPlaceholderText('再次输入以确认')
    await userEvent.type(passInput, 'backup-secret-1')
    await userEvent.type(confirmInput, 'backup-secret-1')
    const exportButtons = screen.getAllByRole('button', { name: '导出备份…' })
    await userEvent.click(exportButtons[exportButtons.length - 1])
    expect(await screen.findByText('加密备份文件已导出。')).toBeInTheDocument()

    // Local `.mailxbak` restore dialog shows decoupled source appVersion, source kind & device ID
    await userEvent.click(screen.getByRole('button', { name: '选择备份文件…' }))
    const restorePass = await screen.findByPlaceholderText('输入备份加密密码')
    await userEvent.type(restorePass, 'backup-secret-1')
    await userEvent.click(screen.getByRole('button', { name: '解密并预览' }))
    const previewMeta = await screen.findByTestId('e2ee-preview-meta')
    expect(previewMeta).toHaveTextContent('MailX v0.8.0')
    expect(previewMeta).toHaveTextContent('手动加密备份')
    expect(previewMeta).toHaveTextContent('dev_mock0001')
    await userEvent.click(screen.getByRole('button', { name: '确认恢复' }))
    expect(await screen.findByText(/已从加密备份恢复 5 条配置记录/)).toBeInTheDocument()
  })
})
