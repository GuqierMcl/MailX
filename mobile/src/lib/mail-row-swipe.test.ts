import { describe, expect, test } from "bun:test";

import {
  computeMailRowSwipeTranslation,
  MAIL_ROW_SWIPE_ACTIVE_X,
  MAIL_ROW_SWIPE_COMMIT_OFFSET,
  MAIL_ROW_SWIPE_COMMIT_VELOCITY,
  MAIL_ROW_SWIPE_FAIL_Y,
  MAIL_ROW_SWIPE_HYSTERESIS_OFFSET,
  MAIL_ROW_SWIPE_MAX_VISUAL_OFFSET,
  MAIL_ROW_SWIPE_VELOCITY_MIN_OFFSET,
  nextMailRowSwipeArmedDirection,
  resolveCommittedMailRowSwipeDirection,
} from "./mail-row-swipe";

describe("mail-row-swipe", () => {
  test("locks horizontal activation strictly tighter on Y than X so vertical scrolls fail immediately", () => {
    expect(MAIL_ROW_SWIPE_FAIL_Y < MAIL_ROW_SWIPE_ACTIVE_X).toBe(true);
    // tan(angle) = failY / activeX must stay under 0.5 (~26.5 deg from horizontal)
    expect(MAIL_ROW_SWIPE_FAIL_Y / MAIL_ROW_SWIPE_ACTIVE_X < 0.5).toBe(true);
  });

  test("computeMailRowSwipeTranslation starts smoothly at zero, clamps disabled sides, and rubber-bands overshoot", () => {
    expect(computeMailRowSwipeTranslation(0, true, true)).toBe(0);
    expect(computeMailRowSwipeTranslation(Number.NaN, true, true)).toBe(0);
    expect(computeMailRowSwipeTranslation(40, true, false)).toBe(0);
    expect(computeMailRowSwipeTranslation(-40, false, true)).toBe(0);

    const midRight = computeMailRowSwipeTranslation(50, true, true);
    expect(midRight).toBe(36);

    const midLeft = computeMailRowSwipeTranslation(-50, true, true);
    expect(midLeft).toBe(-36);

    const overshoot = computeMailRowSwipeTranslation(200, true, true);
    expect(overshoot > MAIL_ROW_SWIPE_COMMIT_OFFSET).toBe(true);
    expect(overshoot < 200 * 0.72).toBe(true);

    const capped = computeMailRowSwipeTranslation(2000, true, true);
    expect(capped).toBe(MAIL_ROW_SWIPE_MAX_VISUAL_OFFSET);
    expect(computeMailRowSwipeTranslation(-2000, true, true)).toBe(
      -MAIL_ROW_SWIPE_MAX_VISUAL_OFFSET,
    );
  });

  test("nextMailRowSwipeArmedDirection applies directional hysteresis and disarms across zero", () => {
    expect(
      nextMailRowSwipeArmedDirection(MAIL_ROW_SWIPE_COMMIT_OFFSET - 1, 0),
    ).toBe(0);
    expect(
      nextMailRowSwipeArmedDirection(MAIL_ROW_SWIPE_COMMIT_OFFSET, 0),
    ).toBe(1);
    expect(
      nextMailRowSwipeArmedDirection(-MAIL_ROW_SWIPE_COMMIT_OFFSET, 0),
    ).toBe(-1);
    // Stays armed inside the hysteresis band on the same side
    expect(
      nextMailRowSwipeArmedDirection(MAIL_ROW_SWIPE_HYSTERESIS_OFFSET, 1),
    ).toBe(1);
    expect(
      nextMailRowSwipeArmedDirection(-MAIL_ROW_SWIPE_HYSTERESIS_OFFSET, -1),
    ).toBe(-1);
    // Disarms once pulled back below hysteresis
    expect(
      nextMailRowSwipeArmedDirection(MAIL_ROW_SWIPE_HYSTERESIS_OFFSET - 1, 1),
    ).toBe(0);
    expect(
      nextMailRowSwipeArmedDirection(-(MAIL_ROW_SWIPE_HYSTERESIS_OFFSET - 1), -1),
    ).toBe(0);
    // Jumping directly across zero into the opposite hysteresis band does not stay armed
    expect(
      nextMailRowSwipeArmedDirection(-MAIL_ROW_SWIPE_HYSTERESIS_OFFSET - 2, 1),
    ).toBe(0);
    expect(
      nextMailRowSwipeArmedDirection(MAIL_ROW_SWIPE_HYSTERESIS_OFFSET + 2, -1),
    ).toBe(0);
  });

  test("resolveCommittedMailRowSwipeDirection handles slow drag, outward flick, inward cancel, and disabled sides", () => {
    // Below commit threshold with low velocity -> no commit
    expect(
      resolveCommittedMailRowSwipeDirection(
        MAIL_ROW_SWIPE_COMMIT_OFFSET - 10,
        120,
        true,
        true,
      ),
    ).toBeNull();

    // Past commit threshold -> commits even at 0 velocity
    expect(
      resolveCommittedMailRowSwipeDirection(
        MAIL_ROW_SWIPE_COMMIT_OFFSET,
        0,
        true,
        true,
      ),
    ).toBe("right");
    expect(
      resolveCommittedMailRowSwipeDirection(
        -MAIL_ROW_SWIPE_COMMIT_OFFSET,
        0,
        true,
        true,
      ),
    ).toBe("left");

    // Fast outward flick commits above velocity min offset
    expect(
      resolveCommittedMailRowSwipeDirection(
        MAIL_ROW_SWIPE_VELOCITY_MIN_OFFSET,
        MAIL_ROW_SWIPE_COMMIT_VELOCITY,
        true,
        true,
      ),
    ).toBe("right");
    expect(
      resolveCommittedMailRowSwipeDirection(
        -MAIL_ROW_SWIPE_VELOCITY_MIN_OFFSET,
        -MAIL_ROW_SWIPE_COMMIT_VELOCITY,
        true,
        true,
      ),
    ).toBe("left");

    // Flicking back toward center cancels commit even beyond threshold
    expect(
      resolveCommittedMailRowSwipeDirection(
        MAIL_ROW_SWIPE_COMMIT_OFFSET + 12,
        -400,
        true,
        true,
      ),
    ).toBeNull();
    expect(
      resolveCommittedMailRowSwipeDirection(
        -(MAIL_ROW_SWIPE_COMMIT_OFFSET + 12),
        400,
        true,
        true,
      ),
    ).toBeNull();

    // Disabled side never commits
    expect(
      resolveCommittedMailRowSwipeDirection(
        MAIL_ROW_SWIPE_COMMIT_OFFSET + 20,
        0,
        true,
        false,
      ),
    ).toBeNull();
    expect(
      resolveCommittedMailRowSwipeDirection(
        -(MAIL_ROW_SWIPE_COMMIT_OFFSET + 20),
        0,
        false,
        true,
      ),
    ).toBeNull();
  });
});
