import { describe, expect, test } from "bun:test";

import {
  buildScheduleSendPresets,
  classifyQueuedOutboxSend,
  computeUndoCountdownToastDurationMs,
  validateScheduleSendDate,
} from "@/lib/schedule-send-presets";
import { localDayKey } from "@/lib/snooze-presets";

describe("schedule-send-presets", () => {
  test("buildScheduleSendPresets includes laterToday before 17:00 and skips it after 17:00", () => {
    // Wednesday 2026-12-23 10:00
    const wedMorning = new Date(2026, 11, 23, 10, 0, 0, 0);
    const presets = buildScheduleSendPresets(wedMorning);
    expect(presets.map((p) => p.id)).toEqual([
      "laterToday",
      "tomorrowMorning",
      "tomorrowAfternoon",
      "nextMondayMorning",
    ]);
    expect(presets[0]?.date.getHours()).toBe(18);
    expect(localDayKey(presets[1]!.date)).toBe("2026-12-24");
    expect(presets[1]?.date.getHours()).toBe(9);
    expect(presets[2]?.date.getHours()).toBe(14);
    expect(localDayKey(presets[3]!.date)).toBe("2026-12-28");

    // Wednesday 18:00: after 17:00 omits laterToday
    const wedEvening = new Date(2026, 11, 23, 18, 0, 0, 0);
    expect(buildScheduleSendPresets(wedEvening).map((p) => p.id)).toEqual([
      "tomorrowMorning",
      "tomorrowAfternoon",
      "nextMondayMorning",
    ]);
  });

  test("buildScheduleSendPresets advances nextMondayMorning by 8 days on Sunday so it never collides with tomorrowMorning", () => {
    // Sunday 2026-12-27 11:00 -> tomorrow is Monday 2026-12-28; nextMondayMorning should be 2027-01-04
    const sun = new Date(2026, 11, 27, 11, 0, 0, 0);
    const presets = buildScheduleSendPresets(sun);
    const tomorrow = presets.find((p) => p.id === "tomorrowMorning");
    const nextMon = presets.find((p) => p.id === "nextMondayMorning");
    expect(tomorrow ? localDayKey(tomorrow.date) : null).toBe("2026-12-28");
    expect(nextMon ? localDayKey(nextMon.date) : null).toBe("2027-01-04");
  });

  test("validateScheduleSendDate enforces 5s lead time and 366d upper bound", () => {
    const nowMs = new Date(2026, 11, 27, 12, 0, 0, 0).getTime();
    expect(validateScheduleSendDate(new Date(nowMs + 3_000), nowMs)).toBe("past");
    expect(validateScheduleSendDate(new Date(nowMs + 10_000), nowMs)).toBeNull();
    expect(
      validateScheduleSendDate(new Date(nowMs + 367 * 86_400_000), nowMs),
    ).toBe("tooFar");
  });

  test("classifyQueuedOutboxSend distinguishes scheduled, undoCountdown, and immediate sends", () => {
    const baseMs = Date.parse("2026-12-27T10:00:00.000Z");

    const scheduled = classifyQueuedOutboxSend(
      {
        firstQueuedAt: "2026-12-27T10:00:00.000Z",
        notBefore: "2026-12-28T01:00:00.000Z",
        scheduledAt: "2026-12-28T01:00:00.000Z",
      },
      baseMs,
    );
    expect(scheduled).toEqual({
      mode: "scheduled",
      scheduledAt: "2026-12-28T01:00:00.000Z",
    });

    const undo = classifyQueuedOutboxSend(
      {
        firstQueuedAt: "2026-12-27T10:00:00.000Z",
        notBefore: "2026-12-27T10:00:10.000Z",
        scheduledAt: null,
      },
      baseMs + 1_200,
    );
    expect(undo.mode).toBe("undoCountdown");
    if (undo.mode === "undoCountdown") {
      expect(undo.initialSeconds).toBe(9);
      expect(undo.sendAtMs).toBe(baseMs + 10_000);
    }

    const immediate = classifyQueuedOutboxSend(
      {
        firstQueuedAt: "2026-12-27T10:00:00.000Z",
        notBefore: "2026-12-27T10:00:00.000Z",
        scheduledAt: null,
      },
      baseMs,
    );
    expect(immediate).toEqual({ mode: "immediate" });

    const sixtySeconds = classifyQueuedOutboxSend(
      {
        firstQueuedAt: "2026-12-27T10:00:00.000Z",
        notBefore: "2026-12-27T10:01:00.000Z",
        scheduledAt: null,
      },
      baseMs,
    );
    expect(sixtySeconds).toEqual({
      mode: "undoCountdown",
      sendAtMs: baseMs + 60_000,
      remainingMs: 60_000,
      initialSeconds: 60,
    });
  });

  test("computeUndoCountdownToastDurationMs covers a 60s countdown and caps at 65s", () => {
    expect(computeUndoCountdownToastDurationMs(30_000)).toBe(34_000);
    expect(computeUndoCountdownToastDurationMs(60_000)).toBe(64_000);
    expect(computeUndoCountdownToastDurationMs(61_000)).toBe(65_000);
    expect(computeUndoCountdownToastDurationMs(90_000)).toBe(65_000);
  });
});
