import { describe, expect, test } from "bun:test";
import { cleanIssueBody, inferIssueLabels, LABEL_CATALOG } from "./lib/issue-labels.mjs";

describe("issue-labels", () => {
  test("cleanIssueBody strips bug template boilerplate and unfilled fields", () => {
    const body = [
      "**Language:** please write in English or Chinese.",
      "",
      "> **Do not paste** real mailbox passwords, tokens, real mail content.",
      "> Do not report security vulnerabilities here; see [SECURITY.md](SECURITY.md).",
      "",
      "## What happened / 现象",
      "字体在 1x 屏幕下闪动",
      "",
      "## Environment / 环境",
      "- MailX version (Settings → About) / 版本（设置 → 关于）：0.6.0",
      "- How it was installed (dmg / exe / AppImage / deb / rpm / source build and commit) / 安装方式：dmg",
      "- OS and version, CPU architecture / 操作系统与版本、CPU 架构：macOS 15 arm64",
      "- Provider type (a generic name is fine; do not write the real address) / 服务商类型（可写通用名称，不要写真实地址）：",
      "- Proxy in use (none / SOCKS5 / HTTP) / 是否使用代理：无",
      "- Involves MCP? Name the client and version / 是否涉及 MCP（如涉及，写明客户端名称与版本）：none",
      "",
      "<!-- Screenshots, redacted log excerpts -->",
    ].join("\n");

    const cleaned = cleanIssueBody(body);
    expect(cleaned).not.toContain("AppImage");
    expect(cleaned).not.toContain("SOCKS5");
    expect(cleaned).not.toContain("MCP");
    expect(cleaned).toContain("dmg");
    expect(cleaned).toContain("macOS 15 arm64");

    const labels = inferIssueLabels({
      title: "字体闪动",
      body,
      existingLabels: ["bug"],
    });
    expect(labels).toContain("platform:macos");
    expect(labels).toContain("area:ui");
    expect(labels).not.toContain("platform:windows");
    expect(labels).not.toContain("platform:linux");
    expect(labels).not.toContain("area:mcp");
    expect(labels).not.toContain("area:accounts");
  });

  test("infers provider/account bug without adding enhancement when bug already exists", () => {
    const labels = inferIssueLabels({
      title: "不能添加谷歌邮箱、88邮箱",
      body: "我用 Mac 邮件可以添加，同样的配置 MailX 不行，希望支持弹窗授权",
      existingLabels: ["bug"],
    });
    expect(labels).toContain("area:accounts");
    expect(labels).not.toContain("bug");
    expect(labels).not.toContain("enhancement");
  });

  test("infers POP3 feature request and sync area", () => {
    const labels = inferIssueLabels({
      title: "功能请求：支持 POP3 协议接收邮件",
      body: "希望支持只开放 POP3 的老企业邮箱",
      existingLabels: [],
    });
    expect(labels).toContain("enhancement");
    expect(labels).toContain("area:sync");
    expect(labels).toContain("area:accounts");
  });

  test("supports future self-hosted server and mobile platforms", () => {
    const serverLabels = inferIssueLabels({
      title: "Docker 自部署 Web 版支持 TOTP 双因素认证",
      body: "希望在 NAS 上用 docker-compose 部署服务端，并加上 TOTP 安全保护",
      existingLabels: [],
    });
    expect(serverLabels).toContain("enhancement");
    expect(serverLabels).toContain("platform:server");
    expect(serverLabels).toContain("security");
    expect(serverLabels).not.toContain("area:compose");

    const mobileLabels = inferIssueLabels({
      title: "希望规划 Android 和 iOS 客户端，优化后台耗电",
      body: "希望能有安卓 APK 和 iPhone TestFlight 版本，注意后台保活耗电",
      existingLabels: [],
    });
    expect(mobileLabels).toContain("platform:android");
    expect(mobileLabels).toContain("platform:ios");
    expect(mobileLabels).toContain("performance");
  });

  test("detects cross-cutting performance, security, documentation and accessibility labels", () => {
    const perf = inferIssueLabels({
      title: "Windows 11 下大收件箱滚动卡顿、内存占用高",
      body: "打开几千封邮件后列表掉帧",
      existingLabels: ["bug"],
    });
    expect(perf).toContain("platform:windows");
    expect(perf).toContain("performance");
    expect(perf).toContain("area:ui");

    const a11y = inferIssueLabels({
      title: "VoiceOver screen reader cannot read message list items",
      body: "Accessibility issue on macOS",
      existingLabels: ["bug"],
    });
    expect(a11y).toContain("accessibility");
    expect(a11y).toContain("platform:macos");
  });

  test("every label in LABEL_CATALOG has valid hex color and description", () => {
    for (const [name, meta] of Object.entries(LABEL_CATALOG)) {
      expect(name.length).toBeGreaterThan(0);
      expect(meta.color).toMatch(/^[0-9a-f]{6}$/i);
      expect(meta.description.length).toBeGreaterThan(0);
    }
  });
});
