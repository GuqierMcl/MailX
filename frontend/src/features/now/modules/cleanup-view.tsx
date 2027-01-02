import { t } from '@/i18n'
import { FailureBoundary } from '@/components/failure-boundary'
import { Button } from '@/components/ui/button'
import type { Account, OverviewSender } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { reportFailureTo } from '@/lib/report-failure'
import { SenderAvatar } from '@/features/mail/sender-avatar'
import { UnsubscribeButton } from '@/features/mail/unsubscribe-button'
import { useContactDirectory, withContactName } from '@/features/contacts/contact-directory'
import { useMarkSenderRead } from '../use-mark-sender-read'
import { senderLabel } from './sender-label'
import { SenderList } from './sender-rows'
import type { NowRenderEnv } from './types'

/** Rows of senders with piled-up unread mail, each with mark-read, archive, optional unsubscribe, and view actions. */
export function CleanupView({ client, accountIds, accountsById, senders, contactAccountId, onOpenContact, onMailto }: {
  client: MailxClient
  accountIds?: string[] | null
  accountsById?: ReadonlyMap<string, Account>
  senders: OverviewSender[]
  contactAccountId: string
  onOpenContact: NowRenderEnv['actions']['onOpenContact']
  onMailto?: NowRenderEnv['actions']['onMailto']
}) {
  const contactDirectory = useContactDirectory()
  const { markRead, archiveAll, busy } = useMarkSenderRead(client, accountIds)
  const ownAddresses = new Set(
    Array.from(accountsById?.values() ?? []).map((account) => account.emailAddress.trim().toLowerCase()),
  )
  return (
    <SenderList>
      {senders.map((sender) => {
        const resolved = withContactName(contactDirectory, { name: sender.name, address: sender.address })
        const label = senderLabel({ ...sender, name: resolved.name })
        const isBusy = busy.has(sender.address)
        const accountId = sender.sampleAccountId ?? contactAccountId
        const isOwnSender = ownAddresses.has(sender.address.trim().toLowerCase())
        return (
          <li key={sender.address} className="flex flex-wrap items-center gap-x-3 gap-y-1.5 rounded-lg px-3 py-1.5 text-sm hover:bg-foreground/5">
            <SenderAvatar sender={resolved} accountId={accountId} size="sm" />
            <span className="min-w-0 flex-1">
              <span className="block truncate font-medium select-text">{label}</span>
              <span className="block text-xs text-muted-foreground">{t('now:cleanupUnread', { count: sender.count })}</span>
            </span>
            <span className="flex shrink-0 items-center gap-1">
              {sender.unsubscribe && (
                <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={sender.address}>
                  <UnsubscribeButton
                    key={`${accountId}:${sender.address.trim().toLowerCase()}`}
                    client={client}
                    accountId={accountId}
                    unsubscribe={sender.unsubscribe}
                    senderAddress={sender.address}
                    senderName={sender.name}
                    isOwnSender={isOwnSender}
                    onMailto={onMailto}
                  />
                </FailureBoundary>
              )}
              <Button type="button" variant="ghost" size="sm" disabled={isBusy} aria-label={t('now:cleanupMarkReadLabel', { sender: label })} onClick={() => void markRead(sender)}>
                {t('now:cleanupMarkRead')}
              </Button>
              <Button type="button" variant="ghost" size="sm" disabled={isBusy} aria-label={t('now:cleanupArchiveLabel', { sender: label })} onClick={() => void archiveAll(sender)}>
                {t('now:cleanupArchive')}
              </Button>
              <Button type="button" variant="ghost" size="sm" aria-label={t('now:cleanupViewLabel', { sender: label })} onClick={() => onOpenContact({ address: sender.address, name: sender.name })}>
                {t('now:cleanupView')}
              </Button>
            </span>
          </li>
        )
      })}
    </SenderList>
  )
}
