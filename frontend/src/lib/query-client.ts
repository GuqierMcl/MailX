import { QueryClient } from '@tanstack/react-query'
import type { AiModelSource, EmailListQuery } from '@/generated/accounts'

/**
 * Data comes from the local core over IPC, and sync events say when it changed,
 * so queries never go stale on a timer, never refetch on focus and never retry
 * (a local failure will not fix itself a moment later).
 */
export function createQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { staleTime: Infinity, retry: false, refetchOnWindowFocus: false },
      mutations: { retry: false },
    },
  })
}

/**
 * Everything under `all` is mail data that a sync round may change. Build every
 * such key here, never from `all` by hand: `MAIL_AFTER_SYNC` below then makes you
 * say what a sync does to it.
 */
export const mailKeys = {
  all: ['mail'] as const,
  tree: () => [...mailKeys.all, 'tree'] as const,
  emailLists: () => [...mailKeys.all, 'emails'] as const,
  /** `sources` pins the accounts' server identities so a server change starts a fresh list. */
  emails: (sources: string, query: EmailListQuery) => [...mailKeys.emailLists(), sources, query] as const,
  emailDetails: () => [...mailKeys.all, 'email'] as const,
  email: (id: string) => [...mailKeys.emailDetails(), id] as const,
  /** Offline RFC 5322 header insights, kept separate from `emailDetails()` so cache mutations on `EmailDetail` never touch it. */
  emailHeaders: (id: string, bodyState: string, reloadVersion = 0) =>
    [...mailKeys.all, 'email-headers', id, bodyState, reloadVersion] as const,
  /** Extracts the email id from a query key created by `mailKeys.email(id)`. */
  emailIdFromDetailKey: (queryKey: readonly unknown[]): string | null => (
    queryKey.length >= 3 && queryKey[0] === mailKeys.all[0] && queryKey[1] === 'email' && typeof queryKey[2] === 'string'
      ? queryKey[2]
      : null
  ),
  /** Every cached conversation; not under `emailLists`, whose entries are infinite-query pages. */
  conversations: () => [...mailKeys.all, 'conversation'] as const,
  /** The thread of the message the user opened (the "anchor"), whichever message of it is expanded. */
  conversation: (anchorId: string) => [...mailKeys.conversations(), anchorId] as const,
  /** The Now page's summary; refetched with the folder tree after a sync round or a state change. */
  overviews: () => [...mailKeys.all, 'overview'] as const,
  overview: (since: string | null, dayStarts: string[] = []) => [...mailKeys.overviews(), since, dayStarts] as const,
  /** Unified reminders snapshot (due + upcoming counts across snooze and watch-for-reply). */
  reminders: () => [...mailKeys.all, 'reminders'] as const,
  remindersScoped: (accountIds: readonly string[] | null | undefined) =>
    [...mailKeys.reminders(), accountIds ? [...accountIds].sort().join(',') : 'all'] as const,
  /** Aggregated subscription senders and local unsubscribe states. */
  subscriptionsAll: () => [...mailKeys.all, 'subscriptions'] as const,
  subscriptions: (scope?: { accountId?: string | null; accountIds?: readonly string[] | null }) =>
    [...mailKeys.subscriptionsAll(), scope?.accountId ?? null, scope?.accountIds ? [...scope.accountIds].sort().join(',') : null] as const,
  /** Results listed while typing in the command palette. */
  paletteResults: () => [...mailKeys.all, 'palette'] as const,
  palette: (scope: string, mode: string, query: EmailListQuery) => [...mailKeys.paletteResults(), scope, mode, query] as const,
  /** Mail exchanged with one contact, on the contact's page. */
  correspondence: (accountIds: readonly string[] | null | undefined, contact: string, addresses: readonly string[]) =>
    [...mailKeys.all, 'contacts-correspondence', accountIds ?? 'all', contact, addresses] as const,
  /** The mail an assistant step or reply points to. */
  assistantEmail: (emailId: string) => [...mailKeys.all, 'assistant-email', emailId] as const,
}

type MailKeyBuilder = Exclude<keyof typeof mailKeys, 'all' | 'emailIdFromDetailKey'>
/** The second part of a mail key, which says what the entry holds. */
export type MailDataKind = ReturnType<(typeof mailKeys)[MailKeyBuilder]>[1]

/**
 * What a sync round that changed mail does to each kind of cached mail data.
 * Nothing here goes stale by itself, so data left off this list keeps showing
 * what the sync replaced; the open message once did (#852).
 *
 * - `reread`: read again if it is on screen, otherwise the next time it is shown.
 * - `markStale`: what is on screen stays put; read again the next time it is shown.
 * - `keep`: a sync cannot change it.
 */
