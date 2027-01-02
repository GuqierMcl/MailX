import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useRef } from 'react'
import type { Account } from '@/generated/accounts'
import { Dialog, DialogContent, DialogDescription } from '@/components/ui/dialog'
import type { MailxClient } from '@/lib/mailx-client'
import { AddAccountFlow, type AddAccountFlowHandle } from './add-account-flow'

type AddAccountDialogProps = {
  client: MailxClient
  open: boolean
  /** Existing accounts, so the suggested color differs from theirs. */
  accounts: Account[]
  onClose: () => void
  /** Called once with the saved account; the caller decides where to go next. */
  onCreated: (account: Account) => void
  /** Called when batch import finishes (or closes after creating >= 1 account). */
  onBatchFinished?: (accounts: Account[]) => void
}

/**
 * Adding an account as a short guided dialog: pick a method, connect, then name
 * it. Wraps the shared `AddAccountFlow` also embedded in first-run onboarding.
 */
export function AddAccountDialog({ client, open, accounts, onClose, onCreated, onBatchFinished }: AddAccountDialogProps) {
  useTranslation()
  const flowRef = useRef<AddAccountFlowHandle>(null)

  return (
    <Dialog open={open} onOpenChange={(next) => {
      if (!next) {
        if (flowRef.current) flowRef.current.requestClose(onClose)
        else onClose()
      }
    }}>
      <DialogContent className="flex h-[min(680px,calc(100dvh-4rem))] flex-col gap-0 overflow-hidden rounded-2xl bg-(--settings-canvas) p-0 md:max-w-[660px]">
        <DialogDescription className="sr-only">{t('accounts:addAccountDescription')}</DialogDescription>
        <AddAccountFlow
          ref={flowRef}
          client={client}
          active={open}
          accounts={accounts}
          onCreated={onCreated}
          onBatchFinished={onBatchFinished}
        />
      </DialogContent>
    </Dialog>
  )
}
