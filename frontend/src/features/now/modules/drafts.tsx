import { t } from '@/i18n'
import { DraftsView } from './drafts-view'
import type { NowModule } from './types'

const MAX_RECENT_DRAFTS = 3

/** Unfinished drafts; they pile up and never clear themselves, so this is no alarm. */
export const draftsModule: NowModule = {
  id: 'drafts',
  zone: 'act',
  hideable: true,
  title: () => t('now:draftsTitle'),
  score: () => 300,
  signature: ({ draftCount, drafts }) => (drafts && drafts.length > 0
    ? `${draftCount}|${[...drafts].sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt)).slice(0, MAX_RECENT_DRAFTS).map((d) => `${d.id}:${d.updatedAt}`).join(',')}`
    : String(draftCount)),
  hasContent: ({ draftCount }) => draftCount > 0,
  render: ({ data, accountsById, language, minute, actions }) => (
    <DraftsView
      draftCount={data.draftCount}
      drafts={data.drafts ?? []}
      accountsById={accountsById}
      language={language}
      minute={minute}
      actions={actions}
    />
  ),
}
