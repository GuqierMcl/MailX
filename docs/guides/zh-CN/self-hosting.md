---
title: 自托管 MailX Server
description: 零配置单端口启动 MailX Server，完成首次初始化与备份恢复，或按需启用双域名加固部署。
sidebar:
  label: 自托管
---

MailX Server 为个人自托管提供浏览器工作台，让你在自己的机器或 NAS 上持久保存邮件与设置，在任意浏览器中打开同一个 MailX（多组邮箱或工作 / 个人身份可通过应用内「空间」区分），并支持服务端持久化的本地文件夹、`.eml`/`.mbox` 浏览器上传导入与流式导出（单次上传最多 100 个文件、总大小不超过 64 MiB，注意 Nginx/Caddy 反代请求体上限同步放行至 64 MiB 以上）。请在具备持久本地存储的机器或 NAS 上运行实例。

MailX Server 默认使用**单端口（`8080`）**。首次启动时会自动生成并保存主密钥。邮件正文在同一端口的隔离沙箱中显示，也可以按需启用双域名模式。

## 快速开始（零配置单端口）

**首个完成本地注册的人将成为管理员。** 网页注册仅在允许本地登录且实例中还没有任何用户时开放。请先限制访问范围，完成初始化后再对外开放。混合登录模式下，首次通过 OIDC 登录也会关闭网页注册。

使用 Docker 启动服务：

```sh
docker build -t mailx-server:local .
docker run -d --name mailx -p 8080:8080 -v mailx-data:/data mailx-server:local
```

或直接使用仓库根目录的 `compose.example.yaml`：

```sh
docker compose -f compose.example.yaml up -d --build
```

1. **创建管理员账号**。打开 `http://<你的设备地址>:8080`，填写邮箱地址、可选的显示名称和密码。
2. **设置两步验证**。默认开启两步验证（TOTP）。请用验证器应用扫码，输入 6 位动态验证码并保存 8 个一次性恢复码。也可以取消勾选，稍后在「账户与安全」中开启。
3. **连接邮箱或恢复备份**。注册成功后会自动登录。你可以直接连接邮箱，也可以点击页面下方的**从 `.mailxbak` 备份恢复**，导入桌面端或其他实例的邮箱账号、签名、标签和规则。

MailX Server 面向个人单用户设计：你可以使用本地账号，也可以接入自己的统一登录服务（OIDC，如 Authentik 或 Authelia）供本人登录。当前测试版本中的多用户托管模式**计划在后续版本移除**，并将 OIDC 收敛为单用户身份绑定（所有登录方式最终访问同一份个人数据，升级迁移时会兼顾现有 OIDC 单用户实例），因此请勿将单个实例用于多用户托管。容器默认将 32 字节主密钥保存在 `/data/auth/master.key`（权限 `0600`），请与 `/data` 一同备份。

### 登录与账户安全

登录本地账号时，先输入邮箱和密码。若已启用两步验证，再输入验证器当前显示的 6 位动态验证码或一个未使用的恢复码。

本地登录默认有效 12 小时。在可信设备上可勾选**在此浏览器保持登录 30 天**（默认未勾选）。初始化和通过身份提供商（OIDC）登录时创建的会话均为 12 小时。持续使用不会自动续期，重启服务器后仍按原定时间到期。

登录后如果工作台启动失败，可以在错误页面重试或退出登录。

在**设置 → 账户与安全**中可查看本次登录的到期时间。实例允许本地登录时，还可管理本地账号的两步验证和其他浏览器的登录状态。

- **启用两步验证**时，输入当前密码，用验证器扫描新的二维码，输入动态验证码并保存 8 个恢复码。启用或关闭两步验证后，其他浏览器会退出登录，当前浏览器仍按原定时间到期。
- **关闭两步验证、重新生成恢复码或退出其他会话**时，输入当前密码。若已启用两步验证，还需输入新的动态验证码或未使用的恢复码。重新生成后，所有旧恢复码立即失效。

已有 OIDC 用户的实例升级后可继续使用统一登录。如需补建本地管理员，请使用 `reset-local-admin` 命令。仅使用统一登录时，可设置 `MAILX_AUTH_MODE=oidc`。

升级时请同步更新服务端和 Web 静态文件。若浏览器中已打开 MailX，请先刷新页面，再创建管理员或重新生成恢复码。已有管理员可直接登录。

### 通过局域网访问

