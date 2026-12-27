import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import type { Folder, SelectedEmail } from '@/generated/accounts'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Checkbox } from '@/components/ui/checkbox'
import { deletesForGood } from './use-delete-email'

export type DeleteConversationChoice = {
  includeSent: boolean
  rememberChoice: boolean
}

type DeleteConversationDialogProps = {
  open: boolean
  /** Incremented per prompt so checkbox state resets cleanly on each open. */
  promptKey: number
  multipleConversations?: boolean
  primaryTargets: readonly SelectedEmail[]
  sentTargets: readonly SelectedEmail[]
  folders: Folder[]
  onCancel: () => void
  onConfirm: (choice: DeleteConversationChoice) => void
}

function DeleteConversationDialogBody({
  multipleConversations = false,
  primaryTargets,
  sentTargets,
  folders,
  onConfirm,
}: Omit<DeleteConversationDialogProps, 'open' | 'promptKey' | 'onCancel'>) {
  useTranslation()
  const includeSentId = useId()
  const rememberId = useId()
  const [includeSent, setIncludeSent] = useState(false)
  const [rememberChoice, setRememberChoice] = useState(false)

  const activeTargets = includeSent ? [...primaryTargets, ...sentTargets] : primaryTargets
  const localCopyCount = activeTargets.filter((item) => item.localOnly).length
  const serverPermanentCount = activeTargets.filter((item) => !item.localOnly && deletesForGood(item, folders)).length
  const totalIrreversible = localCopyCount + serverPermanentCount
  const allPermanent = activeTargets.length > 0 && totalIrreversible >= activeTargets.length

  return (
    <AlertDialogContent>
      <AlertDialogHeader>
        <AlertDialogTitle>
          {multipleConversations ? t('mail:deleteConversationsWithSentTitle') : t('mail:deleteConversationWithSentTitle')}
        </AlertDialogTitle>
        <AlertDialogDescription>
          {t('mail:deleteConversationWithSentDescription')}
        </AlertDialogDescription>
      </AlertDialogHeader>

      <div className="flex flex-col gap-3 py-1">
        <div className="flex flex-col gap-1.5">
          <label htmlFor={includeSentId} className="flex cursor-pointer items-start gap-2.5 text-sm leading-snug">
            <Checkbox
              id={includeSentId}
              className="mt-0.5"
              checked={includeSent}
              onCheckedChange={(checked) => setIncludeSent(checked === true)}
            />
            <span>
              {multipleConversations
                ? t('mail:deleteConversationsIncludeSent', { count: sentTargets.length })
                : t('mail:deleteConversationIncludeSent', { count: sentTargets.length })}
            </span>
          </label>
          {totalIrreversible > 0 && (
            <p className={`${includeSent ? 'pl-6.5 ' : ''}text-xs leading-relaxed text-amber-600 dark:text-amber-400`}>
              {serverPermanentCount === 0
                ? t('mail:deleteConversationLocalSentNote', { count: localCopyCount })
                : t('mail:deleteConversationPermanentNote', { count: totalIrreversible })}
            </p>
          )}
        </div>

        <label htmlFor={rememberId} className="flex cursor-pointer items-start gap-2.5 text-sm leading-snug">
          <Checkbox
            id={rememberId}
            className="mt-0.5"
            checked={rememberChoice}
            onCheckedChange={(checked) => setRememberChoice(checked === true)}
          />
          <span className="flex flex-col gap-0.5">
            <span>{t('mail:deleteConversationRememberChoice')}</span>
            <span className="text-xs text-muted-foreground">{t('mail:deleteConversationRememberHint')}</span>
          </span>
        </label>
      </div>

      <AlertDialogFooter>
        <AlertDialogCancel>{t('mail:cancel')}</AlertDialogCancel>
        <AlertDialogAction variant="destructive" onClick={() => onConfirm({ includeSent, rememberChoice })}>
          {allPermanent ? t('mail:deleteForGoodConfirm') : t('mail:deleteConversationConfirm')}
        </AlertDialogAction>
      </AlertDialogFooter>
    </AlertDialogContent>
  )
}

/**
 * Prompts when deleting a conversation outside Sent that contains Sent replies,
 * letting the user optionally include those Sent messages and save their choice.
 */
export function DeleteConversationDialog({ open, promptKey, onCancel, ...bodyProps }: DeleteConversationDialogProps) {
  return (
    <AlertDialog open={open} onOpenChange={(next) => !next && onCancel()}>
      {open && <DeleteConversationDialogBody key={promptKey} {...bodyProps} />}
    </AlertDialog>
  )
}
