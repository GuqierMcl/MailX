import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { HugeiconsIcon } from '@hugeicons/react'
import { Mail01Icon, UserMultiple02Icon } from '@hugeicons/core-free-icons'
import type {
  Account,
  CollectedContact,
  Contact,
  ContactGroup,
  EmailSummary,
  MailAddress,
  MergeContactsInput,
  OrganizationPeer,
  UpsertContactInput,
  WeekStartsOn,
} from '@/generated/accounts'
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
import { Empty, EmptyHeader, EmptyMedia, EmptyTitle } from '@/components/ui/empty'
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from '@/components/ui/resizable'
import { toast } from '@/components/ui/toast'
import type { DateGroup } from '@/features/mail/date-groups'
import { SelectionSummary } from '@/features/mail/selection-summary'
import { escapeBelongsToSomethingElse } from '@/features/mail/use-close-on-escape'
import { useSenderRules } from '@/features/mail/use-sender-rules'
import { CONTACTS_LIST_DEFAULT, CONTACTS_LIST_MAX, CONTACTS_LIST_MIN, clampContactsListWidth } from '@/features/shell/layout-defaults'
import { t } from '@/i18n'
import { errorText } from '@/i18n/errors'
import { supports } from '@/lib/host/capabilities'
import type { MailxClient } from '@/lib/mailx-client'
import { matchesTextOrPinyinInitials } from '@/lib/pinyin-match'
import { contactKeys } from '@/lib/query-client'
import { ContactCardEditor, type ContactEditorInitial } from './contact-card-editor'
import { CollectedDetailPane, ContactDetailPane } from './contact-detail-pane'
import { ContactMergeDialog } from './contact-merge-dialog'
import {
  buildActivityByContact,
  buildSavedContactRows,
  findDuplicateCandidates,
  primaryAddressOf,
  type ContactSortMode,
  type ContactVirtualRow,
} from './contacts-grouping'
import { ContactsListPane, type ContactTab } from './contacts-list-pane'

const DATE_GROUP_KEYS = {
  today: 'mail:dateGroupToday',
  yesterday: 'mail:dateGroupYesterday',
  thisWeek: 'mail:dateGroupThisWeek',
  lastWeek: 'mail:dateGroupLastWeek',
  earlier: 'mail:dateGroupEarlier',
  future: 'mail:dateGroupFuture',
} as const satisfies Record<DateGroup, string>

export type ContactsSessionState = {
  tab: ContactTab
  activeGroupId: string | null
  sort: ContactSortMode
  query: string
  selectedContactId: string | null
  selectedCollectedAddress: string | null
  editingContactId: string | null
}

// eslint-disable-next-line react-refresh/only-export-components
export const INITIAL_CONTACTS_SESSION: ContactsSessionState = {
  tab: 'all',
  activeGroupId: null,
  sort: 'name',
  query: '',
  selectedContactId: null,
  selectedCollectedAddress: null,
  editingContactId: null,
}

export type ContactsWorkspaceProps = {
  client: MailxClient
  accounts?: readonly Account[]
  accountIds?: string[]
  weekStartsOn?: WeekStartsOn
  listWidth?: number
  onListWidthChange?: (width: number) => void
  sessionState?: ContactsSessionState
  onSessionStateChange?: (next: ContactsSessionState) => void
  onComposeTo?: (recipient: MailAddress, accountId?: string) => void
  onComposeToGroup?: (recipients: MailAddress[]) => void
  onViewContactMail?: (person: { address: string; name: string | null; senderName?: string | null; returnLabel?: string }) => void
  onOpenEmail?: (email: EmailSummary, person?: { address: string; name: string | null; returnLabel?: string }) => void
  onOpenOpenPgpSettings?: () => void
}

/**
 * Redesigned first-level Contacts workspace: resizable two-pane layout with a
 * compact group-popover list header, virtualized pinyin/date/org grouped list,
 * multi-select batch actions & duplicate merge, inline profile card editing,
 * interactive sender rules, organization peers, offline/AI signature extraction,
 * and real correspondence attachment cards.
 */
