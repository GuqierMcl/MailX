---
title: 自托管 MailX Server
description: 零配置单端口启动 MailX Server，完成首次初始化与备份恢复，或按需启用双域名加固部署。
sidebar:
  label: 自托管
---

MailX Server 在自己的电脑或 NAS 上持续收信。你可以从多个浏览器打开同一工作台，连接多个邮箱，用「空间」区分工作与个人邮件。请使用可持久保存数据的本地磁盘。

## 快速开始（零配置单端口）

**首个完成注册的人取得实例所有权。** 先把访问范围限制在部署者本人，使用空数据目录。从旧版测试实例切换时，推荐保留旧卷和配套主密钥，在新卷上重新配置全部设置。切换前按[迁移指南](/zh-CN/docs/self-hosting-migration/)检查仅保存在旧站的数据。

在本机或 NAS 上准备 Docker。请核对发行说明，选择明确支持单主人注册的预构建镜像。若该功能尚未发布，可直接从包含此功能的源码启动。

### 用 Compose 启动

已有预构建镜像时，将 `compose.example.yaml` 放到新的部署目录。在同目录的 `.env` 中设置 `MAILX_IMAGE`，值为已核实的镜像名称及版本或摘要。例如使用本地构建的镜像时，写入 `MAILX_IMAGE=mailx-server:single-owner`。在部署目录运行下列命令。

```sh
docker compose -f compose.example.yaml up -d --no-build
```

从源码启动时，在仓库根目录直接执行下面的命令。首次构建需要下载依赖。两种方式都将数据保存在 Compose 文件旁的 `mailx-data/`。

```sh
docker compose -f compose.example.yaml up -d --build
```

### 用 Docker 启动

也可以直接用 Docker，数据写入名为 `mailx-data` 的卷。下面的命令使用本地镜像，先在仓库根目录运行 `docker build -t mailx-server:single-owner .`。已有预构建镜像时，直接把最后一行换成该镜像的完整名称。

```sh
docker run -d --name mailx --restart unless-stopped \
  -p 8080:8080 -v mailx-data:/data \
  mailx-server:single-owner
```

### 在浏览器完成初始化

1. **创建主人账号**。打开 `http://<你的设备地址>:8080`，填写邮箱地址、可选的显示名称和密码。
2. **设置两步验证**。默认开启两步验证（TOTP）。请用验证器应用扫码，输入 6 位动态验证码并保存 8 个一次性恢复码。也可以取消勾选，稍后在「账户与安全」中开启。
3. **连接邮箱或恢复备份**。注册成功后会自动登录。直接添加并授权邮箱。如果已启用加密同步，可先从右上角打开**设置 → 同步与备份**，连接原同步库取回邮箱配置。使用离线备份时，点击页面下方的**从 `.mailxbak` 备份恢复**。

一个实例供一人使用。主人通过本地密码登录，可添加多个邮箱并使用空间切换视图。容器默认将 32 字节主密钥保存在 `/data/auth/master.key`（权限 `0600`），请与 `/data` 一同备份。 默认只开放主端口，正文在隔离的沙箱内显示。通过「设置 → 服务端」管理访问地址、反代、网络、登录和远程 MCP。页内修改会持久保存。

### 命令行离线预置主人（可选）

如需在开放端口前完成注册，先准备好镜像，暂缓执行 `up`。在可信终端运行以下命令，使用与服务相同的数据卷、主密钥和用户身份。空卷和已经建库但尚未注册的实例都可以使用。

```sh
docker compose -f compose.example.yaml run --rm --no-deps mailx \
  init-owner --email owner@example.com
```

命令成功后会显示一次随机初始密码，请立即保存。自动部署时请挂载仅服务用户可读的密码文件并传入 `--password-file <路径>`。命令只读取 UTF-8 首行，不输出密码。可用 `--display-name` 设置显示名称，用 `--public-origin https://mail.example.com` 指定主站，并为每个可信代理传入一次 `--trusted-proxy <IP 或网段>`。显式提供的代理列表会替换默认的回环地址。

