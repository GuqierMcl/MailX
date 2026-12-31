import { act, fireEvent, render, screen, waitFor, within } from '@/test/render'
import userEvent from '@testing-library/user-event'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { EmailDetail, EmailPage, EmailSummary, Folder } from '@/generated/accounts'
import { exampleAccount, exampleFolderSyncState, exampleSyncState, testClient } from '@/features/accounts/test-fixtures'
import { Toaster } from '@/components/ui/toast'
import { installBrowserDefaultGuards } from '@/lib/browser-defaults'
import { withTitleBar } from '@/test/title-bar'
import { registerBodyHeightListener } from './body-height'
import {
  createNavigationHistoryController,
  MAX_NAVIGATION_HISTORY,
  sameMailbox,
  type NavigationSnapshot,
} from './use-workbench-navigation'

const hostState = vi.hoisted(() => ({ isMac: false, desktop: false, os: 'linux' }))
vi.mock('@/lib/host', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/lib/host')>(),
  get isMac() { return hostState.isMac },
  get os() { return hostState.os },
  onDesktopShell: () => hostState.desktop,
}))

import { Workbench } from './workbench'

const account = exampleAccount({ displayName: '工作邮箱' })
const inbox: Folder = {
  id: 'inbox', accountId: account.id, parentId: null, name: 'inbox', role: 'inbox',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}
const sent: Folder = {
  id: 'sent', accountId: account.id, parentId: null, name: 'Sent', role: 'sent',
  selectable: true, countsKnown: true, unreadCount: 0, totalCount: 0, archivedCount: 0, origin: 'remote', archivedUnreadCount: 0,
}
const alice = { name: 'Alice', address: 'alice@example.com' }
const bob = { name: 'Bob', address: 'bob@example.com' }

function email(id: string, from: { name: string | null; address: string }, overrides: Partial<EmailSummary> = {}): EmailSummary {
  return {
    senderGroup: null,
    id, accountId: account.id, folderId: inbox.id, subject: `主题 ${id}`, from, preview: '',
    receivedAt: '2026-09-20T09:00:00.000Z', isRead: true, isStarred: false,
    hasAttachment: false, bodyState: 'ready', previewState: 'ready', offlineState: 'offlineReady', pendingChanges: false, matchSnippet: null, to: { addresses: [], total: 0 }, localOnly: false, archived: false, ...overrides,
  }
}

const inboxItems: EmailSummary[] = [
  email('a1', alice, { receivedAt: '2026-09-20T09:00:00.000Z' }),
  email('b1', bob, { receivedAt: '2026-09-20T08:00:00.000Z' }),
  email('a2', alice, { receivedAt: '2026-09-19T09:00:00.000Z' }),
]
const sentItems: EmailSummary[] = [
  email('s1', { name: 'Me', address: account.emailAddress }, { folderId: sent.id, subject: '已发送 s1', receivedAt: '2026-09-20T07:00:00.000Z' }),
]
const allItems = [...inboxItems, ...sentItems]

function page(rows: EmailSummary[]): EmailPage {
  return {
    items: rows,
    nextCursor: null,
    coverage: { headersComplete: true, bodiesComplete: false, indexedBodies: 0, syncedAfter: null, syncedBefore: null, windowCapped: false, historyReachedEnd: false },
  }
}

