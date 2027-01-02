import { describe, expect, test } from "bun:test";

import {
  isMobileSettingsSection,
  offlineExceedsSync,
  parseProxyPort,
  parseTrustedImageInput,
  UNDO_SECONDS_OPTIONS,
} from "./settings-helpers";

describe("settings-helpers", () => {
  test("isMobileSettingsSection validates known sections only", () => {
    expect(isMobileSettingsSection("general")).toBe(true);
    expect(isMobileSettingsSection("network")).toBe(true);
    expect(isMobileSettingsSection("appearance")).toBe(true);
    expect(isMobileSettingsSection("syncBackup")).toBe(true);
    expect(isMobileSettingsSection("receiving")).toBe(true);
    expect(isMobileSettingsSection("compose")).toBe(true);
    expect(isMobileSettingsSection("enhancements")).toBe(true);
    expect(isMobileSettingsSection("security")).toBe(true);
    expect(isMobileSettingsSection("about")).toBe(true);
    expect(isMobileSettingsSection("mcp")).toBe(false);
    expect(isMobileSettingsSection("shortcuts")).toBe(false);
    expect(isMobileSettingsSection("")).toBe(false);
    expect(isMobileSettingsSection(undefined)).toBe(false);
  });

  test("parseTrustedImageInput normalizes senders and domains and rejects invalid values", () => {
    expect(parseTrustedImageInput(" Alice@Example.COM ")).toEqual({
      kind: "sender",
      value: "alice@example.com",
    });
    expect(parseTrustedImageInput("@News.Example.org")).toEqual({
      kind: "domain",
      value: "news.example.org",
    });
    expect(parseTrustedImageInput("example.com")).toEqual({
      kind: "domain",
      value: "example.com",
    });
    expect(parseTrustedImageInput("")).toBeNull();
    expect(parseTrustedImageInput("localhost")).toBeNull();
    expect(parseTrustedImageInput("192.168.1.1")).toBeNull();
    expect(parseTrustedImageInput("https://example.com")).toBeNull();
    expect(parseTrustedImageInput("example.com:8080")).toBeNull();
    expect(parseTrustedImageInput("bad user@example.com")).toBeNull();
    expect(parseTrustedImageInput("@")).toBeNull();
  });

  test("offlineExceedsSync detects when offline window exceeds sync depth", () => {
    expect(offlineExceedsSync("off", "days30")).toBe(false);
    expect(offlineExceedsSync("days7", "days30")).toBe(false);
    expect(offlineExceedsSync("days30", "days30")).toBe(false);
    expect(offlineExceedsSync("days90", "days30")).toBe(true);
    expect(offlineExceedsSync("all", "year1")).toBe(true);
    expect(offlineExceedsSync("all", "all")).toBe(false);
  });

  test("parseProxyPort enforces valid TCP port bounds", () => {
    expect(parseProxyPort("1080")).toBe(1080);
    expect(parseProxyPort(" 1 ")).toBe(1);
    expect(parseProxyPort("65535")).toBe(65535);
    expect(parseProxyPort("0")).toBeNull();
    expect(parseProxyPort("65536")).toBeNull();
    expect(parseProxyPort("abc")).toBeNull();
    expect(parseProxyPort("80.5")).toBeNull();
  });

  test("UNDO_SECONDS_OPTIONS includes 60 seconds in ascending order", () => {
    expect(UNDO_SECONDS_OPTIONS).toEqual([0, 5, 10, 20, 30, 60]);
  });
});
