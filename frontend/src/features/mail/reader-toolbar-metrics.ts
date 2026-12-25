/**
 * Pure width arithmetic for the responsive reader toolbar: icons fold into
 * the `···` menu by tier from right to left, and once every inline action fits
 * as an icon the leftmost reply group may show its name beside the icon.
 * Low-frequency actions ("Save to local folder…", "Save as .eml…") live
 * permanently inside `···`.
 */

export const ICON_SLOT_PX = 36
/** Horizontal budget for a short vertical divider (`mx-1 w-px`) and its flanking gaps. */
export const GROUP_GAP_PX = 16
export const TRANSLATION_SLOT_PX = 56
export const OVERFLOW_BUTTON_PX = 40
/** Gap between an icon and its name in a labelled button. */
const LABEL_GAP_PX = 4

export type TierWidths = Record<1 | 2 | 3 | 4, number>
/** `none` = icons only, `respond` = reply / reply all / forward (and edit as new) labelled. */
export type ToolbarLabelMode = 'none' | 'respond'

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
 * appear once every action already fits as icons, and only the reply group
 * gets them: the triage group carries long, state-dependent labels ("Move
 * to…", "Save as .eml…", "Unarchive", "Unsnooze") that would crowd the row
 * and make it jitter as the message body or the star state changes. A width
 * of 0 (jsdom, before layout) keeps icons only.
 */
export function pickLabelMode(
  availableWidth: number,
  widths: Record<ToolbarLabelMode, TierWidths>,
  alwaysShowOverflow = false,
): ToolbarLabelMode {
  if (availableWidth <= 0) return 'none'
  const budget = alwaysShowOverflow ? Math.max(0, availableWidth - OVERFLOW_BUTTON_PX) : availableWidth
  if (tierTotal(widths.respond) <= budget) return 'respond'
  return 'none'
}
