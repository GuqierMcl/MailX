import { describe, expect, it } from 'vitest'
import {
  DEFAULT_RESOLVED_SIDEBAR_LAYOUT,
  DEFAULT_SIDEBAR_SECTIONS,
  canMoveSidebarItemByOffset,
  findSidebarItemZone,
  isDefaultSidebarLayout,
  isSidebarSectionCollapsed,
  mailboxToSidebarItemId,
  moveSidebarItemByOffset,
  moveSidebarItemToZone,
  moveSidebarSection,
  normalizeSidebarSettings,
  resolveSidebarLayout,
  resolveSidebarSections,
  setHideTagsSection,
  setPinnedOrder,
  setSidebarArchivedPlacement,
  setSidebarSectionCollapsed,
  toSidebarSettings,
  togglePinnedTag,
} from './sidebar-layout'

describe('sidebar-layout', () => {
  it('resolves default placement with Now and Inbox in header and Contacts at the end of main', () => {
    const resolved = resolveSidebarLayout(undefined)
    expect(resolved).toEqual(DEFAULT_RESOLVED_SIDEBAR_LAYOUT)
    expect(resolved.header).toEqual(['now', 'inbox'])
    expect(resolved.main).toEqual(['unread', 'starred', 'drafts', 'sent', 'contacts'])
    expect(resolved.more).toEqual(['archived', 'junk', 'trash'])
    expect(resolved.hidden).toEqual([])
    expect(isDefaultSidebarLayout(resolved)).toBe(true)
  })

  it('keeps an explicitly emptied header empty while assigning unseen items to their defaults', () => {
    const resolved = resolveSidebarLayout({
      header: [],
      main: ['inbox', 'unread', 'starred', 'drafts', 'sent', 'contacts'],
      more: ['archived', 'trash'],
      hidden: ['now'],
    })
    expect(resolved.header).toEqual([])
    expect(resolved.main[0]).toBe('inbox')
    // Unseen `junk` lands in its default zone (`more`).
    expect(resolved.more).toEqual(['archived', 'trash', 'junk'])
    expect(resolved.hidden).toEqual(['now'])
  })

  it('prevents inbox from entering more or hidden and preserves unknown future ids', () => {
    const normalized = normalizeSidebarSettings({
      header: ['now', 'futureEntry', 'Bad'],
      main: ['unread', 'now'],
      more: ['inbox', 'junk'],
      hidden: ['inbox', 'contacts'],
    })
    expect(normalized).toEqual({
      header: ['now', 'futureEntry'],
      main: ['unread'],
      more: ['junk'],
      hidden: ['contacts'],
    })

    const resolved = resolveSidebarLayout(normalized)
    expect(resolved.header).toEqual(['now', 'inbox'])
    expect(resolved.more).not.toContain('inbox')
    expect(resolved.hidden).not.toContain('inbox')

    const persisted = toSidebarSettings(resolved, normalized)
    expect(persisted.header).toContain('futureEntry')
  })

  it('serializes back to empty arrays when restored to defaults without unknown ids', () => {
    const resolved = resolveSidebarLayout(undefined)
    expect(toSidebarSettings(resolved)).toEqual({
      header: [],
      main: [],
      more: [],
      hidden: [],
    })
  })

  it('moves items across zones and enforces inbox zone boundaries', () => {
    let layout = resolveSidebarLayout(undefined)
    layout = moveSidebarItemToZone(layout, 'junk', 'main', 0)
    expect(findSidebarItemZone(layout, 'junk')).toBe('main')
    expect(layout.main[0]).toBe('junk')
    expect(layout.more).toEqual(['archived', 'trash'])

    // Inbox cannot move to more or hidden.
    expect(moveSidebarItemToZone(layout, 'inbox', 'more')).toBe(layout)
    expect(moveSidebarItemToZone(layout, 'inbox', 'hidden')).toBe(layout)

    // Inbox can move between header and main.
    layout = moveSidebarItemToZone(layout, 'inbox', 'main', 0)
    expect(findSidebarItemZone(layout, 'inbox')).toBe('main')
  })

  it('steps items up and down across zone boundaries while respecting inbox limits', () => {
    const initial = resolveSidebarLayout(undefined)
    // `now` is first in header -> cannot move up, can move down.
    expect(canMoveSidebarItemByOffset(initial, 'now', -1)).toBe(false)
    expect(canMoveSidebarItemByOffset(initial, 'now', 1)).toBe(true)

    // `inbox` at the bottom of header moves down into the top of main.
    const movedInbox = moveSidebarItemByOffset(initial, 'inbox', 1)
    expect(movedInbox.header).toEqual(['now'])
    expect(movedInbox.main[0]).toBe('inbox')

    // Put `inbox` at the bottom of main -> cannot move down into more.
    const inboxAtBottomOfMain = moveSidebarItemToZone(initial, 'inbox', 'main')
    expect(canMoveSidebarItemByOffset(inboxAtBottomOfMain, 'inbox', 1)).toBe(false)
    expect(canMoveSidebarItemByOffset(inboxAtBottomOfMain, 'inbox', -1)).toBe(true)

    // `trash` at bottom of more steps into hidden.
    const movedTrash = moveSidebarItemByOffset(initial, 'trash', 1)
    expect(movedTrash.hidden).toEqual(['trash'])
    expect(canMoveSidebarItemByOffset(movedTrash, 'trash', 1)).toBe(false)

    // `unread` at top of main steps up to end of header.
    const movedUnread = moveSidebarItemByOffset(initial, 'unread', -1)
    expect(movedUnread.header).toEqual(['now', 'inbox', 'unread'])
  })

  it('maps mailbox variants to their top-level sidebar ids', () => {
    expect(mailboxToSidebarItemId({ kind: 'now' })).toBe('now')
    expect(mailboxToSidebarItemId({ kind: 'contacts' })).toBe('contacts')
    expect(mailboxToSidebarItemId({ kind: 'unified', role: 'inbox' })).toBe('inbox')
    expect(mailboxToSidebarItemId({ kind: 'unified', role: 'junk' })).toBe('junk')
    expect(mailboxToSidebarItemId({ kind: 'archived', accountId: null })).toBe('archived')
    expect(mailboxToSidebarItemId({ kind: 'outbox' })).toBeNull()
    expect(mailboxToSidebarItemId({ kind: 'blocked' })).toBeNull()
    expect(mailboxToSidebarItemId({ kind: 'tag', tagId: 't1' })).toBeNull()
  })

  it('resolves, reorders, collapses lower sections, hides tags, and manages pinned tags/order', () => {
    expect(resolveSidebarSections(undefined)).toEqual(DEFAULT_SIDEBAR_SECTIONS)

    let settings = moveSidebarSection(undefined, 'tags', -1)
    expect(resolveSidebarSections(settings)).toEqual(['tags', 'pinned', 'mailboxes', 'localFolders'])

    settings = setSidebarSectionCollapsed(settings, 'tags', true)
    expect(isSidebarSectionCollapsed(settings, 'tags')).toBe(true)
    expect(isSidebarSectionCollapsed(settings, 'mailboxes')).toBe(false)

    settings = setHideTagsSection(settings, true)
    expect(settings.hideTagsSection).toBe(true)

    const tagId = '00000000-0000-4000-8000-0000000000aa'
    settings = togglePinnedTag(settings, tagId)
    expect(settings.pinnedTagIds).toEqual([tagId])
    expect(settings.pinnedOrder).toEqual([`tag:${tagId}`])

    settings = setPinnedOrder(settings, ['folder:f1', `tag:${tagId}`])
    expect(settings.pinnedOrder).toEqual(['folder:f1', `tag:${tagId}`])

    // Profile-scoped reorder preserves pinned items from accounts outside the active profile.
    const multiProfile = setPinnedOrder(
      { ...settings, pinnedOrder: ['folder:f-other-profile', 'folder:f1', `tag:${tagId}`] },
      [`tag:${tagId}`, 'folder:f1'],
      [tagId],
      new Set(['folder:f1', `tag:${tagId}`]),
    )
    expect(multiProfile.pinnedOrder).toEqual(['folder:f-other-profile', `tag:${tagId}`, 'folder:f1'])

    settings = togglePinnedTag(settings, tagId)
    expect(settings.pinnedTagIds).toBeUndefined()
    expect(settings.pinnedOrder).toEqual(['folder:f1'])
  })

  it('normalizes, updates, preserves, and clears per-account archivedPlacement in SidebarSettings', () => {
    const normalized = normalizeSidebarSettings({
      archivedPlacement: {
        ' acc-b ': ' f-sent ',
        'acc-a': '__start__',
        '': 'f-1',
        'acc-empty': '   ',
        'acc-ctrl': 'f\n1',
      },
    })
    expect(normalized.archivedPlacement).toEqual({
      'acc-a': '__start__',
      'acc-b': 'f-sent',
    })

    // toSidebarSettings preserves archivedPlacement when editing top-level sidebar layout.
    const preserved = toSidebarSettings(resolveSidebarLayout(normalized), normalized)
    expect(preserved.archivedPlacement).toEqual({
      'acc-a': '__start__',
      'acc-b': 'f-sent',
    })

    const updated = setSidebarArchivedPlacement(preserved, 'acc-a', 'f-drafts')
    expect(updated.archivedPlacement).toEqual({
      'acc-a': 'f-drafts',
      'acc-b': 'f-sent',
    })

    const clearedOne = setSidebarArchivedPlacement(updated, 'acc-b', undefined)
    expect(clearedOne.archivedPlacement).toEqual({ 'acc-a': 'f-drafts' })

    const clearedAll = setSidebarArchivedPlacement(clearedOne, 'acc-a', undefined)
    expect(clearedAll.archivedPlacement).toBeUndefined()
  })
})
