import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, Layers01Icon, Mail01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import type { Account, AccountRemoval, AccountSyncState, DefaultNetworkRoute } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import { ErrorNotice } from '@/components/error-notice'
import { FailureBoundary } from '@/components/failure-boundary'
import { Delayed } from '@/components/ui/delayed'
import { toast } from '@/components/ui/toast'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
} from '@/components/ui/sidebar'
import { Skeleton } from '@/components/ui/skeleton'
import { Switch } from '@/components/ui/switch'
import { SETTINGS_CARD_CLASS, SettingsDisclosure, SettingsGroup, SettingsLoadError, SettingsPage, SettingsRow, SettingsSaveError, SettingsSurface } from '@/features/settings/settings-layout'
import { useSettings, useUpdateLayout, useUpdateNotifications } from '@/features/settings/settings-queries'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { networkKeys } from '@/lib/query-client'
import { reportFailureTo } from '@/lib/report-failure'
import { cn } from '@/lib/utils'
import { sortAccountsForDisplay } from './account-order'
import { AccountHeader, type ProfilePreview } from './account-header'
import { accountIssues, canSend, connectionMethod, credentialProblem, isGraphAccount } from './account-status'
import { SortableAccountList } from './sortable-account-list'
import { ConnectionVerificationActions, VerificationHelp, VerificationNotice, VerificationSummary } from './connection-verification'
import { useConnectionVerification, verificationFailed, verificationReport } from './use-connection-verification'
import { trustSavedCertificate } from './connection-trust'
import { ConnectionDetails } from './connection-details'
import { formatAccountRouteSummary } from '@/features/settings/route-summary'
import { RouteFields } from './connection-form'
import { changeDraft, clearSecrets, draftToRoute, initialDraft, type AccountDraft } from './account-draft'
import { providerOf } from './providers'
import { Pop3PolicyFields } from './pop3-policy'
import { SignInAgain } from './sign-in-again'
import { ConnectionDialog } from './connection-dialog'
import { MailProfilesPage, type MailProfilesManager } from './mail-profiles-page'
import { ProfileFields } from './profile-fields'
import { SenderAddresses } from './sender-addresses'
import { SpecialFoldersDisclosure } from './special-folders-section'
import { hasRemoteServerFolders } from '@/features/mail/folder-capabilities'
import { syncAccountTreeWithAccountOrder } from '@/features/mail/account-groups'
import { useAccount } from './use-account'
import { RemoveAccountDialog } from './remove-account-dialog'

/** Where the dialog opens; without `accountId` it selects the first account. */
export type AccountsTarget = { accountId?: string; section?: 'profiles' }

type AccountsDialogProps = {
  client: MailxClient
  /** `null` keeps the dialog closed. */
  target: AccountsTarget | null
  accounts: Account[]
  /** Latest sync state by account id, to surface a stopped sync. */
  syncStates: Record<string, AccountSyncState>
  onClose: () => void
  onAccountsChanged: () => void
  onAddAccount: () => void
  profiles?: MailProfilesManager
}

/**
 * Account management: the account list on the left, the selected account on
 * the right. The profile saves as it is edited; the connection is shown as a
 * summary and changed in its own dialog.
 */