export const MAIL_AFTER_SYNC: Record<MailDataKind, 'reread' | 'markStale' | 'keep'> = {
  tree: 'reread',
  // The visible list refreshes through the workbench's own scope check, which keeps its pages.
  emails: 'markStale',
  // The open message and the cards of its conversation. A message that is gone answers
  // `notFound`, and that is the only thing that makes the reader let go of it.
  email: 'reread',
  // The original header block of a stored message.
  'email-headers': 'keep',
  conversation: 'reread',
  overview: 'reread',
  reminders: 'reread',
  subscriptions: 'reread',
  // Results must not move under the pointer while the palette is open.
  palette: 'markStale',
  'contacts-correspondence': 'markStale',
  'assistant-email': 'reread',
}

const mailKindIs = (effect: 'reread' | 'markStale') => (query: { queryKey: readonly unknown[] }) =>
  MAIL_AFTER_SYNC[query.queryKey[1] as MailDataKind] === effect

/** Runs at once for every sync event that changed data. */
export function markMailStaleAfterSync(queryClient: QueryClient) {
  void queryClient.invalidateQueries({ queryKey: mailKeys.all, predicate: mailKindIs('markStale'), refetchType: 'none' })
}

/** Runs once a burst of sync events has settled. */
export function rereadMailAfterSync(queryClient: QueryClient) {
  void queryClient.invalidateQueries({ queryKey: mailKeys.all, predicate: mailKindIs('reread') })
  void queryClient.invalidateQueries({ queryKey: tagKeys.all })
  void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
}

/** The assistant's saved conversations (the history panel); the core's `assistant-conversations` event refetches them. */
export const assistantKeys = {
  all: ['assistant'] as const,
  conversations: () => [...assistantKeys.all, 'conversations'] as const,
}

/**
 * Recognized codes for the messages on screen. Kept out of `mailKeys` so that a
 * broad mail invalidation does not re-run recognition for every visible row; a
 * changed message drops its own entry from the sync event instead.
 */
export const verificationCodeKeys = {
  all: ['verification-codes'] as const,
  email: (emailId: string) => [...verificationCodeKeys.all, emailId] as const,
}

/** App preferences; sync rounds never touch them. */
export const settingsKeys = {
  all: ['settings'] as const,
}

/** Global network proxy password presence and accounts summary. */
export const networkKeys = {
  all: ['network'] as const,
  proxyPassword: () => [...networkKeys.all, 'proxy-password'] as const,
  accountsSummary: () => [...networkKeys.all, 'accounts-summary'] as const,
}

/** Global email signatures and per-account defaults; refreshed on edit or host broadcast. */
export const signatureKeys = {
  all: ['signatures'] as const,
  state: () => [...signatureKeys.all, 'state'] as const,
}

export const openPgpKeys = {
  all: ['openpgp'] as const,
  state: () => [...openPgpKeys.all, 'state'] as const,
  /** Decrypted messages; every entry is refetched when keys change. */
  messages: () => [...openPgpKeys.all, 'message'] as const,
  message: (emailId: string) => [...openPgpKeys.messages(), emailId] as const,
  composeAll: () => [...openPgpKeys.all, 'compose'] as const,
  compose: (accountId: string, sender: string | null, recipients: readonly string[]) =>
    [...openPgpKeys.composeAll(), accountId, sender, ...recipients] as const,
}

export const identityKeys = {
  all: ['identities'] as const,
  list: () => [...identityKeys.all, 'list'] as const,
  suggestions: () => [...identityKeys.all, 'suggestions'] as const,
}

export const templateKeys = {
  all: ['templates'] as const,
  state: () => [...templateKeys.all, 'state'] as const,
}

/**
 * Drafts and the send queue. Sync rounds never touch them; `mailx://outbox` and
 * `mailx://drafts` events invalidate them (see `features/composer/compose-queries.ts`).
 */
export const composeKeys = {
  all: ['compose'] as const,
  drafts: () => [...composeKeys.all, 'drafts'] as const,
  outbox: () => [...composeKeys.all, 'outbox'] as const,
}

/**
 * Sender grouping rules (contact aggregation). Not under `mailKeys.all`: sync
 * rounds do not change them, so they are refetched only after the user edits one.
 */