| 退出码 | 含义及处理方式 |
| --- | --- |
| `0` | 已创建主人，可以启动服务。 |
| `3` | 实例通过检查，已有主人的邮箱与输入一致，可以启动服务。命令仍检查输入格式和文件可读性，保留已有密码和设置，不核对密码是否相同。 |
| `1` | 邮箱不匹配、实例被占用、配置无效、密钥或数据异常等。先排除错误再重试。 |
| `2` | 命令参数有误，请检查 `mailx-server --help`。 |

如果 `init-owner` 返回 `1` 并提示权限错误，请检查服务用户能否在 `auth/` 和 `mail/` 中创建文件，能否读写已有数据库和 SQLite 辅助文件（`-wal`、`-shm`、`-journal`）。修复挂载或权限后，在原卷上重试。请保留辅助文件，其中可能有尚未写入主库的数据。

建库后注册仍可能失败。请根据退出码判断是否启动，不能只看 `/data/auth/instance.sqlite3` 是否存在。Kubernetes 的 `initContainers` 可在每次创建 Pod 时用相同镜像、卷、密钥和身份执行以下脚本。请挂载密码文件，并确保旧服务已停止。

```sh
rc=0
/app/entrypoint.sh init-owner --email owner@example.com \
  --password-file /run/secrets/mailx_owner_password || rc=$?
case "$rc" in
  0|3) exit 0 ;;
  *) exit "$rc" ;;
esac
```

使用 Compose 时，确认退出码为 `0` 或 `3` 后运行 `docker compose -f compose.example.yaml up -d`。命令行创建的主人默认未启用两步验证。首次登录后请在**设置 → 账户与安全**修改初始密码并启用两步验证。需要 OIDC 时，在网页中绑定身份。

### 登录与账户安全

本地主人密码在注册、登录、修改和身份复验时都会去掉首尾空白，保留中间空格。新密码去掉首尾空白后须为 8 至 256 个 UTF-8 字节。

登录本地账号时，先输入邮箱和密码。若已启用两步验证，再输入验证器当前显示的 6 位动态验证码或一个未使用的恢复码。

本地登录默认有效 12 小时。在可信设备上可勾选**在此浏览器保持登录 30 天**（默认未勾选）。初始化和通过身份提供商（OIDC）登录时创建的会话均为 12 小时。持续使用不会自动续期，重启服务器后仍按原定时间到期。

登录后如果工作台启动失败，可以在错误页面重试或退出登录。

无论通过本地密码还是 OIDC 登录，都可以在**设置 → 账户与安全**中查看会话到期时间、修改本地密码、管理两步验证和其他浏览器的登录状态。

- **修改本地密码**时，输入当前密码并两次输入新密码。若已启用两步验证，还需输入新的动态验证码或未使用的恢复码。修改成功后，其他会话全部退出，当前会话仍按原定时间到期。
- **启用两步验证**时，输入当前密码，用验证器扫描新的二维码，输入动态验证码并保存 8 个恢复码。启用或关闭两步验证后，其他浏览器会退出登录，当前浏览器仍按原定时间到期。
- **关闭两步验证、重新生成恢复码或退出其他会话**时，输入当前密码。若已启用两步验证，还需输入新的动态验证码或未使用的恢复码。重新生成后，所有旧恢复码立即失效。

### 通过局域网访问

在同一网络中的设备上打开 `http://<服务器 IP>:8080`，即可添加邮箱、收发邮件和复制文本。初始化、登录和账户安全页面会提示连接未加密。HTTP 下也可保持登录 30 天，请仅在可信的私有网络和设备上使用此选项。密码、验证码和登录 Cookie 均可能被截获。拿到 Cookie 的人可能在会话到期前访问你的邮箱，建议使用 HTTPS。

部分浏览器会限制系统通知。你仍可查看标签页上的未读数量，或通过 HTTPS 访问并授予通知权限。局域网地址和 HTTPS 反向代理可以同时使用。

### NAS 宿主机挂载与 `PUID` / `PGID`

容器入口通过 `gosu` 切换到服务用户（默认 `10001:10001`）。服务用户校验输入后，入口脚本才会创建缺失的数据目录或为挂载的空目录设置所有者。已有数据卷需要使用与文件所有者一致的 UID 和 GID。如果容器禁用了 `CHOWN`，请在启动前把空目录的属主设为服务用户。

