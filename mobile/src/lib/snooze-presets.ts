import type { WeekStartsOn } from "@mailx/generated/accounts";

const MAX_SNOOZE_MS = 366 * 86_400_000;

export type SnoozePresetId =
  | "laterToday"
  | "tomorrowMorning"
  | "thisWeekend"
  | "nextMondayMorning";

export interface SnoozePreset {
  id: SnoozePresetId;
  date: Date;
}

export interface SnoozeCalendarCell {
  key: string;
  year: number;
  month: number;
  dayNumber: number;
  inMonth: boolean;
  past: boolean;
}

export function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

export function localDayKey(date: Date): string {
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

export function atLocalTime(
  base: Date,
  daysOffset: number,
  hour: number,
  minute = 0,
): Date {
  return new Date(
    base.getFullYear(),
    base.getMonth(),
    base.getDate() + daysOffset,
    hour,
    minute,
    0,
    0,
  );
}

export function validateSnoozeDate(
  date: Date,
  nowMs = Date.now(),
): "past" | "tooFar" | null {
  if (Number.isNaN(date.getTime()) || date.getTime() <= nowMs + 5_000) {
    return "past";
  }
  if (date.getTime() > nowMs + MAX_SNOOZE_MS) {
    return "tooFar";
  }
  return null;
}

/**
 * Mirrors Desktop `buildSnoozePresets`:
 * - Later today (18:00, shown before 17:00)
 * - Tomorrow morning (09:00)
 * - This weekend (Saturday 09:00 on Mon-Fri; deduplicated if tomorrow is Saturday)
 * - Next Monday morning (Monday 09:00; deduplicated if tomorrow is Monday)
 */
export function buildSnoozePresets(now = new Date()): SnoozePreset[] {
  const list: SnoozePreset[] = [];
  const seen = new Set<number>();
  const push = (id: SnoozePresetId, date: Date) => {
    const ms = date.getTime();
    if (seen.has(ms)) return;
    seen.add(ms);
    list.push({ id, date });
  };

  if (now.getHours() < 17) {
    push("laterToday", atLocalTime(now, 0, 18, 0));
  }
  push("tomorrowMorning", atLocalTime(now, 1, 9, 0));

  const day = now.getDay(); // 0 Sun .. 6 Sat
  if (day >= 1 && day <= 5) {
    const daysToSaturday = 6 - day;
    push("thisWeekend", atLocalTime(now, daysToSaturday, 9, 0));
  }

  let daysToMonday = (8 - day) % 7;
  if (daysToMonday === 0) daysToMonday = 7;
  if (daysToMonday === 1) daysToMonday = 8;
  push("nextMondayMorning", atLocalTime(now, daysToMonday, 9, 0));

  return list;
}

function weekStartDayIndex(weekStartsOn: WeekStartsOn): number {
  switch (weekStartsOn) {
    case "sunday":
      return 0;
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
    case "monday":
    default:
      return 1;
  }
}

export function buildSnoozeMonthGrid(
  year: number,
  month: number,
  weekStartsOn: WeekStartsOn = "monday",
  today = new Date(),
): { weekdayStartDate: Date; cells: SnoozeCalendarCell[] } {
  const firstOfMonth = new Date(year, month, 1, 12, 0, 0, 0);
  const startDow = weekStartDayIndex(weekStartsOn);
  const diff = (firstOfMonth.getDay() - startDow + 7) % 7;
  const gridStart = new Date(year, month, 1 - diff, 12, 0, 0, 0);
  const todayKey = localDayKey(today);

  const cells: SnoozeCalendarCell[] = [];
  for (let i = 0; i < 42; i += 1) {
    const d = new Date(
      gridStart.getFullYear(),
      gridStart.getMonth(),
      gridStart.getDate() + i,
      12,
      0,
      0,
      0,
    );
    const key = localDayKey(d);
    cells.push({
      key,
      year: d.getFullYear(),
      month: d.getMonth(),
      dayNumber: d.getDate(),
      inMonth: d.getMonth() === month,
      past: key < todayKey,
    });
  }
  return { weekdayStartDate: gridStart, cells };
}

export function combineDayAndMinutes(
  dayKey: string,
  totalMinutes: number,
): Date | null {
  const parts = dayKey.split("-").map(Number);
  if (parts.length !== 3 || parts.some((n) => Number.isNaN(n))) {
    return null;
  }
  const clamped = ((totalMinutes % 1440) + 1440) % 1440;
  const hours = Math.floor(clamped / 60);
  const minutes = clamped % 60;
  return new Date(parts[0], parts[1] - 1, parts[2], hours, minutes, 0, 0);
}

export function formatMinutesAsTime(totalMinutes: number): string {
  const clamped = ((totalMinutes % 1440) + 1440) % 1440;
  return `${pad2(Math.floor(clamped / 60))}:${pad2(clamped % 60)}`;
}
