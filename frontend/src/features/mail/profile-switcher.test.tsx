import { useState } from 'react'
import userEvent from '@testing-library/user-event'
import { fireEvent, render, screen, waitFor } from '@/test/render'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { ProfileSwitcher } from './profile-switcher'

const profile = { id: 'work', name: 'Work', color: '#2563eb', accountIds: ['a'], defaultSenderAccountId: null }
const platform = vi.hoisted(() => ({ isMac: true }))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/host')>()),
  get isMac() { return platform.isMac },
}))

describe('ProfileSwitcher', () => {
  it('switches accounts and opens management from the collapsed sidebar', async () => {
    const onSelect = vi.fn()
    const onManage = vi.fn()
    render(<ProfileSwitcher profiles={[profile]} activeProfileId={profile.id} collapsed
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
  beforeEach(() => { platform.isMac = true })
  it.each([3, 10])('keeps All Accounts first and other rows in shortcut order after switching (%i profiles)', async (count) => {
    const user = userEvent.setup()
    const saved = profiles.slice(0, count)
    const slots = count === 3 ? ['id-2', null, 'id-0'] : ['id-5', 'id-3', 'id-9', 'id-0', 'id-4', 'id-2']
    const expected = count === 3
      ? ['全部账号', 'Client 3⌘1', 'Client 1⌘3', 'Client 2']
      : ['全部账号', 'Client 6⌘1', 'Client 4⌘2', 'Client 10⌘3', 'Client 1⌘4', 'Client 5⌘5', 'Client 3⌘6', 'Client 2', 'Client 7', 'Client 8', 'Client 9']
    function Picker() {
      const [active, select] = useState<string | null>(saved[0].id)
      return <ProfileSwitcher profiles={saved} activeProfileId={active} shortcutSlots={slots} onSelect={select} onNew={vi.fn()} onManage={vi.fn()} />
    }
    render(<Picker />)
    const role = count === 3 ? 'menuitemradio' : 'option'
    const trigger = screen.getByRole('button', { name: /Client 1$/ })
    const profileNames = (items: HTMLElement[]) => items
      .filter((item) => !item.getAttribute('data-value')?.startsWith('action:'))
      .map((item) => item.textContent)
    expect(trigger.querySelector('kbd')).toBeNull()
    await user.click(trigger)
    expect(profileNames(await screen.findAllByRole(role))).toEqual(expected)
    expect(screen.getByRole(role, { name: '全部账号' })).not.toHaveAttribute('aria-keyshortcuts')
    expect(screen.getByRole(role, { name: 'Client 1' })).toHaveAttribute('aria-keyshortcuts', count === 3 ? 'Meta+3' : 'Meta+4')
    if (count === 10) {
      const input = screen.getByRole('combobox')
      await user.type(input, 'Client 1')
      expect(screen.getAllByRole(role).map((item) => item.textContent)).toEqual(['Client 10⌘3', 'Client 1⌘4'])
      await user.clear(input)
      expect(profileNames(screen.getAllByRole(role))).toEqual(expected)
    }
    await user.click(screen.getByRole(role, { name: 'Client 2' }))
    await user.click(await screen.findByRole('button', { name: /Client 2$/ }))
    expect(profileNames(await screen.findAllByRole(role))).toEqual(expected)
    const checked = count === 3 ? 'aria-checked' : 'aria-current'
    expect(screen.getByRole(role, { name: 'Client 2' })).toHaveAttribute(checked, 'true')
    await user.click(screen.getByRole(role, { name: '全部账号' }))
    await user.click(await screen.findByRole('button', { name: /当前为全部账号$/ }))
    expect(profileNames(await screen.findAllByRole(role))).toEqual(expected)
    expect(screen.getByRole(role, { name: '全部账号' })).toHaveAttribute(checked, 'true')
  })

  it.each([2, 10])('opens on the current profile and keeps it on Return with %i profiles', async (count) => {
    const user = userEvent.setup()
    const onSelect = vi.fn()
    render(<ProfileSwitcher profiles={profiles.slice(0, count)} activeProfileId="id-1"
      shortcutSlots={['id-0', 'id-1']} onSelect={onSelect} onNew={vi.fn()} onManage={vi.fn()} />)
    const trigger = screen.getByRole('button', { name: /Client 2/ })
    trigger.focus()
    await user.keyboard('{Enter}')
    if (count === 2) await waitFor(() => expect(screen.getByRole('menuitemradio', { name: 'Client 2' })).toHaveFocus())
    else expect(await screen.findByRole('option', { name: 'Client 2' })).toHaveAttribute('aria-selected', 'true')
    await user.keyboard('{Enter}')
    await waitFor(() => expect(trigger).toHaveAttribute('aria-expanded', 'false'))
    expect(onSelect.mock.calls.filter(([id]) => id !== 'id-1')).toEqual([])
    trigger.focus()
    await user.keyboard('{Enter}')
    if (count === 2) await waitFor(() => expect(screen.getByRole('menuitemradio', { name: 'Client 2' })).toHaveFocus())
    else await screen.findByRole('combobox')
    await user.keyboard('{ArrowUp}{Enter}')
    expect(onSelect).toHaveBeenLastCalledWith('id-0')
  })

  it('highlights the exact name, keeps the row order and allows an arrow-key override', async () => {
    const user = userEvent.setup()
    const onSelect = vi.fn()
    render(<ProfileSwitcher profiles={profiles} activeProfileId="id-5" shortcutSlots={['id-9', 'id-0']}
      onSelect={onSelect} onNew={vi.fn()} onManage={vi.fn()} />)
    const trigger = screen.getByRole('button', { name: /Client 6/ })
    for (const moveUp of [false, true]) {
      await user.click(trigger)
      await user.type(await screen.findByRole('combobox'), 'client 1')
      const [prefix, exact] = screen.getAllByRole('option')
      expect(prefix).toHaveTextContent('Client 10')
      expect(exact).toHaveTextContent('Client 1⌘2')
      expect(exact).toHaveAttribute('aria-selected', 'true')
      if (moveUp) await user.keyboard('{ArrowUp}')
      await user.keyboard('{Enter}')
      expect(onSelect).toHaveBeenLastCalledWith(moveUp ? 'id-9' : 'id-0')
    }
  })

  it.each([
    { count: 2, modifier: 'Meta', otherModifier: 'Control', label: '⌘6' },
    { count: 10, modifier: 'Meta', otherModifier: 'Control', label: '⌘6' },
    { count: 2, modifier: 'Control', otherModifier: 'Meta', label: 'Ctrl+6' },
    { count: 10, modifier: 'Control', otherModifier: 'Meta', label: 'Ctrl+6' },
  ])('uses assigned $modifier keys only inside the $count-profile picker', async ({ count, modifier, otherModifier, label }) => {
    platform.isMac = modifier === 'Meta'
    const user = userEvent.setup()
    const onSelect = vi.fn()
    render(<ProfileSwitcher profiles={profiles.slice(0, count)} activeProfileId="id-0"
      shortcutSlots={['id-0', null, null, null, null, 'id-1']} onSelect={onSelect} onNew={vi.fn()} onManage={vi.fn()} />)
    const trigger = screen.getByRole('button', { name: /Client 1/ })
    await user.click(trigger)
    const assigned = await screen.findByRole(count === 2 ? 'menuitemradio' : 'option', { name: 'Client 2' })
    expect(assigned).toHaveAttribute('aria-keyshortcuts', `${modifier}+6`)
    expect(assigned.querySelector('kbd')).toHaveTextContent(label)
    if (count === 10) {
      await user.type(await screen.findByRole('combobox'), 'no match')
      await user.keyboard('{Enter}')
      expect(trigger).toHaveAttribute('aria-expanded', 'true')
    } else {
      await waitFor(() => expect(screen.getByRole('menuitemradio', { name: 'Client 1' })).toHaveFocus())
    }
    await user.keyboard(`{${modifier}>}4{/${modifier}}{${otherModifier}>}6{/${otherModifier}}`)
    expect(onSelect).not.toHaveBeenCalled()
    await user.keyboard(`{${modifier}>}6{/${modifier}}`)
    expect(onSelect).toHaveBeenCalledExactlyOnceWith('id-1')
    await waitFor(() => expect(trigger).toHaveAttribute('aria-expanded', 'false'))
    await user.keyboard(`{${modifier}>}6{/${modifier}}`)
    expect(onSelect).toHaveBeenCalledTimes(1)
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

  it.each([['新建邮箱分组…', 1], ['管理邮箱分组…', 2]] as const)(
    'reaches %s from the search field with arrow keys',
    async (label, steps) => {
      const user = userEvent.setup()
      const onSelect = vi.fn()
      const onNew = vi.fn()
      const onManage = vi.fn()
      render(<ProfileSwitcher profiles={profiles} activeProfileId="id-9"
        onSelect={onSelect} onNew={onNew} onManage={onManage} />)
      await user.click(screen.getByRole('button', { name: /Client 10/ }))
      await waitFor(() => expect(screen.getByRole('combobox')).toHaveFocus())
      await user.keyboard('{ArrowDown}'.repeat(steps))
      expect(screen.getByRole('option', { name: label })).toHaveAttribute('aria-selected', 'true')
      await user.keyboard('{Enter}')
      expect(steps === 1 ? onNew : onManage).toHaveBeenCalledOnce()
      expect(onSelect).not.toHaveBeenCalled()
    },
  )
})