```sh
docker run -d --name mailx \
  -p 8080:8080 \
  -e PUID=1000 -e PGID=1000 \
  -v /vol1/docker/mailx:/data \
  mailx-server:single-owner
```

若使用 `docker run --user <uid>:<gid>` 直接以非 root 用户运行容器，入口脚本会跳过权限调整并直接启动服务进程。 请预先让该用户有权读写数据目录，并能读取外置密钥。

## 环境变量

以下部署项按需设置，修改后重建容器。`MAILX_BIND` 等服务端选项支持用同名的 `_FILE` 变量指定文本文件，读取第一行并去除首尾空白。文件值优先。主密钥只允许选择一种来源。`PUID`、`PGID` 由容器入口读取，`MAILX_IMAGE` 由 Compose 读取。

| 变量 | 用途与默认值 |
| --- | --- |
| `PUID`、`PGID` | 服务进程的 UID 与 GID，默认均为 `10001`。挂载已有数据目录时使用其所有者的 UID 与 GID。 |
| `MAILX_BIND`、`MAILX_BODY_BIND` | 主站默认监听 `0.0.0.0:8080`。设置 `MAILX_BODY_BIND` 或 `MAILX_BODY_ORIGIN` 会开启独立正文监听器，默认监听 `0.0.0.0:8081`。 |
| `MAILX_BODY_ORIGIN` | 浏览器访问独立正文源的完整地址。仅设置正文监听地址时，默认使用 `http://127.0.0.1:<正文端口>`。跨设备访问时请显式配置浏览器可访问的独立地址。 |
| `MAILX_DATA_DIR`、`MAILX_STATIC_DIR` | 持久数据和前端构建产物的路径。镜像分别使用 `/data` 和 `/app/static`。数据目录或对应文件首行为空白时启动失败。 |
| `MAILX_MASTER_KEY_FILE` 或 `MAILX_MASTER_KEY` | 可选的 32 字节主密钥（十六进制、Base64 或 Base64url）。两项均未设置时自动生成并保存到 `/data/auth/master.key`；追求密钥与数据分离时，可通过只读 secret 挂载到 `/data` 之外。 |

直接运行 `mailx-server` 或 `mailx-server serve` 启动服务。`serve` 不接受额外参数。数据目录优先取 `MAILX_DATA_DIR_FILE` 的首行，再取 `MAILX_DATA_DIR`。本机默认使用当前目录下的 `data`。`init-owner`、`reset-owner` 和 `recover-access` 优先使用 `--data-dir`，后两个命令必须明确给出目录或设置相应环境变量。请避开符号链接和无法解析的 `..`。

数据目录和 `MAILX_DATA_DIR_FILE` 指向的文件都可以有内部空格。如果带首尾空白的路径本身存在，MailX 会报错，以免选错实例。只有原路径不存在时才会去掉首尾空白。

### 外置主密钥与品牌资源

在空卷首次启动前选择密钥来源。外置时，准备一个只含密钥的文件，限制为服务用户可读。在 Compose 的 `volumes` 中启用示例只读挂载，并在 `environment` 中启用 `MAILX_MASTER_KEY_FILE`。后续重建和恢复都要提供同一把密钥。缺少密钥、密钥不匹配或数据目录格式错误时，请检查挂载和备份。

可用 `MAILX_BRAND_NAME`、`MAILX_APP_TITLE`、`MAILX_APP_DESCRIPTION` 设置名称、标题和描述。下面的片段合并到 Compose 的 `mailx` 服务中，保留已有的数据挂载。

```yaml
volumes:
  - ./mailx-data:/data
  - ./brand:/brand:ro
environment:
  MAILX_CUSTOM_STATIC_DIR: /brand
  MAILX_CUSTOM_ICON_URL: /custom/icon.png
```

