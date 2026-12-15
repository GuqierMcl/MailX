export interface MailxPalette {
  isDark: boolean;
  /** Outer canvas & drawer background (ui-design.md: --sidebar) */
  canvas: string;
  /** Primary reading & list surface (ui-design.md: --background) */
  surface: string;
  /** Subtle secondary surface (inputs, chips, pills) */
  surfaceMuted: string;
  /** Elevated modal / popover / Android frosted fallback surface */
  surfaceElevated: string;
  /** Selected row background (multi-select / active) */
  selectionBg: string;
  selectionBorder: string;
  /** Primary text */
  text: string;
  /** Secondary text (preview, dates, metadata) */
  textMuted: string;
  /** Subtle text (section headers, placeholders) */
  textSubtle: string;
  /** Control border (form inputs, pills, outline buttons — never row dividers) */
  border: string;
  /** Optional subtle list divider when appearance.listDividers is true */
  listDivider: string;
  /** Primary interactive accent */
  primary: string;
  primaryText: string;
  /** Fixed unread dot blue (ui-design.md: blue-500 / blue-400, never accent) */
  unreadDot: string;
  /** Amber star (ui-design.md) */
  starAmber: string;
  /** Offline complete green badge (ui-design.md: emerald-600/70 / emerald-400/70) */
  offlineGreen: string;
  /** Swipe / action semantic colors */
  archiveTeal: string;
  moveIndigo: string;
  destructive: string;
  destructiveBg: string;
  warning: string;
  warningBg: string;
  /** Glass fallback surface for Android / non-Liquid-Glass platforms */
  glassFallbackBg: string;
  glassFallbackBorder: string;
}

export const LIGHT_PALETTE: MailxPalette = {
  isDark: false,
  canvas: "#F3F4F6",
  surface: "#FFFFFF",
  surfaceMuted: "#F3F4F6",
  surfaceElevated: "rgba(255, 255, 255, 0.94)",
  selectionBg: "rgba(59, 130, 246, 0.09)",
  selectionBorder: "#3B82F6",
  text: "#111827",
  textMuted: "#4B5563",
  textSubtle: "#6B7280",
  border: "rgba(17, 24, 39, 0.12)",
  listDivider: "rgba(17, 24, 39, 0.07)",
  primary: "#2563EB",
  primaryText: "#FFFFFF",
  unreadDot: "#3B82F6",
  starAmber: "#F59E0B",
  offlineGreen: "rgba(5, 150, 105, 0.72)",
  archiveTeal: "#0D9488",
  moveIndigo: "#4F46E5",
  destructive: "#DC2626",
  destructiveBg: "rgba(220, 38, 38, 0.1)",
  warning: "#B45309",
  warningBg: "rgba(245, 158, 11, 0.14)",
  glassFallbackBg: "rgba(255, 255, 255, 0.86)",
  glassFallbackBorder: "rgba(17, 24, 39, 0.1)",
};

export const DARK_PALETTE: MailxPalette = {
  isDark: true,
  canvas: "#0B0C0E",
  surface: "#171717",
  surfaceMuted: "#222428",
  surfaceElevated: "rgba(28, 30, 34, 0.94)",
  selectionBg: "rgba(96, 165, 250, 0.15)",
  selectionBorder: "#60A5FA",
  text: "#F9FAFB",
  textMuted: "#A1A1AA",
  textSubtle: "#71717A",
  border: "rgba(255, 255, 255, 0.13)",
  listDivider: "rgba(255, 255, 255, 0.08)",
  primary: "#3B82F6",
  primaryText: "#FFFFFF",
  unreadDot: "#60A5FA",
  starAmber: "#FBBF24",
  offlineGreen: "rgba(52, 211, 153, 0.75)",
  archiveTeal: "#14B8A6",
  moveIndigo: "#818CF8",
  destructive: "#F87171",
  destructiveBg: "rgba(248, 113, 113, 0.16)",
  warning: "#FBBF24",
  warningBg: "rgba(251, 191, 36, 0.16)",
  glassFallbackBg: "rgba(32, 34, 38, 0.84)",
  glassFallbackBorder: "rgba(255, 255, 255, 0.14)",
};
