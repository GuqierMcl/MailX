import type { ReactElement, ReactNode } from 'react'
import { ContextMenu as ContextMenuPrimitive } from '@base-ui/react/context-menu'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon, MailOpen01Icon } from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
} from '@/components/ui/context-menu'
import { t } from '@/i18n'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'

export type MarkAllReadMenuAction = {
  enabled: boolean
  onTrigger: () => void
}

type FolderContextMenuProps = {
  /** Target name for the menu's accessible label. */
  label: string
  /** Opens this folder or view; omitted for non-selectable container nodes. */
  onOpen?: () => void
  /** Marks all unread mail in this scope (including subfolders) as read. */
  markAllRead?: MarkAllReadMenuAction
  /** Folder management items (create subfolder, rename, delete, empty Trash/Junk, local import/export). */
  folderActions?: ReactNode
  /** Extra items shown only for folders inside the local container. */
  localActions?: ReactNode
  children: ReactElement
}

/** Right-click / menu-key actions for a sidebar folder, unified view, or rail inbox button. */
export function FolderContextMenu({
  label,
  onOpen,
  markAllRead,
  folderActions,
  localActions,
  children,
}: FolderContextMenuProps) {
  useTranslation()
  const hasPrimary = Boolean(onOpen || markAllRead)
  const extraActions = folderActions ?? localActions
  if (!hasPrimary && !extraActions) return children

  return (
    <ContextMenuPrimitive.Root>
      <ContextMenuPrimitive.Trigger
        render={children}
        onContextMenu={(event) => { anchorContextMenuAt(event, event.currentTarget) }}
      />
      <ContextMenuContent aria-label={t('mail:folderMenu.label', { label })} className="min-w-44">
        {onOpen && (
          <ContextMenuItem onClick={onOpen}>
            <HugeiconsIcon icon={ArrowRight01Icon} />
            {t('mail:folderMenu.open')}
          </ContextMenuItem>
        )}
        {markAllRead && (
          <ContextMenuItem disabled={!markAllRead.enabled} onClick={markAllRead.onTrigger}>
            <HugeiconsIcon icon={MailOpen01Icon} />
            {t('mail:folderMenu.markAllRead')}
          </ContextMenuItem>
        )}
        {hasPrimary && extraActions && <ContextMenuSeparator />}
        {extraActions}
      </ContextMenuContent>
    </ContextMenuPrimitive.Root>
  )
}