export function AccountsDialog({ client, target, accounts, syncStates, onClose, onAccountsChanged, onAddAccount, profiles }: AccountsDialogProps) {
  useTranslation()
  const [showProfiles, setShowProfiles] = useState(false)
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [editingConnection, setEditingConnection] = useState<string | null>(null)
  const [connectionVersion, setConnectionVersion] = useState(0)
  const [removedIds, setRemovedIds] = useState<Set<string>>(() => new Set())
  const [removingId, setRemovingId] = useState<string | null>(null)
  const removing = removingId !== null
  const settings = useSettings(client)
  const order = useUpdateLayout(client)
  const accountOrder = settings.data?.settings.layout.accountOrder
  const remoteAccounts = useMemo(
    () => accounts.filter((account) => account.authentication.kind !== 'local'),
    [accounts],
  )
  const orderedAccounts = useMemo(() => sortAccountsForDisplay(remoteAccounts, accountOrder ?? []), [remoteAccounts, accountOrder])

  // Reset the view whenever the dialog is opened with a new target.
  const [openedFor, setOpenedFor] = useState<AccountsTarget | null>(null)
  const [openNonce, setOpenNonce] = useState(0)
  if (target !== openedFor) {
    setOpenedFor(target)
    setShowProfiles(target?.section === 'profiles')
    if (target) {
      setOpenNonce((nonce) => nonce + 1)
      setSelectedId(target.accountId ?? null)
    }
  }

  // Without an explicit pick, open on the first account. The dialog never picks an
  // account because of a sync failure: opening it is the user's decision, and an
  // account's own status line already says what is wrong.
  const implicitId = useCallback((list: Account[]) => list[0]?.id ?? null, [])
  const visibleAccounts = orderedAccounts.filter((account) => !removedIds.has(account.id))
  const activeId = visibleAccounts.some((account) => account.id === selectedId) ? selectedId : implicitId(visibleAccounts)
  // Once loaded, pin the implicit first selection by identity so changing the
  // display order never replaces the profile being edited.
  if (target === openedFor && target && settings.data && activeId !== selectedId) setSelectedId(activeId)
  const removed = useCallback((result: AccountRemoval) => {
    setRemovedIds((previous) => new Set(previous).add(result.accountId))
    setRemovingId((current) => current === result.accountId ? null : current)
    setEditingConnection((current) => current === result.accountId ? null : current)
    setSelectedId((current) => {
      const effectiveId = current ?? implicitId(orderedAccounts.filter((account) => !removedIds.has(account.id)))
      if (effectiveId && effectiveId !== result.accountId) return effectiveId
      const index = orderedAccounts.findIndex((account) => account.id === result.accountId)
      return [...orderedAccounts.slice(index + 1), ...orderedAccounts.slice(0, index).reverse()]
        .find((account) => account.id !== result.accountId && !removedIds.has(account.id))?.id ?? null
    })
    onAccountsChanged()
  }, [orderedAccounts, removedIds, implicitId, onAccountsChanged])
  useEffect(() => client.onAccountRemoved(removed), [client, removed])

  return (
    <>
      <Dialog open={target !== null} onOpenChange={(open, details) => {
        // dnd-kit's keyboard sensor consumes the first Escape to cancel a drag.
        if (details.reason === 'escape-key' && details.event.defaultPrevented) return
        if (!open && !removing) onClose()
      }}>
        <DialogContent showCloseButton={!removing} className="flex h-[min(680px,calc(100dvh-4rem))] flex-col gap-0 overflow-hidden rounded-2xl p-0 md:max-w-[780px] lg:max-w-[900px]">
          <DialogDescription className="sr-only">{t('accounts:accountsDescription')}</DialogDescription>
          {/* Narrow windows turn the account list into a top strip instead of hiding it. */}
          <SidebarProvider className="settings-sidebar min-h-0 flex-1 flex-col md:flex-row">
            <Sidebar collapsible="none"
              className="h-auto w-full shrink-0 border-b pr-12 md:h-full md:w-(--sidebar-width) md:border-b-0 md:pr-0">
              <SidebarHeader className="shrink-0 flex-row items-center justify-between gap-2 px-4 py-3 md:pt-5">
                <DialogTitle className="min-w-0 text-base font-semibold">{t('accounts:emailAccounts')}</DialogTitle>
                <Button variant="ghost" size="sm" disabled={removing} onClick={onAddAccount} className="text-primary hover:bg-sidebar-accent hover:text-primary">
                  <HugeiconsIcon icon={Add01Icon} aria-hidden />
                  {t('accounts:addAccountShort')}
                </Button>
              </SidebarHeader>
              <SidebarContent>
                <SidebarGroup className="py-2 md:p-2">
                  <SidebarGroupContent>
                    <SortableAccountList accounts={visibleAccounts} activeId={showProfiles ? null : activeId} syncStates={syncStates} disabled={removing}
                      reorderDisabled={removing || order.isPending || !settings.data}
                      onSelect={(id) => { setShowProfiles(false); setSelectedId(id) }} onReorder={(accountOrder) => {
                        const currentGroups = settings.data?.settings.layout.accountGroups ?? []
                        const currentTree = settings.data?.settings.layout.accountTreeOrder ?? []
                        const patch = currentGroups.length > 0
                          ? (() => {
                              const synced = syncAccountTreeWithAccountOrder({
                                allRemoteAccounts: remoteAccounts,
                                accountOrder,
                                accountGroups: currentGroups,
                                accountTreeOrder: currentTree,
                              })
                              return {
                                accountOrder: synced.accountOrder,
                                accountGroups: synced.accountGroups,
                                accountTreeOrder: synced.accountTreeOrder,
                              }
                            })()
                          : (currentTree.length > 0 ? { accountOrder, accountTreeOrder: [] } : { accountOrder })
                        return order.mutateAsync(patch).catch((cause: unknown) => {
                          toast.error(t('accounts:accountOrderNotSaved'), { description: errorText(cause) })
                          throw cause
                        })
                      }} />
                  </SidebarGroupContent>
                </SidebarGroup>
              </SidebarContent>
              {profiles && (
                <SidebarFooter className="px-2 pt-0 pb-2 md:pt-1 md:pb-2.5">
                  <SidebarMenu>
                    <SidebarMenuItem>
                      <SidebarMenuButton
                        type="button"
                        isActive={showProfiles}
                        aria-current={showProfiles ? 'page' : undefined}
                        disabled={removing}
                        onClick={() => setShowProfiles(true)}
                        className="h-8.5 gap-2.5 rounded-lg px-2.5 text-[0.8125rem]"
                      >
                        <HugeiconsIcon icon={Layers01Icon} aria-hidden />
                        <span className="flex-1 truncate">{t('profiles:title')}</span>
                        {profiles.items.length > 0 && (
                          <span aria-hidden className={cn('text-xs tabular-nums', showProfiles ? 'text-primary-foreground/80' : 'text-muted-foreground')}>
                            {profiles.items.length}
                          </span>
                        )}
                      </SidebarMenuButton>
                    </SidebarMenuItem>
                  </SidebarMenu>
                </SidebarFooter>
              )}
            </Sidebar>
            <SettingsSurface className="flex-1">
              <div aria-hidden className="hidden h-11 shrink-0 md:block" />
              <div data-slot="accounts-detail-scroll" className="relative flex min-h-0 flex-1 flex-col overflow-y-auto pt-4 md:pt-0">
                <FailureBoundary
                  area="app"
                  onFailure={reportFailureTo(client)}
                  resetKey={`${openNonce}|${showProfiles ? '1' : '0'}|${activeId ?? ''}|${connectionVersion}`}
                  fallback={(retry) => (
                    <ErrorNotice
                      layout="centered"
                      message={t('accounts:pageFailed')}
                      detail={t('accounts:pageFailedDetail')}
                      actionLabel={t('settings:retry')}
                      onAction={retry}
                    />
                  )}
                >
                  {showProfiles && profiles ? (
                    <MailProfilesPage accounts={visibleAccounts} manager={profiles} />
                  ) : activeId ? (
                    <AccountDetail
                      key={`${activeId}:${connectionVersion}`}
                      client={client}
                      accountId={activeId}
                      sync={syncStates[activeId]}
                      profiles={profiles}
                      onSaved={onAccountsChanged}
                      onEditConnection={() => setEditingConnection(activeId)}
                      onRemoved={removed}
                      onRemovingChange={(busy) => setRemovingId((current) => busy ? activeId : current === activeId ? null : current)}
                    />
                  ) : (
                    <SettingsPage>
                      <Empty className="rounded-xl bg-(--settings-card) ring-1 ring-foreground/[0.06] shadow-[0_1px_2px_rgb(0_0_0/0.03)] dark:ring-white/[0.07] dark:shadow-none">
                        <EmptyHeader>
                          <EmptyMedia variant="icon">
                            <HugeiconsIcon icon={Mail01Icon} />
                          </EmptyMedia>
                          <EmptyTitle>{t('accounts:startWithAccount')}</EmptyTitle>
                          <EmptyDescription>{t('accounts:accountStorageHint')}</EmptyDescription>
                        </EmptyHeader>
                        <EmptyContent>
                          <Button onClick={onAddAccount}>
                            <HugeiconsIcon icon={Add01Icon} />

                            {t('accounts:addFirstAccount')}
                          </Button>
                        </EmptyContent>
                      </Empty>
                    </SettingsPage>
                  )}
                </FailureBoundary>
              </div>
            </SettingsSurface>
          </SidebarProvider>
        </DialogContent>
      </Dialog>
      <ConnectionDialog
        client={client}
        accountId={editingConnection}
        onClose={() => setEditingConnection(null)}
        onSaved={() => {
          setEditingConnection(null)
          // Reload the detail so its summary shows what was saved.
          setConnectionVersion((version) => version + 1)
          onAccountsChanged()
        }}
      />
    </>
  )
}

