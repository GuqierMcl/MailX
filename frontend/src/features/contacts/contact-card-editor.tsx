import { useMemo, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  ArrowDown01Icon,
  Cancel01Icon,
  SparklesIcon,
  StarIcon,
  Tick02Icon,
} from '@hugeicons/core-free-icons'
import type { Contact, ContactEmailInput, ContactGroup, UpsertContactInput } from '@/generated/accounts'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Avatar, AvatarFallback } from '@/components/ui/avatar'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Spinner } from '@/components/ui/spinner'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/toast'
import { useAssistantUsable } from '@/features/ai/use-assistant-usable'
import { isValidAddress } from '@/features/composer/address-parse'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import type { MailxClient } from '@/lib/mailx-client'
import { cn } from '@/lib/utils'

export type ContactEditorInitial =
  | { mode: 'create'; prefill?: { displayName?: string; address?: string; company?: string; title?: string; phone?: string } }
  | { mode: 'edit'; contact: Contact }

type DraftEmail = { address: string; label: string; isPrimary: boolean }

function hueFor(address: string) {
  let hash = 0x811c9dc5
  for (const char of address.trim().toLowerCase()) {
    hash = Math.imul(hash ^ char.codePointAt(0)!, 0x01000193)
  }
  return (hash >>> 0) % 360
}

function nameInitial(name: string, address: string) {
  const source = name.trim() || address.trim()
  return Array.from(source)[0]?.toUpperCase() ?? '?'
}

export function ContactAvatar({
  name,
  address,
  size = 'default',
}: {
  name: string
  address: string
  size?: 'sm' | 'default' | 'lg'
}) {
  return (
    <Avatar
      size={size === 'lg' ? 'lg' : size === 'sm' ? 'sm' : 'default'}
      className={cn('shrink-0', size === 'lg' && 'size-12')}
    >
      <AvatarFallback
        className={cn('text-white', size === 'lg' ? 'text-base font-medium' : size === 'sm' ? 'text-[10px]' : 'text-[11px]')}
        style={{ backgroundColor: `hsl(${hueFor(address || name)} 45% 42%)` }}
      >
        {nameInitial(name, address)}
      </AvatarFallback>
    </Avatar>
  )
}

