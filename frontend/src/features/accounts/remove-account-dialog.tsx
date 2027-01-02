import { useEffect, useRef, useState } from 'react'
import { Impact } from '@/features/mail-backup/manual'
import type { BackupImpact } from '@/lib/mail-backup'
import { moveImpact } from '@/features/mail/move-history'
import { useTranslation } from 'react-i18next'
import type { Account, AccountRemoval } from '@/generated/accounts'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { clientFailure, type ClientFailure, type MailxClient } from '@/lib/mailx-client'
import { Button } from '@/components/ui/button'
import { toast } from '@/components/ui/toast'
import {
  AlertDialog, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'

type Summary = { impact?: BackupImpact; drafts: number; queued: number; unknown: number; moves: Awaited<ReturnType<typeof moveImpact>> | null }

export function RemoveAccountDialog({ account, client, onClose, onBusyChange, onRemoved, onReload }: {
  account: Account
  client: MailxClient
  onClose: () => void
  onBusyChange: (busy: boolean) => void
  onRemoved: (result: AccountRemoval) => void
  onReload: () => void
}) {
  useTranslation()
  const [summary, setSummary] = useState<Summary | null>(null)
  const [failure, setFailure] = useState<ClientFailure | null>(null)
  // Mail stored only here (every POP3 message is) needs a second, explicit confirmation.
  const [confirmDestroy, setConfirmDestroy] = useState<number | null>(null)
  const [busy, setBusy] = useState(false)
  const [version, setVersion] = useState(0)
  const pending = useRef(false)
  const cancel = useRef<HTMLButtonElement | null>(null)
  const pop3 = 'pop3' in account
  const backups = account.authentication.kind === 'local' ? undefined : client.backups
  useEffect(() => {
    let alive = true
    void Promise.all([client.listDrafts(account.id), client.listOutbox({ accountId: account.id }),
      pop3 ? null : moveImpact(client, account.id), backups?.impact(account.id, 'remove')]).then(([drafts, outbox, moves, impact]) => {
      if (alive) setSummary({ impact, moves, drafts: drafts.length, queued: outbox.filter((item) => item.state === 'queued').length, unknown: outbox.filter((item) => item.state === 'unknown' && !item.resolution).length })
    }, (cause) => { if (alive) setFailure(clientFailure(cause)) })
    return () => { alive = false }
  }, [client, account.id, version, pop3, backups])

  async function remove(confirm: boolean) {
    if (pending.current || !summary) return
    pending.current = true
    setBusy(true)
    setFailure(null)
    onBusyChange(true)
    try {
      const request = {
        accountId: account.id, expectedRevision: account.revision,
        ...(confirm ? { confirmAuthoritativeDestroy: true } : {}),
      }
      const result = summary.impact ? await client.removeAccount(request, summary.impact.confirmation) : await client.removeAccount(request)
      onRemoved(result)
      toast.success(t('accounts:accountRemoved'), result.credentialsPending ? { description: t('accounts:credentialCleanupPending') } : undefined)
    } catch (cause) {
      const failed = clientFailure(cause)
      // The core asks before it destroys mail that exists only on this device.
      if (failed.code === 'authoritativeDestroyConfirmationRequired') {
        setConfirmDestroy(failed.affectedCount ?? 0)
        if (!pop3) {
          setSummary(null)
          setVersion((value) => value + 1)
        }
      } else {
        if (failed.code === 'conflict' && summary.impact) {
          setSummary(null)
          setConfirmDestroy(null)
          setVersion(value => value + 1)
        }
        setFailure(failed)
      }
    } finally {
      pending.current = false
      setBusy(false)
      onBusyChange(false)
    }
  }

  return (
    <AlertDialog open onOpenChange={(open) => { if (!open && !pending.current) onClose() }}>
      <AlertDialogContent className="max-h-[90dvh] overflow-auto sm:max-w-md" initialFocus={cancel}>
        <AlertDialogHeader>
          <AlertDialogTitle>{t('accounts:removeAccountTitle', { name: account.displayName })}</AlertDialogTitle>
          <AlertDialogDescription className="space-y-3">
            <span className="block select-text">{account.emailAddress}</span>
            <span className="block text-sm text-foreground">{t(backups ? 'mail:backup.remove' : 'accounts:removeAccountDescription')}</span>
            <span className="block">{t('accounts:removeAccountComposerHint')}</span>
            <span className="block">{t('accounts:removeAccountDeliveryHint')}</span>
            {pop3 && <span className="block">{t(client.backups ? 'mail:backup.removePop' : 'accounts:removeAccountPop3Hint')}</span>}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <div className="space-y-3 text-sm">
          {summary ? <p className="text-xs text-muted-foreground">{t('accounts:removeAccountSummary', { drafts: summary.drafts, queued: summary.queued })}</p> : !failure && <p role="status">{t('accounts:loadingRemovalSummary')}</p>}
          {summary?.impact && <Impact value={summary.impact} />}
          {!!summary?.unknown && <p className="text-destructive">{t('accounts:removeAccountUnknown', { unknown: summary.unknown })}</p>}
          {!!summary?.moves?.remaining && <p className="text-destructive">{t('mail:moveImpact', summary.moves)}</p>}
          {confirmDestroy !== null && <div role="alert" className="space-y-2">
            <p className="text-destructive">{t(summary?.impact || summary?.moves?.remaining ? 'mail:moveDestroy' : 'accounts:removeAccountLocalOnly', { count: confirmDestroy })}</p>
            <p className="text-xs text-muted-foreground">{t('accounts:removeAccountLocalOnlyHint')}</p>
          </div>}
          {failure && <div role="alert" className="space-y-2 text-destructive">
            <p>{failure.code === 'alreadySending' ? t('accounts:removeAccountSending') : failure.code === 'conflict' ? t('accounts:removeAccountConflict') : errorText(failure)}</p>
            {!summary && <Button variant="outline" onClick={() => { setFailure(null); setVersion((value) => value + 1) }}>{t('accounts:retryLoad')}</Button>}
            {failure.code === 'conflict' && <Button variant="outline" onClick={onReload}>{t('accounts:retryLoad')}</Button>}
          </div>}
        </div>
        <AlertDialogFooter>
          <AlertDialogCancel ref={cancel} disabled={busy}>{t('composer:action.cancel')}</AlertDialogCancel>
          <Button variant="destructive" disabled={!summary || busy || !client.available} onClick={() => void remove(confirmDestroy !== null)}>
            {busy
              ? t('accounts:removingAccount')
              : confirmDestroy !== null ? t('accounts:removeAccountConfirmLocalOnly') : t('accounts:removeAccount')}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
