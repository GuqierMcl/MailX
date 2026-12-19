---
title: 自托管 MailX Server
description: 构建并运行 MailX Server，配置两个 HTTPS 源，备份和恢复实例数据。
sidebar:
  label: 自托管
---

MailX Server 为多个用户提供浏览器工作台，每位用户拥有各自的邮件存储（含服务端持久化的本地文件夹、`.eml`/`.mbox` 上传导入与 `.eml`/`.mbox` 流式导出，单次上传最多 100 个文件、总大小不超过 64 MiB，注意 Nginx/Caddy 反代请求体上限同步放行至 64 MiB 以上）。请在具备持久本地存储的机器上运行一个实例，并配置两个 HTTPS 源，分别用于工作台和隔离的邮件正文。

## 使用 Compose 部署

在 Linux 宿主机的仓库根目录准备挂载路径。容器以 UID 和 GID 10001 运行。主密钥只生成一次，并另存一份受保护的备份。

```sh
umask 077
mkdir -p mailx-data secrets
(set -C; openssl rand -hex 32 > secrets/mailx-master-key)
sudo chown 10001:10001 mailx-data secrets/mailx-master-key
sudo chmod 0400 secrets/mailx-master-key
```

在 `compose.example.yaml` 同目录创建 `.env`，填写两个源和容器实际看到的代理对端地址。下方地址是示例，请替换为真实值。代理运行在宿主机时，对端可能是 Docker 网桥网关。只在反向代理对外开放 80 和 443。

```dotenv
MAILX_PUBLIC_ORIGIN=https://mail.example.com
MAILX_BODY_ORIGIN=https://mail-body.example.net
MAILX_TRUSTED_PROXIES=172.17.0.1/32
```

```sh
docker compose -f compose.example.yaml up -d --build
docker compose -f compose.example.yaml ps
docker compose -f compose.example.yaml exec mailx cat /data/auth/local-setup.token
```

开启本地登录时，在工作台初始化页输入一次性令牌，并保存 TOTP 恢复码。本地模式只创建一个管理员账号：令牌用掉后无法再添加本地账号，多用户托管需要使用 OIDC。使用 OIDC 时，在身份提供商登记 `https://mail.example.com/api/v1/auth/oidc/callback`，配置签发者和客户端 ID。下列变量可添加到 `mailx` 服务的 `environment`，修改后重新创建容器。

## 环境变量

| 变量 | 用途与默认值 |
| --- | --- |
| `MAILX_BIND`、`MAILX_BODY_BIND` | 默认分别监听 `0.0.0.0:8080` 和 `0.0.0.0:8081`。Compose 将两个端口映射到宿主机回环地址。 |
| `MAILX_PUBLIC_ORIGIN`、`MAILX_BODY_ORIGIN` | 两个不同的公网 HTTPS 源，只填写协议、主机及可选端口。二进制默认使用 HTTP 回环地址和监听端口。 |
| `MAILX_TRUSTED_PROXIES` | 允许提供 `X-Forwarded-For` 的对端 IP 或 CIDR，以逗号分隔，默认信任回环地址。采用最窄范围，并由公网代理覆盖传入的转发头。 |
| `MAILX_DATA_DIR`、`MAILX_STATIC_DIR` | 持久数据和前端构建产物的路径。镜像分别使用 `/data` 和 `/app/static`。 |
| `MAILX_MASTER_KEY_FILE` 或 `MAILX_MASTER_KEY` | 必填的 32 字节主密钥，支持十六进制、Base64 或 Base64url。文件方式从 `/data` 之外挂载的只读 secret 读取。 |
| `MAILX_AUTH_MODE` | `local`、`oidc` 或 `both`。默认 `local`，配置 OIDC 后默认 `both`。`local` 只创建一个管理员账号，之后无法再创建本地账号；多用户托管需要 OIDC。 |
| `MAILX_OIDC_ISSUER`、`MAILX_OIDC_CLIENT_ID`、`MAILX_OIDC_CLIENT_SECRET_FILE` | HTTPS 签发者、客户端 ID 和可选的客户端密钥文件。也可用 `MAILX_OIDC_CLIENT_SECRET` 直接提供密钥。 |
| `MAILX_OIDC_REDIRECT_URI`、`MAILX_OIDC_SCOPES` | 默认是主站源加 `/api/v1/auth/oidc/callback`，以及 `openid profile email`。 |
| `MAILX_OIDC_PROVIDER_NAME`、`MAILX_OIDC_ROLE_CLAIM`、`MAILX_OIDC_ALLOWED_SUBS` | 界面显示名、可选角色声明及逗号分隔的 subject 允许名单。名单为空时准入该签发者的身份。 |
| `MAILX_MAX_ACTIVE_USERS`、`MAILX_IDLE_EVICT_SECS` | 活跃租户运行时上限与空闲回收阈值，默认 64 个、1800 秒。 |
| `MAILX_REMOTE_MCP_ENABLED`、`MAILX_MCP_OAUTH_MODE` | 默认 `false` 与 `disabled`，`none` 等同禁用。开启远程 MCP 时必须显式选择 `builtin` 或 `external_oidc`。 |
| `MAILX_MCP_OAUTH_SCOPES` | 外部 OIDC 资源权限范围，默认沿用 OIDC scopes。 |
| `MAILX_MCP_OAUTH_DCR_ENABLED`、`MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` | DCR 默认关闭。启用要求远程 MCP、内置 OAuth 和非空的逗号分隔回调主机名单。 |
| `MAILX_ALLOWED_PRIVATE_HOSTS`、`MAILX_ALLOW_PRIVATE_OUTBOUND` | 精确允许访问内网地址的主机名或 IP，以及全局内网访问选项。默认空名单和 `false`。链路本地及已知 EC2 IPv6 元数据地址仍被拦截。 |
| `MAILX_ALLOW_CUSTOM_PROXIES` | 默认 `false`。开启后可使用对应账号或服务配置的可信 SOCKS5 或 HTTP CONNECT 代理，内网代理也需要内网访问授权。 |
| `MAILX_BRAND_NAME`、`MAILX_APP_TITLE`、`MAILX_APP_DESCRIPTION` | 可选的实例品牌名（用于登录页、授权同意页、标题栏及 TOTP 签发者）、浏览器标签页标题（默认回退为品牌名）与页面描述。 |
| `MAILX_CUSTOM_STATIC_DIR` | 可选的只读静态目录，映射到主站 `/custom/*`（建议以 `:ro` 挂载），供同源自定义图标与预览图使用。 |
| `MAILX_CUSTOM_ICON_URL`、`MAILX_CUSTOM_ICON_DARK_URL`、`MAILX_CUSTOM_APPLE_TOUCH_ICON_URL`、`MAILX_CUSTOM_OG_IMAGE_URL` | 可选的同源 `/custom/*` 图片路径（如 `/custom/icon.webp`），须配合 `MAILX_CUSTOM_STATIC_DIR` 使用；启动时自动按文件内容附加 `?v=` 哈希指纹以支持不可变长缓存。 |
| `MAILX_CUSTOM_LAUNCHER_LINKS` | 可选的套件导航 JSON 数组（最多 12 项，每项含 `name`、`url` 及可选 `description` / `descriptionEn`，`url` 仅限 HTTPS 或本机回环），在登录页与标题栏渲染应用切换面板。 |