将图标存为 `brand/icon.png`。主站只提供明确指定的图片。深色图标、Apple 触控图标和分享预览图分别使用 `MAILX_CUSTOM_ICON_DARK_URL`、`MAILX_CUSTOM_APPLE_TOUCH_ICON_URL` 和 `MAILX_CUSTOM_OG_IMAGE_URL`。路径从 `/custom/` 开始，单图上限 16 MiB。

## 在网页中管理服务端

### 绑定 OIDC 身份

1. 使用本地密码登录，在**设置 → 服务端 → 访问地址与反向代理**确认 HTTPS 主站地址。回环地址也可用 HTTP。若身份提供商在内网，先在**网络访问权限**中允许连接相关主机。
2. 在主站打开**设置 → 服务端 → OIDC 统一登录**，复制回调地址，在身份提供商处登记为重定向 URI。应用需支持授权码流程和 PKCE S256。回调地址形如 `https://mail.example.com/api/v1/auth/oidc/callback`。
3. 填写发行方地址、Client ID、显示名称和登录范围（默认 `openid profile email`）。机密客户端填写 Client Secret，公开客户端留空。再次输入本地密码和已启用的第二因素，前往提供商登录。
4. 在五分钟内返回原浏览器，核对发行方和主体后确认。下次在主站登录时，可直接使用本地密码或点击提供商按钮。即使邮箱相同，也只有绑定的主体可以通过该提供商登录。

更换或解除绑定前，请先用本地密码登录。新身份确认前，原绑定继续生效。确认换绑或解绑会结束原身份的 OIDC 会话。若提供商暂时不可用，可直接在登录页使用本地密码。

### 启用远程 MCP

1. 在**设置 → 服务端 → 访问地址与反向代理**确认主站，打开主站的**设置 → 服务端 → 远程 MCP**。默认关闭。选择授权模式，点击**保存远程 MCP**，立即生效。
2. 选择**内置 OAuth**时，可在 MCP 设置中手动创建客户端。需要动态注册（DCR）时，打开**动态客户端注册**，每行填写一个允许的回调主机名或 IP。回调使用 HTTPS，回环地址也支持 HTTP。每个主机都须列出，子域名需单独填写。
3. 选择**外部 OIDC**时，先绑定身份。请让提供商为主站的 `/mcp` 签发 `at+jwt` 访问令牌，包含 `mcp:tools` 范围。若提供商签发不透明令牌，请开启**令牌内省**，填写独立的内省客户端 ID 和密钥。提供商需发布内省端点，并返回已绑定的发行方、主体、资源受众、有效期、作用域及有效的 Bearer 状态。
4. 打开**设置 → MCP**，确认授权范围并开启**授权 MCP 工具**。移入废纸篓需单独授权。两种模式都可以签发个人访问令牌（PAT）。签发后立即复制并妥善保管，随时可从列表吊销。

退出内置模式会使原 OAuth 授权失效。缩小回调名单或关闭 DCR 后，失去许可的动态客户端需重新注册。更改主站或重新确认、解除 OIDC 绑定会关闭外部模式。切回后请重新授权并让客户端建立新会话。

如果客户端提示 `coreNotReady`，请等工作台启动后再连接。如果一直无法连接，请登录网页查看启动状态。启动失败时，可在错误页面重试。原令牌仍有效时，无需重新签发。

### 网络访问权限

在「设置 → 服务端 → 网络访问权限」中，逐行填写允许连接的内网邮件、身份或 AI 服务主机名或 IP。全局内网访问和自定义代理默认关闭。若使用内网 SOCKS5 或 HTTP CONNECT 代理，请单独允许该代理主机，启用自定义代理，并在对应账号或服务中选择它。保存后对新连接生效，已有连接在下次重连时使用新策略。邮件中的远程图片仍受公网地址检查。

### 版本更新提示

服务端启动约 5 秒后会检查一次是否有比当前服务端更新的版本，之后运行期间每小时检查一次。检查由服务端进程发起，只读取 MailX 的发布清单（优先 GitHub，失败回退 CNB 镜像），不读取任何账号的凭据或代理，也不会让浏览器直接访问这些地址；失败时静默等待下一轮。发现新版本后，Web 界面标题栏的更新图标会提示，点击可查看更新说明并在新标签页打开 GitHub 的 Release 页面；用户也可以在「设置 → 关于」手动检查更新。

