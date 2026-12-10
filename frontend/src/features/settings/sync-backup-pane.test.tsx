import { render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { SyncBackupPane } from './sync-backup-pane'

describe('SyncBackupPane', () => {
  it('renders 3 motty-style sections, defaults secrets sync to off, and opens provider modals cleanly', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    expect(await screen.findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')
    expect(screen.getByText('备份文件')).toBeInTheDocument()
    expect(screen.getByText('云同步')).toBeInTheDocument()
    expect(screen.getByText('同步内容')).toBeInTheDocument()

    // Sensitive credentials switch MUST default to off.
    const secretsSwitch = screen.getByRole('switch', { name: /同步敏感凭据/ })
    expect(secretsSwitch).toHaveAttribute('aria-checked', 'false')

    // All 7 provider buttons render cleanly
    for (const label of ['WebDAV', 'S3', 'GitHub', 'Gitee', 'Gitea', 'GitLab', 'CNB']) {
      expect(screen.getByRole('button', { name: label })).toBeInTheDocument()
    }

    // Opening GitHub modal shows GitHub Gist fields + API URL + gh CLI hint, without self-hosted HTTP/cert options.
    await userEvent.click(screen.getByRole('button', { name: 'GitHub' }))
    expect(await screen.findByText('GitHub Gist 代码片段')).toBeInTheDocument()
    expect(screen.getByLabelText('访问令牌（Token）')).toHaveAttribute(
      'placeholder',
      '留空则使用 GitHub CLI（gh）',
    )
    expect(screen.getByLabelText('API 地址（可选）')).toBeInTheDocument()
    expect(screen.getByLabelText('同步密码')).toBeInTheDocument()
    expect(screen.queryByLabelText('服务器地址')).not.toBeInTheDocument()
    expect(screen.queryByText('信任指定服务器证书')).not.toBeInTheDocument()
  })

  it('supports GitHub CLI empty-token setup, self-hosted Gitea danger gating, and CNB repository setup', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    // 1. GitHub Gist with empty token -> saves without credential and shows `GitHub Gist (gh)` summary.
    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await userEvent.type(await screen.findByLabelText('同步密码'), 'gh-cli-passphrase')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))
    expect(screen.getByText(/GitHub Gist \(gh\)/)).toBeInTheDocument()

    // 2. Gitea modal hides danger options on official default host, reveals HTTP danger switch on custom http:// host.
    await userEvent.click(screen.getByRole('button', { name: 'Gitea' }))
    expect(await screen.findByText('Gitea 仓库')).toBeInTheDocument()
    expect(screen.queryByText('信任指定服务器证书')).not.toBeInTheDocument()
    expect(screen.queryByRole('switch', { name: /允许不加密的 HTTP 连接/ })).not.toBeInTheDocument()

    await userEvent.type(screen.getByLabelText('服务器地址（可选）'), 'http://git.lan:3000')
    expect(await screen.findByRole('switch', { name: /允许不加密的 HTTP 连接/ })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '取消' }))

    // 3. CNB repository setup saves repo + filePath and displays repository summary.
    await userEvent.click(screen.getByRole('button', { name: 'CNB' }))
    expect(await screen.findByText('CNB 仓库')).toBeInTheDocument()
    await userEvent.type(screen.getByLabelText('访问令牌（Token）'), 'cnb_secret_tok')
    await userEvent.type(screen.getByLabelText('仓库'), 'alice/mailx-backup')
    await userEvent.type(screen.getByLabelText('同步密码'), 'cnb-vault-pass')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(screen.getByText(/备份保存在 CNB/)).toBeInTheDocument())
    expect(screen.getByText('alice/mailx-backup (mailx/mailx-sync.v1.json)')).toBeInTheDocument()
  })

  it('requires explicit confirmation before enabling unencrypted HTTP inside WebDAV setup modal', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'WebDAV' }))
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

  it('completes one-step provider setup, runs sync now and restore from remote, and handles local .mailxbak backup', async () => {
    const client = createMockClient()
    const restoreSpy = vi.spyOn(client, 'e2eeSyncRestoreFromRemote')
    render(<SyncBackupPane client={client} />)

    // One-step GitHub Gist setup: token + passphrase -> Save chains saveConfig + setupOrUnlock.
    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await userEvent.type(await screen.findByLabelText('访问令牌（Token）'), 'ghp_test_token')
    await userEvent.type(screen.getByLabelText('同步密码'), 'my-strong-passphrase')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))

    // Run immediate sync
    await userEvent.click(screen.getByRole('button', { name: '立即同步' }))
    expect(await screen.findByText('已完成加密同步。')).toBeInTheDocument()

    // Restore from remote requires destructive confirmation modal before invoking RPC.
    await userEvent.click(screen.getByRole('button', { name: '从远端恢复' }))
    expect(await screen.findByText(/会用服务器上的备份替换本机选定的同步内容/)).toBeInTheDocument()
    const confirmButtons = screen.getAllByRole('button', { name: '恢复' })
    await userEvent.click(confirmButtons[confirmButtons.length - 1])
    await waitFor(() => expect(restoreSpy).toHaveBeenCalledOnce())
    expect(await screen.findByText(/已从云端同步库恢复本机配置/)).toBeInTheDocument()

    // Top-card local `.mailxbak` export dialog
    await userEvent.click(screen.getByRole('button', { name: '导出' }))
    const passInput = await screen.findByPlaceholderText('输入备份加密密码')
    const confirmInput = screen.getByPlaceholderText('再次输入以确认')
    await userEvent.type(passInput, 'backup-secret-1')
    await userEvent.type(confirmInput, 'backup-secret-1')
    await userEvent.click(screen.getByRole('button', { name: '导出备份…' }))
    expect(await screen.findByText('加密备份文件已导出。')).toBeInTheDocument()

    // Top-card local `.mailxbak` restore dialog shows decoupled source appVersion, source kind & device ID
    await userEvent.click(screen.getByRole('button', { name: '恢复' }))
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
