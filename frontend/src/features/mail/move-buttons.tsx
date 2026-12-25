import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import { FolderExportIcon, InboxIcon } from '@hugeicons/core-free-icons'
import type { EmailSummary } from '@/generated/accounts'
import { IconButton } from '@/components/icon-button'
import { t } from '@/i18n'
import type { MoveMenu } from './email-menu-actions'

/**
 * The reader toolbar's inline move actions for the open message: "move back
 * to inbox" in Trash/Junk and "move to…" wherever the message can move.
 * Lower-frequency local backup/export actions live in the toolbar's `···` menu.
 */
export function MoveButtons({
  summary,
  moving,
  isConversation = false,
  allowLocalSummary,
}: {
  summary: EmailSummary | null
  moving?: MoveMenu
  isConversation?: boolean
  allowLocalSummary?: boolean
}) {
  useTranslation()
  const allow = Boolean(summary && (allowLocalSummary ?? !summary.localOnly))
  const toInbox = Boolean(allow && summary && moving?.onMoveToInbox && moving.canMoveToInbox?.(summary))
  const canMove = Boolean(allow && summary && moving?.onMove)
  if (!canMove && !toInbox) return null
  return (
    <>
      {toInbox && summary && (
        <IconButton label={t('mail:moveToInbox')} onClick={() => moving?.onMoveToInbox?.(summary)}>
          <HugeiconsIcon icon={InboxIcon} />
        </IconButton>
      )}
      {canMove && (
        <IconButton
          label={t(isConversation ? 'mail:moveConversationTo' : 'mail:moveTo')}
          disabled={!summary || !moving?.canMove?.(summary)}
          onClick={() => summary && moving?.onMove?.(summary)}
        >
          <HugeiconsIcon icon={FolderExportIcon} />
        </IconButton>
      )}
    </>
  )
}
