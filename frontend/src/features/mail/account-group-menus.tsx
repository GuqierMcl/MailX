import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Cancel01Icon,
  Layers01Icon,
  MailOpen01Icon,
  PaintBoardIcon,
  PencilEdit02Icon,
  RefreshIcon,
  Unlink04Icon,
} from '@hugeicons/core-free-icons'
import type { AccountGroup } from '@/generated/accounts'
import {
  ContextMenuItem,
  ContextMenuRadioGroup,
  ContextMenuRadioItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from '@/components/ui/context-menu'
import {
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
} from '@/components/ui/dropdown-menu'
import { ACCOUNT_COLORS } from '@/features/accounts/account-color'
import { AccountBar } from '@/features/accounts/account-mark'
import { t } from '@/i18n'

export type AccountGroupMenuCallbacks = {
  group: AccountGroup
  memberCount: number
  syncing: boolean
  canMarkAllRead: boolean
  canAutoGroup: boolean
  canCreateGroup?: boolean
  onExpandGroup?: () => void
  onSyncGroup: () => void
  onMarkAllRead: () => void
  onEditGroup: () => void
  onChangeColor: (color: string | null) => void
  onCreateGroup: () => void
  onGroupByProvider: () => void
  onDissolveGroup: () => void
}

/** Shared context-menu items for one custom account group (sidebar & rail). */
export function AccountGroupContextMenuItems(props: AccountGroupMenuCallbacks) {
  useTranslation()
  return (
    <>
      {props.onExpandGroup && (
        <>
          <ContextMenuItem onClick={props.onExpandGroup}>
            <HugeiconsIcon icon={Layers01Icon} />
            {t('mail:accountGroupExpandThis')}
          </ContextMenuItem>
          <ContextMenuSeparator />
        </>
      )}
      <ContextMenuItem disabled={props.syncing || props.memberCount === 0} onClick={props.onSyncGroup}>
        <HugeiconsIcon icon={RefreshIcon} className={props.syncing ? 'animate-spin motion-reduce:animate-none' : undefined} />
        {t('mail:accountGroupSyncNow')}
      </ContextMenuItem>
      <ContextMenuItem disabled={!props.canMarkAllRead} onClick={props.onMarkAllRead}>
        <HugeiconsIcon icon={MailOpen01Icon} />
        {t('mail:accountGroupMarkAllRead')}
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem onClick={props.onEditGroup}>
        <HugeiconsIcon icon={PencilEdit02Icon} />
        {t('mail:accountGroupEdit')}
      </ContextMenuItem>
      <ContextMenuSub>
        <ContextMenuSubTrigger>
          <HugeiconsIcon icon={PaintBoardIcon} />
          {t('mail:accountGroupColorLabel')}
        </ContextMenuSubTrigger>
        <ContextMenuSubContent className="min-w-36">
          <ContextMenuRadioGroup
            value={props.group.color ?? ''}
            onValueChange={(value) => {
              const next = typeof value === 'string' && value.length > 0 ? value : null
              props.onChangeColor(next)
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
      <ContextMenuItem disabled={props.canCreateGroup === false} onClick={props.onCreateGroup}>
        <HugeiconsIcon icon={Add01Icon} />
        {t('mail:accountGroupNew')}
      </ContextMenuItem>
      <ContextMenuItem disabled={!props.canAutoGroup} onClick={props.onGroupByProvider}>
        <HugeiconsIcon icon={Layers01Icon} />
        {t('mail:accountGroupByProvider')}
      </ContextMenuItem>
      <ContextMenuSeparator />
      <ContextMenuItem onClick={props.onDissolveGroup}>
        <HugeiconsIcon icon={Unlink04Icon} />
        {t('mail:accountGroupDissolve')}
      </ContextMenuItem>
    </>
  )
}

/** Isomorphic dropdown-menu items for one custom account group's hover `···` button. */
export function AccountGroupDropdownMenuItems(props: AccountGroupMenuCallbacks) {
  useTranslation()
  return (
    <>
      <DropdownMenuItem disabled={props.syncing || props.memberCount === 0} onClick={props.onSyncGroup}>
        <HugeiconsIcon icon={RefreshIcon} className={props.syncing ? 'animate-spin motion-reduce:animate-none' : undefined} />
        {t('mail:accountGroupSyncNow')}
      </DropdownMenuItem>
      <DropdownMenuItem disabled={!props.canMarkAllRead} onClick={props.onMarkAllRead}>
        <HugeiconsIcon icon={MailOpen01Icon} />
        {t('mail:accountGroupMarkAllRead')}
      </DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuItem onClick={props.onEditGroup}>
        <HugeiconsIcon icon={PencilEdit02Icon} />
        {t('mail:accountGroupEdit')}
      </DropdownMenuItem>
      <DropdownMenuSub>
        <DropdownMenuSubTrigger>
          <HugeiconsIcon icon={PaintBoardIcon} />
          {t('mail:accountGroupColorLabel')}
        </DropdownMenuSubTrigger>
        <DropdownMenuSubContent className="min-w-36">
          <DropdownMenuRadioGroup
            value={props.group.color ?? ''}
            onValueChange={(value) => {
              const next = typeof value === 'string' && value.length > 0 ? value : null
              props.onChangeColor(next)
            }}
          >
            {ACCOUNT_COLORS.map((color) => (
              <DropdownMenuRadioItem key={color.value} value={color.value}>
                <AccountBar color={color.value} className="h-3.5 w-[3px]" />
                {color.name}
              </DropdownMenuRadioItem>
            ))}
            <DropdownMenuSeparator />
            <DropdownMenuRadioItem value="">
              <HugeiconsIcon icon={Cancel01Icon} className="text-muted-foreground" />
              {t('accounts:noColor')}
            </DropdownMenuRadioItem>
          </DropdownMenuRadioGroup>
        </DropdownMenuSubContent>
      </DropdownMenuSub>
      <DropdownMenuItem disabled={props.canCreateGroup === false} onClick={props.onCreateGroup}>
        <HugeiconsIcon icon={Add01Icon} />
        {t('mail:accountGroupNew')}
      </DropdownMenuItem>
      <DropdownMenuItem disabled={!props.canAutoGroup} onClick={props.onGroupByProvider}>
        <HugeiconsIcon icon={Layers01Icon} />
        {t('mail:accountGroupByProvider')}
      </DropdownMenuItem>
      <DropdownMenuSeparator />
      <DropdownMenuItem onClick={props.onDissolveGroup}>
        <HugeiconsIcon icon={Unlink04Icon} />
        {t('mail:accountGroupDissolve')}
      </DropdownMenuItem>
    </>
  )
}
