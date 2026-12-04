import { useTranslation } from 'react-i18next'
import { t } from '@/i18n'
import { useState, type KeyboardEvent } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, Tick02Icon } from '@hugeicons/core-free-icons'
import { Button } from '@/components/ui/button'
import { Command, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { Field, FieldDescription, FieldError, FieldLabel } from '@/components/ui/field'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Spinner } from '@/components/ui/spinner'
import type { SystemFont } from '@/generated/accounts'
import { fontFamilyCss, parseFontFamilies } from '@/lib/appearance'

const FONT_PREVIEW = '敏捷的棕色狐狸跳过了懒狗 · The quick brown fox jumps over the lazy dog 0123456789'

/** A stored value may be a list; the picker only ever writes one family. */
function rawLabel(value: string) {
  const families = parseFontFamilies(value)
  return families.length > 0 ? families.join(', ') : ''
}

/**
 * Picks an interface or message font from the installed families. The text
 * field stays as the fallback when the host cannot list fonts, so a failure
 * never blocks editing the setting.
 */
export function FontPicker({ id, label, value, defaults, fonts, loading, rejected, rejectedValue, resetLabel, onCommit }: {
  id: string
  label: string
  value: string
  defaults: string[]
  fonts: SystemFont[] | undefined
  loading: boolean
  rejected: boolean
  rejectedValue?: string
  resetLabel?: string
  onCommit: (font: string) => void
}) {
  useTranslation()
  // A rejected write rolls the applied font back, so the value the user tried
  // is kept in a text field for correction instead of disappearing.
  if (rejectedValue !== undefined) {
    return <FontTextInput key={rejectedValue} id={id} label={label} value={value} initialDraft={rejectedValue} defaults={defaults} rejected={rejected} resetLabel={resetLabel} onCommit={onCommit} />
  }
  if (!loading && !fonts?.length) {
    return <FontTextInput id={id} label={label} value={value} defaults={defaults} rejected={rejected} resetLabel={resetLabel} onCommit={onCommit} />
  }
  return <InstalledFontPicker id={id} label={label} value={value} defaults={defaults} fonts={fonts ?? []} loading={loading} rejected={rejected} resetLabel={resetLabel} onCommit={onCommit} />
}