type AccountDetailProps = {
  client: MailxClient
  accountId: string
  sync: AccountSyncState | undefined
  profiles?: MailProfilesManager
  onSaved: () => void
  onEditConnection: () => void
  onRemoved: (result: AccountRemoval) => void
  onRemovingChange: (busy: boolean) => void
}

/** Loads one account; remounted per account and after its connection changes. */
function AccountDetail({ client, accountId, sync, profiles, onSaved, onEditConnection, onRemoved, onRemovingChange }: AccountDetailProps) {
  useTranslation()
  const { account, error, reload, replace } = useAccount(client, accountId)
  const edits = useRef<RemovalBarrier>({ removed: false, wait: Promise.resolve() })
  useEffect(() => client.onAccountRemoved((result) => {
    if (result.accountId === accountId) {
      edits.current.removed = true
      edits.current.resume?.()
    }
  }), [client, accountId])

  // The remove dialog holds profile saves while it works, and drops them once the account is gone.
  const holdEdits = (busy: boolean) => {
    if (busy) edits.current.wait = new Promise((resolve) => { edits.current.resume = resolve })
    else { edits.current.resume?.(); edits.current.resume = undefined }
  }
  const dropEdits = () => {
    edits.current.removed = true
    edits.current.resume?.()
  }

  // With nothing to show, the failure stays on the page with its retry.
  if (error) {
    return (
      <SettingsLoadError message={t('accounts:loadAccountFailed')} error={error}
        actionLabel={t('accounts:retryLoad')} onRetry={() => void reload()} />
    )
  }
  if (!account) {
    return (
      <SettingsPage>
        <Delayed>
          <div role="status" aria-label={t('accounts:loadingAccount')} className="flex flex-col gap-3">
            <Skeleton className="h-16 w-full" />
            <Skeleton className="h-48 w-full" />
          </div>
        </Delayed>
      </SettingsPage>
    )
  }
  return <LoadedAccount client={client} account={account} sync={sync} profiles={profiles} edits={edits} holdEdits={holdEdits} dropEdits={dropEdits} reload={reload} replace={replace}
    onSaved={onSaved} onEditConnection={onEditConnection} onRemoved={onRemoved} onRemovingChange={onRemovingChange} />
}

