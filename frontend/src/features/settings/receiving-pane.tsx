import { useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { ArchiveMode, AttachmentDisplay, AttachmentPosition, ConversationDeleteSentPolicy, ConversationMode, InboxView, OfflineWindow, QuoteFoldMode, SubjectChangeThreading, SyncInterval, SyncWindow, ThreadExpand, ThreadOrder } from '@/generated/accounts'
import { HugeiconsIcon } from '@hugeicons/react'
import { Image01Icon, Pdf01Icon } from '@hugeicons/core-free-icons'
import { ErrorNotice } from '@/components/error-notice'
import { Button } from '@/components/ui/button'
import { Delayed } from '@/components/ui/delayed'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { supports } from '@/lib/host'
import type { MailxClient } from '@/lib/mailx-client'
import { mailKeys } from '@/lib/query-client'
import { InboxViewCards } from '@/features/mail/inbox-view-picker'
import { AUTO_MARK_AS_READ_DELAY_SECONDS, normalizeAutoMarkAsReadDelay } from '@/features/mail/mail-defaults'
import { OFFLINE_WINDOWS, offlineExceedsSync } from '@/features/mail/offline-window'
import type { SettingsSection } from './settings-dialog'
import { SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError, SettingsSegmentedControl } from './settings-layout'
import {
  useClearDownloadDirectory,
  usePickDownloadDirectory,
  useSettings,
  useUpdateAppearance,
  useUpdateGeneral,
  useUpdateMailSettings,
} from './settings-queries'

const SYNC_INTERVALS: SyncInterval[] = ['seconds30', 'minute1', 'minutes3', 'minutes5', 'minutes15', 'manual']
const SYNC_WINDOWS: SyncWindow[] = ['days30', 'days90', 'year1', 'all']
const AUTO_MARK_AS_READ_CHOICES = [...AUTO_MARK_AS_READ_DELAY_SECONDS.map(String), 'off'] as const

function AttachmentDisplayPreview({ mode }: { mode: AttachmentDisplay }) {
  const [open, setOpen] = useState(false)
  const label = t('mail:showFiles')
  const files = (
    <div className="flex flex-wrap gap-2">
      {[
        { name: 'report.pdf', icon: Pdf01Icon, color: 'text-red-600 dark:text-red-400' },
        { name: 'photo.jpg', icon: Image01Icon, color: 'text-emerald-600 dark:text-emerald-400' },
      ].map((file) => (
        <span key={file.name} className="inline-flex items-center gap-1.5 rounded-lg bg-background/85 px-2.5 py-1.5 font-medium text-foreground dark:bg-white/[0.06]">
          <HugeiconsIcon icon={file.icon} className={`size-3.5 shrink-0 ${file.color}`} aria-hidden="true" />
          <span>{file.name}</span>
        </span>
      ))}
    </div>
  )
  return (
    <div className="mb-3.5 rounded-lg bg-muted p-3 text-xs" aria-label={t('settings:attachmentDisplay')}>
      <div className="flex flex-wrap items-center gap-2">
        <span>{t('mail:attachmentCount', { count: 2 })}</span>
        {mode !== 'full' && <span>· {t('mail:attachmentsTotal', { size: '1.2 MB' })}</span>}
        {mode === 'compact' && (
          <Button size="xs" variant="ghost" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? t('mail:hideFiles') : label}
          </Button>
        )}
        {mode === 'hover' && (
          <Popover>
            <PopoverTrigger openOnHover render={<Button size="xs" variant="ghost" />}>{label}</PopoverTrigger>
            <PopoverContent className="w-auto" aria-label={label}>{files}</PopoverContent>
          </Popover>
        )}
      </div>
      {(mode === 'full' || open) && <div className="mt-2">{files}</div>}
    </div>
  )
}

