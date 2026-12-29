import { act, fireEvent, render, renderHook, screen, waitFor } from '@/test/render'
import { mockResync } from '@/test/resync'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { AccountBackfillTask, BodyDownloadProgress, FolderOfflineStatus } from '@/generated/accounts'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { errorText } from '@/i18n/errors'
import { withTitleBar } from '@/test/title-bar'
import { SyncTasksButton } from './sync-tasks-button'
import { useBackfillTasks } from './use-backfill-tasks'
import { useBodyDownloadPercent } from './use-body-download-progress'
import { useOfflineDownload } from './use-offline-download'

const host = vi.hoisted(() => ({ transport: 'mock' }))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  get transport() { return host.transport },
}))

function runningTask(overrides: Partial<AccountBackfillTask> = {}): AccountBackfillTask {
  return {
    accountId: exampleAccount().id,
    phase: 'running',
    targetDate: '2026-07-01',
    coveredSince: '2026-09-01',
    fetched: 40,
    total: 100,
    activeFolderName: '收件箱',
    failure: null,
    ...overrides,
  }
}

describe('task recovery after a stream gap', () => {
  afterEach(() => {
    host.transport = 'mock'
    vi.useRealTimers()
  })

  it('retries the Web snapshot with backoff when a missed pause predates a failed reconnect read', async () => {
    host.transport = 'http'
    const client = testClient()
    const reconnect = mockResync(client)
    const running = runningTask()
    const paused = runningTask({ phase: 'paused', fetched: 45 })
    let finishPause!: (tasks: AccountBackfillTask[]) => void
    client.controlBackfill.mockReturnValueOnce(new Promise((resolve) => { finishPause = resolve }))
    client.listBackfillTasks.mockResolvedValueOnce([running])
      .mockRejectedValueOnce(new Error('offline'))
      .mockRejectedValueOnce(new Error('still offline'))
      .mockResolvedValueOnce([paused])
    const { result } = renderHook(() => useBackfillTasks(client))
    await waitFor(() => expect(result.current.tasks).toEqual([running]))
    vi.useFakeTimers()
    act(() => { void result.current.setTasks(() => client.controlBackfill(running.accountId, 'pause')) })
    await act(async () => reconnect())
    await act(async () => finishPause([runningTask({ phase: 'paused' })]))
    expect(result.current.tasks).toEqual([running])
    await act(async () => { await vi.advanceTimersByTimeAsync(999) })
    expect(client.listBackfillTasks).toHaveBeenCalledTimes(2)
    await act(async () => { await vi.advanceTimersByTimeAsync(2_000) })
    expect(client.listBackfillTasks).toHaveBeenCalledTimes(3)
    await act(async () => { await vi.advanceTimersByTimeAsync(1) })
    expect(result.current.tasks).toEqual([paused])
    expect(client.controlBackfill).toHaveBeenCalledOnce()
    expect(vi.getTimerCount()).toBe(0)
  })

  it.each(['pause', 'load older'])('restores snapshot retries when a Web command fails during reconnect backoff (%s)', async (action) => {
    host.transport = 'http'
    const client = testClient()
    const reconnect = mockResync(client)
    const running = runningTask()
    const paused = runningTask({ phase: 'paused' })
    const failure = new Error('command response lost')
    client.listBackfillTasks.mockResolvedValueOnce([running]).mockRejectedValueOnce(new Error('offline'))
      .mockRejectedValueOnce(new Error('still offline')).mockResolvedValueOnce([paused])
    client.controlBackfill.mockRejectedValueOnce(failure)
    client.loadOlderFolder.mockRejectedValueOnce(failure)
    const { result } = renderHook(() => useBackfillTasks(client))
    await waitFor(() => expect(result.current.tasks).toEqual([running]))
    vi.useFakeTimers()
    await act(async () => reconnect())
    expect(vi.getTimerCount()).toBe(1)
    const command = action === 'pause' ? () => client.controlBackfill(running.accountId, 'pause') : () => client.loadOlderFolder('inbox')
    await act(async () => { await expect(result.current.setTasks(command)).rejects.toBe(failure) })
    await act(async () => { await vi.advanceTimersByTimeAsync(999) })
    expect(client.listBackfillTasks).toHaveBeenCalledTimes(2)
    await act(async () => { await vi.advanceTimersByTimeAsync(2_000) })
    expect(client.listBackfillTasks).toHaveBeenCalledTimes(3)
    await act(async () => { await vi.advanceTimersByTimeAsync(1) })
    expect(result.current.tasks).toEqual([paused])
    expect(action === 'pause' ? client.controlBackfill : client.loadOlderFolder).toHaveBeenCalledOnce()
    expect(vi.getTimerCount()).toBe(0)
  })

  it('ignores a failed Web command superseded by a task event', async () => {
    host.transport = 'http'
    const client = testClient()
    const { result } = renderHook(() => useBackfillTasks(client))
    vi.useFakeTimers()
    const failure = new Error('late failure')
    await act(async () => {
      const command = result.current.setTasks(() => Promise.reject(failure))
      client.onBackfill.mock.lastCall![0]([runningTask({ phase: 'paused' })])
      await expect(command).rejects.toBe(failure)
    })
    expect(vi.getTimerCount()).toBe(0)
    expect(result.current.tasks[0].phase).toBe('paused')
  })

  it.each(['event', 'control', 'reconnect', 'unmount'])('cancels obsolete Web backfill retries (%s)', async (newer) => {
    host.transport = 'http'
    const client = testClient()
    const reconnect = mockResync(client)
    const { result, unmount } = renderHook(() => useBackfillTasks(client))
    vi.useFakeTimers()
    client.listBackfillTasks.mockRejectedValueOnce(new Error('offline'))
    await act(async () => reconnect())
    expect(vi.getTimerCount()).toBe(1)
    const paused = runningTask({ phase: 'paused' })
    if (newer === 'event') act(() => client.onBackfill.mock.lastCall![0]([paused]))
    if (newer === 'control') await act(async () => result.current.setTasks(async () => [paused]))
    if (newer === 'reconnect') {
      client.listBackfillTasks.mockResolvedValueOnce([paused])
      await act(async () => reconnect())
    }
    if (newer === 'unmount') unmount()
    expect(vi.getTimerCount()).toBe(0)
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000) })
    expect(client.listBackfillTasks).toHaveBeenCalledTimes(newer === 'reconnect' ? 3 : 2)
    if (newer !== 'unmount') expect(result.current.tasks).toEqual([paused])
  })

  it('does not rearm a failed Web retry after a newer event', async () => {
    host.transport = 'http'
    const client = testClient()
    let fail!: (cause: Error) => void
    client.listBackfillTasks.mockRejectedValueOnce(new Error('offline'))
      .mockReturnValueOnce(new Promise((_, reject) => { fail = reject }))
    vi.useFakeTimers()
    const { result } = renderHook(() => useBackfillTasks(client))
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000) })
    expect(client.listBackfillTasks).toHaveBeenCalledTimes(2)
    const paused = runningTask({ phase: 'paused' })
    act(() => client.onBackfill.mock.lastCall![0]([paused]))
    await act(async () => fail(new Error('late failure')))
    expect(vi.getTimerCount()).toBe(0)
    expect(result.current.tasks).toEqual([paused])
  })

  it('keeps IPC snapshot reads single-shot on failure', async () => {
    host.transport = 'ipc'
    const client = testClient()
    client.listBackfillTasks.mockRejectedValueOnce(new Error('offline'))
    vi.useFakeTimers()
    renderHook(() => useBackfillTasks(client))
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000) })
    expect(client.listBackfillTasks).toHaveBeenCalledOnce()
  })

  it.each(['current', 'completion', 'reconnect'])('applies only the latest Web control response (%s)', async (newer) => {
    host.transport = 'http'
    const account = exampleAccount()
    const client = testClient([account])
    const reconnect = mockResync(client)
    let controlled!: (tasks: AccountBackfillTask[]) => void
    let refreshed!: (tasks: AccountBackfillTask[]) => void
    client.controlBackfill.mockReturnValueOnce(new Promise((resolve) => { controlled = resolve }))
    client.listBackfillTasks.mockResolvedValueOnce([runningTask({ phase: 'paused' })])
    function Host() {
      const { tasks, setTasks } = useBackfillTasks(client)
      return <>
        <output>{tasks[0]?.phase ?? 'done'}</output>
        <SyncTasksButton client={client} accounts={[account]} tasks={tasks} onTasksChange={setTasks} />
      </>
    }
    render(withTitleBar(<Host />))
    fireEvent.click(await screen.findByRole('button', { name: '后台任务' }))
    fireEvent.click(await screen.findByRole('button', { name: '继续' }))
    expect(client.controlBackfill).toHaveBeenCalledWith(account.id, 'resume')
    if (newer === 'completion') act(() => client.onBackfill.mock.lastCall![0]([]))
    else if (newer === 'reconnect') {
      client.listBackfillTasks.mockReturnValueOnce(new Promise((resolve) => { refreshed = resolve }))
      act(reconnect)
    }
    await act(async () => controlled([runningTask()]))
    if (newer === 'current') {
      expect(screen.getByText('running')).toBeInTheDocument()
      return
    }
    if (newer === 'reconnect') {
      expect(screen.getByText('paused')).toBeInTheDocument()
      await act(async () => refreshed([]))
    }
    expect(screen.getByText('done')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '后台任务' })).not.toBeInTheDocument()
  })

  it('drops finished backfills and ignores reads superseded by events, controls or another reconnect', async () => {
    const client = testClient()
    const reconnect = mockResync(client)
    let finish!: (value: AccountBackfillTask[]) => void
    const delayed = () => new Promise<AccountBackfillTask[]>((resolve) => { finish = resolve })
    client.listBackfillTasks.mockReturnValueOnce(delayed())
    const { result } = renderHook(() => useBackfillTasks(client))
    const active = runningTask({ fetched: 90 })
    act(() => client.onBackfill.mock.lastCall![0]([active]))
    await act(async () => finish([runningTask()]))
    expect(result.current.tasks).toEqual([active])
    client.listBackfillTasks.mockReturnValueOnce(delayed())
    act(reconnect)
    act(() => result.current.setTasks([]))
    await act(async () => finish([active]))
    expect(result.current.tasks).toEqual([])
    act(() => client.onBackfill.mock.lastCall![0]([active]))
    client.listBackfillTasks.mockReturnValueOnce(delayed()).mockResolvedValueOnce([])
    act(reconnect)
    await act(async () => reconnect())
    await act(async () => finish([active]))
    expect(result.current.tasks).toEqual([])
  })

  it('replaces offline statuses except for accounts updated during the latest read', async () => {
    const client = testClient()
    const reconnect = mockResync(client)
    const folder: FolderOfflineStatus = {
      accountId: 'a', folderId: 'inbox', keepOffline: true, phase: 'downloading',
      done: 1, total: 10, failed: 0, bytes: 10, estimatedBytes: 90,
    }
    const other = { ...folder, accountId: 'b', folderId: 'other' }
    client.listFolderOfflineStatus.mockResolvedValueOnce([folder, other])
    const { result } = renderHook(() => useOfflineDownload(client))
    await waitFor(() => expect(result.current.inbox).toEqual(folder))
    const emit = client.onOfflineDownload.mock.lastCall![0]
    act(() => emit({ accountId: 'b', folders: [{ ...other, done: 3 }] }))
    let old!: (value: FolderOfflineStatus[]) => void
    let latest!: (value: FolderOfflineStatus[]) => void
    client.listFolderOfflineStatus.mockReturnValueOnce(new Promise((resolve) => { old = resolve }))
      .mockReturnValueOnce(new Promise((resolve) => { latest = resolve }))
    act(reconnect)
    act(reconnect)
    act(() => emit({ accountId: 'a', folders: [] }))
    const updated = { ...other, done: 8 }
    await act(async () => latest([folder, updated]))
    await act(async () => old([folder, other]))
    expect(result.current).toEqual({ other: updated })
    await act(async () => reconnect())
    expect(result.current).toEqual({})
  })

  it('clears a missed completion before accepting progress from the new stream', () => {
    const client = testClient()
    const reconnect = mockResync(client)
    let emit!: (event: BodyDownloadProgress) => void
    const progressClient = {
      ...client,
      onBodyDownloadProgress: (listener: typeof emit) => {
        emit = listener
        return () => undefined
      },
    }
    const { result } = renderHook(() => useBodyDownloadPercent(progressClient, 'mail', true))
    const event = { emailId: 'mail', downloadedBytes: 90, totalBytes: 100, done: false }
    act(() => emit(event))
    expect(result.current).toBe(90)
    act(reconnect)
    expect(result.current).toBeNull()
    act(() => emit({ ...event, downloadedBytes: 10 }))
    expect(result.current).toBe(10)
  })
})

