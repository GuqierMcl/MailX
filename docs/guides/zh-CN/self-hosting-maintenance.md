---
title: 备份、升级与恢复
description: 更新 MailX Server 镜像、停机备份与恢复数据卷，以及重置密码和恢复访问地址。
sidebar:
  label: 备份、升级与恢复
---

## 更新服务端版本

服务端默认每小时检查一次新版本，有更新时会在界面标题栏提示（可在 **设置 → 服务端** 关闭检查）。升级前建议先备份数据目录，再在 `compose.yml` 所在目录拉取新镜像并重启：

```sh
docker compose pull
docker compose up -d
```

邮件库升级会保留原有的固定原文、普通本地邮件和 POP3 原件。旧的按文件夹离线设置不会开启自动备份。升级后到 **设置 → 邮件存储与备份** 核对覆盖范围并选择需要备份的文件夹。要退回旧版本，请停机后使用升级前的完整数据目录及配套主密钥。旧程序会拒绝新版邮件库，切换镜像无法还原升级后的写入。

## 备份与恢复整个实例

备份前请先停止服务，将整个 `/data` 目录（包含 `auth/`、`mail/` 以及自动生成的 `auth/master.key`）一次性完整归档；如使用外置主密钥文件，请单独妥善备份：

```sh
docker compose stop mailx
umask 077
sudo tar -czf mailx-data-backup.tar.gz mailx-data
docker compose start mailx
```

**恢复步骤**：停止目标实例，将归档完整解压到新的空目录（确保挂载后容器内直接可见 `/data/auth` 与 `/data/mail`，且属主与服务 UID/GID 一致），挂载配对主密钥后执行 `docker compose up -d`。

:::tip[与桌面端共享配置]
如果只需在桌面端和自托管端之间复用邮箱账号、签名、模板和规则，无需整卷迁移——直接在 **设置 → 同步与备份** 连接同一端到端加密同步库，或导出 / 导入 `.mailxbak` 文件即可。
:::

## 应急恢复命令

以下维护命令需在部署主机的可信终端执行。直接用 `docker run` 部署时，将 `docker compose exec mailx` 替换为 `docker exec mailx`。

### 重置主人密码与两步验证

忘记本地密码或丢失两步验证设备时，对运行中的容器执行：

```sh
docker compose exec mailx /app/entrypoint.sh reset-owner --email owner@example.com
```

- 命令会撤销全部已登录会话、打印一次临时密码并重新初始化两步验证，同时暂停 OIDC 绑定（外部 OIDC 模式的远程 MCP 会随之关闭）。
- 请立即保存临时密码和恢复码，登录后前往 **设置 → 账户与安全** 更换密码。
- 若服务处于停机状态，改为执行 `docker compose run --rm --no-deps mailx reset-owner --email owner@example.com`。

### 恢复工作台访问地址

主站域名失效或反向代理配置错误导致无法打开工作台时，先停机并将主站重置回本机回环地址：

```sh
docker compose stop mailx
docker compose run --rm --no-deps mailx recover-access --origin http://127.0.0.1:8080
docker compose start mailx
```

命令会清空额外来源与可信代理、暂停 OIDC 并关闭远程 MCP。请在本机或通过 SSH 端口转发打开 `http://127.0.0.1:8080` 登录后，进入 **设置 → 服务端** 重新配置新域名。

## 进阶部署运维

### 离线预置主人账号

如需在开放端口前完成主人注册（例如自动化脚本或 Kubernetes `initContainers`），在首次 `up` 之前运行：

```sh
docker compose run --rm --no-deps mailx init-owner --email owner@example.com
```

- 首次创建返回退出码 `0` 并输出一次随机初始密码（自动化部署可挂载密码文件并传 `--password-file <路径>`，还可附带 `--public-origin` 与 `--trusted-proxy`）。
- 已有同邮箱主人时幂等校验通过并返回 `3`（不改动原密码和设置）；配置异常或邮箱不匹配返回 `1` 或 `2`，此时请勿启动服务。
- 命令行创建的主人默认未启用两步验证，首次登录后请修改密码并开启两步验证。

### 自建多架构镜像

如需自行构建并推送 `linux/amd64` 与 `linux/arm64` 镜像，可在仓库根目录执行：

```sh
docker buildx build --platform linux/amd64,linux/arm64 \
  --tag registry.example.com/team/mailx-server:custom --push .
```
