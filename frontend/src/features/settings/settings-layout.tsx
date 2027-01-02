import { useContext, useState, type ReactNode } from 'react'
import { useTranslation } from 'react-i18next'
import { ErrorNotice } from '@/components/error-notice'
import { errorDetail } from '@/i18n/errors'
import { os } from '@/lib/host'
import { cn } from '@/lib/utils'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowRight01Icon } from '@hugeicons/core-free-icons'
import { Radio } from '@base-ui/react/radio'
import { RadioGroup } from '@base-ui/react/radio-group'
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from '@/components/ui/collapsible'
import { Field, FieldContent, FieldDescription, FieldGroup, FieldLabel, FieldLegend, FieldSet, FieldTitle } from '@/components/ui/field'
import { SettingsAnchorContext } from './settings-search-state'

/**
 * Shared building blocks so every settings page has the same rhythm:
 * a soft tinted canvas, titled rounded group cards, and comfortable label/control rows.
 */

export const SETTINGS_CARD_CLASS =
  'rounded-xl bg-(--settings-card) ring-1 ring-foreground/[0.06] shadow-[0_1px_2px_rgb(0_0_0/0.03)] dark:ring-white/[0.07] dark:shadow-none'

/**
 * The right-hand side of the settings and accounts dialogs. Windows keeps it on
 * an opaque GPU layer of its own, because text inside a rounded, clipped dialog
 * otherwise loses ClearType. Other systems have no ClearType to keep, and the
 * element outlives every page switch: a layer WebKit stopped painting would stay
 * blank until the dialog closes (#983).
 *
 * Because non-Windows builds do not apply `transform-gpu` (and therefore do not
 * create an isolated stacking context), settings and accounts subpages must not
 * use local z-index values `>= z-30`.
 */
export function SettingsSurface({ className, children }: { className?: string; children: ReactNode }) {
  return (
    <main className={cn('flex min-h-0 min-w-0 flex-col overflow-hidden bg-(--settings-canvas)', os === 'windows' && 'transform-gpu', className)}>
      {children}
    </main>
  )
}

/** Scrollable body of one settings page; `footer` sticks to the bottom edge. */
export function SettingsPage({ children, footer, footerNotice }: { children: ReactNode; footer?: ReactNode; footerNotice?: ReactNode }) {
  return (
    <div className="flex min-h-full flex-col bg-(--settings-canvas)">
      <div className="flex flex-col gap-6 px-6 pt-1 pb-7">{children}</div>
      {footer && (
        <footer className="sticky bottom-0 mt-auto flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-t border-(--settings-divider) bg-(--settings-canvas)/95 px-6 py-3.5 backdrop-blur-xs">
          {footerNotice && <div className="w-full min-w-0">{footerNotice}</div>}
          {footer}
        </footer>
      )}
    </div>
  )
}

export function SettingsLoadError({ error, onRetry, message, actionLabel, disabled }: {
  error: unknown; onRetry: () => void; message?: string; actionLabel?: string; disabled?: boolean
}) {
  const { t } = useTranslation('settings')
  return <ErrorNotice layout="centered" message={message ?? t('readFailed')} detail={errorDetail(error)}
    actionLabel={actionLabel ?? t('retry')} onAction={onRetry} actionDisabled={disabled} />
}

/** Show a failed write beside the group that edited those settings. */
export function SettingsSaveError<T extends object>({ update, fields, message }: {
  update: { isError: boolean; error: unknown; variables?: T }
  fields?: readonly (keyof T)[]
  message?: string
}) {
  const { t } = useTranslation('settings')
  if (!update.isError || (fields && !fields.some((field) => Object.hasOwn(update.variables ?? {}, field)))) return null
  return <ErrorNotice message={message ?? t('saveFailedTitle')} detail={errorDetail(update.error)} />
}

/** A titled group of related settings presented as an elevated card on the settings canvas. */
export function SettingsGroup({ title, badge, description, children, anchor }: {
  title: ReactNode
  badge?: ReactNode
  description?: ReactNode
  children: ReactNode
  /** Stable id that settings search scrolls to and flashes. */
  anchor?: string
}) {
  return (
    <section data-settings-anchor={anchor}>
      <FieldSet className="gap-0">
        <FieldLegend className="mb-2 flex items-center gap-2 px-1 text-xs font-medium text-muted-foreground">{title}{badge}</FieldLegend>
        {description && <FieldDescription className="-mt-1 mb-2.5 px-1 text-xs leading-relaxed text-muted-foreground">{description}</FieldDescription>}
        <div className={`${SETTINGS_CARD_CLASS} px-4`}>
          <FieldGroup className="settings-group-body gap-0">{children}</FieldGroup>
        </div>
      </FieldSet>
    </section>
  )
}

/**
 * A group that starts folded, for settings most people never need. The header
 * looks like a card row and is the toggle; `summary` stays visible beside it
 * while folded. The state is not remembered: the group is folded on every visit.
 * A caller that must open it on its own (to show a problem) controls it with
 * `open` and `onOpenChange`.
 */