### 启用可选访问

要开放远程 MCP，设置 `MAILX_REMOTE_MCP_ENABLED=true` 并显式选择 OAuth 模式。使用 MailX 同意页时选 `builtin`，使用外部身份提供商时配置 OIDC 签发者并选 `external_oidc`。之后在 Web 设置中启用用户自己的 MCP，从 MCP 设置页复制连接地址。

动态客户端注册仅在内置模式下开启。设置 `MAILX_MCP_OAUTH_DCR_ENABLED=true` 并在 `MAILX_MCP_OAUTH_DCR_ALLOWED_HOSTS` 中逐一列出可信客户端的回调主机。每个回调必须使用 HTTPS 或回环 HTTP，主机精确匹配名单，不支持通配符或隐式子域。

使用内网邮件、身份或 AI 服务时，优先在 `MAILX_ALLOWED_PRIVATE_HOSTS` 中逐一列出可信主机。只有允许所有实例用户访问其内网时才打开全局选项。自定义代理需单独开启。Web 账户与安全设置及 MCP 设置会显示实例当前配置。

### 网络兼容

本地 TUN 代理（Clash/Mihomo、sing-box 等）会把 IMAP、SMTP 和远程图片的主机名解析到自己的 fake-IP 网段（`198.18.0.0/15`、`2001:2::/48`）。对这些目标，MailX 接受 fake-IP 地址，但只限以主机名给出的连接：TLS 仍按原主机名验证证书，地址映射不能把连接改到未经验证的对端。目标直接写成 fake-IP 字面地址时仍被拒绝，链路本地和云元数据地址始终拦截。

代理提供 SOCKS5 或 HTTP CONNECT 入口时，推荐把它配置到相应账号或服务上，由代理解析域名，不必依赖 fake-IP 网段。

## 配置两个 HTTPS 源

将两个 DNS 名称指向反向代理，并分别转发到各自的端口。不要跨源共享 Cookie、记录含临时令牌的正文 URL，或移除 MailX 设置的隔离响应头。两站均使用 HTTPS，并保留转发请求的主机和协议。

### Caddy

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

### Nginx

通过证书管理工具为两个域名准备证书。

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

server {
    listen 443 ssl;
    server_name mail-body.example.net;
    ssl_certificate /etc/letsencrypt/live/mail-body.example.net/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/mail-body.example.net/privkey.pem;
    access_log off;

    location / {
        proxy_pass http://127.0.0.1:8081;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-Proto https;
    }
}
```

## 备份与恢复

停止 MailX 后复制整个 `/data`，使 SQLite、附件和凭证处于同一时点。包括 `auth/mailx-auth.sqlite3`、各个 `users/<UUID>/mailx.sqlite3`、配对的 `vault.enc` 及 `/data` 下的其余文件。将与数据配对的主密钥备份到另一处受保护位置。SQLite 的 `.backup` 可以在线备份单个数据库，但不包含附件，也不提供整实例快照。避免在写入期间直接拷贝单个数据库文件。

```sh
docker compose -f compose.example.yaml stop mailx
sudo tar -czf mailx-data-backup.tar.gz mailx-data
sudo chmod 0600 mailx-data-backup.tar.gz
docker compose -f compose.example.yaml start mailx
```

恢复时停止目标实例，将归档解压到空数据路径，恢复 UID/GID 10001 的所有权，并挂载与归档配对的主密钥。保留租户目录名称，将认证库与租户数据一起恢复。启动后核对登录、已知邮件及其附件，并测试邮箱连接。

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
