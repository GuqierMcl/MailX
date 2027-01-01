import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { createMockClient } from '@/lib/mock-client'
import { MailxClientError } from '@/lib/mailx-client'
import type { Account } from '@/generated/accounts'
import { exampleAccount } from '@/features/accounts/test-fixtures'
import { SyncBackupPane } from './sync-backup-pane'

const clipboardDescriptor = Object.getOwnPropertyDescriptor(navigator, 'clipboard')

afterEach(() => {
  if (clipboardDescriptor) Object.defineProperty(navigator, 'clipboard', clipboardDescriptor)
  else Reflect.deleteProperty(navigator, 'clipboard')
})

async function fillNewVaultPassphrase(passphrase: string) {
  await userEvent.type(await screen.findByLabelText('设置同步密码'), passphrase)
  await userEvent.type(screen.getByLabelText('确认同步密码'), passphrase)
}

async function dismissFirstRecoveryDialog() {
  expect(await screen.findByText('请保存同步恢复密钥')).toBeInTheDocument()
  const firstRecoveryDialog = screen.getByTestId('e2ee-recovery-words').closest<HTMLElement>('[role="dialog"]')
  if (!firstRecoveryDialog) throw new Error('first setup recovery dialog missing')
  await userEvent.click(within(firstRecoveryDialog).getByRole('button', { name: '完成' }))
}

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((yes) => { resolve = yes })
  return { promise, resolve }
}

