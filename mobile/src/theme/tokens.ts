export type MobileColorScheme = "light" | "dark";

export interface TintedColorPair {
  bg: string;
  fg: string;
}

export type AttachmentColorSlot =
  | "image"
  | "pdf"
  | "spreadsheet"
  | "archive"
  | "audio"
  | "video"
  | "code"
  | "document";

export interface MailxPalette {
  isDark: boolean;
  /** Canonical light/dark signal consumed by native chrome and GlassView */
  colorScheme: MobileColorScheme;
  /** Contrasting expo-status-bar foreground style */
  statusBarStyle: "dark" | "light";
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
  /** High-contrast foreground on solid colored surfaces (swipe actions, badges, checkmarks) */
  onBrand: string;
  /** Neutral white backing circle behind full-color provider logos */
  logoBadgeBg: string;
  /** Control border (form inputs, pills, outline buttons — never row dividers) */
  border: string;
  /** Subtle card border for reader message cards */
  cardBorder: string;
  /** Optional subtle list divider when appearance.listDividers is true */
  listDivider: string;
  /** Interactive row press wash (mail rows, draft rows, recent search rows) */
  rowPressBg: string;
  /** Quiet neutral pill fill (tag overflow `+N`, secondary inline chips) */
  subtlePillBg: string;
  /** Primary interactive accent */
  primary: string;
  primaryText: string;
  /** Fixed unread dot blue (ui-design.md: blue-500 / blue-400, never accent) */
  unreadDot: string;
  /** Amber star (ui-design.md) */
  starAmber: string;
  /** Replied / forwarded / priority status markers (aligned with Desktop EmailCard) */
  repliedIcon: string;
  forwardedIcon: string;
  priorityIcon: string;
  /** Offline complete green badge (ui-design.md: emerald-600/70 / emerald-400/70) */
  offlineGreen: string;
  /** Swipe / action semantic colors */
  archiveTeal: string;
  moveIndigo: string;
  snoozeOrange: string;
  setAsideViolet: string;
  destructive: string;
  destructiveBg: string;
  warning: string;
  warningBg: string;
  /** Verification code chip fills and copied confirmation text */
  otpReadBg: string;
  otpCopiedBg: string;
  otpCopiedText: string;
  /** Search match highlight wash */
  searchHighlightBg: string;
  /** Fallback account indicator bar when account has no custom color */
  accountNeutralBar: string;
  /** Modal & drawer backdrop scrim, sheet pull grabber, and native shadow color */
  scrim: string;
  sheetGrabber: string;
  shadowColor: string;
  /** Glass fallback surface for Android / non-Liquid-Glass platforms */
  glassFallbackBg: string;
  glassFallbackBorder: string;
  /** Crisp flat inline controls & choice pills (both iOS & Android) */
  controlBg: string;
  controlBorder: string;
  controlActiveBg: string;
  controlActiveBorder: string;
  controlActiveText: string;
  controlDestructiveBg: string;
  controlDestructiveBorder: string;
  /** 100% opaque floating surfaces on Android (prevents elevation shadow bleed) */
  floatingBg: string;
  floatingBorder: string;
  /** Perceptible translucent tints for iOS GlassView & BlurView floating docks */
  iosGlassActiveTint: string;
  iosGlassDestructiveTint: string;
}

