import type { OfflineWindow, SyncWindow } from "@mailx/generated/accounts";

export const UNDO_SECONDS_OPTIONS = [0, 5, 10, 20, 30, 60] as const;

export const MOBILE_SETTINGS_SECTIONS = [
  "general",
  "network",
  "appearance",
  "syncBackup",
  "receiving",
  "compose",
  "enhancements",
  "security",
  "about",
] as const;

export type MobileSettingsSection = (typeof MOBILE_SETTINGS_SECTIONS)[number];

export function isMobileSettingsSection(
  value: string | undefined,
): value is MobileSettingsSection {
  if (!value) return false;
  return (MOBILE_SETTINGS_SECTIONS as readonly string[]).includes(value);
}

const MAX_ADDRESS_CHARS = 320;
const MAX_DOMAIN_CHARS = 253;
const DOMAIN_LABEL_RE = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;
const IPV4_RE = /^\d{1,3}(?:\.\d{1,3}){3}$/;

export type TrustedImageInput =
  | { kind: "sender"; value: string }
  | { kind: "domain"; value: string };

function hasControlOrSpace(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i);
    if (code <= 0x20 || code === 0x7f) return true;
  }
  return false;
}

/**
 * Validates and normalizes a sender domain (optional leading `@` is stripped).
 * Rejects IP literals, URLs, ports, bare TLDs without a dot, and malformed labels.
 */
export function normalizeTrustedImageDomain(
  raw: string | null | undefined,
): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  const candidate = trimmed.startsWith("@") ? trimmed.slice(1) : trimmed;
  if (
    !candidate ||
    candidate.length > MAX_DOMAIN_CHARS ||
    candidate.startsWith(".") ||
    candidate.endsWith(".") ||
    candidate.includes("..") ||
    hasControlOrSpace(candidate) ||
    /[@/\\:[\]?#]/.test(candidate)
  ) {
    return null;
  }
  let hostname: string;
  try {
    const parsed = new URL(`https://${candidate}`);
    hostname = parsed.hostname.toLowerCase();
  } catch {
    return null;
  }
  if (
    !hostname ||
    hostname.length > MAX_DOMAIN_CHARS ||
    !hostname.includes(".") ||
    hostname.startsWith(".") ||
    hostname.endsWith(".") ||
    hostname.startsWith("[") ||
    IPV4_RE.test(hostname)
  ) {
    return null;
  }
  const labels = hostname.split(".");
  if (!labels.every((label) => DOMAIN_LABEL_RE.test(label))) return null;
  return hostname;
}

export function parseSenderTrustTargets(
  senderAddress: string | null | undefined,
): { address: string; domain: string } | null {
  if (typeof senderAddress !== "string") return null;
  const address = senderAddress.trim().toLowerCase();
  if (!address || address.length > MAX_ADDRESS_CHARS || hasControlOrSpace(address)) {
    return null;
  }
  const at = address.indexOf("@");
  if (at <= 0 || at !== address.lastIndexOf("@")) return null;
  const local = address.slice(0, at);
  const rawDomain = address.slice(at + 1);
  if (!local || !rawDomain) return null;
  const domain = normalizeTrustedImageDomain(rawDomain);
  if (!domain) return null;
  return { address: `${local}@${domain}`, domain };
}

/**
 * Parses manual input from Settings -> Privacy & Security.
 * Accepts either an exact email address (`alice@example.com`) or a domain (`@example.com` / `example.com`).
 */
export function parseTrustedImageInput(raw: string): TrustedImageInput | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("@") || !trimmed.includes("@")) {
    const domain = normalizeTrustedImageDomain(trimmed);
    return domain ? { kind: "domain", value: domain } : null;
  }
  const targets = parseSenderTrustTargets(trimmed);
  return targets ? { kind: "sender", value: targets.address } : null;
}

const OFFLINE_RANK: Record<OfflineWindow, number> = {
  off: 0,
  days7: 1,
  days30: 2,
  days90: 3,
  year1: 4,
  all: 5,
};

const SYNC_RANK: Record<SyncWindow, number> = {
  days30: 2,
  days90: 3,
  year1: 4,
  all: 5,
};

export function offlineExceedsSync(
  offline: OfflineWindow,
  sync: SyncWindow,
): boolean {
  if (offline === "off") return false;
  return OFFLINE_RANK[offline] > SYNC_RANK[sync];
}

export function parseProxyPort(raw: string): number | null {
  const trimmed = raw.trim();
  if (!/^\d+$/.test(trimmed)) return null;
  const num = Number(trimmed);
  if (!Number.isInteger(num) || num < 1 || num > 65535) return null;
  return num;
}
