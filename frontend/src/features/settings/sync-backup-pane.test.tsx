import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { MailxClientError } from '@/lib/mailx-client'
import { SyncBackupPane } from './sync-backup-pane'

const clipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, 'clipboard')

afterEach(() => {
  if (clipboardDescriptor) Object.defineProperty(navigator, 'clipboard', clipboardDescriptor)
  else Reflect.deleteProperty(navigator, 'clipboard')
})

describe('SyncBackupPane', () => {
  it('renders 3 motty-style sections, defaults secrets sync to off, and opens provider modals cleanly', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    expect(await screen.findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')
    expect(screen.getByText('备份文件')).toBeInTheDocument()
    expect(screen.getByText('云同步')).toBeInTheDocument()
    expect(screen.getByText('同步内容')).toBeInTheDocument()

    // Sensitive credentials and network routes switches MUST default to off.
    const secretsSwitch = screen.getByRole('switch', { name: /同步敏感凭据/ })
    expect(secretsSwitch).toHaveAttribute('aria-checked', 'false')
    const networkRoutesSwitch = screen.getByRole('switch', { name: /网络与代理设置/ })
    expect(networkRoutesSwitch).toHaveAttribute('aria-checked', 'false')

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

    // 1. GitHub Gist with empty token -> saves without credential, opens first-setup recovery key dialog, and shows `GitHub Gist (gh)` summary.
    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await userEvent.type(await screen.findByLabelText('同步密码'), 'gh-cli-passphrase')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('请保存同步恢复密钥')).toBeInTheDocument()
    const firstRecoveryDialog = screen.getByTestId('e2ee-recovery-words').closest<HTMLElement>('[role="dialog"]')
    if (!firstRecoveryDialog) throw new Error('first setup recovery dialog missing')
    await userEvent.click(within(firstRecoveryDialog).getByRole('button', { name: '完成' }))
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

    // One-step GitHub Gist setup: token + passphrase -> Save chains saveConfig + setupOrUnlock and presents recovery key.
    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await userEvent.type(await screen.findByLabelText('访问令牌（Token）'), 'ghp_test_token')
    await userEvent.type(screen.getByLabelText('同步密码'), 'my-strong-passphrase')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('请保存同步恢复密钥')).toBeInTheDocument()
    const firstRecoveryDialog = screen.getByTestId('e2ee-recovery-words').closest<HTMLElement>('[role="dialog"]')
    if (!firstRecoveryDialog) throw new Error('first setup recovery dialog missing')
    await userEvent.click(within(firstRecoveryDialog).getByRole('button', { name: '完成' }))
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

  it('shows, copies and saves the sync recovery key, and resets a forgotten passphrase with it', async () => {
    const client = createMockClient()
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    const recoverySpy = vi.spyOn(client, 'e2eeSyncRecoveryKey')
    const saveSpy = vi.spyOn(client, 'saveSyncRecoveryKey')
    const resetSpy = vi.spyOn(client, 'e2eeSyncResetPassphrase')
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await userEvent.type(await screen.findByLabelText('同步密码'), 'vault-pass-1')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('请保存同步恢复密钥')).toBeInTheDocument()
    const initRecoveryDialog = screen.getByTestId('e2ee-recovery-words').closest<HTMLElement>('[role="dialog"]')
    if (!initRecoveryDialog) throw new Error('first setup recovery dialog missing')
    await userEvent.click(within(initRecoveryDialog).getByRole('button', { name: '完成' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))

    // Viewing the words needs the passphrase first.
    await userEvent.click(screen.getByRole('button', { name: '查看恢复密钥' }))
    expect(await screen.findByText('输入当前同步密码以显示恢复密钥。')).toBeInTheDocument()
    expect(screen.queryByTestId('e2ee-recovery-words')).not.toBeInTheDocument()
    await userEvent.type(screen.getByPlaceholderText('输入同步密码'), 'vault-pass-1')
    await userEvent.click(screen.getByRole('button', { name: '显示恢复密钥' }))

    const words = await screen.findByTestId('e2ee-recovery-words')
    expect(recoverySpy).toHaveBeenCalledWith({ passphrase: 'vault-pass-1' })
    expect(words).toHaveTextContent('abandon ability able')
    expect(screen.getByText(/恢复密钥与同步密码同等重要/)).toBeInTheDocument()
    expect(screen.getByText('共 24 个词')).toBeInTheDocument()

    // Copy takes the whole phrase, not just the visible part.
    await userEvent.click(screen.getByRole('button', { name: '复制' }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringMatching(/^abandon ability .* actual$/)))
    expect(await screen.findByRole('button', { name: '已复制' })).toBeInTheDocument()

    // Saving writes the same phrase with its explanation.
    await userEvent.click(screen.getByRole('button', { name: '保存为文件' }))
    await waitFor(() => expect(saveSpy).toHaveBeenCalledOnce())
    expect(saveSpy.mock.calls[0][0]).toContain('MailX 同步恢复密钥')
    expect(saveSpy.mock.calls[0][0]).toContain('actual')
    expect(await screen.findByText('恢复密钥已保存到你选择的位置。')).toBeInTheDocument()
    const recoveryDialog = screen.getByTestId('e2ee-recovery-words').closest<HTMLElement>('[role="dialog"]')
    if (!recoveryDialog) throw new Error('recovery dialog missing')
    await userEvent.click(within(recoveryDialog).getByRole('button', { name: '完成' }))

    // Locking the device then forgetting the passphrase leads to the reset dialog.
    await userEvent.click(screen.getByRole('button', { name: '锁定本机' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('待解锁'))
    await userEvent.click(screen.getByRole('button', { name: '解锁' }))
    await userEvent.click(await screen.findByRole('button', { name: '忘记同步密码？' }))
    const keyBox = await screen.findByLabelText('恢复密钥')
    await userEvent.type(keyBox, 'abandon ability able')
    await userEvent.type(screen.getAllByPlaceholderText('新的同步密码')[0], 'vault-pass-2')
    const confirm = screen.getByPlaceholderText('再次输入以确认')
    await userEvent.type(confirm, 'vault-pass-2')
    await userEvent.click(screen.getByRole('button', { name: '重设同步密码' }))
    await waitFor(() => expect(resetSpy).toHaveBeenCalledOnce())
    expect(resetSpy.mock.calls[0][0]).toEqual({
      recoveryKey: 'abandon ability able',
      newPassphrase: 'vault-pass-2',
    })
    expect(await screen.findByText('同步密码已重设，本机保持解锁。')).toBeInTheDocument()
  })

  it('opens a .mailxbak archive with its recovery key instead of the passphrase', async () => {
    const client = createMockClient()
    const previewSpy = vi.spyOn(client, 'e2eeBackupPreview')
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: '恢复' }))
    await userEvent.click(await screen.findByRole('radio', { name: '恢复密钥' }))
    await userEvent.type(screen.getByLabelText('恢复密钥'), 'abandon ability able')
    await userEvent.click(screen.getByRole('button', { name: '解密并预览' }))
    await waitFor(() => expect(previewSpy).toHaveBeenCalledOnce())
    expect(previewSpy.mock.calls[0][0]).toEqual({
      backupToken: 'mock-backup-token-1',
      recoveryKey: 'abandon ability able',
    })
    expect(await screen.findByTestId('e2ee-preview-meta')).toBeInTheDocument()
  })

  it('rolls back half-saved config on failed initial setup without duplicating error text', async () => {
    const client = createMockClient()
    const disconnectSpy = vi.spyOn(client, 'e2eeSyncDisconnect')
    vi.spyOn(client, 'e2eeSyncSetupOrUnlock').mockRejectedValueOnce(
      new MailxClientError({
        code: 'syncDirectoryMissing',
        message: '远端父目录不存在且服务端不允许自动创建，请先在网盘网页或客户端中手动创建该文件夹。',
        field: null,
      }),
    )
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'WebDAV' }))
    await userEvent.type(await screen.findByLabelText('服务器地址'), 'https://dav.jianguoyun.com/dav/')
    expect(await screen.findByTestId('e2ee-webdav-jianguoyun-hint')).toHaveTextContent('第三方应用密码')

    await userEvent.type(screen.getByLabelText('同步密码'), 'first-pass-123')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => expect(disconnectSpy).toHaveBeenCalledOnce())
    const matches = await screen.findAllByText(
      '远端父目录不存在且服务端不允许自动创建，请先在网盘网页或客户端中手动创建该文件夹。',
    )
    expect(matches).toHaveLength(1)

    // Closing the modal leaves the page cleanly in 未配置 instead of 待解锁.
    await userEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(await screen.findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')
  })

  it('requires confirm passphrase when testConnection reports empty remote and defaults S3 to us-east-1 + pathStyle', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'S3' }))
    const regionInput = await screen.findByLabelText('Region')
    expect(regionInput).toHaveAttribute('placeholder', 'us-east-1')
    expect(regionInput).toHaveValue('')
    expect(screen.getByRole('switch', { name: /Path-Style/ })).toHaveAttribute('aria-checked', 'true')

    await userEvent.type(screen.getByLabelText('Endpoint 地址'), 'https://s3.example.com')
    await userEvent.type(screen.getByLabelText('Bucket'), 'mailx-vault')
    await userEvent.type(screen.getByLabelText('Access Key ID'), 'ak_123')

    // Probing an empty remote switches passphrase field to new-vault creation with confirmation.
    await userEvent.click(screen.getByRole('button', { name: '测试连接' }))
    expect(await screen.findByText('连接成功，远端尚未初始化同步库。')).toBeInTheDocument()
    const newPassInput = await screen.findByLabelText('设置同步密码')
    const confirmInput = screen.getByLabelText('确认同步密码')
    const saveBtn = screen.getByRole('button', { name: '保存' })

    await userEvent.type(newPassInput, 'brand-new-pass')
    await userEvent.type(confirmInput, 'wrong-confirm')
    expect(screen.getByText('两次输入的同步密码不一致。')).toBeInTheDocument()
    expect(saveBtn).toBeDisabled()

    await userEvent.clear(confirmInput)
    await userEvent.type(confirmInput, 'brand-new-pass')
    expect(saveBtn).toBeEnabled()
  })
})
