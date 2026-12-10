import userEvent from '@testing-library/user-event'
import { expect, it, vi } from 'vitest'
import { exampleAccount, testClient } from '@/features/accounts/test-fixtures'
import { AppMenu } from '@/features/app-menu/app-menu'
import * as desktopMenu from '@/features/app-menu/desktop'
import type { Draft, MailProfile } from '@/generated/accounts'
import type { HostOs } from '@/lib/host/env'
import { act, createEvent, fireEvent, render, screen, waitFor, within } from '@/test/render'
import { withTitleBar } from '@/test/title-bar'
import { Workbench } from './workbench'

// Simulate only the shell identity. Workbench still uses the in-memory test client.
const shell = vi.hoisted(() => ({ desktop: false, os: 'linux' as HostOs }))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/lib/host')>(),
  get isMac() { return shell.os === 'macos' },
  get os() { return shell.os },
  onDesktopShell: () => shell.desktop,
}))
vi.mock('@/features/app-menu/desktop', { spy: true })

const work = exampleAccount()
const home = exampleAccount({
  id: 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb',
  mailboxSourceId: 'source-home',
  displayName: '个人邮箱',
  emailAddress: 'home@example.com',
})
const workProfile: MailProfile = { id: 'work', name: 'Work', color: '#1d4ed8', accountIds: [work.id], defaultSenderAccountId: work.id }
const homeProfile: MailProfile = { id: 'home', name: 'Home', color: '#0d9488', accountIds: [home.id], defaultSenderAccountId: home.id }
const originalDraft: Draft = {
  id: '11111111-1111-4111-8111-111111111111',
  accountId: work.id,
  senderAddress: null,
  kind: 'new',
  origin: 'user',
  sourceEmailId: null,
  to: [], cc: [], bcc: [],
  subject: 'Original subject',
  bodyHtml: '<p>Original body</p>',
  bodyText: 'Original body',
  inReplyTo: null, references: null, templateId: null, untouchedFingerprint: null,
  createdAt: '2026-10-23T00:00:00Z', updatedAt: '2026-10-23T00:00:00Z',
  revision: 1, attachments: [],
}

async function setup(os: HostOs, desktop: boolean) {
  shell.os = os
  shell.desktop = desktop
  const client = testClient([work, home])
  await client.updateSettings({
    compose: { defaultAccountId: '', undoSendSeconds: 0, openMode: 'inline' },
    profiles: {
      profiles: [workProfile, homeProfile],
      activeProfileId: workProfile.id,
      shortcutSlots: [workProfile.id, null, null, null, null, homeProfile.id],
    },
  })
  client.updateSettings.mockClear()
  let savedDraft = originalDraft
  client.createDraft.mockResolvedValue(originalDraft)
  client.getDraft.mockImplementation(async (id) => {
    if (id !== savedDraft.id) throw new Error(`Unexpected draft: ${id}`)
    return savedDraft
  })
  client.updateDraft.mockImplementation(async ({ accountId, senderAddress = savedDraft.senderAddress, subject, bodyHtml }) => {
    savedDraft = { ...savedDraft, accountId: accountId ?? savedDraft.accountId, senderAddress, subject, bodyHtml, revision: savedDraft.revision + 1 }
    return savedDraft
  })
  const user = userEvent.setup()
  let dispatchMacMenu: ((id: string) => void) | undefined
  const updateNativeMenu = vi.mocked(desktopMenu.updateNativeMenu).mockClear().mockResolvedValue(undefined)
  if (os === 'macos') {
    vi.mocked(desktopMenu.listMenuWindows).mockResolvedValue([])
    vi.mocked(desktopMenu.listenToMenuEvent).mockImplementation((name, run, subscribed) => {
      if (name === 'mailx://app-menu-action') {
        dispatchMacMenu = run as (id: string) => void
        subscribed?.()
      }
      return () => undefined
    })
  }
  render(withTitleBar(<>
    <Workbench client={client} />
    {os === 'macos' && <AppMenu host={null} chrome={{ platform: 'macos', leading: [], trailing: [], translucent: false,
      state: { focused: true, fullscreen: false, maximized: false } }} />}
  </>))
  await profileButton('Work')
  const nav = screen.getByRole('navigation', { name: '邮箱导航' })
  return {
    client,
    user,
    compose: within(nav).getByRole('button', { name: '写邮件' }),
    dispatchMacMenu: (id: string) => {
      if (!dispatchMacMenu) throw new Error('Native menu did not subscribe')
      act(() => dispatchMacMenu!(id))
    },
    macProfileMenu: () => updateNativeMenu.mock.lastCall?.[0].find(({ id }) => id === 'view')
      ?.items.find(({ id }) => id === 'profiles'),
  }
}

