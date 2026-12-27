import { describe, expect, test } from "bun:test";

import {
  buildSnoozeMonthGrid,
  buildSnoozePresets,
  combineDayAndMinutes,
  formatMinutesAsTime,
  localDayKey,
  validateSnoozeDate,
} from "@/lib/snooze-presets";

describe("snooze-presets", () => {
  test("buildSnoozePresets includes laterToday before 17:00 and deduplicates weekend on Friday", () => {
    // Wednesday 2026-12-23 10:00
    const wed = new Date(2026, 11, 23, 10, 0, 0, 0);
    const wedPresets = buildSnoozePresets(wed);
    expect(wedPresets.map((p) => p.id)).toEqual([
      "laterToday",
      "tomorrowMorning",
      "thisWeekend",
      "nextMondayMorning",
    ]);

    // Friday 2026-12-25 18:00: after 17:00 (no laterToday) and tomorrow IS Saturday (dedupes thisWeekend)
    const friEvening = new Date(2026, 11, 25, 18, 0, 0, 0);
    const friPresets = buildSnoozePresets(friEvening);
    expect(friPresets.map((p) => p.id)).toEqual([
      "tomorrowMorning",
      "nextMondayMorning",
    ]);
  });

  test("validateSnoozeDate rejects past/near-now and dates > 366 days ahead", () => {
    const nowMs = new Date(2026, 11, 26, 12, 0, 0, 0).getTime();
    expect(validateSnoozeDate(new Date(nowMs + 2_000), nowMs)).toBe("past");
    expect(validateSnoozeDate(new Date(nowMs + 60_000), nowMs)).toBeNull();
    expect(
      validateSnoozeDate(new Date(nowMs + 367 * 86_400_000), nowMs),
    ).toBe("tooFar");
  });

  test("buildSnoozeMonthGrid produces 42 cells honoring weekStartsOn and past markers", () => {
    const today = new Date(2026, 11, 26, 10, 0, 0, 0);
    const { cells } = buildSnoozeMonthGrid(2026, 11, "monday", today);
    expect(cells.length).toBe(42);
    const dec25 = cells.find((c) => c.key === "2026-12-25");
    const dec26 = cells.find((c) => c.key === "2026-12-26");
    expect(dec25?.past).toBe(true);
    expect(dec26?.past).toBe(false);
    expect(dec26?.inMonth).toBe(true);
  });

  test("combineDayAndMinutes and formatMinutesAsTime wrap cleanly", () => {
    const d = combineDayAndMinutes("2026-12-27", 9 * 60 + 30);
    expect(d ? localDayKey(d) : null).toBe("2026-12-27");
    expect(d?.getHours()).toBe(9);
    expect(d?.getMinutes()).toBe(30);
    expect(formatMinutesAsTime(14 * 60 + 15)).toBe("14:15");
    expect(formatMinutesAsTime(-15)).toBe("23:45");
    expect(combineDayAndMinutes("bad", 60)).toBeNull();
  });
});
