import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { toast } from '@/components/ui/toast'
import { testClient } from '@/features/accounts/test-fixtures'
import { OfflineStoragePane } from './offline-storage-pane'

vi.mock('@/components/ui/toast', () => ({ toast: { success: vi.fn(), info: vi.fn(), error: vi.fn(), close: vi.fn() } }))

describe('offline storage settings', () => {
  it('shows total and per-folder usage and clears all offline cache after confirmation', async () => {
    const client = testClient()
    client.getOfflineStorage.mockResolvedValue({
      totalBytes: 2_097_152,
      totalMessages: 12,
      folders: [
        { folderId: 'f1', accountId: 'a1', folderName: 'Archive', accountName: '工作邮箱', keepOffline: true, bytes: 1_048_576, messages: 8 },
        { folderId: 'f2', accountId: 'a1', folderName: 'Receipts', accountName: '工作邮箱', keepOffline: false, bytes: 524_288, messages: 4 },
      ],
    })
    client.clearAllOfflineCache.mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] })
    render(<OfflineStoragePane client={client} />)

    expect(await screen.findByText('离线缓存总占用')).toBeInTheDocument()
    expect(screen.getByText('2.0 MB')).toBeInTheDocument()
    expect(screen.getByText('共 12 封邮件')).toBeInTheDocument()
    expect(screen.getByText('工作邮箱 · Archive')).toBeInTheDocument()
    expect(screen.getByText('离线保存中')).toBeInTheDocument()
    expect(screen.getByText('工作邮箱 · Receipts')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '清除全部离线缓存' }))
    const dialog = await screen.findByRole('dialog', { name: '清除全部离线缓存？' })
    expect(within(dialog).getByText(/仅打开时加载/)).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '清除全部' }))
    await waitFor(() => expect(client.clearAllOfflineCache).toHaveBeenCalledTimes(1))
    expect(toast.success).toHaveBeenCalledWith('已清除全部离线缓存')
    expect(await screen.findByText('还没有离线保存的内容。')).toBeInTheDocument()
  })

  it('reports a clear failure inline', async () => {
    const client = testClient()
    client.getOfflineStorage.mockResolvedValue({
      totalBytes: 1024,
      totalMessages: 1,
      folders: [{ folderId: 'f1', accountId: 'a1', folderName: 'Archive', accountName: '', keepOffline: true, bytes: 1024, messages: 1 }],
    })
    client.clearAllOfflineCache.mockRejectedValue(new Error('disk busy'))
    render(<OfflineStoragePane client={client} />)
    await userEvent.click(await screen.findByRole('button', { name: '清除全部离线缓存' }))
    const dialog = await screen.findByRole('dialog', { name: '清除全部离线缓存？' })
    await userEvent.click(within(dialog).getByRole('button', { name: '清除全部' }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('无法清除离线缓存')
  })

  it('shows data storage location, migrates after confirmation, and cleans up old copy', async () => {
    const client = testClient()
    const onNavigate = vi.fn()
    client.getOfflineStorage.mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] })
    client.getStorageLocation.mockResolvedValue({
      mode: 'custom',
      currentDir: 'D:\\MailX',
      defaultDir: 'C:\\Users\\Alice\\AppData\\Roaming\\MailX',
      defaultDirHasDatabase: false,
      canChange: true,
      canRestoreDefault: true,
      pendingCleanup: { path: 'C:\\Users\\Alice\\AppData\\Roaming\\MailX', bytes: 4_194_304 },
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: true,
    })
    client.pickStorageDirectory.mockResolvedValue({
      pickToken: 'pick-1',
      selectedDir: 'E:\\Backup',
      resolvedDir: 'E:\\Backup\\MailX',
      action: 'migrateToEmpty',
      sourceBytes: 1_048_576,
      availableBytes: 10_485_760,
      existingDatabase: false,
      cloudSyncWarning: true,
    })
    client.cleanupPreviousStorageLocation.mockResolvedValue({
      mode: 'custom',
      currentDir: 'D:\\MailX',
      defaultDir: 'C:\\Users\\Alice\\AppData\\Roaming\\MailX',
      defaultDirHasDatabase: false,
      canChange: true,
      canRestoreDefault: true,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: true,
    })

    render(<OfflineStoragePane client={client} onNavigate={onNavigate} />)

    expect(await screen.findByText('D:\\MailX')).toBeInTheDocument()
    expect(screen.getByText('自定义')).toBeInTheDocument()
    expect(screen.getByText('旧存储位置仍有历史副本')).toBeInTheDocument()

    // MCP refresh quick link jumps to MCP settings.
    await userEvent.click(screen.getByRole('button', { name: '前往 MCP 设置更新' }))
    expect(onNavigate).toHaveBeenCalledWith('mcp')

    // Change directory flow confirms resolved path and sends opaque pickToken.
    await userEvent.click(screen.getByRole('button', { name: '更改目录…' }))
    const migrateDialog = await screen.findByRole('dialog', { name: '迁移数据到新目录？' })
    expect(within(migrateDialog).getByText('E:\\Backup\\MailX')).toBeInTheDocument()
    expect(within(migrateDialog).getByText('检测到该目录可能位于网盘实时同步文件夹内')).toBeInTheDocument()
    await userEvent.click(within(migrateDialog).getByRole('button', { name: '重启并开始迁移' }))
    await waitFor(() => expect(client.applyStorageLocation).toHaveBeenCalledWith('pick-1'))

    // Old directory whitelist cleanup.
    await userEvent.click(screen.getByRole('button', { name: '清理旧目录数据' }))
    const cleanupDialog = await screen.findByRole('dialog', { name: '清理旧存储位置的 MailX 数据？' })
    await userEvent.click(within(cleanupDialog).getByRole('button', { name: '确认清理' }))
    await waitFor(() => expect(client.cleanupPreviousStorageLocation).toHaveBeenCalledWith(false))
    expect(toast.success).toHaveBeenCalledWith('已清理旧存储位置的历史数据')
  })

  it('shows fixed portable badge without change buttons in portable mode', async () => {
    const client = testClient()
    client.getOfflineStorage.mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] })
    client.getStorageLocation.mockResolvedValue({
      mode: 'portable',
      currentDir: 'D:\\MailXPortable\\data',
      defaultDir: 'D:\\MailXPortable\\data',
      defaultDirHasDatabase: true,
      canChange: false,
      canRestoreDefault: false,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    })
    render(<OfflineStoragePane client={client} />)
    expect(await screen.findByText('便携版')).toBeInTheDocument()
    expect(screen.getByText('D:\\MailXPortable\\data')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '更改目录…' })).toBeNull()
    expect(screen.queryByRole('button', { name: '恢复默认位置' })).toBeNull()
  })

  it('does not mislabel non-pick storage errors as rejected folder paths', async () => {
    const client = testClient()
    client.getOfflineStorage.mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] })
    client.getStorageLocation.mockResolvedValue({
      mode: 'custom',
      currentDir: 'D:\\MailX',
      defaultDir: 'C:\\Users\\Alice\\AppData\\Roaming\\MailX',
      defaultDirHasDatabase: false,
      canChange: true,
      canRestoreDefault: true,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    })
    client.pickStorageDirectory.mockResolvedValueOnce({
      pickToken: 'pick-2',
      selectedDir: 'E:\\Backup',
      resolvedDir: 'E:\\Backup\\MailX',
      action: 'migrateToEmpty',
      sourceBytes: 1024,
      availableBytes: 100_000_000,
      existingDatabase: false,
      cloudSyncWarning: false,
    })
    client.applyStorageLocation.mockRejectedValueOnce({
      code: 'validation',
      field: 'storageCloseComposers',
      message: '配置参数无效，请检查标记的字段。',
    })

    render(<OfflineStoragePane client={client} />)
    await userEvent.click(await screen.findByRole('button', { name: '更改目录…' }))
    const dialog = await screen.findByRole('dialog', { name: '迁移数据到新目录？' })
    await userEvent.click(within(dialog).getByRole('button', { name: '重启并开始迁移' }))
    expect(await within(dialog).findByText('更改数据存储位置失败')).toBeInTheDocument()
    expect(within(dialog).getByText('请先保存并关闭所有独立写信窗口，再更改数据存储目录。')).toBeInTheDocument()
    expect(screen.queryByText('无法切换到所选目录，仍保留当前路径')).toBeNull()
    expect(screen.queryByText(/配置参数无效，请检查标记的字段。/)).toBeNull()
  })

  it('mirrors the opt-in offline cache cross-device sync switch and disables it until cloud sync is configured', async () => {
    const unconfiguredClient = testClient()
    unconfiguredClient.getOfflineStorage.mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] })
    const { unmount } = render(<OfflineStoragePane client={unconfiguredClient} />)

    const disabledSwitch = await screen.findByRole('switch', { name: /离线下载时间范围/ })
    expect(disabledSwitch).toHaveAttribute('aria-disabled', 'true')
    expect(disabledSwitch).toHaveAttribute('aria-checked', 'false')
    expect(screen.getByText(/配置并启用云端同步后，可选择是否跨设备同步离线缓存时间范围设置/)).toBeInTheDocument()
    unmount()

    const configuredClient = testClient()
    configuredClient.getOfflineStorage.mockResolvedValue({ totalBytes: 0, totalMessages: 0, folders: [] })
    const baseStatus = {
      phase: 'idle' as const,
      autoSync: true,
      categories: { accounts: true, contacts: true, secrets: false, composeAssets: true, organize: true, preferences: true, openpgp: true, networkRoutes: false, offlineCache: false },
      backend: { kind: 'webdav' as const, url: 'https://dav.example.com', remotePath: 'mailx/mailx-sync.v1.json', username: 'alice', credentialConfigured: true, allowInsecureHttp: false, trustedCertificate: null },
      route: { kind: 'inherit' as const },
      routePasswordConfigured: false,
      deviceId: 'dev_test0001',
      vaultId: 'vault-1',
      remoteAppVersion: '0.10.0',
      remoteUpdatedByDevice: 'dev_test0001',
      pendingChanges: 0,
      lastSyncAt: null,
      lastError: null,
      accountsNeedingOauth: [],
      accountsNeedingOauthIds: [],
      accountsNeedingSecurityConfirmation: [],
      skippedAttachmentsCount: 0,
    }
    configuredClient.e2eeSyncStatus.mockResolvedValue(baseStatus)
    configuredClient.e2eeSyncSaveConfig.mockImplementation(async (config) => ({
      ...baseStatus,
      autoSync: config.autoSync,
      categories: config.categories,
    }))

    render(<OfflineStoragePane client={configuredClient} />)
    const enabledSwitch = await screen.findByRole('switch', { name: /离线下载时间范围/ })
    await waitFor(() => expect(enabledSwitch).not.toHaveAttribute('aria-disabled', 'true'))
    expect(enabledSwitch).toHaveAttribute('aria-checked', 'false')
    await userEvent.click(enabledSwitch)
    await waitFor(() => expect(configuredClient.e2eeSyncSaveConfig).toHaveBeenCalledWith(
      expect.objectContaining({
        categories: expect.objectContaining({ offlineCache: true }),
      }),
    ))
    await waitFor(() => expect(enabledSwitch).toHaveAttribute('aria-checked', 'true'))
  })
})