/**
 * One loaded account. States (what is wrong, what the connection is) live in
 * the page; events (a failed save, a sign-in) are toasts. The risky action sits
 * on the left of the fixed footer, the everyday ones on the right.
 */
function LoadedAccount({ client, account, sync, profiles, edits, holdEdits, dropEdits, reload, replace, onSaved, onEditConnection, onRemoved, onRemovingChange }: Omit<AccountDetailProps, 'accountId'> & {
  account: Account
  edits: RefObject<RemovalBarrier>
  holdEdits: (busy: boolean) => void
  dropEdits: () => void
  reload: () => Promise<void>
  replace: (account: Account) => void
}) {
  useTranslation()
  const settings = useSettings(client)
  const defaultNetworkRoute = settings.data?.settings.network.route
  const [confirming, setConfirming] = useState(false)
  const [removing, setRemoving] = useState(false)
  const [preview, setPreview] = useState<ProfilePreview>(() => ({ displayName: account.displayName, color: account.color, useProviderIcon: account.useProviderIcon }))
  // Set by the user opening or folding the details; otherwise they open on a failed check.
  const [detailsOpen, setDetailsOpen] = useState<boolean | null>(null)
  const [routeOpen, setRouteOpen] = useState(false)
  const connectionSection = useRef<HTMLDivElement>(null)
  const routeSection = useRef<HTMLDivElement>(null)
  const verification = useConnectionVerification(account, client)
  const isRemoteAccount = account.authentication.kind !== 'local'
  const checkConnection = () => {
    setDetailsOpen(null)
    requestAnimationFrame(() => {
      connectionSection.current?.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' })
    })
    void verification.verify()
  }
  const openRouteSettings = () => {
    setRouteOpen(true)
    requestAnimationFrame(() => {
      routeSection.current?.scrollIntoView?.({ behavior: 'smooth', block: 'nearest' })
    })
  }
  const issues = accountIssues(account, sync)
  const problem = credentialProblem(account)
  const report = verificationReport(verification.state)
  const passed = report !== null && !verificationFailed(verification.state, account)
  const canTrustCertificate = client.available && !removing && account.authentication.kind !== 'oauth2'
  const trustCertificate = canTrustCertificate
    ? async (protocol: import('./connection-trust').MailProtocol, sha256: string) => {
        const saved = await trustSavedCertificate(client, account, protocol, sha256)
        replace(saved)
        onSaved()
      }
    : undefined
  const headerRefusedCertificate = (() => {
    if (!report || !trustCertificate) return null
    if ('ews' in account && report.ews?.certificate) {
      let host = ''
      try { host = new URL(account.ews.url).hostname } catch { /* invalid URL falls back to empty host */ }
      return { host, details: report.ews.certificate, onTrust: (sha256: string) => trustCertificate('ews', sha256) }
    }
    if ('pop3' in account && report.imap.certificate) {
      return { host: account.pop3.host, details: report.imap.certificate, onTrust: (sha256: string) => trustCertificate('pop3', sha256) }
    }
    if ('imap' in account && report.imap.certificate) {
      return { host: account.imap.host, details: report.imap.certificate, onTrust: (sha256: string) => trustCertificate('imap', sha256) }
    }
    return null
  })()

  const needsConnectionFix = Boolean(issues.needsTrust || (issues.stopped && !issues.stoppedForSignIn))

  return (
    <SettingsPage>
      <AccountHeader
        client={client}
        account={account}
        profile={{ ...preview, displayName: preview.displayName.trim() || account.displayName }}
        sync={sync}
        issues={issues}
        defaultNetworkRoute={defaultNetworkRoute}
        disabled={removing}
        checking={verification.checking}
        refusedCertificate={headerRefusedCertificate}
        onCheckConnection={isRemoteAccount ? checkConnection : undefined}
        onOpenRouteSettings={isRemoteAccount ? openRouteSettings : undefined}
      />
      <fieldset disabled={removing} className="contents"><ProfileEditor
        client={client}
        account={account}
        profiles={profiles}
        removal={edits}
        onPreview={(patch) => setPreview((current) => ({ ...current, ...patch }))}
        onSaved={(saved) => {
          replace(saved)
          onSaved()
        }}
      /></fieldset>
      <fieldset disabled={removing} className="contents"><SenderAddresses client={client} account={account} /></fieldset>
      <div ref={connectionSection}>
        <SettingsGroup title={t('accounts:connection')}>
          <SettingsRow
            label={t('accounts:connectionMethod')}
            description={
              <span className="inline-flex flex-wrap items-baseline gap-x-1.5">
                <span>{connectionMethod(account)}</span>
                {problem && <span className="text-destructive">· {problem}</span>}
                <VerificationSummary state={verification.state} receiveOnly={!canSend(account)} />
              </span>
            }
          >
            {issues.oauth ? (
              <SignInAgain
                client={client}
                account={account}
                disabled={removing}
                required={issues.stoppedForSignIn}
                onSignedIn={(renewed) => {
                  replace(renewed)
                  onSaved()
                }}
              />
            ) : (
              <Button variant={needsConnectionFix ? 'default' : 'outline'} size="sm" disabled={removing} onClick={onEditConnection}>
                {t('accounts:editConnection')}
              </Button>
            )}
          </SettingsRow>
          <SettingsRow
            label={t('accounts:connectionCheck')}
            description={t(
              passed
                ? (('ews' in account || isGraphAccount(account))
                    ? 'accounts:ewsVerificationSucceeded'
                    : !canSend(account)
                      ? 'accounts:pop3VerificationReceiveOnlySucceeded'
                      : 'accounts:verificationSucceeded')
                : 'accounts:verificationHint',
            )}
          >
            <ConnectionVerificationActions verification={verification} client={client} isEws={'ews' in account || isGraphAccount(account) || !canSend(account)} onStart={() => setDetailsOpen(null)} />
          </SettingsRow>
          <VerificationNotice state={verification.state} />
        </SettingsGroup>
      </div>
      <ConnectionDetails account={account} defaultNetworkRoute={defaultNetworkRoute} verification={verification.state} open={detailsOpen ?? verificationFailed(verification.state, account)} onOpenChange={setDetailsOpen}
        onTrustCertificate={trustCertificate} />
      {'pop3' in account && (
        <Pop3PolicyFields client={client} account={account} disabled={removing || !client.available}
          onSaved={(saved) => {
            replace(saved)
            onSaved()
          }} />
      )}
      <VerificationHelp report={verificationReport(verification.state)} client={client} providerId={account.providerId} />
      {hasRemoteServerFolders(account) && (
        <SpecialFoldersDisclosure
          key={`special-folders:${account.id}:${account.mailboxSourceId}`}
          client={client}
          account={account}
          disabled={removing || !client.available}
          onChanged={onSaved}
        />
      )}
      {isRemoteAccount && (
        <div ref={routeSection}>
          <AccountRouteDisclosure
            key={`${account.id}:${account.revision}:${account.routeRevision}`}
            client={client}
            account={account}
            defaultNetworkRoute={defaultNetworkRoute}
            disabled={removing || !client.available}
            open={routeOpen}
            onOpenChange={setRouteOpen}
            onSaved={(saved) => {
              replace(saved)
              onSaved()
            }}
          />
        </div>
      )}
      <section className={`${SETTINGS_CARD_CLASS} px-4`}>
        <div className="settings-group-body">
          <SettingsRow label={t('accounts:removeAccount')} description={t('accounts:removeAccountDescription')}>
            <Button variant="destructive" size="sm" disabled={removing || !client.available} onClick={() => setConfirming(true)}>
              {t('accounts:removeAccount')}
            </Button>
          </SettingsRow>
        </div>
      </section>
      {confirming && <RemoveAccountDialog
        key={`${account.id}:${account.revision}`}
        account={account} client={client}
        onClose={() => setConfirming(false)}
        onBusyChange={(busy) => {
          holdEdits(busy)
          setRemoving(busy)
          onRemovingChange(busy)
        }}
        onRemoved={(result) => { dropEdits(); onRemoved(result) }}
        onReload={() => { setConfirming(false); void reload() }}
      />}
    </SettingsPage>
  )
}

