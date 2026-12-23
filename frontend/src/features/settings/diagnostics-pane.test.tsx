import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { UpdaterProvider } from '@/features/updater/updater-provider'
import { MailxClientError } from '@/lib/mailx-client'
import { SettingsDialog, type SettingsSection } from './settings-dialog'

vi.mock('@/lib/host', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/host')>()), supports: () => true }))

const overview = {
  fileCount: 2,
  totalBytes: 2048,
  entryCount: 6,
  errorCount: 3,
  lastRecordedAt: '2026-12-16T10:03:00.000Z',
  lastErrorAt: '2026-12-16T10:02:00.000Z',
  recentErrors: [
    { timestamp: '2026-12-16T10:02:00.000Z', event: 'sync_failure', detail: 'network' },
    { timestamp: '2026-12-16T10:01:00.000Z', event: 'ui_failure', detail: 'readingPane' },
    { timestamp: '2026-12-16T10:00:30.000Z', event: 'remote_image_failure', detail: 'unsupportedType' },
  ],
}

function renderPane(client = testClient(), section: SettingsSection = 'diagnostics') {
  render(
    <UpdaterProvider client={client}>
      <SettingsDialog client={client} target={{ section }} onClose={() => undefined} />
    </UpdaterProvider>
  )
  return { client, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

afterEach(() => vi.restoreAllMocks())

describe('diagnostic logs settings page', () => {
  it('summarizes recorded events, lists recent errors and discloses exported fields on expand', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue(overview)
    const { dialog } = renderPane(client)

    expect(within(dialog).getByRole('heading', { name: '诊断日志' })).toBeInTheDocument()
    expect(await within(dialog).findByText('诊断事件 6 条 · 报错 3 条')).toBeInTheDocument()
    expect(within(dialog).getByText(/当前占用 2\.0 KB/)).toBeInTheDocument()
    expect(within(dialog).getByText('同步失败')).toBeInTheDocument()
    expect(within(dialog).getByText('network')).toBeInTheDocument()
    expect(within(dialog).getByText('界面渲染失败')).toBeInTheDocument()
    expect(within(dialog).getByText('readingPane')).toBeInTheDocument()
    expect(within(dialog).getByText('图片加载失败')).toBeInTheDocument()
    expect(within(dialog).getByText('unsupportedType')).toBeInTheDocument()

    // Field disclosure starts folded with a calm privacy summary, matching MailX settings rhythm.
    expect(within(dialog).getByText('不含邮件内容、地址与凭据')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: /导出包含的字段/ }))
    expect(within(dialog).getByText('会包含')).toBeInTheDocument()
    expect(within(dialog).getByText(/账号的随机数字编号与收信后端类型/)).toBeInTheDocument()
    expect(within(dialog).getByText(/Content-Type 白名单值/)).toBeInTheDocument()
    expect(within(dialog).getByText('不会包含')).toBeInTheDocument()
    expect(within(dialog).getByText(/密码、授权码、同步口令与 AI 密钥/)).toBeInTheDocument()
    expect(within(dialog).getByText(/邮件主题、正文、附件与验证码/)).toBeInTheDocument()
  })

  it('opens from About and returns to About without adding a top-level navigation item', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue(overview)
    const { dialog } = renderPane(client, 'about')
    const nav = within(dialog).getByRole('navigation', { name: '设置' })
    expect(within(nav).queryByRole('button', { name: '诊断日志' })).not.toBeInTheDocument()

    await userEvent.click(within(dialog).getByRole('button', { name: /诊断日志/ }))
    expect(within(dialog).getByRole('heading', { name: '诊断日志' })).toBeInTheDocument()
    expect(await within(dialog).findByText('诊断事件 6 条 · 报错 3 条')).toBeInTheDocument()

    const header = within(dialog).getByRole('heading', { name: '诊断日志' }).closest('header')!
    await userEvent.click(within(header).getByRole('button', { name: '关于' }))
    expect(within(dialog).getByRole('heading', { name: '关于' })).toBeInTheDocument()
  })

  it('copies a privacy-safe recent error summary to the clipboard', async () => {
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue(overview)
    const { dialog } = renderPane(client)

    await userEvent.click(await within(dialog).findByRole('button', { name: '复制摘要' }))
    expect(writeText).toHaveBeenCalledTimes(1)
    expect(writeText.mock.calls[0][0]).toContain('sync_failure (network)')
    expect(writeText.mock.calls[0][0]).toContain('ui_failure (readingPane)')
    expect(writeText.mock.calls[0][0]).toContain('remote_image_failure (unsupportedType)')
    expect(await within(dialog).findByText('已复制最近报错摘要。')).toBeInTheDocument()
  })

  it('exports through the host save dialog and confirms when the file is saved', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue(overview)
    const { dialog } = renderPane(client)

    const button = await within(dialog).findByRole('button', { name: '导出诊断日志' })
    await userEvent.click(button)
    expect(client.exportDiagnostics).toHaveBeenCalledTimes(1)
    expect(await within(dialog).findByText('已导出诊断日志。')).toBeInTheDocument()
  })

  it('stays quiet when the user cancels the save dialog', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue(overview)
    client.exportDiagnostics.mockResolvedValue('cancelled')
    const { dialog } = renderPane(client)

    await userEvent.click(await within(dialog).findByRole('button', { name: '导出诊断日志' }))
    expect(client.exportDiagnostics).toHaveBeenCalledTimes(1)
    await waitFor(() => expect(within(dialog).getByRole('button', { name: '导出诊断日志' })).not.toBeDisabled())
    expect(within(dialog).queryByText('已导出诊断日志。')).not.toBeInTheDocument()
  })

  it('reports export failure with a controlled message', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue(overview)
    client.exportDiagnostics.mockRejectedValue(new MailxClientError({ code: 'storageUnavailable', message: '', field: null }))
    const { dialog } = renderPane(client)

    await userEvent.click(await within(dialog).findByRole('button', { name: '导出诊断日志' }))
    const alert = await within(dialog).findByRole('alert')
    expect(alert).toHaveTextContent('无法导出诊断日志')
    expect(alert).toHaveTextContent('无法读写本地数据，请检查可用空间与访问权限。')
    expect(within(dialog).queryByText('已导出诊断日志。')).not.toBeInTheDocument()
  })

  it('offers nothing to copy or export when no diagnostic records exist yet', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue({
      fileCount: 0, totalBytes: 0, entryCount: 0, errorCount: 0,
      lastRecordedAt: null, lastErrorAt: null, recentErrors: [],
    })
    const { dialog } = renderPane(client)

    expect(await within(dialog).findByText('暂无诊断记录')).toBeInTheDocument()
    expect(within(dialog).getByRole('button', { name: '导出诊断日志' })).toBeDisabled()
    expect(within(dialog).getByRole('button', { name: '复制摘要' })).toBeDisabled()
    expect(within(dialog).getByText('暂无报错记录。')).toBeInTheDocument()
    expect(within(dialog).getByText('暂无')).toBeInTheDocument()
  })

  it('notes when only the newest errors are listed', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue({ ...overview, errorCount: 12 })
    const { dialog } = renderPane(client)

    expect(await within(dialog).findByText('仅显示最近 3 条报错，导出的文件包含全部诊断记录。')).toBeInTheDocument()
  })

  it('shows a readable failure and retries reading the logs', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockRejectedValueOnce(new Error('io')).mockResolvedValueOnce(overview)
    const { dialog } = renderPane(client)

    expect(await within(dialog).findByText('无法读取诊断日志')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '重试' }))
    expect(await within(dialog).findByText('诊断事件 6 条 · 报错 3 条')).toBeInTheDocument()
    expect(client.getDiagnosticsOverview).toHaveBeenCalledTimes(2)
  })

  it('renders folder operation failures with their allowlisted detail', async () => {
    const client = testClient()
    client.getDiagnosticsOverview.mockResolvedValue({
      ...overview,
      errorCount: 1,
      recentErrors: [
        { timestamp: '2026-12-22T10:00:00.000Z', event: 'folder_operation_failure', detail: 'empty · protocol · UID EXPUNGE' },
      ],
    })
    const { dialog } = renderPane(client)

    expect(await within(dialog).findByText('文件夹操作失败')).toBeInTheDocument()
    expect(within(dialog).getByText('empty · protocol · UID EXPUNGE')).toBeInTheDocument()
  })
})
