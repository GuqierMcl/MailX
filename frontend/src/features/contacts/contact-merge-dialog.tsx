import { useMemo, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import type { Contact, ContactGroup, MergeContactsInput } from '@/generated/accounts'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Input } from '@/components/ui/input'
import { Textarea } from '@/components/ui/textarea'
import { t } from '@/i18n'
import { cn } from '@/lib/utils'

function uniqueNonEmpty(values: string[]): string[] {
  const out: string[] = []
  const seen = new Set<string>()
  for (const raw of values) {
    const trimmed = raw.trim()
    if (!trimmed) continue
    const key = trimmed.toLowerCase()
    if (!seen.has(key)) {
      seen.add(key)
      out.push(trimmed)
    }
  }
  return out
}

export function ContactMergeDialog({
  contacts,
  groups,
  busy,
  onOpenChange,
  onConfirm,
}: {
  contacts: Contact[]
  groups: readonly ContactGroup[]
  busy: boolean
  onOpenChange: (open: boolean) => void
  onConfirm: (request: MergeContactsInput) => void
}) {
  useTranslation('contacts')
  const open = contacts.length >= 2
  const key = contacts.map((c) => c.id).join('|')
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-w-lg">
        {open && (
          <MergeForm
            key={key}
            contacts={contacts}
            groups={groups}
            busy={busy}
            onCancel={() => onOpenChange(false)}
            onConfirm={onConfirm}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function MergeForm({
  contacts,
  groups,
  busy,
  onCancel,
  onConfirm,
}: {
  contacts: Contact[]
  groups: readonly ContactGroup[]
  busy: boolean
  onCancel: () => void
  onConfirm: (request: MergeContactsInput) => void
}) {
  const target = contacts[0]
  const nameChoices = useMemo(() => uniqueNonEmpty(contacts.map((c) => c.displayName)), [contacts])
  const companyChoices = useMemo(() => uniqueNonEmpty(contacts.map((c) => c.company)), [contacts])
  const titleChoices = useMemo(() => uniqueNonEmpty(contacts.map((c) => c.title)), [contacts])
  const phoneChoices = useMemo(() => uniqueNonEmpty(contacts.map((c) => c.phone)), [contacts])
  const mergedEmails = useMemo(() => {
    const list: { address: string; label: string }[] = []
    const seen = new Set<string>()
    for (const c of contacts) {
      for (const e of c.emails) {
        if (!seen.has(e.address)) {
          seen.add(e.address)
          list.push({ address: e.address, label: e.label })
        }
      }
    }
    return list
  }, [contacts])
  const mergedGroupNames = useMemo(() => {
    const byId = new Map(groups.map((g) => [g.id, g.name]))
    const seen = new Set<string>()
    const names: string[] = []
    for (const c of contacts) {
      for (const gid of c.groupIds) {
        if (seen.has(gid)) continue
        seen.add(gid)
        const name = byId.get(gid)
        if (name) names.push(name)
      }
    }
    return names
  }, [contacts, groups])

  const defaultNotes = useMemo(
    () => uniqueNonEmpty(contacts.map((c) => c.notes)).join('\n\n'),
    [contacts],
  )

  const [displayName, setDisplayName] = useState(nameChoices[0] ?? target.displayName)
  const [primaryAddress, setPrimaryAddress] = useState(
    () => target.emails.find((e) => e.isPrimary)?.address ?? mergedEmails[0]?.address ?? '',
  )
  const [company, setCompany] = useState(companyChoices[0] ?? '')
  const [title, setTitle] = useState(titleChoices[0] ?? '')
  const [phone, setPhone] = useState(phoneChoices[0] ?? '')
  const [notes, setNotes] = useState(defaultNotes)
  const isStarred = contacts.some((c) => c.isStarred)

  const submit = (event: FormEvent) => {
    event.preventDefault()
    const cleanName = displayName.trim()
    if (!cleanName) return
    onConfirm({
      targetId: target.id,
      sourceIds: contacts.slice(1).map((c) => c.id),
      displayName: cleanName,
      primaryAddress: primaryAddress || null,
      company: company.trim(),
      title: title.trim(),
      phone: phone.trim(),
      notes: notes.trim(),
      isStarred,
    })
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-3.5">
      <DialogHeader>
        <DialogTitle>{t('contacts:mergeTitle')}</DialogTitle>
        <DialogDescription>{t('contacts:mergeDescription', { count: contacts.length })}</DialogDescription>
      </DialogHeader>

      <div className="flex max-h-[60vh] flex-col gap-3 overflow-y-auto pr-0.5">
        <FieldChoice
          label={t('contacts:mergeTargetName')}
          value={displayName}
          choices={nameChoices}
          onChange={setDisplayName}
        />

        <div className="flex flex-col gap-1.5">
          <span className="text-xs font-medium text-muted-foreground">
            {t('contacts:mergeEmailsPreview', { count: mergedEmails.length })}
          </span>
          <div className="flex flex-wrap gap-1.5">
            {mergedEmails.map((email) => {
              const active = primaryAddress === email.address
              return (
                <button
                  key={email.address}
                  type="button"
                  aria-pressed={active}
                  onClick={() => {
                    if (window.getSelection()?.toString()) return
                    setPrimaryAddress(email.address)
                  }}
                  className={cn(
                    'flex items-center gap-1.5 rounded-full px-2.5 py-1 text-xs transition-colors',
                    active
                      ? 'bg-primary/12 font-medium text-primary ring-1 ring-primary/30'
                      : 'bg-muted/60 text-foreground/85 hover:bg-muted',
                  )}
                >
                  <span className="select-text">{email.address}</span>
                  {active && <span className="text-[10px] opacity-80">· {t('contacts:primary')}</span>}
                </button>
              )
            })}
          </div>
        </div>

        {(companyChoices.length > 0 || titleChoices.length > 0) && (
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            <FieldChoice label={t('contacts:mergeCompany')} value={company} choices={companyChoices} onChange={setCompany} />
            <FieldChoice label={t('contacts:mergeTitleField')} value={title} choices={titleChoices} onChange={setTitle} />
          </div>
        )}

        {phoneChoices.length > 0 && (
          <FieldChoice label={t('contacts:mergePhone')} value={phone} choices={phoneChoices} onChange={setPhone} />
        )}

        {mergedGroupNames.length > 0 && (
          <div className="flex flex-col gap-1">
            <span className="text-xs font-medium text-muted-foreground">{t('contacts:mergeGroupsPreview')}</span>
            <div className="flex flex-wrap gap-1">
              {mergedGroupNames.map((name) => (
                <span key={name} className="rounded-full bg-muted px-2 py-0.5 text-xs text-foreground/85">
                  {name}
                </span>
              ))}
            </div>
          </div>
        )}

        <label className="flex flex-col gap-1 text-xs font-medium text-muted-foreground">
          {t('contacts:mergeNotes')}
          <Textarea value={notes} onChange={(event) => setNotes(event.target.value)} rows={3} maxLength={4000} />
        </label>
      </div>

      <DialogFooter>
        <Button type="button" variant="ghost" disabled={busy} onClick={onCancel}>{t('contacts:cancel')}</Button>
        <Button type="submit" disabled={busy || !displayName.trim()}>{t('contacts:mergeConfirm')}</Button>
      </DialogFooter>
    </form>
  )
}

function FieldChoice({
  label,
  value,
  choices,
  onChange,
}: {
  label: string
  value: string
  choices: string[]
  onChange: (next: string) => void
}) {
  return (
    <div className="flex flex-col gap-1">
      <label className="text-xs font-medium text-muted-foreground">
        {label}
        <Input value={value} onChange={(event) => onChange(event.target.value)} className="mt-1 h-8 text-sm" />
      </label>
      {choices.length > 1 && (
        <div className="flex flex-wrap gap-1">
          {choices.map((option) => (
            <button
              key={option}
              type="button"
              onClick={() => onChange(option)}
              className={cn(
                'rounded-full px-2 py-0.5 text-[11px] transition-colors',
                value.trim() === option
                  ? 'bg-primary/12 font-medium text-primary'
                  : 'bg-muted/60 text-muted-foreground hover:bg-muted hover:text-foreground',
              )}
            >
              {option}
            </button>
          ))}
        </div>
      )}
    </div>
  )
}
