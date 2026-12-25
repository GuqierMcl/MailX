import type {
  EmailRecipients,
  ListDensity,
  MailTag,
  PreviewLines,
} from "@mailx/generated/accounts";

export interface ResolvedRowTags {
  primary: MailTag | null;
  overflow: number;
}

/**
 * Mirrors Desktop `EmailRowTags`: keeps tag ordering, excludes `activeTagId`
 * inside that tag's own view, and returns at most one visible tag pill + `+N`.
 */
export function resolveRowTags(
  tagIds: readonly string[] | undefined,
  tagsById: ReadonlyMap<string, MailTag> | undefined,
  activeTagId?: string | null,
): ResolvedRowTags {
  if (!tagIds || tagIds.length === 0 || !tagsById || tagsById.size === 0) {
    return { primary: null, overflow: 0 };
  }
  const visible: MailTag[] = [];
  for (const id of tagIds) {
    if (activeTagId && id === activeTagId) continue;
    const tag = tagsById.get(id);
    if (tag) visible.push(tag);
  }
  if (visible.length === 0) {
    return { primary: null, overflow: 0 };
  }
  return {
    primary: visible[0],
    overflow: visible.length - 1,
  };
}

export function parseHexRgb(
  color: string | null | undefined,
): { r: number; g: number; b: number } | null {
  if (!color) return null;
  const match = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(
    color.trim(),
  );
  if (!match) return null;
  return {
    r: parseInt(match[1], 16),
    g: parseInt(match[2], 16),
    b: parseInt(match[3], 16),
  };
}

function clampByte(v: number): number {
  return Math.max(0, Math.min(255, Math.round(v)));
}

function readableTintedText(
  rgb: { r: number; g: number; b: number },
  isDark: boolean,
): string {
  if (isDark) {
    // Lift toward white so deep blues/purples stay legible on dark surfaces.
    const r = clampByte(rgb.r + (255 - rgb.r) * 0.42);
    const g = clampByte(rgb.g + (255 - rgb.g) * 0.42);
    const b = clampByte(rgb.b + (255 - rgb.b) * 0.42);
    return `rgb(${r}, ${g}, ${b})`;
  }
  // Darken slightly so bright amber/cyan stay legible on white surfaces.
  const r = clampByte(rgb.r * 0.78);
  const g = clampByte(rgb.g * 0.78);
  const b = clampByte(rgb.b * 0.78);
  return `rgb(${r}, ${g}, ${b})`;
}

export interface TagPillColors {
  bg: string;
  text: string;
  dot: string;
}

export function getTagPillColors(color: string, isDark: boolean): TagPillColors {
  const rgb = parseHexRgb(color) ?? { r: 37, g: 99, b: 235 };
  const dot = parseHexRgb(color) ? color.trim() : "#2563eb";
  return {
    bg: isDark
      ? `rgba(${rgb.r}, ${rgb.g}, ${rgb.b}, 0.24)`
      : `rgba(${rgb.r}, ${rgb.g}, ${rgb.b}, 0.13)`,
    text: readableTintedText(rgb, isDark),
    dot,
  };
}

export interface AccountInlineColors {
  bar: string;
  text: string;
}

export function getAccountInlineColors(
  color: string | null | undefined,
  isDark: boolean,
  fallbackText: string,
): AccountInlineColors {
  const rgb = parseHexRgb(color);
  if (!rgb) {
    return {
      bar: isDark ? "rgba(255, 255, 255, 0.28)" : "rgba(17, 24, 39, 0.24)",
      text: fallbackText,
    };
  }
  return {
    bar: color!.trim(),
    text: readableTintedText(rgb, isDark),
  };
}

export interface MailRowMetrics {
  paddingVertical: number;
  avatarSize: number;
  mailboxBadgeSize: number;
  contentGap: number;
  previewLinesCount: number;
  previewMinHeight: number;
}

export function getMailRowMetrics(
  density: ListDensity,
  previewLines: PreviewLines,
): MailRowMetrics {
  const previewLinesCount =
    previewLines === "none"
      ? 0
      : previewLines === "one"
        ? 1
        : previewLines === "three"
          ? 3
          : 2;

  const densitySpec =
    density === "compact"
      ? {
          paddingVertical: 7,
          avatarSize: 34,
          mailboxBadgeSize: 16,
          contentGap: 1.5,
        }
      : density === "comfortable"
        ? {
            paddingVertical: 13,
            avatarSize: 40,
            mailboxBadgeSize: 18,
            contentGap: 4,
          }
        : {
            paddingVertical: 10,
            avatarSize: 38,
            mailboxBadgeSize: 18,
            contentGap: 2.5,
          };

  return {
    ...densitySpec,
    previewLinesCount,
    previewMinHeight: previewLinesCount * 18,
  };
}

/**
 * Desktop divider rule (`docs/architecture/ui-design.md`): draw a subtle inset
 * divider between two adjacent rows only when `listDividers` is on, the next
 * item is another row (not a date header or list end), and neither adjacent
 * row is currently selected.
 */
export function shouldShowRowDivider(opts: {
  listDividers: boolean;
  currentSelected: boolean;
  nextIsRow: boolean;
  nextSelected: boolean;
}): boolean {
  return (
    opts.listDividers &&
    opts.nextIsRow &&
    !opts.currentSelected &&
    !opts.nextSelected
  );
}

export interface SentRecipientParts {
  full: string;
  prefix: string;
  primaryName: string;
  suffix: string;
}

const SENTINEL = "\u0000";

/**
 * Formats Sent-folder recipient summaries into `{ prefix, primaryName, suffix }`
 * so search highlighting only highlights the actual recipient name, never
 * localized boilerplate such as `"致："` or `"To: "`.
 */
export function formatSentRecipientsLabel(
  to: EmailRecipients,
  labels: {
    noRecipients: string;
    single: (name: string) => string;
    many: (name: string, total: number, more: number) => string;
  },
): SentRecipientParts {
  const first = to.addresses[0];
  if (!first) {
    return {
      full: labels.noRecipients,
      prefix: labels.noRecipients,
      primaryName: "",
      suffix: "",
    };
  }
  const primaryName = first.name?.trim() || first.address || labels.noRecipients;
  const template =
    to.total > 1
      ? labels.many(SENTINEL, to.total, to.total - 1)
      : labels.single(SENTINEL);
  const idx = template.indexOf(SENTINEL);
  if (idx < 0) {
    return {
      full: template,
      prefix: template,
      primaryName: "",
      suffix: "",
    };
  }
  const prefix = template.slice(0, idx);
  const suffix = template.slice(idx + SENTINEL.length);
  return {
    full: `${prefix}${primaryName}${suffix}`,
    prefix,
    primaryName,
    suffix,
  };
}
