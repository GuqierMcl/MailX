import { useRef, useState, type KeyboardEvent } from 'react'
import { defaultFilter } from 'cmdk'
import { Add01Icon, ArrowDown01Icon, Layers01Icon, Settings01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { useTranslation } from 'react-i18next'
import { Command, CommandEmpty, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuRadioGroup,
  DropdownMenuRadioItem, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { MailProfile } from '@/generated/accounts'
import { cn } from '@/lib/utils'
import { profileMenuEntries } from './profile-menu-entries'
import { profileShortcutAriaModifier, profileShortcutNumber, profileShortcutPrefix } from './profile-shortcuts'

const profileValue = (id: string | null) => `profile:${id ?? ''}`

type ProfileSwitcherProps = {
  profiles: readonly MailProfile[]
  activeProfileId: string | null
  /** Only supplied where the native menu registers these shortcuts. */
  shortcutSlots?: readonly (string | null)[]
  collapsed?: boolean
  disabled?: boolean
  onSelect: (id: string | null) => void
  onNew: () => void
  onManage: () => void
}

export function ProfileSwitcher({ profiles, activeProfileId, shortcutSlots, collapsed, disabled, onSelect, onNew, onManage }: ProfileSwitcherProps) {
  const { t } = useTranslation('profiles')
  const [open, setOpen] = useState(false)
  const [search, setSearch] = useState('')
  const [highlight, setHighlight] = useState('')
  const focusCurrentOnOpen = useRef(false)
  const filterInput = useRef<HTMLInputElement>(null)
  const active = profiles.find(({ id }) => id === activeProfileId)
  const name = active?.name ?? t('allAccounts')
  const searchable = profiles.length > 5
  const Trigger = searchable ? PopoverTrigger : DropdownMenuTrigger
  const trigger = (
    <Trigger disabled={disabled} render={<button type="button" />} data-profile-picker=""
      aria-label={t('switchProfile', { name })}
      className={cn(
        'flex min-w-0 items-center rounded-[calc(var(--radius-sm)+2px)] text-sidebar-foreground outline-hidden ring-sidebar-ring hover:bg-sidebar-accent hover:text-sidebar-accent-foreground focus-visible:ring-2 data-popup-open:bg-sidebar-accent disabled:opacity-50',
        collapsed ? 'size-8 justify-center' : 'h-8 w-full gap-2 px-2 text-sm font-medium',
      )}>
      <ProfileGlyph profile={active} />
      {!collapsed && <>
        <span className="min-w-0 flex-1 truncate text-left">{name}</span>
        <HugeiconsIcon icon={ArrowDown01Icon} aria-hidden className="size-3.5 shrink-0 opacity-60" />
      </>}
    </Trigger>
  )
  const anchor = collapsed ? (
    <Tooltip><TooltipTrigger render={trigger} /><TooltipContent side="right">{name}</TooltipContent></Tooltip>
  ) : trigger
  const side = collapsed ? 'right' : 'bottom'
  const choices = profileMenuEntries(profiles, shortcutSlots ?? [], t('allAccounts'), 'first')
  const actions = [
    { id: 'new', name: t('newProfile'), icon: Add01Icon, run: onNew },
    { id: 'manage', name: t('manageProfiles'), icon: Settings01Icon, run: onManage },
  ]
  const matching = (query: string) => query ? choices.filter(({ name }) => defaultFilter(name, query) > 0) : choices
  const matches = matching(search.trim())
  const changeSearch = (value: string) => {
    setSearch(value)
    const query = value.trim()
    const results = matching(query)
    const exact = results.find((item) => item.name.toLowerCase() === query.toLowerCase())
    const selected = exact ?? results[0]
    setHighlight(query ? selected ? profileValue(selected.id) : '' : profileValue(active?.id ?? null))
  }
  const togglePicker = (next: boolean) => {
    if (next) {
      setSearch('')
      setHighlight(profileValue(active?.id ?? null))
      focusCurrentOnOpen.current = true
    }
    setOpen(next)
  }
  const choose = (id: string | null) => {
    setOpen(false)
    onSelect(id)
  }
  const handleShortcut = (event: KeyboardEvent<HTMLElement>) => {
    if (!open) return
    const number = profileShortcutNumber(event.nativeEvent)
    if (number === null) return
    const id = shortcutSlots?.[number - 1]
    if (!id) return
    event.preventDefault()
    event.stopPropagation()
    choose(id)
  }
  const shortcutPrefix = profileShortcutPrefix()
  const shortcutAriaModifier = profileShortcutAriaModifier()
  const rows = matches.map((choice) => {
    const keys = choice.shortcut ? `${shortcutAriaModifier}+${choice.shortcut}` : undefined
    const label = <>
      <ProfileGlyph profile={choice.profile} />
      <span className="min-w-0 flex-1 break-words">{choice.name}</span>
      {keys && (
        <kbd aria-hidden className="inline-grid shrink-0 grid-cols-[auto_1ch] items-baseline whitespace-nowrap font-sans text-xs tabular-nums text-muted-foreground">
          <span>{shortcutPrefix}</span><span className="text-center">{choice.shortcut}</span>
        </kbd>
      )}
    </>
    return searchable ? (
      <CommandItem key={choice.id ?? 'all'} value={profileValue(choice.id)} aria-keyshortcuts={keys}
        aria-current={choice.id === activeProfileId || undefined}
        onSelect={() => choose(choice.id)}>
        <span className="w-3 shrink-0">{choice.id === activeProfileId && <HugeiconsIcon icon={Tick02Icon} aria-hidden className="size-3" />}</span>
        {label}
      </CommandItem>
    ) : (
      <DropdownMenuRadioItem closeOnClick indicatorPosition="start" key={choice.id ?? 'all'} value={choice.id ?? ''} aria-keyshortcuts={keys}>
        {label}
      </DropdownMenuRadioItem>
    )
  })
  if (searchable) return (
    <Popover open={open} onOpenChange={togglePicker}>
      {anchor}
      <PopoverContent side={side} align="start" initialFocus={filterInput} onKeyDownCapture={handleShortcut} aria-label={t('title')}
        className="max-h-(--available-height) w-72 max-w-(--available-width) gap-0 overflow-hidden p-1">
        <Command label={t('title')} value={highlight} onValueChange={setHighlight} shouldFilter={false} className="h-auto min-h-0 rounded-md">
          {/* The picker owns filtering. Passing the query into cmdk would move focus to its first match. */}
          <CommandInput ref={filterInput} asChild value="" onValueChange={changeSearch}>
            <input value={search} placeholder={t('searchProfiles')} aria-label={t('searchProfiles')} />
          </CommandInput>
          <CommandList className="p-1">
            <CommandEmpty>{t('noMatchingProfiles')}</CommandEmpty>
            {rows}
            {!search.trim() && (
              <div className="mt-1 border-t border-border pt-1">
                {actions.map(({ id, name, icon, run }) => (
                  <CommandItem key={id} value={`action:${id}`} className="text-xs"
                    onSelect={() => { setOpen(false); run() }}>
                    <HugeiconsIcon icon={icon} aria-hidden className="size-3.5" />{name}
                  </CommandItem>
                ))}
              </div>
            )}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  )
  return (
    <DropdownMenu open={open} onOpenChange={togglePicker}>
      {anchor}
      <DropdownMenuContent side={side} align="start" onKeyDownCapture={handleShortcut}
        onFocus={(event) => {
          if (!focusCurrentOnOpen.current) return
          focusCurrentOnOpen.current = false
          const checked = event.currentTarget.querySelector<HTMLElement>('[role="menuitemradio"][aria-checked="true"]')
          if (checked && event.target !== checked) checked.focus()
        }}
        className="w-64 max-w-(--available-width)">
        <DropdownMenuRadioGroup value={active?.id ?? ''} onValueChange={(value) => onSelect(value || null)}>
          {rows}
        </DropdownMenuRadioGroup>
        <DropdownMenuGroup className="mt-1">
          {actions.map(({ name, icon, run }) => <DropdownMenuItem key={name} onClick={run}>
            <HugeiconsIcon icon={icon} aria-hidden />{name}
          </DropdownMenuItem>)}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

function ProfileGlyph({ profile }: { profile?: MailProfile }) {
  return profile
    ? <span aria-hidden className="grid size-4 shrink-0 place-items-center"><span className="size-2.5 rounded-full" style={{ backgroundColor: profile.color }} /></span>
    : <HugeiconsIcon aria-hidden icon={Layers01Icon} className="size-4 shrink-0" />
}
