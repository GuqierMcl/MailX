---
title: 反向代理与访问安全
description: 为 MailX Server 配置 HTTPS 反向代理、管理登录会话，并按需开启 OIDC 登录与远程 MCP。
sidebar:
  label: 反向代理与安全
---

在局域网内可直接通过 `http://<服务器 IP>:8080` 访问；如需公网访问、避免密码与登录 Cookie 被截获，或希望使用浏览器系统通知，请为 MailX Server 配置 HTTPS 反向代理。

## 配置 HTTPS 反向代理

反向代理需将请求转发到 `127.0.0.1:8080`，保留 `Host`、覆盖 `X-Forwarded-Proto` 与 `X-Forwarded-For`、关闭实时事件流缓冲，并允许至少 `70m` 请求体（以支持最大 64 MiB 的网页邮件导入）。

### Caddy

```text
mail.example.com {
    reverse_proxy 127.0.0.1:8080 {
        header_up X-Forwarded-For {http.request.remote.host}
    }
}
```

### Nginx

```nginx
server {
    listen 443 ssl;
    server_name mail.example.com;
    ssl_certificate /etc/letsencrypt/live/mail.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/mail.example.com/privkey.pem;
    client_max_body_size 70m;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_buffering off;
        proxy_read_timeout 3600s;
    }
}
```

### 在网页中确认访问地址

1. 打开 **设置 → 服务端 → 访问地址与反向代理**，在可信代理中添加代理服务器的直连 IP 或最小网段（默认仅信任本机回环地址）。
2. 如需固定主站域名，填写 `https://mail.example.com`；需要同时保留局域网入口时，将其逐行填入额外允许的来源。
3. 保存后在新标签页打开确认链接，用本地密码登录并在 **5 分钟内**确认；超时未确认会自动回退到原设置。

:::tip[可选：双域名正文隔离]
默认单域名已在隔离沙箱中渲染邮件正文，满足绝大多数场景。如需使用独立域名进一步隔离正文，设置 `MAILX_BODY_ORIGIN=https://mail-body.example.net` 并将端口 `8081` 单独反代到该域名即可。
:::

## 登录与会话安全

- **会话有效期**：本地密码与 OIDC 登录默认有效 **12 小时**；在可信设备上可勾选 **在此浏览器保持登录 30 天**（服务重启后会话依然有效）。
- **密码与两步验证**：在 **设置 → 账户与安全** 中修改本地密码、启停两步验证（TOTP）或重新生成恢复码。修改密码或两步验证会自动退出其他浏览器的登录。
- **活跃会话与登录记录**：可随时查看所有已登录浏览器、为设备添加备注或一键 **退出其他会话**；其他设备新登录时会在工作台弹出提醒，并保留最近 **90 天** 的登录与安全事件记录。

## 绑定 OIDC 统一登录（可选）

单主人实例支持绑定一个外部 OIDC 身份作为快捷登录方式，同时始终保留本地密码登录作为兜底：

1. 使用本地密码登录已确认的 HTTPS 主站，打开 **设置 → 服务端 → OIDC 统一登录**，复制回调地址（形如 `https://mail.example.com/api/v1/auth/oidc/callback`）并登记到你的身份提供商（需支持授权码流程与 PKCE S256）。
2. 填写发行方地址（Issuer）、Client ID、显示名称与可选 Client Secret，验证本地密码后跳转提供商登录。
3. 在 **5 分钟内**返回原浏览器核对并确认。绑定严格匹配发行方与主体（`issuer` + `subject`），其他人即使邮箱相同也无法通过该提供商登录。

## 开启远程 MCP（可选）

远程 MCP 默认关闭，启用后外部 AI 客户端可通过 HTTPS Streamable HTTP 访问你的邮件工具：

1. 在 **设置 → 服务端 → 远程 MCP** 中选择授权模式（**内置 OAuth** 或已绑定的 **外部 OIDC**）并保存。
2. 打开 **设置 → MCP**，核对权限范围并开启 **授权 MCP 工具**（移入废纸篓权限默认关闭，需单独开启）。
3. 按客户端需要手动创建 OAuth 客户端（或在内置模式下配置回调域名白名单开启 DCR 动态注册），也可以直接签发个人访问令牌（PAT）并随时吊销。

## 出站网络与内网白名单

出于安全考虑，服务端默认禁止访问所在内网地址并关闭自定义代理。如需连接内网邮件服务器、自建身份提供商、局域网 AI（如 Ollama）或内网 SOCKS5 / HTTP 代理，请在 **设置 → 服务端 → 网络访问权限** 中逐行添加允许的主机名或 IP。

如果宿主机运行本地 TUN 代理（如 Clash/Mihomo、sing-box），MailX 兼容经主机名解析出的 fake-IP 地址；但只要代理提供 SOCKS5 / HTTP 入口，仍建议直接在对应账号或服务中显式配置代理。

## 关页提醒的网络条件

- **打开工作台。** 局域网、虚拟组网、其他私网和公网均可配置[外部通知](self-hosting.md#关页后接收新邮件提醒)。HTTP 会明文传输登录凭据和目标设置。Web Push 还需浏览器提供安全上下文，建议使用可信 HTTPS。虚拟组网加密隧道中的普通 HTTP 页面仍受浏览器限制。反代需转发工作台根路径下的 `/mailx-push.js`，保留 JavaScript 媒体类型与缓存校验，并允许 SSE 及时送达。
- **从服务器投递。** 将自建接收服务的主机名或 IP 逐项加入出站许可，特别是使用 `100.64.0.0/10` 的虚拟组网主机。对 Webhook、自建 Bark 或 ntfy 的 HTTP 地址，还要逐目标确认明文传输。使用 TUN 映射时请用 HTTPS 域名并确保证书匹配。推送端点要求 HTTPS。接收地址应直接指向最终服务，重定向会被拒绝。
- **经代理投递。** 服务器无法直连 Telegram 或推送服务时，先在「设置 → 服务端 → 网络访问权限」开启自定义代理，代理在内网时一并加入许可，再到「设置 → 网络」把应用默认路由设为自定义代理。通知没有单独的代理设置。已许可的内网目标仍然直连，因此只能经代理到达的内网服务无法接收通知。HTTPS 目标的域名由代理解析，HTTP 目标须能由服务器解析到公网地址。代理失败时按未发送处理，不会改为直连。
- **在设备接收。** 工作台可以只在内网开放。浏览器推送要求服务器和设备都能连接相应推送服务。手机还需能访问所订阅的 ntfy 服务。离开内网时，点击提醒查看邮件需先恢复到工作台的连接。
