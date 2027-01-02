import type { ReactElement } from 'react'
import { writeClipboardText } from '@/lib/clipboard'
import { ContextMenu as ContextMenuPrimitive } from '@base-ui/react/context-menu'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Cancel01Icon,
  Copy01Icon,
  Folder01Icon,
  Layers01Icon,
  MailOpen01Icon,
  Notification03Icon,
  NotificationOff03Icon,
  PaintBoardIcon,
  PencilEdit02Icon,
  RefreshIcon,
  Settings01Icon,
  Unlink04Icon,
  ViewIcon,
  ViewOffSlashIcon,
} from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import type { Account, AccountGroup, AccountSyncState } from '@/generated/accounts'
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuRadioGroup,
  ContextMenuRadioItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from '@/components/ui/context-menu'
import { toast } from '@/components/ui/toast'
import { ACCOUNT_COLORS } from '@/features/accounts/account-color'
import { AccountBar } from '@/features/accounts/account-mark'
import { canSend } from '@/features/accounts/account-status'
import { openIntent, type OpenIntent } from '@/features/outbox/use-compose'
import { t } from '@/i18n'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'
import type { MarkAllReadMenuAction } from './folder-context-menu'

export type AccountGroupContextMenuConfig = {
  groups: readonly AccountGroup[]
  currentGroupId: string | null
  canAutoGroup: boolean
  canCreateGroup?: boolean
  onMoveToGroup: (account: Account, targetGroupId: string | null) => void
  onCreateGroupWithAccount: (account: Account) => void
  onGroupByProvider: () => void
  onCollapseCurrentGroup?: () => void
  onEditCurrentGroup?: () => void
  onDissolveCurrentGroup?: () => void
  onDissolveAllGroups?: () => void
}

type AccountContextMenuProps = {
  account: Account
  sync: AccountSyncState | undefined
  onRefresh: (accountId: string) => Promise<void>
  onMoveHistory?: () => void
  onCompose: (intent?: OpenIntent) => void
  onOpenAccounts: (accountId?: string) => void
  onChangeAccountColor?: (account: Account, color: string | null) => Promise<void>
  accountGroupMenu?: AccountGroupContextMenuConfig
  notificationsEnabled?: boolean
  mutedAccountIds?: readonly string[]
  onToggleAccountMute?: (account: Account, muted: boolean) => void
  onCreateFolder?: (account: Account) => void
  hiddenFolderCount?: number
  showingHiddenFolders?: boolean
  onToggleHiddenFolders?: () => void
  hasCustomFolderOrder?: boolean
  onResetFolderOrder?: (account: Account) => void
  markAllRead?: MarkAllReadMenuAction
  children: ReactElement
}