export const LIGHT_PALETTE: MailxPalette = {
  isDark: false,
  colorScheme: "light",
  statusBarStyle: "dark",
  canvas: "#F3F4F6",
  surface: "#FFFFFF",
  surfaceMuted: "#F3F4F6",
  surfaceElevated: "rgba(255, 255, 255, 0.94)",
  selectionBg: "rgba(37, 99, 235, 0.11)",
  selectionBorder: "#3B82F6",
  text: "#111827",
  textMuted: "#4B5563",
  textSubtle: "#6B7280",
  onBrand: "#FFFFFF",
  logoBadgeBg: "#FFFFFF",
  border: "rgba(17, 24, 39, 0.12)",
  cardBorder: "rgba(17, 24, 39, 0.06)",
  listDivider: "rgba(17, 24, 39, 0.07)",
  rowPressBg: "rgba(17, 24, 39, 0.045)",
  subtlePillBg: "rgba(17, 24, 39, 0.06)",
  primary: "#2563EB",
  primaryText: "#FFFFFF",
  unreadDot: "#3B82F6",
  starAmber: "#F59E0B",
  repliedIcon: "rgba(124, 58, 237, 0.80)",
  forwardedIcon: "rgba(234, 88, 12, 0.80)",
  priorityIcon: "rgba(217, 119, 6, 0.85)",
  offlineGreen: "rgba(5, 150, 105, 0.72)",
  archiveTeal: "#0D9488",
  moveIndigo: "#4F46E5",
  snoozeOrange: "#EA580C",
  setAsideViolet: "#7C3AED",
  destructive: "#DC2626",
  destructiveBg: "rgba(220, 38, 38, 0.1)",
  warning: "#B45309",
  warningBg: "rgba(245, 158, 11, 0.14)",
  otpReadBg: "rgba(17, 24, 39, 0.07)",
  otpCopiedBg: "rgba(16, 185, 129, 0.14)",
  otpCopiedText: "#047857",
  searchHighlightBg: "rgba(252, 211, 77, 0.45)",
  accountNeutralBar: "rgba(17, 24, 39, 0.24)",
  scrim: "rgba(0, 0, 0, 0.38)",
  sheetGrabber: "rgba(17, 24, 39, 0.14)",
  shadowColor: "#000000",
  glassFallbackBg: "rgba(255, 255, 255, 0.86)",
  glassFallbackBorder: "rgba(17, 24, 39, 0.1)",
  controlBg: "#F1F3F5",
  controlBorder: "rgba(17, 24, 39, 0.08)",
  controlActiveBg: "#DBEAFE",
  controlActiveBorder: "rgba(37, 99, 235, 0.34)",
  controlActiveText: "#1D4ED8",
  controlDestructiveBg: "#FEE2E2",
  controlDestructiveBorder: "rgba(220, 38, 38, 0.28)",
  floatingBg: "#FFFFFF",
  floatingBorder: "rgba(17, 24, 39, 0.10)",
  iosGlassActiveTint: "rgba(37, 99, 235, 0.20)",
  iosGlassDestructiveTint: "rgba(220, 38, 38, 0.18)",
};

export const DARK_PALETTE: MailxPalette = {
  isDark: true,
  colorScheme: "dark",
  statusBarStyle: "light",
  canvas: "#0B0C0E",
  surface: "#171717",
  surfaceMuted: "#222428",
  surfaceElevated: "rgba(28, 30, 34, 0.94)",
  selectionBg: "rgba(96, 165, 250, 0.15)",
  selectionBorder: "#60A5FA",
  text: "#F9FAFB",
  textMuted: "#A1A1AA",
  textSubtle: "#71717A",
  onBrand: "#FFFFFF",
  logoBadgeBg: "#FFFFFF",
  border: "rgba(255, 255, 255, 0.13)",
  cardBorder: "rgba(255, 255, 255, 0.08)",
  listDivider: "rgba(255, 255, 255, 0.08)",
  rowPressBg: "rgba(255, 255, 255, 0.05)",
  subtlePillBg: "rgba(255, 255, 255, 0.08)",
  primary: "#3B82F6",
  primaryText: "#FFFFFF",
  unreadDot: "#60A5FA",
  starAmber: "#FBBF24",
  repliedIcon: "rgba(167, 139, 250, 0.85)",
  forwardedIcon: "rgba(251, 146, 60, 0.85)",
  priorityIcon: "rgba(251, 191, 36, 0.85)",
  offlineGreen: "rgba(52, 211, 153, 0.75)",
  archiveTeal: "#14B8A6",
  moveIndigo: "#818CF8",
  snoozeOrange: "#F97316",
  setAsideViolet: "#8B5CF6",
  destructive: "#F87171",
  destructiveBg: "rgba(248, 113, 113, 0.16)",
  warning: "#FBBF24",
  warningBg: "rgba(251, 191, 36, 0.16)",
  otpReadBg: "rgba(255, 255, 255, 0.10)",
  otpCopiedBg: "rgba(52, 211, 153, 0.22)",
  otpCopiedText: "#6EE7B7",
  searchHighlightBg: "rgba(251, 191, 36, 0.28)",
  accountNeutralBar: "rgba(255, 255, 255, 0.28)",
  scrim: "rgba(0, 0, 0, 0.48)",
  sheetGrabber: "rgba(255, 255, 255, 0.22)",
  shadowColor: "#000000",
  glassFallbackBg: "rgba(32, 34, 38, 0.84)",
  glassFallbackBorder: "rgba(255, 255, 255, 0.14)",
  controlBg: "#222429",
  controlBorder: "rgba(255, 255, 255, 0.09)",
  controlActiveBg: "#1E3A5F",
  controlActiveBorder: "rgba(96, 165, 250, 0.44)",
  controlActiveText: "#60A5FA",
  controlDestructiveBg: "#3B1C1E",
  controlDestructiveBorder: "rgba(248, 113, 113, 0.36)",
  floatingBg: "#22242A",
  floatingBorder: "rgba(255, 255, 255, 0.13)",
  iosGlassActiveTint: "rgba(59, 130, 246, 0.28)",
  iosGlassDestructiveTint: "rgba(248, 113, 113, 0.24)",
};

