import type { TlsMode } from "@mailx/generated/accounts";

import alimailLogo from "@mailx/provider-assets/alimail.png";
import feishuLogo from "@mailx/provider-assets/feishu.png";
import gmailLogo from "@mailx/provider-assets/gmail.png";
import icloudMailLogo from "@mailx/provider-assets/icloud-mail.png";
import larkLogo from "@mailx/provider-assets/lark.png";
import mail139Logo from "@mailx/provider-assets/mail-139.png";
import mail189Logo from "@mailx/provider-assets/mail-189.png";
import microsoftLogo from "@mailx/provider-assets/microsoft.png";
import netease126Logo from "@mailx/provider-assets/netease-126.png";
import netease163Logo from "@mailx/provider-assets/netease-163.png";
import neteaseYeahLogo from "@mailx/provider-assets/netease-yeah.png";
import outlookLogo from "@mailx/provider-assets/outlook.png";
import qqmailLogo from "@mailx/provider-assets/qqmail.png";
import sinaMailLogo from "@mailx/provider-assets/sina-mail.png";
import yahooMailLogo from "@mailx/provider-assets/yahoo-mail.png";
import yandexMailLogo from "@mailx/provider-assets/yandex-mail.png";

export interface MobileProviderServers {
  imap: { host: string; port: number; tls: TlsMode };
  smtp: { host: string; port: number; tls: TlsMode };
}

export type MobileProviderCategory = "popular" | "enterprise" | "custom";
export type MobileProviderAuthMode = "password" | "oauth";

export interface MobileMailProvider {
  id: string | null;
  category: MobileProviderCategory;
  authMode?: MobileProviderAuthMode;
  nameZh: string;
  nameEn: string;
  domainHint: string;
  credentialKind: "authorizationCode" | "appPassword" | "clientPassword" | "password";
  logo?: number;
  logoShape?: "launcher";
  servers?: MobileProviderServers;
  helpZh: string;
  helpEn: string;
}