export const contactKeys = {
  all: ['contacts'] as const,
  list: () => [...contactKeys.all, 'list'] as const,
  groups: () => [...contactKeys.all, 'groups'] as const,
  collected: (query: string | null) => [...contactKeys.all, 'collected', query] as const,
  recent: (limit = 30) => [...contactKeys.all, 'recent', limit] as const,
  suppressions: () => [...contactKeys.all, 'suppressions'] as const,
  stats: (accountIds?: readonly string[] | null) => [...contactKeys.all, 'stats', accountIds ?? 'all'] as const,
  attachments: (addresses: readonly string[], accountIds?: readonly string[] | null) =>
    [...contactKeys.all, 'attachments', addresses, accountIds ?? 'all'] as const,
  orgPeers: (addresses: readonly string[], company: string | null, accountIds?: readonly string[] | null) =>
    [...contactKeys.all, 'org-peers', addresses, company ?? '', accountIds ?? 'all'] as const,
  emailContext: (emailId: string, focusAddress?: string | null, accountIds?: readonly string[] | null) =>
    [...contactKeys.all, 'email-context', emailId, focusAddress ?? '', accountIds ?? 'all'] as const,
  signature: (addresses: readonly string[]) => [...contactKeys.all, 'signature', addresses] as const,
  aggregations: () => [...contactKeys.all, 'aggregations'] as const,
  senderRules: () => [...contactKeys.all, 'sender-rules'] as const,
}

/** Local user mail tags and their visible counts; refreshed on tag edits and mail state changes. */
export const tagKeys = {
  all: ['tags'] as const,
  list: () => [...tagKeys.all, 'list'] as const,
}

/** Built-in and user-defined inbox categories and live inbox counts. */
export const categoryKeys = {
  all: ['categories'] as const,
  list: (scope?: { accountId?: string | null; accountIds?: readonly string[] | null }) =>
    [...categoryKeys.all, 'list', scope?.accountId ?? null, scope?.accountIds ? [...scope.accountIds].sort().join(',') : null] as const,
}

/** Incoming mail automation rules; refreshed on edits, manual runs, and E2EE sync. */
export const ruleKeys = {
  all: ['mail-rules'] as const,
  list: () => [...ruleKeys.all, 'list'] as const,
}

/** Which translation services have a saved key, and what the saved translations take up. Only the user's own edits change them. */
export const translationKeys = {
  all: ['translation'] as const,
  keys: () => [...translationKeys.all, 'keys'] as const,
  cache: () => [...translationKeys.all, 'cache'] as const,
  proxyPassword: () => [...translationKeys.all, 'proxyPassword'] as const,
}

/** The AI settings, the provider catalog, each connection's model list and downloaded provider icons. Model lists are never persisted. */
export const aiKeys = {
  all: ['ai'] as const,
  state: () => [...aiKeys.all, 'state'] as const,
  catalog: () => [...aiKeys.all, 'catalog'] as const,
  catalogRefresh: () => [...aiKeys.catalog(), 'refresh'] as const,
  models: (connectionId: string, source: AiModelSource, catalogVersion: string | null) => [...aiKeys.all, 'models', connectionId, source, catalogVersion] as const,
  icon: (providerId: string) => [...aiKeys.all, 'icon', providerId] as const,
}

/** End-to-end encrypted configuration sync status. */
export const e2eeSyncKeys = {
  all: ['e2ee-sync'] as const,
  status: () => [...e2eeSyncKeys.all, 'status'] as const,
}

export function invalidateSyncedCaches(queryClient: QueryClient) {
  void queryClient.invalidateQueries({ queryKey: ['accounts'] })
  void queryClient.invalidateQueries({ queryKey: mailKeys.tree() })
  void queryClient.invalidateQueries({ queryKey: settingsKeys.all })
  void queryClient.invalidateQueries({ queryKey: signatureKeys.all })
  void queryClient.invalidateQueries({ queryKey: identityKeys.all })
  void queryClient.invalidateQueries({ queryKey: templateKeys.all })
  void queryClient.invalidateQueries({ queryKey: tagKeys.all })
  void queryClient.invalidateQueries({ queryKey: categoryKeys.all })
  void queryClient.invalidateQueries({ queryKey: ruleKeys.all })
  void queryClient.invalidateQueries({ queryKey: contactKeys.all })
  void queryClient.invalidateQueries({ queryKey: openPgpKeys.all })
  void queryClient.invalidateQueries({ queryKey: aiKeys.all })
  void queryClient.invalidateQueries({ queryKey: translationKeys.all })
  void queryClient.invalidateQueries({ queryKey: networkKeys.all })
}
