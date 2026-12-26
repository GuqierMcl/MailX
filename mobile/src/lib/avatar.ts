import type { AvatarImage, AvatarKind } from "@mailx/generated/accounts";

import {
  DARK_ATTACHMENT_PALETTE,
  DARK_AVATAR_PALETTE,
  LIGHT_ATTACHMENT_PALETTE,
  LIGHT_AVATAR_PALETTE,
  type TintedColorPair,
} from "@/theme/tokens";

export type TintedAvatarColors = TintedColorPair;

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
 * Normalizes a sender/recipient email address for avatar lookup.
 * Returns `null` for blank or malformed strings so unnecessary RPC calls are skipped.
 */
export function normalizeAvatarLookupAddress(
  address: string | null | undefined,
): string | null {
  if (!address) return null;
  const trimmed = address.trim().toLowerCase();
  if (!trimmed || trimmed.length > 254 || /\s/.test(trimmed)) {
    return null;
  }
  const atIndex = trimmed.indexOf("@");
  if (atIndex <= 0 || atIndex !== trimmed.lastIndexOf("@")) {
    return null;
  }
  const domain = trimmed.slice(atIndex + 1);
  if (!domain || !domain.includes(".") || domain.startsWith(".") || domain.endsWith(".")) {
    return null;
  }
  return trimmed;
}

export interface ResolvedAvatarUri {
  uri: string;
  kind: AvatarKind;
}

/** Builds a validated `data:` URI from an `AvatarImage` returned by `avatars_get`. */
export function buildAvatarDataUri(
  avatar: AvatarImage | null | undefined,
): ResolvedAvatarUri | null {
  if (!avatar) return null;
  const mimeType = avatar.mimeType?.trim();
  const data = avatar.data?.trim();
  if (!mimeType || !data) return null;
  return {
    uri: `data:${mimeType};base64,${data}`,
    kind: avatar.kind,
  };
}

export type SenderAvatarDisplay =
  | { mode: "selected" }
  | { mode: "image"; uri: string; kind: AvatarKind }
  | { mode: "fallback"; initial: string; colors: TintedColorPair };

/**
 * Reading-first display resolver for sender avatars:
 * falls back cleanly to a deterministic tinted initial whenever avatars are
 * disabled, absent, failed to fetch, or failed to decode (`failedUri`).
 */
export function resolveSenderAvatarDisplay(args: {
  enabled: boolean;
  selected?: boolean;
  avatar: AvatarImage | null | undefined;
  failedUri?: string | null;
  label: string;
  seed: string;
  isDark: boolean;
}): SenderAvatarDisplay {
  if (args.selected) {
    return { mode: "selected" };
  }
  if (args.enabled) {
    const built = buildAvatarDataUri(args.avatar);
    if (built && built.uri !== args.failedUri) {
      return { mode: "image", uri: built.uri, kind: built.kind };
    }
  }
  return {
    mode: "fallback",
    initial: getAvatarInitial(args.label),
    colors: getTintedAvatarColors(args.seed, args.isDark),
  };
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

const ATTACHMENT_ICONS: Readonly<
  Record<AttachmentSemanticKind, AttachmentIconName>
> = {
  image: "image-outline",
  pdf: "document-text-outline",
  spreadsheet: "grid-outline",
  archive: "archive-outline",
  audio: "musical-notes-outline",
  video: "videocam-outline",
  code: "code-slash-outline",
  document: "document-outline",
};

export function getAttachmentVisuals(
  kind: AttachmentSemanticKind,
  isDark: boolean,
): AttachmentVisuals {
  const colors = isDark
    ? DARK_ATTACHMENT_PALETTE[kind]
    : LIGHT_ATTACHMENT_PALETTE[kind];
  return {
    iconName: ATTACHMENT_ICONS[kind],
    bg: colors.bg,
    fg: colors.fg,
  };
}