function profileButton(name: string) {
  return screen.findByRole('button', { name: `切换邮箱分组，当前为${name}` })
}

function pressCtrlDigit(key: string, modifiers: KeyboardEventInit = {}) {
  const target = document.activeElement!
  const event = createEvent.keyDown(target, { key, code: `Digit${key}`, ctrlKey: true, ...modifiers })
  fireEvent(target, event)
  return event.defaultPrevented
}

it.each(['macos', 'windows', 'linux'] as const)('switches profiles from navigation and preserves the inline draft on %s', async (os) => {
  const { client, user, compose, dispatchMacMenu, macProfileMenu } = await setup(os, true)
  await user.click(compose)
  const editor = within(await screen.findByRole('region', { name: '写邮件' }))
  const body = await editor.findByRole('textbox', { name: '正文' }, { timeout: 5000 })
  expect(client.createDraft).toHaveBeenCalledWith(expect.objectContaining({ accountId: work.id }))
  expect(body).toHaveAttribute('contenteditable', 'true')
  act(() => body.focus())
  expect(body).toHaveFocus()
  if (os === 'macos') {
    await waitFor(() => expect(macProfileMenu()?.enabled).toBe(false))
    dispatchMacMenu('switchProfile:home')
  } else {
    expect(pressCtrlDigit('6')).toBe(false)
  }
  expect(client.updateSettings).not.toHaveBeenCalled()

  act(() => compose.focus())
  expect(compose).toHaveFocus()
  if (os === 'macos') {
    await waitFor(() => expect(macProfileMenu()).toMatchObject({
      enabled: true,
      items: expect.arrayContaining([expect.objectContaining({ id: 'switchProfile:home', accelerator: 'Cmd+6', enabled: true })]),
    }))
    dispatchMacMenu('switchProfile:home')
  } else {
    expect(pressCtrlDigit('2')).toBe(false)
    expect(pressCtrlDigit('6', { altKey: true })).toBe(false)
    expect(client.updateSettings).not.toHaveBeenCalled()
    expect(pressCtrlDigit('6')).toBe(true)
  }
  await profileButton('Home')
  expect((await client.getSettings()).settings.profiles.activeProfileId).toBe(homeProfile.id)
  await waitFor(() => expect(client.listEmails).toHaveBeenLastCalledWith(expect.objectContaining({ accountIds: [home.id] })))
  const switchedEditor = within(screen.getByRole('region', { name: '写邮件' }))
  expect(switchedEditor.getByRole('combobox', { name: '发件人' })).toHaveTextContent(work.emailAddress)
  expect(switchedEditor.getByRole('textbox', { name: '正文' })).toHaveTextContent(originalDraft.bodyText)
  const subject = switchedEditor.getByRole('textbox', { name: '主题' })
  expect(subject).toHaveValue(originalDraft.subject)
  act(() => subject.focus())
  await user.keyboard('{End} edited')
  await waitFor(() => expect(client.updateDraft).toHaveBeenLastCalledWith(expect.objectContaining({
    id: originalDraft.id,
    accountId: work.id,
    senderAddress: originalDraft.senderAddress,
    subject: 'Original subject edited',
    bodyHtml: originalDraft.bodyHtml,
  })))
  expect(client.createDraft).toHaveBeenCalledTimes(1)
  expect(client.deleteDraft).not.toHaveBeenCalled()
})

it('leaves the browser Ctrl+number shortcut unclaimed', async () => {
  const { client, compose } = await setup('windows', false)
  act(() => compose.focus())
  expect(compose).toHaveFocus()
  expect(pressCtrlDigit('6')).toBe(false)
  expect(client.updateSettings).not.toHaveBeenCalled()
  expect(await profileButton('Work')).toBeInTheDocument()
})