describe('SyncBackupPane', () => {
  it('renders 3 ordered sections (cloud sync first), defaults secrets sync to off, and opens provider modals cleanly', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    expect(await screen.findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')
    const cloudHeading = screen.getByText('云同步')
    const categoriesHeading = screen.getByText('同步内容')
    const backupHeading = screen.getByText('备份文件')
    expect(cloudHeading.compareDocumentPosition(categoriesHeading) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(categoriesHeading.compareDocumentPosition(backupHeading) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()

    // Unconfigured state hides disabled Sync now / Restore from remote buttons.
    expect(screen.queryByRole('button', { name: '立即同步' })).not.toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '从远端恢复' })).not.toBeInTheDocument()

    // Count badge + subgroup headings + local-only strip render cleanly with 6/9 defaults on.
    expect(screen.getByTestId('e2ee-categories-count-badge')).toHaveTextContent('已开启 6 / 9 项')
    expect(screen.getByText('常规配置与个人数据')).toBeInTheDocument()
    expect(screen.getByText('按需跨设备共享（敏感凭据与设备环境）')).toBeInTheDocument()
    expect(screen.getByTestId('e2ee-local-only-strip')).toHaveTextContent('始终仅保存在本机')

    // All 6 regular categories default to on.
    for (const pattern of [
      /邮箱账号与文件夹结构/,
      /联系人与通讯录/,
      /分类、标签与自动化规则/,
      /签名与邮件模板/,
      /应用偏好与工作台视图/,
      /OpenPGP 公钥与加密偏好/,
    ]) {
      expect(screen.getByRole('switch', { name: pattern })).toHaveAttribute('aria-checked', 'true')
    }

    // Sensitive credentials, network routes, and offline cache switches MUST default to off.
    const secretsSwitch = screen.getByRole('switch', { name: /敏感凭据与服务密钥/ })
    expect(secretsSwitch).toHaveAttribute('aria-checked', 'false')
    const networkRoutesSwitch = screen.getByRole('switch', { name: /网络与代理路由/ })
    expect(networkRoutesSwitch).toHaveAttribute('aria-checked', 'false')
    const offlineCacheSwitch = screen.getByRole('switch', { name: /离线下载时间范围/ })
    expect(offlineCacheSwitch).toHaveAttribute('aria-checked', 'false')

    // All 7 provider buttons render cleanly when unconfigured.
    for (const label of ['WebDAV', 'S3', 'GitHub', 'Gitee', 'Gitea', 'GitLab', 'CNB']) {
      expect(screen.getByRole('button', { name: label })).toBeInTheDocument()
    }

    // Opening GitHub modal shows GitHub Gist fields + API URL + gh CLI hint, explicit create/existing vault mode,
    // default auto-sync ON + secrets OFF options, and no self-hosted HTTP/cert options.
    await userEvent.click(screen.getByRole('button', { name: 'GitHub' }))
    expect(await screen.findByText('GitHub Gist 代码片段')).toBeInTheDocument()
    expect(screen.getByLabelText('访问令牌（Token）')).toHaveAttribute(
      'placeholder',
      '留空则使用 GitHub CLI（gh）',
    )
    expect(screen.getByLabelText('API 地址（可选）')).toBeInTheDocument()
    expect(screen.getByRole('radio', { name: '新建加密同步库' })).toBeChecked()
    expect(screen.getByLabelText('设置同步密码')).toBeInTheDocument()
    expect(screen.getByLabelText('确认同步密码')).toBeInTheDocument()
    expect(screen.getByRole('switch', { name: '开启自动同步' })).toHaveAttribute('aria-checked', 'true')
    expect(screen.getByRole('switch', { name: '同步邮箱密码与服务密钥' })).toHaveAttribute('aria-checked', 'false')
    expect(screen.queryByLabelText('服务器地址')).not.toBeInTheDocument()
    expect(screen.queryByText('信任指定服务器证书')).not.toBeInTheDocument()
  })

  it('supports GitHub CLI empty-token setup, switching providers inside Edit modal, self-hosted Gitea danger gating, and CNB setup', async () => {
    const client = createMockClient()
    render(<SyncBackupPane client={client} />)

    // 1. GitHub Gist with empty token -> saves with autoSync=true by default, opens first-setup recovery key dialog, and shows `GitHub Gist (gh)` summary.
    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await fillNewVaultPassphrase('gh-cli-passphrase')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))
    expect(screen.getByText(/GitHub Gist \(gh\)/)).toBeInTheDocument()
    expect(screen.getByRole('switch', { name: /自动同步/ })).toHaveAttribute('aria-checked', 'true')

    // Once configured, the 7 flat provider buttons are hidden in favor of direct Edit + Disconnect buttons.
    expect(screen.queryByRole('button', { name: 'Gitea' })).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: '编辑' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '断开' })).toBeInTheDocument()

    // 2. Open Edit modal -> switch storage provider pill to Gitea to check danger gating.
    await userEvent.click(screen.getByRole('button', { name: '编辑' }))
    const switcher = await screen.findByTestId('e2ee-modal-provider-switcher')
    await userEvent.click(within(switcher).getByRole('button', { name: 'Gitea' }))
    expect(await screen.findByText('Gitea 仓库')).toBeInTheDocument()
    expect(screen.queryByText('信任指定服务器证书')).not.toBeInTheDocument()
    expect(screen.queryByRole('switch', { name: /允许不加密的 HTTP 连接/ })).not.toBeInTheDocument()

    await userEvent.type(screen.getByLabelText('服务器地址（可选）'), 'http://git.lan:3000')
    expect(await screen.findByRole('switch', { name: /允许不加密的 HTTP 连接/ })).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '取消' }))

    // 3. Open Edit modal -> switch storage provider pill to CNB repository setup saves repo + filePath and displays repository summary.
    await userEvent.click(screen.getByRole('button', { name: '编辑' }))
    const switcher2 = await screen.findByTestId('e2ee-modal-provider-switcher')
    await userEvent.click(within(switcher2).getByRole('button', { name: 'CNB' }))
    expect(await screen.findByText('CNB 仓库')).toBeInTheDocument()
    await userEvent.type(screen.getByLabelText('访问令牌（Token）'), 'cnb_secret_tok')
    await userEvent.type(screen.getByLabelText('仓库'), 'alice/mailx-backup')
    await fillNewVaultPassphrase('cnb-vault-pass')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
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
    await fillNewVaultPassphrase('my-strong-passphrase')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))

    // Run immediate sync
    await userEvent.click(screen.getByRole('button', { name: '立即同步' }))
    expect(await screen.findByText('已完成加密同步。')).toBeInTheDocument()

    // Restore from remote stays top-level and requires confirmation modal before invoking RPC.
    await userEvent.click(screen.getByRole('button', { name: '从远端恢复' }))
    expect(await screen.findByText(/会用服务器上的备份替换本机选定的同步内容/)).toBeInTheDocument()
    const confirmButtons = screen.getAllByRole('button', { name: '恢复' })
    await userEvent.click(confirmButtons[confirmButtons.length - 1])
    await waitFor(() => expect(restoreSpy).toHaveBeenCalledOnce())
    expect(await screen.findByText(/已从云端同步库恢复本机配置/)).toBeInTheDocument()

    // Local `.mailxbak` export dialog (with explicit field labels and mismatch guard)
    await userEvent.click(screen.getByRole('button', { name: '导出' }))
    const passInput = await screen.findByLabelText('备份加密密码')
    const confirmInput = screen.getByLabelText('确认备份密码')
    await userEvent.type(passInput, 'backup-secret-1')
    await userEvent.type(confirmInput, 'wrong-confirm')
    expect(screen.getByText('两次输入的同步密码不一致。')).toBeInTheDocument()
    await userEvent.clear(confirmInput)
    await userEvent.type(confirmInput, 'backup-secret-1')
    await userEvent.click(screen.getByRole('button', { name: '导出备份…' }))
    expect(await screen.findByText('加密备份文件已导出。')).toBeInTheDocument()

    // Local `.mailxbak` restore dialog shows decoupled source appVersion, source kind & device ID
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
    await fillNewVaultPassphrase('vault-pass-1')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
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

    // Locking the device shows the prominent locked banner with Unlock and Forgot passphrase actions.
    await userEvent.click(screen.getByRole('button', { name: '锁定本机' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('待解锁'))
    const lockedBanner = await screen.findByTestId('e2ee-locked-banner')
    await userEvent.click(within(lockedBanner).getByRole('button', { name: '解锁' }))
    await userEvent.click(await screen.findByRole('button', { name: '忘记同步密码？' }))
    const keyBox = await screen.findByLabelText('恢复密钥')
    await userEvent.type(keyBox, 'abandon ability able')
    await userEvent.type(screen.getByLabelText('新同步密码'), 'vault-pass-2')
    await userEvent.type(screen.getByLabelText('确认新同步密码'), 'vault-pass-2')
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

  it('rolls back half-saved config on failed initial setup and pins the error right above Save replacing green test banner (#897)', async () => {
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

    // Self-signed cert card stays out of the main flow for normal HTTPS unless configured or expanded.
    expect(screen.queryByText('信任指定服务器证书')).not.toBeInTheDocument()

    // Test connection succeeds and guides the user explicitly.
    await userEvent.click(screen.getByRole('button', { name: '测试连接' }))
    expect(await screen.findByTestId('e2ee-modal-test-banner')).toHaveTextContent('连接成功，远端尚无同步库')

    // Clicking Save before filling passphrases surfaces an explicit pinned error rather than silently doing nothing.
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByTestId('e2ee-modal-error-banner')).toHaveTextContent('请先填写同步密码。')

    await userEvent.type(screen.getByLabelText('设置同步密码'), 'first-pass-123')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByTestId('e2ee-modal-error-banner')).toHaveTextContent('确认同步密码')

    // Opting into secrets inside the failed first-time setup must also roll back cleanly to false.
    await userEvent.click(screen.getByRole('switch', { name: '同步邮箱密码与服务密钥' }))
    await userEvent.type(screen.getByLabelText('确认同步密码'), 'first-pass-123')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))

    await waitFor(() => expect(disconnectSpy).toHaveBeenCalledOnce())
    const errorBanner = await screen.findByTestId('e2ee-modal-error-banner')
    expect(errorBanner).toHaveTextContent(
      '远端父目录不存在且服务端不允许自动创建，请先在网盘网页或客户端中手动创建该文件夹。',
    )
    // Stale green test banner must be replaced by the error banner so it never misleads the user.
    expect(screen.queryByTestId('e2ee-modal-test-banner')).not.toBeInTheDocument()

    // Closing the modal leaves the page cleanly in 未配置 with secrets rolled back to off.
    await userEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(await screen.findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')
    expect(screen.getByRole('switch', { name: /敏感凭据与服务密钥/ })).toHaveAttribute('aria-checked', 'false')
  })

  it('guards against blindly creating a vault in existing mode when remote is empty, and keeps S3 defaults', async () => {
    const client = createMockClient()
    const saveSpy = vi.spyOn(client, 'e2eeSyncSaveConfig')
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'S3' }))
    const regionInput = await screen.findByLabelText('Region')
    expect(regionInput).toHaveAttribute('placeholder', 'us-east-1')
    expect(regionInput).toHaveValue('')
    expect(screen.getByRole('switch', { name: /Path-Style/ })).toHaveAttribute('aria-checked', 'true')

    await userEvent.type(screen.getByLabelText('Endpoint 地址'), 'https://s3.example.com')
    await userEvent.type(screen.getByLabelText('Bucket'), 'mailx-vault')
    await userEvent.type(screen.getByLabelText('Access Key ID'), 'ak_123')

    // User switches to "Connect existing vault" and clicks Save without testing first against an empty remote.
    await userEvent.click(screen.getByRole('radio', { name: '连接已有同步库' }))
    await userEvent.type(screen.getByLabelText('同步密码'), 'brand-new-pass')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))

    // Pre-save probe detects empty remote -> switches to create mode and asks to confirm passphrase instead of saving blindly.
    expect(await screen.findByTestId('e2ee-modal-error-banner')).toHaveTextContent('检测到远端尚无同步库')
    expect(saveSpy).not.toHaveBeenCalled()
    expect(screen.getByRole('radio', { name: '新建加密同步库' })).toBeChecked()

    // Switching manually back to "Connect existing vault" after an empty probe must still block blind vault creation.
    await userEvent.click(screen.getByRole('radio', { name: '连接已有同步库' }))
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByTestId('e2ee-modal-error-banner')).toHaveTextContent('检测到远端尚无同步库')
    expect(saveSpy).not.toHaveBeenCalled()
    expect(screen.getByRole('radio', { name: '新建加密同步库' })).toBeChecked()

    const confirmInput = screen.getByLabelText('确认同步密码')

    await userEvent.type(confirmInput, 'wrong-confirm')
    expect(screen.getByText('两次输入的同步密码不一致。')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByTestId('e2ee-modal-error-banner')).toHaveTextContent('两次输入的同步密码不一致')
    expect(saveSpy).not.toHaveBeenCalled()

    await userEvent.clear(confirmInput)
    await userEvent.type(confirmInput, 'brand-new-pass')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
    await waitFor(() => expect(saveSpy).toHaveBeenCalledOnce())
  })

  it('supports editing connected storage, copying identifier, auto-sync off warning, secrets quick-enable, and destructive confirmations', async () => {
    const client = createMockClient()
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    const clearSecretsSpy = vi.spyOn(client, 'e2eeSyncClearRemoteSecrets')
    const disconnectSpy = vi.spyOn(client, 'e2eeSyncDisconnect')
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await userEvent.type(await screen.findByLabelText('Gist ID（可选）'), 'gist_abc123')
    await fillNewVaultPassphrase('edit-flow-pass')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))

    // Copy Gist ID directly from the connected storage card.
    await userEvent.click(screen.getByRole('button', { name: '复制标识或地址' }))
    await waitFor(() => expect(writeText).toHaveBeenCalledWith('gist_abc123'))

    // Clicking Edit opens the current provider modal without requiring re-entering the passphrase.
    await userEvent.click(screen.getByRole('button', { name: '编辑' }))
    expect(await screen.findByText('GitHub Gist 代码片段')).toBeInTheDocument()
    expect(screen.getByLabelText('Gist ID（可选）')).toHaveValue('gist_abc123')
    expect(screen.queryByRole('radio', { name: '新建加密同步库' })).not.toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    expect(await screen.findByText('同步配置已保存。')).toBeInTheDocument()
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument())

    // Turning off Auto Sync visibly updates the badge and renders an inline reminder.
    await userEvent.click(screen.getByRole('switch', { name: '自动同步' }))
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('自动同步已关闭'))
    expect(screen.getByTestId('e2ee-autosync-off-reminder')).toBeInTheDocument()

    // One-click enable credentials sync from the top card banner.
    const secretsBanner = screen.getByTestId('e2ee-secrets-off-banner')
    await userEvent.click(within(secretsBanner).getByRole('button', { name: '立即开启' }))
    await waitFor(() =>
      expect(screen.getByRole('switch', { name: /敏感凭据与服务密钥/ })).toHaveAttribute('aria-checked', 'true'),
    )
    expect(screen.queryByTestId('e2ee-secrets-off-banner')).not.toBeInTheDocument()

    // Clear cloud secrets requires confirmation dialog before calling RPC.
    await userEvent.click(screen.getByRole('button', { name: '清除云端凭据' }))
    expect(await screen.findByText('清除云端已同步的敏感凭据？')).toBeInTheDocument()
    expect(clearSecretsSpy).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '确认清除' }))
    await waitFor(() => expect(clearSecretsSpy).toHaveBeenCalledOnce())

    // Disconnect directly from the Server row requires confirmation dialog before calling RPC.
    await userEvent.click(screen.getByRole('button', { name: '断开' }))
    expect(await screen.findByText('断开云端同步？')).toBeInTheDocument()
    expect(disconnectSpy).not.toHaveBeenCalled()
    await userEvent.click(screen.getByRole('button', { name: '确认断开' }))
    await waitFor(() => expect(disconnectSpy).toHaveBeenCalledOnce())
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置'))
  })

  it('offers opting into remote secrets right inside the first-join merge preview dialog', async () => {
    const client = createMockClient()
    const saveSpy = vi.spyOn(client, 'e2eeSyncSaveConfig')
    const setupSpy = vi.spyOn(client, 'e2eeSyncSetupOrUnlock')
    vi.spyOn(client, 'e2eeSyncTestConnection').mockResolvedValueOnce({
      reachable: true,
      remoteVaultExists: true,
      remoteVaultId: 'remote-vault-99',
      remoteFormatVersion: 1,
      remoteAppVersion: '0.9.14',
      remoteUpdatedAtMs: Date.now(),
      remoteIncompatibleFormat: false,
      certificateRejected: null,
      error: null,
    })
    setupSpy.mockResolvedValueOnce({
      state: 'needsMergeConfirmation',
      preview: {
        vaultId: 'remote-vault-99',
        formatVersion: 1,
        appVersion: '0.9.14',
        updatedByDevice: 'dev_other',
        updatedAtMs: Date.now(),
        sourceKind: 'cloudSync',
        remoteAccountCount: 2,
        remoteSignatureCount: 1,
        remoteTemplateCount: 0,
        remoteTagCount: 3,
        remoteRuleCount: 1,
        remoteContactCount: 4,
        remoteOpenpgpKeyCount: 2,
        hasRemotePreferences: true,
        hasRemoteSecrets: true,
        duplicateAccountEmails: [],
        staleDeviceWarning: false,
        passthroughRecordCount: 0,
      },
    })
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'WebDAV' }))
    await userEvent.type(await screen.findByLabelText('服务器地址'), 'https://dav.example.com/dav/')
    await userEvent.click(screen.getByRole('button', { name: '测试连接' }))
    // Detecting existing vault switches to existing mode automatically.
    await waitFor(() => expect(screen.getByRole('radio', { name: '连接已有同步库' })).toBeChecked())
    await userEvent.type(screen.getByLabelText('同步密码'), 'existing-vault-pass')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))

    // Merge preview shows the opt-in secrets switch and the new contact/OpenPGP counts.
    const mergeSecretsBox = await screen.findByTestId('e2ee-merge-enable-secrets')
    expect(screen.getByText(/联系人：\s*4/)).toBeInTheDocument()
    expect(screen.getByText(/OpenPGP 密钥：\s*2/)).toBeInTheDocument()
    const enableSwitch = within(mergeSecretsBox).getByRole('switch')
    expect(enableSwitch).toHaveAttribute('aria-checked', 'false')
    await userEvent.click(enableSwitch)
    await userEvent.click(screen.getByRole('button', { name: '确认并同步' }))

    await waitFor(() => expect(setupSpy).toHaveBeenCalledTimes(2))
    expect(saveSpy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        categories: expect.objectContaining({ secrets: true }),
      }),
    )
    expect(setupSpy).toHaveBeenLastCalledWith({
      passphrase: 'existing-vault-pass',
      confirmMerge: 'merge',
    })
  })

  it('toggles offlineCache, contacts, and openpgp categories independently and updates the enabled count badge', async () => {
    const client = createMockClient()
    const saveSpy = vi.spyOn(client, 'e2eeSyncSaveConfig')
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await fillNewVaultPassphrase('offline-cat-pass')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))
    expect(screen.getByTestId('e2ee-categories-count-badge')).toHaveTextContent('已开启 6 / 9 项')

    const offlineSwitch = screen.getByRole('switch', { name: /离线下载时间范围/ })
    expect(offlineSwitch).toHaveAttribute('aria-checked', 'false')
    await userEvent.click(offlineSwitch)
    await waitFor(() => expect(saveSpy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        categories: expect.objectContaining({ offlineCache: true }),
      }),
    ))
    await waitFor(() => expect(offlineSwitch).toHaveAttribute('aria-checked', 'true'))
    expect(screen.getByTestId('e2ee-categories-count-badge')).toHaveTextContent('已开启 7 / 9 项')

    const contactsSwitch = screen.getByRole('switch', { name: /联系人与通讯录/ })
    expect(contactsSwitch).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(contactsSwitch)
    await waitFor(() => expect(saveSpy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        categories: expect.objectContaining({ contacts: false }),
      }),
    ))
    await waitFor(() => expect(contactsSwitch).toHaveAttribute('aria-checked', 'false'))
    expect(screen.getByTestId('e2ee-categories-count-badge')).toHaveTextContent('已开启 6 / 9 项')

    const openpgpSwitch = screen.getByRole('switch', { name: /OpenPGP 公钥与加密偏好/ })
    expect(openpgpSwitch).toHaveAttribute('aria-checked', 'true')
    await userEvent.click(openpgpSwitch)
    await waitFor(() => expect(saveSpy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        categories: expect.objectContaining({ openpgp: false }),
      }),
    ))
    await waitFor(() => expect(openpgpSwitch).toHaveAttribute('aria-checked', 'false'))
    expect(screen.getByTestId('e2ee-categories-count-badge')).toHaveTextContent('已开启 5 / 9 项')
  })

  it('joins an existing vault on a fresh desktop using a 24-word recovery key with merge preview confirmation', async () => {
    const client = createMockClient()
    const setupSpy = vi.spyOn(client, 'e2eeSyncSetupOrUnlock')
    vi.spyOn(client, 'e2eeSyncTestConnection').mockResolvedValueOnce({
      reachable: true,
      remoteVaultExists: true,
      remoteVaultId: 'remote-vault-recovery-1',
      remoteFormatVersion: 1,
      remoteAppVersion: '0.10.0',
      remoteUpdatedAtMs: Date.now(),
      remoteIncompatibleFormat: false,
      certificateRejected: null,
      error: null,
    })
    setupSpy.mockResolvedValueOnce({
      state: 'needsMergeConfirmation',
      preview: {
        vaultId: 'remote-vault-recovery-1',
        formatVersion: 1,
        appVersion: '0.10.0',
        updatedByDevice: 'dev_mobile',
        updatedAtMs: Date.now(),
        sourceKind: 'cloudSync',
        remoteAccountCount: 1,
        remoteSignatureCount: 1,
        remoteTemplateCount: 0,
        remoteTagCount: 2,
        remoteRuleCount: 0,
        remoteContactCount: 0,
        remoteOpenpgpKeyCount: 0,
        hasRemotePreferences: true,
        hasRemoteSecrets: false,
        duplicateAccountEmails: [],
        staleDeviceWarning: false,
        passthroughRecordCount: 0,
      },
    })
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'WebDAV' }))
    await userEvent.type(await screen.findByLabelText('服务器地址'), 'https://dav.example.com/dav/')
    await userEvent.click(screen.getByRole('button', { name: '测试连接' }))
    await waitFor(() => expect(screen.getByRole('radio', { name: '连接已有同步库' })).toBeChecked())

    // Switch to 24-word recovery key via the inline shortcut link.
    await userEvent.click(screen.getByRole('button', { name: '忘记同步密码？改用 24 词恢复密钥' }))
    expect(screen.getByRole('radio', { name: '使用 24 词恢复密钥' })).toBeChecked()

    // Pasting numbered words normalizes cleanly and enforces new passphrase confirmation.
    await userEvent.type(screen.getByLabelText('恢复密钥'), '1. ABANDON\n2. ability, 3. able')
    await userEvent.type(screen.getByLabelText('新同步密码'), 'recovered-pass-1')
    await userEvent.type(screen.getByLabelText('确认新同步密码'), 'recovered-pass-1')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))

    expect(await screen.findByText('确认首次同步合并策略')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '确认并同步' }))

    await waitFor(() => expect(setupSpy).toHaveBeenCalledTimes(2))
    expect(setupSpy).toHaveBeenNthCalledWith(1, {
      passphrase: 'recovered-pass-1',
      recoveryKey: 'abandon ability able',
      confirmMerge: null,
    })
    expect(setupSpy).toHaveBeenNthCalledWith(2, {
      passphrase: 'recovered-pass-1',
      recoveryKey: 'abandon ability able',
      confirmMerge: 'merge',
    })
    expect(await screen.findByText('同步密码已重设，本机保持解锁。')).toBeInTheDocument()
  })

  it('shows account display names for synced account IDs and falls back to email or the raw ID', async () => {
    const client = createMockClient()
    const baseStatus = await client.e2eeSyncStatus()
    vi.spyOn(client, 'listAccounts').mockResolvedValue([
      exampleAccount({ id: 'acct-outlook', displayName: 'Outlook 工作邮箱', emailAddress: 'outlook@example.com' }),
      exampleAccount({ id: 'acct-noname', displayName: '  ', emailAddress: 'noname@example.com' }),
    ])
    vi.spyOn(client, 'e2eeSyncStatus').mockResolvedValue({
      ...baseStatus,
      accountsNeedingOauth: ['acct-outlook', 'acct-missing'],
      accountsNeedingSecurityConfirmation: ['acct-noname'],
    })
    render(<SyncBackupPane client={client} />)

    expect(
      await screen.findByText('以下 OAuth 账号已同步配置，请在本机重新登录授权：Outlook 工作邮箱、acct-missing'),
    ).toBeInTheDocument()
    expect(
      await screen.findByText(
        '以下账号使用了不加密连接（或连接安全待确认），已暂停自动连接，请在账号设置中确认：noname@example.com',
      ),
    ).toBeInTheDocument()
    expect(screen.queryByText(/acct-outlook/)).not.toBeInTheDocument()
  })

  it('holds synced account attention notices until account names are resolved', async () => {
    const client = createMockClient()
    const baseStatus = await client.e2eeSyncStatus()
    vi.spyOn(client, 'e2eeSyncStatus').mockResolvedValue({
      ...baseStatus,
      accountsNeedingOauth: ['acct-outlook'],
    })
    const { promise: accountsPromise, resolve: resolveAccounts } = deferred<Account[]>()
    vi.spyOn(client, 'listAccounts').mockReturnValue(accountsPromise)
    render(<SyncBackupPane client={client} />)

    expect(await screen.findByTestId('e2ee-sync-phase-badge')).toHaveTextContent('未配置')
    expect(screen.queryByText(/acct-outlook/)).not.toBeInTheDocument()
    expect(screen.queryByText(/请在本机重新登录授权/)).not.toBeInTheDocument()

    resolveAccounts([
      exampleAccount({ id: 'acct-outlook', displayName: 'Outlook 工作邮箱', emailAddress: 'outlook@example.com' }),
    ])
    expect(
      await screen.findByText('以下 OAuth 账号已同步配置，请在本机重新登录授权：Outlook 工作邮箱'),
    ).toBeInTheDocument()
    expect(screen.queryByText(/acct-outlook/)).not.toBeInTheDocument()
  })

  it('exposes recovery-key reset directly in unlocked security controls and inside the change-passphrase dialog', async () => {
    const client = createMockClient()
    const resetSpy = vi.spyOn(client, 'e2eeSyncResetPassphrase')
    render(<SyncBackupPane client={client} />)

    await userEvent.click(await screen.findByRole('button', { name: 'GitHub' }))
    await fillNewVaultPassphrase('unlocked-pass-1')
    await userEvent.click(screen.getByRole('button', { name: '保存' }))
    await dismissFirstRecoveryDialog()
    await waitFor(() => expect(screen.getByTestId('e2ee-sync-phase-badge')).toHaveTextContent('已就绪'))

    // Unlocked security row directly surfaces View recovery key, Change passphrase, Reset with recovery key, and Lock device.
    expect(screen.getByRole('button', { name: '查看恢复密钥' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '用恢复密钥重设' })).toBeInTheDocument()

    // Users who open Change passphrase without remembering their current password can jump straight to recovery-key reset.
    await userEvent.click(screen.getByRole('button', { name: '修改同步密码' }))
    await userEvent.click(await screen.findByRole('button', { name: '忘记同步密码？改用 24 词恢复密钥' }))
    expect(await screen.findByText('用恢复密钥重设同步密码')).toBeInTheDocument()

    await userEvent.type(screen.getByLabelText('恢复密钥'), '1. Abandon 2. Ability 3. Able')
    await userEvent.type(screen.getByLabelText('新同步密码'), 'unlocked-pass-2')
    await userEvent.type(screen.getByLabelText('确认新同步密码'), 'unlocked-pass-2')
    await userEvent.click(screen.getByRole('button', { name: '重设同步密码' }))

    await waitFor(() => expect(resetSpy).toHaveBeenCalledOnce())
    expect(resetSpy).toHaveBeenCalledWith({
      recoveryKey: 'abandon ability able',
      newPassphrase: 'unlocked-pass-2',
    })
  })
})
