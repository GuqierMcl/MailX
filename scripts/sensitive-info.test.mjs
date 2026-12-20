import { describe, expect, test } from "bun:test";
import { addedLines, scanDiff, scanLine, scanText } from "./lib/sensitive-info.mjs";

/** Built at runtime so this test file itself never contains the literal path/token. */
const homePath = (user) => ["", "Users", user, ".cache", "node"].join("/");

describe("sensitive-info", () => {
  test("flags a home path that exposes a user name", () => {
    expect(scanLine(`runner: \`${homePath("leaky")}\` (v24)`)).toEqual(["local-path"]);
    expect(scanLine("image: C:\\Users\\leaky\\work\\out")).toEqual(["local-path"]);
  });

  test("allows placeholder user names used in fixtures and runners", () => {
    expect(scanLine("downloadDirectory: '/Users/test/Downloads'")).toEqual([]);
    expect(scanLine("home: '/home/runner/work'")).toEqual([]);
    expect(scanLine("see /home/example/project for details")).toEqual([]);
  });

  test("flags credentials, tokens and private keys", () => {
    expect(scanLine(`token: ${"ghp_" + "a".repeat(30)}`)).toEqual(["secret"]);
    expect(scanLine(["-----BEGIN", "OPENSSH", "PRIVATE KEY-----"].join(" "))).toEqual(["secret"]);
  });

  test("flags phone numbers that look real but allows fixture numbers", () => {
    expect(scanLine(`电话：${"139" + "12345678"}`)).toEqual(["phone"]);
    expect(scanLine("TEL:+86 13800138000")).toEqual([]);
  });

  test("scanText reports 1-based line numbers", () => {
    const text = ["first line", `second ${homePath("leaky")}`, "third"].join("\n");
    expect(scanText(text)).toEqual([{ rule: "local-path", line: 2 }]);
  });

  test("addedLines keeps file, line and text of added lines only", () => {
    const diff = [
      "diff --git a/doc.md b/doc.md",
      "--- a/doc.md",
      "+++ b/doc.md",
      "@@ -1,0 +2,2 @@",
      "+first",
      "+second",
      "-removed",
      "@@ -5,0 +6 @@",
      "+third",
    ].join("\n");
    expect(addedLines(diff)).toEqual([
      { file: "doc.md", line: 2, text: "first" },
      { file: "doc.md", line: 3, text: "second" },
      { file: "doc.md", line: 6, text: "third" },
    ]);
  });

  test("scanDiff reports findings without echoing the matched text", () => {
    const leak = homePath("leaky");
    const diff = `--- a/doc.md\n+++ b/doc.md\n@@ -0,0 +1 @@\n+see ${leak}\n`;
    const result = scanDiff(diff);
    expect(result.findings).toEqual([{ file: "doc.md", line: 1, rule: "local-path" }]);
    expect(result.scanned).toBe(1);
    expect(JSON.stringify(result)).not.toContain("leaky");
  });

  test("skips lock files", () => {
    const leak = homePath("leaky");
    const diff = `--- a/bun.lock\n+++ b/bun.lock\n@@ -0,0 +1 @@\n+${leak}\n`;
    expect(scanDiff(diff)).toEqual({ findings: [], scanned: 0, files: 0 });
  });
});