export function SettingsDisclosure({ title, summary, open: controlled, onOpenChange, children, anchor, childAnchors }: {
  title: ReactNode
  summary?: ReactNode
  open?: boolean
  onOpenChange?: (open: boolean) => void
  children: ReactNode
  anchor?: string
  /** Nested setting anchors inside this disclosure that should expand it when jumped to from search. */
  childAnchors?: readonly string[]
}) {
  const anchorJump = useContext(SettingsAnchorContext)
  const [own, setOwn] = useState(false)
  const [openedNonce, setOpenedNonce] = useState<number | null>(null)
  if (
    anchorJump
    && anchorJump.nonce !== openedNonce
    && childAnchors?.includes(anchorJump.anchor)
  ) {
    setOpenedNonce(anchorJump.nonce)
    if (!own) setOwn(true)
  }
  const open = controlled ?? own
  return (
    <section data-settings-anchor={anchor}>
      <Collapsible open={open} onOpenChange={(next) => {
        setOwn(next)
        onOpenChange?.(next)
      }} className={SETTINGS_CARD_CLASS}>
        <CollapsibleTrigger className="group/disclosure flex w-full items-center gap-2 rounded-xl px-4 py-3.5 text-left text-sm font-medium outline-none transition-colors hover:bg-foreground/[0.025] focus-visible:ring-2 focus-visible:ring-ring/30">
          <span>{title}</span>
          {!open && summary && <span className="min-w-0 truncate text-xs font-normal text-muted-foreground">{summary}</span>}
          <HugeiconsIcon icon={ArrowRight01Icon} strokeWidth={2} aria-hidden
            className="ml-auto size-4 shrink-0 text-muted-foreground transition-transform group-data-[panel-open]/disclosure:rotate-90" />
        </CollapsibleTrigger>
        <CollapsibleContent className="border-t border-(--settings-divider) px-4">
          <FieldGroup className="settings-group-body gap-0">{children}</FieldGroup>
        </CollapsibleContent>
      </Collapsible>
    </section>
  )
}

/**
 * One setting with its label and help on the left and the control on the right;
 * stacks vertically when the page is narrow. Without `htmlFor`, the control
 * should name itself (e.g. a labelled radio group); without a control the row
 * is purely informational.
 */
export function SettingsRow({ label, description, htmlFor, stack = false, wideControl = false, anchor, children }: {
  label: ReactNode
  description?: ReactNode
  htmlFor?: string
  /** Always stack the control full-width below the label (for multi-button, pill-list, or wide pickers). */
  stack?: boolean
  /** Stack below `@lg/field-group` (512px) so wide controls fit comfortably at 780px `md` dialogs. */
  wideControl?: boolean
  /** Stable id that settings search scrolls to and flashes. */
  anchor?: string
  children?: ReactNode
}) {
  const orientation = stack || wideControl ? 'vertical' : 'responsive'
  const fieldClass = stack
    ? 'gap-y-2.5'
    : wideControl
      ? 'gap-x-6 gap-y-2.5 @lg/field-group:flex-row @lg/field-group:items-center @lg/field-group:*:w-auto @lg/field-group:*:data-[slot=field-label]:flex-auto'
      : 'gap-x-6 gap-y-2.5 @md/field-group:has-[>[data-slot=field-content]]:items-center'
  const controlClass = stack
    ? 'flex w-full min-w-0 flex-wrap items-center gap-2'
    : 'flex min-w-0 max-w-full shrink-0 items-center gap-2'
  return (
    <Field data-settings-row="" data-settings-anchor={anchor} orientation={orientation} className={fieldClass}>
      <FieldContent className="gap-1">
        {htmlFor
          ? <FieldLabel htmlFor={htmlFor} className="text-sm leading-snug font-medium">{label}</FieldLabel>
          : <FieldTitle className="text-sm leading-snug font-medium">{label}</FieldTitle>}
        {description && <FieldDescription className="text-xs leading-relaxed">{description}</FieldDescription>}
      </FieldContent>
      {children && <div className={controlClass}>{children}</div>}
    </Field>
  )
}

/** Compact segmented control for 2-4 mutually exclusive settings options. */
export function SettingsSegmentedControl<T extends string>({
  ariaLabel,
  value,
  options,
  disabled = false,
  onChange,
}: {
  ariaLabel: string
  value: T | null
  options: readonly { value: T; label: string; disabled?: boolean }[]
  disabled?: boolean
  onChange: (value: T) => void
}) {
  return (
    <RadioGroup
      aria-label={ariaLabel}
      value={value}
      disabled={disabled}
      onValueChange={(next) => onChange(next as T)}
      className="inline-flex rounded-lg bg-muted p-0.5 data-disabled:opacity-50"
    >
      {options.map((option) => (
        <Radio.Root
          key={option.value}
          value={option.value}
          disabled={option.disabled}
          className={`inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium text-muted-foreground outline-none transition-colors hover:text-foreground focus-visible:ring-3 focus-visible:ring-ring/50 data-checked:bg-background data-checked:text-foreground data-checked:shadow-xs${option.disabled && !disabled ? ' opacity-50' : ''}`}
        >
          {option.label}
        </Radio.Root>
      ))}
    </RadioGroup>
  )
}
