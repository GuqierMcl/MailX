import { Fragment, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { writeClipboardText } from '@/lib/clipboard'
import {
  Add01Icon,
  Archive03Icon,
  Bookmark02Icon,
  Calendar03Icon,
  Cancel01Icon,
  CheckListIcon,
  Clock01Icon,
  Copy01Icon,
  Delete02Icon,
  Download04Icon,
  FileExportIcon,
  FilterHorizontalIcon,
  FolderDownloadIcon,
  FolderExportIcon,
  Image01Icon,
  InboxIcon,
  LanguagesIcon,
  Link01Icon,
  Mail01Icon,
  MailOpen01Icon,
  Moon02Icon,
  PencilEdit02Icon,
  PrinterIcon,
  QuoteDownIcon,
  RefreshIcon,
  Search01Icon,
  SourceCodeIcon,
  SparklesIcon,
  SquareArrowUpRightIcon,
  StarIcon,
  Sun02Icon,
  Tag01Icon,
  Tick02Icon,
  Unarchive03Icon,
  ViewIcon,
} from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import { MailForwardIcon, ReplyAllIcon, ReplyIcon } from './mail-action-icons'
import type { MailxClient } from '@/lib/mailx-client'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
} from '@/components/ui/dropdown-menu'
import { FailureBoundary } from '@/components/failure-boundary'
import { toast } from '@/components/ui/toast'
import { AiMark } from '@/features/ai/ai-mark'
import { openIntent } from '@/features/outbox/use-compose'
import { t } from '@/i18n'
import { reportFailureTo } from '@/lib/report-failure'
import { dismissAllBodyMenus, registerBodyMenuDismisser } from './body-height'
import {
  BodyMenuActionsContext,
  normalizeSelectionSearchQuery,
  type ActiveBodyContextMenu,
  type BodyMenuActions,
} from './body-context-menu-context'
import { formatScheduledTime } from './format'
import { buildSnoozePresets, snoozePresetLabelKey } from './snooze-presets'
import { TagDot } from './tag-badge'

const MAX_SELECTION_CHARS = 1_000_000

function pointRect(x: number, y: number): DOMRect {
  return {
    x,
    y,
    width: 0,
    height: 0,
    top: y,
    right: x,
    bottom: y,
    left: x,
    toJSON() {
      return { x, y, width: 0, height: 0, top: y, right: x, bottom: y, left: x }
    },
  }
}

/**
 * Trusted main-window context menu opened when the user right-clicks anywhere
 * inside an email body (isolated HTML iframe or main-window plain-text fallback).
 *
 * Hierarchy:
 * - Object hits (selection / link / action / image / blocked remote image) go
 *   first, followed by a streamlined Respond group.
 * - Blank body clicks show reading utilities and full common mail actions
 *   (excluding sender-management items, which live in header address cards).
 */
