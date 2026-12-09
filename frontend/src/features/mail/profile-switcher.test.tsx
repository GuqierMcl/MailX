import userEvent from '@testing-library/user-event'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import { describe, expect, it, vi } from 'vitest'
import { ProfileSwitcher } from './profile-switcher'

const profile = { id: 'work', name: 'Work', color: '#2563eb', accountIds: ['a'], defaultSenderAccountId: null }

describe('ProfileSwitcher', () => {
  it.each([false, true])('provides one named trigger and scoped choices (collapsed=%s)', async (collapsed) => {
    const onSelect = vi.fn()
    const onManage = vi.fn()
    render(<ProfileSwitcher profiles={[profile]} activeProfileId={profile.id} collapsed={collapsed}
      onSelect={onSelect} onNew={vi.fn()} onManage={onManage} />)
    const trigger = screen.getByRole('button', { name: '切换邮箱分组，当前为Work' })
    fireEvent.click(trigger)
    expect(await screen.findByRole('menuitemradio', { name: 'Work', checked: true })).toBeInTheDocument()
    fireEvent.click(screen.getByRole('menuitemradio', { name: '全部账号' }))
    expect(onSelect).toHaveBeenCalledExactlyOnceWith(null)
    await waitFor(() => expect(screen.queryByRole('menu')).not.toBeInTheDocument())
    fireEvent.click(trigger)
    fireEvent.click(await screen.findByRole('menuitem', { name: '管理邮箱分组…' }))
    await waitFor(() => expect(onManage).toHaveBeenCalledOnce())
  })
})

describe('profile shortcut labels', () => {
  const profiles = Array.from({ length: 10 }, (_, i) => ({ ...profile, id: `id-${i}`, name: `Client ${i + 1}` }))
  it('labels the assigned ID after reordering and leaves the closed sidebar and All Accounts unnumbered', async () => {
    const { rerender } = render(<ProfileSwitcher profiles={profiles.slice(0, 2)} activeProfileId="id-0"
      shortcutSlots={['id-1', null, 'id-0']} onSelect={vi.fn()} onNew={vi.fn()} onManage={vi.fn()} />)
    expect(screen.queryByText('⌘3')).not.toBeInTheDocument()
    rerender(<ProfileSwitcher profiles={profiles.slice(0, 2).reverse()} activeProfileId="id-0"
      shortcutSlots={['id-1', null, 'id-0']} onSelect={vi.fn()} onNew={vi.fn()} onManage={vi.fn()} />)
    fireEvent.click(screen.getByRole('button', { name: /Client 1/ }))
    expect(await screen.findByRole('menuitemradio', { name: 'Client 1', checked: true })).toHaveAttribute('aria-keyshortcuts', 'Meta+3')
    expect(screen.getByRole('menuitemradio', { name: 'Client 2' })).toHaveTextContent('⌘1')
    expect(screen.getByRole('menuitemradio', { name: '全部账号' })).not.toHaveAttribute('aria-keyshortcuts')
    expect(screen.queryByText('⌘2')).not.toBeInTheDocument()
  })

  it('can filter ten profiles, cancel, or choose a result without a fixed shortcut', async () => {
    const onSelect = vi.fn()
    const user = userEvent.setup()
    render(<ProfileSwitcher profiles={profiles} activeProfileId="id-0" shortcutSlots={['id-0', 'id-1']}
      onSelect={onSelect} onNew={vi.fn()} onManage={vi.fn()} />)
    const trigger = screen.getByRole('button', { name: /Client 1/ })
    await user.click(trigger)
    const input = await screen.findByRole('combobox')
    expect(await screen.findByRole('option', { name: /Client 1$/ })).toHaveAttribute('aria-current', 'true')
    expect(screen.getByRole('option', { name: 'Client 1' })).toHaveAttribute('aria-selected', 'true')
    await user.type(input, 'Client 10')
    expect(screen.getAllByRole('option')).toHaveLength(1)
    await user.keyboard('{Escape}')
    expect(onSelect).not.toHaveBeenCalled()
    await waitFor(() => expect(screen.queryByRole('combobox')).not.toBeInTheDocument())
    await user.click(trigger)
    await user.type(await screen.findByRole('combobox'), 'Client 10')
    await waitFor(() => expect(screen.getByRole('option', { name: 'Client 10' })).toHaveAttribute('aria-selected', 'true'))
    expect(screen.getByRole('combobox')).toHaveFocus()
    await user.keyboard('{Enter}')
    expect(onSelect).toHaveBeenCalledExactlyOnceWith('id-9')
  })
})
