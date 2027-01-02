import { atLocalTime } from "@/lib/snooze-presets";

const MAX_SCHEDULE_MS = 366 * 86_400_000;
export const MAX_UNDO_COUNTDOWN_TOAST_MS = 65000;

export function computeUndoCountdownToastDurationMs(
  remainingMs: number,
): number {
  return Math.min(remainingMs + 4000, MAX_UNDO_COUNTDOWN_TOAST_MS);
}

export type ScheduleSendPresetId =
  | "laterToday"
  | "tomorrowMorning"
  | "tomorrowAfternoon"
  | "nextMondayMorning";

export interface ScheduleSendPreset {
  id: ScheduleSendPresetId;
  date: Date;
}

export type QueuedOutboxSendMode =
  | { mode: "scheduled"; scheduledAt: string }
  | {
      mode: "undoCountdown";
      sendAtMs: number;
      remainingMs: number;
      initialSeconds: number;
    }
  | { mode: "immediate" };

/**
 * Mirrors Desktop `validateScheduleDate` and core `validate_scheduled_at`.
 */
export function validateScheduleSendDate(
  date: Date,
  nowMs = Date.now(),
): "past" | "tooFar" | null {
  if (Number.isNaN(date.getTime()) || date.getTime() <= nowMs + 5_000) {
    return "past";
  }
  if (date.getTime() > nowMs + MAX_SCHEDULE_MS) {
    return "tooFar";
  }
  return null;
}

/**
 * Mirrors Desktop `buildSchedulePresets`:
 * - Later today (18:00, shown before 17:00)
 * - Tomorrow morning (09:00)
 * - Tomorrow afternoon (14:00)
 * - Next Monday morning (09:00; if tomorrow is already Monday, advances to the following Monday)
 */
export function buildScheduleSendPresets(
  now = new Date(),
): ScheduleSendPreset[] {
  const list: ScheduleSendPreset[] = [];
  if (now.getHours() < 17) {
    list.push({ id: "laterToday", date: atLocalTime(now, 0, 18, 0) });
  }
  list.push({ id: "tomorrowMorning", date: atLocalTime(now, 1, 9, 0) });
  list.push({ id: "tomorrowAfternoon", date: atLocalTime(now, 1, 14, 0) });

  const day = now.getDay(); // 0 Sun .. 6 Sat
  let daysToMonday = (8 - day) % 7;
  if (daysToMonday === 0) daysToMonday = 7;
  if (daysToMonday === 1) daysToMonday = 8;
  list.push({
    id: "nextMondayMorning",
    date: atLocalTime(now, daysToMonday, 9, 0),
  });
  return list;
}

/**
 * Classifies a newly queued OutboxItem into scheduled send, live undo countdown,
 * or immediate send feedback.
 */
export function classifyQueuedOutboxSend(
  item: {
    notBefore: string;
    scheduledAt: string | null;
    firstQueuedAt: string;
  },
  nowMs = Date.now(),
): QueuedOutboxSendMode {
  if (item.scheduledAt !== null) {
    return { mode: "scheduled", scheduledAt: item.scheduledAt };
  }
  const sendAtMs = Date.parse(item.notBefore);
  const queuedAtMs = Date.parse(item.firstQueuedAt);
  const hasUndoDelay =
    Number.isNaN(queuedAtMs) || sendAtMs - queuedAtMs >= 1_000;
  const remainingMs = sendAtMs - nowMs;
  if (Number.isFinite(sendAtMs) && hasUndoDelay && remainingMs >= 800) {
    return {
      mode: "undoCountdown",
      sendAtMs,
      remainingMs,
      initialSeconds: Math.max(1, Math.ceil(remainingMs / 1000)),
    };
  }
  return { mode: "immediate" };
}