在同一网络中的设备上打开 `http://<服务器 IP>:8080`，即可添加邮箱、收发邮件和复制文本。初始化、登录和账户安全页面会提示连接未加密。HTTP 下也可保持登录 30 天，请仅在可信的私有网络和设备上使用此选项。密码、验证码和登录 Cookie 均可能被截获。拿到 Cookie 的人可能在会话到期前访问你的邮箱，建议使用 HTTPS。

部分浏览器会限制系统通知。你仍可查看标签页上的未读数量，或通过 HTTPS 访问并授予通知权限。局域网地址和 HTTPS 反向代理可以同时使用。

### NAS 宿主机挂载与 `PUID` / `PGID`

在飞牛 fnOS、群晖、Unraid 等 NAS 上使用宿主机目录挂载时，容器入口脚本会在启动时自动对齐 `/data` 目录权限，然后通过 `gosu` 降权到指定 UID/GID（默认 `10001:10001`）运行服务进程，无需手动 `chown`：

```sh
docker run -d --name mailx \
  -p 8080:8080 \
  -e PUID=1000 -e PGID=1000 \
  -v /vol1/docker/mailx:/data \
  mailx-server:local
```

若使用 `docker run --user <uid>:<gid>` 直接以非 root 用户运行容器，入口脚本会跳过权限调整并直接启动服务进程。

## 环境变量

绝大多数场景保持默认即可。以下变量均为可选项，修改后重建容器生效。

| 变量 | 用途与默认值 |
| --- | --- |
| `PUID`、`PGID` | 容器内运行服务的 UID 与 GID，默认 `10001`。挂载 NAS 宿主机目录时设为对应用户 ID 即可自动对齐权限。 |
| `MAILX_BIND`、`MAILX_BODY_BIND` | 默认主端口监听 `0.0.0.0:8080`。仅在显式设置 `MAILX_BODY_ORIGIN` 开启双域名加固模式时，才额外监听 `MAILX_BODY_BIND`（默认 `0.0.0.0:8081`）。 |
| `MAILX_PUBLIC_ORIGIN`、`MAILX_PUBLIC_ORIGINS` | 可选的显式公网访问源（支持单个或逗号分隔多个，仅填写协议、主机及可选端口）。留空时按请求 `Host` 动态校验同源并自动适配局域网 HTTP、Tailscale 与 HTTPS 反向代理（如飞牛 FN Connect）同时访问。 |
| `MAILX_BODY_ORIGIN` | 可选的独立邮件正文源（用于双域名跨源加固）。留空时默认单端口运行，在主端口 `/body/*` 下通过无 `allow-same-origin` 的不透明沙箱渲染正文。 |
| `MAILX_TRUSTED_PROXIES` | 允许提供 `X-Forwarded-For` / `X-Forwarded-Proto` 的对端 IP 或 CIDR，以逗号分隔，默认信任回环地址。采用最窄范围，并由公网代理覆盖传入的转发头。 |
| `MAILX_DATA_DIR`、`MAILX_STATIC_DIR` | 持久数据和前端构建产物的路径。镜像分别使用 `/data` 和 `/app/static`。 |
| `MAILX_MASTER_KEY_FILE` 或 `MAILX_MASTER_KEY` | 可选的 32 字节主密钥（十六进制、Base64 或 Base64url）。留空时自动生成并保存到 `/data/auth/master.key`；追求密钥与数据分离时，可通过只读 secret 挂载到 `/data` 之外。 |
| `MAILX_AUTH_MODE` | `local`、`oidc` 或 `both`。默认 `local`，配置 OIDC 后默认 `both`。`local` 只创建一个本地管理员账号；当前 `oidc` / `both` 下的多用户自动建号属于过渡行为，计划收敛为单用户外部身份绑定。 |
| `MAILX_OIDC_ISSUER`、`MAILX_OIDC_CLIENT_ID`、`MAILX_OIDC_CLIENT_SECRET_FILE` | HTTPS 签发者、客户端 ID 和可选的客户端密钥文件。也可用 `MAILX_OIDC_CLIENT_SECRET` 直接提供密钥。 |
| `MAILX_OIDC_REDIRECT_URI`、`MAILX_OIDC_SCOPES` | 默认是主站源加 `/api/v1/auth/oidc/callback`，以及 `openid profile email`。 |
| `MAILX_OIDC_PROVIDER_NAME`、`MAILX_OIDC_ROLE_CLAIM`、`MAILX_OIDC_ALLOWED_SUBS` | 界面显示名、可选角色声明及逗号分隔的 subject 允许名单。名单为空时准入该签发者的身份。 |
| `MAILX_MAX_ACTIVE_USERS`、`MAILX_IDLE_EVICT_SECS` | 活跃租户运行时上限与空闲回收阈值，默认 64 个、1800 秒。 |
| `MAILX_REMOTE_MCP_ENABLED`、`MAILX_MCP_OAUTH_MODE` | 默认 `false` 与 `disabled`，`none` 等同禁用。开启远程 MCP 时必须显式选择 `builtin` 或 `external_oidc`。 |
| `MAILX_MCP_OAUTH_SCOPES` | 外部 OIDC 资源权限范围，默认沿用 OIDC scopes。 |
| `MAILX_MCP_OAUTH_DCR_ENABLED`、`MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` | DCR 默认关闭。启用要求远程 MCP、内置 OAuth 和非空的逗号分隔回调主机名单。 |
| `MAILX_ALLOWED_PRIVATE_HOSTS`、`MAILX_ALLOW_PRIVATE_OUTBOUND` | 精确允许访问内网地址的主机名或 IP，以及全局内网访问选项。默认空名单和 `false`。链路本地及已知 EC2 IPv6 元数据地址仍被拦截。 |
| `MAILX_ALLOW_CUSTOM_PROXIES` | 默认 `false`。开启后可使用对应账号或服务配置的可信 SOCKS5 或 HTTP CONNECT 代理，内网代理也需要内网访问授权。 |
| `MAILX_UPDATE_CHECK` | 默认开启。设为 `off` 或 `false` 可关闭服务端的所有对外版本检查（自动与手动），状态保持 `idle`。检查只访问 MailX 的 GitHub / CNB 发布地址，不读取账号凭据或账号代理。 |

