import type { EmailSummary, WeekStartsOn } from "@mailx/generated/accounts";

export type DateGroupKey =
  | "today"
  | "yesterday"
  | "thisWeek"
  | "lastWeek"
  | "earlier";

export type MailListRowItem =
  | { kind: "header"; id: string; group: DateGroupKey }
  | { kind: "email"; id: string; email: EmailSummary; group: DateGroupKey };

function weekStartDayIndex(weekStartsOn: WeekStartsOn): number {
  switch (weekStartsOn) {
    case "sunday":
      return 0;
    case "monday":
      return 1;
    case "tuesday":
      return 2;
    case "wednesday":
      return 3;
    case "thursday":
      return 4;
    case "friday":
      return 5;
    case "saturday":
      return 6;
    default:
      return 1;
  }
}

function startOfLocalDay(date: Date): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

function isSameLocalDay(a: Date, b: Date): boolean {
  return (
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate()
  );
}

export function effectiveInboxTime(
  receivedAt: string,
  snoozeAwakenedAt?: string | null,
): string {
  return snoozeAwakenedAt || receivedAt;
}

export function classifyDateGroup(
  isoDate: string | null | undefined,
  now: Date,
  weekStartsOn: WeekStartsOn = "monday",
): DateGroupKey {
  if (!isoDate) return "earlier";
  const parsed = new Date(isoDate);
  if (Number.isNaN(parsed.getTime())) return "earlier";

  const todayStart = startOfLocalDay(now);
  const targetDay = startOfLocalDay(parsed);
  const diffDays = Math.round(
    (todayStart.getTime() - targetDay.getTime()) / (24 * 60 * 60 * 1000),
  );

  if (diffDays <= 0) return "today";
  if (diffDays === 1) return "yesterday";

  const startIdx = weekStartDayIndex(weekStartsOn);
  const offsetFromWeekStart = (todayStart.getDay() - startIdx + 7) % 7;
  const thisWeekStart = new Date(todayStart);
  thisWeekStart.setDate(todayStart.getDate() - offsetFromWeekStart);

  if (targetDay >= thisWeekStart) return "thisWeek";

  const lastWeekStart = new Date(thisWeekStart);
  lastWeekStart.setDate(thisWeekStart.getDate() - 7);
  if (targetDay >= lastWeekStart) return "lastWeek";

  return "earlier";
}

export function buildGroupedMailRows(
  emails: EmailSummary[],
  groupByDate: boolean,
  weekStartsOn: WeekStartsOn = "monday",
  now: Date = new Date(),
): MailListRowItem[] {
  if (!groupByDate) {
    return emails.map((email) => ({
      kind: "email",
      id: email.id,
      email,
      group: classifyDateGroup(
        effectiveInboxTime(email.receivedAt, email.snoozeAwakenedAt),
        now,
        weekStartsOn,
      ),
    }));
  }

  const rows: MailListRowItem[] = [];
  let currentGroup: DateGroupKey | null = null;
  const headerCounts = new Map<DateGroupKey, number>();
  for (const email of emails) {
    const group = classifyDateGroup(
      effectiveInboxTime(email.receivedAt, email.snoozeAwakenedAt),
      now,
      weekStartsOn,
    );
    if (group !== currentGroup) {
      currentGroup = group;
      const seen = headerCounts.get(group) ?? 0;
      headerCounts.set(group, seen + 1);
      rows.push({
        kind: "header",
        id: seen === 0 ? `header:${group}` : `header:${group}:${seen}`,
        group,
      });
    }
    rows.push({ kind: "email", id: email.id, email, group });
  }
  return rows;
}

export interface RelativeTimeLabels {
  justNow: string;
  minutesAgo: (count: number) => string;
  yesterday: string;
}

/**
 * Formats list timestamps matching Desktop MailX:
 * - Within the last hour (allowing up to 2 min forward skew): "刚刚" / "N 分钟前"
 * - Grouped mode: `today` & `yesterday` -> `HH:mm`, older -> short numeric date
 * - Ungrouped mode: today -> `HH:mm`, yesterday -> "昨天", <7d -> weekday, else short date
 */
export function formatMobileMailTime(opts: {
  isoDate: string | null | undefined;
  group: DateGroupKey;
  groupByDate: boolean;
  locale: string;
  now?: Date;
  labels: RelativeTimeLabels;
}): string {
  const { isoDate, group, groupByDate, locale, labels } = opts;
  if (!isoDate) return "";
  const date = new Date(isoDate);
  if (Number.isNaN(date.getTime())) return "";

  const now = opts.now ?? new Date();
  const elapsed = now.getTime() - date.getTime();
  if (elapsed >= -120_000 && elapsed < 60_000) {
    return labels.justNow;
  }
  if (elapsed >= 60_000 && elapsed < 3_600_000) {
    return labels.minutesAgo(Math.floor(elapsed / 60_000));
  }

  const tag = locale.startsWith("zh") ? "zh-CN" : "en-US";
  const formatClock = () =>
    date.toLocaleTimeString(tag, {
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });

  if (groupByDate) {
    if (group === "today" || group === "yesterday") {
      return formatClock();
    }
    return date.toLocaleDateString(tag, {
      month: "numeric",
      day: "numeric",
      year: date.getFullYear() === now.getFullYear() ? undefined : "numeric",
    });
  }

  if (isSameLocalDay(date, now)) {
    return formatClock();
  }
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (isSameLocalDay(date, yesterday)) {
    return labels.yesterday;
  }
  const days = (now.getTime() - date.getTime()) / 86_400_000;
  if (days >= 0 && days < 7) {
    return date.toLocaleDateString(tag, { weekday: "short" });
  }
  return date.toLocaleDateString(tag, {
    month: "numeric",
    day: "numeric",
    year: date.getFullYear() === now.getFullYear() ? undefined : "numeric",
  });
}

export function formatScheduledWakeTime(
  isoDate: string | null | undefined,
  locale: string,
  now: Date = new Date(),
  labels?: {
    todayAt: (time: string) => string;
    tomorrowAt: (time: string) => string;
  },
): string {
  if (!isoDate) return "";
  const date = new Date(isoDate);
  if (Number.isNaN(date.getTime())) return "";

  const tag = locale.startsWith("zh") ? "zh-CN" : "en-US";
  const time = date.toLocaleTimeString(tag, {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });

  if (isSameLocalDay(date, now)) {
    return labels ? labels.todayAt(time) : time;
  }
  const tomorrow = new Date(now);
  tomorrow.setDate(now.getDate() + 1);
  if (isSameLocalDay(date, tomorrow) && labels) {
    return labels.tomorrowAt(time);
  }
  const day = date.toLocaleDateString(tag, {
    month: "numeric",
    day: "numeric",
    year: date.getFullYear() === now.getFullYear() ? undefined : "numeric",
  });
  return `${day} ${time}`;
}

export function formatEmailListTime(
  isoDate: string | null | undefined,
  group: DateGroupKey,
  locale: string,
): string {
  if (!isoDate) return "";
  const date = new Date(isoDate);
  if (Number.isNaN(date.getTime())) return "";

  const tag = locale.startsWith("zh") ? "zh-CN" : "en-US";
  if (group === "today" || group === "yesterday") {
    return date.toLocaleTimeString(tag, {
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  }
  const now = new Date();
  if (date.getFullYear() === now.getFullYear()) {
    return date.toLocaleDateString(tag, { month: "short", day: "numeric" });
  }
  return date.toLocaleDateString(tag, {
    year: "numeric",
    month: "numeric",
    day: "numeric",
  });
}

export function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