/** Right-click / menu-key actions for one account row in the sidebar or folded icon rail. */
export function AccountContextMenu({
  account,
  sync,
  onRefresh,
  onMoveHistory,
  onCompose,
  onOpenAccounts,
  onChangeAccountColor,
  accountGroupMenu,
  notificationsEnabled = true,
  mutedAccountIds,
  onToggleAccountMute,
  onCreateFolder,
  hiddenFolderCount = 0,
  showingHiddenFolders = false,
  onToggleHiddenFolders,
  hasCustomFolderOrder = false,
  onResetFolderOrder,
  markAllRead,
  children,
}: AccountContextMenuProps) {
  useTranslation()
  const syncing = sync?.phase === 'syncing'
  const isLocalAccount = account.authentication.kind === 'local'
  const isMuted = Boolean(mutedAccountIds?.includes(account.id))

  const copyAddress = async () => {
    if (await writeClipboardText(account.emailAddress)) toast.success(t('mail:accountMenu.addressCopied'))
    else toast.error(t('mail:accountMenu.copyFailed'))
  }

  return (
    <ContextMenuPrimitive.Root>
      <ContextMenuPrimitive.Trigger
        render={children}
        onContextMenu={(event) => { anchorContextMenuAt(event, event.currentTarget) }}
      />
      <ContextMenuContent aria-label={t('mail:accountMenu.label', { label: account.displayName })} className="min-w-44">
        <ContextMenuItem disabled={syncing} onClick={() => { void onRefresh(account.id).catch(() => undefined) }}>
          <HugeiconsIcon icon={RefreshIcon} className={syncing ? 'animate-spin motion-reduce:animate-none' : undefined} />
          {syncing ? t('mail:accountMenu.syncing') : t('mail:accountMenu.syncNow')}
        </ContextMenuItem>
        {onMoveHistory && !isLocalAccount && !('pop3' in account) && (
          <ContextMenuItem onClick={onMoveHistory}>
            <HugeiconsIcon icon={MailOpen01Icon} />
            {t('mail:moveHistory')}
          </ContextMenuItem>
        )}
        {markAllRead && (
          <ContextMenuItem disabled={!markAllRead.enabled} onClick={markAllRead.onTrigger}>
            <HugeiconsIcon icon={MailOpen01Icon} />
            {t('mail:folderMenu.markAllRead')}
          </ContextMenuItem>
        )}
        <ContextMenuItem disabled={!canSend(account)} onClick={(event) => onCompose({ ...openIntent(event), accountId: account.id })}>
          <HugeiconsIcon icon={PencilEdit02Icon} />
          {t('mail:accountMenu.composeFrom')}
        </ContextMenuItem>
        {onCreateFolder && (
          <ContextMenuItem onClick={() => onCreateFolder(account)}>
            <HugeiconsIcon icon={Add01Icon} />
            {t('mail:accountMenu.newFolder')}
          </ContextMenuItem>
        )}
        {hiddenFolderCount > 0 && onToggleHiddenFolders && (
          <ContextMenuItem onClick={onToggleHiddenFolders}>
            <HugeiconsIcon icon={showingHiddenFolders ? ViewOffSlashIcon : ViewIcon} />
            {showingHiddenFolders
              ? t('mail:folderMenu.hideHiddenFolders', { count: hiddenFolderCount })
              : t('mail:folderMenu.showHiddenFolders', { count: hiddenFolderCount })}
          </ContextMenuItem>
        )}
        {hasCustomFolderOrder && onResetFolderOrder && (
          <ContextMenuItem onClick={() => onResetFolderOrder(account)}>
            <HugeiconsIcon icon={RefreshIcon} />
            {t('mail:accountMenu.resetFolderOrder')}
          </ContextMenuItem>
        )}
        <ContextMenuSeparator />
        <ContextMenuItem onClick={copyAddress}>
          <HugeiconsIcon icon={Copy01Icon} />
          {t('mail:accountMenu.copyAddress')}
        </ContextMenuItem>
        {onChangeAccountColor && (
          <ContextMenuSub>
            <ContextMenuSubTrigger>
              <HugeiconsIcon icon={PaintBoardIcon} />
              {t('mail:accountMenu.color')}
            </ContextMenuSubTrigger>
            <ContextMenuSubContent className="min-w-36">
              <ContextMenuRadioGroup
                value={account.color ?? ''}
                onValueChange={(value) => {
                  const next = typeof value === 'string' && value.length > 0 ? value : null
                  void onChangeAccountColor(account, next)
                }}
              >
                {ACCOUNT_COLORS.map((color) => (
                  <ContextMenuRadioItem key={color.value} value={color.value}>
                    <AccountBar color={color.value} className="h-3.5 w-[3px]" />
                    {color.name}
                  </ContextMenuRadioItem>
                ))}
                <ContextMenuSeparator />
                <ContextMenuRadioItem value="">
                  <HugeiconsIcon icon={Cancel01Icon} className="text-muted-foreground" />
                  {t('accounts:noColor')}
                </ContextMenuRadioItem>
              </ContextMenuRadioGroup>
            </ContextMenuSubContent>
          </ContextMenuSub>
        )}
        {accountGroupMenu && !isLocalAccount && (
          <ContextMenuSub>
            <ContextMenuSubTrigger>
              <HugeiconsIcon icon={Folder01Icon} />
              {t('mail:accountGroupSubmenu')}
            </ContextMenuSubTrigger>
            <ContextMenuSubContent className="min-w-44">
              {accountGroupMenu.groups.length > 0 && (
                <>
                  <ContextMenuRadioGroup
                    value={accountGroupMenu.currentGroupId ?? ''}
                    onValueChange={(value) => {
                      const target = typeof value === 'string' && value.length > 0 ? value : null
                      if (target === accountGroupMenu.currentGroupId) return
                      accountGroupMenu.onMoveToGroup(account, target)
                    }}
                  >
                    {accountGroupMenu.groups.map((group) => (
                      <ContextMenuRadioItem key={group.id} value={group.id}>
                        <AccountBar color={group.color ?? null} className="h-3.5 w-[3px]" />
                        <span className="truncate">{group.name}</span>
                      </ContextMenuRadioItem>
                    ))}
                    <ContextMenuSeparator />
                    <ContextMenuRadioItem value="">
                      <HugeiconsIcon icon={Cancel01Icon} className="text-muted-foreground" />
                      {t('mail:accountGroupUngroupedOption')}
                    </ContextMenuRadioItem>
                  </ContextMenuRadioGroup>
                  <ContextMenuSeparator />
                </>
              )}
              <ContextMenuItem
                disabled={accountGroupMenu.canCreateGroup === false}
                onClick={() => accountGroupMenu.onCreateGroupWithAccount(account)}
              >
                <HugeiconsIcon icon={Add01Icon} />
                {t('mail:accountGroupNewWithAccount')}
              </ContextMenuItem>
              {accountGroupMenu.currentGroupId !== null && (
                accountGroupMenu.onCollapseCurrentGroup
                || accountGroupMenu.onEditCurrentGroup
                || accountGroupMenu.onDissolveCurrentGroup
                || accountGroupMenu.onDissolveAllGroups
              ) && (
                <>
                  <ContextMenuSeparator />
                  {accountGroupMenu.onCollapseCurrentGroup && (
                    <ContextMenuItem onClick={accountGroupMenu.onCollapseCurrentGroup}>
                      <HugeiconsIcon icon={Folder01Icon} />
                      {t('mail:accountGroupCollapseThis')}
                    </ContextMenuItem>
                  )}
                  {accountGroupMenu.onEditCurrentGroup && (
                    <ContextMenuItem onClick={accountGroupMenu.onEditCurrentGroup}>
                      <HugeiconsIcon icon={PencilEdit02Icon} />
                      {t('mail:accountGroupEdit')}
                    </ContextMenuItem>
                  )}
                  {accountGroupMenu.onDissolveCurrentGroup && (
                    <ContextMenuItem onClick={accountGroupMenu.onDissolveCurrentGroup}>
                      <HugeiconsIcon icon={Unlink04Icon} />
                      {t('mail:accountGroupDissolve')}
                    </ContextMenuItem>
                  )}
                  {accountGroupMenu.onDissolveAllGroups && (
                    <ContextMenuItem onClick={accountGroupMenu.onDissolveAllGroups}>
                      <HugeiconsIcon icon={Unlink04Icon} />
                      {t('mail:accountGroupDissolveAll')}
                    </ContextMenuItem>
                  )}
                </>
              )}
              {accountGroupMenu.groups.length === 0 && (
                <ContextMenuItem
                  disabled={!accountGroupMenu.canAutoGroup}
                  onClick={accountGroupMenu.onGroupByProvider}
                >
                  <HugeiconsIcon icon={Layers01Icon} />
                  {t('mail:accountGroupByProvider')}
                </ContextMenuItem>
              )}
            </ContextMenuSubContent>
          </ContextMenuSub>
        )}
        {onToggleAccountMute && !isLocalAccount && (
          <ContextMenuItem
            disabled={!notificationsEnabled}
            onClick={() => onToggleAccountMute(account, !isMuted)}
          >
            <HugeiconsIcon icon={isMuted ? Notification03Icon : NotificationOff03Icon} />
            {isMuted
              ? t('mail:accountMenu.unmuteNotifications')
              : t('mail:accountMenu.muteNotifications')}
          </ContextMenuItem>
        )}
        <ContextMenuSeparator />
        <ContextMenuItem onClick={() => onOpenAccounts(account.id)}>
          <HugeiconsIcon icon={Settings01Icon} />
          {t('mail:accountMenu.settings')}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenuPrimitive.Root>
  )
}