### 启用可选访问

要开放远程 MCP，设置 `MAILX_REMOTE_MCP_ENABLED=true` 并显式选择 OAuth 模式。使用 MailX 同意页时选 `builtin`，使用外部身份提供商时配置 OIDC 签发者并选 `external_oidc`。之后在 Web 设置中启用用户自己的 MCP，从 MCP 设置页复制连接地址。

动态客户端注册仅在内置模式下开启。设置 `MAILX_MCP_OAUTH_DCR_ENABLED=true` 并在 `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` 中逐一列出可信客户端的回调主机。每个回调必须使用 HTTPS 或回环 HTTP，主机精确匹配名单，不支持通配符或隐式子域。

使用内网邮件、身份或 AI 服务时，优先在 `MAILX_ALLOWED_PRIVATE_HOSTS` 中逐一列出可信主机。只有允许所有实例用户访问其内网时才打开全局选项。自定义代理需单独开启。Web 账户与安全设置及 MCP 设置会显示实例当前配置。

### 版本更新提示

服务端启动约 5 秒后会检查一次是否有比当前服务端更新的版本，之后运行期间每小时检查一次。检查由服务端进程发起，只读取 MailX 的发布清单（优先 GitHub，失败回退 CNB 镜像），不读取任何账号的凭据或代理，也不会让浏览器直接访问这些地址；失败时静默等待下一轮。发现新版本后，Web 界面标题栏的更新图标会提示，点击可查看更新说明并在新标签页打开 GitHub 的 Release 页面；用户也可以在「设置 → 关于」手动检查更新。

服务端只提示、不自动下载、不自动安装；版本升级仍由实例管理员通过更新容器镜像或服务端程序完成。离线部署或不需要检查时，设置 `MAILX_UPDATE_CHECK=off` 即可关闭全部对外检查（手动检查也会保持 `idle`）。

### 网络兼容

本地 TUN 代理（Clash/Mihomo、sing-box 等）会把 IMAP、SMTP 和远程图片的主机名解析到自己的 fake-IP 网段（`198.18.0.0/15`、`2001:2::/48`）。对这些目标，MailX 接受 fake-IP 地址，但只限以主机名给出的连接：TLS 仍按原主机名验证证书，地址映射不能把连接改到未经验证的对端。目标直接写成 fake-IP 字面地址时仍被拒绝，链路本地和云元数据地址始终拦截。

代理提供 SOCKS5 或 HTTP CONNECT 入口时，推荐把它配置到相应账号或服务上，由代理解析域名，不必依赖 fake-IP 网段。

## 反向代理与可选双域名加固

### 单域名反向代理（推荐多数场景）

