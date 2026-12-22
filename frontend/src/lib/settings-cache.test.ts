import { describe, expect, it } from 'vitest'
import { testClient } from '@/features/accounts/test-fixtures'
import { createQueryClient, settingsKeys } from './query-client'
import { acceptSettingsSnapshot, beginSettingsEdit, committedSettings, finishSettingsEdit, latestSettingsSnapshot, resetSettingsCache, settingsSession } from './settings-cache'
import type { SettingsSnapshot } from '@/generated/accounts'

describe('settings snapshots and pending edits', () => {
  it('rejects a late response after a newer language was committed', async () => {
    const cache = createQueryClient()
    const old = await testClient().getSettings()
    const latest: SettingsSnapshot = { ...old, revision: 2, effectiveLocale: 'en', settings: { ...old.settings, general: { language: 'en', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: false, showMenuBarUnreadCount: false, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } } }
    acceptSettingsSnapshot(cache, latest, settingsSession(cache))
    acceptSettingsSnapshot(cache, old, settingsSession(cache))
    expect(cache.getQueryData(settingsKeys.all)).toEqual(latest)
  })

  it('rolls back only the failed edit while retaining a newer language and another pending edit', async () => {
    const cache = createQueryClient()
    const initial = await testClient().getSettings()
    acceptSettingsSnapshot(cache, initial, settingsSession(cache))
    const appearance = beginSettingsEdit(cache, 'appearance', { theme: 'dark' })
    const layout = beginSettingsEdit(cache, 'layout', { navWidth: 300 })
    acceptSettingsSnapshot(cache, { ...initial, revision: 2, effectiveLocale: 'en', settings: { ...initial.settings, general: { language: 'en', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: false, showMenuBarUnreadCount: false, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } } }, settingsSession(cache))
    finishSettingsEdit(cache, appearance)
    const result = cache.getQueryData<SettingsSnapshot>(settingsKeys.all)!
    expect(result.settings.general.language).toBe('en')
    expect(result.settings.appearance.theme).toBe(initial.settings.appearance.theme)
    expect(result.settings.layout.navWidth).toBe(300)
    finishSettingsEdit(cache, layout)
    expect(cache.getQueryData<SettingsSnapshot>(settingsKeys.all)!.settings.layout.navWidth).toBe(initial.settings.layout.navWidth)
  })

  it('keeps queued UI edits out of the base used for saving another change', async () => {
    const cache = createQueryClient()
    const initial = await testClient().getSettings()
    acceptSettingsSnapshot(cache, initial, settingsSession(cache))
    beginSettingsEdit(cache, 'appearance', { accentColor: '#2563eb' })
    beginSettingsEdit(cache, 'appearance', { interfaceFont: 'Pending font' })
    expect(committedSettings(cache)?.appearance).toEqual(initial.settings.appearance)
    expect(cache.getQueryData<SettingsSnapshot>(settingsKeys.all)!.settings.appearance.interfaceFont).toBe('Pending font')
  })

  it('rechecks a snapshot at the final query write when an event arrives in the intervening microtask', async () => {
    const cache = createQueryClient()
    const old = await testClient().getSettings()
    const latest: SettingsSnapshot = { ...old, revision: 2, effectiveLocale: 'en', settings: { ...old.settings, general: { language: 'en', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: false, showMenuBarUnreadCount: false, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'inbox', downloadDirectory: null, askDownloadLocation: true } } }
    await cache.fetchQuery({
      queryKey: settingsKeys.all,
      queryFn: async () => {
        const result = acceptSettingsSnapshot(cache, old, settingsSession(cache))
        queueMicrotask(() => acceptSettingsSnapshot(cache, latest, settingsSession(cache)))
        return result
      },
      structuralSharing: (_previous, incoming) => latestSettingsSnapshot(cache) ?? incoming,
    })
    expect(cache.getQueryData<SettingsSnapshot>(settingsKeys.all)?.effectiveLocale).toBe('en')
  })
})

describe('settings session reset', () => {
  it('drops a snapshot that resolves after the session was reset', async () => {
    const cache = createQueryClient()
    const session = settingsSession(cache)
    const stale = await testClient().getSettings()
    acceptSettingsSnapshot(cache, stale, session)
    expect(cache.getQueryData(settingsKeys.all)).toEqual(stale)

    cache.clear()
    resetSettingsCache(cache)
    // The read that left before the logout settles only now.
    acceptSettingsSnapshot(cache, { ...stale, revision: 9 }, session)

    expect(cache.getQueryData(settingsKeys.all)).toBeUndefined()
    expect(latestSettingsSnapshot(cache)).toBeUndefined()
  })

  it('does not let a save from the previous session restore the snapshot or its pending edit', async () => {
    const cache = createQueryClient()
    const initial = await testClient().getSettings()
    acceptSettingsSnapshot(cache, initial, settingsSession(cache))
    const edit = beginSettingsEdit(cache, 'appearance', { theme: 'dark' })

    cache.clear()
    resetSettingsCache(cache)
    const saved: SettingsSnapshot = { ...initial, revision: 9, settings: { ...initial.settings, appearance: { ...initial.settings.appearance, theme: 'dark' } } }
    finishSettingsEdit(cache, edit, saved)

    expect(cache.getQueryData(settingsKeys.all)).toBeUndefined()
    expect(committedSettings(cache)).toBeUndefined()
  })

  it('lands an ordinary save made in the new session', async () => {
    const cache = createQueryClient()
    const previous = await testClient().getSettings()
    acceptSettingsSnapshot(cache, previous, settingsSession(cache))
    cache.clear()
    resetSettingsCache(cache)

    const loaded: SettingsSnapshot = { ...previous, revision: 1, effectiveLocale: 'en', settings: { ...previous.settings, general: { ...previous.settings.general, language: 'en' } } }
    acceptSettingsSnapshot(cache, loaded, settingsSession(cache))
    expect(cache.getQueryData(settingsKeys.all)).toEqual(loaded)

    const edit = beginSettingsEdit(cache, 'appearance', { theme: 'dark' })
    expect(cache.getQueryData<SettingsSnapshot>(settingsKeys.all)!.settings.appearance.theme).toBe('dark')
    const saved: SettingsSnapshot = { ...loaded, revision: 2, settings: { ...loaded.settings, appearance: { ...loaded.settings.appearance, theme: 'dark' } } }
    finishSettingsEdit(cache, edit, saved)
    expect(cache.getQueryData(settingsKeys.all)).toEqual(saved)
  })

  it('prefers the new session snapshot when a late result is offered to the final query write', async () => {
    const cache = createQueryClient()
    const previous = await testClient().getSettings()
    const staleSession = settingsSession(cache)
    acceptSettingsSnapshot(cache, previous, staleSession)
    cache.clear()
    resetSettingsCache(cache)

    const current: SettingsSnapshot = { ...previous, revision: 1, effectiveLocale: 'en', settings: { ...previous.settings, general: { ...previous.settings.general, language: 'en' } } }
    acceptSettingsSnapshot(cache, current, settingsSession(cache))
    const kept = acceptSettingsSnapshot(cache, { ...previous, revision: 4 }, staleSession)

    expect(kept).toEqual(current)
    expect(latestSettingsSnapshot(cache)).toEqual(current)
  })

  it('moves the session number on reset', () => {
    const cache = createQueryClient()
    const before = settingsSession(cache)
    resetSettingsCache(cache)
    expect(settingsSession(cache)).not.toBe(before)
  })
})