export const DEFAULT_TAG_COLOR_HEX = "#2563eb";
export const DEFAULT_TAG_COLOR_RGB = { r: 37, g: 99, b: 235 } as const;
export const TAG_COLOR_PRESETS: readonly string[] = [
  "#2563eb",
  "#0d9488",
  "#16a34a",
  "#d97706",
  "#ea580c",
  "#dc2626",
  "#db2777",
  "#7c3aed",
];
export const TAG_STARTER_COLORS = {
  toReply: "#d97706",
  toDo: "#2563eb",
  followUp: "#7c3aed",
} as const;

export const DEFAULT_ACCOUNT_COLOR = "#2563EB";
export const ACCOUNT_COLOR_PRESETS: readonly (string | null)[] = [
  null,
  "#2563EB",
  "#0D9488",
  "#7C3AED",
  "#DB2777",
  "#EA580C",
  "#16A34A",
];

export const LIGHT_AVATAR_PALETTE: readonly TintedColorPair[] = [
  { bg: "#DBEAFE", fg: "#1D4ED8" }, // Blue
  { bg: "#CCFBF1", fg: "#0F766E" }, // Teal
  { bg: "#EDE9FE", fg: "#6D28D9" }, // Violet
  { bg: "#FCE7F3", fg: "#BE185D" }, // Pink
  { bg: "#FFEDD5", fg: "#C2410C" }, // Orange
  { bg: "#E0F2FE", fg: "#0369A1" }, // Sky
  { bg: "#E0E7FF", fg: "#4338CA" }, // Indigo
  { bg: "#DCFCE7", fg: "#15803D" }, // Emerald
];

export const DARK_AVATAR_PALETTE: readonly TintedColorPair[] = [
  { bg: "#1E3A5F", fg: "#93C5FD" }, // Blue
  { bg: "#134E4A", fg: "#5EEAD4" }, // Teal
  { bg: "#3B2366", fg: "#C4B5FD" }, // Violet
  { bg: "#501B3A", fg: "#F9A8D4" }, // Pink
  { bg: "#532712", fg: "#FDBA74" }, // Orange
  { bg: "#153E5C", fg: "#7DD3FC" }, // Sky
  { bg: "#262B66", fg: "#A5B4FC" }, // Indigo
  { bg: "#14432A", fg: "#86EFAC" }, // Emerald
];

export const LIGHT_ATTACHMENT_PALETTE: Readonly<
  Record<AttachmentColorSlot, TintedColorPair>
> = {
  image: { bg: "#E0F2FE", fg: "#0369A1" },
  pdf: { bg: "#FEE2E2", fg: "#DC2626" },
  spreadsheet: { bg: "#DCFCE7", fg: "#15803D" },
  archive: { bg: "#FEF3C7", fg: "#B45309" },
  audio: { bg: "#EDE9FE", fg: "#6D28D9" },
  video: { bg: "#FCE7F3", fg: "#BE185D" },
  code: { bg: "#CCFBF1", fg: "#0F766E" },
  document: { bg: "#E0E7FF", fg: "#4338CA" },
};

export const DARK_ATTACHMENT_PALETTE: Readonly<
  Record<AttachmentColorSlot, TintedColorPair>
> = {
  image: { bg: "#1E3A5F", fg: "#7DD3FC" },
  pdf: { bg: "#4C1D24", fg: "#FCA5A5" },
  spreadsheet: { bg: "#14432A", fg: "#86EFAC" },
  archive: { bg: "#4A3214", fg: "#FCD34D" },
  audio: { bg: "#3B2366", fg: "#C4B5FD" },
  video: { bg: "#501B3A", fg: "#F9A8D4" },
  code: { bg: "#134E4A", fg: "#5EEAD4" },
  document: { bg: "#262B66", fg: "#A5B4FC" },
};
