import { render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'

const state = vi.hoisted(() => ({ os: 'macos', nowBroken: false }))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/lib/host')>(),
  get os() { return state.os },
}))
vi.mock('./now-pane', () => ({
  NowPane: () => {
    if (state.nowBroken) throw new Error('page bug')
    return <p>now page</p>
  },
}))

import { AccountsDialog } from '@/features/accounts/accounts-dialog'
import { SettingsDialog } from './settings-dialog'

function renderSettings(section: 'general' | 'appearance' = 'general') {
  const client = testClient()
  render(<SettingsDialog client={client} target={{ section }} onClose={() => undefined} />)
  return { client, dialog: screen.getByRole('dialog', { name: '设置' }) }
}

beforeEach(() => {
  state.os = 'macos'
  state.nowBroken = false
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

  it('keeps visually hidden text inside the page scroller', async () => {
    const { dialog } = renderSettings('appearance')
    const hidden = await waitFor(() => {
      const element = [...dialog.querySelectorAll<HTMLElement>('main .sr-only')].at(-1)
      expect(element).toBeDefined()
      return element!
    })
    const scroller = hidden.closest('[data-slot="settings-detail-scroll"]')
    expect(scroller).toHaveClass('relative', 'overflow-y-auto')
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

  it('renders the page again on retry', async () => {
    const { dialog } = renderSettings()
    await userEvent.click(within(dialog).getByRole('button', { name: '此刻' }))
    state.nowBroken = false
    await userEvent.click(within(dialog).getByRole('button', { name: '重试' }))
    expect(within(dialog).getByText('now page')).toBeInTheDocument()
    expect(within(dialog).queryByRole('alert')).not.toBeInTheDocument()
  })
})