export function ContactCardEditor({
  client,
  initial,
  groups,
  busy,
  onCancel,
  onSubmit,
  onCreateGroup,
}: {
  client: MailxClient
  initial: ContactEditorInitial
  groups: readonly ContactGroup[]
  busy: boolean
  onCancel: () => void
  onSubmit: (request: UpsertContactInput) => void
  onCreateGroup: (name: string) => Promise<ContactGroup | null>
}) {
  useTranslation('contacts')
  const assistant = useAssistantUsable(client)
  const existing = initial.mode === 'edit' ? initial.contact : null
  const prefill = initial.mode === 'create' ? initial.prefill : undefined

  const [displayName, setDisplayName] = useState(existing?.displayName ?? prefill?.displayName ?? '')
  const [emails, setEmails] = useState<DraftEmail[]>(() => {
    if (existing && existing.emails.length > 0) {
      return existing.emails.map((email) => ({ address: email.address, label: email.label, isPrimary: email.isPrimary }))
    }
    return [{ address: prefill?.address ?? '', label: '', isPrimary: true }]
  })
  const [company, setCompany] = useState(existing?.company ?? prefill?.company ?? '')
  const [title, setTitle] = useState(existing?.title ?? prefill?.title ?? '')
  const [phone, setPhone] = useState(existing?.phone ?? prefill?.phone ?? '')
  const [notes, setNotes] = useState(existing?.notes ?? '')
  const [isStarred, setIsStarred] = useState(existing?.isStarred ?? false)
  const [groupIds, setGroupIds] = useState<string[]>(existing?.groupIds ?? [])
  const [problem, setProblem] = useState<string | null>(null)

  const [groupPickerOpen, setGroupPickerOpen] = useState(false)
  const [groupQuery, setGroupQuery] = useState('')
  const [creatingGroup, setCreatingGroup] = useState(false)

  const [aiBusy, setAiBusy] = useState(false)
  const [aiConsentOpen, setAiConsentOpen] = useState(false)

  const primaryAddr = (emails.find((e) => e.isPrimary) ?? emails[0])?.address ?? ''
  const validAddresses = useMemo(
    () => emails.map((e) => e.address.trim().toLowerCase()).filter((a) => isValidAddress(a)),
    [emails],
  )
  const groupById = useMemo(() => new Map(groups.map((g) => [g.id, g])), [groups])

  const updateEmail = (index: number, change: Partial<DraftEmail>) => {
    setEmails((rows) => rows.map((row, i) => (i === index ? { ...row, ...change } : row)))
  }
  const removeEmail = (index: number) => {
    setEmails((rows) => {
      const next = rows.filter((_, i) => i !== index)
      if (next.length > 0 && !next.some((row) => row.isPrimary)) next[0] = { ...next[0], isPrimary: true }
      return next
    })
  }
  const setPrimary = (index: number) => {
    setEmails((rows) => rows.map((row, i) => ({ ...row, isPrimary: i === index })))
  }
  const toggleGroup = (groupId: string) => {
    setGroupIds((current) => (current.includes(groupId) ? current.filter((id) => id !== groupId) : [...current, groupId]))
  }

  const trimmedGroupQuery = groupQuery.trim()
  const filteredGroups = useMemo(() => {
    const q = trimmedGroupQuery.toLowerCase()
    if (!q) return groups
    return groups.filter((g) => g.name.toLowerCase().includes(q))
  }, [groups, trimmedGroupQuery])
  const exactGroupExists = useMemo(
    () => groups.some((g) => g.name.trim().toLowerCase() === trimmedGroupQuery.toLowerCase()),
    [groups, trimmedGroupQuery],
  )

  const createAndAssignGroup = async () => {
    if (!trimmedGroupQuery || creatingGroup) return
    setCreatingGroup(true)
    try {
      const created = await onCreateGroup(trimmedGroupQuery)
      if (created) {
        setGroupIds((current) => (current.includes(created.id) ? current : [...current, created.id]))
        setGroupQuery('')
      }
    } finally {
      setCreatingGroup(false)
    }
  }

  const runAiExtract = async () => {
    if (aiBusy || validAddresses.length === 0) return
    setAiBusy(true)
    try {
      const result = await client.extractContactSignatureAi(validAddresses)
      if (result.needsConsent) {
        setAiConsentOpen(true)
        return
      }
      const profile = result.profile
      const applied = Boolean(profile?.company || profile?.title || profile?.phone || (profile?.displayName && !displayName.trim()))
      if (!profile || !applied) {
        toast.info(t('contacts:signatureAiEmpty'))
        return
      }
      if (!displayName.trim() && profile.displayName) setDisplayName(profile.displayName)
      if (profile.company) setCompany(profile.company)
      if (profile.title) setTitle(profile.title)
      if (profile.phone) setPhone(profile.phone)
      toast.success(t('contacts:signatureAiDone'))
    } catch (error) {
      toast.error(t('contacts:signatureAiFailed'), { description: errorText(error) })
    } finally {
      setAiBusy(false)
    }
  }

  const grantConsentAndExtract = async () => {
    setAiConsentOpen(false)
    setAiBusy(true)
    try {
      await client.assistantGrantConsent('summary')
      const result = await client.extractContactSignatureAi(validAddresses)
      const profile = result.profile
      const applied = Boolean(profile?.company || profile?.title || profile?.phone || (profile?.displayName && !displayName.trim()))
      if (!profile || !applied) {
        toast.info(t('contacts:signatureAiEmpty'))
        return
      }
      if (!displayName.trim() && profile.displayName) setDisplayName(profile.displayName)
      if (profile.company) setCompany(profile.company)
      if (profile.title) setTitle(profile.title)
      if (profile.phone) setPhone(profile.phone)
      toast.success(t('contacts:signatureAiDone'))
    } catch (error) {
      toast.error(t('contacts:signatureAiFailed'), { description: errorText(error) })
    } finally {
      setAiBusy(false)
    }
  }

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const name = displayName.trim()
    if (!name) {
      setProblem(t('contacts:validationName'))
      return
    }
    const cleaned: ContactEmailInput[] = emails
      .map((row) => ({ address: row.address.trim().toLowerCase(), label: row.label.trim(), isPrimary: row.isPrimary }))
      .filter((row) => row.address !== '')
    if (cleaned.length === 0 || cleaned.some((row) => !isValidAddress(row.address))) {
      setProblem(t('contacts:validationEmail'))
      return
    }
    const seen = new Set<string>()
    const unique = cleaned.filter((row) => {
      if (seen.has(row.address)) return false
      seen.add(row.address)
      return true
    })
    const primaryIdx = unique.findIndex((row) => row.isPrimary)
    const normalizedEmails = unique.map((row, i) => ({ ...row, isPrimary: primaryIdx >= 0 ? i === primaryIdx : i === 0 }))
    setProblem(null)
    onSubmit({
      ...(existing ? { id: existing.id } : {}),
      displayName: name,
      emails: normalizedEmails,
      company: company.trim(),
      title: title.trim(),
      phone: phone.trim(),
      notes: notes.trim(),
      isStarred,
      groupIds,
    })
  }

  const emailPresets = [
    t('contacts:emailLabelWork'),
    t('contacts:emailLabelPersonal'),
    t('contacts:emailLabelOther'),
  ]

  return (
    <>
      <form
        className="flex flex-col gap-4 rounded-2xl bg-card p-5 shadow-xs ring-1 ring-foreground/8"
        onSubmit={submit}
        aria-label={existing ? t('contacts:edit') : t('contacts:newContact')}
      >
        <div className="flex items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-3">
            <ContactAvatar name={displayName} address={primaryAddr} size="lg" />
            <div className="min-w-0">
              <h2 className="truncate text-base font-semibold">
                {existing ? t('contacts:edit') : t('contacts:newContact')}
              </h2>
              {primaryAddr && (
                <div className="truncate text-xs text-muted-foreground select-text">{primaryAddr}</div>
              )}
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              aria-label={t('contacts:starredLabel')}
              aria-pressed={isStarred}
              onClick={() => setIsStarred((v) => !v)}
            >
              <HugeiconsIcon
                icon={StarIcon}
                className={cn('size-4', isStarred && 'text-amber-500')}
                fill={isStarred ? 'currentColor' : 'none'}
              />
            </Button>
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onCancel}>
              {t('contacts:cancel')}
            </Button>
            <Button type="submit" size="sm" disabled={busy}>
              {t('contacts:save')}
            </Button>
          </div>
        </div>

        {problem && <p role="alert" className="text-xs text-destructive">{problem}</p>}

        <label className="flex flex-col gap-1 text-xs font-medium text-muted-foreground">
          {t('contacts:displayName')}
          <Input
            value={displayName}
            onChange={(event) => setDisplayName(event.target.value)}
            maxLength={120}
            placeholder={t('contacts:displayNamePlaceholder')}
            autoFocus
            className="text-sm text-foreground"
          />
        </label>

        <div className="flex flex-col gap-2">
          <span className="text-xs font-medium text-muted-foreground">{t('contacts:emails')}</span>
          {emails.map((row, index) => (
            <div key={index} className="flex flex-wrap items-center gap-1.5 sm:flex-nowrap">
              <Input
                value={row.address}
                onChange={(event) => updateEmail(index, { address: event.target.value })}
                placeholder={t('contacts:emailPlaceholder')}
                aria-label={`${t('contacts:emails')} ${index + 1}`}
                className="min-w-0 flex-1 text-sm"
              />
              <EmailLabelInput
                value={row.label}
                presets={emailPresets}
                ariaLabel={`${t('contacts:emailLabelPlaceholder')} ${index + 1}`}
                onChange={(next) => updateEmail(index, { label: next })}
              />
              <Button
                type="button"
                size="sm"
                variant={row.isPrimary ? 'secondary' : 'ghost'}
                className="h-8 shrink-0 px-2 text-xs"
                aria-pressed={row.isPrimary}
                title={t('contacts:setPrimary')}
                onClick={() => setPrimary(index)}
              >
                {t('contacts:primary')}
              </Button>
              <Button
                type="button"
                size="icon-sm"
                variant="ghost"
                aria-label={`${t('contacts:removeEmail')} ${index + 1}`}
                disabled={emails.length <= 1}
                onClick={() => removeEmail(index)}
              >
                <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
              </Button>
            </div>
          ))}
          <div>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs text-muted-foreground hover:text-foreground"
              onClick={() => setEmails((rows) => [...rows, { address: '', label: '', isPrimary: rows.length === 0 }])}
            >
              <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
              {t('contacts:addEmail')}
            </Button>
          </div>
        </div>

        <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
          <label className="flex flex-col gap-1 text-xs font-medium text-muted-foreground">
            {t('contacts:company')}
            <Input value={company} onChange={(event) => setCompany(event.target.value)} maxLength={160} className="text-sm text-foreground" />
          </label>
          <label className="flex flex-col gap-1 text-xs font-medium text-muted-foreground">
            {t('contacts:titleLabel')}
            <Input value={title} onChange={(event) => setTitle(event.target.value)} maxLength={160} className="text-sm text-foreground" />
          </label>
          <label className="flex flex-col gap-1 text-xs font-medium text-muted-foreground">
            {t('contacts:phone')}
            <Input value={phone} onChange={(event) => setPhone(event.target.value)} maxLength={160} className="text-sm text-foreground" />
          </label>
        </div>

        <div className="flex flex-col gap-1.5">
          <span className="text-xs font-medium text-muted-foreground">{t('contacts:groupsLabel')}</span>
          <div className="flex flex-wrap items-center gap-1.5">
            {groupIds.map((gid) => {
              const g = groupById.get(gid)
              if (!g) return null
              return (
                <span
                  key={gid}
                  className="inline-flex items-center gap-1 rounded-full bg-muted px-2.5 py-0.5 text-xs text-foreground"
                >
                  <span>{g.name}</span>
                  <button
                    type="button"
                    aria-label={`${t('contacts:removeFromGroup')} ${g.name}`}
                    onClick={() => toggleGroup(gid)}
                    className="rounded-full p-0.5 text-muted-foreground hover:text-foreground"
                  >
                    <HugeiconsIcon icon={Cancel01Icon} className="size-3" />
                  </button>
                </span>
              )
            })}
            <Popover open={groupPickerOpen} onOpenChange={setGroupPickerOpen}>
              <PopoverTrigger
                className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-full bg-muted/60 px-2.5 text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
              >
                <HugeiconsIcon icon={Add01Icon} className="size-3" />
                <span>{t('contacts:addToGroup')}</span>
              </PopoverTrigger>
              <PopoverContent align="start" className="w-60 p-2">
                <Input
                  value={groupQuery}
                  onChange={(event) => setGroupQuery(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter' && trimmedGroupQuery && !exactGroupExists) {
                      event.preventDefault()
                      void createAndAssignGroup()
                    }
                  }}
                  placeholder={t('contacts:groupPickerPlaceholder')}
                  className="mb-1.5 h-7 text-xs"
                  autoFocus
                />
                <div className="flex max-h-44 flex-col gap-0.5 overflow-y-auto">
                  {filteredGroups.map((group) => {
                    const selected = groupIds.includes(group.id)
                    return (
                      <button
                        key={group.id}
                        type="button"
                        onClick={() => toggleGroup(group.id)}
                        className="flex items-center justify-between rounded-md px-2 py-1.5 text-left text-xs transition-colors hover:bg-foreground/5"
                      >
                        <span className="truncate">{group.name}</span>
                        {selected && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 shrink-0 text-primary" />}
                      </button>
                    )
                  })}
                  {trimmedGroupQuery && !exactGroupExists && (
                    <button
                      type="button"
                      disabled={creatingGroup}
                      onClick={() => void createAndAssignGroup()}
                      className="flex items-center gap-1.5 rounded-md px-2 py-1.5 text-left text-xs font-medium text-primary transition-colors hover:bg-primary/10"
                    >
                      <HugeiconsIcon icon={Add01Icon} className="size-3.5 shrink-0" />
                      <span className="truncate">{t('contacts:groupPickerCreate', { name: trimmedGroupQuery })}</span>
                    </button>
                  )}
                  {filteredGroups.length === 0 && !trimmedGroupQuery && (
                    <p className="px-2 py-1 text-xs text-muted-foreground">{t('contacts:noGroups')}</p>
                  )}
                </div>
              </PopoverContent>
            </Popover>
          </div>
        </div>

        <label className="flex flex-col gap-1 text-xs font-medium text-muted-foreground">
          {t('contacts:notes')}
          <Textarea value={notes} onChange={(event) => setNotes(event.target.value)} maxLength={4000} rows={3} className="text-sm text-foreground" />
        </label>

        {assistant.usable && validAddresses.length > 0 && (
          <div className="flex items-center justify-between gap-2 pt-1">
            <Button
              type="button"
              size="sm"
              variant="ghost"
              className="h-7 gap-1.5 px-2.5 text-xs text-muted-foreground hover:text-foreground"
              disabled={aiBusy || busy}
              onClick={() => void runAiExtract()}
            >
              {aiBusy
                ? <Spinner className="size-3.5" />
                : <HugeiconsIcon icon={SparklesIcon} className="size-3.5 text-primary" />}
              <span>{aiBusy ? t('contacts:signatureAiExtracting') : t('contacts:signatureAiExtract')}</span>
            </Button>
          </div>
        )}
      </form>

      <AlertDialog open={aiConsentOpen} onOpenChange={setAiConsentOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('contacts:signatureAiConsentTitle')}</AlertDialogTitle>
            <AlertDialogDescription>{t('contacts:signatureAiConsentBody')}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('contacts:cancel')}</AlertDialogCancel>
            <AlertDialogAction onClick={() => void grantConsentAndExtract()}>
              {t('contacts:signatureAiConsentAllow')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}