type ProfileEditorProps = {
  client: MailxClient
  account: Account
  profiles?: MailProfilesManager
  onSaved: (account: Account) => void
  /** Follows the fields as they are edited, before anything is saved. */
  onPreview: (patch: Partial<ProfilePreview>) => void
  removal: RefObject<RemovalBarrier>
}

type RemovalBarrier = { removed: boolean; wait: Promise<void>; resume?: () => void }

type SaveStatus = { kind: 'idle' } | { kind: 'saving' } | { kind: 'saved' }

/**
 * Saves the name when editing it settles and the color on each pick, one
 * request at a time, always sending the latest committed profile. A name left
 * mid-edit is saved when the editor goes away.
 */
function ProfileEditor({ client, account, profiles, onSaved, onPreview, removal }: ProfileEditorProps) {
  useTranslation()
  const settings = useSettings(client)
  const updateNotifications = useUpdateNotifications(client)
  const notifications = settings.data?.settings.notifications
  const isRemoteAccount = account.authentication.kind !== 'local'
  const supportsOfflineWindow = isRemoteAccount && !('pop3' in account)
  const notificationsOff = notifications ? !notifications.enabled : false
  const notificationsMuted = notifications ? notifications.mutedAccounts.includes(account.id) : false
  const setAccountNotifications = (enabled: boolean) => {
    if (!notifications) return
    const next = new Set(notifications.mutedAccounts)
    if (enabled) next.delete(account.id)
    else next.add(account.id)
    updateNotifications.mutate({ mutedAccounts: [...next].sort() })
  }
  const [displayName, setDisplayName] = useState(account.displayName)
  const [color, setColor] = useState(account.color)
  const [senderName, setSenderName] = useState(account.senderName ?? '')
  const [useProviderIcon, setUseProviderIcon] = useState(account.useProviderIcon)
  const [syncWindow, setSyncWindow] = useState(account.syncWindow)
  const [syncInterval, setSyncInterval] = useState(account.syncInterval ?? null)
  const [offlineWindow, setOfflineWindow] = useState(account.offlineWindow ?? null)
  const [nameError, setNameError] = useState<ClientFailure | null>(null)
  const [senderNameError, setSenderNameError] = useState<ClientFailure | null>(null)
  const [status, setStatus] = useState<SaveStatus>({ kind: 'idle' })
  const committed = useRef({ displayName: account.displayName, color: account.color, senderName: account.senderName, useProviderIcon: account.useProviderIcon, syncWindow: account.syncWindow, syncInterval: account.syncInterval ?? null, offlineWindow: account.offlineWindow ?? null })
  const queue = useRef<Promise<void>>(Promise.resolve())
  const typed = useRef(displayName)
  const alive = useRef(true)

  const save = (patch: Partial<typeof committed.current>) => {
    if (removal.current.removed) return
    const profile = { ...committed.current, ...patch }
    if (profile.displayName === committed.current.displayName && profile.color === committed.current.color &&
      profile.senderName === committed.current.senderName && profile.useProviderIcon === committed.current.useProviderIcon &&
      profile.syncWindow === committed.current.syncWindow && profile.syncInterval === committed.current.syncInterval &&
      profile.offlineWindow === committed.current.offlineWindow) return
    committed.current = profile
    if (alive.current) setStatus({ kind: 'saving' })
    queue.current = queue.current.then(async () => {
      await removal.current.wait
      if (removal.current.removed) return
      try {
        const saved = await client.updateProfile({ accountId: account.id, profile })
        await removal.current.wait
        if (removal.current.removed) return
        // A newer commit is queued behind this one; let it report instead.
        if (committed.current !== profile) return
        if (alive.current) onSaved(saved)
        if (alive.current) setStatus({ kind: 'saved' })
      } catch (cause) {
        await removal.current.wait
        if (removal.current.removed) return
        const failure = clientFailure(cause)
        // A rejected sender name is shown on its field, not as a general failure.
        if (failure.field === 'senderName') {
          if (alive.current) {
            setSenderNameError(failure)
            setStatus({ kind: 'idle' })
          }
          committed.current = { ...committed.current, senderName: account.senderName }
          return
        }
        // A save that fails is an event: say so even if the editor has gone, and leave the fields as they are.
        if (committed.current === profile) {
          toast.error(t('accounts:profileNotSaved'), { description: errorText(failure) })
          if (alive.current) setStatus({ kind: 'idle' })
        }
      }
    })
  }
  // The latest `save` closure, for the unmount flush below.
  const saveRef = useRef(save)
  useEffect(() => {
    saveRef.current = save
  })

  const commitName = () => {
    const name = displayName.trim()
    if (!name) {
      setNameError({ code: 'validation', field: 'displayName', message: '' })
      return
    }
    setNameError(null)
    if (name !== displayName) setDisplayName(name)
    save({ displayName: name })
  }

  const commitSenderName = () => {
    const name = senderName.trim()
    if (name !== senderName) setSenderName(name)
    setSenderNameError(null)
    save({ senderName: name || null })
  }

  useEffect(() => {
    alive.current = true
    return () => {
      alive.current = false
      // Closing the dialog or switching accounts must not drop a typed name.
      const name = typed.current.trim()
      if (name) saveRef.current({ displayName: name })
    }
  }, [])

  const [iconBusy, setIconBusy] = useState(false)

  const handleIconSelect = async (next: import('@/generated/accounts').AccountIconInput | null) => {
    if (removal.current.removed) return
    setIconBusy(true)
    if (alive.current) setStatus({ kind: 'saving' })
    try {
      const saved = await client.setAccountIcon({ accountId: account.id, icon: next })
      if (removal.current.removed) return
      if (alive.current) {
        onSaved(saved)
        setStatus({ kind: 'saved' })
      }
    } catch (cause) {
      if (alive.current) setStatus({ kind: 'idle' })
      throw cause
    } finally {
      if (alive.current) setIconBusy(false)
    }
  }

  return (
    <SettingsGroup
      title={t('accounts:profile')}
      badge={<SaveBadge status={status} />}>
      <ProfileFields
        layout="rows"
        accountId={account.id}
        displayName={displayName}
        color={color}
        providerId={account.providerId}
        useProviderIcon={useProviderIcon}
        icon={account.icon}
        iconBusy={iconBusy}
        onIconSelect={handleIconSelect}
        onUseProviderIconChange={(next) => {
          setUseProviderIcon(next)
          onPreview({ useProviderIcon: next })
          save({ useProviderIcon: next })
        }}
        nameError={nameError}
        senderName={senderName}
        senderNameError={senderNameError}
        onSenderNameChange={(value) => {
          setSenderName(value)
          setSenderNameError(null)
        }}
        onSenderNameCommit={commitSenderName}
        onDisplayNameChange={(value) => {
          typed.current = value
          setDisplayName(value)
          onPreview({ displayName: value })
          setNameError(null)
        }}
        onDisplayNameCommit={commitName}
        onColorPreview={(next) => {
          setColor(next)
          onPreview({ color: next })
        }}
        onColorChange={(next) => {
          setColor(next)
          onPreview({ color: next })
          save({ color: next })
        }}
        syncWindow={syncWindow}
        globalSyncWindow={settings.data?.settings.mail.syncWindow}
        onSyncWindowChange={(next) => {
          setSyncWindow(next)
          save({ syncWindow: next })
        }}
        offlineWindow={offlineWindow}
        globalOfflineWindow={settings.data?.settings.mail.offlineWindow ?? 'off'}
        onOfflineWindowChange={supportsOfflineWindow ? (next) => {
          setOfflineWindow(next)
          save({ offlineWindow: next })
        } : undefined}
        syncInterval={syncInterval}
        globalSyncInterval={settings.data?.settings.mail.syncInterval ?? 'minute1'}
        onSyncIntervalChange={(next) => {
          setSyncInterval(next)
          save({ syncInterval: next })
        }}
      />
      {isRemoteAccount && notifications && (
        <>
          <SettingsRow
            htmlFor={`account-notifications-${account.id}`}
            label={t('accounts:newMailNotifications')}
            description={notificationsOff
              ? t('accounts:newMailNotificationsGlobalOffHint')
              : t('accounts:newMailNotificationsHint')}
          >
            <Switch
              id={`account-notifications-${account.id}`}
              checked={!notificationsOff && !notificationsMuted}
              disabled={notificationsOff || !client.available}
              onCheckedChange={setAccountNotifications}
            />
          </SettingsRow>
          <SettingsSaveError update={updateNotifications} fields={['mutedAccounts']} />
        </>
      )}
      {profiles && profiles.items.length > 0 && profiles.onToggleAccount && (
        <AccountProfileMembership accountId={account.id} profiles={profiles} />
      )}
    </SettingsGroup>
  )
}

