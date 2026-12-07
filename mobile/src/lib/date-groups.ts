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
      group: classifyDateGroup(email.receivedAt, now, weekStartsOn),
    }));
  }

  const rows: MailListRowItem[] = [];
  let currentGroup: DateGroupKey | null = null;
  for (const email of emails) {
    const group = classifyDateGroup(email.receivedAt, now, weekStartsOn);
    if (group !== currentGroup) {
      currentGroup = group;
      rows.push({ kind: "header", id: `header:${group}`, group });
    }
    rows.push({ kind: "email", id: email.id, email, group });
  }
  return rows;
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