/** Settings → Mail → Receiving: inbox organization, sync/offline caching, reading state, and attachments. */
export function ReceivingPane({ client, onNavigate }: { client: MailxClient; onNavigate?: (section: SettingsSection) => void }) {
  useTranslation(['settings', 'mail'])
  const queryClient = useQueryClient()
  const settings = useSettings(client)
  const updateMail = useUpdateMailSettings(client)
  const updateAppearance = useUpdateAppearance(client)
  const updateGeneral = useUpdateGeneral(client)
  const pickDownloadDirectory = usePickDownloadDirectory(client)
  const clearDownloadDirectory = useClearDownloadDirectory(client)

  if (settings.isPending) {
    return (
      <Delayed>
        <div className="flex justify-center p-10">
          <Spinner className="size-5 text-muted-foreground" />
        </div>
      </Delayed>
    )
  }
  if (settings.isError) {
    return (
      <SettingsLoadError
        error={settings.error}
        onRetry={() => void settings.refetch()}
        disabled={settings.isFetching}
      />
    )
  }

  const autoMarkAsReadItems: Record<string, string> = {
    '0': t('settings:autoMarkAsReadImmediate'),
    ...Object.fromEntries(
      AUTO_MARK_AS_READ_DELAY_SECONDS.filter((seconds) => seconds > 0).map((seconds) => [
        String(seconds),
        t('settings:autoMarkAsReadAfterSeconds', { count: seconds }),
      ]),
    ),
    off: t('settings:autoMarkAsReadNever'),
  }
  const autoMarkAsReadValue = (settings.data.settings.mail.autoMarkAsRead ?? true)
    ? String(normalizeAutoMarkAsReadDelay(settings.data.settings.mail.autoMarkAsReadDelaySeconds))
    : 'off'
  const syncInterval: SyncInterval = settings.data.settings.mail.syncInterval ?? 'minute1'
  const syncIntervalItems: Record<SyncInterval, string> = Object.fromEntries(
    SYNC_INTERVALS.map((option) => [option, t(`settings:syncIntervalOption.${option}`)]),
  ) as Record<SyncInterval, string>
  const syncWindow = settings.data.settings.mail.syncWindow ?? 'days30'
  const syncWindowItems: Record<SyncWindow, string> = Object.fromEntries(
    SYNC_WINDOWS.map((option) => [option, t(`settings:syncWindowOption.${option}`)]),
  ) as Record<SyncWindow, string>
  const offlineWindow: OfflineWindow = settings.data.settings.mail.offlineWindow ?? 'off'
  const archiveMode: ArchiveMode = settings.data.settings.mail.archiveMode ?? 'local'
  const archiveModeItems: Record<ArchiveMode, string> = {
    local: t('settings:archiveModeLocal'),
    server: t('settings:archiveModeServer'),
  }
  const offlineWindowItems: Record<OfflineWindow, string> = Object.fromEntries(
    OFFLINE_WINDOWS.map((option) => [option, t(`settings:offlineWindowOption.${option}`)]),
  ) as Record<OfflineWindow, string>
  const conversationModeOptions: { value: ConversationMode; label: string }[] = [
    { value: 'listAndReader', label: t('settings:conversationModeListAndReader') },
    { value: 'readerOnly', label: t('settings:conversationModeReaderOnly') },
    { value: 'off', label: t('settings:conversationModeOff') },
  ]
  const subjectChangeOptions: { value: SubjectChangeThreading; label: string }[] = [
    { value: 'keep', label: t('settings:subjectChangeThreadingKeep') },
    { value: 'split', label: t('settings:subjectChangeThreadingSplit') },
  ]
  const conversationDeleteSentOptions: { value: ConversationDeleteSentPolicy; label: string }[] = [
    { value: 'ask', label: t('settings:conversationDeleteSentAsk') },
    { value: 'keepSent', label: t('settings:conversationDeleteSentKeepSent') },
    { value: 'includeSent', label: t('settings:conversationDeleteSentIncludeSent') },
  ]
  const threadOrderOptions: { value: ThreadOrder; label: string }[] = [
    { value: 'oldestFirst', label: t('settings:threadOrderOldestFirst') },
    { value: 'newestFirst', label: t('settings:threadOrderNewestFirst') },
  ]
  const threadExpandOptions: { value: ThreadExpand; label: string }[] = [
    { value: 'all', label: t('settings:threadExpandAll') },
    { value: 'unreadAndLatest', label: t('settings:threadExpandUnreadAndLatest') },
  ]
  const foldQuotedRepliesOptions: { value: QuoteFoldMode; label: string }[] = [
    { value: 'always', label: t('settings:foldQuotedRepliesAlways') },
    { value: 'conversationOnly', label: t('settings:foldQuotedRepliesConversationOnly') },
    { value: 'never', label: t('settings:foldQuotedRepliesNever') },
  ]
  const attachmentPositionOptions: { value: AttachmentPosition; label: string }[] = [
    { value: 'bottom', label: t('settings:attachmentPositionBottom') },
    { value: 'top', label: t('settings:attachmentPositionTop') },
  ]
  const showOfflineMarker = settings.data?.settings.appearance.showOfflineMarker ?? true
  const conversationMode = settings.data?.settings.appearance.conversationMode ?? 'listAndReader'
  const conversationOff = conversationMode === 'off'
  const subjectChangeThreading = settings.data?.settings.mail.subjectChangeThreading ?? 'keep'
  const conversationDeleteSent = settings.data?.settings.mail.conversationDeleteSent ?? 'ask'
  const threadOrder = settings.data?.settings.appearance.threadOrder ?? 'oldestFirst'
  const threadExpand = settings.data?.settings.appearance.threadExpand ?? 'all'
  const collapseLongThreads = settings.data?.settings.appearance.collapseLongThreads ?? true
  const foldQuotedReplies = settings.data?.settings.appearance.foldQuotedReplies ?? 'always'
  const attachmentDisplay = settings.data?.settings.appearance.attachmentDisplay ?? 'full'
  const attachmentPosition = settings.data?.settings.appearance.attachmentPosition ?? 'bottom'
  const downloadDirectory = settings.data?.settings.general.downloadDirectory ?? null
  const askDownloadLocation = settings.data?.settings.general.askDownloadLocation ?? true
  const downloadDirBusy = !settings.data || pickDownloadDirectory.isPending || clearDownloadDirectory.isPending

  return (
    <SettingsPage>
      <SettingsGroup title={t('settings:focusedInboxGroup')}>
        <div data-settings-anchor="receiving.inboxView" className="flex flex-col gap-3 py-3.5">
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div className="flex flex-col gap-0.5">
              <p className="text-sm font-medium">{t('settings:focusedInbox')}</p>
              <p className="text-xs leading-relaxed text-muted-foreground">{t('settings:focusedInboxHint')}</p>
            </div>
            {onNavigate && (
              <Button
                type="button"
                variant="link"
                size="sm"
                className="h-auto px-0 text-xs"
                onClick={() => onNavigate('categories')}
              >
                {t('settings:openCategoriesLink')}
              </Button>
            )}
          </div>
          <InboxViewCards
            value={(settings.data?.settings.mail.inboxView ?? 'focused') as InboxView}
            disabled={!settings.data}
            ariaLabel={t('settings:focusedInbox')}
            onChange={(inboxView) => updateMail.mutate({ inboxView })}
            className="max-w-xl"
          />
        </div>
        <SettingsRow label={t('settings:unreadCountsMainListOnly')} description={t('settings:unreadCountsMainListOnlyHint')} htmlFor="mail.unreadCountsMainListOnly" anchor="receiving.unreadCountsMainListOnly">
          <Switch
            id="mail.unreadCountsMainListOnly"
            checked={settings.data?.settings.mail.unreadCountsMainListOnly ?? false}
            disabled={!settings.data}
            onCheckedChange={(unreadCountsMainListOnly) => {
              updateMail.mutate({ unreadCountsMainListOnly }, {
                onSuccess: () => {
                  void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
                  void queryClient.invalidateQueries({ queryKey: mailKeys.overviews() })
                },
              })
            }}
          />
        </SettingsRow>
        <SettingsSaveError update={updateMail} fields={['inboxView', 'unreadCountsMainListOnly']} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:syncAndOfflineGroup')}>
        <SettingsRow label={t('settings:syncInterval')} description={t('settings:syncIntervalDescription')} htmlFor="mail.syncInterval" anchor="receiving.syncInterval">
          <Select
            value={syncInterval}
            items={syncIntervalItems}
            disabled={!settings.data}
            onValueChange={(value) => { if (value) updateMail.mutate({ syncInterval: value as SyncInterval }) }}
          >
            <SelectTrigger id="mail.syncInterval" aria-label={t('settings:syncInterval')} className="w-40">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {SYNC_INTERVALS.map((option) => (
                <SelectItem key={option} value={option}>{syncIntervalItems[option]}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('settings:syncWindow')} description={t('settings:syncWindowDescription')} htmlFor="mail.syncWindow" anchor="receiving.syncWindow">
          <Select
            value={syncWindow}
            items={syncWindowItems}
            disabled={!settings.data}
            onValueChange={(value) => { if (value) updateMail.mutate({ syncWindow: value as SyncWindow }) }}
          >
            <SelectTrigger id="mail.syncWindow" aria-label={t('settings:syncWindow')} className="w-40">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {SYNC_WINDOWS.map((option) => (
                <SelectItem key={option} value={option}>{syncWindowItems[option]}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('settings:offlineWindow')} description={t('settings:offlineWindowHint')} htmlFor="mail.offlineWindow" anchor="receiving.offlineWindow">
          <Select
            value={offlineWindow}
            items={offlineWindowItems}
            disabled={!settings.data}
            onValueChange={(value) => { if (value) updateMail.mutate({ offlineWindow: value as OfflineWindow }) }}
          >
            <SelectTrigger id="mail.offlineWindow" aria-label={t('settings:offlineWindow')} className="w-40">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {OFFLINE_WINDOWS.map((option) => (
                <SelectItem key={option} value={option}>{offlineWindowItems[option]}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsRow>
        {(offlineExceedsSync(offlineWindow, syncWindow) || onNavigate) && (
          <div className="flex flex-wrap items-center justify-between gap-2 pb-2.5">
            {offlineExceedsSync(offlineWindow, syncWindow) && (
              <p className="min-w-0 flex-1 text-xs leading-relaxed text-muted-foreground">
                {t('settings:offlineWindowExceedsSyncHint')}
              </p>
            )}
            {onNavigate && (
              <Button
                type="button"
                variant="link"
                size="sm"
                className="ml-auto h-auto px-0 text-xs"
                onClick={() => onNavigate('offlineStorage')}
              >
                {t('settings:openOfflineStorageLink')}
              </Button>
            )}
          </div>
        )}
        <SettingsRow label={t('settings:offlineMarker')} description={t('settings:offlineMarkerHint')} htmlFor="appearance.showOfflineMarker" anchor="receiving.offlineMarker">
          <Switch
            id="appearance.showOfflineMarker"
            checked={showOfflineMarker}
            disabled={!settings.data}
            onCheckedChange={(next) => updateAppearance.mutate({ showOfflineMarker: next })}
          />
        </SettingsRow>
        <SettingsSaveError update={updateMail} fields={['syncInterval', 'syncWindow', 'offlineWindow']} />
        <SettingsSaveError update={updateAppearance} fields={['showOfflineMarker']} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:reading')}>
        <SettingsRow label={t('settings:autoMarkAsRead')} description={t('settings:autoMarkAsReadHint')} htmlFor="mail.autoMarkAsRead" anchor="receiving.autoMarkAsRead">
          <Select
            value={autoMarkAsReadValue}
            items={autoMarkAsReadItems}
            disabled={!settings.data}
            onValueChange={(value: string | null) => {
              if (!value) return
              if (value === 'off') {
                updateMail.mutate({ autoMarkAsRead: false })
              } else {
                updateMail.mutate({ autoMarkAsRead: true, autoMarkAsReadDelaySeconds: Number(value) })
              }
            }}
          >
            <SelectTrigger id="mail.autoMarkAsRead" aria-label={t('settings:autoMarkAsRead')} className="w-48">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {AUTO_MARK_AS_READ_CHOICES.map((value) => (
                <SelectItem key={value} value={value}>{autoMarkAsReadItems[value]}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('settings:archiveMode')} description={t('settings:archiveModeHint')} htmlFor="mail.archiveMode" anchor="receiving.archiveMode">
          <Select
            value={archiveMode}
            items={archiveModeItems}
            disabled={!settings.data}
            onValueChange={(value) => {
              if (!value) return
              updateMail.mutate({ archiveMode: value as ArchiveMode }, {
                onSuccess: () => {
                  void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
                  void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                },
              })
            }}
          >
            <SelectTrigger id="mail.archiveMode" aria-label={t('settings:archiveMode')} className="w-56">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="local">{archiveModeItems.local}</SelectItem>
              <SelectItem value="server">{archiveModeItems.server}</SelectItem>
            </SelectContent>
          </Select>
        </SettingsRow>
        <SettingsRow label={t('settings:markReadOnArchiveOrDelete')} description={t('settings:markReadOnArchiveOrDeleteHint')} htmlFor="mail.markReadOnArchiveOrDelete" anchor="receiving.markReadOnArchiveOrDelete">
          <Switch
            id="mail.markReadOnArchiveOrDelete"
            checked={settings.data?.settings.mail.markReadOnArchiveOrDelete ?? false}
            disabled={!settings.data}
            onCheckedChange={(markReadOnArchiveOrDelete) => updateMail.mutate({ markReadOnArchiveOrDelete })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:autoGroupSenders')} description={t('settings:autoGroupSendersHint')} htmlFor="mail.autoGroupSenders" anchor="receiving.autoGroupSenders">
          <Switch
            id="mail.autoGroupSenders"
            checked={settings.data?.settings.mail.autoGroupSenders ?? false}
            disabled={!settings.data}
            onCheckedChange={(autoGroupSenders) => {
              updateMail.mutate({ autoGroupSenders }, {
                onSuccess: () => {
                  void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                },
              })
            }}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:conversationMode')} description={t('settings:conversationModeHint')} anchor="receiving.conversationMode">
          <SettingsSegmentedControl
            ariaLabel={t('settings:conversationMode')}
            value={conversationMode}
            options={conversationModeOptions}
            disabled={!settings.data}
            onChange={(next) => updateAppearance.mutate({ conversationMode: next }, {
              onSuccess: () => {
                void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
              },
            })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:subjectChangeThreading')} description={t('settings:subjectChangeThreadingHint')} wideControl anchor="receiving.subjectChangeThreading">
          <SettingsSegmentedControl
            ariaLabel={t('settings:subjectChangeThreading')}
            value={subjectChangeThreading}
            options={subjectChangeOptions}
            disabled={!settings.data || conversationOff}
            onChange={(next) => updateMail.mutate({ subjectChangeThreading: next }, {
              onSuccess: () => {
                void queryClient.invalidateQueries({ queryKey: mailKeys.emailLists() })
                void queryClient.invalidateQueries({ queryKey: mailKeys.conversations() })
              },
            })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:conversationDeleteSent')} description={t('settings:conversationDeleteSentHint')} wideControl anchor="receiving.conversationDeleteSent">
          <SettingsSegmentedControl
            ariaLabel={t('settings:conversationDeleteSent')}
            value={conversationDeleteSent}
            options={conversationDeleteSentOptions}
            disabled={!settings.data || conversationOff}
            onChange={(next) => updateMail.mutate({ conversationDeleteSent: next })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:threadOrder')} wideControl anchor="receiving.threadOrder">
          <SettingsSegmentedControl
            ariaLabel={t('settings:threadOrder')}
            value={threadOrder}
            options={threadOrderOptions}
            disabled={!settings.data || conversationOff}
            onChange={(next) => updateAppearance.mutate({ threadOrder: next })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:threadExpand')} description={t('settings:threadExpandHint')} anchor="receiving.threadExpand">
          <SettingsSegmentedControl
            ariaLabel={t('settings:threadExpand')}
            value={threadExpand}
            options={threadExpandOptions}
            disabled={!settings.data || conversationOff}
            onChange={(next) => updateAppearance.mutate({ threadExpand: next })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:collapseLongThreads')} description={t('settings:collapseLongThreadsHint')} htmlFor="appearance.collapseLongThreads" anchor="receiving.collapseLongThreads">
          <Switch
            id="appearance.collapseLongThreads"
            checked={collapseLongThreads}
            disabled={!settings.data || conversationOff}
            onCheckedChange={(next) => updateAppearance.mutate({ collapseLongThreads: next })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:foldQuotedReplies')} description={t('settings:foldQuotedRepliesHint')} wideControl anchor="receiving.foldQuotedReplies">
          <SettingsSegmentedControl
            ariaLabel={t('settings:foldQuotedReplies')}
            value={foldQuotedReplies}
            options={foldQuotedRepliesOptions}
            disabled={!settings.data}
            onChange={(next) => updateAppearance.mutate({ foldQuotedReplies: next })}
          />
        </SettingsRow>
        <SettingsSaveError update={updateMail} fields={['autoMarkAsRead', 'autoMarkAsReadDelaySeconds', 'archiveMode', 'markReadOnArchiveOrDelete', 'autoGroupSenders', 'subjectChangeThreading', 'conversationDeleteSent']} />
        <SettingsSaveError update={updateAppearance} fields={['conversationMode', 'threadOrder', 'threadExpand', 'collapseLongThreads', 'foldQuotedReplies']} />
      </SettingsGroup>

      <SettingsGroup title={t('settings:attachmentsGroup')}>
        <SettingsRow label={t('settings:attachmentPosition')} anchor="receiving.attachmentPosition">
          <SettingsSegmentedControl
            ariaLabel={t('settings:attachmentPosition')}
            value={attachmentPosition}
            options={attachmentPositionOptions}
            disabled={!settings.data}
            onChange={(next) => updateAppearance.mutate({ attachmentPosition: next })}
          />
        </SettingsRow>
        <SettingsRow label={t('settings:attachmentDisplay')} anchor="receiving.attachmentDisplay">
          <SettingsSegmentedControl
            ariaLabel={t('settings:attachmentDisplay')}
            value={attachmentDisplay}
            options={(['full', 'compact', 'hover'] as const).map((value) => ({ value, label: t(`settings:attachment_${value}`) }))}
            disabled={!settings.data}
            onChange={(next) => updateAppearance.mutate({ attachmentDisplay: next })}
          />
        </SettingsRow>
        <AttachmentDisplayPreview key={attachmentDisplay} mode={attachmentDisplay} />
        <SettingsSaveError update={updateAppearance} fields={['attachmentPosition', 'attachmentDisplay']} />
        {supports('downloadDirectory') && (
          <>
            <SettingsRow
              label={t('settings:downloadDirectory')}
              anchor="receiving.downloadDirectory"
              description={downloadDirectory
                ? <span className="break-all select-text" title={downloadDirectory}>{downloadDirectory}</span>
                : t('settings:downloadDirectoryUnset')}
            >
              <div className="flex shrink-0 items-center gap-2">
                {downloadDirectory && (
                  <Button variant="ghost" size="sm" disabled={downloadDirBusy} onClick={() => clearDownloadDirectory.mutate()}>
                    {t('settings:clearDownloadDirectory')}
                  </Button>
                )}
                <Button variant="outline" size="sm" disabled={downloadDirBusy} onClick={() => pickDownloadDirectory.mutate()}>
                  {t('settings:chooseDownloadDirectory')}
                </Button>
              </div>
            </SettingsRow>
            <SettingsRow
              label={t('settings:askDownloadLocation')}
              description={t('settings:askDownloadLocationHint')}
              htmlFor="general.askDownloadLocation"
              anchor="receiving.askDownloadLocation"
            >
              <Switch
                id="general.askDownloadLocation"
                checked={!downloadDirectory || askDownloadLocation}
                disabled={downloadDirBusy || !downloadDirectory}
                onCheckedChange={(next) => updateGeneral.mutate({ askDownloadLocation: next })}
              />
            </SettingsRow>
            {pickDownloadDirectory.isError && <ErrorNotice message={errorText(pickDownloadDirectory.error)} />}
            {clearDownloadDirectory.isError && <ErrorNotice message={errorText(clearDownloadDirectory.error)} />}
            <SettingsSaveError update={updateGeneral} fields={['askDownloadLocation']} />
          </>
        )}
      </SettingsGroup>
    </SettingsPage>
  )
}