function InstalledFontPicker({ id, label, value, defaults, fonts, loading, rejected, resetLabel, onCommit }: {
  id: string
  label: string
  value: string
  defaults: string[]
  fonts: SystemFont[]
  loading: boolean
  rejected: boolean
  resetLabel?: string
  onCommit: (font: string) => void
}) {
  useTranslation()
  const [open, setOpen] = useState(false)
  const [search, setSearch] = useState('')
  const selected = value === '' ? undefined : fonts.find((font) => font.family === value)
  const triggerLabel = value === '' ? t('settings:fontDefaultOption') : selected?.label ?? rawLabel(value)
  const typed = search.trim()
  const known = fonts.some((font) =>
    font.family.toLowerCase() === typed.toLowerCase() || font.label.toLowerCase() === typed.toLowerCase())
  const commit = (next: string) => {
    const normalized = parseFontFamilies(next).join(', ')
    setOpen(false)
    setSearch('')
    if (normalized !== value) onCommit(normalized)
  }
  return (
    <Field data-invalid={rejected || undefined}>
      <FieldLabel htmlFor={id} className="text-sm leading-snug font-medium">{label}</FieldLabel>
      <div className="flex gap-2">
        <Popover open={open} onOpenChange={(next) => { setOpen(next); if (!next) setSearch('') }}>
          <PopoverTrigger render={
            <Button id={id} type="button" variant="outline" aria-label={label} aria-invalid={rejected || undefined}
              className="min-w-0 flex-1 justify-between font-normal" />
          }>
            <span className="truncate" title={triggerLabel}>{triggerLabel}</span>
            <HugeiconsIcon icon={ArrowDown01Icon} strokeWidth={2} aria-hidden className="size-4 shrink-0 text-muted-foreground" />
          </PopoverTrigger>
          <PopoverContent align="start" className="w-(--anchor-width) max-w-[calc(100vw-2rem)] gap-0 p-0">
            <Command className="rounded-lg">
              <CommandInput autoFocus value={search} onValueChange={setSearch} placeholder={t('settings:fontSearch')} />
              <CommandList>
                <CommandGroup>
                  <CommandItem value="__default__" keywords={[t('settings:fontDefaultOption')]} onSelect={() => commit('')}>
                    <span className="flex-1">{t('settings:fontDefaultOption')}</span>
                    {value === '' && <HugeiconsIcon icon={Tick02Icon} strokeWidth={2} aria-hidden className="size-4 shrink-0 text-muted-foreground" />}
                  </CommandItem>
                </CommandGroup>
                <CommandGroup heading={loading ? undefined : t('settings:fontInstalled')}>
                  {fonts.map((font) => (
                    <CommandItem key={font.family} value={font.family} keywords={[font.label]} onSelect={() => commit(font.family)}>
                      <span className="min-w-0 flex-1 truncate" style={{ fontFamily: fontFamilyCss(font.family) }}>{font.label}</span>
                      {value === font.family && <HugeiconsIcon icon={Tick02Icon} strokeWidth={2} aria-hidden className="size-4 shrink-0 text-muted-foreground" />}
                    </CommandItem>
                  ))}
                  {loading && <div role="status" className="flex items-center gap-2 px-2 py-1.5 text-xs text-muted-foreground">
                    <Spinner aria-hidden className="size-3.5" />{t('settings:fontLoading')}
                  </div>}
                </CommandGroup>
                {typed !== '' && !known && (
                  <CommandGroup forceMount>
                    <CommandItem forceMount value={`custom:${typed}`} onSelect={() => commit(typed)}>
                      <span className="truncate">{t('settings:fontUse', { name: typed })}</span>
                    </CommandItem>
                  </CommandGroup>
                )}
              </CommandList>
            </Command>
          </PopoverContent>
        </Popover>
        <Button variant="outline" aria-label={resetLabel} disabled={!value}
          onClick={() => { setSearch(''); if (value) onCommit('') }}>{t('settings:reset')}</Button>
      </div>
      <FieldDescription>{t('settings:fontHint')}</FieldDescription>
      {rejected && <FieldError>{t('settings:fontError')}</FieldError>}
      <p className="rounded-lg border bg-muted/40 px-3 py-2.5 text-sm text-foreground" style={{ fontFamily: fontFamilyCss(value, defaults) }}>
        {FONT_PREVIEW}
      </p>
    </Field>
  )
}

/** Free-text fallback: used when the host cannot list installed fonts. */
function FontTextInput({ id, label, value, initialDraft, defaults, rejected, resetLabel, onCommit }: {
  id: string
  label: string
  value: string
  initialDraft?: string
  defaults: string[]
  rejected: boolean
  resetLabel?: string
  onCommit: (font: string) => void
}) {
  useTranslation()
  // Only this field edits the font, so the draft is local; a rejected list
  // stays in the input for correction while the applied font rolls back.
  const [draft, setDraft] = useState(initialDraft ?? value)
  const commit = () => {
    const normalized = parseFontFamilies(draft).join(', ')
    setDraft(normalized)
    if (normalized !== value) onCommit(normalized)
  }
  const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Enter') commit()
    if (event.key === 'Escape' && draft !== value) {
      // Discard the edit instead of letting the dialog close.
      event.stopPropagation()
      setDraft(value)
    }
  }
  return (
    <Field data-invalid={rejected || undefined}>
      <FieldLabel htmlFor={id} className="text-sm leading-snug font-medium">{label}</FieldLabel>
      <div className="flex gap-2">
        <Input id={id} value={draft} placeholder={t('settings:defaultFont', { fonts: defaults.slice(0, 2).join(', ') })}
          spellCheck={false} autoComplete="off" aria-invalid={rejected || undefined}
          onChange={(event) => setDraft(event.target.value)} onBlur={commit} onKeyDown={onKeyDown} />
        <Button variant="outline" aria-label={resetLabel} disabled={!value && !draft} onClick={() => { setDraft(''); if (value) onCommit('') }}>{t('settings:reset')}</Button>
      </div>
      <FieldDescription>{t('settings:fontHint')}</FieldDescription>
      {rejected && <FieldError>{t('settings:fontError')}</FieldError>}
      <p className="rounded-lg border bg-muted/40 px-3 py-2.5 text-sm text-foreground" style={{ fontFamily: fontFamilyCss(draft, defaults) }}>
        {FONT_PREVIEW}
      </p>
    </Field>
  )
}