async function setup(options: { singlePane?: boolean; startupView?: 'inbox' | 'now'; gestures?: boolean; browse?: boolean } = {}) {
  const client = testClient([account])
  if (options.gestures !== undefined) {
    const { settings } = await client.getSettings()
    await client.updateSettings({ general: { ...settings.general, mouseGestures: options.gestures, mouseGestureBrowse: options.browse } })
  }
  if (options.singlePane) await client.updateSettings({ layout: { readingMode: 'single' } })
  if (options.startupView) {
    const current = await client.getSettings()
    await client.updateSettings({ general: { ...current.settings.general, startupView: options.startupView } })
  }
  client.listFolders.mockResolvedValue([inbox, sent])
  client.listSyncStates.mockResolvedValue([exampleSyncState({ folders: [exampleFolderSyncState(inbox.id), exampleFolderSyncState(sent.id)] })])
  client.listEmails.mockImplementation(async (query) => {
    const source = query.folderId === sent.id || query.folderRole === 'sent' ? sentItems : inboxItems
    return page(source.filter((row) => {
      if (query.fromAddress && row.from.address.toLowerCase() !== query.fromAddress.toLowerCase()) return false
      return true
    }))
  })
  client.getEmail.mockImplementation(async (id): Promise<EmailDetail> => {
    const summary = allItems.find((row) => row.id === id) ?? inboxItems[0]
    return { summary, to: [{ name: null, address: account.emailAddress }], cc: [], replyTo: [], body: { text: `正文 ${summary.id}`, hasHtml: false, truncated: false, remoteImagesBlocked: 0 }, receivedAs: null, bodyFailure: null, attachments: [] }
  })
  render(withTitleBar(<><Workbench client={client} /><Toaster /></>))
  if (options.startupView !== 'now') {
    await screen.findByText('主题 a1')
  }
  return { client }
}

const list = () => screen.getByRole('list', { name: '邮件列表' })
const rowFor = (subject: string) => within(list()).getByRole('button', { name: new RegExp(subject) })

async function openMenu(subject: string) {
  fireEvent.contextMenu(rowFor(subject))
  return screen.findByRole('menu')
}

async function enterContact(subject = '主题 a1') {
  const menu = await openMenu(subject)
  await userEvent.click(within(menu).getByRole('menuitem', { name: '查看此联系人的邮件' }))
  await screen.findByRole('button', { name: '返回收件箱' })
}

afterEach(() => {
  hostState.isMac = false
  hostState.desktop = false
  hostState.os = 'linux'
  vi.restoreAllMocks()
})

