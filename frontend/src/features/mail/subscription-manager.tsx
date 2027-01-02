import { useEffect, useEffectEvent, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Archive03Icon,
  ArrowLeft01Icon,
  Delete02Icon,
  News01Icon,
  Search01Icon,
  Sorting05Icon,
  UnavailableIcon,
} from '@hugeicons/core-free-icons'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type {
  Account,
  SubscriptionCleanupAction,
  SubscriptionSenderTarget,
  SubscriptionSummary,
} from '@/generated/accounts'
import { ErrorNotice } from '@/components/error-notice'
import { IconButton } from '@/components/icon-button'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Skeleton } from '@/components/ui/skeleton'
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { toast } from '@/components/ui/toast'
import { useDelayedFlag } from '@/hooks/use-delayed-flag'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'
import { AccountBar } from '@/features/accounts/account-mark'
import { AccountScopeSubtitle, type AccountScopeControl } from './account-scope-subtitle'
import { BatchUnsubscribeDialog } from './batch-unsubscribe-dialog'
import { formatListTime } from './format'
import { SenderAvatar } from './sender-avatar'
import { UnsubscribeButton } from './unsubscribe-button'
import {
  subscriptionKey,
  useSubscriptionActions,
  useSubscriptionsQuery,
  type SubscriptionScope,
} from './use-subscriptions'

type SubscriptionTab = 'active' | 'unsubscribed'
type SubscriptionSort = 'count' | 'recent'

export type SubscriptionManagerHandle = {
  isSelecting: () => boolean
  hasVisibleItems: () => boolean
  selectAllVisible: () => void
  clearSelection: () => void
}

export type SubscriptionManagerPaneProps = {
  ref?: Ref<SubscriptionManagerHandle>
  client: MailxClient
  scope: SubscriptionScope
  accounts: Account[]
  scopeAccount?: (Pick<Account, 'displayName' | 'color'> & { emailAddress?: string }) | null
  scopeName?: string
  scopeControl?: AccountScopeControl
  selectedEmailId?: string | null
  onBack: () => void
  onSelectSubscription: (item: SubscriptionSummary) => void
  onMailto?: (mailtoUrl: string, accountId: string) => void
  onBlockSender?: (address: string) => void
  onCleanedUp?: (action: SubscriptionCleanupAction, targets: SubscriptionSenderTarget[]) => void
  onSelectingChange?: (selecting: boolean) => void
  onSelectAllAvailableChange?: (available: boolean) => void
}

function capabilityBadge(item: SubscriptionSummary): { label: string; className: string } | null {
  if (item.capabilities.oneClick && item.capabilities.webUrl && !item.capabilities.webIsHttp) {
    return {
      label: t('mail:subscriptionCapabilityOneClick'),
      className: 'bg-primary/12 text-primary',
    }
  }
  if (item.capabilities.webUrl) {
    return {
      label: item.capabilities.webIsHttp
        ? t('mail:subscriptionCapabilityHttp')
        : t('mail:subscriptionCapabilityWeb'),
      className: 'bg-muted text-muted-foreground',
    }
  }
  if (item.capabilities.mailtoUrl) {
    return {
      label: t('mail:subscriptionCapabilityMailto'),
      className: 'bg-muted text-muted-foreground',
    }
  }
  return null
}

/**
 * Lightweight aggregated Subscription Manager rendered inside the left panel of
 * the shared mail Island (no dividers, no card borders). Clicking a row previews
 * its latest sample message in the right reading pane.
 */
