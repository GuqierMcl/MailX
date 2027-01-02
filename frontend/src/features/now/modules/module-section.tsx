import { useId, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { HugeiconsIcon } from '@hugeicons/react'
import { MoreHorizontalIcon } from '@hugeicons/core-free-icons'
import { IconButton } from '@/components/icon-button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { cn } from '@/lib/utils'
import { motionProps, type EntranceMode } from '../motion'

export type ModuleMenu = {
  onHideToday: () => void
  onHideForever: () => void
}

/** The "···" button: it shows while the pointer is over the module or focus is in it, and stays in the tab order. */
function MoreMenu({ title, menu }: { title: string; menu: ModuleMenu }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={(
          <IconButton
            label={t('now:moduleMore', { module: title })}
            size="icon-sm"
            className={cn('-my-1 text-muted-foreground opacity-0 transition-opacity duration-150 group-hover/module:opacity-100 group-focus-within/module:opacity-100 data-popup-open:opacity-100 motion-reduce:transition-none')}
          >
            <HugeiconsIcon icon={MoreHorizontalIcon} />
          </IconButton>
        )}
      />
      <DropdownMenuContent align="end" className="w-44">
        <DropdownMenuItem onClick={menu.onHideToday}>{t('now:hideToday')}</DropdownMenuItem>
        <DropdownMenuItem onClick={menu.onHideForever}>{t('now:hideForever')}</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/**
 * One block of the Now page: a small title and the content. A hideable module
 * has a "more" button at the end of the title row. A `compact` module has no
 * title row (its content leads with its own line); the button then sits at
 * the end of the content's first line and the section is named by `aria-label`.
 */
export function ModuleSection({ title, mode, index, menu, action, compact = false, className, children }: { title: string; mode: EntranceMode; index: number; menu?: ModuleMenu; action?: ReactNode; compact?: boolean; className?: string; children: ReactNode }) {
  useTranslation()
  const id = useId()
  if (compact) {
    return (
      <section aria-label={title} {...motionProps(mode, index, cn('group/module relative flex flex-col gap-2', className))}>
        {children}
        {menu && <div className="absolute top-0 right-1 flex h-6 items-center"><MoreMenu title={title} menu={menu} /></div>}
      </section>
    )
  }
  return (
    <section aria-labelledby={id} {...motionProps(mode, index, cn('group/module flex flex-col gap-2', className))}>
      <div className="flex items-center justify-between gap-2 pr-1">
        <h2 id={id} className="px-3 text-xs font-medium text-muted-foreground">{title}</h2>
        <div className="flex shrink-0 items-center gap-1">
          {action}
          {menu && <MoreMenu title={title} menu={menu} />}
        </div>
      </div>
      {children}
    </section>
  )
}
