import { describe, expect, test } from "bun:test";

import type { AvatarImage } from "@mailx/generated/accounts";

import {
  buildAvatarDataUri,
  classifyAttachmentKind,
  formatMiddleEllipsisFilename,
  getAttachmentVisuals,
  getAvatarInitial,
  getTintedAvatarColors,
  normalizeAvatarLookupAddress,
  resolveSenderAvatarDisplay,
} from "./avatar";

describe("getTintedAvatarColors", () => {
  test("is deterministic and case-insensitive for the same seed", () => {
    const a = getTintedAvatarColors("Alice@Example.com", false);
    const b = getTintedAvatarColors("  alice@example.com ", false);
    expect(a).toEqual(b);
    expect(a.bg.startsWith("#")).toBe(true);
    expect(a.fg.startsWith("#")).toBe(true);
  });

  test("returns distinct light and dark surfaces", () => {
    const light = getTintedAvatarColors("bob@mailx.dev", false);
    const dark = getTintedAvatarColors("bob@mailx.dev", true);
    expect(light.bg !== dark.bg).toBe(true);
    expect(light.fg !== dark.fg).toBe(true);
  });

  test("handles empty seed cleanly", () => {
    const emptyLight = getTintedAvatarColors("", false);
    const emptyDark = getTintedAvatarColors("   ", true);
    expect(emptyLight.bg.startsWith("#")).toBe(true);
    expect(emptyDark.fg.startsWith("#")).toBe(true);
  });
});

describe("getAvatarInitial", () => {
  test("handles ASCII, CJK, quoted labels, emoji, and empty input", () => {
    expect(getAvatarInitial("alice@example.com")).toBe("A");
    expect(getAvatarInitial('"Alice Smith"')).toBe("A");
    expect(getAvatarInitial("【系统通知】")).toBe("系");
    expect(getAvatarInitial("🎉 Launch Team")).toBe("🎉");
    expect(getAvatarInitial("   ")).toBe("?");
    expect(getAvatarInitial('""')).toBe("?");
  });
});

describe("sender avatar lookup & reading-first fallback", () => {
  test("normalizeAvatarLookupAddress validates and normalizes email addresses", () => {
    expect(normalizeAvatarLookupAddress("  Notifications@GitHub.COM ")).toBe(
      "notifications@github.com",
    );
    expect(normalizeAvatarLookupAddress("")).toBeNull();
    expect(normalizeAvatarLookupAddress(null)).toBeNull();
    expect(normalizeAvatarLookupAddress("not-an-email")).toBeNull();
    expect(normalizeAvatarLookupAddress("alice@localhost")).toBeNull();
    expect(normalizeAvatarLookupAddress("a@b@c.com")).toBeNull();
    expect(normalizeAvatarLookupAddress("alice @example.com")).toBeNull();
  });

  test("buildAvatarDataUri converts photo and icon payloads and rejects empty values", () => {
    const photo: AvatarImage = {
      mimeType: "image/png",
      data: "iVBORw0KGgo=",
      kind: "photo",
    };
    expect(buildAvatarDataUri(photo)).toEqual({
      uri: "data:image/png;base64,iVBORw0KGgo=",
      kind: "photo",
    });

    const icon: AvatarImage = {
      mimeType: "image/png",
      data: "AAAA",
      kind: "icon",
    };
    expect(buildAvatarDataUri(icon)).toEqual({
      uri: "data:image/png;base64,AAAA",
      kind: "icon",
    });

    expect(buildAvatarDataUri(null)).toBeNull();
    expect(
      buildAvatarDataUri({ mimeType: "image/png", data: "", kind: "photo" }),
    ).toBeNull();
  });

  test("resolveSenderAvatarDisplay stays readable on disabled, missing, or broken images", () => {
    const icon: AvatarImage = {
      mimeType: "image/png",
      data: "AAAA",
      kind: "icon",
    };
    const expectedUri = "data:image/png;base64,AAAA";

    // Selected state takes precedence
    expect(
      resolveSenderAvatarDisplay({
        enabled: true,
        selected: true,
        avatar: icon,
        label: "GitHub",
        seed: "notifications@github.com",
        isDark: false,
      }),
    ).toEqual({ mode: "selected" });

    // Enabled + valid avatar -> image mode
    expect(
      resolveSenderAvatarDisplay({
        enabled: true,
        avatar: icon,
        label: "GitHub",
        seed: "notifications@github.com",
        isDark: false,
      }),
    ).toEqual({ mode: "image", uri: expectedUri, kind: "icon" });

    // Disabled opt-in -> tinted initial fallback
    const disabled = resolveSenderAvatarDisplay({
      enabled: false,
      avatar: icon,
      label: "GitHub",
      seed: "notifications@github.com",
      isDark: false,
    });
    expect(disabled.mode).toBe("fallback");

    // Null/missing or decode error (`failedUri`) -> tinted initial fallback
    const missing = resolveSenderAvatarDisplay({
      enabled: true,
      avatar: null,
      label: "GitHub",
      seed: "notifications@github.com",
      isDark: true,
    });
    expect(missing).toEqual({
      mode: "fallback",
      initial: "G",
      colors: getTintedAvatarColors("notifications@github.com", true),
    });

    const broken = resolveSenderAvatarDisplay({
      enabled: true,
      avatar: icon,
      failedUri: expectedUri,
      label: "GitHub",
      seed: "notifications@github.com",
      isDark: false,
    });
    expect(broken).toEqual({
      mode: "fallback",
      initial: "G",
      colors: getTintedAvatarColors("notifications@github.com", false),
    });
  });
});

