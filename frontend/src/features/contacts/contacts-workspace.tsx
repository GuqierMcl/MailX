import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import {
  Add01Icon,
  Attachment01Icon,
  Cancel01Icon,
  Copy01Icon,
  Delete02Icon,
  Download04Icon,
  Folder01Icon,
  Mail01Icon,
  PencilEdit02Icon,
  RefreshIcon,
  Search01Icon,
  SquareLock02Icon,
  StarIcon,
  Tick02Icon,
  UserIcon,
  UserMultiple02Icon,
} from '@hugeicons/core-free-icons'
import type {
  CollectedContact,
  Contact,
  ContactEmailInput,
  ContactGroup,
  EmailSummary,
  FolderRole,
  MailAddress,
  UpsertContactInput,
} from '@/generated/accounts'
import { Avatar, AvatarFallback } from '@/components/ui/avatar'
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
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { ErrorNotice } from '@/components/error-notice'
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { Input } from '@/components/ui/input'
import { Spinner } from '@/components/ui/spinner'
import { Switch } from '@/components/ui/switch'
import { Textarea } from '@/components/ui/textarea'
import { toast } from '@/components/ui/toast'
import { isValidAddress } from '@/features/composer/address-parse'
import { emailQuery, formatListTime } from '@/features/mail/format'
import { useSenderRules } from '@/features/mail/use-sender-rules'
import { useOpenPgpState } from '@/features/settings/openpgp-queries'
import { useSettings } from '@/features/settings/settings-queries'
import { errorText } from '@/i18n/errors'
import { t } from '@/i18n'
import { supports } from '@/lib/host/capabilities'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys, mailKeys } from '@/lib/query-client'
import { cn } from '@/lib/utils'

type ListFilter = { kind: 'all' } | { kind: 'starred' } | { kind: 'collected' } | { kind: 'group'; groupId: string }

type EditorState =
  | { mode: 'create'; prefill?: { displayName?: string; address?: string } }
  | { mode: 'edit'; contact: Contact }
  | null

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

function ContactAvatar({ name, address }: { name: string; address: string }) {
  return (
    <Avatar size="default" className="shrink-0">
      <AvatarFallback className="text-[11px] text-white" style={{ backgroundColor: `hsl(${hueFor(address)} 45% 42%)` }}>
        {nameInitial(name, address)}
      </AvatarFallback>
    </Avatar>
  )
}

function primaryAddress(contact: Contact): string {
  return (contact.emails.find((email) => email.isPrimary) ?? contact.emails[0])?.address ?? ''
}

export type ContactsWorkspaceProps = {
  client: MailxClient
  accountIds?: string[]
  onComposeTo?: (recipient: MailAddress, accountId?: string) => void
  onComposeToGroup?: (recipients: MailAddress[]) => void
  onViewContactMail?: (person: { address: string; name: string | null; senderName?: string | null }) => void
  onOpenEmail?: (email: EmailSummary) => void
}

/**
 * The first-level Contacts workspace (contacts.md phase 1, batch 3): saved
 * contacts, starred, auto-collected correspondents, groups, vCard import/export,
 * and a detail pane with rules, OpenPGP status and bidirectional correspondence.
 */
