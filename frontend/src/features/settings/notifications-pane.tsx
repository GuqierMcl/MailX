import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useEffect, useState } from 'react'
import { useQuery } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { PlayIcon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Delayed } from '@/components/ui/delayed'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { AccountAvatar } from '@/features/accounts/account-avatar'
import { sortAccountsForDisplay } from '@/features/accounts/account-order'
import type { Account, NotificationAction, NotificationScope, NotificationSound } from '@/generated/accounts'
import { useLifecycle } from '@/features/lifecycle/lifecycle-context'
import { ALL_NOTIFICATION_ACTIONS, effectiveNotificationActions, effectiveNotificationScope } from '@/features/notifications/defaults'
import {
  browserNotificationHint,
  browserNotificationPermission,
  requestBrowserNotificationPermission,
  type BrowserNotificationPermission,
} from '@/features/notifications/web-notification-model'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { loadMailTree } from '@/features/mail/mail-tree'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError } from './settings-layout'
import { useSettings, useUpdateBadge, useUpdateNotifications } from './settings-queries'
import { WebPushSettings } from './web-push-settings'

/** MailX plays these itself; the others belong to the system or are silent. */
const OWN_SOUNDS: NotificationSound[] = ['chime', 'ding', 'droplet', 'bubble', 'marimba', 'sparkle', 'knock', 'chord']

