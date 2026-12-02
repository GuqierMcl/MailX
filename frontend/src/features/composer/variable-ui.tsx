import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { Button } from '@/components/ui/button'
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator,
} from '@/components/ui/dropdown-menu'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent } from '@/components/ui/popover'
import type { TemplateVariable } from '@/generated/accounts'
import { MAX_FALLBACK_CHARS, VARIABLE_GROUPS, variableExample, variableGroupLabel, variableLabel } from './template-variables'
import type { ActiveVariable, VariableMode } from './template-variable-node'

type Anchor = Element | { getBoundingClientRect: () => DOMRect }

/**
 * The grouped variable list with a sample value beside each item. `keys` narrows it (a subject only takes a few).
 * Controlled: the toolbar button and a typed `{{` both open it, anchored where they are.
 */
export function VariableMenu({ open, onOpenChange, anchor, keys, onPick }: {
  open: boolean
  onOpenChange: (open: boolean) => void
  anchor: Anchor | null
  keys?: readonly TemplateVariable[]
  onPick: (key: TemplateVariable) => void
}) {
  useTranslation('composer')
  const groups = VARIABLE_GROUPS
    .map((group) => ({ ...group, keys: group.keys.filter((key) => !keys || keys.includes(key)) }))
    .filter((group) => group.keys.length > 0)
  return (
    <DropdownMenu open={open} onOpenChange={onOpenChange}>
      <DropdownMenuContent anchor={anchor} align="start" className="w-60" aria-label={t('composer:variable.menu')}>
        {groups.map((group, index) => (
          <DropdownMenuGroup key={group.id}>
            {index > 0 && <DropdownMenuSeparator />}
            {groups.length > 1 && <DropdownMenuLabel>{variableGroupLabel(group.id)}</DropdownMenuLabel>}
            {group.keys.map((key) => (
              <DropdownMenuItem key={key} onClick={() => onPick(key)}>
                <span className="flex-1 truncate">{variableLabel(key)}</span>
                <span className="max-w-24 shrink-0 truncate text-muted-foreground">{variableExample(key)}</span>
              </DropdownMenuItem>
            ))}
          </DropdownMenuGroup>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/**
 * The small popover a chip opens. In a template it sets the text used when the value is missing; in a draft it
 * lets the user type the value themselves (starting from the fallback, if the template has one).
 */
export function VariablePopover({ active, mode, onClose, onFallback, onFill }: {
  active: ActiveVariable | null
  mode: VariableMode
  onClose: () => void
  onFallback: (pos: number, fallback: string) => void
  onFill: (pos: number, value: string) => void
}) {
  useTranslation('composer')
  const name = active ? variableLabel(active.key) : ''
  return (
    <Popover open={active !== null} onOpenChange={(open) => !open && onClose()}>
      <PopoverContent anchor={active?.element ?? null} align="start" className="w-64 gap-2"
        aria-label={mode === 'template' ? t('composer:variable.fallbackTitle', { name }) : t('composer:variable.fillTitle', { name })}>
        {/* Keyed so a different chip starts from its own text. */}
        {active && <VariableForm key={active.pos} active={active} mode={mode} name={name} onClose={onClose}
          onSubmit={(value) => (mode === 'template' ? onFallback(active.pos, value) : onFill(active.pos, value))} />}
      </PopoverContent>
    </Popover>
  )
}

function VariableForm({ active, mode, name, onClose, onSubmit }: {
  active: ActiveVariable
  mode: VariableMode
  name: string
  onClose: () => void
  onSubmit: (value: string) => void
}) {
  const [value, setValue] = useState(active.fallback)
  const id = 'mail-variable-input'
  return (
    <form className="flex flex-col gap-2" onSubmit={(event) => { event.preventDefault(); onSubmit(value); onClose() }}>
      <label htmlFor={id} className="text-xs text-muted-foreground">
        {mode === 'template' ? t('composer:variable.fallbackLabel') : t('composer:variable.fillLabel', { name })}
      </label>
      <Input id={id} value={value} autoFocus maxLength={MAX_FALLBACK_CHARS}
        placeholder={mode === 'template' ? t('composer:variable.fallbackPlaceholder') : name}
        onChange={(event) => setValue(event.target.value)} />
      {mode === 'template' && <p className="text-[11px] leading-snug text-muted-foreground">{t('composer:variable.fallbackHelp')}</p>}
      <div className="flex justify-end gap-1.5">
        <Button type="button" variant="ghost" size="xs" onClick={onClose}>{t('composer:action.cancel')}</Button>
        <Button type="submit" size="xs">{mode === 'template' ? t('composer:action.apply') : t('composer:variable.fill')}</Button>
      </div>
    </form>
  )
}
