import { useEffect, useRef, useState, type Ref } from 'react'
import { useTranslation } from 'react-i18next'
import { ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Input } from '@/components/ui/input'
import { folderLabel } from '@/features/mail/mailbox'
import { ROLE_ICONS } from '@/features/mail/sidebar-shared'
import { cn } from '@/lib/utils'
import { filterBranches, folderTrails, groupBranches, kinds, toggleFolders, type Branch, type FolderAction, type FolderPick } from './folder-range'

export function Chevron({ open }: { open: boolean }) {
  return <HugeiconsIcon icon={ArrowRight01Icon} className={cn('size-4 shrink-0 text-muted-foreground', open && 'rotate-90')} aria-hidden />
}

export function FolderTypes({ picks, disabled, onChange, onPick, customRef, focusId }: {
  focusId?: string
  customRef?: Ref<HTMLDivElement>
  picks: FolderPick[]; disabled: boolean; onChange: (action: FolderAction) => void
  onPick: (index: number, ids: string[]) => void
}) {
  const { t } = useTranslation('mail')
  const focusKind = focusId && kinds.find(kind => picks[0]?.range.groups.get(kind)?.includes(focusId))
  const [toggle, setToggle] = useState<{ focusId?: string; focusKind?: string; expanded?: 'other' | 'special' }>()
  const expanded = toggle && toggle.focusId === focusId && toggle.focusKind === focusKind ? toggle.expanded : focusKind
  const target = useRef<HTMLLabelElement>(null)
  useEffect(() => {
    const node = target.current
    if (!node) return
    const frame = requestAnimationFrame(() => {
      node.scrollIntoView?.({ block: 'nearest' })
      node.classList.add('settings-anchor-flash')
    })
    const timer = window.setTimeout(() => node.classList.remove('settings-anchor-flash'), 1800)
    return () => {
      cancelAnimationFrame(frame)
      window.clearTimeout(timer)
      node.classList.remove('settings-anchor-flash')
    }
  }, [focusId, focusKind])
  const selected = picks.map(pick => new Set(pick.ids))
  const inboxOnly = picks.every(p => p.range.all.every(id => p.range.allowed.get(id)?.role === 'inbox'))
  return <div className="w-full min-w-0 space-y-2">
    <div className="flex flex-wrap items-center justify-between gap-1">
      <span className="text-sm font-medium">{t('backup.edit.folders')}</span>
      {!inboxOnly && <div className="flex flex-wrap gap-1">
        <Button variant="ghost" size="xs" disabled={disabled} onClick={() => onChange('recommended')}>{t('backup.edit.recommended')}</Button>
        <Button variant="ghost" size="xs" disabled={disabled} onClick={() => onChange('all')}>{t('backup.edit.allFolders')}</Button>
      </div>}
    </div>
    <div role="group" aria-label={t('backup.edit.folders')} className="grid grid-cols-2 gap-x-3 gap-y-1 text-sm @sm/field-group:grid-cols-3">
      {kinds.map(kind => {
        const targets = picks.map(pick => pick.range.groups.get(kind)!)
        const total = targets.reduce((sum, ids) => sum + ids.length, 0)
        if (!total && (kind === 'special' || kind === 'other' || inboxOnly)) return null
        const count = targets.reduce((sum, ids, index) => sum + ids.filter(id => selected[index].has(id)).length, 0)
        const label = kind === 'other' || kind === 'special' ? t(`backup.edit.${kind}`) : folderLabel({ role: kind, name: '' })
        const checkbox = <label key={kind} ref={kind === focusKind && kind !== 'other' && kind !== 'special' ? target : undefined} className={cn('flex min-h-7 min-w-0 items-center gap-2 wrap-anywhere', !total && 'text-muted-foreground opacity-60')}>
          <Checkbox className="after:pointer-events-none" disabled={disabled || !total} checked={total > 0 && total === count} indeterminate={count > 0 && count < total}
            onCheckedChange={() => onChange({ kind, checked: count !== total })} />
          {label}
        </label>
        if (kind !== 'other' && kind !== 'special') return checkbox
        const open = expanded === kind
        return <div key={kind} ref={kind === 'other' ? customRef : undefined} className="col-span-full min-w-0">
          <div className="flex min-w-0 items-center gap-1">
            {checkbox}
            <Button variant="ghost" size="sm" className="shrink-0 gap-1 px-1 text-xs font-normal text-muted-foreground tabular-nums"
              aria-expanded={open} aria-description={t('backup.edit.fraction', { selected: count, total })}
              aria-label={t(open ? 'backup.edit.collapse' : 'backup.edit.expand', { name: label })}
              onClick={() => setToggle({ focusId, focusKind, expanded: open ? undefined : kind })}>
              {count} / {total} <Chevron open={open} />
            </Button>
          </div>
          {kind === 'special' && <p className="text-xs leading-relaxed text-muted-foreground">{t('backup.edit.specialHint')}</p>}
          {open && <div className="space-y-3 rounded-lg bg-muted/40 p-2" role="group" aria-label={label}>
            {picks.map((pick, i) => !!targets[i].length && <div key={pick.range.accountId} className="min-w-0 space-y-1">
              {picks.length > 1 && <bdi className="block text-xs font-medium wrap-anywhere">{pick.mailbox}</bdi>}
              <FolderTree focusId={focusId} target={target} kind={kind} pick={pick} disabled={disabled} onChange={ids => onPick(i, ids)} />
            </div>)}
          </div>}
        </div>
      })}
    </div>
  </div>
}

