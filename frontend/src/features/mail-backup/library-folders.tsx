import { useTranslation } from 'react-i18next'
import { InformationCircleIcon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { IconButton } from '@/components/icon-button'
import { Delayed } from '@/components/ui/delayed'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import type { BackupSource } from '@/lib/mail-backup'
import { BackupSelect } from './controls'
import type { FolderRange } from './folder-range'
import { useFolderChoices } from './folders'
import { useGuide } from './tour-state'

type Props = { source: BackupSource; range?: FolderRange; value: string; onChange: (id: string) => void }

export function LibraryFolders({ source, range, value, onChange }: Props) {
  const { t } = useTranslation('mail')
  const guide = useGuide()
  const folders = useFolderChoices(source, range)
  const selected = folders.find(f => f.value === value)
  const count = folders.filter(f => f.unmatched).length
  const history = !source.accountId || !!source.detachedAt
  const hint = history ? t('backup.mapping.history') : selected?.unmatched ? t('backup.mapping.missing') :
    !value && count ? t('backup.mapping.missingCount', { count }) : undefined
  return <>
    <div ref={guide?.anchors.folder} className="col-span-2 flex min-w-0 items-center gap-1 @md/library:col-span-1">
      <div className="min-w-0 flex-1">
        <BackupSelect label={t('backup.folders')} value={value} onChange={onChange}
          options={[{ value: '', label: t('backup.allFolders') }, ...folders]} />
      </div>
      <Popover>
        <PopoverTrigger render={<IconButton type="button" size="icon-sm" className="text-muted-foreground" label={t('backup.mapping.help')}>
          <HugeiconsIcon icon={InformationCircleIcon} aria-hidden />
        </IconButton>} />
        <PopoverContent aria-label={t('backup.mapping.help')} align="start" className="max-h-(--available-height) w-80 max-w-[calc(100vw-2rem)] overflow-y-auto wrap-anywhere">
          <h3 className="text-sm font-medium">{t('backup.mapping.help')}</h3>
          <p>{t('backup.mapping.match')}</p>
          <p>{t('backup.mapping.fallback')}</p>
          {selected && <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-1 border-t pt-2">
            {selected.current && <><dt className="text-muted-foreground">{t('backup.mapping.current')}</dt>
              <dd><bdi>{selected.current}</bdi></dd></>}
            <dt className="text-muted-foreground">{t('backup.mapping.saved')}</dt>
            <dd className="select-text"><bdi>{selected.original}</bdi></dd>
          </dl>}
        </PopoverContent>
      </Popover>
    </div>
    {hint && <p role="status" className="order-last col-span-full text-xs leading-relaxed text-muted-foreground">{hint}</p>}
    {!history && !range && !!folders.length && <div className="order-last col-span-full empty:hidden">
      <Delayed><p role="status" className="text-xs text-muted-foreground">{t('backup.mapping.unavailable')}</p></Delayed>
    </div>}
  </>
}
