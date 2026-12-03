// Deterministic, additive issue triage labeling for MailX.
// Three orthogonal dimensions:
//   - Type:     bug, enhancement, performance, security, documentation, question, accessibility
//   - Platform: platform:macos, platform:windows, platform:linux,
//               platform:android, platform:ios, platform:server
//   - Area:     area:accounts, area:sync, area:compose, area:reading,
//               area:ai, area:mcp, area:ui

export const LABEL_CATALOG = {
  // Types (standard repo labels + performance/security)
  bug: { color: "d73a4a", description: "Something isn't working" },
  enhancement: { color: "a2eeef", description: "New feature or request" },
  performance: { color: "fbca04", description: "Performance, memory, startup, or battery usage" },
  security: { color: "b60205", description: "Security hardening, encryption, privacy, or auth" },
  documentation: { color: "0075ca", description: "Improvements or additions to documentation" },
  question: { color: "d876e3", description: "Usage question or clarification" },
  accessibility: { color: "f143ab", description: "Barrier affecting people with disabilities" },

  // Platforms / hosts
  "platform:macos": { color: "c5def5", description: "macOS desktop app" },
  "platform:windows": { color: "c5def5", description: "Windows desktop app" },
  "platform:linux": { color: "c5def5", description: "Linux desktop app" },
  "platform:android": { color: "bfdadc", description: "Android mobile app" },
  "platform:ios": { color: "bfdadc", description: "iOS / iPadOS mobile app" },
  "platform:server": { color: "d4c5f9", description: "Self-hosted server, Docker, and Web UI" },

  // Cross-platform functional areas
  "area:accounts": { color: "e99695", description: "Account setup, auth, proxies, certificates, provider compatibility" },
  "area:sync": { color: "f9d0c4", description: "Mail sync, IMAP/IDLE/Exchange/POP3, folders, offline cache" },
  "area:compose": { color: "fef2c0", description: "Composing, sending/SMTP, drafts, templates, signatures, aliases, attachments" },
  "area:reading": { color: "c2e0c6", description: "Reading pane, HTML/images, conversations, search, translation, OTP, calendar" },
  "area:ai": { color: "bfd4f2", description: "Built-in AI assistant, summaries, writing help, model providers" },
  "area:mcp": { color: "d4c5f9", description: "Local/remote MCP server, bridge, and external agents" },
  "area:ui": { color: "ededed", description: "UI layout, theme, fonts, shortcuts, notifications, tray, gestures, Now page" },
};

const PRIMARY_TYPES = new Set(["bug", "enhancement", "question"]);

// Known template prompt lines in .github/ISSUE_TEMPLATE/*.md.
// For `- Prompt / 提示：user value`, we strip the prompt prefix and keep only `user value`.
const TEMPLATE_FIELD_PREFIXES = [
  /^\s*-\s*MailX version\b.*?[：:]\s*/i,
  /^\s*-\s*How it was installed\b.*?[：:]\s*/i,
  /^\s*-\s*OS and version\b.*?[：:]\s*/i,
  /^\s*-\s*Provider type\b.*?[：:]\s*/i,
  /^\s*-\s*Proxy in use\b.*?[：:]\s*/i,
  /^\s*-\s*Involves MCP\b.*?[：:]\s*/i,
];

const TEMPLATE_NOISE_LINES = [
  /^\s*\*\*Language:\*\*.*$/i,
  /^\s*>\s*\*\*Do not paste\*\*.*$/i,
  /^\s*>\s*Do not report security vulnerabilities here.*$/i,
  /^\s*>\s*Check (?:the \[roadmap\]|existing issues first).*$/i,
  /^\s*##\s+(What happened|Steps to reproduce|Expected behaviour|Environment|Additional context|Problem|Proposed solution|Alternatives considered)\b.*$/i,
];

const NON_ANSWER = /^(?:none|n\/a|na|no|无|没有|否|暂未|不涉及|未开启|不使用|\-)$/i;

/**
 * Strips issue template boilerplate so sample words like `dmg / exe / AppImage`
 * or `Involves MCP?` do not cause false-positive labels.
 */
export function cleanIssueBody(body) {
  if (!body) return "";
  const withoutComments = String(body).replace(/<!--[\s\S]*?-->/g, "");
  const kept = [];

  for (const rawLine of withoutComments.split(/\r?\n/)) {
    if (TEMPLATE_NOISE_LINES.some((re) => re.test(rawLine))) continue;

    let line = rawLine;
    let strippedField = false;
    for (const prefix of TEMPLATE_FIELD_PREFIXES) {
      if (prefix.test(line)) {
        line = line.replace(prefix, "").trim();
        strippedField = true;
        break;
      }
    }
    if (strippedField && (!line || NON_ANSWER.test(line))) continue;
    kept.push(line);
  }

  return kept.join("\n").trim();
}

