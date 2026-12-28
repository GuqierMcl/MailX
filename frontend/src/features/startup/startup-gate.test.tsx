import { act, render, screen, waitFor } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it, vi } from 'vitest'
import { StartupGate } from './startup-gate'
import { testClient } from '@/features/accounts/test-fixtures'
import { Workbench } from '@/features/mail/workbench'
import { DEFAULT_APPEARANCE, cacheAppearance } from '@/lib/appearance'
import type { MailxClient } from '@/lib/mailx-client'

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason?: unknown) => void
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise
    reject = rejectPromise
  })
  return { promise, resolve, reject }
}

function renderStartup(client: MailxClient) {
  render(<StartupGate client={client}><Workbench client={client} /></StartupGate>)
}

describe('startup gate', () => {
  it('does not query or emulate a host when rendered in a browser', () => {
    const client = { ...testClient(), available: false }
    renderStartup(client)
    expect(screen.getByText('桌面能力不可用')).toBeInTheDocument()
    expect(client.getStartupStatus).not.toHaveBeenCalled()
    expect(client.listAccounts).not.toHaveBeenCalled()
  })

  it('keeps account UI unmounted until the host reports ready', async () => {
    const pending = deferred<Awaited<ReturnType<MailxClient['getStartupStatus']>>>()
    const client = testClient()
    client.getStartupStatus.mockReturnValueOnce(pending.promise)
    render(
      <StartupGate client={client}>
        <Workbench client={client} />
        <span>ready content</span>
      </StartupGate>,
    )

    const status = screen.getByRole('status', { name: '正在初始化本地数据' })
    expect(status).toBeInTheDocument()
    expect(status.querySelector('img[src$="logo.svg"]')).toBeInTheDocument()
    expect(status.textContent).toBe('')
    expect(screen.queryByText('ready content')).not.toBeInTheDocument()
    expect(client.listAccounts).not.toHaveBeenCalled()
    await act(async () => { pending.resolve({ state: 'ready', revision: 1 }) })
    await waitFor(() => expect(screen.getByRole('heading', { level: 1, name: '欢迎使用 MailX' })).toBeInTheDocument())
    expect(screen.getByText('ready content')).toBeInTheDocument()
    expect(client.listAccounts).toHaveBeenCalledTimes(1)
  })

  it('uses the cached light app logo during startup initialization', () => {
    localStorage.clear()
    cacheAppearance({ ...DEFAULT_APPEARANCE, appIcon: 'light' })
    try {
      const pending = deferred<Awaited<ReturnType<MailxClient['getStartupStatus']>>>()
      const client = testClient()
      client.getStartupStatus.mockReturnValueOnce(pending.promise)
      renderStartup(client)
      const status = screen.getByRole('status', { name: '正在初始化本地数据' })
      expect(status.querySelector('img[src$="logo-light.svg"]')).toBeInTheDocument()
    } finally {
      localStorage.clear()
    }
  })

  it('polls an initializing host and stops after ready', async () => {
    const client = testClient([], { state: 'initializing', revision: 1 })
    client.getStartupStatus
      .mockResolvedValueOnce({ state: 'initializing', revision: 1 })
      .mockResolvedValueOnce({ state: 'ready', revision: 2 })
    renderStartup(client)
    await waitFor(() => expect(client.getStartupStatus).toHaveBeenCalledTimes(1))
    await new Promise((resolve) => setTimeout(resolve, 550))
    await waitFor(() => expect(client.getStartupStatus).toHaveBeenCalledTimes(2))
    expect(await screen.findByRole('heading', { level: 1, name: '欢迎使用 MailX' })).toBeInTheDocument()
    await new Promise((resolve) => setTimeout(resolve, 550))
    expect(client.getStartupStatus).toHaveBeenCalledTimes(2)
  })

  it('does not repeat a retry when its response is lost', async () => {
    const client = testClient([], { state: 'failed', revision: 1, canRetry: true, error: { code: 'storageUnavailable', message: '本地数据暂时不可用。', field: null } })
    client.getStartupStatus
      .mockResolvedValueOnce({ state: 'failed', revision: 1, canRetry: true, error: { code: 'storageUnavailable', message: '本地数据暂时不可用。', field: null } })
      .mockResolvedValueOnce({ state: 'failed', revision: 2, canRetry: true, error: { code: 'storageUnavailable', message: '本地数据暂时不可用。', field: null } })
    client.retryStartup.mockRejectedValueOnce(new Error('transport lost'))
    renderStartup(client)
    await userEvent.click(await screen.findByRole('button', { name: '重试初始化' }))
    expect(screen.queryByRole('button', { name: '退出登录' })).toBeNull()
    await waitFor(() => expect(client.getStartupStatus).toHaveBeenCalledTimes(2))
    expect(client.retryStartup).toHaveBeenCalledTimes(1)
    expect(screen.getByRole('button', { name: '重试初始化' })).toBeInTheDocument()
  })

  it('drops a stale lower revision returned by a retry', async () => {
    const client = testClient([], { state: 'failed', revision: 3, canRetry: true, error: { code: 'storageUnavailable', message: '当前错误。', field: null } })
    client.getStartupStatus.mockResolvedValueOnce({ state: 'failed', revision: 3, canRetry: true, error: { code: 'storageUnavailable', message: '当前错误。', field: null } })
    client.retryStartup.mockResolvedValueOnce({ state: 'failed', revision: 2, canRetry: true, error: { code: 'internal', message: '旧错误。', field: null } })
    renderStartup(client)
    await userEvent.click(await screen.findByRole('button', { name: '重试初始化' }))
    await waitFor(() => expect(client.retryStartup).toHaveBeenCalledTimes(1))
    expect(screen.getByText('无法读写本地数据，请检查可用空间与访问权限。')).toBeInTheDocument()
    expect(screen.queryByText('操作未完成，请重试。')).not.toBeInTheDocument()
  })

  it('shows a calm database upgrade hint only after migrating for 3 seconds', async () => {
    vi.useFakeTimers()
    try {
      const client = testClient([], {
        state: 'initializing',
        revision: 2,
        migration: { fromVersion: 74, toVersion: 77, currentVersion: 76 },
      })
      renderStartup(client)
      await act(async () => { await Promise.resolve() })

      const status = screen.getByRole('status', { name: '正在初始化本地数据' })
      expect(status.textContent).toBe('')

      await act(async () => { vi.advanceTimersByTime(2999) })
      expect(status.textContent).toBe('')

      await act(async () => { vi.advanceTimersByTime(1) })
      expect(screen.getByText('正在升级本地数据（2/3）')).toBeInTheDocument()
      expect(screen.getByText('本地邮件较多时可能需要一点时间，请勿关闭窗口。')).toBeInTheDocument()
    } finally {
      vi.useRealTimers()
    }
  })

  it('keeps the loading screen text-free during normal startup without migration', async () => {
    vi.useFakeTimers()
    try {
      const client = testClient([], { state: 'initializing', revision: 1 })
      renderStartup(client)
      await act(async () => { await Promise.resolve() })
      await act(async () => { vi.advanceTimersByTime(3500) })

      const status = screen.getByRole('status', { name: '正在初始化本地数据' })
      expect(status.textContent).toBe('')
    } finally {
      vi.useRealTimers()
    }
  })

  it('shows startup rescue actions when a custom storage directory is missing', async () => {
    const client = testClient([], {
      state: 'failed',
      revision: 1,
      canRetry: true,
      error: { code: 'storageUnavailable', message: 'E:\\MailX', field: 'customStorageMissing' },
    })
    client.getStorageLocation.mockResolvedValue({
      mode: 'custom',
      currentDir: 'E:\\MailX',
      defaultDir: 'C:\\Users\\Alice\\AppData\\Roaming\\MailX',
      defaultDirHasDatabase: false,
      canChange: true,
      canRestoreDefault: true,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    })

    renderStartup(client)
    expect(await screen.findByText(/找不到之前设置的自定义数据存储目录/)).toBeInTheDocument()
    expect(screen.getByText('E:\\MailX')).toBeInTheDocument()

    await userEvent.click(screen.getByRole('button', { name: '恢复默认位置' }))
    const dialog = await screen.findByRole('dialog', { name: '恢复为系统默认数据目录？' })
    await userEvent.click(dialog.querySelector('button:last-child')!)
    await waitFor(() => expect(client.restoreDefaultStorageLocation).toHaveBeenCalledWith('switchOnly'))
  })

  it('shows extraction guidance without retry button when portable build runs from temp', async () => {
    const client = testClient([], {
      state: 'failed',
      revision: 1,
      canRetry: true,
      error: { code: 'storageUnavailable', message: 'C:\\Temp\\zip', field: 'portableTempDir' },
    })
    client.getStorageLocation.mockResolvedValue({
      mode: 'portable',
      currentDir: 'C:\\Temp\\zip\\data',
      defaultDir: 'C:\\Temp\\zip\\data',
      defaultDirHasDatabase: false,
      canChange: false,
      canRestoreDefault: false,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    })

    renderStartup(client)
    expect(await screen.findByText(/请先将便携版压缩包完整解压/)).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '重试初始化' })).toBeNull()
  })

  it('offers storage rescue actions on non-retryable custom DB failures and displays modal errors', async () => {
    const client = testClient([], {
      state: 'failed',
      revision: 1,
      canRetry: false,
      error: { code: 'storageIncompatible', message: '', field: null },
    })
    client.getStorageLocation.mockResolvedValue({
      mode: 'custom',
      currentDir: 'D:\\BrokenMailX',
      defaultDir: 'C:\\Users\\Alice\\AppData\\Roaming\\MailX',
      defaultDirHasDatabase: true,
      canChange: true,
      canRestoreDefault: true,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    })
    client.restoreDefaultStorageLocation.mockRejectedValueOnce({
      code: 'validation',
      field: 'storageInvalidDatabase',
      message: '',
    })

    renderStartup(client)
    expect(await screen.findByText('D:\\BrokenMailX')).toBeInTheDocument()
    await userEvent.click(screen.getByRole('button', { name: '恢复默认位置' }))
    const dialog = await screen.findByRole('dialog', { name: '恢复为系统默认数据目录？' })
    await userEvent.click(dialog.querySelector('button:last-child')!)
    expect(await screen.findByText(/不是有效的当前版本 MailX 数据库/)).toBeInTheDocument()
  })

  it('offers one-click database repair when startup fails with storageCorrupt and displays rejected pick path', async () => {
    const client = testClient([], {
      state: 'failed',
      revision: 1,
      canRetry: true,
      error: { code: 'storageCorrupt', message: '', field: null },
    })
    client.getStorageLocation.mockResolvedValue({
      mode: 'custom',
      currentDir: 'J:\\MailX Box\\MailX',
      defaultDir: 'C:\\Users\\Alice\\AppData\\Roaming\\MailX',
      defaultDirHasDatabase: false,
      canChange: true,
      canRestoreDefault: true,
      pendingCleanup: null,
      migration: null,
      lastMigrationError: null,
      mcpAgentsNeedRefresh: false,
    })
    client.pickStorageDirectory.mockRejectedValueOnce({
      code: 'validation',
      field: 'storageInvalidDatabase',
      message: 'K:\\MailX Box\\MailX',
    })
    client.repairStorageDatabase.mockResolvedValueOnce({
      backupDir: 'J:\\MailX Box\\MailX\\backups\\corrupt-20261228',
      salvagedRows: 42,
      skippedCorruptTables: 0,
    })

    renderStartup(client)
    expect(await screen.findByText(/本地数据库或索引文件已损坏/)).toBeInTheDocument()
    expect(await screen.findByText('J:\\MailX Box\\MailX')).toBeInTheDocument()

    // Rejected folder pick names both the kept path and the rejected K: path.
    await userEvent.click(screen.getByRole('button', { name: '重新选择数据目录…' }))
    expect(await screen.findByText('未能切换到所选目录，已保留当前配置路径')).toBeInTheDocument()
    expect(screen.getByText(/K:\\MailX Box\\MailX/)).toBeInTheDocument()

    // Clicking Repair opens confirmation dialog and invokes repairStorageDatabase()
    // without firing a duplicate retryStartup() call.
    await userEvent.click(screen.getByRole('button', { name: '尝试自动修复本地数据' }))
    const repairDialog = await screen.findByRole('dialog', { name: '自动备份并修复本地数据库？' })
    await userEvent.click(repairDialog.querySelector('button:last-child')!)
    await waitFor(() => expect(client.repairStorageDatabase).toHaveBeenCalledTimes(1))
    expect(client.retryStartup).not.toHaveBeenCalled()
  })

  it('shows advisory cloud-sync warning in switch confirmation dialog without blocking confirmation', async () => {
    const client = testClient([], {
      state: 'failed',
      revision: 1,
      canRetry: true,
      error: { code: 'storageUnavailable', message: 'E:\\MailX', field: 'customStorageMissing' },
    })
    client.getStorageLocation.mockResolvedValue({
      mode: 'custom',
      currentDir: 'E:\\MailX',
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
      pickToken: 'cloud-pick',
      selectedDir: 'C:\\Users\\Alice\\OneDrive\\MailX',
      resolvedDir: 'C:\\Users\\Alice\\OneDrive\\MailX',
      action: 'migrateToEmpty',
      sourceBytes: 0,
      availableBytes: 10_000_000,
      existingDatabase: false,
      cloudSyncWarning: true,
    })

    renderStartup(client)
    await userEvent.click(await screen.findByRole('button', { name: '重新选择数据目录…' }))
    const dialog = await screen.findByRole('dialog', { name: '切换到所选数据目录？' })
    expect(dialog).toHaveTextContent('检测到该目录可能位于网盘实时同步文件夹内')
    await userEvent.click(dialog.querySelector('button:last-child')!)
    await waitFor(() => expect(client.applyStorageLocation).toHaveBeenCalledWith('cloud-pick'))
  })
})
