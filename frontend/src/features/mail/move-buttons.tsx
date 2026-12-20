import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { File01Icon, Folder01Icon, FolderExportIcon, InboxIcon } from '@hugeicons/core-free-icons'
import type { EmailSummary } from '@/generated/accounts'
import { IconButton } from '@/components/icon-button'
import { t } from '@/i18n'
import type { MoveMenu } from './email-menu-actions'

/**
 * The reader toolbar's move and save actions for the open message: "move back
 * to inbox" in Trash, "move to…" wherever the message can move, and "save to
 * local folder…" wherever a copy can be kept on this device.
 */
export function MoveButtons({ summary, moving, showLabel = false }: { summary: EmailSummary | null; moving?: MoveMenu; showLabel?: boolean }) {
  useTranslation()
  const canMove = Boolean(moving?.onMove && summary && !summary.localOnly)
  const canSave = Boolean(summary && moving?.onSaveToLocal && (moving.canSaveToLocal?.(summary) ?? true))
  const canExport = Boolean(summary && moving?.onExportLocal && moving.canExportLocal?.(summary))
  if (!canMove && !canSave && !canExport) return null
  const toInbox = summary && moving?.onMoveToInbox && moving.canMoveToInbox?.(summary)
  return (
    <>
      {toInbox && (
        <IconButton label={t('mail:moveToInbox')} showLabel={showLabel} onClick={() => moving?.onMoveToInbox?.(summary)}>
          <HugeiconsIcon icon={InboxIcon} />
        </IconButton>
      )}
      {canMove && (
        <IconButton
          label={t('mail:moveTo')}
          showLabel={showLabel}
          disabled={!summary || !moving?.canMove?.(summary)}
          onClick={() => summary && moving?.onMove?.(summary)}
        >
          <HugeiconsIcon icon={FolderExportIcon} />
        </IconButton>
      )}
      {canSave && (
        <IconButton label={t('mail:saveToLocal')} showLabel={showLabel} onClick={() => summary && moving?.onSaveToLocal?.(summary)}>
          <HugeiconsIcon icon={Folder01Icon} />
        </IconButton>
      )}
      {canExport && (
        <IconButton label={t('mail:exportEml')} showLabel={showLabel} onClick={() => summary && moving?.onExportLocal?.(summary)}>
          <HugeiconsIcon icon={File01Icon} />
        </IconButton>
      )}
    </>
  )
}
