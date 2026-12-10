import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useQueryClient } from '@tanstack/react-query'
import { t } from '@/i18n'
import { Delayed } from '@/components/ui/delayed'
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Spinner } from '@/components/ui/spinner'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import type { AiConnectionState, AiState } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { aiKeys } from '@/lib/query-client'
import { AiConnectFlow, type AiConnectStepKind } from './ai-connect-flow'
import { ProviderModelsManager } from './ai-provider-models'
import { useAiState } from './ai-queries'

export type AiProviderDialogTab = 'connection' | 'models'

/**
 * Adds a provider (pick, fill in, choose a model) or edits one (`连接设置` + `模型管理`).
 * Mount it to open it; unmount to close.
 */
export function AiProviderDialog({ client, state, editing, initialTab = 'connection', onState, onClose }: {
  client: MailxClient
  state: AiState
  editing: AiConnectionState | null
  initialTab?: AiProviderDialogTab
  onState: (state: AiState) => void
  onClose: () => void
}) {
  useTranslation()
  const [step, setStep] = useState<AiConnectStepKind>(editing === null ? 'pick' : 'form')
  const [tab, setTab] = useState<AiProviderDialogTab>(initialTab)
  const liveEditing = editing
    ? state.connections.find((entry) => entry.id === editing.id) ?? editing
    : null
  const title = liveEditing
    ? t('settings:aiDialogEditNamed', { name: liveEditing.name })
    : step === 'model'
      ? t('settings:aiDialogModel')
      : t('settings:aiDialogAdd')

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className={liveEditing
        ? 'flex max-h-[min(660px,calc(100dvh-4rem))] flex-col gap-4 overflow-hidden sm:max-w-lg'
        : 'flex max-h-[min(600px,calc(100dvh-4rem))] flex-col gap-4 overflow-hidden sm:max-w-md'}
      >
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription className="sr-only">{t('settings:aiDialogDescription')}</DialogDescription>
        </DialogHeader>
        {liveEditing ? (
          <Tabs
            value={tab}
            onValueChange={(value: AiProviderDialogTab) => setTab(value)}
            className="flex min-h-0 flex-1 flex-col gap-3"
          >
            <TabsList className="shrink-0 self-start">
              <TabsTrigger value="connection">{t('settings:aiTabConnection')}</TabsTrigger>
              <TabsTrigger value="models">
                {t('settings:aiTabModels')}
                {((liveEditing.models?.length ?? 0) > 0 || liveEditing.cachedModelCount !== undefined) && (
                  <span className="ml-1 text-[11px] text-muted-foreground">
                    ({(liveEditing.cachedModelCount ?? 0) + (liveEditing.models?.length ?? 0)})
                  </span>
                )}
              </TabsTrigger>
            </TabsList>
            <TabsContent value="connection" className="flex min-h-0 flex-1 flex-col">
              <AiConnectFlow
                client={client}
                state={state}
                editing={liveEditing}
                mode="settings"
                onState={onState}
                onClose={onClose}
                onStepChange={setStep}
              />
            </TabsContent>
            <TabsContent value="models" className="flex min-h-0 flex-1 flex-col">
              <ProviderModelsManager
                client={client}
                connection={liveEditing}
                onState={onState}
              />
            </TabsContent>
          </Tabs>
        ) : (
          <AiConnectFlow
            client={client}
            state={state}
            editing={null}
            mode="settings"
            onState={onState}
            onClose={onClose}
            onStepChange={setStep}
          />
        )}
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
