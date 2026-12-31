import { DEFAULT_MAIL_SETTINGS } from '@/features/mail/mail-defaults'
import { useCallback, useEffect, useRef } from 'react'
import { useDebouncedCallback } from '@tanstack/react-pacer'
import { useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import type { AppSettings, AssistantSettings, EmailSummarySettings, LayoutSettings, NetworkSettings, SecuritySettings, SettingsPatch, SettingsSnapshot, TranslationSettings } from '@/generated/accounts'
import { DEFAULT_BADGE, DEFAULT_NOTIFICATIONS } from '@/features/notifications/defaults'
import { DEFAULT_NOW } from '@/features/now/modules/defaults'
import { DEFAULT_AMBIENT_SCENE_ID } from '@/features/now/ambient/registry'
import { writeNowAmbient, writeNowAmbientScene } from '@/features/now/ambient/preference'
import { DEFAULT_LAYOUT } from '@/features/shell/layout-defaults'
import { DEFAULT_APPEARANCE, applyAppearance, cacheAppearance, clearLegacyTheme, legacyTheme } from '@/lib/appearance'
import { consumePreauthTheme } from '@/features/web-auth/preauth-preferences'
import { transport } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { settingsKeys } from '@/lib/query-client'
import { acceptSettingsSnapshot, beginSettingsEdit, committedSettings, finishSettingsEdit, latestSettingsSnapshot, settingsNeedBaseline, settingsSession } from '@/lib/settings-cache'
import type { SettingsEdit } from '@/lib/settings-cache'
import { ensureSettingsWatch, retainSettingsWatch } from '@/i18n/settings-watch'
import { registerPendingLayoutSave } from './pending-layout-saves'

function settingsQuery(client: MailxClient, queryClient: QueryClient) {
  return {
    queryKey: settingsKeys.all,
    queryFn: async () => {
      const session = settingsSession(queryClient)
      await ensureSettingsWatch(client, queryClient)
      return acceptSettingsSnapshot(queryClient, await client.getSettings(), session)
    },
    structuralSharing: (_previous: unknown, incoming: unknown) => latestSettingsSnapshot(queryClient) ?? incoming,
  }
}

export function useSettings(client: MailxClient) {
  const queryClient = useQueryClient()
  useEffect(() => retainSettingsWatch(client, queryClient), [client, queryClient])
  return useQuery({ ...settingsQuery(client, queryClient), staleTime: Infinity })
}

// Share the reconnect read. If a second reconnect replaces it, wait for that
// epoch instead. A failed read must never turn a partial edit into defaults.
async function waitForSettingsBaseline(client: MailxClient, queryClient: QueryClient) {
  while (settingsNeedBaseline(queryClient)) {
    const epoch = settingsSession(queryClient)
    try {
      await queryClient.fetchQuery({ ...settingsQuery(client, queryClient), staleTime: 0 })
    } catch (error) {
      if (epoch === settingsSession(queryClient)) throw error
    }
  }
}

/** Canonical snapshots and pending edits stay separate, including across host events. */
function useSettingsSection<K extends keyof AppSettings>(client: MailxClient, section: K, defaults: AppSettings[K], optimistic = true) {
  const queryClient = useQueryClient()
  // The context is always a `SettingsEdit` that quotes the session the write belongs to.
  return useMutation<SettingsSnapshot, unknown, Partial<AppSettings[K]>, SettingsEdit>({
    scope: { id: `settings-${section}` },
    mutationFn: async (change: Partial<AppSettings[K]>) => {
      // Layout is shared by account ordering and independent width writers in
      // multiple windows. Let the core merge only the fields actually edited.
      if (section === 'layout') return client.updateSettings({ layout: change as Partial<LayoutSettings> })
      if (section === 'profiles') return client.updateSettings({ profiles: change as SettingsPatch['profiles'] })
      if (settingsNeedBaseline(queryClient)) await waitForSettingsBaseline(client, queryClient)
      const current = committedSettings(queryClient)?.[section]
      return client.updateSettings({ [section]: { ...defaults, ...current, ...change } } as SettingsPatch)
    },
    onMutate: async (change): Promise<SettingsEdit> => {
      if (!settingsNeedBaseline(queryClient)) await queryClient.cancelQueries({ queryKey: settingsKeys.all })
      return beginSettingsEdit(queryClient, section, optimistic ? change : undefined)
    },
    onSuccess: (snapshot, _change, edit) => finishSettingsEdit(queryClient, edit, snapshot, () => client.getSettings()),
    onError: (_error, _change, edit) => edit && finishSettingsEdit(queryClient, edit),
  })
}

export const useUpdateAppearance = (client: MailxClient) => useSettingsSection(client, 'appearance', DEFAULT_APPEARANCE)
export const DEFAULT_SECURITY: SecuritySettings = {
  remoteImages: 'ask',
  senderAvatars: true,
  trustedImageSenders: [],
  trustedImageDomains: [],
}
export const useUpdateSecurity = (client: MailxClient) => useSettingsSection(client, 'security', DEFAULT_SECURITY)
export const useUpdateSecurityImmediate = (client: MailxClient) => useSettingsSection(client, 'security', DEFAULT_SECURITY, false)
export const useUpdateProfiles = (client: MailxClient) => useSettingsSection(client, 'profiles', { profiles: [], activeProfileId: null, shortcutSlots: [] }, false)
export const useUpdateLayout = (client: MailxClient) => useSettingsSection(client, 'layout', DEFAULT_LAYOUT)
export const useUpdateNotifications = (client: MailxClient) => useSettingsSection(client, 'notifications', DEFAULT_NOTIFICATIONS)
export const useUpdateBadge = (client: MailxClient) => useSettingsSection(client, 'badge', DEFAULT_BADGE)
export const useUpdateNow = (client: MailxClient) => useSettingsSection(client, 'now', DEFAULT_NOW)
export const useUpdateCompose = (client: MailxClient) => useSettingsSection(client, 'compose', { defaultAccountId: '', undoSendSeconds: 0, openMode: 'window', autoSaveContacts: false, autoSaveContactsPromptDismissed: false, collapseHeader: true, signatureDivider: true, showCcByDefault: false })

/**
 * The composer and composer windows may only change the auto-save-contacts
 * preference fields, through their own narrow command (sending.md section 17.7).
 */
export function useUpdateContactAutoSave(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation<SettingsSnapshot, unknown, { autoSaveContacts?: boolean; autoSaveContactsPromptDismissed?: boolean }, SettingsEdit>({
    scope: { id: 'settings-compose' },
    mutationFn: (options) => client.setContactAutoSavePreference(options),
    onMutate: async (change): Promise<SettingsEdit> => {
      if (!settingsNeedBaseline(queryClient)) await queryClient.cancelQueries({ queryKey: settingsKeys.all })
      const composeChange: Partial<AppSettings['compose']> = {}
      if (change.autoSaveContacts !== undefined) composeChange.autoSaveContacts = change.autoSaveContacts
      if (change.autoSaveContactsPromptDismissed !== undefined) composeChange.autoSaveContactsPromptDismissed = change.autoSaveContactsPromptDismissed
      return beginSettingsEdit(queryClient, 'compose', composeChange)
    },
    onSuccess: (snapshot, _change, edit) => finishSettingsEdit(queryClient, edit, snapshot, () => client.getSettings()),
    onError: (_error, _change, edit) => edit && finishSettingsEdit(queryClient, edit),
  })
}
export const DEFAULT_TRANSLATION: TranslationSettings = {
  provider: 'microsoftFree', microsoftRegion: '', route: { kind: 'inherit' }, targetLanguage: 'auto', suggest: true,
  neverSuggest: [], alwaysTranslate: [], includeQuotes: false, comparisonLayout: 'inline', comparisonStyle: 'quote', consentedProvider: null, consentedAi: null,
}
export const useUpdateTranslation = (client: MailxClient) => useSettingsSection(client, 'translation', DEFAULT_TRANSLATION)
export const DEFAULT_NETWORK: NetworkSettings = { route: { kind: 'system' } }
export const useUpdateNetwork = (client: MailxClient) => useSettingsSection(client, 'network', DEFAULT_NETWORK, false)
export const DEFAULT_EMAIL_SUMMARY: EmailSummarySettings = { auto: false, senders: [], style: 'brief', language: { mode: 'interface' }, collapsed: false }
export const DEFAULT_ACTION_ITEMS = { autoExtract: false, promptDismissed: false }
export const DEFAULT_ASSISTANT: AssistantSettings = {
  enabled: true, model: null, consented: null, excludedAccounts: [], organize: 'direct', aiDrafts: 'direct', send: 'confirm', instructions: '', saveHistory: true, readHtml: false,
  summary: DEFAULT_EMAIL_SUMMARY,
  actionItems: DEFAULT_ACTION_ITEMS,
}
/** The core ignores `consented` in a write; consent changes only through the assistant's own commands. */
export const useUpdateAssistant = (client: MailxClient) => useSettingsSection(client, 'assistant', DEFAULT_ASSISTANT)
export const useUpdateMailSettings = (client: MailxClient) => useSettingsSection(client, 'mail', DEFAULT_MAIL_SETTINGS, false)
export const useUpdateGeneral = (client: MailxClient) => useSettingsSection(client, 'general', { language: 'system', autoUpdate: true, updateSource: 'github', closeBehavior: 'ask', releaseUiInBackground: false, showMenuBarIcon: true, showMenuBarUnreadCount: true, hideDockInBackground: false, silentStart: false, singleKeyShortcuts: true, startupView: 'now', downloadDirectory: null, askDownloadLocation: true }, false)

export function usePickDownloadDirectory(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation({
    scope: { id: 'settings-general' },
    mutationFn: () => client.pickDownloadDirectory(),
    onMutate: () => settingsSession(queryClient),
    onSuccess: (snapshot, _input, session) => {
      if (snapshot) acceptSettingsSnapshot(queryClient, snapshot, session)
    },
  })
}

export function useClearDownloadDirectory(client: MailxClient) {
  const queryClient = useQueryClient()
  return useMutation({
    scope: { id: 'settings-general' },
    mutationFn: () => client.clearDownloadDirectory(),
    onMutate: () => settingsSession(queryClient),
    onSuccess: (snapshot, _input, session) => {
      acceptSettingsSnapshot(queryClient, snapshot, session)
    },
  })
}

/** How long layout changes wait for a quieter moment before being written. */
export const LAYOUT_SAVE_DELAY_MS = 500

/**
 * Layout changes (a dragged width, a folded reader) written to disk once the
 * user pauses, not on every event: a burst of key presses or a few drags in a
 * row becomes one write. Changes made in the meantime are merged, so two
 * writers (sidebar, list) cannot lose each other's value. What is still waiting
 * is written when the page goes away or the caller unmounts.
 */
export function useDebouncedLayoutSave(client: MailxClient) {
  const { mutateAsync } = useUpdateLayout(client)
  const queryClient = useQueryClient()
  const pending = useRef<Partial<LayoutSettings>>({})
  const inFlight = useRef<Promise<void> | null>(null)
  const flush = useCallback((): Promise<void> => {
    if (inFlight.current) return inFlight.current
    const saving = (async () => {
      while (Object.keys(pending.current).length > 0) {
        const change = pending.current
        pending.current = {}
        try { await mutateAsync(change) } catch (cause) {
          // Newer edits win, but a failed value stays available for a later retry.
          pending.current = { ...change, ...pending.current }
          throw cause
        }
      }
    })()
    inFlight.current = saving
    const settled = () => { if (inFlight.current === saving) inFlight.current = null }
    void saving.then(settled, settled)
    return saving
  }, [mutateAsync])
  // Timer / pagehide callbacks have no caller to receive a rejection. The
  // pending values remain in the registry, where explicit quit can retry them.
  const write = useCallback(() => { void flush().catch(() => undefined) }, [flush])
  const debounced = useDebouncedCallback(write, { wait: LAYOUT_SAVE_DELAY_MS })
  useEffect(() => {
    let mounted = true
    const registeredFlush = async () => {
      await flush()
      if (!mounted) unregister()
    }
    const unregister = registerPendingLayoutSave(queryClient, registeredFlush)
    return () => {
      mounted = false
      // Keep a failed unmounted writer registered until its values are saved.
      void registeredFlush().catch(() => undefined)
    }
  }, [flush, queryClient])
  useEffect(() => {
    // The window can close inside the delay; `pagehide` is the last chance to send it.
    window.addEventListener('pagehide', write)
    return () => window.removeEventListener('pagehide', write)
  }, [write])
  return useCallback((change: Partial<LayoutSettings>) => {
    pending.current = { ...pending.current, ...change }
    debounced()
  }, [debounced])
}

/**
 * Keeps the document and the first-paint cache in step with the core's
 * settings, and imports the pre-`settings.json` theme preference once.
 */
export function AppearanceSync({ client, importLegacy = true }: { client: MailxClient; importLegacy?: boolean }) {
  const { data } = useSettings(client)
  const { mutate } = useUpdateAppearance(client)
  const appearance = data?.settings.appearance
  const nowSettings = data?.settings.now
  const prevNowRef = useRef(nowSettings)

  useEffect(() => {
    // Only the main window may write settings; a composer window just follows them.
    if (!importLegacy || !data) return
    if (transport === 'http') {
      const preauthTheme = consumePreauthTheme()
      if (preauthTheme && data.settings.appearance.theme !== preauthTheme) {
        clearLegacyTheme()
        const next = { ...data.settings.appearance, theme: preauthTheme }
        applyAppearance(next)
        cacheAppearance(next)
        mutate({ theme: preauthTheme })
        return
      }
    }
    if (data.stored) return
    const theme = legacyTheme()
    if (theme) mutate({ theme }, { onSuccess: clearLegacyTheme })
  }, [data, mutate, importLegacy])

  useEffect(() => {
    if (!appearance) return
    applyAppearance(appearance)
    cacheAppearance(appearance)
  }, [appearance])

  useEffect(() => {
    if (!nowSettings) return
    const prev = prevNowRef.current
    prevNowRef.current = nowSettings
    const changedAfterMount =
      prev !== undefined &&
      (prev.ambientMode !== nowSettings.ambientMode || prev.ambientScene !== nowSettings.ambientScene)
    const hasExplicitStoredAmbient =
      Boolean(data?.stored) &&
      ((nowSettings.ambientMode !== undefined && nowSettings.ambientMode !== 'full') ||
        Boolean(nowSettings.ambientScene))
    if (changedAfterMount || hasExplicitStoredAmbient) {
      if (nowSettings.ambientMode) writeNowAmbient(nowSettings.ambientMode)
      writeNowAmbientScene(nowSettings.ambientScene || DEFAULT_AMBIENT_SCENE_ID)
    }
  }, [data?.stored, nowSettings])

  return null
}