在「设置 → 服务端」查看运行版本、启动状态、正文源及主密钥是否外置。版本检查默认开启，关闭后立即取消进行中的检查，并停止定时和手动检查。设置在重启后继续生效。若其他浏览器已保存更改，请重新加载设置后再编辑。工作台启动失败时也可从故障页打开服务端设置。安装新版本时，请更新容器镜像或服务端程序。

### 网络兼容

本地 TUN 代理（Clash/Mihomo、sing-box 等）会把 IMAP、SMTP 和远程图片的主机名解析到自己的 fake-IP 网段（`198.18.0.0/15`、`2001:2::/48`）。对这些目标，MailX 接受 fake-IP 地址，但只限以主机名给出的连接：TLS 仍按原主机名验证证书，地址映射不能把连接改到未经验证的对端。目标直接写成 fake-IP 字面地址时仍被拒绝，链路本地和云元数据地址始终拦截。

代理提供 SOCKS5 或 HTTP CONNECT 入口时，推荐把它配置到相应账号或服务上，由代理解析域名，不必依赖 fake-IP 网段。

## 反向代理与可选双域名加固

### 单域名反向代理（推荐多数场景）

将 HTTPS 请求转发到 `127.0.0.1:8080`，保留浏览器的 `Host`（含非默认端口），用实际协议和客户端地址覆盖 `X-Forwarded-Proto`、`X-Forwarded-For`。关闭实时事件流缓冲，保留 MailX 的隔离响应头，避免记录包含临时令牌的 `/body/` 地址。 Web 导入每批最多 100 个文件，整个上传请求上限 64 MiB。拆分文件时为表单字段留出空间，代理端也要允许完整请求。

1. 在「设置 → 服务端 → 访问地址与反向代理」中配置可信反向代理。默认信任回环地址。使用容器网络时，填写服务端看到的代理 IP 或最小必要网段。 如果代理地址显示为 `::ffff:172.18.0.1`，可直接填写该地址，保存后显示为 `172.18.0.1`。
2. 默认自动识别同源请求。需要固定主站时，填写 `https://mail.example.com` 一类的地址，只含协议、主机和可选端口。还要保留局域网入口时，把完整地址逐行加入额外允许的来源。
3. 保存后在新标签页打开确认地址，使用本地密码和已启用的两步验证登录，在五分钟内确认。可在原页面取消。超时或重启后继续使用上次确认的设置。

更换主站会结束进行中的 OIDC 登录并撤销旧资源的 OAuth 授权。请同步修改提供商的回调地址，重新验证登录并为客户端授权。

#### Caddy

```text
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

### 双域名加固模式（可选）

要用独立域名隔离邮件正文，请设置 `MAILX_BODY_ORIGIN=https://mail-body.example.net` 并向代理映射端口 `8081`。启动后在网页中确认 `https://mail.example.com` 为主站。主站和额外允许的来源都要与正文源不同。为正文使用独立主机名，仅转发至正文监听器。在服务端设置中登记可信代理地址，由代理覆盖 `X-Forwarded-Proto`。

