import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { Delayed } from '@/components/ui/delayed'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Spinner } from '@/components/ui/spinner'
import type { AiConnectionState, AiState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys } from '@/lib/query-client'
import { AiConnectFlow, type AiConnectStepKind } from './ai-connect-flow'
import { useAiState } from './ai-queries'

/** Adds a provider (pick, fill in, choose a model) or edits one (just the form). Mount it to open it; unmount to close. */
export function AiProviderDialog({ client, state, editing, onState, onClose }: {
  client: MailxClient
  state: AiState
  editing: AiConnectionState | null
  onState: (state: AiState) => void
  onClose: () => void
}) {
  useTranslation()
  const [step, setStep] = useState<AiConnectStepKind>(editing === null ? 'pick' : 'form')
  const title = editing ? t('settings:aiDialogEdit') : step === 'model' ? t('settings:aiDialogModel') : t('settings:aiDialogAdd')

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="flex max-h-[min(600px,calc(100dvh-4rem))] flex-col gap-4 overflow-hidden sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription className="sr-only">{t('settings:aiDialogDescription')}</DialogDescription>
        </DialogHeader>
        <AiConnectFlow
          client={client}
          state={state}
          editing={editing}
          mode="settings"
          onState={onState}
          onClose={onClose}
          onStepChange={setStep}
        />
      </DialogContent>
    </Dialog>
  )
}

/**
 * Standalone quick AI setup dialog opened from the Now page gentle prompt,
 * Cmd/Ctrl+J when unconfigured, or Command Palette "Connect AI".
 */
export function QuickAiSetupDialog({ client, open, onClose }: {
  client: MailxClient
  open: boolean
  onClose: () => void
}) {
  useTranslation()
  const queryClient = useQueryClient()
  const state = useAiState(client, open)
  const [step, setStep] = useState<AiConnectStepKind>('pick')
  const [wasOpen, setWasOpen] = useState(open)
  if (open !== wasOpen) {
    setWasOpen(open)
    if (open) setStep('pick')
  }

  const title = step === 'model' ? t('settings:aiDialogModel') : t('settings:aiDialogAdd')
  const publish = (next: AiState) => queryClient.setQueryData(aiKeys.state(), next)

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onClose()}>
      <DialogContent className="flex max-h-[min(640px,calc(100dvh-4rem))] flex-col gap-4 overflow-hidden sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription className="sr-only">{t('settings:aiDialogDescription')}</DialogDescription>
        </DialogHeader>
        {state.isPending ? (
          <Delayed><div className="flex justify-center py-10"><Spinner className="size-5" /></div></Delayed>
        ) : state.data ? (
          <AiConnectFlow
            key={open ? 'open' : 'closed'}
            client={client}
            state={state.data}
            editing={null}
            mode="quickSetup"
            onState={publish}
            onClose={onClose}
            onStepChange={setStep}
          />
        ) : null}
      </DialogContent>
    </Dialog>
  )
}
