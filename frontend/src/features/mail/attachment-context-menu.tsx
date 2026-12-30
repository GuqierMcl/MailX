import type { ReactElement } from 'react'
import { useTranslation } from 'react-i18next'
import { ContextMenu as ContextMenuPrimitive } from '@base-ui/react/context-menu'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Attachment01Icon,
  Copy01Icon,
  Download04Icon,
  Folder01Icon,
  FolderExportIcon,
  Mail01Icon,
  SquareArrowUpRightIcon,
  ViewIcon,
} from '@hugeicons/core-free-icons'
import {
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
} from '@/components/ui/context-menu'
import { toast } from '@/components/ui/toast'
import { t } from '@/i18n'
import { anchorContextMenuAt } from '@/lib/context-menu-anchor'
import { writeClipboardText } from '@/lib/clipboard'
import { supports } from '@/lib/host/capabilities'
import type { MailxClient } from '@/lib/mailx-client'

/** Copies an attachment's full file name to the clipboard and announces it quietly. */
async function copyAttachmentFilename(client: MailxClient, rawFilename: string): Promise<void> {
  if (!rawFilename) return
  try {
    if (client.copyText) await client.copyText(rawFilename)
    else if (!(await writeClipboardText(rawFilename))) {
      toast.error(t('common:copyFailed'))
      return
    }
    toast.success(t('mail:attachmentFilenameCopied'))
  } catch {
    toast.error(t('common:copyFailed'))
  }
}

export type AttachmentContextMenuProps = {
  children: ReactElement
  client: MailxClient
  /** Raw filename from the attachment metadata; empty hides "Copy file name". */
  rawFilename: string
  onOpenChange?: (open: boolean) => void
  onPreview?: () => void
  onOpen?: () => void
  opening?: boolean
  onCopy?: () => void
  copying?: boolean
  directSave?: boolean
  onSave: (prompt?: boolean) => void
  saving?: boolean
  revealToken?: string | null
  onReveal?: (token: string) => void
  exportActions?: ReactElement
  onSaveAllZip?: () => void
  savingAllZip?: boolean
  onOpenSourceEmail?: () => void
}

/**
 * Right-click menu for attachment cards in the reader, header popover, context
 * inspector, and contact correspondence lists. Actions adapt to host capabilities
 * and never bypass the existing risk/decrypted-file confirmation dialogs.
 */
export function AttachmentContextMenu({
  children,
  client,
  rawFilename,
  onOpenChange,
  onPreview,
  onOpen,
  opening = false,
  onCopy,
  copying = false,
  directSave = false,
  onSave,
  saving = false,
  revealToken = null,
  onReveal,
  exportActions,
  onSaveAllZip,
  savingAllZip = false,
  onOpenSourceEmail,
}: AttachmentContextMenuProps) {
  useTranslation(['mail', 'contacts'])
  const hasPrimaryGroup = Boolean(onPreview || onOpen || onCopy)
  const canUseNativeSave = supports('nativeSaveDialog')
  const canReveal = Boolean(revealToken && onReveal && supports('revealInFileManager'))
  const hasUtilityGroup = Boolean(rawFilename || onOpenSourceEmail)

  return (
    <ContextMenuPrimitive.Root data-slot="context-menu" onOpenChange={onOpenChange}>
      <ContextMenuPrimitive.Trigger
        data-slot="context-menu-trigger"
        render={children}
        onContextMenu={(event) => {
          anchorContextMenuAt(event, event.currentTarget)
        }}
      />
      <ContextMenuContent className="min-w-44" aria-label={t('mail:attachments')}>
        {onPreview && (
          <ContextMenuItem onClick={onPreview}>
            <HugeiconsIcon icon={ViewIcon} />
            {t('mail:imagePreviewTitle')}
          </ContextMenuItem>
        )}
        {onOpen && (
          <ContextMenuItem disabled={opening} onClick={onOpen}>
            <HugeiconsIcon icon={SquareArrowUpRightIcon} />
            {onPreview ? t('mail:openWithDefaultApp') : t('mail:openAttachmentLabel')}
          </ContextMenuItem>
        )}
        {onCopy && (
          <ContextMenuItem disabled={copying} onClick={onCopy}>
            <HugeiconsIcon icon={Copy01Icon} />
            {t('mail:copyAttachmentLabel')}
          </ContextMenuItem>
        )}
        {hasPrimaryGroup && <ContextMenuSeparator />}
        {!canUseNativeSave ? (
          <ContextMenuItem disabled={saving} onClick={() => onSave(false)}>
            <HugeiconsIcon icon={Download04Icon} />
            {t('mail:downloadAttachment')}
          </ContextMenuItem>
        ) : directSave ? (
          <>
            <ContextMenuItem disabled={saving} onClick={() => onSave(false)}>
              <HugeiconsIcon icon={Download04Icon} />
              {t('mail:saveToDefaultFolder')}
            </ContextMenuItem>
            <ContextMenuItem disabled={saving} onClick={() => onSave(true)}>
              <HugeiconsIcon icon={Folder01Icon} />
              {t('mail:saveAsTo')}
            </ContextMenuItem>
          </>
        ) : (
          <ContextMenuItem disabled={saving} onClick={() => onSave(false)}>
            <HugeiconsIcon icon={Download04Icon} />
            {t('mail:saveTo')}
          </ContextMenuItem>
        )}
        {canReveal && revealToken && onReveal && (
          <ContextMenuItem onClick={() => onReveal(revealToken)}>
            <HugeiconsIcon icon={FolderExportIcon} />
            {t('mail:showInFolder')}
          </ContextMenuItem>
        )}
        {exportActions}
        {onSaveAllZip && (
          <ContextMenuItem disabled={savingAllZip} onClick={onSaveAllZip}>
            <HugeiconsIcon icon={Attachment01Icon} />
            {t('mail:saveAllZip')}
          </ContextMenuItem>
        )}
        {hasUtilityGroup && (
          <>
            <ContextMenuSeparator />
            {rawFilename && (
              <ContextMenuItem onClick={() => void copyAttachmentFilename(client, rawFilename)}>
                <HugeiconsIcon icon={Copy01Icon} />
                {t('mail:copyAttachmentFilename')}
              </ContextMenuItem>
            )}
            {onOpenSourceEmail && (
              <ContextMenuItem onClick={onOpenSourceEmail}>
                <HugeiconsIcon icon={Mail01Icon} />
                {t('contacts:openSourceEmail')}
              </ContextMenuItem>
            )}
          </>
        )}
      </ContextMenuContent>
    </ContextMenuPrimitive.Root>
  )
}
