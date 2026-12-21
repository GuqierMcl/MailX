import { t } from '@/i18n'
import { RepliesView } from './replies-view'
import type { NowModule } from './types'

/**
 * Read personal emails sent directly to the user in the last 14 days that have
 * not received a reply yet, with inline Reply / Continue Draft, Snooze, and
 * "No reply needed" actions.
 */
export const repliesModule: NowModule = {
  id: 'replies',
  zone: 'act',
  hideable: true,
  fromOverview: true,
  title: () => t('now:repliesTitle'),
  score: () => 298,
  signature: ({ awaitingReplies }) =>
    (awaitingReplies ?? []).map((item) => `${item.email.id}:${item.draftId ?? ''}`).join(','),
  hasContent: ({ awaitingReplies }) => (awaitingReplies?.length ?? 0) > 0,
  render: (env) => <RepliesView env={env} />,
}
