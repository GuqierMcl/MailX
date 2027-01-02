import { t } from '@/i18n'
import { useTranslation } from 'react-i18next'
import { useEffect, useRef, useState } from 'react'
import { moveImpact } from '@/features/mail/move-history'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import type { Account, ConnectionInput } from '@/generated/accounts'
import { Delayed } from '@/components/ui/delayed'
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog'
import { Skeleton } from '@/components/ui/skeleton'
import { SettingsLoadError, SettingsPage } from '@/features/settings/settings-layout'
import { clientFailure, type MailxClient } from '@/lib/mailx-client'
import { ConnectionForm } from './connection-form'
import { EwsConnectionForm } from './ews-connection-form'
import { Pop3ConnectionForm } from './pop3-connection-form'
import { useLeaveGuard } from './leave-guard'
import { ProviderBadge } from './provider-badge'
import { useAccount } from './use-account'

type ConnectionDialogProps = {
  client: MailxClient
  /** The account whose connection is edited; `null` keeps the dialog closed. */
  accountId: string | null
  onClose: () => void
  onSaved: (account: Account) => void
}

/**
 * Edits the rarely changed part of an account: address, servers, credentials
 * and route. Saving restarts the account's sync with the new settings.
 */
export function ConnectionDialog({ client, accountId, onClose, onSaved }: ConnectionDialogProps) {
  useTranslation()
  const guard = useLeaveGuard()
  const { account, error, version, reload } = useAccount(client, accountId)
  const [warning, setWarning] = useState<{ accountId: string; count: number; moves: Awaited<ReturnType<typeof moveImpact>> } | null>(null)
  const pending = useRef<((confirmed: boolean) => void) | null>(null)
  const generation = useRef(0)
  useEffect(() => () => {
    generation.current++
    pending.current?.(false)
    pending.current = null
    setWarning(null)
  }, [accountId, client])

  function decide(confirmed: boolean) {
    pending.current?.(confirmed)
    pending.current = null
    setWarning(null)
  }

  async function save(connection: ConnectionInput): Promise<void | false> {
    if (!account) return false
    const current = generation.current
    const request = { accountId: account.id, expectedRevision: account.revision, connection }
    let saved: Account
    try {
      saved = await client.updateConnection(request)
    } catch (error) {
      const failure = clientFailure(error)
      if (failure.code !== 'authoritativeDestroyConfirmationRequired') throw error
      const moves = await moveImpact(client, account.id)
      if (generation.current !== current) return false
      const confirmed = await new Promise<boolean>((resolve) => {
        pending.current = resolve
        setWarning({ accountId: account.id, count: failure.affectedCount ?? 0, moves })
      })
      if (!confirmed || generation.current !== current) return false
      saved = await client.updateConnection({ ...request, confirmAuthoritativeDestroy: true })
    }
    if (generation.current === current) onSaved(saved)
  }

  return (
    <>
      <Dialog open={accountId !== null} onOpenChange={(open) => !open && guard.leave(onClose)}>
        <DialogContent className="flex h-[min(680px,calc(100dvh-4rem))] flex-col gap-0 overflow-hidden rounded-2xl bg-(--settings-canvas) p-0 md:max-w-[660px]">
          <DialogDescription className="sr-only">{t('accounts:editConnectionDescription')}</DialogDescription>
          <header className="flex shrink-0 items-center gap-2 px-6 pt-5 pb-3 pr-12">
            <DialogTitle className="text-lg font-semibold tracking-tight">{t('accounts:editConnection')}</DialogTitle>
            {account && <span className="min-w-0 truncate text-sm text-muted-foreground">{account.displayName}</span>}
            {account && <ProviderBadge providerId={account.providerId} className="ml-auto shrink-0" />}
          </header>
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            {error ? (
              <SettingsLoadError message={t('accounts:loadAccountFailed')} error={error}
                actionLabel={t('accounts:retryLoad')} onRetry={() => void reload()} />
            ) : !account ? (
              <SettingsPage>
                <Delayed>
                  <div role="status" aria-label={t('accounts:loadingAccount')} className="flex flex-col gap-3">
                    <Skeleton className="h-16 w-full" />
                    <Skeleton className="h-48 w-full" />
                  </div>
                </Delayed>
              </SettingsPage>
            ) : 'ews' in account ? (
              <EwsConnectionForm key={version} client={client} account={account}
                submitLabel={t('accounts:saveAndReconnect')} submittingLabel={t('accounts:savingEllipsis')}
                onBusyChange={guard.setBusy} onDirtyChange={guard.setDirty} onReload={() => { guard.setDirty(false); void reload() }}
                onSubmit={save} />
            ) : 'pop3' in account ? (
              <Pop3ConnectionForm key={version} client={client} account={account}
                submitLabel={t('accounts:saveAndReconnect')} submittingLabel={t('accounts:savingEllipsis')}
                onBusyChange={guard.setBusy} onDirtyChange={guard.setDirty} onReload={() => { guard.setDirty(false); void reload() }}
                onSubmit={async (connection, _draft, options) => {
                  const saved = await client.updateConnection({
                    accountId: account.id, expectedRevision: account.revision, connection,
                    ...(options?.confirmAuthoritativeDestroy ? { confirmAuthoritativeDestroy: true } : {}),
                  })
                  onSaved(saved)
                }} />
            ) : (
              <ConnectionForm
                key={version}
                account={account}
                verificationClient={client}
                verificationResetKey={String(version)}
                onOpenHelp={() => client.openProviderHelp(account.providerId ?? '')}
                intro={{
                  title: t('accounts:reconnectAfterSave'),
                  description: t('accounts:reconnectDescription'),
                }}
                submitLabel={t('accounts:saveAndReconnect')}
                submittingLabel={t('accounts:savingEllipsis')}
                unavailable={!client.available}
                onBusyChange={guard.setBusy}
                onDirtyChange={guard.setDirty}
                onReload={() => {
                  guard.setDirty(false)
                  void reload()
                }}
                onSubmit={save}
              />
            )}
          </div>
        </DialogContent>
      </Dialog>
      {warning && warning.accountId === accountId && <AlertDialog open onOpenChange={(open) => { if (!open) decide(false) }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('mail:moveConfirmSource')}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('mail:moveDestroy', { count: warning.count })}
              {warning.moves.remaining > 0 && <span className="mt-2 block">{t('mail:moveImpact', warning.moves)}</span>}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('accounts:continueEditing')}</AlertDialogCancel>
            <AlertDialogAction onClick={() => decide(true)}>{t('accounts:saveAndReconnect')}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>}
      {guard.confirm}
    </>
  )
}
