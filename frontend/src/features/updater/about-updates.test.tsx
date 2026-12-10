import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { describe, expect, it } from 'vitest'
import { i18n } from '@/i18n'
import { testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { SettingsDialog } from '@/features/settings/settings-dialog'
import { UpdaterProvider } from './updater-provider'
import type { UpdateSnapshot } from './types'

function renderAbout(update: UpdateSnapshot) {
  const client = testClient()
  client.getUpdateState.mockResolvedValue(update)
  const state: { emit: (next: UpdateSnapshot) => void } = { emit: () => undefined }
  client.onUpdateState.mockImplementation((listener) => { state.emit = listener; return () => undefined })
  render(<><Toaster /><UpdaterProvider client={client}><SettingsDialog client={client} target={{ section: 'about' }} onClose={() => undefined} /></UpdaterProvider></>)
  return { client, dialog: screen.getByRole('dialog', { name: '设置' }), emit: (next: UpdateSnapshot) => state.emit(next) }
}

describe('the About page', () => {
  it('has a check button and a default-enabled automatic update switch', async () => {
    const { client, dialog } = renderAbout({ canInstall: true, phase: 'idle' })
    expect(within(within(dialog).getByRole('main')).getByText(__APP_VERSION__)).toBeInTheDocument()
    expect(within(dialog).getByRole('button', { name: '检查更新' })).toBeInTheDocument()
    expect(await within(dialog).findByRole('switch', { name: '自动更新' })).toBeChecked()
    // A last-check time is deliberately not shown anywhere.
    expect(dialog.textContent).not.toMatch(/上次检查|Last checked/)
    await userEvent.click(within(dialog).getByRole('switch', { name: '自动更新' }))
    expect(client.updateSettings).toHaveBeenCalledWith(expect.objectContaining({ general: expect.objectContaining({ autoUpdate: false }) }))
    expect(within(dialog).getByRole('button', { name: '检查更新' })).toBeEnabled()
  })

  it.each([
    { canInstall: false, phase: 'idle' },
    { canInstall: false, phase: 'failed', stage: 'check', version: null },
  ] satisfies UpdateSnapshot[])('keeps automatic updates disabled for an unsupported installation in $phase', async (snapshot) => {
    const { client, dialog } = renderAbout(snapshot)
    expect(await within(dialog).findByRole('switch', { name: '自动更新' })).toHaveAttribute('aria-disabled', 'true')
    expect(within(dialog).getByRole('switch', { name: '自动更新' })).not.toBeChecked()
    expect(within(dialog).getByText('当前安装方式不支持应用内更新，请从 GitHub 下载新版本，或使用安装 MailX 时的包管理器更新。')).toBeInTheDocument()
    expect(within(dialog).getByRole('button', { name: '检查更新' })).toBeEnabled()
    await userEvent.click(within(dialog).getByRole('switch', { name: '自动更新' }))
    expect(client.updateSettings).not.toHaveBeenCalled()
    // Update source remains selectable for notify-only installations.
    const cnb = within(dialog).getByRole('radio', { name: '国内源（CNB）' })
    expect(cnb).not.toHaveAttribute('aria-disabled', 'true')
    await userEvent.click(cnb)
    expect(client.updateSettings).toHaveBeenCalledWith(expect.objectContaining({ general: expect.objectContaining({ updateSource: 'cnb' }) }))
  })

  it('switches the update source and shows concise English labels', async () => {
    const { client, dialog } = renderAbout({ canInstall: true, phase: 'idle' })
    const github = await within(dialog).findByRole('radio', { name: '官方源（GitHub）' })
    const cnb = within(dialog).getByRole('radio', { name: '国内源（CNB）' })
    expect(github).toBeChecked()
    expect(cnb).not.toBeChecked()
    await userEvent.click(cnb)
    expect(client.updateSettings).toHaveBeenCalledWith(expect.objectContaining({ general: expect.objectContaining({ updateSource: 'cnb' }) }))
    await waitFor(() => expect(cnb).toBeChecked())
    // Project release links stay fixed to GitHub.
    expect(within(dialog).getByRole('link', { name: /更新内容/ })).toHaveAttribute('href', 'https://github.com/GuqierMcl/MailX/releases')

    await act(async () => { await i18n.changeLanguage('en') })
    try {
      expect(within(dialog).getByRole('radio', { name: 'GitHub' })).toBeInTheDocument()
      expect(within(dialog).getByRole('radio', { name: 'CNB' })).toBeChecked()
    } finally {
      await act(async () => { await i18n.changeLanguage('zh-CN') })
    }
  })

  it('shows an inline error when saving the update source fails', async () => {
    const { client, dialog } = renderAbout({ canInstall: true, phase: 'idle' })
    client.updateSettings.mockRejectedValueOnce(new Error('disk full'))
    const cnb = await within(dialog).findByRole('radio', { name: '国内源（CNB）' })
    await userEvent.click(cnb)
    expect(await within(dialog).findByRole('alert')).toBeInTheDocument()
    expect(within(dialog).getByRole('radio', { name: '官方源（GitHub）' })).toBeChecked()
  })

  it.each([false, true])('shows one up-to-date toast after a manual check (with host events: %s)', async (withEvents) => {
    const idle = { canInstall: true, phase: 'idle' } as const
    const checking = { canInstall: true, phase: 'checking' } as const
    const { client, dialog, emit } = renderAbout(idle)
    const toastText = { selector: '[data-slot="toast"] *' }
    act(() => {
      emit(checking)
      emit(idle)
    })
    expect(await within(dialog).findByText('已是最新版本')).toBeInTheDocument()
    expect(screen.queryByText('已是最新版本', toastText)).not.toBeInTheDocument()

    client.checkForUpdates.mockImplementation(async () => {
      if (withEvents) {
        emit(checking)
        emit(idle)
      }
      return idle
    })
    await userEvent.click(within(dialog).getByRole('button', { name: '检查更新' }))
    expect(await screen.findAllByText('已是最新版本', toastText)).toHaveLength(1)
  })

  it('links to the update when one is found', async () => {
    const { dialog } = renderAbout({ canInstall: true, phase: 'available', version: '0.2.0', current: '0.1.0', notes: null, date: null })
    await userEvent.click(await within(dialog).findByRole('button', { name: '有可用更新：0.2.0' }))
    expect(await screen.findByRole('dialog', { name: 'MailX 0.2.0' })).toBeInTheDocument()
  })

  it('shows a failed check with a retry', async () => {
    const { client, dialog } = renderAbout({ canInstall: true, phase: 'failed', stage: 'check', version: null })
    expect(await within(dialog).findByText('无法检查更新，请稍后重试。')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '重试' }))
    expect(client.checkForUpdates).toHaveBeenCalledOnce()
  })

  it('shows stage-linked actions for downloading and ready states and opens installed notes', async () => {
    const { client, dialog, emit } = renderAbout({
      canInstall: true,
      phase: 'downloading',
      version: '0.2.0',
      current: '0.1.0',
      notes: '### 🩹 Fixed\n\n- Fix sync. / 修复同步。 ([#9](https://github.com/GuqierMcl/MailX/pull/9))',
      date: null,
      downloaded: 45,
      total: 100,
      installedUpdate: {
        version: '0.1.0',
        current: '0.0.9',
        notes: '### 🚀 Feature\n\n- Hello. / 你好。 ([#1](https://github.com/GuqierMcl/MailX/pull/1))',
        date: null,
      },
    })
    expect(await within(dialog).findByText('正在下载 0.2.0（45%）…')).toBeInTheDocument()
    await userEvent.click(within(dialog).getByRole('button', { name: '查看进度' }))
    const progressDialog = await screen.findByRole('dialog', { name: 'MailX 0.2.0' })
    await userEvent.click(within(progressDialog).getByRole('button', { name: '关闭' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'MailX 0.2.0' })).not.toBeInTheDocument())

    await userEvent.click(within(dialog).getByRole('button', { name: '本次更新内容' }))
    const notesDialog = await screen.findByRole('dialog', { name: '已更新至 MailX 0.1.0' })
    await userEvent.click(within(notesDialog).getAllByRole('button', { name: '关闭' })[0])
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '已更新至 MailX 0.1.0' })).not.toBeInTheDocument())

    act(() => emit({ canInstall: true, phase: 'ready', version: '0.2.0', current: '0.1.0', notes: null, date: null }))
    await userEvent.click(await within(dialog).findByRole('button', { name: '立即重启' }))
    expect(client.restartToUpdate).toHaveBeenCalledOnce()
  })
})