只需将一个 HTTPS 域名反代到 `127.0.0.1:8080`，保留 `Host`、`X-Forwarded-Proto` 和 `X-Forwarded-For`，并为实时事件流关闭缓冲。不要记录含临时令牌的 `/body/` URL，也不要移除 MailX 返回的隔离响应头。

#### Caddy

```caddyfile
mail.example.com {
    reverse_proxy 127.0.0.1:8080 {
        header_up X-Forwarded-For {http.request.remote.host}
    }
}
```

#### Nginx

```nginx
server {
    listen 443 ssl;
    server_name mail.example.com;
    ssl_certificate /etc/letsencrypt/live/mail.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/mail.example.com/privkey.pem;
    client_max_body_size 64m;

    location / {
        proxy_pass http://127.0.0.1:8080;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_set_header X-Forwarded-For $remote_addr;
        proxy_buffering off;
        proxy_read_timeout 3600s;
    }
}
```

### 双域名加固模式（可选）

面向公网部署且希望将邮件正文彻底隔离到独立源时，可在环境变量中同时配置 `MAILX_PUBLIC_ORIGIN=https://mail.example.com` 与 `MAILX_BODY_ORIGIN=https://mail-body.example.net`（并映射 `8081` 端口，以及按需通过 `MAILX_MASTER_KEY_FILE` 将主密钥挂载在 `/data` 之外）：

```caddyfile
mail.example.com {
    reverse_proxy 127.0.0.1:8080 {
        header_up X-Forwarded-For {http.request.remote.host}
    }
}

mail-body.example.net {
    log {
        output discard
    }
    reverse_proxy 127.0.0.1:8081
}
```

## 备份与恢复

在容器内使用原数据目录和配套主密钥运行 `/app/mailx-server reset-local-admin --data-dir /data --email <管理员邮箱>`。`--email` 指定今后登录的邮箱。已有本地管理员时，命令会保留原账号的邮件和设置，撤销该管理员的全部网页登录会话，并重新启用两步验证。请用输出的新密钥配置验证器，妥善保存临时密码和新恢复码。

如果实例中还没有本地管理员，命令会创建一个独立的本地账号。若检测到多个本地管理员，命令会停止并提示你核对账号和数据归属。

回退到要求两步验证的旧版前，请先在当前版本中为本地管理员启用两步验证并保存恢复码。

停止 MailX 后复制整个 `/data`，使 SQLite、附件、凭证与自动生成的主密钥处于同一时点。包括 `auth/mailx-auth.sqlite3`、`auth/master.key`（如未外置密钥文件）、各个 `users/<UUID>/mailx.sqlite3`、配对的 `vault.enc` 及 `/data` 下的其余文件。若使用了外置 `MAILX_MASTER_KEY_FILE`，请将其单独备份到受保护位置。SQLite 的 `.backup` 可以在线备份单个数据库，但不包含附件，也不提供整实例快照。避免在写入期间直接拷贝单个数据库文件。

```sh
docker compose -f compose.example.yaml stop mailx
sudo tar -czf mailx-data-backup.tar.gz mailx-data
sudo chmod 0600 mailx-data-backup.tar.gz
docker compose -f compose.example.yaml start mailx
```

恢复时停止目标实例，将归档解压到空数据路径，保留租户目录名称并将认证库、主密钥与租户数据一起恢复。启动后容器会自动对齐数据目录权限；随后核对登录、已知邮件及其附件，并测试邮箱连接。

若仅需在桌面端与自托管实例之间迁移个人邮箱账号、签名、标签与规则，也可直接在设置中的**同步与备份**页导出或恢复 `.mailxbak` 加密备份。

## 构建 amd64 和 arm64 镜像

Docker Buildx 可用仓库中的 Dockerfile 构建两种架构。推送多架构镜像前，确认构建器通过原生节点或模拟支持这两个平台，并登录镜像仓库。将镜像名替换成自己管理的地址。

```sh
docker buildx build --platform linux/amd64,linux/arm64 \
  --tag registry.example.com/team/mailx-server:your-tag --push .
docker buildx imagetools inspect registry.example.com/team/mailx-server:your-tag
# 如需将单架构镜像加载到本地。
docker buildx build --platform linux/arm64 --tag mailx-server:local --load .
```

使用镜像仓库中的镜像时，在 `.env` 设置 `MAILX_IMAGE`，然后执行 `docker compose -f compose.example.yaml pull` 和 `docker compose -f compose.example.yaml up -d --no-build`。
