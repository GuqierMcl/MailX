export interface TintedAvatarColors {
  bg: string;
  fg: string;
}

const LIGHT_AVATAR_PALETTE: readonly TintedAvatarColors[] = [
  { bg: "#DBEAFE", fg: "#1D4ED8" }, // Blue
  { bg: "#CCFBF1", fg: "#0F766E" }, // Teal
  { bg: "#EDE9FE", fg: "#6D28D9" }, // Violet
  { bg: "#FCE7F3", fg: "#BE185D" }, // Pink
  { bg: "#FFEDD5", fg: "#C2410C" }, // Orange
  { bg: "#E0F2FE", fg: "#0369A1" }, // Sky
  { bg: "#E0E7FF", fg: "#4338CA" }, // Indigo
  { bg: "#DCFCE7", fg: "#15803D" }, // Emerald
];

const DARK_AVATAR_PALETTE: readonly TintedAvatarColors[] = [
  { bg: "#1E3A5F", fg: "#93C5FD" }, // Blue
  { bg: "#134E4A", fg: "#5EEAD4" }, // Teal
  { bg: "#3B2366", fg: "#C4B5FD" }, // Violet
  { bg: "#501B3A", fg: "#F9A8D4" }, // Pink
  { bg: "#532712", fg: "#FDBA74" }, // Orange
  { bg: "#153E5C", fg: "#7DD3FC" }, // Sky
  { bg: "#262B66", fg: "#A5B4FC" }, // Indigo
  { bg: "#14432A", fg: "#86EFAC" }, // Emerald
];

/**
 * Deterministic low-saturation tinted avatar pair seeded strictly by
 * correspondent address/name (never by account color).
 */
export function getTintedAvatarColors(
  seed: string,
  isDark: boolean,
): TintedAvatarColors {
  const normalized = seed.trim().toLowerCase();
  let hash = 0;
  for (let i = 0; i < normalized.length; i += 1) {
    hash = (hash * 31 + normalized.charCodeAt(i)) | 0;
  }
  const palette = isDark ? DARK_AVATAR_PALETTE : LIGHT_AVATAR_PALETTE;
  return palette[Math.abs(hash) % palette.length];
}

