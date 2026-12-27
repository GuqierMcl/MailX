import type { ReactNode } from 'react'
import { act, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Toaster } from '@/components/ui/toast'
import { testClient } from '@/features/accounts/test-fixtures'
import { StartupGate } from '@/features/startup/startup-gate'
import { SettingsDialog } from '@/features/settings/settings-dialog'
import { WebAuthGate } from '@/features/web-auth/web-auth-gate'
import { applySessionMetadata } from '@/features/web-auth/auth-api'
import { withTitleBar } from '@/test/title-bar'
import { UpdaterProvider } from './updater-provider'
import { UpdaterTitleBar } from './updater-title-bar'
import type { UpdateSnapshot } from './types'

vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  transport: 'http',
  supports: () => false,
}))

const idle: UpdateSnapshot = { canInstall: false, phase: 'idle' }
const available: UpdateSnapshot = {
  canInstall: false,
  phase: 'available',
  version: '0.10.0',
  current: '0.9.7',
  notes: '- Faster sync',
  date: 1767254400,
}

const toastText = { selector: '[data-slot="toast"] *' }

function renderWeb(content: ReactNode, enabled = true) {
  const settings = { updateCheckEnabled: enabled, revision: 1 }
  const session = {
    authenticated: true, instanceId: 'instance', loginMethod: 'local', csrfToken: 'current', bodyOrigin: '',
    owner: { email: 'owner@example.test', displayName: 'Owner', totpEnabled: false },
  }
  vi.stubGlobal('fetch', vi.fn<typeof fetch>(async (url) => Response.json({
    ok: true, data: url === '/api/v1/auth/session' ? session : settings,
  })))
  render(<WebAuthGate>{() => content}</WebAuthGate>)
  return settings
}

afterEach(() => {
  vi.unstubAllGlobals()
  applySessionMetadata(null)
})

function setupTitleBar(initial: UpdateSnapshot) {
  const client = testClient()
  client.getUpdateState.mockResolvedValue(initial)
  const state: { emit: (next: UpdateSnapshot) => void } = { emit: () => undefined }
  client.onUpdateState.mockImplementation((listener) => {
    state.emit = listener
    return () => undefined
  })
  renderWeb(withTitleBar(
    <>
      <Toaster />
      <UpdaterProvider client={client}>
        <UpdaterTitleBar client={client} />
      </UpdaterProvider>
    </>,
  ))
  return { client, emit: (next: UpdateSnapshot) => state.emit(next) }
}