export function ContactsWorkspace({ client, accountIds, onComposeTo, onComposeToGroup, onViewContactMail, onOpenEmail }: ContactsWorkspaceProps) {
  useTranslation('contacts')
  const queryClient = useQueryClient()
  const fileInput = useRef<HTMLInputElement>(null)
  const [filter, setFilter] = useState<ListFilter>({ kind: 'all' })
  const [query, setQuery] = useState('')
  const [selectedContactId, setSelectedContactId] = useState<string | null>(null)
  const [selectedCollectedAddress, setSelectedCollectedAddress] = useState<string | null>(null)
  const [editor, setEditor] = useState<EditorState>(null)
  const [newGroupOpen, setNewGroupOpen] = useState(false)
  const [newGroupName, setNewGroupName] = useState('')
  const [renamingGroupId, setRenamingGroupId] = useState<string | null>(null)
  const [renamingGroupName, setRenamingGroupName] = useState('')
  const [groupPendingDelete, setGroupPendingDelete] = useState<ContactGroup | null>(null)
  const [contactPendingDelete, setContactPendingDelete] = useState<Contact | null>(null)
  const [busy, setBusy] = useState(false)

  const contactsQuery = useQuery({
    queryKey: contactKeys.list(),
    queryFn: () => client.listContacts(),
  })
  const groupsQuery = useQuery({
    queryKey: contactKeys.groups(),
    queryFn: () => client.listContactGroups(),
  })
  const collectedQuery = useQuery({
    queryKey: contactKeys.collected(filter.kind === 'collected' ? (query.trim() || null) : null),
    queryFn: () => client.listCollectedContacts({ query: query.trim() || undefined, limit: 200 }),
    enabled: filter.kind === 'collected',
  })
  const suppressionsQuery = useQuery({
    queryKey: contactKeys.suppressions(),
    queryFn: () => client.listSuppressedSuggestions(),
    enabled: filter.kind === 'collected',
  })

  const contacts = useMemo(() => contactsQuery.data ?? [], [contactsQuery.data])
  const groups = useMemo(() => groupsQuery.data ?? [], [groupsQuery.data])
  const groupNameById = useMemo(() => new Map(groups.map((group) => [group.id, group.name])), [groups])
  const normalizedQuery = query.trim().toLowerCase()

  const filteredContacts = useMemo(() => {
    return contacts.filter((contact) => {
      if (filter.kind === 'starred' && !contact.isStarred) return false
      if (filter.kind === 'group' && !contact.groupIds.includes(filter.groupId)) return false
      if (!normalizedQuery) return true
      return contact.displayName.toLowerCase().includes(normalizedQuery)
        || contact.company.toLowerCase().includes(normalizedQuery)
        || contact.title.toLowerCase().includes(normalizedQuery)
        || contact.notes.toLowerCase().includes(normalizedQuery)
        || contact.emails.some((email) => email.address.toLowerCase().includes(normalizedQuery))
        || contact.groupIds.some((gid) => (groupNameById.get(gid) ?? '').toLowerCase().includes(normalizedQuery))
    })
  }, [contacts, filter, normalizedQuery, groupNameById])

  const selectedContact = selectedContactId ? contacts.find((contact) => contact.id === selectedContactId) ?? null : null
  const selectedCollected = filter.kind === 'collected' && selectedCollectedAddress
    ? (collectedQuery.data ?? []).find((item) => item.address === selectedCollectedAddress) ?? null
    : null

  const invalidateContacts = () => {
    void queryClient.invalidateQueries({ queryKey: contactKeys.all })
  }

  const saveContactMutation = useMutation({
    mutationFn: (request: UpsertContactInput) => client.upsertContact(request),
    onSuccess: (saved) => {
      invalidateContacts()
      setEditor(null)
      setSelectedContactId(saved.id)
      toast.success(t('contacts:contactSaved'))
    },
    onError: (error) => toast.error(t('contacts:saveFailed'), { description: errorText(error) }),
  })

  const deleteContactMutation = useMutation({
    mutationFn: (id: string) => client.deleteContact(id),
    onSuccess: (_deleted, id) => {
      invalidateContacts()
      if (selectedContactId === id) setSelectedContactId(null)
      setContactPendingDelete(null)
      toast.success(t('contacts:contactDeleted'))
    },
    onError: (error) => {
      setContactPendingDelete(null)
      toast.error(t('contacts:deleteFailed'), { description: errorText(error) })
    },
  })

  const toggleStarMutation = useMutation({
    mutationFn: (contact: Contact) => client.upsertContact({
      id: contact.id,
      displayName: contact.displayName,
      emails: contact.emails.map((email) => ({ address: email.address, label: email.label, isPrimary: email.isPrimary })),
      company: contact.company,
      title: contact.title,
      phone: contact.phone,
      notes: contact.notes,
      isStarred: !contact.isStarred,
      groupIds: contact.groupIds,
    }),
    onSuccess: () => invalidateContacts(),
    onError: (error) => toast.error(t('contacts:saveFailed'), { description: errorText(error) }),
  })

  const createGroup = async (event: FormEvent) => {
    event.preventDefault()
    const name = newGroupName.trim()
    if (!name) return
    setBusy(true)
    try {
      await client.upsertContactGroup({ name })
      invalidateContacts()
      void groupsQuery.refetch()
      setNewGroupName('')
      setNewGroupOpen(false)
      toast.success(t('contacts:groupSaved'))
    } catch (error) {
      toast.error(t('contacts:saveFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const renameGroup = async (event: FormEvent, group: ContactGroup) => {
    event.preventDefault()
    const name = renamingGroupName.trim()
    if (!name || name === group.name) {
      setRenamingGroupId(null)
      return
    }
    setBusy(true)
    try {
      await client.upsertContactGroup({ id: group.id, name })
      invalidateContacts()
      void groupsQuery.refetch()
      setRenamingGroupId(null)
      toast.success(t('contacts:groupSaved'))
    } catch (error) {
      toast.error(t('contacts:saveFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const composeToGroup = (group: ContactGroup) => {
    const recipients: MailAddress[] = []
    for (const contact of contacts) {
      if (!contact.groupIds.includes(group.id)) continue
      const addr = primaryAddress(contact)
      if (addr) recipients.push({ name: contact.displayName, address: addr })
    }
    if (recipients.length === 0) {
      toast.info(t('contacts:groupEmpty'))
      return
    }
    if (onComposeToGroup) onComposeToGroup(recipients)
    else if (recipients[0]) onComposeTo?.(recipients[0])
  }

  const deleteGroup = async (group: ContactGroup) => {
    setBusy(true)
    try {
      await client.deleteContactGroup(group.id)
      invalidateContacts()
      if (filter.kind === 'group' && filter.groupId === group.id) setFilter({ kind: 'all' })
      setGroupPendingDelete(null)
      toast.success(t('contacts:groupDeleted'))
    } catch (error) {
      setGroupPendingDelete(null)
      toast.error(t('contacts:deleteFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const suppressCollected = async (item: CollectedContact) => {
    try {
      await client.setSuggestionSuppression(item.address, true)
      invalidateContacts()
      void collectedQuery.refetch()
      void suppressionsQuery.refetch()
      if (selectedCollectedAddress === item.address) setSelectedCollectedAddress(null)
      toast.success(t('contacts:suppressed'))
    } catch (error) {
      toast.error(t('contacts:suppressFailed'), { description: errorText(error) })
    }
  }

  const restoreSuppression = async (address: string) => {
    try {
      await client.setSuggestionSuppression(address, false)
      invalidateContacts()
      void suppressionsQuery.refetch()
      void collectedQuery.refetch()
    } catch (error) {
      toast.error(t('contacts:suppressFailed'), { description: errorText(error) })
    }
  }

  const startCreateFromCollected = (item: CollectedContact) => {
    setEditor({
      mode: 'create',
      prefill: {
        displayName: item.name?.trim() || item.address.split('@')[0] || item.address,
        address: item.address,
      },
    })
  }

  const importVcardFile = async (file: File) => {
    setBusy(true)
    try {
      const text = await file.text()
      const result = await client.importContactsVcard(text)
      invalidateContacts()
      void collectedQuery.refetch()
      toast.success(t('contacts:importDone', { imported: result.imported, updated: result.updated, skipped: result.skipped }))
    } catch (error) {
      toast.error(t('contacts:importFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
      if (fileInput.current) fileInput.current.value = ''
    }
  }

  const exportVcard = async () => {
    if (contactsQuery.isPending) return
    if (contacts.length === 0) {
      toast.info(t('contacts:exportEmpty'))
      return
    }
    setBusy(true)
    try {
      if (supports('nativeSaveDialog') && client.saveContactsVcardFile) {
        const outcome = await client.saveContactsVcardFile()
        if (outcome.status === 'saved') {
          if (outcome.count === 0) toast.info(t('contacts:exportEmpty'))
          else toast.success(t('contacts:exportDone', { count: outcome.count }))
        }
        return
      }
      const result = await client.exportContactsVcard()
      if (result.count === 0) {
        toast.info(t('contacts:exportEmpty'))
        return
      }
      const blob = new Blob([result.vcardText], { type: 'text/vcard;charset=utf-8' })
      const url = URL.createObjectURL(blob)
      const link = document.createElement('a')
      link.href = url
      link.download = 'mailx-contacts.vcf'
      document.body.appendChild(link)
      link.click()
      link.remove()
      window.setTimeout(() => URL.revokeObjectURL(url), 1000)
      toast.success(t('contacts:exportDone', { count: result.count }))
    } catch (error) {
      toast.error(t('contacts:exportFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const navItemClass = (active: boolean) => cn(
    'flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left text-[0.8125rem] outline-none transition-colors hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring',
    active && 'mail-selected font-medium text-foreground',
  )

  return (
    <div data-slot="contacts-workspace" className="flex min-h-0 flex-1 overflow-hidden">
      <section
        className="flex w-72 shrink-0 flex-col overflow-hidden bg-mail-list md:w-80"
      >
        <div className="flex shrink-0 items-center justify-between gap-2 px-4 pt-4 pb-2">
          <h1 className="text-lg font-semibold tracking-tight">{t('contacts:title')}</h1>
          <div className="flex items-center gap-1">
            <Button type="button" size="sm" variant="ghost" className="h-8 px-2" disabled={busy}
              aria-label={t('contacts:importVcard')} title={t('contacts:importVcard')}
              onClick={() => fileInput.current?.click()}>
              <HugeiconsIcon icon={Folder01Icon} className="size-4" />
            </Button>
            <Button type="button" size="sm" variant="ghost" className="h-8 px-2" disabled={busy}
              aria-label={t('contacts:exportVcard')} title={t('contacts:exportVcard')} onClick={() => void exportVcard()}>
              <HugeiconsIcon icon={Download04Icon} className="size-4" />
            </Button>
            <Button type="button" size="sm" className="h-8 gap-1 px-2.5"
              onClick={() => { setSelectedCollectedAddress(null); setEditor({ mode: 'create' }) }}>
              <HugeiconsIcon icon={Add01Icon} className="size-4" />
              <span>{t('contacts:newContact')}</span>
            </Button>
          </div>
          <input
            ref={fileInput}
            type="file"
            accept=".vcf,text/vcard,text/x-vcard"
            className="hidden"
            aria-label={t('contacts:importVcard')}
            onChange={(event) => {
              const file = event.target.files?.[0]
              if (file) void importVcardFile(file)
            }}
          />
        </div>
        <div className="shrink-0 px-3 pb-2">
          <div className="relative">
            <HugeiconsIcon icon={Search01Icon} className="pointer-events-none absolute top-1/2 left-2.5 size-3.5 -translate-y-1/2 text-muted-foreground" aria-hidden />
            <Input
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={t('contacts:searchPlaceholder')}
              aria-label={t('contacts:searchPlaceholder')}
              className="h-8 pl-8 text-sm"
            />
          </div>
        </div>
        <nav aria-label={t('contacts:groupsManageLabel')} className="shrink-0 overflow-y-auto px-2 pb-2">
          <button type="button" className={navItemClass(filter.kind === 'all')} aria-pressed={filter.kind === 'all'}
            onClick={() => { setFilter({ kind: 'all' }); setSelectedCollectedAddress(null) }}>
            <HugeiconsIcon icon={UserMultiple02Icon} className="size-4 shrink-0 text-muted-foreground" />
            <span className="flex-1 truncate">{t('contacts:allContacts')}</span>
            <span className="text-xs text-muted-foreground tabular-nums">{contacts.length}</span>
          </button>
          <button type="button" className={navItemClass(filter.kind === 'starred')} aria-pressed={filter.kind === 'starred'}
            onClick={() => { setFilter({ kind: 'starred' }); setSelectedCollectedAddress(null) }}>
            <HugeiconsIcon icon={StarIcon} className="size-4 shrink-0 text-amber-500" />
            <span className="flex-1 truncate">{t('contacts:starred')}</span>
            <span className="text-xs text-muted-foreground tabular-nums">{contacts.filter((c) => c.isStarred).length}</span>
          </button>
          <button type="button" className={navItemClass(filter.kind === 'collected')} aria-pressed={filter.kind === 'collected'}
            onClick={() => { setFilter({ kind: 'collected' }); setEditor(null); setSelectedContactId(null) }}>
            <HugeiconsIcon icon={Mail01Icon} className="size-4 shrink-0 text-muted-foreground" />
            <span className="flex-1 truncate">{t('contacts:collected')}</span>
          </button>
          <div className="mt-2 flex items-center justify-between px-2.5 pt-1 pb-0.5">
            <span className="text-[11px] font-medium text-muted-foreground">{t('contacts:groups')}</span>
            <button type="button" className="rounded p-0.5 text-muted-foreground hover:text-foreground" aria-label={t('contacts:newGroup')}
              title={t('contacts:newGroup')} onClick={() => setNewGroupOpen((open) => !open)}>
              <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
            </button>
          </div>
          {newGroupOpen && (
            <form className="flex items-center gap-1 px-1.5 pb-1" onSubmit={(event) => void createGroup(event)}>
              <Input autoFocus value={newGroupName} onChange={(event) => setNewGroupName(event.target.value)}
                placeholder={t('contacts:groupNamePlaceholder')} aria-label={t('contacts:groupNamePlaceholder')} maxLength={80}
                className="h-7 text-xs" />
              <Button type="submit" size="sm" className="h-7 px-2 text-xs" disabled={busy || !newGroupName.trim()}>
                {t('contacts:create')}
              </Button>
            </form>
          )}
          {groupsQuery.isError ? (
            <div className="px-2 pb-1">
              <ErrorNotice
                message={t('contacts:loadFailed')}
                detail={errorText(groupsQuery.error)}
                actionLabel={t('contacts:retry')}
                onAction={() => void groupsQuery.refetch()}
              />
            </div>
          ) : groups.length === 0 ? (
            <div className="px-2.5 pb-1 text-xs text-muted-foreground">{t('contacts:noGroups')}</div>
          ) : groups.map((group) => (
            renamingGroupId === group.id ? (
              <form key={group.id} className="flex items-center gap-1 px-1.5 pb-1" onSubmit={(event) => void renameGroup(event, group)}>
                <Input
                  autoFocus
                  value={renamingGroupName}
                  onChange={(event) => setRenamingGroupName(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === 'Escape') {
                      event.preventDefault()
                      setRenamingGroupId(null)
                    }
                  }}
                  aria-label={`${t('contacts:renameGroup')} ${group.name}`}
                  maxLength={80}
                  className="h-7 text-xs"
                />
                <Button type="submit" size="sm" className="h-7 px-2 text-xs" disabled={busy || !renamingGroupName.trim()}>
                  {t('contacts:save')}
                </Button>
              </form>
            ) : (
              <div key={group.id} className="group/group-row flex items-center">
                <button type="button" className={cn(navItemClass(filter.kind === 'group' && filter.groupId === group.id), 'min-w-0 flex-1')}
                  aria-pressed={filter.kind === 'group' && filter.groupId === group.id}
                  onClick={() => { setFilter({ kind: 'group', groupId: group.id }); setSelectedCollectedAddress(null) }}>
                  <HugeiconsIcon icon={UserIcon} className="size-4 shrink-0 text-muted-foreground" />
                  <span className="flex-1 truncate">{group.name}</span>
                  <span className="text-xs text-muted-foreground tabular-nums">{group.memberCount}</span>
                </button>
                <div className="flex shrink-0 items-center opacity-0 transition-opacity focus-within:opacity-100 group-hover/group-row:opacity-100">
                  <button type="button" aria-label={`${t('contacts:composeGroup')} ${group.name}`} title={t('contacts:composeGroup')}
                    className="rounded p-1 text-muted-foreground hover:text-foreground"
                    onClick={() => composeToGroup(group)}>
                    <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
                  </button>
                  <button type="button" aria-label={`${t('contacts:renameGroup')} ${group.name}`} title={t('contacts:renameGroup')}
                    className="rounded p-1 text-muted-foreground hover:text-foreground"
                    onClick={() => { setRenamingGroupId(group.id); setRenamingGroupName(group.name) }}>
                    <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5" />
                  </button>
                  <button type="button" aria-label={`${t('contacts:deleteGroup')} ${group.name}`} title={t('contacts:deleteGroup')}
                    className="rounded p-1 text-muted-foreground hover:text-destructive"
                    onClick={() => setGroupPendingDelete(group)}>
                    <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
                  </button>
                </div>
              </div>
            )
          ))}
        </nav>
        <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-4" role="list" aria-label={t('contacts:listLabel')}>
          {filter.kind === 'collected' ? (
            collectedQuery.isPending ? (
              <div className="flex justify-center p-6"><Spinner className="size-5" /></div>
            ) : collectedQuery.isError ? (
              <div className="flex min-h-full flex-col p-3">
                <ErrorNotice
                  layout="centered"
                  message={t('contacts:loadFailed')}
                  detail={errorText(collectedQuery.error)}
                  actionLabel={t('contacts:retry')}
                  onAction={() => void collectedQuery.refetch()}
                />
              </div>
            ) : (collectedQuery.data ?? []).length === 0 ? (
              <Empty className="p-4">
                <EmptyHeader>
                  <EmptyMedia variant="icon"><HugeiconsIcon icon={Mail01Icon} /></EmptyMedia>
                  <EmptyTitle>{t('contacts:emptyCollected')}</EmptyTitle>
                  <EmptyDescription>{t('contacts:emptyCollectedHint')}</EmptyDescription>
                </EmptyHeader>
              </Empty>
            ) : (collectedQuery.data ?? []).map((item) => (
              <div key={item.address} role="listitem">
                <button
                  type="button"
                  onClick={() => { setSelectedCollectedAddress(item.address); setEditor(null) }}
                  className={cn(
                    'flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left outline-none transition-colors hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring',
                    selectedCollectedAddress === item.address && 'mail-selected',
                  )}
                >
                  <ContactAvatar name={item.name ?? ''} address={item.address} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-sm font-medium">{item.name?.trim() || item.address}</span>
                    <span className="block truncate text-xs text-muted-foreground">{item.address}</span>
                  </span>
                </button>
              </div>
            ))
          ) : contactsQuery.isPending ? (
            <div className="flex justify-center p-6"><Spinner className="size-5" /></div>
          ) : contactsQuery.isError ? (
            <div className="flex min-h-full flex-col p-3">
              <ErrorNotice
                layout="centered"
                message={t('contacts:loadFailed')}
                detail={errorText(contactsQuery.error)}
                actionLabel={t('contacts:retry')}
                onAction={() => void contactsQuery.refetch()}
              />
            </div>
          ) : filteredContacts.length === 0 ? (
            <Empty className="p-4">
              <EmptyHeader>
                <EmptyMedia variant="icon"><HugeiconsIcon icon={UserMultiple02Icon} /></EmptyMedia>
                <EmptyTitle>{contacts.length === 0 ? t('contacts:emptyContacts') : t('contacts:emptyList')}</EmptyTitle>
                <EmptyDescription>{t('contacts:emptyContactsHint')}</EmptyDescription>
              </EmptyHeader>
            </Empty>
          ) : filteredContacts.map((contact) => (
            <div key={contact.id} role="listitem">
              <button
                type="button"
                onClick={() => { setEditor(null); setSelectedContactId(contact.id) }}
                className={cn(
                  'flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left outline-none transition-colors hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring',
                  selectedContactId === contact.id && 'mail-selected',
                )}
              >
                <ContactAvatar name={contact.displayName} address={primaryAddress(contact)} />
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-1">
                    <span className="truncate text-sm font-medium">{contact.displayName}</span>
                    {contact.isStarred && <HugeiconsIcon icon={StarIcon} className="size-3 shrink-0 text-amber-500" aria-label={t('contacts:starredLabel')} />}
                  </span>
                  <span className="block truncate text-xs text-muted-foreground">
                    {contact.company.trim() || primaryAddress(contact)}
                  </span>
                </span>
              </button>
            </div>
          ))}
        </div>
      </section>
      <section
        aria-label={t('contacts:detailLabel')}
        className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto px-5 py-5"
      >
        {editor ? (
          <ContactEditor
            key={editor.mode === 'edit' ? editor.contact.id : `create:${editor.prefill?.address ?? ''}`}
            initial={editor}
            groups={groups}
            busy={saveContactMutation.isPending}
            onCancel={() => setEditor(null)}
            onSubmit={(request) => saveContactMutation.mutate(request)}
          />
        ) : selectedContact ? (
          <ContactDetail
            client={client}
            accountIds={accountIds}
            contact={selectedContact}
            groups={groups}
            groupNameById={groupNameById}
            onEdit={() => setEditor({ mode: 'edit', contact: selectedContact })}
            onDelete={() => setContactPendingDelete(selectedContact)}
            onToggleStar={() => toggleStarMutation.mutate(selectedContact)}
            onCompose={(address) => onComposeTo?.({ name: selectedContact.displayName, address })}
            onOpenEmail={onOpenEmail}
            onViewMail={() => onViewContactMail?.({
              address: primaryAddress(selectedContact),
              name: selectedContact.displayName,
              senderName: null,
            })}
          />
        ) : selectedCollected ? (
          <CollectedDetail
            client={client}
            accountIds={accountIds}
            item={selectedCollected}
            onSave={() => startCreateFromCollected(selectedCollected)}
            onSuppress={() => void suppressCollected(selectedCollected)}
            onOpenEmail={onOpenEmail}
            onCompose={(address) => onComposeTo?.({ name: selectedCollected.name, address })}
            onViewMail={() => onViewContactMail?.({
              address: selectedCollected.address,
              name: selectedCollected.name,
              senderName: null,
            })}
          />
        ) : (
          <div className="flex flex-1 items-center justify-center">
            <Empty>
              <EmptyHeader>
                <EmptyMedia variant="icon"><HugeiconsIcon icon={UserMultiple02Icon} /></EmptyMedia>
                <EmptyTitle>{t('contacts:selectHint')}</EmptyTitle>
              </EmptyHeader>
            </Empty>
          </div>
        )}
        {filter.kind === 'collected' && suppressionsQuery.isError && (
          <div className="mt-6 shrink-0">
            <ErrorNotice
              message={t('contacts:loadFailed')}
              detail={errorText(suppressionsQuery.error)}
              actionLabel={t('contacts:retry')}
              onAction={() => void suppressionsQuery.refetch()}
            />
          </div>
        )}
        {filter.kind === 'collected' && (suppressionsQuery.data ?? []).length > 0 && (
          <div className="mt-6 shrink-0">
            <h2 className="mb-1 text-xs font-medium text-muted-foreground">{t('contacts:suppressedAddresses')}</h2>
            <ul className="flex flex-col gap-0.5">
              {(suppressionsQuery.data ?? []).map((address) => (
                <li key={address} className="flex items-center gap-2 rounded-md px-2 py-1 text-xs">
                  <span className="min-w-0 flex-1 truncate text-muted-foreground select-text">{address}</span>
                  <Button type="button" size="sm" variant="ghost" className="h-6 px-2 text-xs" onClick={() => void restoreSuppression(address)}>
                    <HugeiconsIcon icon={RefreshIcon} className="size-3" />
                    {t('contacts:restoreSuggestion')}
                  </Button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </section>
      <AlertDialog open={groupPendingDelete !== null} onOpenChange={(open) => { if (!open) setGroupPendingDelete(null) }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('contacts:deleteGroup')}</AlertDialogTitle>
            <AlertDialogDescription>{t('contacts:deleteGroupConfirm', { name: groupPendingDelete?.name ?? '' })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('contacts:cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={busy} onClick={() => { if (groupPendingDelete) void deleteGroup(groupPendingDelete) }}>
              {t('contacts:delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
      <AlertDialog open={contactPendingDelete !== null} onOpenChange={(open) => { if (!open) setContactPendingDelete(null) }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('contacts:delete')}</AlertDialogTitle>
            <AlertDialogDescription>{t('contacts:deleteContactConfirm', { name: contactPendingDelete?.displayName ?? '' })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('contacts:cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={deleteContactMutation.isPending}
              onClick={() => { if (contactPendingDelete) deleteContactMutation.mutate(contactPendingDelete.id) }}>
              {t('contacts:delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}

function ContactEditor({
  initial,
  groups,
  busy,
  onCancel,
  onSubmit,
}: {
  initial: Exclude<EditorState, null>
  groups: ContactGroup[]
  busy: boolean
  onCancel: () => void
  onSubmit: (request: UpsertContactInput) => void
}) {
  useTranslation('contacts')
  const existing = initial.mode === 'edit' ? initial.contact : null
  const prefill = initial.mode === 'create' ? initial.prefill : undefined
  const [displayName, setDisplayName] = useState(existing?.displayName ?? prefill?.displayName ?? '')
  const [emails, setEmails] = useState<DraftEmail[]>(() => {
    if (existing && existing.emails.length > 0) {
      return existing.emails.map((email) => ({ address: email.address, label: email.label, isPrimary: email.isPrimary }))
    }
    return [{ address: prefill?.address ?? '', label: '', isPrimary: true }]
  })
  const [company, setCompany] = useState(existing?.company ?? '')
  const [title, setTitle] = useState(existing?.title ?? '')
  const [phone, setPhone] = useState(existing?.phone ?? '')
  const [notes, setNotes] = useState(existing?.notes ?? '')
  const [isStarred, setIsStarred] = useState(existing?.isStarred ?? false)
  const [groupIds, setGroupIds] = useState<string[]>(existing?.groupIds ?? [])
  const [problem, setProblem] = useState<string | null>(null)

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
  const toggleGroup = (groupId: string, checked: boolean) => {
    setGroupIds((current) => checked ? [...new Set([...current, groupId])] : current.filter((id) => id !== groupId))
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

  return (
    <form className="mx-auto flex w-full max-w-xl flex-col gap-3" onSubmit={submit} aria-label={existing ? t('contacts:edit') : t('contacts:newContact')}>
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-base font-semibold">{existing ? t('contacts:edit') : t('contacts:newContact')}</h2>
        <div className="flex items-center gap-1.5">
          <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onCancel}>{t('contacts:cancel')}</Button>
          <Button type="submit" size="sm" disabled={busy}>{t('contacts:save')}</Button>
        </div>
      </div>
      {problem && <p role="alert" className="text-xs text-destructive">{problem}</p>}
      <label className="flex flex-col gap-1 text-xs text-muted-foreground">
        {t('contacts:displayName')}
        <Input value={displayName} onChange={(event) => setDisplayName(event.target.value)} maxLength={120}
          placeholder={t('contacts:displayNamePlaceholder')} autoFocus />
      </label>
      <div className="flex flex-col gap-1.5">
        <span className="text-xs text-muted-foreground">{t('contacts:emails')}</span>
        {emails.map((row, index) => (
          <div key={index} className="flex items-center gap-1.5">
            <Input value={row.address} onChange={(event) => updateEmail(index, { address: event.target.value })}
              placeholder={t('contacts:emailPlaceholder')} aria-label={`${t('contacts:emails')} ${index + 1}`} className="min-w-0 flex-1" />
            <Input value={row.label} onChange={(event) => updateEmail(index, { label: event.target.value })}
              placeholder={t('contacts:emailLabelPlaceholder')} aria-label={`${t('contacts:emailLabelPlaceholder')} ${index + 1}`} maxLength={40} className="w-28 shrink-0" />
            <Button type="button" size="sm" variant={row.isPrimary ? 'secondary' : 'ghost'} className="h-8 shrink-0 px-2 text-xs"
              aria-pressed={row.isPrimary} title={t('contacts:setPrimary')}
              onClick={() => setPrimary(index)}>
              {t('contacts:primary')}
            </Button>
            <Button type="button" size="icon-sm" variant="ghost" aria-label={`${t('contacts:removeEmail')} ${index + 1}`}
              disabled={emails.length <= 1} onClick={() => removeEmail(index)}>
              <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
            </Button>
          </div>
        ))}
        <div>
          <Button type="button" size="sm" variant="outline" onClick={() => setEmails((rows) => [...rows, { address: '', label: '', isPrimary: rows.length === 0 }])}>
            <HugeiconsIcon icon={Add01Icon} className="size-3.5" />
            {t('contacts:addEmail')}
          </Button>
        </div>
      </div>
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          {t('contacts:company')}
          <Input value={company} onChange={(event) => setCompany(event.target.value)} maxLength={160} />
        </label>
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          {t('contacts:titleLabel')}
          <Input value={title} onChange={(event) => setTitle(event.target.value)} maxLength={160} />
        </label>
        <label className="flex flex-col gap-1 text-xs text-muted-foreground">
          {t('contacts:phone')}
          <Input value={phone} onChange={(event) => setPhone(event.target.value)} maxLength={160} />
        </label>
        <div className="flex items-end pb-1.5">
          <label className="flex items-center gap-2 text-xs text-muted-foreground">
            <Switch checked={isStarred} onCheckedChange={setIsStarred} aria-label={t('contacts:starredLabel')} />
            {t('contacts:starredLabel')}
          </label>
        </div>
      </div>
      <label className="flex flex-col gap-1 text-xs text-muted-foreground">
        {t('contacts:notes')}
        <Textarea value={notes} onChange={(event) => setNotes(event.target.value)} maxLength={4000} rows={3} />
      </label>
      <div className="flex flex-col gap-1.5">
        <span className="text-xs text-muted-foreground">{t('contacts:groupsLabel')}</span>
        {groups.length === 0 ? (
          <span className="text-xs text-muted-foreground">{t('contacts:noGroups')}</span>
        ) : (
          <div className="flex flex-wrap gap-x-4 gap-y-1.5">
            {groups.map((group) => (
              <label key={group.id} className="flex items-center gap-2 text-sm">
                <Checkbox checked={groupIds.includes(group.id)} onCheckedChange={(value) => toggleGroup(group.id, value === true)} />
                {group.name}
              </label>
            ))}
          </div>
        )}
      </div>
    </form>
  )
}

function ContactDetail({
  client,
  accountIds,
  contact,
  groupNameById,
  onEdit,
  onDelete,
  onToggleStar,
  onCompose,
  onViewMail,
  onOpenEmail,
}: {
  client: MailxClient
  accountIds?: string[]
  contact: Contact
  groups: ContactGroup[]
  groupNameById: Map<string, string>
  onEdit: () => void
  onDelete: () => void
  onToggleStar: () => void
  onCompose: (address: string) => void
  onViewMail: () => void
  onOpenEmail?: (email: EmailSummary) => void
}) {
  useTranslation('contacts')
  const [copiedAddress, setCopiedAddress] = useState<string | null>(null)
  const copyTimerRef = useRef<number | null>(null)
  useEffect(() => () => {
    if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current)
  }, [])
  const senderRules = useSenderRules(client)
  const settings = useSettings(client)
  const aggregations = useQuery({
    queryKey: contactKeys.aggregations(),
    queryFn: () => client.listContactAggregations(),
  })
  const openPgp = useOpenPgpState(client)
  const addresses = useMemo(() => contact.emails.map((email) => email.address.toLowerCase()), [contact.emails])
  const addressSet = useMemo(() => new Set(addresses), [addresses])
  const matchedRules = useMemo(
    () => senderRules.rules.filter((rule) => addressSet.has(rule.address.toLowerCase())),
    [senderRules.rules, addressSet],
  )
  const isGrouped = useMemo(
    () => (aggregations.data ?? []).some((rule) => addressSet.has(rule.address.toLowerCase())),
    [aggregations.data, addressSet],
  )
  const isMuted = useMemo(
    () => (settings.data?.settings.notifications.mutedSenders ?? []).some((addr) => addressSet.has(addr.trim().toLowerCase())),
    [settings.data, addressSet],
  )
  const hasRuleBadge = matchedRules.some((rule) => rule.isPriority || rule.isBlocked || Boolean(rule.categoryOverride) || rule.showInMainList)
    || isGrouped
    || isMuted
  const hasOpenPgpKey = useMemo(() => {
    const keys = openPgp.data?.keys ?? []
    return keys.some((key) => key.status === 'valid' && key.canEncrypt
      && key.userIds.some((uid) => !uid.revoked && uid.email && addressSet.has(uid.email.toLowerCase())))
  }, [openPgp.data, addressSet])
  const primary = contact.emails.find((email) => email.isPrimary) ?? contact.emails[0]

  const copyAddress = async (address: string) => {
    try {
      if (client.copyText) await client.copyText(address)
      else await navigator.clipboard?.writeText(address)
      setCopiedAddress(address)
      toast.success(t('contacts:emailCopied'))
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current)
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null
        setCopiedAddress((current) => (current === address ? null : current))
      }, 1500)
    } catch {
      // Clipboard may be unavailable outside interactive focus.
    }
  }

  return (
    <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
      <header className="flex items-start gap-3">
        <ContactAvatar name={contact.displayName} address={primary?.address ?? contact.id} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5">
            <h2 className="truncate text-lg font-semibold tracking-tight select-text">{contact.displayName}</h2>
            {contact.isStarred && <HugeiconsIcon icon={StarIcon} className="size-4 shrink-0 text-amber-500" aria-label={t('contacts:starredLabel')} />}
          </div>
          {(contact.company.trim() || contact.title.trim()) && (
            <div className="truncate text-xs text-muted-foreground select-text">
              {[contact.company.trim(), contact.title.trim()].filter(Boolean).join(' · ')}
            </div>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button type="button" size="sm" variant="ghost" aria-label={t('contacts:starredLabel')} aria-pressed={contact.isStarred} onClick={onToggleStar}>
            <HugeiconsIcon icon={StarIcon} className={cn('size-4', contact.isStarred && 'text-amber-500')} fill={contact.isStarred ? 'currentColor' : 'none'} />
          </Button>
          <Button type="button" size="sm" variant="ghost" aria-label={t('contacts:edit')} onClick={onEdit}>
            <HugeiconsIcon icon={PencilEdit02Icon} className="size-4" />
          </Button>
          <Button type="button" size="sm" variant="ghost" aria-label={t('contacts:delete')} onClick={onDelete}>
            <HugeiconsIcon icon={Delete02Icon} className="size-4 text-destructive" />
          </Button>
        </div>
      </header>

      <div className="flex flex-wrap items-center gap-1.5">
        <Button type="button" size="sm" onClick={() => primary && onCompose(primary.address)} disabled={!primary}>
          <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5" />
          {t('contacts:compose')}
        </Button>
        <Button type="button" size="sm" variant="outline" onClick={onViewMail}>
          <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
          {t('contacts:viewMail')}
        </Button>
      </div>

      <section className="flex flex-col gap-1.5" aria-label={t('contacts:emails')}>
        <h3 className="text-xs font-medium text-muted-foreground">{t('contacts:emails')}</h3>
        {contact.emails.length === 0 ? (
          <p className="text-xs text-muted-foreground">{t('contacts:noEmails')}</p>
        ) : (
          <ul className="flex flex-col gap-1">
            {contact.emails.map((email) => (
              <li key={email.address} className="flex flex-wrap items-center gap-1.5 text-sm">
                <button type="button" onClick={() => onCompose(email.address)}
                  className="cursor-pointer rounded px-1 py-0.5 text-left text-blue-600 select-text hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none dark:text-blue-400">
                  {email.address}
                </button>
                <button
                  type="button"
                  aria-label={`${t('contacts:copyEmail')} ${email.address}`}
                  title={t('contacts:copyEmail')}
                  onClick={() => void copyAddress(email.address)}
                  className="rounded p-1 text-muted-foreground transition-colors hover:bg-foreground/5 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
                >
                  <HugeiconsIcon icon={copiedAddress === email.address ? Tick02Icon : Copy01Icon} className="size-3.5" />
                </button>
                {email.label.trim() && <span className="rounded-full bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">{email.label.trim()}</span>}
                {email.isPrimary && <span className="rounded-full bg-primary/10 px-1.5 py-0.5 text-[11px] text-primary">{t('contacts:primary')}</span>}
              </li>
            ))}
          </ul>
        )}
      </section>

      {(contact.phone.trim() || contact.notes.trim() || contact.groupIds.length > 0) && (
        <section className="flex flex-col gap-2 text-sm">
          {contact.phone.trim() && (
            <div className="flex gap-2">
              <span className="w-16 shrink-0 text-xs text-muted-foreground">{t('contacts:phone')}</span>
              <span className="min-w-0 flex-1 select-text">{contact.phone.trim()}</span>
            </div>
          )}
          {contact.groupIds.length > 0 && (
            <div className="flex gap-2">
              <span className="w-16 shrink-0 text-xs leading-6 text-muted-foreground">{t('contacts:groupsLabel')}</span>
              <span className="flex min-w-0 flex-1 flex-wrap gap-1">
                {contact.groupIds.map((gid) => {
                  const name = groupNameById.get(gid)
                  return name ? <span key={gid} className="rounded-full bg-muted px-2 py-0.5 text-xs">{name}</span> : null
                })}
              </span>
            </div>
          )}
          {contact.notes.trim() && (
            <div className="flex gap-2">
              <span className="w-16 shrink-0 text-xs text-muted-foreground">{t('contacts:notes')}</span>
              <p className="min-w-0 flex-1 whitespace-pre-wrap text-sm text-foreground select-text">{contact.notes.trim()}</p>
            </div>
          )}
        </section>
      )}

      <section className="flex flex-col gap-1.5 rounded-lg bg-muted/40 p-3" aria-label={t('contacts:rulesSection')}>
        <h3 className="text-xs font-medium text-muted-foreground">{t('contacts:rulesSection')}</h3>
        <div className="flex flex-wrap items-center gap-1.5 text-xs">
          {!hasRuleBadge ? (
            <span className="text-muted-foreground">{t('contacts:rulesNone')}</span>
          ) : (
            <>
              {matchedRules.map((rule) => (
                <span key={rule.address} className="flex flex-wrap items-center gap-1">
                  {rule.isPriority && <span className="rounded-full bg-amber-500/15 px-2 py-0.5 text-amber-700 dark:text-amber-400">{t('contacts:rulesPriority')}</span>}
                  {rule.isBlocked && <span className="rounded-full bg-destructive/10 px-2 py-0.5 text-destructive">{t('contacts:rulesBlocked')}</span>}
                  {!rule.isBlocked && rule.categoryOverride && (
                    <span className="rounded-full bg-muted px-2 py-0.5">{t('contacts:rulesCategory')} · {t(rule.categoryOverride === 'personal' ? 'mail:categoryPersonal' : rule.categoryOverride === 'notifications' ? 'mail:categoryNotifications' : 'mail:categoryNewsletters')}</span>
                  )}
                  {!rule.isBlocked && rule.showInMainList && (
                    <span className="rounded-full bg-muted px-2 py-0.5">{t('contacts:rulesMainList')}</span>
                  )}
                </span>
              ))}
              {isGrouped && <span className="rounded-full bg-muted px-2 py-0.5">{t('contacts:rulesGrouped')}</span>}
              {isMuted && <span className="rounded-full bg-muted px-2 py-0.5">{t('contacts:rulesMuted')}</span>}
            </>
          )}
        </div>
        <div className="flex items-center gap-1.5 text-xs">
          <HugeiconsIcon icon={SquareLock02Icon} className="size-3.5 text-muted-foreground" aria-hidden />
          {openPgp.isPending
            ? <span className="text-muted-foreground">{t('contacts:openpgpLoading')}</span>
            : hasOpenPgpKey
              ? <span>{t('contacts:openpgpKey')}</span>
              : <span className="text-muted-foreground">{t('contacts:openpgpNone')}</span>}
        </div>
      </section>

      <CorrespondencePanel client={client} accountIds={accountIds} addresses={addresses} contactKey={contact.id} onViewAll={onViewMail} onOpenEmail={onOpenEmail} />
    </div>
  )
}

function CorrespondencePanel({
  client,
  accountIds,
  addresses,
  contactKey,
  onViewAll,
  onOpenEmail,
}: {
  client: MailxClient
  accountIds?: string[]
  addresses: string[]
  contactKey: string
  onViewAll: () => void
  onOpenEmail?: (email: EmailSummary) => void
}) {
  useTranslation('contacts')
  const [mode, setMode] = useState<'mail' | 'attachments'>('mail')
  const query = useMemo(() => emailQuery({
    accountIds: accountIds && accountIds.length > 0 ? accountIds : undefined,
    correspondentAddresses: addresses,
    excludeFolderRoles: ['junk', 'trash'] as FolderRole[],
    archive: 'include',
    snooze: 'include',
    blocked: 'include',
    hasAttachment: mode === 'attachments' ? true : null,
    limit: 20,
  }), [accountIds, addresses, mode])
  const correspondence = useQuery({
    queryKey: [...mailKeys.all, 'contacts-correspondence', accountIds ?? 'all', contactKey, addresses, mode],
    queryFn: () => client.listEmails(query),
    enabled: addresses.length > 0 && (accountIds === undefined || accountIds.length > 0),
  })
  const items = correspondence.data?.items ?? []

  return (
    <section className="flex flex-col gap-2" aria-label={t('contacts:correspondence')}>
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-1" role="tablist" aria-label={t('contacts:correspondence')}>
          <button type="button" role="tab" id="contacts-correspondence-tab-mail" aria-controls="contacts-correspondence-panel" aria-selected={mode === 'mail'}
            className={cn('rounded-md px-2 py-1 text-xs transition-colors', mode === 'mail' ? 'mail-selected font-medium text-foreground' : 'text-muted-foreground hover:text-foreground')}
            onClick={() => setMode('mail')}>
            {t('contacts:correspondence')}
          </button>
          <button type="button" role="tab" id="contacts-correspondence-tab-attachments" aria-controls="contacts-correspondence-panel" aria-selected={mode === 'attachments'}
            className={cn('flex items-center gap-1 rounded-md px-2 py-1 text-xs transition-colors', mode === 'attachments' ? 'mail-selected font-medium text-foreground' : 'text-muted-foreground hover:text-foreground')}
            onClick={() => setMode('attachments')}>
            <HugeiconsIcon icon={Attachment01Icon} className="size-3" />
            {t('contacts:correspondenceAttachments')}
          </button>
        </div>
        <Button type="button" size="sm" variant="ghost" className="h-7 px-2 text-xs" onClick={onViewAll}>
          {t('contacts:openAllMail')}
        </Button>
      </div>
      <div id="contacts-correspondence-panel" role="tabpanel" aria-labelledby={mode === 'mail' ? 'contacts-correspondence-tab-mail' : 'contacts-correspondence-tab-attachments'}>
      {correspondence.isPending ? (
        <div className="flex justify-center p-4"><Spinner className="size-4" /></div>
      ) : correspondence.isError ? (
        <ErrorNotice
          message={t('contacts:loadFailed')}
          detail={errorText(correspondence.error)}
          actionLabel={t('contacts:retry')}
          onAction={() => void correspondence.refetch()}
        />
      ) : items.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {mode === 'attachments' ? t('contacts:correspondenceAttachmentsEmpty') : t('contacts:correspondenceEmpty')}
        </p>
      ) : (
        <ul className="flex flex-col gap-0.5">
          {items.map((email) => (
            <li key={email.id}>
              <button
                type="button"
                onClick={() => onOpenEmail?.(email)}
                className="flex w-full items-baseline gap-2 rounded-md px-2 py-1.5 text-left text-sm transition-colors hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none"
              >
                <span className="min-w-0 flex-1 truncate">
                  <span className="font-medium">{email.from.name?.trim() || email.from.address}</span>
                  <span className="text-muted-foreground"> · {email.subject.trim() || t('mail:noSubject')}</span>
                </span>
                {email.hasAttachment && <HugeiconsIcon icon={Attachment01Icon} className="size-3 shrink-0 text-muted-foreground" aria-hidden />}
                <time dateTime={email.receivedAt} className="shrink-0 text-xs text-muted-foreground tabular-nums">{formatListTime(email.receivedAt)}</time>
              </button>
            </li>
          ))}
        </ul>
      )}
      </div>
    </section>
  )
}

function CollectedDetail({
  client,
  accountIds,
  item,
  onSave,
  onSuppress,
  onViewMail,
  onCompose,
  onOpenEmail,
}: {
  client: MailxClient
  accountIds?: string[]
  item: CollectedContact
  onSave: () => void
  onSuppress: () => void
  onViewMail: () => void
  onCompose: (address: string) => void
  onOpenEmail?: (email: EmailSummary) => void
}) {
  useTranslation('contacts')
  const addresses = useMemo(() => [item.address], [item.address])
  return (
    <div className="mx-auto flex w-full max-w-2xl flex-col gap-4">
      <header className="flex items-start gap-3">
        <ContactAvatar name={item.name ?? ''} address={item.address} />
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-lg font-semibold tracking-tight select-text">{item.name?.trim() || item.address}</h2>
          <div className="truncate text-xs text-muted-foreground select-text">{item.address}</div>
        </div>
      </header>
      <div className="flex flex-wrap gap-1.5">
        <Button type="button" size="sm" onClick={onSave}>
          <HugeiconsIcon icon={UserIcon} className="size-3.5" />
          {t('contacts:saveContact')}
        </Button>
        <Button type="button" size="sm" variant="outline" onClick={() => onCompose(item.address)}>
          <HugeiconsIcon icon={PencilEdit02Icon} className="size-3.5" />
          {t('contacts:compose')}
        </Button>
        <Button type="button" size="sm" variant="outline" onClick={onViewMail}>
          <HugeiconsIcon icon={Mail01Icon} className="size-3.5" />
          {t('contacts:viewMail')}
        </Button>
        <Button type="button" size="sm" variant="ghost" onClick={onSuppress}>
          <HugeiconsIcon icon={Cancel01Icon} className="size-3.5" />
          {t('contacts:suppressSuggestion')}
        </Button>
      </div>
      <div className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
        <span>{t('contacts:sentCount', { count: item.sentCount })}</span>
        <span>{t('contacts:receivedCount', { count: item.receivedCount })}</span>
        {item.lastInteractionAt && (
          <span>{t('contacts:lastInteraction', { time: formatListTime(item.lastInteractionAt) })}</span>
        )}
      </div>
      <CorrespondencePanel client={client} accountIds={accountIds} addresses={addresses} contactKey={`collected:${item.address}`} onViewAll={onViewMail} onOpenEmail={onOpenEmail} />
    </div>
  )
}
