import { useMemo } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon, Link01Icon, SquareArrowUpRightIcon } from '@hugeicons/core-free-icons'
import { useTranslation } from 'react-i18next'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
} from '@/components/ui/dropdown-menu'
import { t } from '@/i18n'

export type ActiveBodyLinkMenu = {
  kind: 'link' | 'action'
  index: number
  x: number
  y: number
  selection: string
  documentToken: string
}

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
 * Trusted main-window menu opened when the user right-clicks a bound link
 * inside an isolated email body frame. Avoids exposing internal `mailx-body`
 * URLs or document tokens through the WebView's default link context menu.
 */
export function BodyLinkMenu({
  menu,
  onClose,
  onOpenLink,
  onCopyLink,
  onCopySelection,
}: {
  menu: ActiveBodyLinkMenu | null
  onClose: () => void
  onOpenLink: () => void
  onCopyLink: () => void
  onCopySelection: () => void
}) {
  useTranslation()
  const anchor = useMemo(
    () => (menu ? { getBoundingClientRect: () => pointRect(menu.x, menu.y) } : null),
    [menu],
  )
  const hasLink = menu?.kind === 'link'
  const hasSelection = (menu?.selection.length ?? 0) > 0
  const open = menu !== null && (hasLink || hasSelection)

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
        aria-label={t('mail:bodyLinkMenu')}
        className="w-auto min-w-36"
      >
        {hasLink && (
          <>
            <DropdownMenuItem onClick={onOpenLink}>
              <HugeiconsIcon icon={SquareArrowUpRightIcon} />
              {t('mail:openBodyLink')}
            </DropdownMenuItem>
            <DropdownMenuItem onClick={onCopyLink}>
              <HugeiconsIcon icon={Link01Icon} />
              {t('mail:copyBodyLink')}
            </DropdownMenuItem>
          </>
        )}
        {hasLink && hasSelection && <DropdownMenuSeparator />}
        {hasSelection && (
          <DropdownMenuItem onClick={onCopySelection}>
            <HugeiconsIcon icon={Copy01Icon} />
            {t('mail:copySelectedText')}
          </DropdownMenuItem>
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}
