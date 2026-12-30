import { Delayed } from '@/components/ui/delayed'
import { useOperation } from './use-operations'
import { refreshExports } from './export-sync'
import { useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { DialogFooter } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { formatSize } from '@/features/mail/format'
import { randomUuid } from '@/lib/uuid'
import { checkedRequest, useExportKey, type Config, type Folder } from './api'
import { ExportError } from './folders'

type Preview = {
  count: number; bytes: number; token: string; links: boolean
  skipped: { name: string; problem: string }[]
}

// This component is mounted only on explicit opt-in. Preview verifies each source on the share.
export function Migration({ initial, folder, disabled, onSuccess, children }: {
  initial: Config; folder: Folder; disabled: boolean; onSuccess: (jobId: string) => void; children: ReactNode
}) {
  const { t } = useTranslation('settings')
  const cache = useQueryClient()
  const track = useOperation()
  const key = useExportKey()
  const [requestId] = useState(randomUuid)
  const destination = { folder: folder.id, revision: initial.revision, independent: initial.independent }
  const preview = useQuery({
    queryKey: [...key, 'preview', destination, requestId], gcTime: 0, retry: false,
    networkMode: 'always', refetchOnWindowFocus: false, refetchOnReconnect: false,
    queryFn: ({ signal }) => checkedRequest<Preview>('migrations/preview', { signal, body: destination }, plan =>
      Number.isSafeInteger(plan.count) && plan.count >= 0 && Number.isFinite(plan.bytes) && typeof plan.token === 'string' &&
      typeof plan.links === 'boolean' && Array.isArray(plan.skipped) && plan.skipped.every(item =>
        typeof item?.name === 'string' && typeof item.problem === 'string')),
  })
  const apply = useMutation({
    mutationKey: [...key, 'settings'], networkMode: 'always', retry: false,
    mutationFn: (token: string) => track('move', () => checkedRequest<{ id: string }>('migrations',
      { body: { requestId, token, destination } }, job => job.id === requestId), job => ({ jobId: job.id })),
    onSettled: () => {
      void refreshExports(cache, [...key, 'jobs'])
      void refreshExports(cache, [...key, 'settings'])
    },
  })
  const plan = preview.data
  const blocked = disabled || apply.isPending || preview.isFetching
  return <div className="flex min-w-0 flex-col gap-2">
    <p className="text-muted-foreground">{t('exports.migrateHint')}</p>
    {preview.isFetching && <Delayed><p role="status">{t('exports.checking')}</p></Delayed>}
    {preview.isError && <ExportError error={preview.error} />}
    {plan && !preview.isFetching && !preview.isError && <>
      <p role="status" className="font-medium">{t('exports.previewResult', { total: plan.count, size: formatSize(plan.bytes), skipped: plan.skipped.length })}</p>
      {plan.count > 0 && <p className="text-muted-foreground">{initial.independent ? t('exports.independent') : plan.links ? t('exports.auto') : t('exports.copies')}</p>}
      {plan.skipped.length > 0 && <details>
        <summary className="cursor-pointer">{t('exports.skipped')}</summary>
        <ul className="max-h-36 overflow-auto wrap-anywhere">
          {plan.skipped.map((item, i) => <li key={i}><bdi>{item.name}</bdi> · {t('exports.' + item.problem, { defaultValue: t('exports.storage') })}</li>)}
        </ul>
      </details>}
      {plan.count === 0 && <p role="status">{t('exports.noneToMove')}</p>}
      {plan.count > 1000 && <p role="alert">{t('exports.migrationLimit')}</p>}
    </>}
    {apply.isError && <ExportError error={apply.error} />}
    {(preview.isError || apply.isError) && <Button type="button" variant="outline" className="self-start" disabled={blocked}
      onClick={() => { apply.reset(); void preview.refetch() }}>{t('exports.preview')}</Button>}
    <DialogFooter className="mt-2">
      {children}
      <Button type="button" disabled={blocked || !plan?.count || plan.count > 1000 || preview.isError || apply.isError}
        onClick={() => plan && apply.mutate(plan.token, { onSuccess: job => onSuccess(job.id) })}>{t('exports.startMigration')}</Button>
    </DialogFooter>
  </div>
}