function parents(nodes: Branch[]): string[] {
  return nodes.flatMap(node => node.children.length ? [node.folder.id, ...parents(node.children)] : [])
}

function FolderTree({ kind, pick, disabled, onChange, focusId, target }: {
  focusId?: string; target: Ref<HTMLLabelElement>
  kind: 'other' | 'special'; pick: FolderPick; disabled: boolean; onChange: (ids: string[]) => void
}) {
  const { t } = useTranslation('mail')
  const { range, ids } = pick
  const [search, setSearch] = useState('')
  const [collapsed, setCollapsed] = useState<string[]>([])
  const selected = new Set(ids)
  const term = search.trim().toLocaleLowerCase()
  const branches = groupBranches(range, kind)
  const paths = folderTrails(range)
  const names = new Map<string, number>()
  const fullPaths = new Map<string, number>()
  for (const trail of paths.values()) {
    const name = trail[trail.length - 1]
    const path = trail.join(' / ')
    names.set(name, (names.get(name) ?? 0) + 1)
    fullPaths.set(path, (fullPaths.get(path) ?? 0) + 1)
  }
  const visible = filterBranches(branches, term, paths)
  const groups = parents(branches)
  const check = (targets: string[], name: string) => {
    const count = targets.filter(id => selected.has(id)).length
    return <Checkbox className="after:pointer-events-none" aria-label={name} disabled={disabled} checked={count === targets.length} indeterminate={count > 0 && count < targets.length}
      onCheckedChange={() => onChange(toggleFolders(ids, targets, count !== targets.length))} />
  }
  function row({ folder, children, ids: targets, own }: Branch, depth: number) {
    const { id } = folder
    const label = folderLabel(folder)
    const trail = paths.get(id) ?? [label]
    const path = trail.join(' / ')
    const parent = trail.slice(0, -1).join(' / ')
    const showParent = !!parent && (depth < trail.length - 1 || (names.get(label) ?? 0) > 1)
    const suffix = (fullPaths.get(path) ?? 0) > 1 ? ' [' + id + ']' : ''
    const name = (showParent ? path : label) + suffix
    const group = !!children.length
    const expanded = group && (!!term || !collapsed.includes(id))
    return <div key={id}>
      <div className="flex min-h-8 items-center gap-1">
        <label ref={id === focusId ? target : undefined} className={cn('flex min-w-0 items-center gap-2 py-1', !group && 'flex-1')}>
          {check(targets, name)}
          <HugeiconsIcon icon={ROLE_ICONS[folder.role]} className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <span className="min-w-0 wrap-anywhere" title={path}><bdi>{label}</bdi>
            {(showParent || suffix) && <bdi className="ms-2 text-xs text-muted-foreground">{showParent && parent}{suffix}</bdi>}
          </span>
          {range.allowed.get(id)?.onDemand && <span className="text-xs text-muted-foreground">{t('backup.onDemand')}</span>}
        </label>
        {group && <Button variant="ghost" size="icon-xs" aria-expanded={expanded} disabled={!!term}
          aria-label={t(expanded ? 'backup.edit.collapse' : 'backup.edit.expand', { name })}
          onClick={() => setCollapsed(toggleFolders(collapsed, [id], expanded))}><Chevron open={expanded} /></Button>}
        {group && <span aria-hidden className="ms-auto shrink-0 text-xs text-muted-foreground tabular-nums">{targets.filter(v => selected.has(v)).length}/{targets.length}</span>}
      </div>
      {expanded && <div role="group" aria-label={name} style={{ paddingInlineStart: depth < 6 ? 18 : 0 }}>
        {own && <label className="flex min-h-8 items-center gap-2 text-xs text-muted-foreground">
          {check([id], name + ' · ' + t('backup.edit.own'))}{t('backup.edit.own')}
        </label>}
        {children.map(child => row(child, depth + 1))}
      </div>}
    </div>
  }
  return <div className="min-w-0 space-y-2 text-sm">
    <div className="flex flex-wrap items-center justify-end gap-2 empty:hidden">
      {(range.groups.get(kind)!.length > 4 || !!term) && <Input type="search" aria-label={t('backup.edit.search')} placeholder={t('backup.edit.search')} value={search}
        onChange={e => setSearch(e.currentTarget.value)} className="h-8 min-w-28 flex-1" />}
      {!!groups.length && !term && <Button size="xs" variant="ghost" onClick={() => setCollapsed(collapsed.length ? [] : groups)}>
        {t(collapsed.length ? 'backup.edit.expandAll' : 'backup.edit.collapseAll')}</Button>}
    </div>
    <div className="max-h-72 overflow-y-auto px-1">
      {visible.map(branch => row(branch, 0))}
      {!visible.length && <p role="status" className="py-2 text-xs text-muted-foreground">{t('backup.edit.none')}</p>}
    </div>
  </div>
}