export function BodyContextMenu({
  menu,
  mailActions,
  onClose,
  onCopySelection,
  onSelectAll,
  onOpenLink,
  onCopyLink,
  onOpenActionItem,
  onViewImage,
  onCopyImage,
  onSaveImage,
  onCopyImageUrl,
  canLoadRemoteImages = false,
  onLoadRemoteImages,
  onCopyBlockedImageUrl,
}: {
  menu: ActiveBodyContextMenu | null
  mailActions?: BodyMenuActions | null
  onClose: () => void
  onCopySelection?: () => void
  onSelectAll?: () => void
  onOpenLink?: () => void
  onCopyLink?: () => void
  onOpenActionItem?: () => void
  onViewImage?: () => void
  onCopyImage?: () => void
  onSaveImage?: () => void
  onCopyImageUrl?: () => void
  canLoadRemoteImages?: boolean
  onLoadRemoteImages?: () => void
  onCopyBlockedImageUrl?: () => void
}) {
  useTranslation()
  const contextMailActions = useContext(BodyMenuActionsContext)
  const actions = mailActions === undefined ? contextMailActions : mailActions
  const anchor = useMemo(
    () => (menu ? { getBoundingClientRect: () => pointRect(menu.x, menu.y) } : null),
    [menu],
  )
  const openedAt = menu?.openedAt
  const summary = actions?.summary ?? null
  const localOnly = summary?.localOnly === true
  const canSnooze = Boolean(
    actions
    && summary
    && !localOnly
    && actions.onSnooze
    && actions.canSnooze,
  )
  const presets = useMemo(
    () => (canSnooze && openedAt ? buildSnoozePresets(openedAt) : []),
    [canSnooze, openedAt],
  )

  const sections = useMemo<ReactNode[][]>(() => {
    if (!menu) return []
    const built: ReactNode[][] = []
    const selection = menu.selection
    const trimmedSelection = selection.trim()
    const hasSelection = selection.length > 0
    const hasLink = menu.link?.kind === 'link'
    const isMailto = hasLink && menu.link?.linkKind === 'mailto'
    const hasAction = menu.link?.kind === 'action' && Boolean(onOpenActionItem)
    const hasBlockedImage = menu.blockedRemoteIndex !== null
    const { query: searchQuery, preview: searchPreview } = normalizeSelectionSearchQuery(selection)

    const runAndClose = (fn: () => void) => {
      onClose()
      fn()
    }

    // 1. Selection actions (always top when text is selected)
    if (hasSelection) {
      const group: ReactNode[] = []
      if (onCopySelection) {
        group.push(
          <DropdownMenuItem key="copy-selection" onClick={onCopySelection}>
            <HugeiconsIcon icon={Copy01Icon} />
            {t('mail:copySelectedText')}
          </DropdownMenuItem>,
        )
      }
      if (onSelectAll) {
        group.push(
          <DropdownMenuItem key="select-all-with-sel" onClick={onSelectAll}>
            <HugeiconsIcon icon={CheckListIcon} />
            {t('mail:selectAllText')}
          </DropdownMenuItem>,
        )
      }
      if (actions && trimmedSelection.length > 0) {
        group.push(
          <DropdownMenuItem
            key="quote-reply"
            onClick={(event) => {
              onClose()
              actions.onRespond('reply', { ...openIntent(event), quotedText: trimmedSelection })
            }}
          >
            <HugeiconsIcon icon={QuoteDownIcon} />
            {t('mail:replyWithSelection')}
          </DropdownMenuItem>,
        )
      }
      if (actions?.onSearchSelection && searchQuery.length > 0) {
        group.push(
          <DropdownMenuItem
            key="search-selection"
            onClick={() => runAndClose(() => actions.onSearchSelection?.(searchQuery))}
          >
            <HugeiconsIcon icon={Search01Icon} />
            <span className="truncate">{t('mail:searchInMailSelection', { query: searchPreview })}</span>
          </DropdownMenuItem>,
        )
      }
      if (actions?.onAskAiSelection && trimmedSelection.length > 0) {
        group.push(
          <DropdownMenuItem
            key="ask-ai-selection"
            onClick={() => runAndClose(() => actions.onAskAiSelection?.(trimmedSelection))}
          >
            <AiMark className="size-4" />
            {t('mail:askAiAboutSelection')}
          </DropdownMenuItem>,
        )
      }
      if (group.length > 0) built.push(group)
    }

    // 2. Link / Detected action-item group
    if (hasLink) {
      const group: ReactNode[] = []
      if (onOpenLink) {
        group.push(
          <DropdownMenuItem key="open-link" onClick={onOpenLink}>
            <HugeiconsIcon icon={isMailto ? PencilEdit02Icon : SquareArrowUpRightIcon} />
            {isMailto ? t('mail:composeToAddress') : t('mail:openBodyLink')}
          </DropdownMenuItem>,
        )
      }
      if (onCopyLink) {
        group.push(
          <DropdownMenuItem key="copy-link" onClick={onCopyLink}>
            <HugeiconsIcon icon={isMailto ? Copy01Icon : Link01Icon} />
            {isMailto ? t('mail:copyEmailAddress') : t('mail:copyBodyLink')}
          </DropdownMenuItem>,
        )
      }
      if (group.length > 0) built.push(group)
    } else if (hasAction && onOpenActionItem) {
      built.push([
        <DropdownMenuItem key="open-action-item" onClick={onOpenActionItem}>
          <HugeiconsIcon icon={Calendar03Icon} />
          {t('mail:addActionItemFromMenu')}
        </DropdownMenuItem>,
      ])
    }

    // 3. Image / Blocked remote image group
    if (menu.image) {
      const group: ReactNode[] = []
      if (menu.image.loaded && onViewImage) {
        group.push(
          <DropdownMenuItem key="view-image" onClick={onViewImage}>
            <HugeiconsIcon icon={ViewIcon} />
            {t('mail:viewBodyImage')}
          </DropdownMenuItem>,
        )
      }
      if (menu.image.loaded && onCopyImage) {
        group.push(
          <DropdownMenuItem key="copy-image" onClick={onCopyImage}>
            <HugeiconsIcon icon={Copy01Icon} />
            {t('mail:copyBodyImage')}
          </DropdownMenuItem>,
        )
      }
      if ((menu.image.loaded || menu.image.oversized) && onSaveImage) {
        group.push(
          <DropdownMenuItem key="save-image" onClick={onSaveImage}>
            <HugeiconsIcon icon={Download04Icon} />
            {t('mail:saveBodyImageAs')}
          </DropdownMenuItem>,
        )
      }
      if (menu.image.source.kind === 'remote' && onCopyImageUrl) {
        group.push(
          <DropdownMenuItem key="copy-image-url" onClick={onCopyImageUrl}>
            <HugeiconsIcon icon={Link01Icon} />
            {t('mail:copyBodyImageLink')}
          </DropdownMenuItem>,
        )
      }
      if (group.length > 0) built.push(group)
    } else if (hasBlockedImage) {
      const group: ReactNode[] = []
      if (canLoadRemoteImages && onLoadRemoteImages) {
        group.push(
          <DropdownMenuItem key="load-blocked-images" onClick={onLoadRemoteImages}>
            <HugeiconsIcon icon={Image01Icon} />
            {t('mail:loadImages')}
          </DropdownMenuItem>,
        )
      }
      if (onCopyBlockedImageUrl) {
        group.push(
          <DropdownMenuItem key="copy-blocked-image-url" onClick={onCopyBlockedImageUrl}>
            <HugeiconsIcon icon={Link01Icon} />
            {t('mail:copyBodyImageLink')}
          </DropdownMenuItem>,
        )
      }
      if (group.length > 0) built.push(group)
    }

    // Only treat the click as an object target if at least one object item actually rendered;
    // otherwise (e.g. an unloaded non-remote <img> or non-actionable placeholder) fall back cleanly
    // to blank-body reading utilities and full mail actions.
    const hasObjectTarget = built.length > 0

    // 4. Body reading utilities (blank body area only)
    if (!hasObjectTarget) {
      const utilGroup: ReactNode[] = []
      if (onSelectAll) {
        utilGroup.push(
          <DropdownMenuItem key="select-all" onClick={onSelectAll}>
            <HugeiconsIcon icon={CheckListIcon} />
            {t('mail:selectAllText')}
          </DropdownMenuItem>,
        )
      }
      if (canLoadRemoteImages && onLoadRemoteImages) {
        utilGroup.push(
          <DropdownMenuItem key="load-remote-images" onClick={onLoadRemoteImages}>
            <HugeiconsIcon icon={Image01Icon} />
            {t('mail:loadImages')}
          </DropdownMenuItem>,
        )
      }
      if (actions?.translation?.available && summary && !localOnly) {
        const translation = actions.translation
        utilGroup.push(
          <DropdownMenuItem
            key="toggle-translation"
            onClick={() => runAndClose(() => {
              if (translation.configured || translation.status?.translation) translation.toggle()
              else translation.openSettings()
            })}
          >
            <HugeiconsIcon icon={LanguagesIcon} />
            {translation.translationVisible ? t('mail:translationShowOriginal') : t('mail:translateButton')}
          </DropdownMenuItem>,
        )
      }
      if (actions?.lightPreview) {
        const lightPreview = actions.lightPreview
        utilGroup.push(
          <DropdownMenuItem
            key="toggle-light-preview"
            onClick={() => runAndClose(() => lightPreview.onToggle())}
          >
            <HugeiconsIcon icon={lightPreview.active ? Moon02Icon : Sun02Icon} />
            {lightPreview.active ? t('mail:restoreDarkMode') : t('mail:viewInLightMode')}
          </DropdownMenuItem>,
        )
      }
      if (actions?.onRefetchBody) {
        utilGroup.push(
          <DropdownMenuItem
            key="refetch-body"
            disabled={actions.refetchingBody}
            onClick={() => runAndClose(() => actions.onRefetchBody?.())}
          >
            <HugeiconsIcon icon={RefreshIcon} />
            {t(actions.refetchingBody ? 'mail:refetchingBody' : 'mail:refetchBody')}
          </DropdownMenuItem>,
        )
      }
      if (actions?.onPrint) {
        utilGroup.push(
          <DropdownMenuItem
            key="print-message"
            onClick={() => runAndClose(() => actions.onPrint?.())}
          >
            <HugeiconsIcon icon={PrinterIcon} />
            {t('mail:printMessage')}
          </DropdownMenuItem>,
        )
      }
      if (actions?.onViewHeaders) {
        utilGroup.push(
          <DropdownMenuItem
            key="view-headers"
            onClick={() => runAndClose(() => actions.onViewHeaders?.())}
          >
            <HugeiconsIcon icon={SourceCodeIcon} />
            {t('mail:viewHeadersAction')}
          </DropdownMenuItem>,
        )
      }
      if (utilGroup.length > 0) built.push(utilGroup)
    }

    // 5. Common mail actions (received / local mail only; omitted in draft previews)
    if (actions && summary) {
      const respondGroup: ReactNode[] = [
        <DropdownMenuItem
          key="reply"
          onClick={(event) => {
            onClose()
            actions.onRespond('reply', openIntent(event))
          }}
        >
          <HugeiconsIcon icon={ReplyIcon} />
          {t('mail:reply')}
        </DropdownMenuItem>,
        <DropdownMenuItem
          key="reply-all"
          onClick={(event) => {
            onClose()
            actions.onRespond('replyAll', openIntent(event))
          }}
        >
          <HugeiconsIcon icon={ReplyAllIcon} />
          {t('mail:replyAll')}
        </DropdownMenuItem>,
        <DropdownMenuItem
          key="forward"
          onClick={(event) => {
            onClose()
            actions.onRespond('forward', openIntent(event))
          }}
        >
          <HugeiconsIcon icon={MailForwardIcon} />
          {t('mail:forward')}
        </DropdownMenuItem>,
        <DropdownMenuItem
          key="edit-as-new"
          onClick={(event) => {
            onClose()
            actions.onRespond('editAsNew', openIntent(event))
          }}
        >
          <HugeiconsIcon icon={PencilEdit02Icon} />
          {t('mail:editAsNew')}
        </DropdownMenuItem>,
      ]
      built.push(respondGroup)

      if (!hasObjectTarget) {
        // Flags group
        if (!localOnly && actions.onFlag) {
          const onFlag = actions.onFlag
          built.push([
            <DropdownMenuItem
              key="toggle-read"
              onClick={() => runAndClose(() => onFlag(summary, 'read', !summary.isRead))}
            >
              <HugeiconsIcon icon={summary.isRead ? Mail01Icon : MailOpen01Icon} />
              {summary.isRead ? t('mail:markUnread') : t('mail:markRead')}
            </DropdownMenuItem>,
            <DropdownMenuItem
              key="toggle-star"
              onClick={() => runAndClose(() => onFlag(summary, 'starred', !summary.isStarred))}
            >
              <HugeiconsIcon icon={StarIcon} fill={summary.isStarred ? 'currentColor' : 'none'} />
              {summary.isStarred ? t('mail:unstar') : t('mail:star')}
            </DropdownMenuItem>,
          ])
        }

        // Organize group
        const organizeGroup: ReactNode[] = []
        if (!localOnly && actions.onArchive && actions.canArchive) {
          const onArchive = actions.onArchive
          const archived = actions.isArchived ?? summary.archived
          organizeGroup.push(
            <DropdownMenuItem
              key="archive"
              onClick={() => runAndClose(() => onArchive(summary, !archived))}
            >
              <HugeiconsIcon icon={archived ? Unarchive03Icon : Archive03Icon} />
              {archived ? t('mail:unarchive') : t('mail:archive')}
            </DropdownMenuItem>,
          )
        }
        if (!localOnly && summary.setAside && actions.onUnsetAside) {
          const onUnsetAside = actions.onUnsetAside
          organizeGroup.push(
            <DropdownMenuItem key="unset-aside" onClick={() => runAndClose(() => onUnsetAside(summary))}>
              <HugeiconsIcon icon={InboxIcon} />
              {t('mail:unsetAside')}
            </DropdownMenuItem>,
          )
        }
        if (canSnooze && actions.onSnooze) {
          const onSnooze = actions.onSnooze
          organizeGroup.push(
            <DropdownMenuSub key="snooze-sub">
              <DropdownMenuSubTrigger>
                <HugeiconsIcon icon={Clock01Icon} />
                {summary.snoozedUntil ? t('mail:snoozeChange') : t('mail:snooze')}
              </DropdownMenuSubTrigger>
              <DropdownMenuSubContent className="w-56">
                {presets.map((preset) => (
                  <DropdownMenuItem
                    key={preset.id}
                    onClick={() => runAndClose(() => onSnooze(summary, preset.date))}
                    className="justify-between"
                  >
                    <span>{t(snoozePresetLabelKey(preset.id))}</span>
                    <span className="text-xs text-muted-foreground tabular-nums">
                      {formatScheduledTime(preset.date, menu.openedAt)}
                    </span>
                  </DropdownMenuItem>
                ))}
                {actions.onOpenCustomSnooze && (
                  <DropdownMenuItem onClick={() => runAndClose(() => actions.onOpenCustomSnooze?.())}>
                    <HugeiconsIcon icon={Calendar03Icon} />
                    {t('mail:snoozeCustom')}
                  </DropdownMenuItem>
                )}
                {!summary.setAside && actions.onSetAside && (actions.canSetAside ?? canSnooze) && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem
                      onClick={() => runAndClose(() => actions.onSetAside?.(summary))}
                      className="justify-between"
                    >
                      <span className="flex items-center gap-2">
                        <HugeiconsIcon icon={Bookmark02Icon} />
                        <span>{t('mail:setAside')}</span>
                      </span>
                      <span className="text-xs text-muted-foreground">{t('mail:setAsideNoReminder')}</span>
                    </DropdownMenuItem>
                  </>
                )}
                {summary.setAside && actions.onUnsetAside && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem onClick={() => runAndClose(() => actions.onUnsetAside?.(summary))}>
                      <HugeiconsIcon icon={InboxIcon} />
                      {t('mail:unsetAside')}
                    </DropdownMenuItem>
                  </>
                )}
                {summary.snoozedUntil && actions.onUnsnooze && (
                  <>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem
                      variant="destructive"
                      onClick={() => runAndClose(() => actions.onUnsnooze?.(summary))}
                    >
                      <HugeiconsIcon icon={Cancel01Icon} />
                      {t('mail:unsnooze')}
                    </DropdownMenuItem>
                  </>
                )}
              </DropdownMenuSubContent>
            </DropdownMenuSub>,
          )
        }
        if (actions.onToggleTag || actions.onOpenTagPicker) {
          const tagList = actions.tags ?? []
          organizeGroup.push(
            <DropdownMenuSub key="tags-sub">
              <DropdownMenuSubTrigger>
                <HugeiconsIcon icon={Tag01Icon} />
                {t('mail:tagsAction')}
              </DropdownMenuSubTrigger>
              <DropdownMenuSubContent className="w-48">
                {tagList.map((tag) => {
                  const attached = Boolean(summary.tagIds?.includes(tag.id))
                  return (
                    <DropdownMenuItem
                      key={tag.id}
                      onClick={() => runAndClose(() => actions.onToggleTag?.(summary, tag.id, !attached))}
                      className="justify-between"
                    >
                      <span className="flex min-w-0 items-center gap-2">
                        <TagDot color={tag.color} />
                        <span className="truncate">{tag.name}</span>
                      </span>
                      {attached && <HugeiconsIcon icon={Tick02Icon} className="size-3.5 shrink-0 text-primary" />}
                    </DropdownMenuItem>
                  )
                })}
                {actions.onOpenTagPicker && (
                  <>
                    {tagList.length > 0 && <DropdownMenuSeparator />}
                    <DropdownMenuItem onClick={() => runAndClose(() => actions.onOpenTagPicker?.())}>
                      <HugeiconsIcon icon={Add01Icon} />
                      {tagList.length > 0 ? t('mail:tagMenuManageOrCreate') : t('mail:tagMenuCreate')}
                    </DropdownMenuItem>
                  </>
                )}
              </DropdownMenuSubContent>
            </DropdownMenuSub>,
          )
        }
        const moving = actions.moving
        if (!localOnly && moving?.onMoveToInbox && moving.canMoveToInbox?.(summary)) {
          organizeGroup.push(
            <DropdownMenuItem key="move-to-inbox" onClick={() => runAndClose(() => moving.onMoveToInbox?.(summary))}>
              <HugeiconsIcon icon={InboxIcon} />
              {t('mail:moveToInbox')}
            </DropdownMenuItem>,
          )
        }
        if (!localOnly && moving?.onMove && moving.canMove?.(summary)) {
          organizeGroup.push(
            <DropdownMenuItem key="move-to" onClick={() => runAndClose(() => moving.onMove?.(summary))}>
              <HugeiconsIcon icon={FolderExportIcon} />
              {t('mail:moveTo')}
            </DropdownMenuItem>,
          )
        }
        if (moving?.onSaveToLocal && (moving.canSaveToLocal?.(summary) ?? true)) {
          organizeGroup.push(
            <DropdownMenuItem key="save-to-local" onClick={() => runAndClose(() => moving.onSaveToLocal?.(summary))}>
              <HugeiconsIcon icon={FolderDownloadIcon} />
              {t('mail:saveToLocal')}
            </DropdownMenuItem>,
          )
        }
        if (moving?.onExportLocal && moving.canExportLocal?.(summary)) {
          organizeGroup.push(
            <DropdownMenuItem key="export-eml" onClick={() => runAndClose(() => moving.onExportLocal?.(summary))}>
              <HugeiconsIcon icon={FileExportIcon} />
              {t('mail:exportEml')}
            </DropdownMenuItem>,
          )
        }
        if (!localOnly && summary.from.address.trim() !== '' && actions.onCreateRule) {
          const onCreateRule = actions.onCreateRule
          organizeGroup.push(
            <DropdownMenuItem key="create-rule" onClick={() => runAndClose(() => onCreateRule(summary))}>
              <HugeiconsIcon icon={FilterHorizontalIcon} />
              {t('mail:createMailRule')}
            </DropdownMenuItem>,
          )
        }
        if (!localOnly && summary.from.address.trim() !== '' && actions.onAiCreateRule) {
          const onAiCreateRule = actions.onAiCreateRule
          organizeGroup.push(
            <DropdownMenuItem key="ai-create-rule" onClick={() => runAndClose(() => onAiCreateRule(summary))}>
              <HugeiconsIcon icon={SparklesIcon} />
              {t('mail:aiCreateMailRule')}
            </DropdownMenuItem>,
          )
        }
        if (organizeGroup.length > 0) built.push(organizeGroup)

        // Destructive group
        if (localOnly && actions.onRemoveLocal) {
          built.push([
            <DropdownMenuItem
              key="remove-local"
              variant="destructive"
              onClick={() => runAndClose(() => actions.onRemoveLocal?.())}
            >
              <HugeiconsIcon icon={Delete02Icon} />
              {t('mail:removeLocalCopy')}
            </DropdownMenuItem>,
          ])
        } else if (!localOnly && actions.onDelete) {
          built.push([
            <DropdownMenuItem
              key="delete"
              variant="destructive"
              onClick={() => runAndClose(() => actions.onDelete?.(summary))}
            >
              <HugeiconsIcon icon={Delete02Icon} />
              {t('mail:delete')}
            </DropdownMenuItem>,
          ])
        }
      }
    }

    return built
  }, [
    menu,
    actions,
    summary,
    localOnly,
    canSnooze,
    presets,
    onClose,
    onCopySelection,
    onSelectAll,
    onOpenLink,
    onCopyLink,
    onOpenActionItem,
    onViewImage,
    onCopyImage,
    onSaveImage,
    onCopyImageUrl,
    canLoadRemoteImages,
    onLoadRemoteImages,
    onCopyBlockedImageUrl,
  ])

  const open = menu !== null && sections.length > 0

  return (
    <DropdownMenu
      open={open}
      modal={false}
      onOpenChange={(next) => {
        if (!next) onClose()
      }}
    >
      <DropdownMenuContent
        anchor={anchor}
        align="start"
        side="bottom"
        sideOffset={0}
        alignOffset={0}
        aria-label={t('mail:bodyContextMenu')}
        className="w-auto min-w-44 max-w-64"
      >
        {sections.map((items, index) => (
          <Fragment key={index}>
            {index > 0 && <DropdownMenuSeparator />}
            {items}
          </Fragment>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

/**
 * Wraps main-window plain-text message bodies (plain-text fallback and OpenPGP
 * decrypted plain text) so right-clicking opens the same unified `BodyContextMenu`
 * instead of being silently swallowed by `installBrowserDefaultGuards`.
 */
export function PlainBodySurface({
  client,
  resetKey,
  className,
  children,
}: {
  client: MailxClient
  resetKey: string
  className?: string
  children: ReactNode
}) {
  const containerRef = useRef<HTMLDivElement | null>(null)
  const [menu, setMenu] = useState<ActiveBodyContextMenu | null>(null)
  const dismiss = useCallback(() => setMenu(null), [])

  useEffect(() => registerBodyMenuDismisser(dismiss), [dismiss])

  useEffect(() => {
    if (!menu) return
    const close = () => setMenu(null)
    window.addEventListener('scroll', close, true)
    window.addEventListener('resize', close)
    return () => {
      window.removeEventListener('scroll', close, true)
      window.removeEventListener('resize', close)
    }
  }, [menu])

  const copySelection = useCallback(() => {
    const text = menu?.selection ?? ''
    setMenu(null)
    if (!text) return
    if (client.copyText) {
      void client.copyText(text).catch(() => {
        toast.error(t('mail:copySelectedTextFailed'))
      })
      return
    }
    void writeClipboardText(text).then((ok) => {
      if (!ok) toast.error(t('mail:copySelectedTextFailed'))
    }, () => {
      toast.error(t('mail:copySelectedTextFailed'))
    })
  }, [client, menu])

  const selectAll = useCallback(() => {
    setMenu(null)
    const node = containerRef.current
    const sel = window.getSelection?.()
    if (!node || !sel) return
    sel.removeAllRanges()
    sel.selectAllChildren(node)
  }, [])

  return (
    <>
      <div
        ref={containerRef}
        className={className}
        onContextMenu={(event) => {
          event.preventDefault()
          const node = containerRef.current
          let selection = ''
          const sel = window.getSelection?.()
          if (sel && sel.rangeCount > 0 && node) {
            const raw = sel.toString()
            if (raw.length > 0) {
              const range = sel.getRangeAt(0)
              const intersects = typeof range.intersectsNode === 'function'
                ? range.intersectsNode(node)
                : node.contains(sel.anchorNode) || node.contains(sel.focusNode)
              if (intersects) selection = raw.slice(0, MAX_SELECTION_CHARS)
            }
          }
          let x = event.clientX
          let y = event.clientY
          if (!Number.isFinite(x) || !Number.isFinite(y) || (x <= 0 && y <= 0)) {
            const rect = node?.getBoundingClientRect()
            x = (rect?.left ?? 0) + 16
            y = (rect?.top ?? 0) + 16
          }
          dismissAllBodyMenus(dismiss)
          setMenu({
            x,
            y,
            selection,
            link: null,
            image: null,
            blockedRemoteIndex: null,
            openedAt: new Date(),
          })
        }}
      >
        {children}
      </div>
      <FailureBoundary area="readingPane" onFailure={reportFailureTo(client)} resetKey={resetKey}>
        <BodyContextMenu
          menu={menu}
          onClose={dismiss}
          onCopySelection={copySelection}
          onSelectAll={selectAll}
        />
      </FailureBoundary>
    </>
  )
}
