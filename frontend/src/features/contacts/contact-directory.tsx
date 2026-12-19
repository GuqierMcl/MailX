import { createContext, useContext, useMemo, type ReactNode } from 'react'
import { useQuery } from '@tanstack/react-query'
import type { Contact, ContactEmail } from '@/generated/accounts'
import type { MailxClient } from '@/lib/mailx-client'
import { contactKeys } from '@/lib/query-client'

/** One saved email address and the formal contact that owns it. */
export type ResolvedContact = { contact: Contact; email: ContactEmail }

export type ContactLookup = {
  /** Whether a contact directory has been loaded (false when no provider is mounted). */
  ready: boolean
  contacts: readonly Contact[]
  contactFor: (address: string | null | undefined) => Contact | null
  /** The saved contact's local display name for a saved address; `null` for strangers. */
  nameFor: (address: string | null | undefined) => string | null
  emailFor: (address: string | null | undefined) => ContactEmail | null
  resolve: (address: string | null | undefined) => ResolvedContact | null
  addressesFor: (contactId: string) => string[]
}

const EMPTY_LOOKUP: ContactLookup = {
  ready: false,
  contacts: [],
  contactFor: () => null,
  nameFor: () => null,
  emailFor: () => null,
  resolve: () => null,
  addressesFor: () => [],
}

// eslint-disable-next-line react-refresh/only-export-components
export function normalizeContactAddress(raw: string | null | undefined): string {
  return (raw ?? '').trim().toLowerCase()
}

function buildLookup(contacts: readonly Contact[], ready: boolean): ContactLookup {
  const byId = new Map<string, Contact>()
  const byAddress = new Map<string, ResolvedContact>()
  for (const contact of contacts) {
    byId.set(contact.id, contact)
    for (const email of contact.emails) {
      byAddress.set(normalizeContactAddress(email.address), { contact, email })
    }
  }
  return {
    ready,
    contacts,
    contactFor: (address) => byAddress.get(normalizeContactAddress(address))?.contact ?? null,
    nameFor: (address) => byAddress.get(normalizeContactAddress(address))?.contact.displayName ?? null,
    emailFor: (address) => byAddress.get(normalizeContactAddress(address))?.email ?? null,
    resolve: (address) => byAddress.get(normalizeContactAddress(address)) ?? null,
    addressesFor: (contactId) => byId.get(contactId)?.emails.map((email) => email.address) ?? [],
  }
}

const ContactDirectoryContext = createContext<ContactLookup>(EMPTY_LOOKUP)

/**
 * Loads the saved local address book once for its subtree so mail lists, reading
 * headers, conversation cards and the composer can prefer a saved contact's
 * display name while always keeping the real address visible (contacts.md §3).
 */
export function ContactDirectoryProvider({ client, children }: { client: MailxClient; children: ReactNode }) {
  const query = useQuery({
    queryKey: contactKeys.list(),
    queryFn: () => client.listContacts(),
  })
  const contacts = query.data ?? EMPTY_CONTACTS
  const value = useMemo(() => buildLookup(contacts, query.isSuccess), [contacts, query.isSuccess])
  return <ContactDirectoryContext.Provider value={value}>{children}</ContactDirectoryContext.Provider>
}

const EMPTY_CONTACTS: readonly Contact[] = []

/** Safe outside a provider: every lookup misses, so nothing is overridden. */
// eslint-disable-next-line react-refresh/only-export-components
export function useContactDirectory(): ContactLookup {
  return useContext(ContactDirectoryContext)
}

/** Returns `address` with its name replaced by a saved contact's display name, if saved. */
// eslint-disable-next-line react-refresh/only-export-components
export function withContactName<T extends { address: string; name?: string | null }>(
  directory: ContactLookup,
  address: T,
): T {
  const local = directory.nameFor(address.address)
  if (!local || local === address.name?.trim()) return address
  return { ...address, name: local }
}
