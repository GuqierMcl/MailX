import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import type { WebSession } from '@/features/web-auth/web-instance-security-context'
import { WebSessionContext } from '@/features/web-auth/web-instance-security-context'

const state = vi.hoisted(() => ({
  os: 'macos',
  webTransport: false,
  exportSearch: false,
  nowBroken: false,
  contactsBrokenTab: null as string | null,
  serverBrokenMode: null as null | 'overview' | 'export',
  brokenAccountId: null as string | null,
  profilesBroken: false,
}))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/lib/host')>(),
  get os() { return state.os },
}))
vi.mock('@/lib/host/env', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/lib/host/env')>(),
  get webTransport() { return state.webTransport },
}))
vi.mock('@/features/attachment-export/api', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/features/attachment-export/api')>()
  return {
    ...actual,
    useExportSearch: (enabled: boolean) => (state.exportSearch ? enabled : actual.useExportSearch(enabled)),
  }
})
vi.mock('./now-pane', () => ({
  NowPane: () => {
    if (state.nowBroken) throw new Error('page bug')
    return <p>now page</p>
  },
}))
vi.mock('./contacts-pane', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./contacts-pane')>()
  return {
    ...actual,
    ContactsPane: (props: Parameters<typeof actual.ContactsPane>[0]) => {
      if (state.contactsBrokenTab !== null) {
        const tab = props.initialTabRequest?.tab ?? 'incoming'
        if (tab === state.contactsBrokenTab) throw new Error('contacts tab bug')
        return <p data-testid="contacts-pane-stub">contacts:{tab}</p>
      }
      return <actual.ContactsPane {...props} />
    },
  }
})
vi.mock('./web-server-pane', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./web-server-pane')>()
  return {
    ...actual,
    WebServerPane: (props: Parameters<typeof actual.WebServerPane>[0]) => {
      if (state.serverBrokenMode === 'overview') {
        if (!props.exportsNav?.page) throw new Error('server overview bug')
        return <p data-testid="server-pane-stub">export:{props.exportsNav.page.tab}</p>
      }
      if (state.serverBrokenMode === 'export') {
        if (props.exportsNav?.page) throw new Error('export page bug')
        return (
          <div data-testid="server-pane-stub">
            <p>server:overview</p>
            <button type="button" onClick={() => props.exportsNav?.open()}>open-exports</button>
          </div>
        )
      }
      return <actual.WebServerPane {...props} />
    },
  }
})
vi.mock('@/features/accounts/account-header', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/features/accounts/account-header')>()
  return {
    ...actual,
    AccountHeader: (props: Parameters<typeof actual.AccountHeader>[0]) => {
      if (state.brokenAccountId === props.account.id) throw new Error('account page bug')
      return <actual.AccountHeader {...props} />
    },
  }
})
vi.mock('@/features/accounts/mail-profiles-page', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/features/accounts/mail-profiles-page')>()
  return {
    ...actual,
    MailProfilesPage: (props: Parameters<typeof actual.MailProfilesPage>[0]) => {
      if (state.profilesBroken) throw new Error('profiles page bug')
      return <actual.MailProfilesPage {...props} />
    },
  }
})

import { AccountsDialog } from '@/features/accounts/accounts-dialog'
import { SettingsDialog, type SettingsTarget } from './settings-dialog'

const webSession: WebSession = {
  owner: { email: 'owner@example.test', displayName: 'Owner', totpEnabled: false },
  instanceId: 'inst-1',
  sessionGeneration: 1,
  loginMethod: 'local',
  expiresAt: Math.floor(Date.now() / 1000) + 3600,
  updateSession: vi.fn(),
  notifyOtherTabs: vi.fn(),
  onLoggedOut: vi.fn(),
}