function AccountProfileMembership({ accountId, profiles }: { accountId: string; profiles: MailProfilesManager }) {
  useTranslation('profiles')
  const { items, busy, onToggleAccount } = profiles
  return (
    <SettingsRow label={t('profiles:memberProfiles')} description={t('profiles:memberProfilesHint')} stack>
      <div role="group" aria-label={t('profiles:memberProfiles')} className="flex w-full flex-wrap gap-1.5">
        {items.map((profile) => {
          const included = profile.accountIds.includes(accountId)
          const soleMember = included && profile.accountIds.length === 1
          return (
            <button
              key={profile.id}
              type="button"
              role="checkbox"
              aria-checked={included}
              disabled={busy || soleMember}
              title={soleMember ? t('profiles:lastAccountHint') : undefined}
              onClick={() => {
                if (!onToggleAccount) return
                void onToggleAccount(profile.id, accountId, !included).catch((cause) => {
                  toast.error(t('profiles:membershipSaveFailed'), { description: errorText(cause) })
                })
              }}
              className={cn(
                'inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-xs font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50',
                included
                  ? 'bg-foreground/[0.06] text-foreground ring-1 ring-foreground/15 hover:bg-foreground/[0.09]'
                  : 'text-muted-foreground ring-1 ring-border/70 hover:bg-foreground/[0.03] hover:text-foreground',
              )}
            >
              <span aria-hidden className="h-3 w-[3px] shrink-0 rounded-full" style={{ backgroundColor: profile.color }} />
              <span className="max-w-32 truncate">{profile.name}</span>
              {included && <HugeiconsIcon icon={Tick02Icon} aria-hidden className="size-3 shrink-0" strokeWidth={2.5} />}
            </button>
          )
        })}
      </div>
    </SettingsRow>
  )
}

