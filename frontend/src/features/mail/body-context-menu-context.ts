import { createContext } from 'react'
import type { EmailSummary, MailTag } from '@/generated/accounts'
import type { BodyLinkKind } from '@/lib/mailx-client'
import type { OpenIntent } from '@/features/outbox/use-compose'
import type { BodyContextMenuImage } from './body-height'
import type { MoveMenu, RespondKind } from './email-menu-actions'
import type { EmailTranslation } from './translation/use-email-translation'

const SEARCH_MAX_CHARS = 256
const SEARCH_PREVIEW_CHARS = 18

/** Message-level actions offered in the email body context menu; absent in draft previews. */
export type BodyMenuActions = {
  summary: EmailSummary
  onRespond: (kind: RespondKind, intent?: OpenIntent) => void
  onFlag?: (email: EmailSummary, flag: 'read' | 'starred', wanted: boolean) => void
  onArchive?: (email: EmailSummary, archive: boolean) => void
  canArchive?: boolean
  isArchived?: boolean
  onSnooze?: (email: EmailSummary, until: Date) => void
  onUnsnooze?: (email: EmailSummary) => void
  onOpenCustomSnooze?: () => void
  canSnooze?: boolean
  onSetAside?: (email: EmailSummary) => void
  onUnsetAside?: (email: EmailSummary) => void
  canSetAside?: boolean
  moving?: MoveMenu
  tags?: MailTag[]
  onToggleTag?: (email: EmailSummary, tagId: string, attach: boolean) => void
  onOpenTagPicker?: () => void
  onCreateRule?: (email: EmailSummary) => void
  onAiCreateRule?: (email: EmailSummary) => void
  onDelete?: (email: EmailSummary) => void
  onRemoveLocal?: () => void
  translation?: EmailTranslation
  lightPreview?: { active: boolean; onToggle: () => void }
  onRefetchBody?: () => void
  refetchingBody?: boolean
  onViewHeaders?: () => void
  onPrint?: () => void
  onSearchSelection?: (query: string) => void
  onAskAiSelection?: (selection: string) => void
}

export const BodyMenuActionsContext = createContext<BodyMenuActions | null>(null)

export type ActiveBodyContextMenu = {
  x: number
  y: number
  selection: string
  link: { kind: 'link' | 'action'; linkKind?: BodyLinkKind; index: number } | null
  image: BodyContextMenuImage | null
  blockedRemoteIndex: number | null
  openedAt: Date
  documentToken?: string
}

export function normalizeSelectionSearchQuery(selection: string): { query: string; preview: string } {
  const collapsed = selection.replace(/\s+/g, ' ').trim()
  if (!collapsed) return { query: '', preview: '' }
  const query = Array.from(collapsed).slice(0, SEARCH_MAX_CHARS).join('')
  const chars = Array.from(query)
  const preview = chars.length > SEARCH_PREVIEW_CHARS ? `${chars.slice(0, SEARCH_PREVIEW_CHARS).join('')}…` : query
  return { query, preview }
}