function renderSettings(section: SettingsTarget['section'] = 'general', targetOverride?: SettingsTarget) {
  const client = testClient()
  const onClose = vi.fn()
  const view = render(<SettingsDialog client={client} target={targetOverride ?? { section }} onClose={onClose} />)
  return { client, onClose, view, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

function renderWebSettings(target: SettingsTarget) {
  const client = testClient()
  const onClose = vi.fn()
  const view = render(
    <WebSessionContext.Provider value={webSession}>
      <SettingsDialog client={client} target={target} onClose={onClose} />
    </WebSessionContext.Provider>,
  )
  return { client, onClose, view, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

beforeEach(() => {
  state.os = 'macos'
  state.webTransport = false
  state.exportSearch = false
  state.nowBroken = false
  state.contactsBrokenTab = null
  state.serverBrokenMode = null
  state.brokenAccountId = null
  state.profilesBroken = false
})

afterEach(() => {
  vi.restoreAllMocks()
})

// jsdom has no layout or compositor, so these guard the classes that were
// measured in real engines; see "设置导航" in docs/development/validation.md.
describe('the right-hand side of the settings and accounts dialogs (#983)', () => {
  it.each([
    { os: 'windows', layer: true },
    { os: 'macos', layer: false },
    { os: 'linux', layer: false },
  ])('gets a GPU layer of its own only where ClearType needs it: $os', async ({ os, layer }) => {
    state.os = os
    const { dialog } = renderSettings()
    const accounts = [exampleAccount()]
    render(<AccountsDialog client={testClient(accounts)} target={{}} accounts={accounts} syncStates={{}}
      onClose={() => undefined} onAddAccount={() => undefined} onAccountsChanged={() => undefined} />)
    const accountsDialog = await screen.findByRole('dialog', { name: '邮箱账号' })
    for (const main of [dialog, accountsDialog].map((item) => item.querySelector('main')!)) {
      expect(main).toHaveClass('overflow-hidden', 'bg-(--settings-canvas)')
      expect(main.classList.contains('transform-gpu')).toBe(layer)
    }
  })

  it('keeps all visually hidden text inside the page scrollers', async () => {
    const { dialog } = renderSettings('appearance')
    const settingsHidden = await waitFor(() => {
      const elements = [...dialog.querySelectorAll<HTMLElement>('main .sr-only')]
      expect(elements.length).toBeGreaterThan(0)
      return elements
    })
    for (const element of settingsHidden) {
      const scroller = element.closest('[data-slot="settings-detail-scroll"]')
      expect(scroller).toHaveClass('relative', 'overflow-y-auto')
    }

    const accounts = [exampleAccount()]
    const profile = { id: 'work', name: 'Work', accountIds: [accounts[0].id], color: '#2563eb', defaultSenderAccountId: null }
    render(
      <AccountsDialog
        client={testClient(accounts)}
        target={{ section: 'profiles' }}
        accounts={accounts}
        syncStates={{}}
        onClose={() => undefined}
        onAddAccount={() => undefined}
        onAccountsChanged={() => undefined}
        profiles={{
          items: [profile],
          shortcutSlots: [profile.id],
          busy: false,
          onNew: vi.fn(),
          onEdit: vi.fn(),
          onReorder: vi.fn().mockResolvedValue(undefined),
        }}
      />,
    )
    const accountsDialog = await screen.findByRole('dialog', { name: '邮箱账号' })
    const accountsHidden = await waitFor(() => {
      const elements = [...accountsDialog.querySelectorAll<HTMLElement>('main .sr-only')]
      expect(elements.length).toBeGreaterThan(0)
      return elements
    })
    for (const element of accountsHidden) {
      const scroller = element.closest('[data-slot="accounts-detail-scroll"]')
      expect(scroller).toHaveClass('relative', 'overflow-y-auto')
    }
  })
})

describe('a settings page that fails to render', () => {
  beforeEach(() => {
    state.nowBroken = true
    // React logs every caught render error; keep the test output readable.
    vi.spyOn(console, 'error').mockImplementation(() => undefined)
  })

  it('shows a notice in its place and leaves the other pages usable', async () => {
    const { client, dialog } = renderSettings()
    await userEvent.click(within(dialog).getByRole('button', { name: '此刻' }))
    expect(within(dialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')
    expect(within(dialog).getByRole('heading', { name: '此刻' })).toBeInTheDocument()
    expect(client.reportUiFailure).toHaveBeenCalledWith('app')

    await userEvent.click(within(dialog).getByRole('button', { name: '外观' }))
    expect(within(dialog).queryByText('无法显示此设置页')).not.toBeInTheDocument()
    expect(within(dialog).getByRole('heading', { name: '外观' })).toBeInTheDocument()
    expect(await within(dialog).findByText('强调色')).toBeInTheDocument()

    state.nowBroken = false
    await userEvent.click(within(dialog).getByRole('button', { name: '此刻' }))
    expect(within(dialog).getByText('now page')).toBeInTheDocument()
  })

  it('renders the page again on retry and reports only once per failure', async () => {
    const { client, dialog } = renderSettings()
    await userEvent.click(within(dialog).getByRole('button', { name: '此刻' }))
    expect(client.reportUiFailure).toHaveBeenCalledTimes(1)
    expect(client.reportUiFailure).toHaveBeenLastCalledWith('app')

    // Repeated retries while still broken log one failure per attempt without storming.
    await userEvent.click(within(dialog).getByRole('button', { name: '重试' }))
    expect(client.reportUiFailure).toHaveBeenCalledTimes(2)
    await userEvent.click(within(dialog).getByRole('button', { name: '重试' }))
    expect(client.reportUiFailure).toHaveBeenCalledTimes(3)

    state.nowBroken = false
    await userEvent.click(within(dialog).getByRole('button', { name: '重试' }))
    expect(within(dialog).getByText('now page')).toBeInTheDocument()
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(client.reportUiFailure).toHaveBeenCalledTimes(3)
  })

  it('recovers via retained search results in wide windows and clears search on Escape from Retry', async () => {
    const { dialog, onClose } = renderSettings('general')
    const input = within(dialog).getByRole('combobox', { name: '搜索设置' })
    const option = (id: string) => dialog.querySelector<HTMLElement>(`[data-settings-search-option="${id}"]`)!

    await userEvent.type(input, '排列')
    await userEvent.click(option('now.arrangement'))
    expect(within(dialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')
    expect(input).toHaveValue('排列')
    expect(within(dialog).getByTestId('settings-search-panel')).toBeVisible()

    const retry = within(dialog).getByRole('button', { name: '重试' })
    retry.focus()
    await userEvent.keyboard('{Escape}')
    expect(onClose).not.toHaveBeenCalled()
    expect(input).toHaveValue('')
    expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()
    expect(within(dialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')

    await userEvent.type(input, '排列')
    await userEvent.click(option('now.arrangement'))
    await userEvent.click(option('appearance.sidebar.order'))
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(dialog).getByRole('heading', { name: '外观' })).toBeInTheDocument()
    expect(input).toHaveValue('排列')
  })

  it('recovers via reopened search results in narrow windows', async () => {
    const original = window.matchMedia
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: query === '(max-width: 767px)',
      media: query,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }))
    try {
      const { dialog, onClose } = renderSettings('general')
      const input = within(dialog).getByRole('combobox', { name: '搜索设置' })
      const option = (id: string) => dialog.querySelector<HTMLElement>(`[data-settings-search-option="${id}"]`)!

      await userEvent.type(input, '排列')
      await userEvent.click(option('now.arrangement'))
      expect(within(dialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')
      expect(input).toHaveValue('排列')
      expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()

      await userEvent.click(input)
      expect(within(dialog).getByTestId('settings-search-panel')).toBeVisible()
      const retry = within(dialog).getByRole('button', { name: '重试' })
      retry.focus()
      await userEvent.keyboard('{Escape}')
      expect(onClose).not.toHaveBeenCalled()
      expect(input).toHaveValue('')
      expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()

      await userEvent.type(input, '排列')
      await userEvent.click(option('now.arrangement'))
      await userEvent.click(input)
      await userEvent.click(option('appearance.sidebar.order'))
      expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
      expect(within(dialog).getByRole('heading', { name: '外观' })).toBeInTheDocument()
      expect(input).toHaveValue('排列')
      expect(within(dialog).queryByTestId('settings-search-panel')).not.toBeInTheDocument()
    } finally {
      window.matchMedia = original
    }
  })

  it('resets the boundary when switching between server overview and export subpages', async () => {
    state.nowBroken = false
    state.webTransport = true
    state.exportSearch = true
    state.serverBrokenMode = 'overview'
    const first = renderWebSettings({ section: 'server' })
    expect(within(first.dialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')

    const input = within(first.dialog).getByRole('combobox', { name: '搜索设置' })
    await userEvent.type(input, 'NAS')
    await userEvent.click(first.dialog.querySelector<HTMLElement>('[data-settings-search-option="server.exports"]')!)
    expect(within(first.dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(first.dialog).getByTestId('server-pane-stub')).toHaveTextContent('export:settings')

    // Export page opened directly crashes, and header Back returns to a working overview.
    first.view.unmount()
    state.serverBrokenMode = 'export'
    const second = renderWebSettings({ section: 'server', exportTasks: {} })
    const secondDialog = second.dialog
    expect(within(secondDialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')
    await userEvent.click(within(secondDialog).getByRole('button', { name: '返回服务端' }))
    expect(within(secondDialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(secondDialog).getByTestId('server-pane-stub')).toHaveTextContent('server:overview')

    // Entering exports via button when overview works crashes, and Escape exits back to overview.
    await userEvent.click(within(secondDialog).getByRole('button', { name: 'open-exports' }))
    expect(within(secondDialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')
    await userEvent.keyboard('{Escape}')
    expect(second.onClose).not.toHaveBeenCalled()
    expect(within(secondDialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(secondDialog).getByTestId('server-pane-stub')).toHaveTextContent('server:overview')
  })

  it('resets the boundary when switching tabs within the contacts section', async () => {
    state.nowBroken = false
    state.contactsBrokenTab = 'priority'
    const { dialog } = renderSettings('general')
    const input = within(dialog).getByRole('combobox', { name: '搜索设置' })

    await userEvent.type(input, '优先')
    await userEvent.click(dialog.querySelector<HTMLElement>('[data-settings-search-option="contacts.priority"]')!)
    expect(within(dialog).getByRole('alert')).toHaveTextContent('无法显示此设置页')

    await userEvent.clear(input)
    await userEvent.type(input, '已屏蔽')
    await userEvent.click(dialog.querySelector<HTMLElement>('[data-settings-search-option="contacts.blocked"]')!)
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
    expect(within(dialog).getByTestId('contacts-pane-stub')).toHaveTextContent('contacts:blocked')
  })

  it('resets the boundary on hot reopen and close-then-reopen of the same section', () => {
    const client = testClient()
    const onClose = vi.fn()
    const view = render(<SettingsDialog client={client} target={{ section: 'now' }} onClose={onClose} />)
    expect(screen.getByRole('alert')).toHaveTextContent('无法显示此设置页')

    state.nowBroken = false
    view.rerender(<SettingsDialog client={client} target={{ section: 'now' }} onClose={onClose} />)
    expect(screen.getByText('now page')).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()

    state.nowBroken = true
    const sameTarget: SettingsTarget = { section: 'now' }
    view.rerender(<SettingsDialog client={client} target={sameTarget} onClose={onClose} />)
    expect(screen.getByRole('alert')).toHaveTextContent('无法显示此设置页')

    view.rerender(<SettingsDialog client={client} target={null} onClose={onClose} />)
    state.nowBroken = false
    view.rerender(<SettingsDialog client={client} target={sameTarget} onClose={onClose} />)
    expect(screen.getByText('now page')).toBeInTheDocument()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})

describe('an accounts or profiles page that fails to render', () => {
  beforeEach(() => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined)
  })

  it('isolates crashes across accounts, profiles, retry, hot reopen, and close-then-reopen', async () => {
    const first = exampleAccount()
    const second = exampleAccount({
      id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
      displayName: '个人邮箱',
      emailAddress: 'me@example.com',
      color: '#16a34a',
    })
    const accounts = [first, second]
    const client = testClient(accounts)
    const profiles = {
      items: [{ id: 'work', name: 'Work', accountIds: [first.id], color: '#2563eb', defaultSenderAccountId: null }],
      busy: false,
      onNew: vi.fn(),
      onEdit: vi.fn(),
      onReorder: vi.fn().mockResolvedValue(undefined),
    }

    state.brokenAccountId = first.id
    const target = { accountId: first.id }
    const view = render(
      <AccountsDialog
        client={client}
        target={target}
        accounts={accounts}
        syncStates={{}}
        onClose={vi.fn()}
        onAccountsChanged={vi.fn()}
        onAddAccount={vi.fn()}
        profiles={profiles}
      />,
    )
    const dialog = screen.getByRole('dialog', { name: '邮箱账号' })
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('无法显示此页面')
    expect(client.reportUiFailure).toHaveBeenCalledTimes(1)
    expect(client.reportUiFailure).toHaveBeenLastCalledWith('app')

    await userEvent.click(within(dialog).getByRole('button', { name: /^个人邮箱/ }))
    expect(within(dialog).queryByText('无法显示此页面')).not.toBeInTheDocument()
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue('个人邮箱')

    state.profilesBroken = true
    await userEvent.click(within(dialog).getByRole('button', { name: '邮箱分组' }))
    expect(within(dialog).getByRole('alert')).toHaveTextContent('无法显示此页面')
    expect(client.reportUiFailure).toHaveBeenCalledTimes(2)

    await userEvent.click(within(dialog).getByRole('button', { name: /^个人邮箱/ }))
    expect(within(dialog).queryByText('无法显示此页面')).not.toBeInTheDocument()
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue('个人邮箱')

    await userEvent.click(within(dialog).getByRole('button', { name: /^工作邮箱/ }))
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('无法显示此页面')
    state.brokenAccountId = null
    await userEvent.click(within(dialog).getByRole('button', { name: '重试' }))
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue('工作邮箱')
    expect(within(dialog).queryByText('无法显示此页面')).not.toBeInTheDocument()

    // Hot reopen resets the boundary.
    state.brokenAccountId = first.id
    view.rerender(
      <AccountsDialog
        client={client}
        target={{ accountId: first.id }}
        accounts={accounts}
        syncStates={{}}
        onClose={vi.fn()}
        onAccountsChanged={vi.fn()}
        onAddAccount={vi.fn()}
        profiles={profiles}
      />,
    )
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('无法显示此页面')
    state.brokenAccountId = null
    view.rerender(
      <AccountsDialog
        client={client}
        target={{ accountId: first.id }}
        accounts={accounts}
        syncStates={{}}
        onClose={vi.fn()}
        onAccountsChanged={vi.fn()}
        onAddAccount={vi.fn()}
        profiles={profiles}
      />,
    )
    expect(await within(dialog).findByLabelText('账号名称')).toHaveValue('工作邮箱')

    // Close and reopen with the same target object reference also resets the boundary.
    state.brokenAccountId = first.id
    view.rerender(
      <AccountsDialog
        client={client}
        target={null}
        accounts={accounts}
        syncStates={{}}
        onClose={vi.fn()}
        onAccountsChanged={vi.fn()}
        onAddAccount={vi.fn()}
        profiles={profiles}
      />,
    )
    view.rerender(
      <AccountsDialog
        client={client}
        target={target}
        accounts={accounts}
        syncStates={{}}
        onClose={vi.fn()}
        onAccountsChanged={vi.fn()}
        onAddAccount={vi.fn()}
        profiles={profiles}
      />,
    )
    expect(await screen.findByRole('alert')).toHaveTextContent('无法显示此页面')
    view.rerender(
      <AccountsDialog
        client={client}
        target={null}
        accounts={accounts}
        syncStates={{}}
        onClose={vi.fn()}
        onAccountsChanged={vi.fn()}
        onAddAccount={vi.fn()}
        profiles={profiles}
      />,
    )
    state.brokenAccountId = null
    view.rerender(
      <AccountsDialog
        client={client}
        target={target}
        accounts={accounts}
        syncStates={{}}
        onClose={vi.fn()}
        onAccountsChanged={vi.fn()}
        onAddAccount={vi.fn()}
        profiles={profiles}
      />,
    )
    expect(await screen.findByLabelText('账号名称')).toHaveValue('工作邮箱')
    expect(screen.queryByText('无法显示此页面')).not.toBeInTheDocument()
  })
})
