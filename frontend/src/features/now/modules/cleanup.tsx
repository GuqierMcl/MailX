import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import { CleanupView } from './cleanup-view'
import type { NowModule } from './types'

/** Unread mail piled up from one sender: mark it read in one go, or look first. */
export const cleanupModule: NowModule = {
  id: 'cleanup',
  zone: 'flow',
  hideable: true,
  fromOverview: true,
  title: () => t('now:cleanupTitle'),
  score: () => 240,
  signature: ({ unreadSenders }) => unreadSenders.map((sender) => `${sender.address}:${sender.count}`).join('|'),
  hasContent: ({ unreadSenders }) => unreadSenders.length > 0,
  headerAction: ({ actions }) => actions.onOpenSubscriptions ? (
    <Button type="button" variant="ghost" size="xs" onClick={actions.onOpenSubscriptions}>
      {t('now:manageAllSubscriptions')}
    </Button>
  ) : null,
  render: ({ data, client, accountIds, accountsById, contactAccountId, actions }) => (
    <CleanupView client={client} accountIds={accountIds} accountsById={accountsById} senders={data.unreadSenders} contactAccountId={contactAccountId} onOpenContact={actions.onOpenContact} onMailto={actions.onMailto} />
  ),
}