describe('the self-hosted Web update notice', () => {
  it('marks the title bar and opens a read-only GitHub dialog without toasting', async () => {
    const { client, emit } = setupTitleBar(idle)
    await waitFor(() => expect(client.getUpdateState).toHaveBeenCalled())

    act(() => emit(available))
    const button = await screen.findByRole('button', { name: 'MailX 0.10.0 可用' })
    expect(screen.queryByRole('dialog', { name: 'MailX 0.10.0' })).not.toBeInTheDocument()
    expect(screen.queryByText('MailX 0.10.0 可用', toastText)).not.toBeInTheDocument()

    await userEvent.click(button)
    const dialog = await screen.findByRole('dialog', { name: 'MailX 0.10.0' })
    expect(within(dialog).getByText('Faster sync')).toBeInTheDocument()
    expect(within(dialog).getByText('0.9.7 → 0.10.0')).toBeInTheDocument()
    expect(within(dialog).getByText('请通过更新容器镜像或服务端程序升级此自托管实例。')).toBeInTheDocument()
    for (const name of ['立即更新', '下载更新', '立即重启', '稍后（退出时安装）', '取消下载', '后台继续', '稍后']) {
      expect(within(dialog).queryByRole('button', { name }), name).not.toBeInTheDocument()
    }

    await userEvent.click(within(dialog).getByRole('button', { name: '在 GitHub 查看' }))
    expect(client.openExternalLink).toHaveBeenCalledWith('https://github.com/GuqierMcl/MailX/releases/tag/v0.10.0')
    expect(client.downloadUpdate).not.toHaveBeenCalled()
    expect(client.restartToUpdate).not.toHaveBeenCalled()
    expect(client.checkForUpdates).not.toHaveBeenCalled()
  })

  it('shows the title-bar button for an already available version without an automatic toast or modal', async () => {
    const { client } = setupTitleBar(available)
    expect(await screen.findByRole('button', { name: 'MailX 0.10.0 可用' })).toBeInTheDocument()
    expect(screen.queryByRole('dialog', { name: 'MailX 0.10.0' })).not.toBeInTheDocument()
    expect(screen.queryByText('MailX 0.10.0 可用', toastText)).not.toBeInTheDocument()
    expect(client.checkForUpdates).not.toHaveBeenCalled()
  })

  it('keeps the self-hosted About hint and checks for updates from the About page', async () => {
    const client = testClient()
    client.getUpdateState.mockResolvedValue(idle)
    client.checkForUpdates.mockResolvedValue(available)
    renderWeb(
      <>
        <Toaster />
        <UpdaterProvider client={client}>
          <SettingsDialog client={client} target={{ section: 'about' }} onClose={() => undefined} />
        </UpdaterProvider>
      </>,
    )
    const settings = await screen.findByRole('dialog', { name: '设置' })
    expect(within(settings).getByText(/更新容器镜像或服务端程序升级此实例/)).toBeInTheDocument()
    expect(within(settings).queryByRole('switch', { name: '自动更新' })).not.toBeInTheDocument()

    await userEvent.click(await within(settings).findByRole('button', { name: '检查更新' }))
    expect(client.checkForUpdates).toHaveBeenCalledOnce()
    const dialog = await screen.findByRole('dialog', { name: 'MailX 0.10.0' })
    expect(within(dialog).getByRole('button', { name: '在 GitHub 查看' })).toBeInTheDocument()
    expect(await within(settings).findByText('有可用更新：0.10.0')).toBeInTheDocument()
    await userEvent.click(within(dialog).getAllByRole('button', { name: '关闭' })[0])
    await userEvent.click(await within(settings).findByRole('button', { name: '查看更新' }))
    expect(await screen.findByRole('dialog', { name: 'MailX 0.10.0' })).toBeInTheDocument()
  })

  it('reports up to date on the self-hosted About page after a manual check', async () => {
    const client = testClient()
    client.getUpdateState.mockResolvedValue(idle)
    client.checkForUpdates.mockResolvedValue(idle)
    renderWeb(
      <>
        <Toaster />
        <UpdaterProvider client={client}>
          <SettingsDialog client={client} target={{ section: 'about' }} onClose={() => undefined} />
        </UpdaterProvider>
      </>,
    )
    const settings = await screen.findByRole('dialog', { name: '设置' })
    await userEvent.click(await within(settings).findByRole('button', { name: '检查更新' }))
    expect(await within(settings).findByText('已是最新版本')).toBeInTheDocument()
  })

  it('skips the subscription and manual check while server updates are disabled', async () => {
    const client = testClient()
    renderWeb(
      <UpdaterProvider client={client}>
        <SettingsDialog client={client} target={{ section: 'about' }} onClose={() => undefined} />
      </UpdaterProvider>, false,
    )
    expect(await screen.findByText(/版本检查已关闭/)).toBeVisible()
    expect(screen.queryByRole('button', { name: '检查更新' })).toBeNull()
    expect(client.getUpdateState).not.toHaveBeenCalled()
    expect(client.onUpdateState).not.toHaveBeenCalled()
    expect(client.checkForUpdates).not.toHaveBeenCalled()
  })

  it('does not report the idle response from a disabled server as the latest version', async () => {
    const client = testClient()
    client.getUpdateState.mockResolvedValue(idle)
    const settings = renderWeb(
      <>
        <Toaster />
        <UpdaterProvider client={client}>
          <SettingsDialog client={client} target={{ section: 'about' }} onClose={() => undefined} />
        </UpdaterProvider>
      </>,
    )
    client.checkForUpdates.mockImplementation(async () => {
      settings.updateCheckEnabled = false
      settings.revision++
      return idle
    })
    await userEvent.click(await screen.findByRole('button', { name: '检查更新' }))
    expect(await screen.findByText(/版本检查已关闭/)).toBeVisible()
    expect(screen.queryByText('已是最新版本')).toBeNull()
  })

  it('clears the pending check after a manual check was cancelled by turning updates off and on', async () => {
    const client = testClient()
    client.getUpdateState.mockResolvedValue(idle)
    const settings = renderWeb(
      <>
        <Toaster />
        <UpdaterProvider client={client}>
          <SettingsDialog client={client} target={{ section: 'about' }} onClose={() => undefined} />
        </UpdaterProvider>
      </>,
    )
    client.checkForUpdates.mockImplementation(async () => {
      settings.revision += 2
      return idle
    })
    await userEvent.click(await screen.findByRole('button', { name: '检查更新' }))
    await waitFor(() => expect(window.fetch).toHaveBeenCalledTimes(3))
    expect(screen.queryByText('已是最新版本')).toBeNull()
    expect(screen.getByRole('button', { name: '检查更新' })).toBeEnabled()
  })

  it.each([false, true])('handles broadcasts interrupting a post-check refresh (reopen %s)', async (reopen) => {
    const client = testClient()
    client.getUpdateState.mockResolvedValue(idle)
    let emit!: (state: UpdateSnapshot) => void
    client.onUpdateState.mockImplementation(listener => {
      emit = listener
      return () => undefined
    })
    client.checkForUpdates.mockImplementation(async () => {
      emit({ canInstall: false, phase: 'checking' })
      emit(idle)
      return idle
    })
    let notify!: (revision: number) => void
    class Channel {
      onmessage?: (event: MessageEvent) => void
      constructor(name: string) {
        if (name === 'mailx-instance-settings-instance') {
          notify = revision => this.onmessage?.(new MessageEvent('message', { data: revision }))
        }
      }
      close() {}
    }
    vi.stubGlobal('BroadcastChannel', Channel)
    const settings = renderWeb(
      <StartupGate client={client}>
        <Toaster />
        <UpdaterProvider client={client}>
          <SettingsDialog client={client} target={{ section: 'about' }} onClose={() => undefined} />
        </UpdaterProvider>
      </StartupGate>,
    )
    const check = await screen.findByRole('button', { name: '检查更新' })
    let finish!: (response: Response) => void
    vi.mocked(window.fetch).mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    await userEvent.click(check)
    await waitFor(() => expect(window.fetch).toHaveBeenCalledTimes(3))
    settings.updateCheckEnabled = false
    settings.revision++
    if (reopen) vi.mocked(window.fetch).mockReturnValueOnce(new Promise(() => {}))
    act(() => notify(settings.revision))
    if (reopen) {
      await waitFor(() => expect(window.fetch).toHaveBeenCalledTimes(4))
      settings.updateCheckEnabled = true
      settings.revision++
      act(() => notify(settings.revision))
      await waitFor(() => expect(check).toBeEnabled())
    } else {
      expect(await screen.findByText(/版本检查已关闭/)).toBeVisible()
    }
    await act(async () => finish(Response.json({ ok: true, data: { revision: 1, updateCheckEnabled: true } })))
    expect(screen.queryByText('已是最新版本')).toBeNull()
  })
})
