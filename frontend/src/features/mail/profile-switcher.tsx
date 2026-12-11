import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react'
import { defaultFilter } from 'cmdk'
import { Add01Icon, ArrowDown01Icon, Layers01Icon, Settings01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { HugeiconsIcon } from '@hugeicons/react'
import { useTranslation } from 'react-i18next'
import { Command, CommandEmpty, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuRadioGroup,
  DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip'
import type { MailProfile } from '@/generated/accounts'
import { cn } from '@/lib/utils'
import { profileMenuEntries } from './profile-menu-entries'
import { profileShortcutAriaModifier, profileShortcutNumber, profileShortcutPrefix } from './profile-shortcuts'

const profileValue = (id: string | null) => `profile:${id ?? ''}`
const ALL_ACCOUNTS_REVEAL_MS = 1400

type ProfileSwitcherProps = {
  profiles: readonly MailProfile[]
  activeProfileId: string | null
  /** Only supplied where the native menu registers these shortcuts. */
  shortcutSlots?: readonly (string | null)[]
  disabled?: boolean
  onSelect: (id: string | null) => void
  onNew: () => void
  onManage: () => void
}

export function ProfileSwitcher({ profiles, activeProfileId, shortcutSlots, disabled, onSelect, onNew, onManage }: ProfileSwitcherProps) {
  const { t } = useTranslation('profiles')
  const [open, setOpen] = useState(false)
  const [search, setSearch] = useState('')
  const [highlight, setHighlight] = useState('')
  const [hovered, setHovered] = useState(false)
  const [focused, setFocused] = useState(false)
  const [previousActiveId, setPreviousActiveId] = useState(activeProfileId)
  const [revealingAll, setRevealingAll] = useState(false)
  const [hasSwitched, setHasSwitched] = useState(false)
  const triggerRef = useRef<HTMLButtonElement | null>(null)
  const lastWidthRef = useRef(0)
  const prevMorphKeyRef = useRef<string | null>(null)
  const focusCurrentOnOpen = useRef(false)
  const filterInput = useRef<HTMLInputElement>(null)
  const active = profiles.find(({ id }) => id === activeProfileId)
  const name = active?.name ?? t('allAccounts')
  const searchable = profiles.length > 5
  const shortcutPrefix = profileShortcutPrefix()
  const shortcutAriaModifier = profileShortcutAriaModifier()
  const activeSlot = active ? (shortcutSlots?.indexOf(active.id) ?? -1) + 1 : 0
  const morphKey = active ? `profile:${active.id}:${active.name}` : 'all'

  if (previousActiveId !== activeProfileId) {
    setPreviousActiveId(activeProfileId)
    setHasSwitched(true)
    if (previousActiveId !== null && activeProfileId === null) {
      setRevealingAll(true)
    } else if (activeProfileId !== null) {
      setRevealingAll(false)
    }
  }

  useLayoutEffect(() => {
    const el = triggerRef.current
    if (!el) return
    if (prevMorphKeyRef.current === null) {
      prevMorphKeyRef.current = morphKey
      lastWidthRef.current = el.getBoundingClientRect().width
      return
    }
    if (prevMorphKeyRef.current === morphKey) {
      lastWidthRef.current = el.getBoundingClientRect().width
      return
    }

    prevMorphKeyRef.current = morphKey
    el.style.width = ''
    el.style.overflow = ''
    el.style.transition = ''
    const from = lastWidthRef.current
    const to = el.getBoundingClientRect().width
    lastWidthRef.current = to

    const reducedMotion = typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
    if (from <= 0 || to <= 0 || Math.abs(to - from) <= 1 || reducedMotion) return

    el.style.width = `${from}px`
    el.style.overflow = 'hidden'
    el.style.transition = 'none'
    void el.offsetWidth
    el.style.transition = 'width var(--motion-medium) var(--ease-out-soft)'
    el.style.width = `${to}px`

    const finish = () => {
      el.style.width = ''
      el.style.overflow = ''
      el.style.transition = ''
      lastWidthRef.current = el.getBoundingClientRect().width
    }
    const onEnd = (event: TransitionEvent) => {
      if (event.target === el && event.propertyName === 'width') finish()
    }
    el.addEventListener('transitionend', onEnd)
    const fallback = window.setTimeout(finish, 220)
    return () => {
      el.removeEventListener('transitionend', onEnd)
      window.clearTimeout(fallback)
      el.style.width = ''
      el.style.overflow = ''
      el.style.transition = ''
    }
  }, [morphKey])

  useEffect(() => {
    if (active || revealingAll) return
    const timer = window.setTimeout(() => {
      const el = triggerRef.current
      if (el) lastWidthRef.current = el.getBoundingClientRect().width
    }, 220)
    return () => window.clearTimeout(timer)
  }, [active, revealingAll])

  useEffect(() => {
    if (!revealingAll || open || hovered || focused) return
    const timer = window.setTimeout(() => setRevealingAll(false), ALL_ACCOUNTS_REVEAL_MS)
    return () => window.clearTimeout(timer)
  }, [revealingAll, open, hovered, focused])

  const Trigger = searchable ? PopoverTrigger : DropdownMenuTrigger
  const trigger = (
    <Trigger
      disabled={disabled}
      render={<button ref={triggerRef} type="button" />}
      data-profile-picker=""
      aria-label={t('switchProfile', { name })}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocus={() => setFocused(true)}
      onBlur={() => setFocused(false)}
      className={cn(
        'inline-flex h-6 min-w-0 items-center rounded-md text-xs font-medium text-sidebar-foreground outline-hidden ring-sidebar-ring transition-colors focus-visible:ring-2 disabled:opacity-50',
        active
          ? 'max-w-[10.5rem] gap-1.5 bg-sidebar-accent/70 px-1.5 hover:bg-sidebar-accent data-popup-open:bg-sidebar-accent'
          : cn(
              'px-1.5 hover:bg-muted hover:text-foreground dark:hover:bg-muted/50 data-popup-open:bg-muted data-popup-open:text-foreground',
              revealingAll && 'bg-sidebar-accent/70',
            ),
      )}
    >
      {active ? (
        <>
          <span
            aria-hidden
            className="h-3 w-[3px] shrink-0 rounded-full transition-[background-color] duration-200 ease-out motion-reduce:transition-none"
            style={{ backgroundColor: active.color }}
          />
          <span key={active.id} className={cn('min-w-0 flex-1 truncate text-left', hasSwitched && 'profile-label-enter')}>
            {active.name}
          </span>
          <HugeiconsIcon icon={ArrowDown01Icon} aria-hidden className="size-3 shrink-0 opacity-60" />
        </>
      ) : (
        <>
          <HugeiconsIcon aria-hidden icon={Layers01Icon} strokeWidth={2} className="size-3 shrink-0" />
          <span
            data-slot="profile-all-label"
            data-expanded={revealingAll ? 'true' : 'false'}
            aria-hidden={!revealingAll}
            className={cn(
              'grid transition-[grid-template-columns,opacity,margin] duration-200 ease-out motion-reduce:transition-none',
              revealingAll ? 'ml-1.5 grid-cols-[1fr] opacity-100' : 'ml-0 grid-cols-[0fr] opacity-0',
            )}
          >
            <span className="overflow-hidden whitespace-nowrap">{name}</span>
          </span>
        </>
      )}
    </Trigger>
  )

  const tooltipText = active
    ? (activeSlot > 0 ? `${active.name} · ${shortcutPrefix}${activeSlot}` : active.name)
    : t('allAccountsTooltip')

  const anchor = (
    <Tooltip>
      <TooltipTrigger render={trigger} />
      <TooltipContent side="bottom">{tooltipText}</TooltipContent>
    </Tooltip>
  )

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
      <PopoverContent side="bottom" align="start" initialFocus={filterInput} onKeyDownCapture={handleShortcut} aria-label={t('title')}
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
      <DropdownMenuContent side="bottom" align="start" onKeyDownCapture={handleShortcut}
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
        <DropdownMenuSeparator />
        <DropdownMenuGroup>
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
    ? (
        <span aria-hidden className="flex size-4 shrink-0 items-center justify-center">
          <span className="h-3.5 w-[3px] rounded-full" style={{ backgroundColor: profile.color }} />
        </span>
      )
    : <HugeiconsIcon aria-hidden icon={Layers01Icon} className="size-4 shrink-0" />
}
