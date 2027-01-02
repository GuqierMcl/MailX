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

## 恢复通知与回退版本

加密同步和偏好导入可以改变静音规则。外部目标、密文、Web Push 签名身份和浏览器授权保存在实例认证库中，随配对的整卷备份恢复。重启会丢弃内存中的等待、重试和点击关联。恢复连接后按新到邮件继续投递，旧提醒可能只能打开收件箱。

1. 回退前，在「设置 → 服务端 → 外部通知」停用每个目标，在「设置 → 通知」停用本浏览器推送并撤销其他订阅。检查接收端并保留一致的整卷备份。需要清理本地订阅时，先在浏览器中完成退订，再通过网站的 Service Worker 管理入口注销 `/mailx-push.js`。
2. 从备份恢复或试运行旧版时，先隔离副本并限制出站。备份可能包含后来已撤销的授权。确认旧版能打开数据，核对工作台来源、会话、邮箱和每个接收方，仅让一个实例投递。重新升级后逐项确认，发送测试再启用。
3. 主人应急重置会暂停外部通知并撤销旧会话。改密或启停两步验证后，浏览器需重新登记。若通知偏好受损，先修复并复验暂停的目标，单独启用所需渠道。重新选择每个邮箱的验证码提示。

已提交给外部服务的消息仍可能送达。删除 MailX 目标后，按需到接收平台撤销机器人、令牌或设备 key，管理群记录、手机订阅和 ntfy 历史缓存。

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
