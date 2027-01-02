import { BackupError } from './controls'
import { useRef, useState } from 'react'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useTranslation } from 'react-i18next'
import { backupTime } from './date'
import { useGuide } from './tour-state'
import { Button } from '@/components/ui/button'
import { randomUuid } from '@/lib/uuid'
import { formatSize } from '@/features/mail/format'
import type { BackupBinding, BackupScope, MailBackupClient } from '@/lib/mail-backup'

export function Destination({ scope, api, onBound, later }: {
  scope: BackupScope; api: MailBackupClient; onBound: (binding: BackupBinding) => void; later?: () => void
}) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const cache = useQueryClient()
  const [expanded, setExpanded] = useState(true)
  const intent = useRef<{ key: string; id: string } | null>(null)
  const { accountId, mailboxSourceId, destinations } = scope
  const previousSourceId = destinations?.previousSourceId ?? null
  const options = useQuery({ queryKey: ['mail-backup', 'sources'], queryFn: () => api.sources(), staleTime: 0 })
  const choose = useMutation({
    mutationFn: (history: BackupBinding | null) => {
      const input = { accountId, mailboxSourceId, previousSourceId, history }
      const key = JSON.stringify(input)
      if (intent.current?.key !== key) intent.current = { key, id: randomUuid() }
      return api.choose({ ...input, requestId: intent.current.id })
    },
    onSuccess: binding => {
      cache.setQueryData(['mail-backup', 'scope', accountId, mailboxSourceId], { ...scope, destinations: null, binding })
      onBound(binding)
    },
    onSettled: () => cache.invalidateQueries({ queryKey: ['mail-backup'] }),
  })
  if (!destinations) return null
  if (!expanded) return <Button variant="outline" onClick={() => setExpanded(true)}>{t('backup.decide')}</Button>
  const previous = destinations.candidates.find(c => c.sourceId === previousSourceId)
  const candidates = previous && later ? [previous] : destinations.candidates
  return <fieldset ref={guide?.anchors.destination} disabled={choose.isPending || !!guide} className="space-y-2 rounded-lg border p-3 text-xs leading-relaxed">
    <legend className="px-1 font-medium">{t('backup.decide')}</legend>
    <p>{t('backup.choiceHint')}</p>
    {previousSourceId && !previous && <p role="alert">{t('backup.occupied')}</p>}
    {candidates.map(candidate => {
      const group = options.data?.filter(s => s.collectionId === candidate.collectionId) ?? []
      const source = group.find(s => s.sourceId === candidate.sourceId && s.sourceVersion === candidate.version)
      if (!source) return <p key={candidate.sourceId}>{t(options.isPending ? 'backup.loading' : 'backup.refreshNeeded')}</p>
      const last = group.flatMap(s => s.lastSavedAt ? [s.lastSavedAt] : []).sort().at(-1)
      return <div className="space-y-1 rounded-md bg-muted/60 p-2" key={source.sourceId}>
        <p className="select-text wrap-anywhere"><bdi>{source.displayName}</bdi> · <bdi>{source.address}</bdi> · {source.backend}</p>
        <p>{t('backup.totals', { copies: group.reduce((n, s) => n + s.copies, 0), size: formatSize(group.reduce((n, s) => n + s.bytes, 0)) })}</p>
        <p>{t('backup.lastSaved', { stamp: last ? backupTime(last) : t('backup.none') })}</p>
        <Button onClick={() => choose.mutate(candidate)}>{t(candidate === previous ? 'backup.continuePrevious' : 'backup.continueSelected')}</Button>
      </div>
    })}
    {(choose.isError || options.isError) && <BackupError />}
    <div className="flex flex-wrap gap-2">
      <Button variant="outline" onClick={() => choose.mutate(null)}>{t('backup.newDestination')}</Button>
      <Button variant="ghost" onClick={later ?? (() => setExpanded(false))}>{t(later ? 'backup.later' : 'backup.skipChoice')}</Button>
    </div>
  </fieldset>
}