export const MOBILE_PROVIDERS: readonly MobileMailProvider[] = [
  {
    id: "qq",
    category: "popular",
    nameZh: "QQ 邮箱",
    nameEn: "QQ Mail",
    domainHint: "qq.com",
    credentialKind: "authorizationCode",
    logo: qqmailLogo,
    servers: {
      imap: { host: "imap.qq.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.qq.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在 QQ 邮箱网页版设置中开启 IMAP/SMTP 服务并使用生成的授权码登录。",
    helpEn: "Enable IMAP/SMTP in QQ Mail web settings and sign in with your authorization code.",
  },
  {
    id: "netease-163",
    category: "popular",
    nameZh: "网易 163 邮箱",
    nameEn: "NetEase 163",
    domainHint: "163.com",
    credentialKind: "authorizationCode",
    logo: netease163Logo,
    servers: {
      imap: { host: "imap.163.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.163.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在网易邮箱网页版开启 IMAP/SMTP 服务并填写客户端授权密码。",
    helpEn: "Enable IMAP/SMTP in NetEase web settings and use your client authorization code.",
  },
  {
    id: "netease-126",
    category: "popular",
    nameZh: "网易 126 邮箱",
    nameEn: "NetEase 126",
    domainHint: "126.com",
    credentialKind: "authorizationCode",
    logo: netease126Logo,
    servers: {
      imap: { host: "imap.126.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.126.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在 126 邮箱网页版开启 IMAP/SMTP 服务并填写客户端授权密码。",
    helpEn: "Enable IMAP/SMTP in 126 Mail web settings and use your client authorization code.",
  },
  {
    id: "netease-yeah",
    category: "popular",
    nameZh: "网易 yeah.net 邮箱",
    nameEn: "NetEase Yeah.net",
    domainHint: "yeah.net",
    credentialKind: "authorizationCode",
    logo: neteaseYeahLogo,
    servers: {
      imap: { host: "imap.yeah.net", port: 993, tls: "implicit" },
      smtp: { host: "smtp.yeah.net", port: 465, tls: "implicit" },
    },
    helpZh: "请在 yeah.net 邮箱网页版开启 IMAP/SMTP 服务并填写客户端授权密码。",
    helpEn: "Enable IMAP/SMTP in Yeah.net web settings and use your client authorization code.",
  },
  {
    id: "sina",
    category: "popular",
    nameZh: "新浪邮箱",
    nameEn: "Sina Mail",
    domainHint: "sina.com",
    credentialKind: "authorizationCode",
    logo: sinaMailLogo,
    servers: {
      imap: { host: "imap.sina.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.sina.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在新浪邮箱网页版“客户端 POP/IMAP/SMTP”设置中开启服务并使用授权码登录。",
    helpEn: "Enable IMAP/SMTP in Sina Mail web settings and sign in with your client authorization code.",
  },
  {
    id: "linuxdo",
    category: "enterprise",
    nameZh: "LINUX DO 邮箱",
    nameEn: "LINUX DO Mail",
    domainHint: "linux.do",
    credentialKind: "password",
    servers: {
      imap: { host: "mail.linux.do", port: 993, tls: "implicit" },
      smtp: { host: "mail.linux.do", port: 465, tls: "implicit" },
    },
    helpZh: "请填写完整的 @linux.do 邮箱地址，并使用邮箱密码（如已开启两步验证，请使用应用专用密码；非论坛主站密码）。",
    helpEn: "Use your full @linux.do address and mailbox password (or an app-specific password if 2FA is enabled, not your forum login password).",
  },
  {
    id: "139",
    category: "popular",
    nameZh: "中国移动 139 邮箱",
    nameEn: "China Mobile 139",
    domainHint: "139.com",
    credentialKind: "authorizationCode",
    logo: mail139Logo,
    servers: {
      imap: { host: "imap.139.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.139.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在 139 邮箱安全设置中开启客户端收发并使用授权码登录。",
    helpEn: "Enable IMAP/SMTP in 139 Mail security settings and use your authorization code.",
  },
  {
    id: "189",
    category: "popular",
    nameZh: "中国电信 189 邮箱",
    nameEn: "China Telecom 189 Mail",
    domainHint: "189.cn",
    credentialKind: "clientPassword",
    logo: mail189Logo,
    servers: {
      imap: { host: "imap.189.cn", port: 993, tls: "implicit" },
      smtp: { host: "smtp.189.cn", port: 465, tls: "implicit" },
    },
    helpZh: "请在 189 邮箱网页端开启 IMAP/SMTP，并在“设置 → 安全”生成客户端专用密码。",
    helpEn: "Enable IMAP/SMTP on the 189 Mail website, then generate a client-specific password under Settings → Security.",
  },
  {
    id: "gmail",
    category: "popular",
    nameZh: "Gmail",
    nameEn: "Gmail",
    domainHint: "gmail.com",
    credentialKind: "appPassword",
    logo: gmailLogo,
    servers: {
      imap: { host: "imap.gmail.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.gmail.com", port: 465, tls: "implicit" },
    },
    helpZh:
      "请先为 Google 账号开启两步验证，并在 Google 账号“应用专用密码”页面生成 16 位专用密码（粘贴时去掉空格；亦支持允许 IMAP 的 Google Workspace 邮箱）。若发信端口 465 无法连接，可在下方“高级设置”将 SMTP 改为 587 与 STARTTLS。",
    helpEn:
      "Turn on 2-Step Verification on your Google Account, then generate a 16-character App Password (remove spaces when pasting; Google Workspace accounts with IMAP enabled are also supported). If SMTP port 465 is blocked, switch SMTP to port 587 with STARTTLS in Advanced settings.",
  },
  {
    id: "icloud",
    category: "popular",
    nameZh: "iCloud 邮箱",
    nameEn: "iCloud Mail",
    domainHint: "icloud.com",
    credentialKind: "appPassword",
    logo: icloudMailLogo,
    servers: {
      imap: { host: "imap.mail.me.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.mail.me.com", port: 587, tls: "startTls" },
    },
    helpZh:
      "请填写主 @icloud.com/@me.com/@mac.com 地址，并在 account.apple.com 生成应用专用密码。若收发认证失败，请点开下方“高级设置”核对或修改 IMAP/SMTP 登录用户名（如仅填 @ 前部分或 Apple 账户主地址）。",
    helpEn:
      "Use your primary @icloud.com/@me.com/@mac.com address and an App-Specific Password from account.apple.com. If auth fails, expand Advanced Settings to adjust the IMAP/SMTP login username.",
  },
  {
    id: "microsoft-personal",
    category: "popular",
    authMode: "oauth",
    nameZh: "Outlook",
    nameEn: "Outlook",
    domainHint: "outlook.com",
    credentialKind: "password",
    logo: outlookLogo,
    helpZh:
      "适用于 Outlook.com、Hotmail 与 Live 个人邮箱。通过系统安全浏览器页完成 Microsoft OAuth 2.0 授权（不接触账号密码），也可改用设备授权码完成登录。",
    helpEn:
      "For personal Outlook.com, Hotmail, and Live mailboxes. Sign in via Microsoft OAuth 2.0 in the system browser without sharing your password, or use a device code instead.",
  },
  {
    id: "microsoft-work",
    category: "enterprise",
    authMode: "oauth",
    nameZh: "Microsoft 365",
    nameEn: "Microsoft 365",
    domainHint: "organization",
    credentialKind: "password",
    logo: microsoftLogo,
    helpZh:
      "适用于 Microsoft 365 / Exchange Online 工作或学校邮箱。通过 Microsoft OAuth 2.0 登录并直连 Microsoft Graph，若受组织策略或网络限制可改用设备授权码登录。",
    helpEn:
      "For Microsoft 365 / Exchange Online work or school accounts. Sign in via Microsoft OAuth 2.0 over Microsoft Graph, or use a device code fallback.",
  },
  {
    id: "feishu",
    category: "enterprise",
    nameZh: "飞书邮箱",
    nameEn: "Feishu Mail",
    domainHint: "organization",
    credentialKind: "appPassword",
    logo: feishuLogo,
    logoShape: "launcher",
    servers: {
      imap: { host: "imap.feishu.cn", port: 993, tls: "implicit" },
      smtp: { host: "smtp.feishu.cn", port: 465, tls: "implicit" },
    },
    helpZh: "请在飞书邮箱设置中开启第三方邮箱客户端登录并生成专用密码。",
    helpEn: "Enable third-party email client access in Feishu Mail and use a dedicated password.",
  },
  {
    id: "lark",
    category: "enterprise",
    nameZh: "Lark 邮箱",
    nameEn: "Lark Mail",
    domainHint: "organization",
    credentialKind: "appPassword",
    logo: larkLogo,
    logoShape: "launcher",
    servers: {
      imap: { host: "imap.larksuite.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.larksuite.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在 Lark Mail 设置中开启第三方客户端并生成专用密码。",
    helpEn: "Enable third-party client access in Lark Mail and use a dedicated password.",
  },
  {
    id: "aliyun",
    category: "enterprise",
    nameZh: "阿里邮箱 / 阿里云邮箱",
    nameEn: "Alibaba Mail",
    domainHint: "aliyun.com",
    credentialKind: "appPassword",
    logo: alimailLogo,
    logoShape: "launcher",
    servers: {
      imap: { host: "imap.aliyun.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.aliyun.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在阿里邮箱安全设置中开启第三方客户端并使用专用密码登录。",
    helpEn: "Enable third-party client access in Alibaba Mail security settings and sign in with an app password.",
  },
  {
    id: "aliyun-qiye",
    category: "enterprise",
    nameZh: "阿里企业邮箱",
    nameEn: "Alibaba Enterprise Mail",
    domainHint: "organization",
    credentialKind: "appPassword",
    logo: alimailLogo,
    logoShape: "launcher",
    servers: {
      imap: { host: "imap.qiye.aliyun.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.qiye.aliyun.com", port: 465, tls: "implicit" },
    },
    helpZh: "请在阿里企业邮箱安全设置中开启第三方客户端并使用专用密码登录。",
    helpEn: "Enable third-party client access in Alibaba Enterprise Mail security settings and sign in with an app password.",
  },
  {
    id: "yahoo",
    category: "enterprise",
    nameZh: "Yahoo 邮箱",
    nameEn: "Yahoo Mail",
    domainHint: "yahoo.com",
    credentialKind: "appPassword",
    logo: yahooMailLogo,
    servers: {
      imap: { host: "imap.mail.yahoo.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.mail.yahoo.com", port: 465, tls: "implicit" },
    },
    helpZh:
      "请在 Yahoo 账号安全设置开启两步验证并生成 16 位应用专用密码（不含 Yahoo! JAPAN）。",
    helpEn:
      "Enable two-step verification in Yahoo Account Security and generate a 16-character app password (excludes Yahoo! JAPAN).",
  },
  {
    id: "yandex",
    category: "enterprise",
    nameZh: "Yandex 邮箱",
    nameEn: "Yandex Mail",
    domainHint: "organization",
    credentialKind: "appPassword",
    logo: yandexMailLogo,
    logoShape: "launcher",
    servers: {
      imap: { host: "imap.yandex.com", port: 993, tls: "implicit" },
      smtp: { host: "smtp.yandex.com", port: 465, tls: "implicit" },
    },
    helpZh:
      "请先在 Yandex 邮箱网页端「设置 → 邮件客户端」开启 IMAP，并在 Yandex ID 生成邮件应用密码。",
    helpEn:
      "Enable IMAP under Yandex Mail web settings → Email clients first, then create a Mail app password in Yandex ID.",
  },
  {
    id: null,
    category: "custom",
    nameZh: "通用 IMAP / SMTP",
    nameEn: "Generic IMAP / SMTP",
    domainHint: "custom",
    credentialKind: "password",
    helpZh: "手动填写服务器地址、端口、加密方式与代理，支持自定义服务器高级安全选项。",
    helpEn: "Manually configure server hosts, ports, encryption, proxy routing, and custom-server security options.",
  },
];

export function findMobileProvider(
  providerId: string | null | undefined,
): MobileMailProvider {
  return (
    MOBILE_PROVIDERS.find((item) => item.id === (providerId ?? null)) ??
    MOBILE_PROVIDERS[MOBILE_PROVIDERS.length - 1]
  );
}

export function resolveEditAccountId(
  rawEditId: string | readonly string[] | undefined,
): string | null {
  const candidate = Array.isArray(rawEditId) ? rawEditId[0] : rawEditId;
  if (typeof candidate !== "string") return null;
  let current = candidate.trim();
  if (!current) return null;
  for (let pass = 0; pass < 2; pass += 1) {
    if (!current.includes("%")) break;
    try {
      const decoded = decodeURIComponent(current).trim();
      if (!decoded) return null;
      if (decoded === current) break;
      current = decoded;
    } catch {
      break;
    }
  }
  return current || null;
}

export function groupMobileProviders(
  providers: readonly MobileMailProvider[] = MOBILE_PROVIDERS,
): {
  popular: MobileMailProvider[];
  enterprise: MobileMailProvider[];
  custom: MobileMailProvider[];
} {
  const popular: MobileMailProvider[] = [];
  const enterprise: MobileMailProvider[] = [];
  const custom: MobileMailProvider[] = [];
  for (const provider of providers) {
    if (provider.category === "popular") popular.push(provider);
    else if (provider.category === "enterprise") enterprise.push(provider);
    else custom.push(provider);
  }
  return { popular, enterprise, custom };
}
