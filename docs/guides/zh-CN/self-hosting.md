---
title: 快速部署
description: 用 Docker Compose 零配置启动个人自托管 MailX Server，并在浏览器中完成初始化。
sidebar:
  label: 快速部署
---

MailX Server 可以运行在你的服务器或 NAS 上持续收信。你可以从多个浏览器打开同一工作台，连接多个邮箱，并用「空间」区分个人与工作邮件。每个实例仅供一人使用，请挂载可持久保存数据的本地磁盘。

:::caution[首次启动前]
**首个完成注册的人成为实例主人。** 请先将端口访问限制在你本人，并使用空数据目录。如需从早期多用户测试版切换，请看[从旧测试版迁移](/zh-CN/docs/self-hosting-migration/)。
:::

## 用 Docker Compose 启动（推荐）

将仓库根目录的 [`compose.yml`](https://github.com/GuqierMcl/MailX/blob/main/compose.yml) 下载到独立部署目录，运行以下命令即可拉取官方镜像（默认 `ghcr.io/guqiermcl/mailx-server:latest`）并启动，数据保存在同目录的 `mailx-data/`：

```sh
docker compose up -d
```

- **固定镜像版本**：在同目录新建 `.env` 文件，写入 `MAILX_IMAGE=ghcr.io/guqiermcl/mailx-server:<版本号>`（例如 `0.10`）。
- **中国大陆镜像源（CNB）**：如拉取 `ghcr.io` 较慢，可在同目录 `.env` 中写入 `MAILX_IMAGE=docker.cnb.cool/nieex/mailx/mailx-server:latest`（同样支持固定版本号，免登录直拉）。
- **从源码构建**：在仓库根目录取消 `compose.yml` 中的 `# build: .` 注释，运行 `docker compose up -d --build`。

## 用 Docker 命令启动

也可以直接用 `docker run` 启动，数据写入名为 `mailx-data` 的数据卷（中国大陆可将最后一行替换为 `docker.cnb.cool/nieex/mailx/mailx-server:latest`）：

```sh
docker run -d --name mailx --restart unless-stopped \
  -p 8080:8080 -v mailx-data:/data \
  ghcr.io/guqiermcl/mailx-server:latest
```

## 在浏览器完成初始化

1. **创建主人账号**：打开 `http://<设备地址>:8080`，填写登录邮箱、可选显示名称和密码（8–256 字节）。
2. **开启两步验证**：建议保留默认勾选的两步验证（TOTP），用验证器应用扫码输入 6 位动态码，并保存 8 个一次性恢复码。
3. **连接邮箱或恢复配置**：注册后会自动登录，可直接添加邮箱；如已使用端到端加密同步，可在右上角打开 **设置 → 同步与备份** 取回邮箱配置，或在页面下方导入 `.mailxbak` 离线备份。

容器默认自动在 `/data/auth/master.key` 生成主密钥（权限 `0600`），备份实例时请连同 `/data` 一起保存。

## NAS 目录挂载与权限

容器默认以 `10001:10001` 运行。挂载宿主机已有目录时，传入目录所有者的 `PUID` 和 `PGID`：

```sh
docker run -d --name mailx --restart unless-stopped \
  -p 8080:8080 \
  -e PUID=1000 -e PGID=1000 \
  -v /vol1/docker/mailx:/data \
  ghcr.io/guqiermcl/mailx-server:latest
```

如果使用 `docker run --user <uid>:<gid>` 启动，请预先为该用户授予数据目录读写权限。

## 常用环境变量

修改环境变量后重建容器生效。所有 `MAILX_*` 服务端变量均支持同名的 `*_FILE` 变量（读取文件首行，适合 Docker Secrets）。

| 变量 | 用途与默认值 |
| --- | --- |
| `PUID`、`PGID` | 容器内服务进程的 UID 与 GID，默认 `10001`。 |
| `MAILX_BIND` | 主站监听地址，默认 `0.0.0.0:8080`。 |
| `MAILX_DATA_DIR` | 持久化数据目录，容器内默认 `/data`（本机原生运行默认 `./data`）。 |
| `MAILX_EXPORT_DIR` | 可选的附件转存根目录，容器内默认 `/exports`。 |
| `MAILX_MASTER_KEY_FILE` / `MAILX_MASTER_KEY` | 可选的 32 字节外置主密钥（十六进制或 Base64）；未设置时自动保存在 `/data/auth/master.key`。 |
| `MAILX_BODY_ORIGIN`、`MAILX_BODY_BIND` | 可选的双域名正文隔离地址与监听端口（默认 `0.0.0.0:8081`）。 |

如需自定义名称或图标，可额外配置 `MAILX_BRAND_NAME`、`MAILX_APP_TITLE`、`MAILX_CUSTOM_STATIC_DIR`（只读挂载目录）与 `MAILX_CUSTOM_ICON_URL`（以 `/custom/` 开头）。

## 下一步

- [反向代理与访问安全](/zh-CN/docs/self-hosting-access/)：配置 HTTPS 域名、管理登录会话、绑定 OIDC 与开启远程 MCP。
- [服务器附件转存](/zh-CN/docs/self-hosting-export/)：将邮件附件一键直接保存到服务器磁盘或 NAS 共享目录。
- [备份、升级与恢复](/zh-CN/docs/self-hosting-maintenance/)：更新版本、整卷备份恢复以及应急重置命令。
