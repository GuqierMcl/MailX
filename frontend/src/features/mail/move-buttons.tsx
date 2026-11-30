import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { FolderExportIcon, InboxIcon } from '@hugeicons/core-free-icons'
import type { EmailSummary } from '@/generated/accounts'
import { IconButton } from '@/components/icon-button'
import { t } from '@/i18n'
import type { MoveMenu } from './email-menu-actions'

/**
 * The reader toolbar's move actions for the open message: "move back to
 * inbox" in Trash, and "move to…" wherever the message can move.
 */
export function MoveButtons({ summary, moving }: { summary: EmailSummary | null; moving?: MoveMenu }) {
  useTranslation()
  if (!moving?.onMove || summary?.localOnly) return null
  const toInbox = summary && moving.onMoveToInbox && moving.canMoveToInbox?.(summary)
  return (
    <>
      {toInbox && (
        <IconButton label={t('mail:moveToInbox')} onClick={() => moving.onMoveToInbox?.(summary)}>
          <HugeiconsIcon icon={InboxIcon} />
        </IconButton>
      )}
      <IconButton
        label={t('mail:moveTo')}
        disabled={!summary || !moving.canMove?.(summary)}
        onClick={() => summary && moving.onMove?.(summary)}
      >
        <HugeiconsIcon icon={FolderExportIcon} />
      </IconButton>
    </>
  )
}