describe('SyncTasksButton', () => {
  afterEach(() => {
    vi.useRealTimers()
  })

  it('is hidden when there are no backfill tasks', () => {
    const client = testClient([exampleAccount()])
    render(withTitleBar(
      <SyncTasksButton client={client} accounts={[exampleAccount()]} tasks={[]} onTasksChange={vi.fn()} />,
    ))
    expect(screen.queryByRole('button', { name: '后台任务' })).not.toBeInTheDocument()
  })

  it('waits 1.5s before showing a quiet running task and uses no spinner animation', () => {
    vi.useFakeTimers()
    const client = testClient([exampleAccount()])
    const { container, rerender } = render(withTitleBar(
      <SyncTasksButton
        client={client}
        accounts={[exampleAccount()]}
        tasks={[runningTask()]}
        onTasksChange={vi.fn()}
      />,
    ))
    expect(screen.queryByRole('button', { name: '后台任务' })).not.toBeInTheDocument()

    act(() => {
      vi.advanceTimersByTime(1400)
    })
    expect(screen.queryByRole('button', { name: '后台任务' })).not.toBeInTheDocument()

    act(() => {
      vi.advanceTimersByTime(150)
    })
    expect(screen.getByRole('button', { name: '后台任务' })).toBeInTheDocument()
    expect(screen.queryByTestId('sync-tasks-dot')).not.toBeInTheDocument()
    expect(container.querySelector('.animate-spin')).toBeNull()

    rerender(withTitleBar(
      <SyncTasksButton client={client} accounts={[exampleAccount()]} tasks={[]} onTasksChange={vi.fn()} />,
    ))
    expect(screen.queryByRole('button', { name: '后台任务' })).not.toBeInTheDocument()
  })

  it('shows paused and failed tasks immediately with their status dots and actions', async () => {
    const account = exampleAccount()
    const client = testClient([account])
    const paused = runningTask({ phase: 'paused' })
    const nextAfterResume = runningTask({ phase: 'running' })
    client.controlBackfill.mockResolvedValue([nextAfterResume])
    const onTasksChange = vi.fn()

    const { rerender } = render(withTitleBar(
      <SyncTasksButton client={client} accounts={[account]} tasks={[paused]} onTasksChange={onTasksChange} />,
    ))
    const button = screen.getByRole('button', { name: '后台任务' })
    expect(screen.getByTestId('sync-tasks-dot')).toHaveClass('bg-amber-500')

    fireEvent.click(button)
    expect(await screen.findByText('工作邮箱 · 收件箱')).toBeInTheDocument()
    expect(screen.getByText('已同步 40 / 100 封')).toBeInTheDocument()
    expect(screen.getByText('已覆盖至 2026-09-01')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '继续' }))
    await waitFor(() => expect(client.controlBackfill).toHaveBeenCalledWith(account.id, 'resume'))
    await waitFor(() => expect(onTasksChange).toHaveBeenCalledWith([nextAfterResume]))

    const failed = runningTask({
      phase: 'failed',
      failure: { code: 'network', message: '无法连接到邮件服务器。', detail: null, willRetry: true },
    })
    rerender(withTitleBar(
      <SyncTasksButton client={client} accounts={[account]} tasks={[failed]} onTasksChange={onTasksChange} />,
    ))
    expect(screen.getByTestId('sync-tasks-dot')).toHaveClass('bg-destructive')
    expect(screen.getByText(errorText(failed.failure))).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '重试' })).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    await waitFor(() => expect(client.controlBackfill).toHaveBeenCalledWith(account.id, 'cancel'))
  })

  it('updates the progress ring stroke offset as fetched/total advances', () => {
    const account = exampleAccount()
    const client = testClient([account])
    const { rerender } = render(withTitleBar(
      <SyncTasksButton
        client={client}
        accounts={[account]}
        tasks={[runningTask({ phase: 'paused', fetched: 20, total: 100 })]}
        onTasksChange={vi.fn()}
      />,
    ))
    const offsetAt20 = Number(screen.getByTestId('sync-tasks-ring-progress').getAttribute('stroke-dashoffset'))

    rerender(withTitleBar(
      <SyncTasksButton
        client={client}
        accounts={[account]}
        tasks={[runningTask({ phase: 'paused', fetched: 80, total: 100 })]}
        onTasksChange={vi.fn()}
      />,
    ))
    const offsetAt80 = Number(screen.getByTestId('sync-tasks-ring-progress').getAttribute('stroke-dashoffset'))

    expect(offsetAt80).toBeLessThan(offsetAt20)
  })

  it('aggregates active and paused offline downloads alongside backfill and links to offline storage', async () => {
    const account = exampleAccount()
    const client = testClient([account])
    const onOpenOfflineStorage = vi.fn()

    render(withTitleBar(
      <SyncTasksButton
        client={client}
        accounts={[account]}
        tasks={[]}
        offlineStatuses={{
          f1: {
            folderId: 'f1',
            accountId: account.id,
            keepOffline: false,
            windowOnly: true,
            phase: 'paused',
            pauseReason: 'network',
            done: 3,
            total: 10,
            failed: 0,
            bytes: 2048,
            estimatedBytes: 4096,
            failureReasons: [],
          },
          f2: {
            folderId: 'f2',
            accountId: account.id,
            keepOffline: true,
            windowOnly: false,
            phase: 'complete',
            done: 5,
            total: 5,
            failed: 0,
            bytes: 5120,
            estimatedBytes: 0,
            failureReasons: [],
          },
        }}
        onTasksChange={vi.fn()}
        onOpenOfflineStorage={onOpenOfflineStorage}
      />,
    ))

    const button = screen.getByRole('button', { name: '后台任务' })
    expect(screen.getByTestId('sync-tasks-dot')).toHaveClass('bg-amber-500')
    fireEvent.click(button)
    expect(await screen.findByText('离线邮件下载')).toBeInTheDocument()
    expect(screen.getByText('已缓存 3 / 10 封')).toBeInTheDocument()
    expect(screen.getByText('2 KB')).toBeInTheDocument()
    expect(screen.getByText('网络不可用，稍后会自动重试')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: '离线存储' }))
    expect(onOpenOfflineStorage).toHaveBeenCalledTimes(1)
  })

  it('offers manual retry for paused offline downloads except syncPaused', async () => {
    const account = exampleAccount()
    const client = testClient([account])
    client.retryAccountOffline.mockResolvedValue([])

    const { rerender } = render(withTitleBar(
      <SyncTasksButton
        client={client}
        accounts={[account]}
        tasks={[]}
        offlineStatuses={{
          f1: {
            folderId: 'f1',
            accountId: account.id,
            keepOffline: false,
            windowOnly: true,
            phase: 'paused',
            pauseReason: 'storage',
            done: 9870,
            total: 9961,
            failed: 0,
            bytes: 635_600_000,
            estimatedBytes: 4_000_000,
            failureReasons: [],
          },
        }}
        onTasksChange={vi.fn()}
      />,
    ))

    fireEvent.click(screen.getByRole('button', { name: '后台任务' }))
    expect(await screen.findByText('本地存储暂时不可用，稍后会自动重试')).toBeInTheDocument()
    const retryButton = screen.getByRole('button', { name: '重试' })
    fireEvent.click(retryButton)
    await waitFor(() => expect(client.retryAccountOffline).toHaveBeenCalledWith(account.id))

    rerender(withTitleBar(
      <SyncTasksButton
        client={client}
        accounts={[account]}
        tasks={[]}
        offlineStatuses={{
          f1: {
            folderId: 'f1',
            accountId: account.id,
            keepOffline: true,
            windowOnly: false,
            phase: 'paused',
            pauseReason: 'syncPaused',
            done: 3,
            total: 10,
            failed: 0,
            bytes: 2048,
            estimatedBytes: 4096,
            failureReasons: [],
          },
        }}
        onTasksChange={vi.fn()}
      />,
    ))
    expect(screen.getByText('此文件夹已暂停后台同步，离线下载也会暂停')).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument()

    // When an account has both a syncPaused folder and a storage-paused folder,
    // the actionable account-level pause reason takes precedence so Retry stays available.
    rerender(withTitleBar(
      <SyncTasksButton
        client={client}
        accounts={[account]}
        tasks={[]}
        offlineStatuses={{
          f1: {
            folderId: 'f1',
            accountId: account.id,
            keepOffline: true,
            windowOnly: false,
            phase: 'paused',
            pauseReason: 'syncPaused',
            done: 3,
            total: 10,
            failed: 0,
            bytes: 2048,
            estimatedBytes: 4096,
            failureReasons: [],
          },
          f2: {
            folderId: 'f2',
            accountId: account.id,
            keepOffline: false,
            windowOnly: true,
            phase: 'paused',
            pauseReason: 'storage',
            done: 10,
            total: 20,
            failed: 0,
            bytes: 4096,
            estimatedBytes: 4096,
            failureReasons: [],
          },
        }}
        onTasksChange={vi.fn()}
      />,
    ))
    expect(screen.getByText('本地存储暂时不可用，稍后会自动重试')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '重试' })).toBeInTheDocument()
  })
})
