import { act, render, screen, waitFor } from '@testing-library/react'
import { afterEach, expect, it, vi } from 'vitest'
import * as tauri from '@tauri-apps/api/core'
import type { MailProfile } from '@/generated/accounts'
import { AppMenu } from './app-menu'
import * as desktop from './desktop'
import type { MenuGroup } from './model'
import { useProfileMenuCommands } from './profile-commands'

vi.mock('@tauri-apps/api/core', { spy: true })
vi.mock('./desktop', { spy: true })
vi.mock('@/lib/composer-window', () => ({ windowRole: vi.fn(() => ({ kind: 'main' })) }))

afterEach(() => vi.restoreAllMocks())

const work: MailProfile = { id: 'work', name: 'Work', accountIds: ['a'], color: '#2563eb', defaultSenderAccountId: null }
const home: MailProfile = { ...work, id: 'home', name: 'Home' }

it('publishes native options in shortcut order and only moves the checkmark on selection', async () => {
  vi.mocked(tauri.isTauri).mockReturnValue(true)
  vi.mocked(desktop.listMenuWindows).mockResolvedValue([])
  vi.mocked(desktop.currentMenuWindow).mockReturnValue('main')
  const update = vi.mocked(desktop.updateNativeMenu).mockResolvedValue(undefined)
  let dispatch: (id: string) => void = () => undefined
  vi.mocked(desktop.listenToMenuEvent).mockImplementation((name, run, subscribed) => {
    if (name === 'mailx://app-menu-action') {
      dispatch = run as (id: string) => void
      subscribed?.()
    }
    return () => undefined
  })
  const switchTo = vi.fn()
  function Menu({ profiles, active = work.id, draft = false, picker = false }: { profiles: MailProfile[]; active?: string; draft?: boolean; picker?: boolean }) {
    useProfileMenuCommands({ profiles, activeProfileId: active, shortcutSlots: [work.id, home.id], enabled: !draft, onSelect: switchTo })
    return <>
      <button data-profile-picker aria-expanded={picker}>Profile picker</button>
      <input aria-label="Mail subject" />
      <AppMenu host={null} chrome={{ platform: 'macos', leading: [], trailing: [], translucent: false,
        state: { focused: true, fullscreen: false, maximized: false } }} />
    </>
  }
  const travel = { ...home, id: 'travel', name: 'Travel' }
  const { rerender } = render(<Menu profiles={[travel, home, work]} />)
  const profileMenu = () => (update.mock.lastCall?.[0] as MenuGroup[] | undefined)?.find(({ id }) => id === 'view')
    ?.items.find(({ id }) => id === 'profiles')
  await waitFor(() => expect(profileMenu()?.items).toEqual([
    expect.objectContaining({ label: 'Work', checked: true, accelerator: 'Cmd+1' }),
    expect.objectContaining({ label: 'Home', checked: false, accelerator: 'Cmd+2' }),
    expect.objectContaining({ id: 'switchProfile:all', checked: false }),
    expect.objectContaining({ label: 'Travel', checked: false }),
  ]))
  expect(profileMenu()?.items?.slice(2).map(({ accelerator }) => accelerator)).toEqual([undefined, undefined])
  rerender(<Menu profiles={[work, travel, home]} active={travel.id} />)
  await waitFor(() => expect(profileMenu()?.items?.map(({ id, checked }) => [id, checked])).toEqual([
    ['switchProfile:work', false], ['switchProfile:home', false], ['switchProfile:all', false], ['switchProfile:travel', true],
  ]))
  const renamed = { ...home, name: 'Personal' }
  rerender(<Menu profiles={[renamed, work]} />)
  await waitFor(() => expect(profileMenu()?.items?.[1]).toMatchObject({ label: 'Personal', accelerator: 'Cmd+2' }))

  act(() => dispatch('switchProfile:home'))
  expect(switchTo).toHaveBeenCalledExactlyOnceWith(home.id)
  switchTo.mockClear()
  act(() => screen.getByRole('textbox').focus())
  await waitFor(() => expect(profileMenu()?.enabled).toBe(false))
  act(() => dispatch('switchProfile:home'))
  expect(switchTo).not.toHaveBeenCalled()

  act(() => screen.getByRole('button', { name: 'Profile picker' }).focus())
  await waitFor(() => expect(profileMenu()?.enabled).toBe(true))
  rerender(<Menu profiles={[renamed, work]} picker />)
  await waitFor(() => expect(profileMenu()?.enabled).toBe(false))
  act(() => dispatch('switchProfile:home'))
  expect(switchTo).not.toHaveBeenCalled()

  rerender(<Menu profiles={[renamed, work]} draft />)
  expect(profileMenu()?.items?.[1]).toMatchObject({ label: 'Personal', enabled: false })
  act(() => dispatch('switchProfile:home'))
  expect(switchTo).not.toHaveBeenCalled()
})