describe("formatMiddleEllipsisFilename", () => {
  test("leaves short filenames untouched", () => {
    expect(formatMiddleEllipsisFilename("invoice.pdf", 24)).toBe("invoice.pdf");
    expect(formatMiddleEllipsisFilename("  report.xlsx  ", 24)).toBe("report.xlsx");
  });

  test("preserves file extension and trailing stem characters", () => {
    const res = formatMiddleEllipsisFilename(
      "quarterly_financial_report_2026_final_v3.pdf",
      24,
    );
    expect(res.length <= 24).toBe(true);
    expect(res.endsWith(".pdf")).toBe(true);
    expect(res.includes("…")).toBe(true);
    expect(res.includes("_v3.pdf")).toBe(true);
  });

  test("handles CJK filenames without splitting code points", () => {
    const res = formatMiddleEllipsisFilename(
      "2026年第四季度移动端用户体验打磨评审会议纪要终稿.docx",
      18,
    );
    expect(Array.from(res).length <= 18).toBe(true);
    expect(res.endsWith(".docx")).toBe(true);
    expect(res.includes("…")).toBe(true);
  });

  test("middle-truncates extensionless filenames", () => {
    const res = formatMiddleEllipsisFilename(
      "very_long_extensionless_readme_archive_artifact",
      18,
    );
    expect(res.length <= 18).toBe(true);
    expect(res.includes("…")).toBe(true);
    expect(res.endsWith("ifact")).toBe(true);
  });
});

describe("classifyAttachmentKind & getAttachmentVisuals", () => {
  test("classifies common MIME types and extensions", () => {
    expect(classifyAttachmentKind("photo.heic", "application/octet-stream")).toBe(
      "image",
    );
    expect(classifyAttachmentKind("scan.bin", "image/png")).toBe("image");
    expect(classifyAttachmentKind("contract.pdf", "application/pdf")).toBe("pdf");
    expect(classifyAttachmentKind("budget.xlsx", "application/octet-stream")).toBe(
      "spreadsheet",
    );
    expect(classifyAttachmentKind("data.csv", "text/csv")).toBe("spreadsheet");
    expect(classifyAttachmentKind("backup.tar.gz", "application/gzip")).toBe(
      "archive",
    );
    expect(classifyAttachmentKind("voice.m4a", "audio/mp4")).toBe("audio");
    expect(classifyAttachmentKind("demo.mp4", "video/mp4")).toBe("video");
    expect(classifyAttachmentKind("schema.ts", "text/plain")).toBe("code");
    expect(classifyAttachmentKind("notes.docx", "application/msword")).toBe(
      "document",
    );
  });

  test("returns icons and light/dark colors for every kind", () => {
    const kinds = [
      "image",
      "pdf",
      "spreadsheet",
      "archive",
      "audio",
      "video",
      "code",
      "document",
    ] as const;
    for (const kind of kinds) {
      const light = getAttachmentVisuals(kind, false);
      const dark = getAttachmentVisuals(kind, true);
      expect(light.iconName).toBe(dark.iconName);
      expect(light.bg !== dark.bg).toBe(true);
    }
  });
});