export function ContactsWorkspace({
  client,
  accounts,
  accountIds,
  weekStartsOn = 'monday',
  listWidth = CONTACTS_LIST_DEFAULT,
  onListWidthChange,
  sessionState,
  onSessionStateChange,
  onComposeTo,
  onComposeToGroup,
  onViewContactMail,
  onOpenEmail,
  onOpenOpenPgpSettings,
}: ContactsWorkspaceProps) {
  useTranslation('contacts')
  const queryClient = useQueryClient()
  const vcardInputRef = useRef<HTMLInputElement>(null)
  const csvInputRef = useRef<HTMLInputElement>(null)
  const searchInputRef = useRef<HTMLInputElement>(null)

  const [localSession, setLocalSession] = useState<ContactsSessionState>(INITIAL_CONTACTS_SESSION)
  const session = sessionState ?? localSession
  const updateSession = useCallback(
    (patch: Partial<ContactsSessionState>) => {
      const next = { ...session, ...patch }
      if (onSessionStateChange) onSessionStateChange(next)
      else setLocalSession(next)
    },
    [session, onSessionStateChange],
  )

  const [createDraft, setCreateDraft] = useState<Extract<ContactEditorInitial, { mode: 'create' }> | null>(null)
  const [selecting, setSelecting] = useState(false)
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set())
  const [lastClickedId, setLastClickedId] = useState<string | null>(null)
  const [groupPendingDelete, setGroupPendingDelete] = useState<ContactGroup | null>(null)
  const [contactPendingDelete, setContactPendingDelete] = useState<Contact | null>(null)
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false)
  const [mergeTargets, setMergeTargets] = useState<Contact[]>([])
  const [revealRequest, setRevealRequest] = useState<{ key: string; seq: number } | null>(null)
  const [busy, setBusy] = useState(false)

  const contactsQuery = useQuery({
    queryKey: contactKeys.list(),
    queryFn: () => client.listContacts(),
  })
  const groupsQuery = useQuery({
    queryKey: contactKeys.groups(),
    queryFn: () => client.listContactGroups(),
  })
  const statsQuery = useQuery({
    queryKey: contactKeys.stats(accountIds),
    queryFn: () => client.listContactStats(accountIds && accountIds.length > 0 ? accountIds : undefined),
  })
  const collectedQuery = useQuery({
    queryKey: contactKeys.collected(session.tab === 'collected' ? (session.query.trim() || null) : null),
    queryFn: () => client.listCollectedContacts({ query: session.query.trim() || undefined, limit: 200 }),
    enabled: session.tab === 'collected',
  })
  const suppressionsQuery = useQuery({
    queryKey: contactKeys.suppressions(),
    queryFn: () => client.listSuppressedSuggestions(),
    enabled: session.tab === 'collected',
  })
  const senderRules = useSenderRules(client)

  const contacts = useMemo(() => contactsQuery.data ?? [], [contactsQuery.data])
  const groups = useMemo(() => groupsQuery.data ?? [], [groupsQuery.data])
  const collected = useMemo(() => collectedQuery.data ?? [], [collectedQuery.data])
  const suppressions = useMemo(() => suppressionsQuery.data ?? [], [suppressionsQuery.data])
  const groupNameById = useMemo(() => new Map(groups.map((g) => [g.id, g.name])), [groups])
  const activityById = useMemo(
    () => buildActivityByContact(contacts, statsQuery.data ?? []),
    [contacts, statsQuery.data],
  )
  const priorityAddresses = useMemo(
    () => new Set(senderRules.priorityRules.map((r) => r.address.toLowerCase())),
    [senderRules.priorityRules],
  )

  const selectedContact = session.selectedContactId
    ? contacts.find((c) => c.id === session.selectedContactId) ?? null
    : null
  const selectedCollected = session.tab === 'collected' && session.selectedCollectedAddress
    ? collected.find((c) => c.address === session.selectedCollectedAddress) ?? null
    : null
  const isEditingSelected = Boolean(selectedContact && session.editingContactId === selectedContact.id)

  const duplicateCandidates = useMemo(
    () => (selectedContact ? findDuplicateCandidates(selectedContact, contacts) : []),
    [selectedContact, contacts],
  )

  const invalidateContacts = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: contactKeys.all })
  }, [queryClient])

  const saveContactMutation = useMutation({
    mutationFn: ({ request }: { request: UpsertContactInput; successMessage?: string }) => client.upsertContact(request),
    onSuccess: (saved, variables) => {
      invalidateContacts()
      setCreateDraft(null)
      updateSession({
        tab: session.tab === 'collected' ? 'all' : session.tab,
        selectedContactId: saved.id,
        selectedCollectedAddress: null,
        editingContactId: null,
      })
      toast.success(variables.successMessage ?? t('contacts:contactSaved'))
    },
    onError: (error) => toast.error(t('contacts:saveFailed'), { description: errorText(error) }),
  })

  const deleteContactMutation = useMutation({
    mutationFn: (id: string) => client.deleteContact(id),
    onSuccess: (_deleted, id) => {
      invalidateContacts()
      if (session.selectedContactId === id) {
        updateSession({ selectedContactId: null, editingContactId: null })
      }
      setContactPendingDelete(null)
      toast.success(t('contacts:contactDeleted'))
    },
    onError: (error) => {
      setContactPendingDelete(null)
      toast.error(t('contacts:deleteFailed'), { description: errorText(error) })
    },
  })

  const mergeMutation = useMutation({
    mutationFn: (request: MergeContactsInput) => client.mergeContacts(request),
    onSuccess: (merged) => {
      invalidateContacts()
      setMergeTargets([])
      setSelecting(false)
      setSelectedIds(new Set())
      updateSession({ selectedContactId: merged.id, editingContactId: null })
      toast.success(t('contacts:mergeDone'))
    },
    onError: (error) => toast.error(t('contacts:mergeFailed'), { description: errorText(error) }),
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

  const createGroup = async (name: string): Promise<ContactGroup | null> => {
    const clean = name.trim()
    if (!clean) return null
    setBusy(true)
    try {
      const created = await client.upsertContactGroup({ name: clean })
      invalidateContacts()
      void groupsQuery.refetch()
      toast.success(t('contacts:groupSaved'))
      return created
    } catch (error) {
      toast.error(t('contacts:saveFailed'), { description: errorText(error) })
      return null
    } finally {
      setBusy(false)
    }
  }

  const renameGroup = async (group: ContactGroup, name: string) => {
    setBusy(true)
    try {
      await client.upsertContactGroup({ id: group.id, name })
      invalidateContacts()
      void groupsQuery.refetch()
      toast.success(t('contacts:groupSaved'))
    } catch (error) {
      toast.error(t('contacts:saveFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const deleteGroup = async (group: ContactGroup) => {
    setBusy(true)
    try {
      await client.deleteContactGroup(group.id)
      invalidateContacts()
      if (session.activeGroupId === group.id) updateSession({ activeGroupId: null })
      setGroupPendingDelete(null)
      toast.success(t('contacts:groupDeleted'))
    } catch (error) {
      setGroupPendingDelete(null)
      toast.error(t('contacts:deleteFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const composeToGroup = (group: ContactGroup) => {
    const recipients: MailAddress[] = []
    for (const contact of contacts) {
      if (!contact.groupIds.includes(group.id)) continue
      const addr = primaryAddressOf(contact)
      if (addr) recipients.push({ name: contact.displayName, address: addr })
    }
    if (recipients.length === 0) {
      toast.info(t('contacts:groupEmpty'))
      return
    }
    if (onComposeToGroup) onComposeToGroup(recipients)
    else if (recipients[0]) onComposeTo?.(recipients[0])
  }

  const suppressCollected = async (item: CollectedContact) => {
    try {
      await client.setSuggestionSuppression(item.address, true)
      invalidateContacts()
      void collectedQuery.refetch()
      void suppressionsQuery.refetch()
      if (session.selectedCollectedAddress === item.address) updateSession({ selectedCollectedAddress: null })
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
    setCreateDraft({
      mode: 'create',
      prefill: {
        displayName: item.name?.trim() || item.address.split('@')[0] || item.address,
        address: item.address,
      },
    })
    updateSession({ editingContactId: null })
  }

  const startCreateFromPeer = (peer: OrganizationPeer) => {
    setCreateDraft({
      mode: 'create',
      prefill: {
        displayName: peer.displayName,
        address: peer.address,
        company: peer.company,
        title: peer.title,
      },
    })
    updateSession({ editingContactId: null })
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
      if (vcardInputRef.current) vcardInputRef.current.value = ''
    }
  }

  const importCsvFile = async (file: File) => {
    setBusy(true)
    try {
      const text = await file.text()
      const result = await client.importContactsCsv(text)
      invalidateContacts()
      void collectedQuery.refetch()
      toast.success(t('contacts:importDone', { imported: result.imported, updated: result.updated, skipped: result.skipped }))
    } catch (error) {
      toast.error(t('contacts:importCsvFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
      if (csvInputRef.current) csvInputRef.current.value = ''
    }
  }

  const downloadBlob = (content: string, mime: string, fileName: string) => {
    const blob = new Blob([content], { type: mime })
    const url = URL.createObjectURL(blob)
    const link = document.createElement('a')
    link.href = url
    link.download = fileName
    document.body.appendChild(link)
    link.click()
    link.remove()
    window.setTimeout(() => URL.revokeObjectURL(url), 1000)
  }

  const exportVcard = async (contactIds?: string[]) => {
    if (contactsQuery.isPending) return
    if (contacts.length === 0) {
      toast.info(t('contacts:exportEmpty'))
      return
    }
    setBusy(true)
    try {
      if (supports('nativeSaveDialog') && client.saveContactsVcardFile) {
        const outcome = await client.saveContactsVcardFile(contactIds)
        if (outcome.status === 'saved') {
          if (outcome.count === 0) toast.info(t('contacts:exportEmpty'))
          else toast.success(t('contacts:exportDone', { count: outcome.count }))
        }
        return
      }
      const result = await client.exportContactsVcard(contactIds)
      if (result.count === 0) {
        toast.info(t('contacts:exportEmpty'))
        return
      }
      downloadBlob(result.vcardText, 'text/vcard;charset=utf-8', 'mailx-contacts.vcf')
      toast.success(t('contacts:exportDone', { count: result.count }))
    } catch (error) {
      toast.error(t('contacts:exportFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const exportCsv = async (contactIds?: string[]) => {
    if (contactsQuery.isPending) return
    if (contacts.length === 0) {
      toast.info(t('contacts:exportEmpty'))
      return
    }
    setBusy(true)
    try {
      if (supports('nativeSaveDialog') && client.saveContactsCsvFile) {
        const outcome = await client.saveContactsCsvFile(contactIds)
        if (outcome.status === 'saved') {
          if (outcome.count === 0) toast.info(t('contacts:exportEmpty'))
          else toast.success(t('contacts:exportDone', { count: outcome.count }))
        }
        return
      }
      const result = await client.exportContactsCsv(contactIds)
      if (result.count === 0) {
        toast.info(t('contacts:exportEmpty'))
        return
      }
      downloadBlob(result.csvText, 'text/csv;charset=utf-8', 'mailx-contacts.csv')
      toast.success(t('contacts:exportDone', { count: result.count }))
    } catch (error) {
      toast.error(t('contacts:exportCsvFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  // Multi-select helpers
  const exitSelection = () => {
    setSelecting(false)
    setSelectedIds(new Set())
    setLastClickedId(null)
  }

  const enterSelection = (initialId?: string) => {
    setSelecting(true)
    setCreateDraft(null)
    updateSession({ editingContactId: null })
    if (initialId) {
      setSelectedIds(new Set([initialId]))
      setLastClickedId(initialId)
    } else {
      setSelectedIds(new Set())
      setLastClickedId(null)
    }
  }

  const normalizedQuery = session.query.trim().toLowerCase()
  const filteredSaved = useMemo(() => {
    return contacts.filter((contact) => {
      if (session.tab === 'starred' && !contact.isStarred) return false
      if (session.activeGroupId && !contact.groupIds.includes(session.activeGroupId)) return false
      if (!normalizedQuery) return true
      return matchesTextOrPinyinInitials(contact.displayName, normalizedQuery)
        || matchesTextOrPinyinInitials(contact.company, normalizedQuery)
        || matchesTextOrPinyinInitials(contact.title, normalizedQuery)
        || contact.phone.toLowerCase().includes(normalizedQuery)
        || matchesTextOrPinyinInitials(contact.notes, normalizedQuery)
        || contact.emails.some((email) => email.address.toLowerCase().includes(normalizedQuery))
        || contact.groupIds.some((gid) => matchesTextOrPinyinInitials(groupNameById.get(gid) ?? '', normalizedQuery))
    })
  }, [contacts, session.tab, session.activeGroupId, normalizedQuery, groupNameById])

  const dayBucket = new Date().toDateString()
  const virtualRows = useMemo<ContactVirtualRow[]>(() => {
    if (session.tab === 'collected') {
      return collected.map((item) => ({ kind: 'collected', key: `col:${item.address}`, item }))
    }
    return buildSavedContactRows({
      contacts: filteredSaved,
      sort: session.sort,
      activityById,
      now: new Date(dayBucket),
      weekStartsOn,
      labels: {
        starred: t('contacts:groupStarred'),
        noOrganization: t('contacts:groupNoOrganization'),
        other: t('contacts:groupOther'),
        dateGroup: (group) => t(DATE_GROUP_KEYS[group]),
      },
    })
  }, [session.tab, collected, filteredSaved, session.sort, activityById, dayBucket, weekStartsOn])

  const currentVisibleOrder = useMemo(() => {
    const ids: string[] = []
    for (const row of virtualRows) {
      if (row.kind === 'contact') ids.push(row.contact.id)
      else if (row.kind === 'collected') ids.push(row.item.address)
    }
    return ids
  }, [virtualRows])

  const toggleSelect = (id: string, range?: boolean) => {
    setSelectedIds((prev) => {
      const next = new Set(prev)
      if (range && lastClickedId && currentVisibleOrder.includes(lastClickedId) && currentVisibleOrder.includes(id)) {
        const a = currentVisibleOrder.indexOf(lastClickedId)
        const b = currentVisibleOrder.indexOf(id)
        const [start, end] = a <= b ? [a, b] : [b, a]
        for (let i = start; i <= end; i += 1) next.add(currentVisibleOrder[i])
      } else if (next.has(id)) {
        next.delete(id)
      } else {
        next.add(id)
      }
      return next
    })
    setLastClickedId(id)
  }

  const batchAddToGroup = async (groupId: string) => {
    const group = groups.find((g) => g.id === groupId)
    if (!group || selectedIds.size === 0) return
    setBusy(true)
    try {
      const mergedMembers = [...new Set([...group.memberContactIds, ...selectedIds])]
      await client.upsertContactGroup({ id: group.id, name: group.name, memberContactIds: mergedMembers })
      invalidateContacts()
      toast.success(t('contacts:batchGroupedDone', { name: group.name }))
      exitSelection()
    } catch (error) {
      toast.error(t('contacts:saveFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const batchRemoveFromGroup = async () => {
    if (!session.activeGroupId || selectedIds.size === 0) return
    const group = groups.find((g) => g.id === session.activeGroupId)
    if (!group) return
    setBusy(true)
    try {
      const remaining = group.memberContactIds.filter((id) => !selectedIds.has(id))
      await client.upsertContactGroup({ id: group.id, name: group.name, memberContactIds: remaining })
      invalidateContacts()
      toast.success(t('contacts:batchUngroupedDone', { name: group.name }))
      exitSelection()
    } catch (error) {
      toast.error(t('contacts:saveFailed'), { description: errorText(error) })
    } finally {
      setBusy(false)
    }
  }

  const selectedRecipients = useMemo<MailAddress[]>(() => {
    const seen = new Set<string>()
    const result: MailAddress[] = []
    if (session.tab === 'collected') {
      for (const item of collected) {
        if (!selectedIds.has(item.address)) continue
        const key = item.address.trim().toLowerCase()
        if (!key || seen.has(key)) continue
        seen.add(key)
        result.push({ name: item.name, address: item.address })
      }
    } else {
      for (const contact of contacts) {
        if (!selectedIds.has(contact.id)) continue
        const addr = primaryAddressOf(contact).trim()
        const key = addr.toLowerCase()
        if (!key || seen.has(key)) continue
        seen.add(key)
        result.push({ name: contact.displayName, address: addr })
      }
    }
    return result
  }, [collected, contacts, selectedIds, session.tab])

  const canBatchCompose = Boolean(onComposeToGroup || onComposeTo)
  const batchCompose = () => {
    if (selectedRecipients.length === 0) return
    if (selectedRecipients.length === 1 && onComposeTo) {
      onComposeTo(selectedRecipients[0])
    } else if (onComposeToGroup) {
      onComposeToGroup(selectedRecipients)
    } else if (selectedRecipients[0]) {
      onComposeTo?.(selectedRecipients[0])
    }
  }

  const batchDeleteContacts = async () => {
    const ids = [...selectedIds]
    if (ids.length === 0) return
    setBusy(true)
    const succeeded: string[] = []
    try {
      for (const id of ids) {
        await client.deleteContact(id)
        succeeded.push(id)
      }
      if (session.selectedContactId && succeeded.includes(session.selectedContactId)) {
        updateSession({ selectedContactId: null, editingContactId: null })
      }
      setBatchDeleteOpen(false)
      exitSelection()
      toast.success(t('contacts:batchDeletedDone', { count: succeeded.length }))
    } catch (error) {
      if (succeeded.length > 0) {
        const doneSet = new Set(succeeded)
        setSelectedIds((prev) => new Set([...prev].filter((id) => !doneSet.has(id))))
        if (session.selectedContactId && doneSet.has(session.selectedContactId)) {
          updateSession({ selectedContactId: null, editingContactId: null })
        }
      }
      setBatchDeleteOpen(false)
      toast.error(t('contacts:deleteFailed'), { description: errorText(error) })
    } finally {
      if (succeeded.length > 0) invalidateContacts()
      setBusy(false)
    }
  }

  const batchSaveCollected = async () => {
    const targets = collected.filter((c) => selectedIds.has(c.address))
    if (targets.length === 0) return
    setBusy(true)
    const succeeded: string[] = []
    try {
      for (const item of targets) {
        await client.upsertContact({
          displayName: item.name?.trim() || item.address.split('@')[0] || item.address,
          emails: [{ address: item.address, label: '', isPrimary: true }],
          company: '',
          title: '',
          phone: '',
          notes: '',
          isStarred: false,
          groupIds: [],
        })
        succeeded.push(item.address)
      }
      exitSelection()
      toast.success(t('contacts:batchSavedDone', { count: succeeded.length }))
    } catch (error) {
      if (succeeded.length > 0) {
        const doneSet = new Set(succeeded)
        setSelectedIds((prev) => new Set([...prev].filter((id) => !doneSet.has(id))))
      }
      toast.error(t('contacts:saveFailed'), { description: errorText(error) })
    } finally {
      if (succeeded.length > 0) {
        invalidateContacts()
        void collectedQuery.refetch()
      }
      setBusy(false)
    }
  }

  const batchSuppressCollected = async () => {
    const addresses = [...selectedIds]
    if (addresses.length === 0) return
    setBusy(true)
    const succeeded: string[] = []
    try {
      for (const addr of addresses) {
        await client.setSuggestionSuppression(addr, true)
        succeeded.push(addr)
      }
      exitSelection()
      toast.success(t('contacts:suppressed'))
    } catch (error) {
      if (succeeded.length > 0) {
        const doneSet = new Set(succeeded)
        setSelectedIds((prev) => new Set([...prev].filter((id) => !doneSet.has(id))))
      }
      toast.error(t('contacts:suppressFailed'), { description: errorText(error) })
    } finally {
      if (succeeded.length > 0) {
        invalidateContacts()
        void collectedQuery.refetch()
        void suppressionsQuery.refetch()
      }
      setBusy(false)
    }
  }

  // Contacts-scoped keyboard shortcuts (j/k/Arrow, /, e, s, Escape, Cmd/Ctrl+A while selecting)
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.altKey) return
      const target = event.target instanceof Element ? event.target : null
      const focused = document.activeElement instanceof Element ? document.activeElement : null
      const blockedZone = 'input, textarea, select, [contenteditable=""], [contenteditable="true"], [data-slot="floating-composer"], [data-slot="inline-composer"], [data-slot="assistant-island"]'
      if (
        target?.closest(blockedZone)
        || focused?.closest(blockedZone)
        || document.querySelector('[role="dialog"][data-open], [role="alertdialog"][data-open], [data-slot="popover-content"][data-open], [role="menu"], [role="listbox"]')
      ) {
        return
      }
      if ((event.metaKey || event.ctrlKey) && !event.shiftKey && event.key.toLowerCase() === 'a') {
        if (!selecting || busy || currentVisibleOrder.length === 0) return
        event.preventDefault()
        setSelectedIds((prev) => {
          const allPicked = currentVisibleOrder.every((id) => prev.has(id))
          return allPicked ? new Set() : new Set(currentVisibleOrder)
        })
        return
      }
      if (event.metaKey || event.ctrlKey) return
      const key = event.key
      if (key === 'Escape') {
        if (escapeBelongsToSomethingElse(event)) return
        if (selecting) {
          if (busy) return
          event.preventDefault()
          exitSelection()
        } else if (createDraft) {
          event.preventDefault()
          setCreateDraft(null)
        } else if (isEditingSelected) {
          event.preventDefault()
          updateSession({ editingContactId: null })
        }
        return
      }
      if (key === '/') {
        event.preventDefault()
        searchInputRef.current?.focus()
        return
      }
      if (isEditingSelected || createDraft) return
      if (key === 'e' && selectedContact) {
        event.preventDefault()
        updateSession({ editingContactId: selectedContact.id })
        return
      }
      if (key === 's' && selectedContact) {
        event.preventDefault()
        toggleStarMutation.mutate(selectedContact)
        return
      }
      if (key === 'j' || key === 'ArrowDown' || key === 'k' || key === 'ArrowUp') {
        if (currentVisibleOrder.length === 0) return
        event.preventDefault()
        const delta = key === 'j' || key === 'ArrowDown' ? 1 : -1
        const currentId = session.tab === 'collected' ? session.selectedCollectedAddress : session.selectedContactId
        const idx = currentId ? currentVisibleOrder.indexOf(currentId) : -1
        const nextIdx = idx < 0
          ? (delta > 0 ? 0 : currentVisibleOrder.length - 1)
          : Math.min(currentVisibleOrder.length - 1, Math.max(0, idx + delta))
        const nextId = currentVisibleOrder[nextIdx]
        if (!nextId) return
        if (session.tab === 'collected') {
          updateSession({ selectedCollectedAddress: nextId, editingContactId: null })
          setRevealRequest((prev) => ({ key: `col:${nextId}`, seq: (prev?.seq ?? 0) + 1 }))
        } else {
          updateSession({ selectedContactId: nextId, editingContactId: null })
          setRevealRequest((prev) => ({ key: `c:${nextId}`, seq: (prev?.seq ?? 0) + 1 }))
        }
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [
    selecting, busy, createDraft, isEditingSelected, selectedContact, currentVisibleOrder,
    session.tab, session.selectedCollectedAddress, session.selectedContactId,
    updateSession, toggleStarMutation,
  ])

  const initialWidthPx = clampContactsListWidth(listWidth)
  const draggingRef = useRef(false)

  return (
    <div data-slot="contacts-workspace" className="flex min-h-0 flex-1 overflow-hidden">
      <input
        ref={vcardInputRef}
        type="file"
        accept=".vcf,text/vcard,text/x-vcard"
        className="hidden"
        aria-label={t('contacts:importVcard')}
        onChange={(event) => {
          const file = event.target.files?.[0]
          if (file) void importVcardFile(file)
        }}
      />
      <input
        ref={csvInputRef}
        type="file"
        accept=".csv,text/csv"
        className="hidden"
        aria-label={t('contacts:importCsv')}
        onChange={(event) => {
          const file = event.target.files?.[0]
          if (file) void importCsvFile(file)
        }}
      />

      <ResizablePanelGroup
        orientation="horizontal"
        onLayoutChanged={() => {
          draggingRef.current = false
        }}
      >
        <ResizablePanel
          defaultSize={`${initialWidthPx}px`}
          minSize={`${CONTACTS_LIST_MIN}px`}
          maxSize={`${CONTACTS_LIST_MAX}px`}
          onResize={(size) => {
            if (draggingRef.current && onListWidthChange && size.inPixels > 0) {
              onListWidthChange(clampContactsListWidth(size.inPixels))
            }
          }}
        >
          <ContactsListPane
            contacts={contacts}
            contactsPending={contactsQuery.isPending}
            contactsError={contactsQuery.isError ? contactsQuery.error : null}
            onRetryContacts={() => void contactsQuery.refetch()}
            groups={groups}
            groupsError={groupsQuery.isError ? groupsQuery.error : null}
            onRetryGroups={() => void groupsQuery.refetch()}
            collected={collected}
            collectedPending={collectedQuery.isPending}
            collectedError={collectedQuery.isError ? collectedQuery.error : null}
            onRetryCollected={() => void collectedQuery.refetch()}
            suppressions={suppressions}
            suppressionsError={suppressionsQuery.isError ? suppressionsQuery.error : null}
            onRetrySuppressions={() => void suppressionsQuery.refetch()}
            virtualRows={virtualRows}
            selectableIds={currentVisibleOrder}
            revealRequest={revealRequest}
            priorityAddresses={priorityAddresses}
            tab={session.tab}
            onTabChange={(tab) => {
              exitSelection()
              setCreateDraft(null)
              updateSession({
                tab,
                ...(tab === 'collected'
                  ? { activeGroupId: null, selectedContactId: null, editingContactId: null }
                  : { selectedCollectedAddress: null }),
              })
            }}
            activeGroupId={session.activeGroupId}
            onGroupFilterChange={(activeGroupId) => {
              exitSelection()
              updateSession({ activeGroupId })
            }}
            sort={session.sort}
            onSortChange={(sort) => updateSession({ sort })}
            query={session.query}
            onQueryChange={(query) => updateSession({ query })}
            searchInputRef={searchInputRef}
            selectedContactId={session.selectedContactId}
            selectedCollectedAddress={session.selectedCollectedAddress}
            onSelectContact={(contact) => {
              setCreateDraft(null)
              updateSession({ selectedContactId: contact.id, selectedCollectedAddress: null, editingContactId: null })
            }}
            onSelectCollected={(item) => {
              setCreateDraft(null)
              updateSession({ selectedCollectedAddress: item.address, selectedContactId: null, editingContactId: null })
            }}
            selecting={selecting}
            selectedIds={selectedIds}
            onEnterSelection={enterSelection}
            onExitSelection={exitSelection}
            onToggleSelect={toggleSelect}
            onSelectAll={(ids) => setSelectedIds(new Set(ids))}
            onDeselectAll={() => setSelectedIds(new Set())}
            busy={busy || saveContactMutation.isPending || deleteContactMutation.isPending || mergeMutation.isPending}
            onNewContact={() => {
              exitSelection()
              setCreateDraft({ mode: 'create' })
              updateSession({ selectedCollectedAddress: null, editingContactId: null })
            }}
            onImportVcard={() => vcardInputRef.current?.click()}
            onExportVcard={(ids) => void exportVcard(ids)}
            onImportCsv={() => csvInputRef.current?.click()}
            onExportCsv={(ids) => void exportCsv(ids)}
            onCreateGroup={createGroup}
            onRenameGroup={renameGroup}
            onDeleteGroupRequest={setGroupPendingDelete}
            onComposeToGroup={composeToGroup}
            onComposeTo={(contact) => {
              const addr = primaryAddressOf(contact)
              if (addr) onComposeTo?.({ name: contact.displayName, address: addr })
            }}
            onToggleStar={(contact) => toggleStarMutation.mutate(contact)}
            onSaveCollected={startCreateFromCollected}
            onSuppressCollected={(item) => void suppressCollected(item)}
            onRestoreSuppression={(addr) => void restoreSuppression(addr)}
            onBatchAddToGroup={(gid) => void batchAddToGroup(gid)}
            onBatchRemoveFromGroup={session.activeGroupId ? () => void batchRemoveFromGroup() : undefined}
            onBatchCompose={canBatchCompose ? batchCompose : undefined}
            batchComposeDisabled={selectedRecipients.length === 0}
            onBatchMerge={() => {
              const picked = contacts.filter((c) => selectedIds.has(c.id))
              if (picked.length >= 2) setMergeTargets(picked)
            }}
            onBatchDelete={() => setBatchDeleteOpen(true)}
            onBatchSaveCollected={() => void batchSaveCollected()}
            onBatchSuppressCollected={() => void batchSuppressCollected()}
          />
        </ResizablePanel>

        <ResizableHandle
          onPointerDown={() => {
            draggingRef.current = true
          }}
        />

        <ResizablePanel minSize="340px" className="bg-background">
          <section
            aria-label={t('contacts:detailLabel')}
            className="flex h-full min-h-0 flex-col overflow-y-auto px-6 py-5"
          >
            {createDraft ? (
              <div className="mx-auto w-full max-w-2xl">
                <ContactCardEditor
                  key={`create:${createDraft.prefill?.address ?? ''}`}
                  client={client}
                  initial={createDraft}
                  groups={groups}
                  busy={saveContactMutation.isPending}
                  onCancel={() => setCreateDraft(null)}
                  onSubmit={(request) => saveContactMutation.mutate({ request })}
                  onCreateGroup={createGroup}
                />
              </div>
            ) : selecting ? (
              <SelectionSummary
                icon={UserMultiple02Icon}
                label={selectedIds.size > 0 ? t('contacts:selectedCount', { count: selectedIds.size }) : t('contacts:selectHintBatch')}
                items={[]}
                actions={canBatchCompose && selectedRecipients.length > 0 ? (
                  <Button type="button" size="sm" variant="secondary" disabled={busy} onClick={batchCompose}>
                    <HugeiconsIcon icon={Mail01Icon} className="size-3.5" aria-hidden />
                    <span>{t('contacts:batchCompose')}</span>
                  </Button>
                ) : undefined}
              />
            ) : selectedContact ? (
              <ContactDetailPane
                client={client}
                accounts={accounts}
                accountIds={accountIds}
                contact={selectedContact}
                allContacts={contacts}
                groups={groups}
                groupNameById={groupNameById}
                activity={activityById.get(selectedContact.id) ?? null}
                duplicateCandidates={duplicateCandidates}
                editing={isEditingSelected}
                editorBusy={saveContactMutation.isPending}
                onStartEdit={() => updateSession({ editingContactId: selectedContact.id })}
                onCancelEdit={() => updateSession({ editingContactId: null })}
                onSaveEdit={(request, options) => saveContactMutation.mutate({ request, successMessage: options?.successMessage })}
                onCreateGroup={createGroup}
                onDelete={() => setContactPendingDelete(selectedContact)}
                onToggleStar={() => toggleStarMutation.mutate(selectedContact)}
                onOpenMerge={(targets) => setMergeTargets(targets)}
                onSelectContactById={(id) => updateSession({ selectedContactId: id, editingContactId: null })}
                onSavePeerAsContact={startCreateFromPeer}
                onCompose={(address) => onComposeTo?.({ name: selectedContact.displayName, address })}
                onComposeToGroup={onComposeToGroup}
                onOpenEmail={(email, person) => onOpenEmail?.(email, { ...person, returnLabel: selectedContact.displayName })}
                onViewMail={() => onViewContactMail?.({
                  address: primaryAddressOf(selectedContact),
                  name: selectedContact.displayName,
                  senderName: null,
                  returnLabel: selectedContact.displayName,
                })}
                onOpenOpenPgpSettings={onOpenOpenPgpSettings}
              />
            ) : selectedCollected ? (
              <CollectedDetailPane
                client={client}
                accounts={accounts}
                accountIds={accountIds}
                item={selectedCollected}
                onSave={() => startCreateFromCollected(selectedCollected)}
                onSuppress={() => void suppressCollected(selectedCollected)}
                onOpenEmail={(email, person) => onOpenEmail?.(email, { ...person, returnLabel: selectedCollected.name?.trim() || selectedCollected.address })}
                onCompose={(address) => onComposeTo?.({ name: selectedCollected.name, address })}
                onViewMail={() => onViewContactMail?.({
                  address: selectedCollected.address,
                  name: selectedCollected.name,
                  senderName: null,
                  returnLabel: selectedCollected.name?.trim() || selectedCollected.address,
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
          </section>
        </ResizablePanel>
      </ResizablePanelGroup>

      <ContactMergeDialog
        contacts={mergeTargets}
        groups={groups}
        busy={mergeMutation.isPending}
        onOpenChange={(open) => { if (!open) setMergeTargets([]) }}
        onConfirm={(request) => mergeMutation.mutate(request)}
      />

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
            <AlertDialogAction
              variant="destructive"
              disabled={deleteContactMutation.isPending}
              onClick={() => { if (contactPendingDelete) deleteContactMutation.mutate(contactPendingDelete.id) }}
            >
              {t('contacts:delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog open={batchDeleteOpen} onOpenChange={setBatchDeleteOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t('contacts:batchDelete')}</AlertDialogTitle>
            <AlertDialogDescription>{t('contacts:batchDeleteConfirm', { count: selectedIds.size })}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t('contacts:cancel')}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" disabled={busy} onClick={() => void batchDeleteContacts()}>
              {t('contacts:delete')}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}