function AccountRouteDisclosure({ client, account, defaultNetworkRoute, disabled, open, onOpenChange, onSaved }: {
  client: MailxClient
  account: Account
  defaultNetworkRoute?: DefaultNetworkRoute
  disabled: boolean
  open?: boolean
  onOpenChange?: (open: boolean) => void
  onSaved: (account: Account) => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const provider = providerOf(account.providerId)
  const [draft, setDraft] = useState<AccountDraft>(() => initialDraft(account, provider))
  const [dirty, setDirty] = useState(false)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<ClientFailure | null>(null)
  const oldProxyAuth = account.route.kind === 'custom' ? account.route.authentication : null

  function change<K extends keyof AccountDraft>(key: K, value: AccountDraft[K]) {
    setDraft((current) => changeDraft(current, key, value))
    setDirty(true)
    setError(null)
  }

  async function save() {
    if (saving || disabled) return
    setError(null)
    let route
    try {
      route = draftToRoute(draft)
    } catch (cause) {
      setDraft(clearSecrets)
      setError(clientFailure(cause))
      return
    }
    setSaving(true)
    setDraft(clearSecrets)
    try {
      const saved = await client.updateAccountRoute({
        accountId: account.id,
        expectedRevision: account.revision,
        route,
      })
      setDirty(false)
      void queryClient.invalidateQueries({ queryKey: networkKeys.all })
      toast.success(t('accounts:routeSaved'))
      onSaved(saved)
    } catch (cause) {
      const failure = clientFailure(cause)
      setError(failure)
      if (!failure.field) {
        toast.error(t('accounts:routeSaveFailed'), { description: errorText(failure) })
      }
    } finally {
      setSaving(false)
    }
  }

  return (
    <SettingsDisclosure
      title={t('accounts:advancedSection')}
      summary={formatAccountRouteSummary(account.route, defaultNetworkRoute)}
      open={open}
      onOpenChange={onOpenChange}
    >
      <fieldset disabled={disabled || saving} className="flex flex-col gap-4">
        <RouteFields
          embedded
          draft={draft}
          change={change}
          error={error}
          oldProxyAuth={oldProxyAuth}
        />
        <div className="flex justify-end">
          <Button size="sm" disabled={!dirty || disabled || saving} onClick={() => void save()}>
            {saving ? t('accounts:savingRoute') : t('accounts:saveRoute')}
          </Button>
        </div>
      </fieldset>
    </SettingsDisclosure>
  )
}

function SaveBadge({ status }: { status: SaveStatus }) {
  useTranslation()
  const text = status.kind === 'saving' ? t('accounts:savingStatus') : status.kind === 'saved' ? t('accounts:saved') : null
  return <span role="status" className="text-xs font-normal text-muted-foreground">{text}</span>
}