describe('workbench mouse and keyboard navigation', () => {
  it('returns to the visible list first in single-pane mode and then leaves the group', async () => {
    await setup({ singlePane: true })
    await enterContact()
    await userEvent.click(rowFor('主题 a1'))
    const heading = await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    const left = (target: HTMLElement) => {
      fireEvent.mouseDown(target, { button: 2, clientX: 150 })
      fireEvent.mouseUp(target, { button: 2, clientX: 50 })
    }
    left(heading)
    await screen.findByRole('button', { name: '返回收件箱' })
    expect(heading).not.toBeInTheDocument()
    left(rowFor('主题 a1'))
    await waitFor(() => expect(rowFor('主题 b1')).toBeInTheDocument())
    expect(screen.queryByRole('button', { name: '返回收件箱' })).toBeNull()
  })

  it('honors the gesture switch and leaves ordinary right clicks alone', async () => {
    await setup({ gestures: false })
    await enterContact()
    const row = rowFor('主题 a1')
    fireEvent.mouseDown(row, { button: 2, clientX: 150 })
    fireEvent.mouseUp(row, { button: 2, clientX: 10 })
    expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()
    fireEvent.contextMenu(row, { button: 2 })
    expect(await screen.findByRole('menu')).toBeInTheDocument()
  })

  it('supports optional vertical gestures independently of horizontal gestures', async () => {
    await setup({ gestures: true, browse: true })
    await userEvent.click(rowFor('主题 a1'))
    const heading = await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    fireEvent.mouseDown(heading, { button: 2, clientY: 50 })
    fireEvent.mouseUp(heading, { button: 2, clientY: 140 })
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })
  })

  it('keeps one trail from an isolated body across the list and goes back on frame release', async () => {
    await setup()
    await enterContact()
    const frame = document.createElement('iframe')
    document.body.append(frame)
    const onContextMenu = vi.fn()
    const stop = registerBodyHeightListener(frame.contentWindow!, {
      onContextMenu,
      gestureRect: () => new DOMRect(400, 100, 300, 200),
    })
    const gesture = (data: Record<string, unknown>) => act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null', source: frame.contentWindow,
        data: { type: 'mailx:body-gesture', ...data },
      }))
    })
    try {
      gesture({ begin: true, startX: 25, startY: 50, x: 25, y: 50 })
      gesture({ startX: 25, startY: 50, x: 10, y: 50 })
      expect(document.querySelector('.mail-gesture polyline')).toHaveAttribute('points', '425,150 410,150')
      // WebView2 can keep delivering the drag to the isolated frame after the
      // pointer crosses its edge. The frame reports a negative local x, which
      // the host maps into the list area.
      gesture({ startX: 25, startY: 50, x: -500, y: 50 })
      gesture({ startX: 25, startY: 50, x: -75, y: 50 })
      expect(document.querySelector('.mail-gesture polyline')).toHaveAttribute('points', '425,150 410,150 325,150')
      expect(document.querySelector('.mail-gesture > div')).toHaveTextContent('← 返回')
      expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()
      // When pointer capture ends, the list's hover can run before the
      // message posted by the frame. It must not discard the pending release.
      fireEvent.mouseMove(rowFor('主题 a1'), { buttons: 0, clientX: 305, clientY: 150 })
      gesture({ end: true, release: true, x: -95, y: 50 })
      expect(document.querySelector('.mail-gesture')).toBeNull()
      await waitFor(() => expect(rowFor('主题 b1')).toBeInTheDocument())
      expect(screen.queryByRole('menu')).toBeNull()
      // The release is consumed once. A late frame menu notification cannot
      // reopen a context menu after the group has changed.
      gesture({ type: 'mailx:body-context-menu', x: -95, y: 50, fromGesture: true })
      expect(onContextMenu).not.toHaveBeenCalled()
      expect(screen.queryByRole('menu')).toBeNull()
    } finally {
      stop()
      frame.remove()
    }
  })

  it('keeps one trail from an isolated body across the list and goes back only on release', async () => {
    await setup()
    await enterContact()
    const row = rowFor('主题 a1')
    const frame = document.createElement('iframe')
    document.body.append(frame)
    const stop = registerBodyHeightListener(frame.contentWindow!, {
      gestureRect: () => new DOMRect(400, 100, 300, 200),
    })
    const trace = (x: number, begin = false) => act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null', source: frame.contentWindow,
        data: { type: 'mailx:body-gesture', begin, startX: 25, startY: 50, x, y: 50 },
      }))
    })
    try {
      trace(25, true)
      trace(10)
      expect(document.querySelector('.mail-gesture polyline')).toHaveAttribute('points', '425,150 410,150')
      fireEvent.mouseMove(row, { buttons: 2, clientX: 350, clientY: 150 })
      expect(document.querySelector('.mail-gesture polyline')).toHaveAttribute('points', '425,150 410,150 350,150')
      expect(document.querySelector('.mail-gesture > div')).toHaveTextContent('← 返回')
      expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()
      expect(fireEvent.mouseUp(row, { button: 2, clientX: 330, clientY: 150 })).toBe(false)
      expect(document.querySelector('.mail-gesture')).toBeNull()
      // The list can be temporarily unmounted as the group closes.
      expect(fireEvent.contextMenu(document.body, { button: 2 })).toBe(false)
      await waitFor(() => expect(rowFor('主题 b1')).toBeInTheDocument())
      expect(screen.queryByRole('menu')).toBeNull()
    } finally {
      stop()
      frame.remove()
    }
  })

  it('cancels a cross-pane swipe without letting Escape leave the group or a late move revive it', async () => {
    await setup()
    await enterContact()
    const row = rowFor('主题 a1')
    const frame = document.createElement('iframe')
    document.body.append(frame)
    const stop = registerBodyHeightListener(frame.contentWindow!, {
      gestureRect: () => new DOMRect(400, 100, 300, 200),
    })
    const message = (data: object) => act(() => {
      window.dispatchEvent(new MessageEvent('message', { origin: 'null', source: frame.contentWindow, data }))
    })
    const start = { type: 'mailx:body-gesture', startX: 2, startY: 50, x: 2, y: 50 }
    try {
      for (const [cancel, escaped] of [
        [() => message({ type: 'mailx:body-key', key: 'Escape' }), true],
        [() => fireEvent.keyDown(row, { key: 'Escape' }), true],
        [() => fireEvent.blur(window), false],
        [() => message({ type: 'mailx:body-gesture', end: true }), false],
      ] as const) {
        message({ ...start, begin: true })
        fireEvent.mouseMove(row, { buttons: 2, clientX: 320, clientY: 150 })
        expect(document.querySelector('.mail-gesture')).toHaveTextContent('← 返回')
        cancel()
        message({ ...start, x: 100 })
        expect(document.querySelector('.mail-gesture')).toBeNull()
        expect(fireEvent.mouseUp(row, { button: 2, clientX: 320, clientY: 150 })).toBe(true)
        if (escaped) expect(fireEvent.contextMenu(row, { button: 2 })).toBe(false)
        expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()
      }
    } finally {
      stop()
      frame.remove()
    }
  })

  it('accepts only a registered body frame and falls back to its menu for small drags', async () => {
    await setup()
    await enterContact()
    const frame = document.createElement('iframe')
    document.body.append(frame)
    const onContextMenu = vi.fn()
    const message = (data: Record<string, unknown>) => act(() => {
      window.dispatchEvent(new MessageEvent('message', {
        origin: 'null', source: frame.contentWindow,
        data,
      }))
    })
    message({ type: 'mailx:body-gesture', begin: true, startX: 25, startY: 30, x: 25, y: 30 })
    message({ type: 'mailx:body-gesture', end: true, release: true, x: -100, y: 30 })
    expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()
    const stop = registerBodyHeightListener(frame.contentWindow!, {
      onContextMenu, gestureRect: () => new DOMRect(400, 100, 300, 200),
    })
    try {
      message({ type: 'mailx:body-gesture', begin: true, startX: 25, startY: 30, x: 25, y: 30 })
      message({ type: 'mailx:body-key', key: 'Escape' })
      message({ type: 'mailx:body-gesture', end: true })
      message({ type: 'mailx:body-context-menu', x: -100, y: 30, fromGesture: true })
      expect(onContextMenu).not.toHaveBeenCalled()
      expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()
      message({ type: 'mailx:body-gesture', begin: true, startX: 25, startY: 30, x: 25, y: 30 })
      message({ type: 'mailx:body-gesture', end: true, release: true, x: 20, y: 30 })
      message({ type: 'mailx:body-context-menu', x: 15, y: 30, fromGesture: true })
      expect(onContextMenu).toHaveBeenCalledTimes(1)
      message({ type: 'mailx:body-gesture', begin: true, startX: 25, startY: 30, x: 25, y: 30 })
      message({ type: 'mailx:body-gesture', end: true, release: true, x: -100, y: 30 })
      message({ type: 'mailx:body-context-menu', x: -100, y: 30, fromGesture: true })
      await waitFor(() => expect(rowFor('主题 b1')).toBeInTheDocument())
      expect(screen.queryByRole('button', { name: '返回收件箱' })).toBeNull()
      expect(onContextMenu).toHaveBeenCalledTimes(1)
    } finally {
      stop()
      frame.remove()
    }
  })

  it('in single-pane mode, mouse Back closes the reader restoring scroll & focus, second Back leaves Contact, and Forward replays both', async () => {
    await setup({ singlePane: true })
    await enterContact()
    const currentList = list()
    const viewport = currentList.closest('[data-slot="scroll-area-viewport"]')!
    viewport.scrollTop = 80
    const row = within(currentList).getByRole('button', { name: /主题 a1/ })
    await userEvent.click(row)
    const heading = await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    expect(currentList.closest('[inert]')).toBeInTheDocument()

    // No forward history yet -> Forward is not claimed.
    expect(fireEvent.mouseUp(heading, { button: 4 })).toBe(true)
    expect(heading).toBeInTheDocument()

    // First Back closes reader, keeps Contact view, restores scroll and focus.
    expect(fireEvent.mouseDown(heading, { button: 3 })).toBe(false)
    expect(fireEvent.mouseUp(heading, { button: 3 })).toBe(false)
    await waitFor(() => expect(row).toHaveFocus())
    expect(viewport.scrollTop).toBe(80)
    expect(screen.getByRole('button', { name: '返回收件箱' })).toBeInTheDocument()

    // Second Back leaves Contact to Inbox.
    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(false)
    await waitFor(() => expect(screen.queryByRole('button', { name: '返回收件箱' })).not.toBeInTheDocument())

    // At history root -> Back is not claimed.
    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(true)

    // Forward re-enters Contact, then re-opens the message.
    expect(fireEvent.mouseUp(document.body, { button: 4 })).toBe(false)
    await screen.findByRole('button', { name: '返回收件箱' })
    expect(fireEvent.mouseUp(document.body, { button: 4 })).toBe(false)
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
  })

  it.each([
    ['linux', true, false],
    ['macos', true, true],
    ['windows', true, false],
    ['linux', false, false],
  ] as const)('in split-pane on os=%s desktop=%s, Back steps through opened emails then closes reader at stack bottom, and Forward restores', async (os, desktop, isMac) => {
    hostState.os = os
    hostState.desktop = desktop
    hostState.isMac = isMac
    await setup()

    await userEvent.click(rowFor('主题 a1'))
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    await userEvent.click(rowFor('主题 b1'))
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })

    // Back #1 returns to a1.
    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(false)
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })

    // Back #2 at bottom closes reader to blank.
    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(false)
    await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: '主题 a1' })).not.toBeInTheDocument())

    // At root with nothing open -> unclaimed.
    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(true)

    // Forward #1 restores a1, Forward #2 restores b1.
    expect(fireEvent.mouseUp(document.body, { button: 4 })).toBe(false)
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    expect(fireEvent.mouseUp(document.body, { button: 4 })).toBe(false)
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })
  })

  it('navigates Back and Forward across folders', async () => {
    await setup()
    const nav = within(screen.getByRole('navigation', { name: '邮箱导航' }))
    await userEvent.click(nav.getByRole('button', { name: '已发送' }))
    await screen.findByText('已发送 s1')

    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(false)
    await screen.findByText('主题 a1')

    expect(fireEvent.mouseUp(document.body, { button: 4 })).toBe(false)
    await screen.findByText('已发送 s1')
  })

  it('avoids ping-pong after Esc closes the reader: Back does not resurrect earlier messages while Forward restores the closed one', async () => {
    await setup()
    await enterContact()
    await userEvent.click(rowFor('主题 a1'))
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    await userEvent.click(rowFor('主题 a2'))
    await screen.findByRole('heading', { level: 2, name: '主题 a2' })

    // Esc closes the reader immediately.
    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: '主题 a2' })).not.toBeInTheDocument())

    // Mouse Back leaves Contact to Inbox rather than reopening a1.
    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(false)
    await waitFor(() => expect(screen.queryByRole('button', { name: '返回收件箱' })).not.toBeInTheDocument())

    // Forward returns to Contact, and second Forward restores a2.
    expect(fireEvent.mouseUp(document.body, { button: 4 })).toBe(false)
    await screen.findByRole('button', { name: '返回收件箱' })
    expect(fireEvent.mouseUp(document.body, { button: 4 })).toBe(false)
    await screen.findByRole('heading', { level: 2, name: '主题 a2' })
  })

  it('blocks mouse Back while a menu, dialog, text input, contenteditable, or IME composition owns the event', async () => {
    await setup()
    await userEvent.click(rowFor('主题 a1'))
    const heading = await screen.findByRole('heading', { level: 2, name: '主题 a1' })

    const menu = await openMenu('主题 a1')
    expect(fireEvent.mouseUp(menu, { button: 3 })).toBe(true)
    expect(heading).toBeInTheDocument()

    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(menu).not.toBeInTheDocument())

    // Open shortcut help dialog via '?' -> Back is blocked while dialog is open.
    await userEvent.keyboard('?')
    const dialog = await screen.findByRole('dialog', { name: '键盘快捷键' })
    expect(fireEvent.mouseUp(dialog, { button: 3 })).toBe(true)
    expect(heading).toBeInTheDocument()

    await userEvent.keyboard('{Escape}')
    await waitFor(() => expect(dialog).not.toBeInTheDocument())

    // Text input, contenteditable, and IME composition block navigation events.
    const input = document.createElement('input')
    const editable = document.createElement('div')
    editable.setAttribute('contenteditable', 'true')
    document.body.append(input, editable)
    try {
      expect(fireEvent.mouseUp(input, { button: 3 })).toBe(true)
      expect(fireEvent.mouseUp(editable, { button: 3 })).toBe(true)
      expect(fireEvent.keyDown(window, { key: 'ArrowLeft', altKey: true, isComposing: true })).toBe(true)
      expect(fireEvent.keyDown(window, { key: 'ArrowLeft', altKey: true, repeat: true })).toBe(true)
      expect(heading).toBeInTheDocument()
    } finally {
      input.remove()
      editable.remove()
    }

    // Once overlays are gone, Back closes the reader.
    expect(fireEvent.mouseUp(heading, { button: 3 })).toBe(false)
    await waitFor(() => expect(heading).not.toBeInTheDocument())
  })

  it('keeps Alt+ArrowLeft/Right and Cmd+[/] working when production installBrowserDefaultGuards is active', async () => {
    const removeGuards = installBrowserDefaultGuards(window)
    try {
      hostState.isMac = false
      hostState.desktop = true
      await setup()
      await userEvent.click(rowFor('主题 a1'))
      await screen.findByRole('heading', { level: 2, name: '主题 a1' })
      await userEvent.click(rowFor('主题 b1'))
      await screen.findByRole('heading', { level: 2, name: '主题 b1' })

      fireEvent.keyDown(window, { key: 'ArrowLeft', code: 'ArrowLeft', altKey: true })
      await screen.findByRole('heading', { level: 2, name: '主题 a1' })
      fireEvent.keyDown(window, { key: 'ArrowRight', code: 'ArrowRight', altKey: true })
      await screen.findByRole('heading', { level: 2, name: '主题 b1' })

      hostState.isMac = true
      fireEvent.keyDown(window, { key: '[', code: 'BracketLeft', metaKey: true })
      await screen.findByRole('heading', { level: 2, name: '主题 a1' })
      fireEvent.keyDown(window, { key: ']', code: 'BracketRight', metaKey: true })
      await screen.findByRole('heading', { level: 2, name: '主题 b1' })
    } finally {
      removeGuards()
    }
  })

  it('prevents trailing auxclick on Web right after mouseup consumes the final Back entry', async () => {
    hostState.desktop = false
    await setup()
    await userEvent.click(rowFor('主题 a1'))
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })

    expect(fireEvent.mouseDown(document.body, { button: 3 })).toBe(false)
    expect(fireEvent.mouseUp(document.body, { button: 3 })).toBe(false)
    // Trailing auxclick from the same side-button click is still prevented even though stack is now empty.
    const auxAfterNav = new MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 3 })
    window.dispatchEvent(auxAfterNav)
    expect(auxAfterNav.defaultPrevented).toBe(true)

    await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: '主题 a1' })).not.toBeInTheDocument())

    // Subsequent Back click at root is NOT prevented on Web so browser navigation remains available.
    const auxAtRoot = new MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 3 })
    window.dispatchEvent(auxAtRoot)
    expect(auxAtRoot.defaultPrevented).toBe(false)
  })

  it('supports BrowserBack/Forward, Alt+ArrowLeft/Right on Windows/Linux, and Cmd+[/] on macOS', async () => {
    hostState.isMac = false
    await setup()
    await userEvent.click(rowFor('主题 a1'))
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    await userEvent.click(rowFor('主题 b1'))
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })

    // Alt+ArrowLeft goes back on non-Mac.
    fireEvent.keyDown(window, { key: 'ArrowLeft', altKey: true })
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    // Alt+ArrowRight goes forward on non-Mac.
    fireEvent.keyDown(window, { key: 'ArrowRight', altKey: true })
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })

    // BrowserBack / BrowserForward work universally.
    fireEvent.keyDown(window, { key: 'BrowserBack' })
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    fireEvent.keyDown(window, { key: 'BrowserForward' })
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })

    // Switch to macOS: Alt+ArrowLeft does NOT navigate (word jump), Cmd+[ / Cmd+] do.
    hostState.isMac = true
    expect(fireEvent.keyDown(window, { key: 'ArrowLeft', altKey: true })).toBe(true)
    expect(screen.getByRole('heading', { level: 2, name: '主题 b1' })).toBeInTheDocument()

    fireEvent.keyDown(window, { key: '[', metaKey: true })
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    fireEvent.keyDown(window, { key: ']', metaKey: true })
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })
  })

  it('handles mailx:body-navigate and mailx:body-key from a registered body iframe and ignores unregistered sources', async () => {
    const { client } = await setup()
    await userEvent.click(rowFor('主题 a1'))
    await screen.findByRole('heading', { level: 2, name: '主题 a1' })
    await userEvent.click(rowFor('主题 b1'))
    await screen.findByRole('heading', { level: 2, name: '主题 b1' })

    const trustedFrame = document.createElement('iframe')
    const untrustedFrame = document.createElement('iframe')
    document.body.appendChild(trustedFrame)
    document.body.appendChild(untrustedFrame)
    const stop = registerBodyHeightListener(trustedFrame.contentWindow!, {})
    try {
      // Unregistered iframe is ignored.
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: untrustedFrame.contentWindow,
          data: { type: 'mailx:body-navigate', direction: 'back' },
        }))
      })
      expect(screen.getByRole('heading', { level: 2, name: '主题 b1' })).toBeInTheDocument()

      // Registered iframe navigates back and forward.
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: trustedFrame.contentWindow,
          data: { type: 'mailx:body-navigate', direction: 'back' },
        }))
      })
      await screen.findByRole('heading', { level: 2, name: '主题 a1' })

      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: trustedFrame.contentWindow,
          data: { type: 'mailx:body-navigate', direction: 'forward' },
        }))
      })
      await screen.findByRole('heading', { level: 2, name: '主题 b1' })

      // Crafted body-key messages with forbidden modifier combos are rejected at the postMessage boundary.
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: trustedFrame.contentWindow,
          data: { type: 'mailx:body-key', key: 's', shiftKey: false, altKey: false, metaKey: false, ctrlKey: true },
        }))
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: trustedFrame.contentWindow,
          data: { type: 'mailx:body-key', key: 'Escape', shiftKey: true, altKey: false, metaKey: false, ctrlKey: false },
        }))
      })
      expect(client.setFlag).not.toHaveBeenCalled()
      expect(screen.getByRole('heading', { level: 2, name: '主题 b1' })).toBeInTheDocument()

      // When a body context menu is open ([role="menu"]), body Escape and body Back dismiss the menu without closing/navigating.
      const onDismissMenu = vi.fn()
      const stopExtra = registerBodyHeightListener(untrustedFrame.contentWindow!, { onDismissMenu })
      const fakeMenu = document.createElement('div')
      fakeMenu.setAttribute('role', 'menu')
      document.body.appendChild(fakeMenu)
      try {
        act(() => {
          window.dispatchEvent(new MessageEvent('message', {
            origin: 'null',
            source: trustedFrame.contentWindow,
            data: { type: 'mailx:body-key', key: 'Escape', shiftKey: false, altKey: false, metaKey: false, ctrlKey: false },
          }))
          window.dispatchEvent(new MessageEvent('message', {
            origin: 'null',
            source: trustedFrame.contentWindow,
            data: { type: 'mailx:body-navigate', direction: 'back' },
          }))
        })
        expect(onDismissMenu).toHaveBeenCalledTimes(2)
        expect(screen.getByRole('heading', { level: 2, name: '主题 b1' })).toBeInTheDocument()
      } finally {
        fakeMenu.remove()
        stopExtra()
      }

      // Registered iframe forwards single-key shortcut 's' (star) and Escape (closes reader).
      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: trustedFrame.contentWindow,
          data: { type: 'mailx:body-key', key: 's', shiftKey: false, altKey: false, metaKey: false, ctrlKey: false },
        }))
      })
      await waitFor(() => expect(client.setFlag).toHaveBeenCalledWith('b1', 'starred', true))

      act(() => {
        window.dispatchEvent(new MessageEvent('message', {
          origin: 'null',
          source: trustedFrame.contentWindow,
          data: { type: 'mailx:body-key', key: 'Escape', shiftKey: false, altKey: false, metaKey: false, ctrlKey: false },
        }))
      })
      await waitFor(() => expect(screen.queryByRole('heading', { level: 2, name: '主题 b1' })).not.toBeInTheDocument())
    } finally {
      stop()
      trustedFrame.remove()
      untrustedFrame.remove()
    }
  })
})