export function NotificationsPane({ client, onManageMutedSenders, onManageTargets }: {
  client: MailxClient
  onManageMutedSenders?: () => void
  onManageTargets?: () => void
}) {
  useTranslation()
  const SOUNDS: Record<NotificationSound, string> = {
    system: t('settings:soundSystem'),
    chime: t('settings:soundChime'),
    ding: t('settings:soundDing'),
    droplet: t('settings:soundDroplet'),
    bubble: t('settings:soundBubble'),
    marimba: t('settings:soundMarimba'),
    sparkle: t('settings:soundSparkle'),
    knock: t('settings:soundKnock'),
    chord: t('settings:soundChord'),
    none: t('settings:soundNone'),
  }
  const settings = useSettings(client)
  const update = useUpdateNotifications(client)
  const lifecycle = useLifecycle()
  const systemNotification = supports('systemNotification')
  const [browserPermission, setBrowserPermission] = useState<BrowserNotificationPermission>(() =>
    systemNotification ? 'granted' : browserNotificationPermission(),
  )
  const [requestingPermission, setRequestingPermission] = useState(false)
  useEffect(() => {
    if (systemNotification) return
    const syncPermission = () => setBrowserPermission(browserNotificationPermission())
    syncPermission()
    window.addEventListener('focus', syncPermission)
    return () => window.removeEventListener('focus', syncPermission)
  }, [systemNotification])
  const requestBrowserPermission = async () => {
    if (requestingPermission) return
    setRequestingPermission(true)
    try {
      setBrowserPermission(await requestBrowserNotificationPermission())
    } finally {
      setRequestingPermission(false)
    }
  }
  // The desktop host says whether it can show a badge; a browser preview without one shows the group.
  // On the self-hosted Web host (`!systemNotification`), the browser tab title carries the unread count.
  const badgeAvailable = systemNotification
    ? (lifecycle ? lifecycle.snapshot?.badgeAvailable === true : true)
    : true
  // Both read the host; a browser preview without one shows the Windows set, so the flash switch and the badge hint agree.
  const trayFlashAvailable = lifecycle ? lifecycle.snapshot?.trayFlashAvailable === true : true
  const windows = lifecycle ? lifecycle.snapshot?.platform === 'windows' : true
  const quickActionsAvailable = lifecycle
    ? (lifecycle.snapshot?.platform === 'windows' || lifecycle.snapshot?.platform === 'macos')
    : true
  // The mail tree already holds the accounts and refreshes when they change.
  const accounts = useQuery({ queryKey: mailKeys.tree(), queryFn: () => loadMailTree(client), select: (tree) => tree.accounts })
  if (settings.isPending) return <Delayed><div className="flex justify-center p-10"><Spinner className="size-5" /></div></Delayed>
  if (settings.isError) return <SettingsLoadError error={settings.error} onRetry={() => void settings.refetch()} disabled={settings.isFetching} />

  const notifications = settings.data.settings.notifications
  const effectiveScope: NotificationScope = effectiveNotificationScope(notifications)
  const effectiveActions = effectiveNotificationActions(notifications)
  const selectedActions = new Set(effectiveActions)
  const SCOPES: Record<NotificationScope, string> = {
    all: t('settings:notificationScopeAll'),
    mainList: t('settings:notificationScopeMainList'),
    priorityOnly: t('settings:notificationScopePriorityOnly'),
  }
  const ACTION_LABELS: Record<NotificationAction, string> = {
    star: t('settings:notificationActionStar'),
    read: t('settings:notificationActionRead'),
    archive: t('settings:notificationActionArchive'),
    delete: t('settings:notificationActionDelete'),
  }
  const toggleAction = (action: NotificationAction, checked: boolean) => {
    const next = ALL_NOTIFICATION_ACTIONS.filter((item) => (item === action ? checked : selectedActions.has(item)))
    update.mutate({ actions: next })
  }
  const orderedAccounts = sortAccountsForDisplay(
    (accounts.data ?? []).filter((account) => account.authentication.kind !== 'local'),
    settings.data.settings.layout.accountOrder,
  )
  const off = !notifications.enabled
  const muted = new Set(notifications.mutedAccounts)
  const setMuted = (accountId: string, mute: boolean) => {
    const next = new Set(muted)
    if (mute) next.add(accountId)
    else next.delete(accountId)
    update.mutate({ mutedAccounts: [...next].sort() })
  }

  return <SettingsPage>
    <SettingsGroup title={t('settings:newMail')}>
      {!systemNotification && (
        <SettingsRow
          label={t('settings:webNotificationPermission')}
          description={browserNotificationHint(browserPermission)}
        >
          {browserPermission === 'default' ? (
            <Button
              variant="outline"
              size="sm"
              disabled={requestingPermission}
              onClick={() => void requestBrowserPermission()}
            >
              {t('settings:webNotificationRequestPermission')}
            </Button>
          ) : (
            <span className="text-xs text-muted-foreground">
              {browserPermission === 'granted'
                ? t('settings:webNotificationStatusGranted')
                : browserPermission === 'denied'
                  ? t('settings:webNotificationStatusDenied')
                  : t('settings:webNotificationStatusUnsupported')}
            </span>
          )}
        </SettingsRow>
      )}
      <SettingsRow label={t('settings:notifyMe')} htmlFor="notifications.enabled" anchor="notifications.enabled">
        <Switch
          id="notifications.enabled"
          checked={notifications.enabled}
          onCheckedChange={(enabled) => {
            update.mutate({ enabled })
            if (enabled && !systemNotification && browserPermission === 'default') {
              void requestBrowserPermission()
            }
          }}
        />
      </SettingsRow>
      <SettingsRow label={t('settings:showPreview')} description={<>
        {t('settings:notificationPreviewHint')}
        {onManageTargets && <span className="block">{t('settings:webPush.previewWarning')}</span>}
      </>} htmlFor="notifications.showPreview" anchor="notifications.preview">
        <Switch id="notifications.showPreview" checked={notifications.showPreview} disabled={off}
          onCheckedChange={(showPreview) => update.mutate({ showPreview })} />
      </SettingsRow>
      <SettingsRow
        label={systemNotification ? t('settings:whenFocused') : t('settings:webWhenFocused')}
        htmlFor="notifications.whenFocused"
        anchor="notifications.whenFocused"
      >
        <Switch id="notifications.whenFocused" checked={notifications.whenFocused} disabled={off}
          onCheckedChange={(whenFocused) => update.mutate({ whenFocused })} />
      </SettingsRow>
      <SettingsRow label={t('settings:notificationScope')} description={t('settings:notificationScopeHint')} htmlFor="notifications.scope" anchor="notifications.scope">
        <Select
          value={effectiveScope}
          items={SCOPES}
          disabled={off}
          onValueChange={(scope: NotificationScope | null) => {
            if (!scope) return
            update.mutate({ scope, priorityOnly: scope === 'priorityOnly' })
          }}
        >
          <SelectTrigger id="notifications.scope" aria-label={t('settings:notificationScope')} className="w-44">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {(Object.entries(SCOPES) as [NotificationScope, string][]).map(([value, label]) => (
              <SelectItem key={value} value={value}>{label}</SelectItem>
            ))}
          </SelectContent>
        </Select>
      </SettingsRow>
      {trayFlashAvailable && (
        <SettingsRow label={t('settings:trayFlash')} description={t('settings:trayFlashHint')} htmlFor="notifications.trayFlash" anchor="notifications.trayFlash">
          <Switch id="notifications.trayFlash" checked={notifications.trayFlash} disabled={off}
            onCheckedChange={(trayFlash) => update.mutate({ trayFlash })} />
        </SettingsRow>
      )}
      {quickActionsAvailable && (
        <SettingsRow label={t('settings:notificationActions')} description={t('settings:notificationActionsHint')} wideControl anchor="notifications.actions">
          <div className="flex flex-wrap items-center gap-3 @lg/field-group:justify-end" role="group" aria-label={t('settings:notificationActions')}>
            {ALL_NOTIFICATION_ACTIONS.map((action) => {
              const id = `notifications.actions.${action}`
              return (
                <label key={action} htmlFor={id} className="flex cursor-pointer items-center gap-1.5 text-sm data-[disabled=true]:cursor-not-allowed data-[disabled=true]:opacity-50" data-disabled={off}>
                  <Checkbox
                    id={id}
                    checked={selectedActions.has(action)}
                    disabled={off}
                    onCheckedChange={(checked) => toggleAction(action, checked === true)}
                  />
                  <span>{ACTION_LABELS[action]}</span>
                </label>
              )
            })}
          </div>
        </SettingsRow>
      )}
      {systemNotification && (
        <SettingsRow label={t('settings:sound')} htmlFor="notifications.sound" anchor="notifications.sound">
          {OWN_SOUNDS.includes(notifications.sound) && (
            <Button variant="ghost" size="icon-sm" aria-label={t('settings:previewSound')} disabled={off}
              onClick={() => void client.previewSound(notifications.sound).catch(() => undefined)}>
              <HugeiconsIcon icon={PlayIcon} />
            </Button>
          )}
          <Select value={notifications.sound} items={SOUNDS} disabled={off}
            onValueChange={(sound: NotificationSound | null) => {
              if (!sound) return
              update.mutate({ sound })
              // Hearing a sound is the point of choosing it.
              if (OWN_SOUNDS.includes(sound)) void client.previewSound(sound).catch(() => undefined)
            }}>
            <SelectTrigger id="notifications.sound" className="w-32"><SelectValue /></SelectTrigger>
            <SelectContent>{Object.entries(SOUNDS).map(([value, label]) => <SelectItem key={value} value={value}>{label}</SelectItem>)}</SelectContent>
          </Select>
        </SettingsRow>
      )}
      {(systemNotification || (browserPermission !== 'unsupported' && browserPermission !== 'insecure')) && (
        <SettingsRow
          label={t('settings:testNotification')}
          description={systemNotification ? t('settings:testNotificationHint') : t('settings:webTestNotificationHint')}
          anchor="notifications.test"
        >
          <TestNotification
            client={client}
            disabled={off || (!systemNotification && browserPermission !== 'granted')}
          />
        </SettingsRow>
      )}
      {onManageTargets && (
        <SettingsRow label={t('settings:externalNotifications.title')} description={t('settings:externalNotifications.hint')}>
          <Button variant="outline" size="sm" onClick={onManageTargets}>{t('settings:externalNotifications.manage')}</Button>
        </SettingsRow>
      )}
      {onManageMutedSenders && (
        <SettingsRow
          label={t('settings:mutedSendersRow')}
          description={notifications.mutedSenders.length > 0
            ? t('settings:mutedSendersCount', { count: notifications.mutedSenders.length })
            : t('settings:mutedSendersEmptyHint')}
          anchor="notifications.mutedSenders"
        >
          <Button variant="outline" size="sm" aria-label={t('settings:manageMutedSendersAria')} onClick={onManageMutedSenders}>
            {t('settings:manageMutedSenders')}
          </Button>
        </SettingsRow>
      )}
      <SettingsSaveError update={update} fields={['enabled', 'showPreview', 'whenFocused', 'scope', 'priorityOnly', 'trayFlash', 'actions', 'sound']} />
    </SettingsGroup>
    {onManageTargets && <WebPushSettings client={client} syncPermission={setBrowserPermission} />}
    <SettingsGroup
      title={t('settings:remindersAndFollowUps')}
      description={t('settings:remindersAndFollowUpsDescription')}
    >
      <SettingsRow
        label={t('settings:remindersSystemNotification')}
        description={t('settings:remindersSystemNotificationHint')}
        htmlFor="notifications.remindersEnabled"
        anchor="notifications.remindersSystem"
      >
        <Switch
          id="notifications.remindersEnabled"
          checked={notifications.remindersEnabled !== false}
          onCheckedChange={(remindersEnabled) => {
            update.mutate({ remindersEnabled })
            if (remindersEnabled && !systemNotification && browserPermission === 'default') {
              void requestBrowserPermission()
            }
          }}
        />
      </SettingsRow>
      <SettingsRow
        label={t('settings:remindersInAppBanner')}
        description={t('settings:remindersInAppBannerHint')}
        htmlFor="notifications.remindersInAppBanner"
        anchor="notifications.remindersBanner"
      >
        <Switch
          id="notifications.remindersInAppBanner"
          checked={notifications.remindersInAppBanner !== false}
          onCheckedChange={(remindersInAppBanner) => update.mutate({ remindersInAppBanner })}
        />
      </SettingsRow>
      {trayFlashAvailable && (
        <SettingsRow
          label={t('settings:remindersTrayFlash')}
          description={t('settings:remindersTrayFlashHint')}
          htmlFor="notifications.remindersTrayFlash"
          anchor="notifications.remindersTrayFlash"
        >
          <Switch
            id="notifications.remindersTrayFlash"
            checked={notifications.remindersTrayFlash !== false}
            onCheckedChange={(remindersTrayFlash) => update.mutate({ remindersTrayFlash })}
          />
        </SettingsRow>
      )}
      <SettingsSaveError update={update} fields={['remindersEnabled', 'remindersInAppBanner', 'remindersTrayFlash']} />
    </SettingsGroup>
    {orderedAccounts.length > 0 && (
      <SettingsGroup title={t('settings:byAccount')} description={t('settings:byAccountDescription')} anchor="notifications.byAccount">
        {orderedAccounts.map((account) => (
          <SettingsRow key={account.id} htmlFor={`notifications.account.${account.id}`}
            label={<AccountLabel account={account} />}
            description={<span title={account.emailAddress} className="block truncate select-text">{account.emailAddress}</span>}>
            <Switch id={`notifications.account.${account.id}`} checked={!muted.has(account.id)} disabled={off}
              onCheckedChange={(on) => setMuted(account.id, !on)} />
          </SettingsRow>
        ))}
        <SettingsSaveError update={update} fields={['mutedAccounts']} />
      </SettingsGroup>
    )}
    {badgeAvailable && <BadgeSettingsGroups client={client} accounts={orderedAccounts} windows={windows} webTabBadge={!systemNotification} />}
  </SettingsPage>
}