export function SubscriptionManagerPane({
  ref,
  client,
  scope,
  accounts,
  scopeAccount,
  scopeName,
  scopeControl,
  selectedEmailId,
  onBack,
  onSelectSubscription,
  onMailto,
  onBlockSender,
  onCleanedUp,
  onSelectingChange,
  onSelectAllAvailableChange,
}: SubscriptionManagerPaneProps) {
  useTranslation()
  const containerRef = useRef<HTMLDivElement>(null)
  const query = useSubscriptionsQuery(client, scope, true)
  const actions = useSubscriptionActions(client)
  const showSkeleton = useDelayedFlag(query.isPending && !query.data)

  const [tab, setTab] = useState<SubscriptionTab>('active')
  const [sort, setSort] = useState<SubscriptionSort>('count')
  const [keyword, setKeyword] = useState('')
  const [selecting, setSelecting] = useState(false)
  const [selectedKeys, setSelectedKeys] = useState<ReadonlySet<string>>(new Set())
  const [batchOpen, setBatchOpen] = useState(false)
  const [cleanupBusy, setCleanupBusy] = useState(false)
  const scopeKey = JSON.stringify([scope.accountId ?? null, scope.accountIds ?? null])
  const [prevScopeKey, setPrevScopeKey] = useState(scopeKey)
  if (prevScopeKey !== scopeKey) {
    setPrevScopeKey(scopeKey)
    if (selecting) setSelecting(false)
    if (selectedKeys.size > 0) setSelectedKeys(new Set())
  }
  useEffect(() => {
    onSelectingChange?.(selecting)
  }, [onSelectingChange, selecting])

  const accountsById = useMemo(
    () => new Map(accounts.map((account) => [account.id, account])),
    [accounts],
  )
  const showAccountMeta = accounts.length > 1

  const allItems = useMemo(() => query.data ?? [], [query.data])
  const activeCount = useMemo(
    () => allItems.filter((item) => item.state === 'active').length,
    [allItems],
  )
  const unsubscribedCount = allItems.length - activeCount

  const visibleItems = useMemo(() => {
    const q = keyword.trim().toLowerCase()
    const filtered = allItems.filter((item) => {
      if (item.state !== tab) return false
      if (!q) return true
      const name = (item.senderName ?? '').toLowerCase()
      return name.includes(q) || item.senderAddress.toLowerCase().includes(q)
    })
    return [...filtered].sort((a, b) => {
      if (sort === 'recent') {
        const at = a.latestReceivedAt ?? ''
        const bt = b.latestReceivedAt ?? ''
        if (at !== bt) return bt.localeCompare(at)
        return b.totalCount - a.totalCount
      }
      if (a.totalCount !== b.totalCount) return b.totalCount - a.totalCount
      return (b.latestReceivedAt ?? '').localeCompare(a.latestReceivedAt ?? '')
    })
  }, [allItems, tab, keyword, sort])

  const selectedItems = useMemo(
    () => allItems.filter((item) => selectedKeys.has(subscriptionKey(item))),
    [allItems, selectedKeys],
  )

  const toggleKey = (key: string) => {
    setSelectedKeys((prev) => {
      const next = new Set(prev)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      if (next.size > 0) setSelecting(true)
      return next
    })
  }

  const exitSelection = () => {
    setSelecting(false)
    setSelectedKeys(new Set())
  }

  const selectAllVisible = () => {
    const keys = visibleItems.map((item) => subscriptionKey(item))
    if (keys.length === 0) return
    const allSelected = keys.every((key) => selectedKeys.has(key))
    setSelecting(true)
    setSelectedKeys(allSelected ? new Set() : new Set(keys))
  }

  useImperativeHandle(ref, () => ({
    isSelecting: () => selecting,
    hasVisibleItems: () => visibleItems.length > 0,
    selectAllVisible,
    clearSelection: exitSelection,
  }))

  const selectAllAvailable = selecting || visibleItems.length > 0
  useEffect(() => {
    onSelectAllAvailableChange?.(selectAllAvailable)
  }, [onSelectAllAvailableChange, selectAllAvailable])
  useEffect(() => () => {
    onSelectAllAvailableChange?.(false)
  }, [onSelectAllAvailableChange])

  // Handle window-level Cmd/Ctrl+A directly so non-macOS hosts (which lack a
  // native menu accelerator for `selectAll`) select visible subscriptions
  // instead of highlighting the entire page.
  const handleSelectAllKey = useEffectEvent((event: KeyboardEvent) => {
    if (event.defaultPrevented || event.isComposing) return
    if (containerRef.current?.closest('[inert]')) return
    if (event.key.toLowerCase() !== 'a' || !(event.metaKey || event.ctrlKey) || event.altKey || event.shiftKey) {
      return
    }
    const inEditableOrAssistant = (el: Element | null) =>
      Boolean(el?.closest('input, textarea, select, [contenteditable=""], [contenteditable="true"], [data-slot="assistant-island"]'))
    const inReader = (node: Node | null) => {
      const el = node instanceof Element ? node : node?.parentElement ?? null
      return Boolean(el?.closest('[data-slot="workbench-reader"]'))
    }
    const target = event.target instanceof Element ? event.target : null
    const focused = document.activeElement
    if (inEditableOrAssistant(target) || inEditableOrAssistant(focused)) return
    if (document.querySelector('[role="dialog"][data-open], [data-slot="popover-content"][data-open], [role="listbox"], [role="alertdialog"][data-open], [role="menu"]')) {
      return
    }
    if (!selecting) {
      const domSelection = window.getSelection()
      const hasReaderSelection = Boolean(domSelection && !domSelection.isCollapsed && inReader(domSelection.anchorNode))
      if (inReader(target) || inReader(focused) || hasReaderSelection) return
    }
    if (!selecting && visibleItems.length === 0) return
    event.preventDefault()
    if (!cleanupBusy) selectAllVisible()
  })
  useLayoutEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => handleSelectAllKey(event)
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  const runSelectedCleanup = (action: 'archive' | 'trash') => {
    if (selectedItems.length === 0 || cleanupBusy) return
    const targets = selectedItems.map((item) => ({
      accountId: item.accountId,
      senderAddress: item.senderAddress,
    }))
    setCleanupBusy(true)
    void actions
      .cleanupSubscriptions(targets, action)
      .then((outcome) => {
        if (outcome && outcome.changedCount > 0) {
          onCleanedUp?.(action, targets)
          exitSelection()
        }
      })
      .finally(() => {
        setCleanupBusy(false)
      })
  }

  const handleStateToggle = (item: SubscriptionSummary, nextState: 'active' | 'unsubscribed') => {
    void actions
      .setSubscriptionState({
        accountId: item.accountId,
        senderAddress: item.senderAddress,
        state: nextState,
        ...(nextState === 'unsubscribed' ? { method: 'manualMarked' as const } : {}),
      })
      .then(
        () => {
          toast.success(
            t(nextState === 'unsubscribed'
              ? 'mail:subscriptionMarkedUnsubscribed'
              : 'mail:subscriptionRestoredActive'),
          )
        },
        (error: unknown) => {
          toast.error(t('mail:subscriptionStateSaveFailed'), { description: errorText(error) })
        },
      )
  }

  const handleBlock = (address: string) => {
    const normalized = address.trim().toLowerCase()
    if (onBlockSender) {
      onBlockSender(normalized)
      return
    }
    void client
      .setSenderRule(normalized, false, true)
      .then(
        () => {
          actions.refreshSubscriptions(true)
          toast.success(t('mail:senderBlockedNotice', { address: normalized }))
        },
        (error: unknown) => {
          toast.error(t('mail:senderRuleSaveFailed'), { description: errorText(error) })
        },
      )
  }

  return (
    <div ref={containerRef} data-slot="subscription-manager" className="flex h-full min-h-0 flex-col bg-mail-list">
      <div className="flex h-12 shrink-0 items-center gap-2 px-3">
        {selecting ? (
          <div className="flex min-w-0 flex-1 items-center gap-1.5">
            <Button type="button" variant="ghost" size="sm" onClick={exitSelection}>
              {t('mail:cancel')}
            </Button>
            <span className="min-w-0 truncate text-xs font-medium text-foreground tabular-nums">
              {t('mail:subscriptionSelectedCount', { count: selectedItems.length })}
            </span>
            <Button type="button" variant="ghost" size="sm" onClick={selectAllVisible}>
              {t('mail:selectAll')}
            </Button>
            <div className="ml-auto flex shrink-0 items-center gap-1">
              <Button
                type="button"
                variant="default"
                size="sm"
                disabled={selectedItems.length === 0 || cleanupBusy}
                onClick={() => setBatchOpen(true)}
              >
                {t('mail:batchUnsubscribeAction')}
              </Button>
              <IconButton
                label={t('mail:subscriptionCleanupArchiveAction')}
                size="icon-sm"
                disabled={selectedItems.length === 0 || cleanupBusy}
                onClick={() => runSelectedCleanup('archive')}
              >
                <HugeiconsIcon icon={Archive03Icon} />
              </IconButton>
              <IconButton
                label={t('mail:subscriptionCleanupTrashAction')}
                size="icon-sm"
                disabled={selectedItems.length === 0 || cleanupBusy}
                onClick={() => runSelectedCleanup('trash')}
              >
                <HugeiconsIcon icon={Delete02Icon} />
              </IconButton>
            </div>
          </div>
        ) : (
          <>
            <IconButton label={t('mail:subscriptionBack')} size="icon-sm" onClick={onBack}>
              <HugeiconsIcon icon={ArrowLeft01Icon} />
            </IconButton>
            <div className="flex min-w-0 flex-1 flex-col justify-center gap-0.5">
              <h1 className="truncate text-base leading-tight font-semibold">
                {t('mail:subscriptionManagerTitle')}
              </h1>
              <AccountScopeSubtitle
                account={scopeAccount}
                accountName={scopeName}
                scopeControl={scopeControl}
              />
            </div>
            <div className="ml-auto flex shrink-0 items-center gap-1">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                disabled={visibleItems.length === 0}
                onClick={() => setSelecting(true)}
              >
                {t('mail:select')}
              </Button>
              <DropdownMenu>
                <DropdownMenuTrigger
                  render={(
                    <IconButton label={t('mail:subscriptionSortLabel')} size="icon-sm">
                      <HugeiconsIcon icon={Sorting05Icon} />
                    </IconButton>
                  )}
                />
                <DropdownMenuContent align="end" className="w-40">
                  <DropdownMenuRadioGroup value={sort} onValueChange={(value) => setSort(value as SubscriptionSort)}>
                    <DropdownMenuRadioItem value="count">{t('mail:subscriptionSortByCount')}</DropdownMenuRadioItem>
                    <DropdownMenuRadioItem value="recent">{t('mail:subscriptionSortByRecent')}</DropdownMenuRadioItem>
                  </DropdownMenuRadioGroup>
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          </>
        )}
      </div>

      <div className="flex shrink-0 flex-col gap-2 px-3 pb-2">
        <Tabs value={tab} onValueChange={(value) => { setTab(value as SubscriptionTab); exitSelection() }}>
          <TabsList aria-label={t('mail:subscriptionFilterLabel')} className="w-full">
            <TabsTrigger value="active" className="flex-1 tabular-nums">
              {t('mail:subscriptionTabActive', { count: activeCount })}
            </TabsTrigger>
            <TabsTrigger value="unsubscribed" className="flex-1 tabular-nums">
              {t('mail:subscriptionTabUnsubscribed', { count: unsubscribedCount })}
            </TabsTrigger>
          </TabsList>
        </Tabs>
        <div className="relative">
          <HugeiconsIcon
            icon={Search01Icon}
            aria-hidden="true"
            className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            type="search"
            value={keyword}
            onChange={(event) => setKeyword(event.target.value)}
            placeholder={t('mail:subscriptionSearchPlaceholder')}
            aria-label={t('mail:subscriptionSearchPlaceholder')}
            className="h-8 border-0 bg-muted/60 pl-8 text-xs shadow-none focus-visible:ring-1"
          />
        </div>
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {query.isError ? (
          <div className="px-2 py-6">
            <ErrorNotice
              message={t('mail:subscriptionLoadFailed')}
              detail={errorText(query.error)}
              actionLabel={t('mail:retry')}
              onAction={() => void query.refetch()}
              actionDisabled={query.isFetching}
            />
          </div>
        ) : query.isPending && !query.data ? (
          showSkeleton ? (
            <div className="flex flex-col gap-2 px-2 py-2" aria-busy="true">
              {Array.from({ length: 5 }, (_, index) => (
                <div key={index} className="flex items-center gap-3 rounded-lg px-2 py-2">
                  <Skeleton className="size-8 rounded-full" />
                  <div className="flex flex-1 flex-col gap-1.5">
                    <Skeleton className="h-3.5 w-32" />
                    <Skeleton className="h-3 w-48" />
                  </div>
                </div>
              ))}
            </div>
          ) : (
            <div className="min-h-0 flex-1" />
          )
        ) : visibleItems.length === 0 ? (
          <Empty className="py-12">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <HugeiconsIcon icon={News01Icon} />
              </EmptyMedia>
              <EmptyTitle>
                {keyword.trim()
                  ? t('mail:subscriptionEmptyFiltered')
                  : tab === 'active'
                    ? t('mail:subscriptionEmptyActive')
                    : t('mail:subscriptionEmptyUnsubscribed')}
              </EmptyTitle>
              <EmptyDescription>
                {keyword.trim()
                  ? t('mail:subscriptionEmptyFilteredHint')
                  : t('mail:subscriptionEmptyHint')}
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <ul className="flex flex-col gap-0.5" role="list">
            {visibleItems.map((item) => {
              const key = subscriptionKey(item)
              const picked = selectedKeys.has(key)
              const activeRow = Boolean(selectedEmailId && item.sampleEmailId === selectedEmailId)
              const account = accountsById.get(item.accountId)
              const badge = capabilityBadge(item)
              const hasUnsub = Boolean(item.capabilities.webUrl || item.capabilities.mailtoUrl)
              const display = item.senderName?.trim() || item.senderAddress
              return (
                <li key={key}>
                  <div
                    role="button"
                    tabIndex={0}
                    data-subscription-key={key}
                    aria-pressed={selecting ? picked : activeRow}
                    onClick={(event) => {
                      if (!event.currentTarget.contains(event.target as Node)) return
                      const targetEl = event.target instanceof Element ? event.target : null
                      if (
                        targetEl
                        && targetEl !== event.currentTarget
                        && targetEl.closest('button, a, input, [role="button"]') !== event.currentTarget
                      ) {
                        return
                      }
                      const selection = window.getSelection()?.toString()
                      if (selection) return
                      if (selecting) {
                        toggleKey(key)
                      } else {
                        onSelectSubscription(item)
                      }
                    }}
                    onKeyDown={(event) => {
                      if (event.target !== event.currentTarget) return
                      if (event.key === 'Enter' || event.key === ' ') {
                        event.preventDefault()
                        if (selecting) toggleKey(key)
                        else onSelectSubscription(item)
                      }
                    }}
                    className={cn(
                      'group flex cursor-pointer items-start gap-2.5 rounded-lg px-2.5 py-2.5 text-left transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                      picked
                        ? 'bg-primary/12'
                        : activeRow
                          ? 'bg-mail-row-selected'
                          : 'hover:bg-foreground/5',
                    )}
                  >
                    <button
                      type="button"
                      aria-label={picked ? t('mail:subscriptionDeselectItem', { name: display }) : t('mail:subscriptionSelectItem', { name: display })}
                      onClick={(event) => {
                        event.stopPropagation()
                        toggleKey(key)
                      }}
                      className={cn(
                        'mt-0.5 shrink-0 rounded-full focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none',
                        picked && 'ring-2 ring-primary ring-offset-1 ring-offset-mail-list',
                      )}
                    >
                      <SenderAvatar sender={{ name: item.senderName, address: item.senderAddress }} accountId={item.accountId} size="sm" />
                    </button>

                    <div className="flex min-w-0 flex-1 flex-col gap-1">
                      <div className="flex min-w-0 items-center justify-between gap-2">
                        <span className="flex min-w-0 items-center gap-1.5">
                          {showAccountMeta && account?.color && (
                            <AccountBar color={account.color} title={account.displayName} className="h-3 w-[2px]" />
                          )}
                          <span className="truncate text-sm font-medium text-foreground select-text">{display}</span>
                        </span>
                        {item.latestReceivedAt && (
                          <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">
                            {formatListTime(item.latestReceivedAt)}
                          </span>
                        )}
                      </div>

                      <div className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                        <span className="truncate select-text">{item.senderAddress}</span>
                        {showAccountMeta && account && (
                          <span className="shrink-0 truncate text-[11px] opacity-80">· {account.displayName}</span>
                        )}
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                        <span className="tabular-nums">
                          {t('mail:subscriptionStats', {
                            total: item.totalCount,
                            unread: item.unreadCount,
                            recent: item.recent30dCount,
                          })}
                        </span>
                        {badge && (
                          <span className={cn('rounded-full px-1.5 py-0.5 text-[10px] leading-none font-medium', badge.className)}>
                            {badge.label}
                          </span>
                        )}
                        {item.state === 'unsubscribed' && item.resumedAfterUnsubscribe && (
                          <span className="rounded-full bg-amber-500/15 px-1.5 py-0.5 text-[10px] leading-none font-medium text-amber-700 dark:text-amber-300">
                            {t('mail:subscriptionResumedBadge')}
                          </span>
                        )}
                      </div>

                      {!selecting && (
                        <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                          {item.state === 'active' ? (
                            hasUnsub ? (
                              <UnsubscribeButton
                                key={key}
                                client={client}
                                accountId={item.accountId}
                                unsubscribe={{
                                  webUrl: item.capabilities.webUrl,
                                  mailtoUrl: item.capabilities.mailtoUrl,
                                  oneClick: item.capabilities.oneClick,
                                }}
                                senderAddress={item.senderAddress}
                                senderName={item.senderName}
                                emailId={item.unsubscribeEmailId ?? item.sampleEmailId ?? undefined}
                                onMailto={onMailto}
                                onBlockSender={onBlockSender}
                                onCleanedUp={onCleanedUp ? (action, aid, addr) => onCleanedUp(action, [{ accountId: aid, senderAddress: addr }]) : undefined}
                                label={item.capabilities.oneClick && !item.capabilities.webIsHttp
                                  ? t('mail:unsubscribeOneClickConfirm')
                                  : t('mail:unsubscribe')}
                                className="bg-muted/80 px-2 py-0.5 text-[11px] font-medium text-foreground/85 hover:bg-muted"
                              />
                            ) : (
                              <button
                                type="button"
                                onClick={(event) => {
                                  event.stopPropagation()
                                  handleStateToggle(item, 'unsubscribed')
                                }}
                                className="rounded bg-muted/80 px-2 py-0.5 text-[11px] font-medium text-foreground/85 transition-colors hover:bg-muted"
                              >
                                {t('mail:subscriptionMarkUnsubscribed')}
                              </button>
                            )
                          ) : (
                            <>
                              <button
                                type="button"
                                onClick={(event) => {
                                  event.stopPropagation()
                                  handleStateToggle(item, 'active')
                                }}
                                className="rounded bg-muted/80 px-2 py-0.5 text-[11px] font-medium text-foreground/85 transition-colors hover:bg-muted"
                              >
                                {t('mail:subscriptionRestoreActive')}
                              </button>
                              {item.resumedAfterUnsubscribe && (
                                <button
                                  type="button"
                                  disabled={item.isBlocked}
                                  onClick={(event) => {
                                    event.stopPropagation()
                                    handleBlock(item.senderAddress)
                                  }}
                                  className="inline-flex items-center gap-1 rounded bg-amber-500/15 px-2 py-0.5 text-[11px] font-medium text-amber-800 transition-colors hover:bg-amber-500/25 disabled:opacity-60 dark:text-amber-200"
                                >
                                  <HugeiconsIcon icon={UnavailableIcon} className="size-3" aria-hidden="true" />
                                  <span>{item.isBlocked ? t('mail:senderBlockedShort') : t('mail:blockSender')}</span>
                                </button>
                              )}
                            </>
                          )}
                        </div>
                      )}
                    </div>
                  </div>
                </li>
              )
            })}
          </ul>
        )}
      </div>

      <BatchUnsubscribeDialog
        client={client}
        open={batchOpen}
        onOpenChange={setBatchOpen}
        items={selectedItems}
        onMailto={onMailto}
        onBlockSender={onBlockSender}
        onCleanedUp={onCleanedUp}
        onCompleted={exitSelection}
      />
    </div>
  )
}