describe('NavigationHistoryController unit invariants', () => {
  const snap = (overrides: Partial<NavigationSnapshot> = {}): NavigationSnapshot => ({
    mailbox: { kind: 'unified', role: 'inbox' },
    categoryView: null,
    contact: null,
    opened: null,
    thread: null,
    draftChoice: null,
    outboxChoice: null,
    listScrollTop: 0,
    ...overrides,
  })

  it('bounds history to MAX_NAVIGATION_HISTORY and distinguishes archived local vs server', () => {
    expect(sameMailbox({ kind: 'archived', accountId: 'a1' }, { kind: 'archived', accountId: 'a1', source: undefined })).toBe(true)
    expect(sameMailbox({ kind: 'archived', accountId: 'a1' }, { kind: 'archived', accountId: 'a1', source: 'server' })).toBe(false)

    const ctrl = createNavigationHistoryController()
    for (let i = 0; i < MAX_NAVIGATION_HISTORY + 10; i++) {
      ctrl.commit(snap({ opened: { id: `m${i}`, accountId: 'a1', source: null } }))
    }
    expect(ctrl.back.length).toBe(MAX_NAVIGATION_HISTORY)
  })

  it('keeps canNavigate and step aligned after pruneEmail, pruneAccount, and previousSuppressed', () => {
    const ctrl = createNavigationHistoryController()
    const m1 = snap({ opened: { id: 'm1', accountId: 'a1', source: null } })
    const m2 = snap({ opened: { id: 'm2', accountId: 'a1', source: null } })
    const m3 = snap({ opened: { id: 'm3', accountId: 'a2', source: null } })
    ctrl.commit(m1)
    ctrl.commit(m2)
    // Go back to m1 (forward = [m2]), then delete m1 and advance to m2.
    expect(ctrl.step('back', m2, { readerActive: true, inSubView: false })?.kind).toBe('snapshot')
    ctrl.commit(m1)
    ctrl.pruneEmail('m1')
    ctrl.commit(m2)
    // Forward must not point at m2 (already current).
    expect(ctrl.canNavigate('forward', { readerActive: true, inSubView: false })).toBe(false)

    // Pruning account a2 drops m3 from back/forward and avoids dead steps.
    ctrl.commit(m3)
    ctrl.commit(m2)
    ctrl.pruneAccount('a2')
    expect(ctrl.canNavigate('back', { readerActive: false, inSubView: false })).toBe(false)
  })
})