function AccountLabel({ account }: { account: Account }) {
  return <span className="flex min-w-0 items-center gap-2">
    <AccountAvatar accountId={account.id} displayName={account.displayName} color={account.color} providerId={account.providerId} useProviderIcon={account.useProviderIcon} icon={account.icon} className="size-5 text-[10px]" />
    <span className="truncate">{account.displayName}</span>
  </span>
}

/** The unread number on the app icon (or browser tab title on Web), and which accounts it counts. */
function BadgeSettingsGroups({ client, accounts, windows, webTabBadge = false }: { client: MailxClient; accounts: Account[]; windows: boolean; webTabBadge?: boolean }) {
  useTranslation()
  const settings = useSettings(client)
  const update = useUpdateBadge(client)
  if (!settings.data) return null
  const badge = settings.data.settings.badge
  const excluded = new Set(badge.excludedAccounts)
  const setCounted = (accountId: string, counted: boolean) => {
    const next = new Set(excluded)
    if (counted) next.delete(accountId)
    else next.add(accountId)
    update.mutate({ excludedAccounts: [...next].sort() })
  }
  return <>
    <SettingsGroup title={webTabBadge ? t('settings:webTabBadge') : t('settings:appBadge')}>
      <SettingsRow
        anchor="notifications.badgeShow"
        label={webTabBadge ? t('settings:webTabBadgeShow') : t('settings:appBadgeShow')}
        description={
          webTabBadge
            ? t('settings:webTabBadgeHint')
            : windows
              ? t('settings:appBadgeHintWindows')
              : t('settings:appBadgeHint')
        }
        htmlFor="badge.enabled"
      >
        <Switch id="badge.enabled" checked={badge.enabled} onCheckedChange={(enabled) => update.mutate({ enabled })} />
      </SettingsRow>
      <SettingsRow
        label={t('settings:appBadgeIncludeReminders')}
        description={t('settings:appBadgeIncludeRemindersHint')}
        htmlFor="badge.includeReminders"
        anchor="notifications.badgeReminders"
      >
        <Switch
          id="badge.includeReminders"
          checked={badge.includeReminders !== false}
          disabled={!badge.enabled}
          onCheckedChange={(includeReminders) => update.mutate({ includeReminders })}
        />
      </SettingsRow>
      <SettingsSaveError update={update} fields={['enabled', 'includeReminders']} />
    </SettingsGroup>
    {accounts.length > 0 && (
      <SettingsGroup title={t('settings:appBadgeAccounts')} description={t('settings:appBadgeAccountsDescription')} anchor="notifications.badgeAccounts">
        {accounts.map((account) => (
          <SettingsRow key={account.id} htmlFor={`badge.account.${account.id}`} label={<AccountLabel account={account} />} description={<span title={account.emailAddress} className="block truncate select-text">{account.emailAddress}</span>}>
            <Switch id={`badge.account.${account.id}`} checked={!excluded.has(account.id)} disabled={!badge.enabled}
              onCheckedChange={(on) => setCounted(account.id, on)} />
          </SettingsRow>
        ))}
        <SettingsSaveError update={update} fields={['excludedAccounts']} />
      </SettingsGroup>
    )}
  </>
}

function TestNotification({ client, disabled }: { client: MailxClient; disabled: boolean }) {
  useTranslation()
  const [state, setState] = useState<'idle' | 'busy' | 'sent' | 'failed'>('idle')
  const send = () => {
    setState('busy')
    client.testNotification().then(() => setState('sent'), () => setState('failed'))
  }
  return (
    <div className="flex items-center gap-3">
      {state === 'sent' && <span role="status" className="text-xs text-muted-foreground">{t('settings:sent')}</span>}
      {state === 'failed' && <span role="alert" className="text-xs text-destructive">{t('settings:sendFailed')}</span>}
      <Button variant="outline" size="sm" disabled={disabled || state === 'busy'} onClick={send}>{t('settings:sendTest')}</Button>
    </div>
  )
}
