import { describe, expect, test } from "bun:test";

import {
  ANDROID_BODY_ORIGIN_PREFIX,
  bodyOriginPrefixForPlatform,
} from "@/lib/body-origin";

describe("mobile body origin selection", () => {
  test("returns Android WebViewAssetLoader prefix on android", () => {
    expect(bodyOriginPrefixForPlatform("android")).toBe(
      ANDROID_BODY_ORIGIN_PREFIX,
    );
    expect(ANDROID_BODY_ORIGIN_PREFIX).toBe(
      "https://appassets.androidplatform.net/mailx-body",
    );
  });

  test("falls back to default custom scheme on iOS and other platforms", () => {
    expect(bodyOriginPrefixForPlatform("ios")).toBeUndefined();
    expect(bodyOriginPrefixForPlatform("web")).toBeUndefined();
  });
});