```text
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

### 升级已有的单主人实例

先停机备份整个实例和配套密钥。若主站、额外来源或正文地址使用了端口 `0`，请先在原版本改为实际端口并确认能访问，再升级。新版无法打开保存了这类主站或额外来源的配置，`recover-access` 也会拒绝打开。若数据目录名或 `MAILX_DATA_DIR_FILE` 指向的文件名本身含首尾空白，请在停机时重命名，并更新挂载和环境变量。

主人邮箱须为 ASCII 地址。`@` 前的部分不能以点开头或结尾，也不能有连续的点。域名的每一段只能包含字母、数字和连字符，且不能以连字符开头或结尾。若原邮箱不符合规则，或旧密码首尾的空白是密码的一部分，请在升级前修改凭据。无法登录时，可按下节使用 `reset-owner` 指定有效邮箱并重置密码。重置会撤销全部 Web 会话并重新设置两步验证。

### 恢复主人登录

在可信终端对已注册的实例执行恢复命令。以下示例适用于正在运行的 Compose 服务，请将邮箱替换成今后的登录地址。使用 Docker 命令启动时，将 `docker compose -f compose.example.yaml exec mailx` 换成 `docker exec mailx`。

```sh
docker compose -f compose.example.yaml exec mailx /app/entrypoint.sh reset-owner --email owner@example.com
```

命令使用当前数据目录和配套主密钥，撤销全部 Web 会话，重置本地密码并启用两步验证。保存一次性显示的临时密码和恢复码，用输出的密钥配置验证器。登录后在**设置 → 账户与安全 → 修改本地密码**中更换临时密码。

重置会暂停 OIDC 绑定，取消进行中的 OIDC 登录和绑定。如果远程 MCP 使用外部 OIDC，重置还会关闭该入口并清除令牌内省凭据。在**设置 → 服务端**重新验证绑定后，按需重新配置并开启远程 MCP。个人访问令牌和内置 OAuth 授权会保留，请逐项核查并撤销不再需要的访问。

如果服务因主人凭据损坏无法启动，先停止服务，再用相同的配置、挂载和镜像运行 `docker compose -f compose.example.yaml run --rm --no-deps mailx reset-owner --email owner@example.com`。成功后重新启动服务。若提示邮件库迁移记录损坏，请先恢复配套的完整备份。

### 恢复工作台访问地址

已确认的域名失效或反代配置导致工作台无法访问时，在部署主机上停机恢复。先备份整个实例。以下示例使用浏览器所在设备的回环端口 8080。远程部署时可通过 SSH 本地端口转发连接主机上的 MailX，将示例端口改为转发的本地端口。使用原来的 Compose 项目、镜像和主密钥。

```sh
docker compose -f compose.example.yaml stop mailx
docker compose -f compose.example.yaml run --rm --no-deps mailx recover-access --origin http://127.0.0.1:8080
docker compose -f compose.example.yaml start mailx
```

命令只接受 HTTP 回环地址，清除额外地址和可信代理，暂停 OIDC 登录，关闭远程 MCP，并撤销内置 OAuth 授权码和令牌。请限制恢复期间的端口访问。打开指定地址，用本地账号登录，在**设置 → 服务端**中配置新主站。如果新主站通过 HTTPS 反代访问，请先让代理覆盖 `X-Forwarded-Proto`，再将代理的直连地址与新主站一起保存，在新地址登录并确认。按需重新验证 OIDC、启用远程 MCP 并为客户端重新授权。

### 备份和恢复整个实例

停止 MailX 后复制整个 `/data`。备份需包含 `auth/instance.lock`、`auth/instance.sqlite3`、自动生成的 `auth/master.key`、`mail/mailx-<uuid>.sqlite3`、`mail/vault.enc`、设置和附件。`<uuid>` 是实例标识。保留数据库及其伴随文件的原名，恢复时使用同一时点的完整备份。使用外置主密钥时，单独将密钥备份到安全位置。服务会在打开实例前校验目录布局和密钥配对。

使用 Compose 默认目录时，在部署目录中执行以下命令。每次备份使用新的文件名，检查归档可读后再妥善保存。

```sh
docker compose -f compose.example.yaml stop mailx
umask 077
sudo tar -czf - mailx-data > mailx-data-backup.tar.gz
docker compose -f compose.example.yaml start mailx
```

使用 Docker 命名卷时，先用 `docker stop mailx` 停机，通过卷备份工具完整归档 `mailx-data`，再用 `docker start mailx` 启动。

同版本恢复时，先停止目标实例，将完整归档解压到新的空目录，确保挂载后直接得到 `/data/auth` 和 `/data/mail`，按配置的 UID 和 GID 恢复所有权。使用外置主密钥时提供与数据配对的密钥。启动后核对登录、已知邮件及其附件，并测试邮箱连接。

在桌面端与自托管实例之间复用邮箱配置、签名和规则，可在**设置 → 同步与备份**连接同一加密同步库，或使用 `.mailxbak` 离线备份。旧版数据卷与新版布局不兼容，切换步骤见[迁移指南](/zh-CN/docs/self-hosting-migration/)。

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
