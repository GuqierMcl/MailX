/**
 * Pure width arithmetic for the responsive reader toolbar: icons shrink into
 * the `···` menu by tier, and once everything fits as icons the buttons may
 * show their names beside them.
 */

export const ICON_SLOT_PX = 36
export const GROUP_GAP_PX = 12
export const TRANSLATION_SLOT_PX = 56
export const OVERFLOW_BUTTON_PX = 40
/** Gap between an icon and its name in a labelled button. */
const LABEL_GAP_PX = 4

export type TierWidths = Record<1 | 2 | 3 | 4, number>
/** `none` = icons only, `respond` = reply actions labelled, `all` = every core action labelled. */
export type ToolbarLabelMode = 'none' | 'respond' | 'all'

/** Rough rendered width of a button name at the toolbar's 12px text size. */
export function labelTextPx(label: string): number {
  let width = 0
  for (const character of label) {
    // CJK glyphs are full-width; Latin letters, digits and punctuation average half.
    width += /[\u2026\u2e80-\u9fff\u3000-\u303f\uff00-\uffef]/.test(character) ? 12 : 6.3
  }
  return Math.ceil(width)
}

/** Width of a button that shows its name beside the icon, in place of an icon-only slot. */
export function labelledSlotPx(label: string): number {
  return ICON_SLOT_PX + LABEL_GAP_PX + labelTextPx(label)
}

function tierTotal(widths: TierWidths): number {
  return widths[1] + widths[2] + widths[3] + widths[4]
}

/**
 * Whether the visible buttons show their names beside the icons. Names only
 * appear once every action already fits as icons: reply / reply all / forward
 * get them first, and the remaining actions join once the row fits all of
 * them. A width of 0 (jsdom, before layout) keeps icons only.
 */
export function pickLabelMode(
  availableWidth: number,
  widths: Record<ToolbarLabelMode, TierWidths>,
  alwaysShowOverflow = false,
): ToolbarLabelMode {
  if (availableWidth <= 0) return 'none'
  const budget = alwaysShowOverflow ? Math.max(0, availableWidth - OVERFLOW_BUTTON_PX) : availableWidth
  if (tierTotal(widths.all) <= budget) return 'all'
  if (tierTotal(widths.respond) <= budget) return 'respond'
  return 'none'
}