const PRIMARY_TYPE_RULES = [
  {
    label: "bug",
    patterns: [
      /^\s*\[?bug\]?[\s:：-]/i,
      /\b(bug|crash|crashes|crashing|freeze|freezes|hangs|broken|fails?\s+to|cannot|can't|unable\s+to|error|exception|panic)\b/i,
      /(崩溃|闪退|白屏|黑屏|无响应|打不开|无法|不能|失败|报错|异常|bug|缺陷|闪动|乱码|丢失|没反应)/i,
    ],
  },
  {
    label: "enhancement",
    patterns: [
      /^\s*\[?(feat|feature|enhancement|proposal)\]?[\s:：-]/i,
      /\b(feature\s+request|support\s+for|add\s+support|would\s+be\s+nice|please\s+add|propose|enhancement)\b/i,
      /(功能请求|功能建议|希望(?:支持|新增|能|提供|加入|实现|加上|在.*(?:支持|加上|部署))|建议支持|能否支持|建议新增|增加.*功能|规划.*版)/i,
    ],
  },
  {
    label: "question",
    patterns: [
      /^\s*\[?question\]?[\s:：-]/i,
      /\b(how\s+do\s+i|how\s+to|is\s+there\s+a\s+way|question)\b/i,
      /(请问|怎么配置|如何使用|如何设置|咨询)/i,
    ],
  },
];

const CROSS_CUTTING_TYPE_RULES = [
  {
    label: "performance",
    patterns: [
      /\b(performance|slow|lag|laggy|stutter|high\s+cpu|memory\s+leak|high\s+memory|ram\s+usage|battery\s+drain|startup\s+time)\b/i,
      /(性能|卡顿|掉帧|内存占用|内存泄漏|耗电|发热|启动慢|同步慢|很慢|太慢)/i,
    ],
  },
  {
    label: "security",
    patterns: [
      /\b(security|encryption|encrypted|e2ee|end-to-end|certificate|tls|ssl|totp|2fa|csrf|sandbox|csp|keychain|keyring|privacy|xss)\b/i,
      /(端到端加密|数据库加密|隐私|安全加固|证书|密钥|钥匙串|双因素|锁屏密码)/i,
    ],
  },
  {
    label: "documentation",
    patterns: [
      /\b(docs?|documentation|readme|guide|typo|translation\s+of\s+docs)\b/i,
      /(文档|使用指南|官网文档|说明文档|README)/i,
    ],
  },
  {
    label: "accessibility",
    patterns: [
      /\b(accessibility|a11y|screen\s+reader|voiceover|nvda|aria|contrast|keyboard\s+navigation)\b/i,
      /(无障碍|读屏|屏幕阅读器|高对比度|键盘导航)/i,
    ],
  },
];

const PLATFORM_RULES = [
  {
    label: "platform:macos",
    patterns: [
      /\b(macos|mac\s*os|osx|darwin|apple\s+silicon|dmg|finder|homebrew)\b/i,
      /(mac\s*电脑|苹果电脑|访达|钥匙串)/i,
    ],
  },
  {
    label: "platform:windows",
    patterns: [
      /\b(windows|win10|win11|win\s*10|win\s*11|nsis|msi|smartscreen|webview2|taskbar|exe)\b/i,
      /(windows|任务栏|托盘闪烁|桌面快捷方式)/i,
    ],
  },
  {
    label: "platform:linux",
    patterns: [
      /\b(linux|ubuntu|debian|fedora|arch\s+linux|appimage|wayland|x11|flatpak|gtk|deb|rpm)\b/i,
    ],
  },
  {
    label: "platform:android",
    patterns: [/\b(android|apk|google\s+play)\b/i, /(安卓|鸿蒙)/i],
  },
  {
    label: "platform:ios",
    patterns: [/\b(ios|ipados|iphone|ipad|testflight|app\s+store)\b/i],
  },
  {
    label: "platform:server",
    patterns: [
      /\b(docker|docker-compose|self-?host(?:ed|ing)?|web\s+host|web\s+ui|web\s+version|axum|container|nas|synology|unraid|1panel)\b/i,
      /(自部署|自托管|服务端|网页版|部署到服务器|容器部署)/i,
    ],
  },
];

const AREA_RULES = [
  {
    label: "area:accounts",
    patterns: [
      /\b(oauth|xoauth2|app\s+password|proxy|socks5|http\s+connect|certificate|tls|ssl|gmail|outlook|microsoft\s*365|icloud|yahoo|fastmail|webdav)\b/i,
      /(添加.*邮箱|添加账号|登录失败|授权码|应用专用密码|谷歌邮箱|88\s*邮箱|163|126|qq\s*邮箱|foxmail|新浪邮箱|139\s*邮箱|飞书邮箱|企业邮箱|代理|证书|账号配置导出|账号导入)/i,
    ],
  },
  {
    label: "area:sync",
    patterns: [
      /\b(imap|idle|pop3|jmap|ews|exchange|sync|syncing|unread\s+count|folder|mailbox|uidvalidity|eml|mbox|offline)\b/i,
      /(同步|收信|收件|未读数|文件夹|移动邮件|归档|删除邮件|离线下载|本地邮件库|邮件导入|邮件导出|历史同步|拉取)/i,
    ],
  },
  {
    label: "area:compose",
    patterns: [
      /\b(smtp|composer|draft|outbox|template|signature|alias|aliases|bcc|cc|reply|forward|attachment|inline\s+image|send\s+mail)\b/i,
      /(?<!docker-)\bcompose\b/i,
      /(写信|发信|发送|草稿|发件箱|模板|签名|邮箱别名|发件地址|密送|抄送|回复|转发|附件|内嵌图片|定时发送)/i,
    ],
  },
  {
    label: "area:reading",
    patterns: [
      /\b(reader|reading\s+pane|html\s+body|remote\s+image|conversation|thread|search|fts5|translat(?:e|ion)|verification\s+code|otp|calendar|ics|to-?do|action\s+item)\b/i,
      /(阅读区|邮件正文|远程图片|对话|会话|搜索|检索|翻译|验证码|日历|日程|待办|白屏|字体渲染)/i,
    ],
  },
  {
    label: "area:ai",
    patterns: [
      /\b(ai\s+assistant|assistant|llm|openai|anthropic|claude\s+api|deepseek|ollama|models\.dev|context\s+window|summar(?:y|ize))\b/i,
      /(内置\s*ai|ai\s*助手|ai\s*摘要|ai\s*写作|大模型|模型配置|上下文长度|智能体)/i,
    ],
  },
  {
    label: "area:mcp",
    patterns: [/\b(mcp|mailx-mcp|stdio\s+bridge|sidecar|codex|cursor|claude\s+desktop)\b/i],
  },
  {
    label: "area:ui",
    patterns: [
      /\b(ui|ux|theme|dark\s+mode|light\s+mode|font|dpi|ppi|shortcut|hotkey|sidebar|tooltip|notification|badge|tray|trackpad|swipe|gesture|density|settings|now\s+page|scroll(?:ing)?)\b/i,
      /(界面|深色模式|浅色模式|主题|字体|快捷键|侧边栏|侧栏|通知|角标|托盘|触摸板|横滑|手势|列表|滚动|设置页|此刻|高分屏|窗口)/i,
    ],
  },
];

function matchesAny(text, patterns) {
  return patterns.some((re) => re.test(text));
}

/**
 * Computes labels to ADD to an issue. Never removes existing labels.
 * Primary type labels (bug/enhancement/question) are only inferred when the
 * issue does not already carry one (for example, from an issue template).
 */
export function inferIssueLabels({ title = "", body = "", existingLabels = [] }) {
  const existing = new Set(existingLabels.map((l) => String(l).toLowerCase()));
  const cleaned = cleanIssueBody(body);
  const text = `${title}\n\n${cleaned}`.trim();
  if (!text) return [];

  const toAdd = [];
  const add = (label) => {
    if (!existing.has(label.toLowerCase()) && !toAdd.includes(label)) {
      toAdd.push(label);
    }
  };

  const hasPrimaryType = [...PRIMARY_TYPES].some((type) => existing.has(type));
  if (!hasPrimaryType) {
    for (const rule of PRIMARY_TYPE_RULES) {
      if (matchesAny(text, rule.patterns)) {
        add(rule.label);
        break;
      }
    }
  }

  for (const rule of CROSS_CUTTING_TYPE_RULES) {
    if (matchesAny(text, rule.patterns)) add(rule.label);
  }
  for (const rule of PLATFORM_RULES) {
    if (matchesAny(text, rule.patterns)) add(rule.label);
  }
  for (const rule of AREA_RULES) {
    if (matchesAny(text, rule.patterns)) add(rule.label);
  }

  return toAdd;
}