const WRAPPER_EDGE_RE = /^[\s"'“”‘’<>()[\]【】]+|[\s"'“”‘’<>()[\]【】]+$/g;

/**
 * Extracts a single Unicode-safe avatar initial after stripping leading
 * quotation marks and brackets.
 */
export function getAvatarInitial(label: string): string {
  const cleaned = label.replace(WRAPPER_EDGE_RE, "").trim();
  if (!cleaned) return "?";
  const first = Array.from(cleaned)[0];
  return first ? first.toUpperCase() : "?";
}

/**
 * Middle-truncates long attachment filenames while keeping the trailing
 * file extension (e.g. `.pdf`, `.png`) and last few stem characters intact.
 */
export function formatMiddleEllipsisFilename(
  filename: string,
  maxChars = 26,
): string {
  const trimmed = filename.trim();
  const limit = Math.max(10, Math.floor(maxChars));
  const chars = Array.from(trimmed);
  if (chars.length <= limit) return trimmed;

  const lastDot = chars.lastIndexOf(".");
  const extLen = lastDot > 0 ? chars.length - lastDot : 0;

  if (lastDot > 0 && extLen >= 2 && extLen <= 10) {
    const extChars = chars.slice(lastDot);
    const stemChars = chars.slice(0, lastDot);
    const availableForStem = limit - extLen - 1; // 1 char for "…"

    if (availableForStem >= 5) {
      const tailStemCount = Math.min(3, Math.floor(availableForStem / 3));
      const headStemCount = Math.max(1, availableForStem - tailStemCount);
      const head = stemChars.slice(0, headStemCount).join("");
      const tail =
        tailStemCount > 0
          ? stemChars.slice(stemChars.length - tailStemCount).join("")
          : "";
      return `${head}…${tail}${extChars.join("")}`;
    }

    if (availableForStem >= 1) {
      return `${stemChars.slice(0, availableForStem).join("")}…${extChars.join("")}`;
    }
  }

  const tailCount = Math.max(3, Math.floor((limit - 1) / 3));
  const headCount = Math.max(1, limit - 1 - tailCount);
  return `${chars.slice(0, headCount).join("")}…${chars.slice(chars.length - tailCount).join("")}`;
}

export type AttachmentSemanticKind =
  | "image"
  | "pdf"
  | "spreadsheet"
  | "archive"
  | "audio"
  | "video"
  | "code"
  | "document";

export type AttachmentIconName =
  | "image-outline"
  | "document-text-outline"
  | "grid-outline"
  | "archive-outline"
  | "musical-notes-outline"
  | "videocam-outline"
  | "code-slash-outline"
  | "document-outline";

export interface AttachmentVisuals {
  iconName: AttachmentIconName;
  bg: string;
  fg: string;
}

function fileExtension(filename: string): string {
  const lower = filename.trim().toLowerCase();
  const dot = lower.lastIndexOf(".");
  return dot > 0 ? lower.slice(dot + 1) : "";
}

export function classifyAttachmentKind(
  filename: string,
  mimeType: string,
): AttachmentSemanticKind {
  const mime = mimeType.trim().toLowerCase();
  const ext = fileExtension(filename);

  if (
    mime.startsWith("image/") ||
    ["png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "svg", "bmp", "ico"].includes(
      ext,
    )
  ) {
    return "image";
  }

  if (mime === "application/pdf" || ext === "pdf") {
    return "pdf";
  }

  if (
    mime.includes("spreadsheet") ||
    mime.includes("excel") ||
    mime === "text/csv" ||
    ["xls", "xlsx", "csv", "ods", "numbers"].includes(ext)
  ) {
    return "spreadsheet";
  }

  if (
    mime.includes("zip") ||
    mime.includes("compressed") ||
    mime.includes("tar") ||
    mime.includes("gzip") ||
    mime.includes("7z") ||
    mime.includes("rar") ||
    ["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz"].includes(ext)
  ) {
    return "archive";
  }

  if (
    mime.startsWith("audio/") ||
    ["mp3", "wav", "m4a", "flac", "ogg", "aac", "opus"].includes(ext)
  ) {
    return "audio";
  }

  if (
    mime.startsWith("video/") ||
    ["mp4", "mov", "webm", "mkv", "avi", "m4v"].includes(ext)
  ) {
    return "video";
  }

  if (
    mime.includes("json") ||
    mime.includes("javascript") ||
    mime.includes("typescript") ||
    mime.includes("xml") ||
    mime.includes("yaml") ||
    [
      "json",
      "js",
      "jsx",
      "ts",
      "tsx",
      "py",
      "rs",
      "go",
      "java",
      "kt",
      "swift",
      "html",
      "css",
      "sh",
      "yml",
      "yaml",
      "sql",
      "md",
      "toml",
    ].includes(ext)
  ) {
    return "code";
  }

  return "document";
}

export function getAttachmentVisuals(
  kind: AttachmentSemanticKind,
  isDark: boolean,
): AttachmentVisuals {
  switch (kind) {
    case "image":
      return isDark
        ? { iconName: "image-outline", bg: "#1E3A5F", fg: "#7DD3FC" }
        : { iconName: "image-outline", bg: "#E0F2FE", fg: "#0369A1" };
    case "pdf":
      return isDark
        ? { iconName: "document-text-outline", bg: "#4C1D24", fg: "#FCA5A5" }
        : { iconName: "document-text-outline", bg: "#FEE2E2", fg: "#DC2626" };
    case "spreadsheet":
      return isDark
        ? { iconName: "grid-outline", bg: "#14432A", fg: "#86EFAC" }
        : { iconName: "grid-outline", bg: "#DCFCE7", fg: "#15803D" };
    case "archive":
      return isDark
        ? { iconName: "archive-outline", bg: "#4A3214", fg: "#FCD34D" }
        : { iconName: "archive-outline", bg: "#FEF3C7", fg: "#B45309" };
    case "audio":
      return isDark
        ? { iconName: "musical-notes-outline", bg: "#3B2366", fg: "#C4B5FD" }
        : { iconName: "musical-notes-outline", bg: "#EDE9FE", fg: "#6D28D9" };
    case "video":
      return isDark
        ? { iconName: "videocam-outline", bg: "#501B3A", fg: "#F9A8D4" }
        : { iconName: "videocam-outline", bg: "#FCE7F3", fg: "#BE185D" };
    case "code":
      return isDark
        ? { iconName: "code-slash-outline", bg: "#134E4A", fg: "#5EEAD4" }
        : { iconName: "code-slash-outline", bg: "#CCFBF1", fg: "#0F766E" };
    case "document":
      return isDark
        ? { iconName: "document-outline", bg: "#262B66", fg: "#A5B4FC" }
        : { iconName: "document-outline", bg: "#E0E7FF", fg: "#4338CA" };
  }
}