function EmailLabelInput({
  value,
  presets,
  ariaLabel,
  onChange,
}: {
  value: string
  presets: string[]
  ariaLabel: string
  onChange: (next: string) => void
}) {
  const [open, setOpen] = useState(false)
  return (
    <div className="flex w-32 shrink-0 items-center gap-0.5">
      <Input
        value={value}
        onChange={(event) => onChange(event.target.value)}
        placeholder={t('contacts:emailLabelPlaceholder')}
        aria-label={ariaLabel}
        maxLength={40}
        className="h-8 min-w-0 flex-1 text-xs"
      />
      <Popover open={open} onOpenChange={setOpen}>
        <PopoverTrigger
          aria-label={ariaLabel}
          className="flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground"
        >
          <HugeiconsIcon icon={ArrowDown01Icon} className="size-3.5" />
        </PopoverTrigger>
        <PopoverContent align="end" className="w-28 p-1">
          {presets.map((preset) => (
            <button
              key={preset}
              type="button"
              onClick={() => { onChange(preset); setOpen(false) }}
              className="flex w-full items-center justify-between rounded-md px-2 py-1 text-left text-xs hover:bg-foreground/5"
            >
              <span>{preset}</span>
              {value.trim() === preset && <HugeiconsIcon icon={Tick02Icon} className="size-3 text-primary" />}
            </button>
          ))}
        </PopoverContent>
      </Popover>
    </div>
  )
}
