---
title: 迁移自托管实例
description: 用空卷部署单用户版 MailX Server，重新配置或同步邮箱账号，按需手动迁移本地邮件并保留回退方案。
sidebar:
  label: 从旧测试版迁移
---

:::note
本页**仅适用于早期多用户测试版（0.9.x 测试实例）**向单主人架构切换。全新部署请直接阅读[快速部署](/zh-CN/docs/self-hosting/)，同版本日常备份与恢复请看[备份、升级与恢复](/zh-CN/docs/self-hosting-maintenance/)。
:::

从测试期的旧版 MailX Server 切换到单用户版时，**推荐使用空卷全新部署，在新版重新配置所有设置**。旧版按用户保存数据，新版将邮件库和凭据绑定到实例。即使旧站只有一人使用，新版也会拒绝直接打开旧卷。同版本备份请使用[整卷恢复流程](/zh-CN/docs/self-hosting-maintenance/#备份与恢复整个实例)。

**每位原用户使用一个独立的新实例。** 多个邮箱和空间可放在同一人的工作台中。每个实例都要有独立的持久卷、主密钥和访问地址。保留旧实例，直到所有人都核对完毕。

## 推荐方案：重新配置新实例

1. **检查旧站的数据。** 使用 POP3 时，在最后一次收信前先[暂停收信并核对删信策略](#1-盘点并冻结旧实例)。在邮箱服务商处核对邮件和附件。按需[导出本地文件夹、仅在旧站留存的 POP3 邮件和 OpenPGP 私钥](#3-按文件夹归档邮件)。如有本机已发送副本，先记录旧用户 ID，停机后[从备份中提取](#4-备份原实例)。先处理草稿、发件箱和待写回操作，确认投递结果。需要保留的提醒和本机归档状态请另行记录。
2. **准备切换。** 如果打算复用邮箱配置，先按下方说明完成旧站同步。停止旧实例，保留旧镜像、启动配置、同一时点的完整旧卷及配套主密钥，以便回退。
3. **重新设置服务端。** 启动前限制注册入口。需要代理或使用 POP3 时，先[限制出站访问](#5-用空卷创建新实例)。按[自托管指南](/zh-CN/docs/self-hosting/)用新目录和空卷部署。先注册本地主人账号，原来仅用 OIDC 的用户也要完成这一步。重新设置主站、可信反代、网络权限和代理，按需启用两步验证、绑定 OIDC 和授权远程 MCP。
4. **连接邮箱。** 逐个添加并授权原来的邮箱，或按下方说明取回邮箱配置。保持出站限制，按需[核对路由、服务器副本和删信策略](#6-恢复配置邮件和授权)后再允许收信。
5. **核对邮件。** MailX 从 IMAP 或 Exchange 服务商按同步范围重新拉取仍在服务器上的邮件。需要更早的邮件时，打开对应文件夹并选择**加载更早**。核对最近收发、历史邮件和附件，确认本地邮件已补齐，再[切换或回退](#7-验收切换和回退)。

### 可选：用「同步与备份」取回邮箱配置

在旧站打开**设置 → 同步与备份**，连接自己的加密同步库，勾选需要的分类并点**立即同步**。确认同步成功，记下存储位置和同步路径，妥善保存同步密码。多人使用的旧站请为每人使用独立的同步库。

若同步库位于内网，先在**设置 → 服务端 → 网络访问权限**允许对应主机。在新版首次添加邮箱的页面打开**设置 → 同步与备份**，连接同一存储位置和路径。测试连接，确认找到已有同步库，再用原同步密码解锁。若本机还没有邮箱，解锁后会直接合并所选配置。已有邮箱时先核对合并预览。可取回的内容包括邮箱账号、签名、模板和规则。邮箱密码默认不同步，按提示补填，OAuth 邮箱需要重新授权。

加密同步只传递所选的个人配置。实例登录、服务端设置、邮件正文、草稿和发件队列均不随同步库迁移。

## 备选方案：手动迁移

需要离线转移配置或保留本地邮件时，按下面的步骤导出和恢复。`.mailxbak` 保存个人配置，邮件另行导出。仅需补回本地邮件时，可跳过配置备份和导入。

### 1. 盘点并冻结旧实例

1. 记录旧镜像的版本和摘要、启动参数、挂载目录、文件所有者和主密钥来源。逐项记录应用默认路由、账号与服务的专用代理、端口和认证方式，另存所需凭据。保留原登录方式、验证器和未用的恢复码。逐人登录旧站，在同一浏览器打开 `/api/v1/auth/session`，只抄录自己的 `data.user.id`，供第 4 步定位旧卷。
2. 按用户记录每个邮箱、文件夹、邮件数、最后收信时间、规则、提醒和待处理任务。完成或另存草稿，核对发件箱、待写回操作和已发送记录。结果未知的投递先向收件方或邮件服务核实，再决定是否补发。
3. 停止编辑和新发送。**在最后一次收信前**，先在网络侧暂停旧实例对 POP3 邮箱的访问。记录各账号原来的服务器副本策略、保留天数、本机删除联动和首次同步选项。将**服务器副本**改为**保留在服务器**，核对联动删除已关闭。保存设置可能立即重连。确认生效后再允许最后一次收信。
4. 让需要归档的在线邮件下载完整正文和附件，最后刷新一次邮箱，等待同步和写回完成。记下最后一封的时间与邮件标识，核对盘点以来的新增邮件。
5. 在网络侧阻断旧实例到邮件服务的连接，包括经代理的连接，保留工作台和登录所需的访问。再次核对最后增量，标出仅在旧工作台留存的 POP3 邮件和「已发送」中的本机副本。

**旧站仅用 OIDC 登录时**，保留原站点地址、回调、身份提供商和客户端配置，逐人验证登录和导出。隔离副本若需登录，也要让浏览器和副本能完成原提供商的回调与令牌交换。若原身份无法登录，先恢复登录条件并核对用户 ID，再继续切换。0.9.13 的 `reset-local-admin` 只处理本地管理员。新建管理员或使用相同邮箱都无法接管原 OIDC 用户的工作台。

### 2. 逐人导出加密配置

进入**设置 → 同步与备份**，导出 `.mailxbak`，单独保管**本次导出设置的备份密码**。云同步库的 24 词恢复密钥只适用于相应的同步库。核对邮箱账号、别名、签名、模板、标签、规则和偏好，记录需要重新确认的网络权限和明文连接。

**必须经代理连接或有 POP3 账号时**，导出时取消勾选**同时包含非 OAuth 邮箱密码与 API 密钥**。手动备份不带网络路由，新导入的账号跟随目标实例的应用默认路由。导入会应用文件中已有的凭据，后台收信可能随即启动。若预览显示**包含已加密的敏感凭据记录**，取消导入，回旧站重新导出。

停用旧实例前，在**同步与备份**中选择刚导出的文件，用本次备份密码打开导入预览，核对内容后取消。Web 端整个上传请求上限为 64 MiB，包括表单字段。若备份接近上限或预览失败，先检查密码、文件和代理限制。对于超限文件，请另存大型模板附件并记录对应关系。仅保存在旧实例中的附件可按第 4 步从停机备份副本取回。按第 4 步保留完整旧卷，在隔离的旧版副本中移除已另存的大附件，重新导出并验证预览。保留原备份，恢复后重新添加附件。`.mailxbak` 必须作为完整文件导入。

配置备份不包含邮件正文、草稿、发件队列、实例访问配置或可复用的 OAuth 登录令牌。另存服务端设置、OIDC 回调、MCP 客户端及授权范围清单，准备重新授权。

### 3. 按文件夹归档邮件

- 在**设置 → 本地文件夹**中将本地文件夹导出为 `.mbox`。在线文件夹可在侧栏右键选择**导出为 mbox…**。核对导出结果中的跳过原因。对仍需联网补齐的邮件，在受控恢复连接后重新执行最后一次同步、冻结和增量核对。
- 普通邮件可在更多菜单中选择**保存为 .eml…**。0.9.13 的文件夹导出只收录常规邮件记录，本机已发送副本也无法通过单封导出取回。按账号单独清点这些副本，记下时间、主题和邮件标识，停机后按第 4 步提取。
- 单独导出需要的 [OpenPGP 私钥](/zh-CN/docs/settings/#openpgp-密钥)，另存保护口令。抽查关键邮件的附件及解密结果。
- 按文件夹核对总数和最后一封。保留原件。Web 每批最多 100 个文件，整个请求上限 64 MiB，需给表单留出空间。用支持 mbox 的工具按完整邮件拆分大文件，避免按字节切断 MIME 正文或附件。单封超限时另存原件，在例外清单记录来源、标识和处理方式。

### 4. 备份原实例

等全部用户完成导出，停止旧实例。保存同一时点的完整数据卷、配套主密钥、旧镜像及启动配置。外置密钥要单独备份。检查归档可读，保留旧卷原件。用另一份副本和原镜像在隔离网络验证登录及本地邮件，限制收发和云同步，随后停机。

#### 从 0.9.13 停机副本提取本机已发送邮件

由获授权的管理员在离线环境逐人处理。将完整备份解包到独立目录，保留 SQLite 数据库及其同一时点的 `-wal`、`-shm` 等伴随文件（如有）。按第 1 步的 ID 找到 `users/<用户 ID>/`，核对其中的 `mailx.sqlite3` 和 `blobs/`。其他版本须先对照相应源码确认目录和筛选条件。

以下脚本按 [0.9.13 的 `LOCAL_COPIES` 条件](https://github.com/GuqierMcl/MailX/blob/v0.9.13/core/src/storage/messages.rs#L3782-L3786)筛选旧工作台可见的本机副本。账号当前邮箱来源下若有多个可选的「已发送」文件夹，只取 ID 最小的一个。脚本只提取已接受、尚未匹配服务器副本、本机未删除且仍保有快照的记录。将脚本保存为 `export-sent.py`，使用 Python 3.11 或更高版本。

```python
import hashlib
import json
import re
import shutil
import sqlite3
import sys
from contextlib import closing
from pathlib import Path
from uuid import UUID

source = Path(sys.argv[1]).resolve(strict=True)
output = Path(sys.argv[2]).resolve()
if output.is_relative_to(source):
    raise SystemExit("Choose a destination outside the backup")
output.mkdir(mode=0o700)
query = """
SELECT o.id AS outbox_id, o.account_id, a.email_address, f.id AS folder_id,
       f.name AS folder, o.message_id, o.accepted_at, o.resolution,
       o.snapshot_hash, o.snapshot_size, o.envelope
FROM outbox o JOIN accounts a ON a.id = o.account_id
JOIN folders f ON f.account_id = o.account_id
 AND f.mailbox_source_id = a.mailbox_source_id AND f.role = 'sent' AND f.selectable = 1
 AND f.id = (SELECT MIN(s.id) FROM folders s WHERE s.account_id = o.account_id
             AND s.mailbox_source_id = a.mailbox_source_id AND s.role = 'sent' AND s.selectable = 1)
WHERE o.state = 'accepted' AND o.server_copy_message_id IS NULL AND o.deleted_locally_at IS NULL
  AND o.snapshot_released_at IS NULL AND o.snapshot_hash IS NOT NULL
ORDER BY o.account_id, o.accepted_at, o.id
"""
instance = UUID(sys.argv[3]) if len(sys.argv) > 3 else None
database = source / f"mailx-{instance}.sqlite3" if instance else source / "mailx.sqlite3"
if Path(f"{database}-wal").exists() and not Path(f"{database}-shm").exists():
    raise SystemExit("WAL present but SHM missing. Checkpoint a separate writable copy first.")
uri = database.as_uri() + "?mode=ro"
if not any(Path(str(database) + ext).exists() for ext in ("-wal", "-journal")):
    uri += "&immutable=1"
index = output / "index.part"
count = 0
with closing(sqlite3.connect(uri, uri=True)) as db, index.open("x", encoding="utf-8", newline="\n") as log:
    db.row_factory = sqlite3.Row
    if instance:
        binding = db.execute("SELECT binding FROM host_binding WHERE id = 1").fetchone()
        if not binding or binding[0] != instance.bytes:
            raise SystemExit("Instance ID mismatch")
    for row in db.execute(query):
        entry = dict(row)
        key = str(UUID(entry["outbox_id"]))
        digest = entry["snapshot_hash"]
        if not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError(key)
        blob = source / "blobs" / digest[:2] / digest
        if not blob.resolve(strict=True).is_relative_to(source):
            raise ValueError(key)
        eml = output / (key + ".eml")
        with blob.open("rb") as src, eml.open("xb") as dst:
            shutil.copyfileobj(src, dst)
        with eml.open("rb") as saved:
            actual = hashlib.file_digest(saved, "sha256").hexdigest()
        if eml.stat().st_size != entry["snapshot_size"] or actual != digest:
            raise ValueError(key)
        envelope = entry.pop("envelope").encode("utf-8")
        sidecar = output / (key + ".envelope.json")
        sidecar.write_bytes(envelope)
        if sidecar.read_bytes() != envelope:
            raise ValueError(key)
        entry["envelope_sha256"] = hashlib.sha256(envelope).hexdigest()
        log.write(json.dumps(entry, ensure_ascii=False) + "\n")
        count += 1
index.rename(output / "index.jsonl")
print(count)
```

在备份目录外准备仅该用户和获授权管理员可读的输出位置。将第一个参数替换为只读的用户目录，第二个参数指定全新的目录。也可用已在本机的 Python 镜像运行一次性维护容器。以下两种方式任选其一。容器示例从当前目录读取脚本，将 `/private` 作为已有的私密输出目录。

```sh
python3 export-sent.py /backup/users/USER_ID /private/sent
```

```sh
docker run --rm -i --pull=never --network none --read-only \
  --mount type=bind,source=/backup/users/USER_ID,target=/source,readonly \
  --mount type=bind,source=/private,target=/output \
  python:3.13-slim-bookworm python - /source /output/sent < export-sent.py
```

- **核对原件。** 脚本从 `blobs/<摘要前两位>/<snapshot_hash>` 原样复制 MIME 字节，回读每个 `<outbox_id>.eml`，核对 `snapshot_size` 和 SHA-256。成功后打印总数并生成 `index.jsonl`。按账号、文件夹、`local-sent:<outbox_id>`、`message_id` 和 `accepted_at` 对照盘点清单。`markedSent` 表示曾手动标为已发送，投递结果仍需核实。
- **保护信封。** 同名 `.envelope.json` 保存原始 SMTP 信封，清单另记其 SHA-256。`from` 和 `recipients` 可能包含原文中看不到的密送信息。有 `explicitRecipientCount` 时，收件人列表中该数量之后的是自动密送地址。将清单和信封加密另存，仅导入 `.eml`。不要把密送信息写回邮件头或重新投递。
- **处理差异。** 缺少文件、校验失败、只生成了 `index.part` 或数量不符时，暂停切换。核对用户、备份时点、伴随文件和快照，保留原件并记录异常。

**有 `-wal` 但缺少 `-shm` 时**，只读挂载可能报 `unable to open database file`。将停机备份中的整个用户目录或邮件目录另复制到独立可写位置，保留数据库及配套 WAL 的原名。保持停机并独占该副本，将下列脚本保存为 `checkpoint.py`，运行 `python3 checkpoint.py /work/user/mailx.sqlite3`，路径换成可写副本中的实际数据库。SQLite 打开数据库时会重建共享索引。

```python
import sqlite3
import sys
from contextlib import closing
from pathlib import Path

database = Path(sys.argv[1]).resolve(strict=True)
if not Path(f"{database}-wal").is_file():
    raise SystemExit("Missing WAL")
with closing(sqlite3.connect(database.as_uri() + "?mode=rw", uri=True)) as db:
    if db.execute("PRAGMA integrity_check").fetchall() != [("ok",)]:
        raise SystemExit("Integrity check failed")
    if db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone() != (0, 0, 0):
        raise SystemExit("Checkpoint incomplete")
print("OK")
```

看到 `OK` 后，将处理完的副本重新只读挂载，换新输出目录导出。失败时停止并核查备份。切勿丢弃 WAL 或强制启用 `immutable=1` 跳过恢复。

#### 从旧卷副本取回模板附件

请有权处理该用户数据的管理员从旧版 0.9.13 停机备份的解包目录操作。用第 1 步记录的用户 ID 定位 `users/<用户 ID>/`，用 SQLite 工具只读打开其中的 `mailx.sqlite3`。以下查询按旧版设置页的模板顺序列出正文及文件。

```sql
SELECT t.id, t.name, t.subject, t.body_html, f.id AS file_id,
       f.file_name, f.size, f.inline, f.content_id, f.blob_hash
FROM templates AS t LEFT JOIN template_files AS f ON f.template_id = t.id
ORDER BY t.sort_order, t.created_at, t.id, f.rowid;
```

1. 记录顺序、模板 ID、原名、主题和默认用途。在隔离的旧版副本中，先按顺序给同名模板临时设置不同的名称。按文件 ID 区分同名文件。对照 `body_html` 中的 `cid:<content_id>` 记录每张嵌入图片出现的位置，正文按纯文本查看。
2. 跳过 `file_id` 为空的行。从该用户目录的 `blobs/<摘要前两位>/<完整摘要>` 复制对应文件，按模板和文件 ID 分目录保留原文件名。用 `sha256sum` 或 PowerShell 的 `Get-FileHash` 核对 SHA-256，并核对字节数。若有缺失或不符，先保留模板并检查备份。
3. 核实后，优先仅从隔离副本移除普通附件（`inline = 0`），保留嵌入图片（`inline = 1`）。按第 2 步重新导出并验证。恢复后，按临时名称重新添加对应附件，核对后还原名称。
4. 如果仍需移除图片，先记录原布局并保留文件。模板编辑器上传的单张图片上限为 5 MiB。更大的原图可在写信页插入未发送的新邮件，用 **模板 → 存为模板…** 重建，每个模板的嵌入图片合计上限为 10 MiB。核对正文、变量、主题、收件人、附件与默认用途，更新关联设置。若受邮箱附件限额或模板数量限制，先保留原件并记入例外清单。

### 5. 用空卷创建新实例

按[自托管指南](/zh-CN/docs/self-hosting/)选择支持单主人注册的镜像。每位原用户分别使用新的部署目录和空卷。为每个实例分配独立的站点主机名，例如 `alice.example.com` 和 `bob.example.com`。同一宿主机上直接映射端口时也要分配不同的宿主端口。浏览器会向同一主机名的不同端口发送匹配的会话 Cookie，仅更换端口会导致实例之间共享 Cookie。

**启动前先限制入站和出站。** 仅向部署者和本人开放注册入口。必须经代理时，在宿主机防火墙或容器网络中默认拒绝出站，按需只放行指定代理和必要的基础服务，阻断到邮件服务的直连。核对 POP3 策略前，代理也要拦住 POP3 收信。后台任务可在浏览器退出后继续运行。

每位主人先注册本地账号并设置密码，原来只用 OIDC 的用户也要完成这一步。启用两步验证时，保存新恢复码并确认可以重新登录。

### 6. 恢复配置、邮件和授权

1. 在**设置 → 服务端**检查访问地址。可信局域网可用 HTTP 和本地密码，连接内容为明文。使用 HTTPS 反代时，核对代理地址和允许源，保留必要的局域网入口。保存后在指定地址重新登录，五分钟内确认。
2. 在**设置 → 服务端 → 网络访问权限**中按需允许内网主机。使用代理时，启用自定义代理，单独允许内网代理主机。此处只授予连接权限。在首次添加邮箱页也可打开设置，按下一步配置应用默认路由。
3. 必须经代理时，在**设置 → 网络 → 应用默认网络路由**选择**自定义代理**，保存 SOCKS5 或 HTTP CONNECT 地址、端口及所需的代理认证。如需恢复离线配置，用备份密码预览并导入对应的 `.mailxbak`。仅补回本地邮件时，直接核对账号。逐一检查继承的路由和各服务的专用设置。缺少邮箱密码时，单独保存账号路由可能失败。先让应用默认路由指向该账号所需的代理。需独立路由时，在修改连接页先选定该代理，再填写邮箱凭据一并保存。
4. 先核对下方的 POP3 选项。确认路由后才补齐收发密码、重新授权 OAuth、确认连接安全设置和恢复其他服务密钥。按需逐个放行连接。必须经代理时继续阻断直连。用账号的**连接检查**和一次实际刷新对照代理及防火墙日志，核实目标主机和端口。网络页的 HTTPS 测试只覆盖 443 端口。若代理失败，暂停恢复，检查路由和权限。
5. 使用统一登录时，先确认正式 HTTPS 主站，在提供商登记页面显示的新回调地址，再用本地密码发起绑定。核对发行方与主体，分别验证本地和 OIDC 登录。
6. 使用远程 MCP 时，在确认后的 HTTPS 主站选择授权模式。内置 OAuth 可直接重建客户端并重新授权。外部 OIDC 先绑定身份，再配置独立访问令牌验证和所需的内省凭据。核对 `/mcp` 受众与 `mcp:tools` 范围，重新签发所需的个人访问令牌，在**设置 → MCP**确认工具和废纸篓权限。

#### 放行 POP3 前核对首次同步和删信策略

同步或导入邮箱配置时会带入服务器副本策略和**把历史邮件标记为已读**选项。新实例会重新探测服务器能力，从空的下载记录开始，重新收取服务器上仍有的邮件。旧实例的首次同步完成时间和逐封下载、删除记录不会带入。

1. 保持收信阻断，确认**保留在服务器**且本机删除联动已关闭。若选项不符且因缺少密码无法单独保存，回旧实例的隔离副本修正设置，重新导出并在空实例重试。
2. 首次完整同步前决定是否将历史邮件标为已读。这个选项只生效一次，即使首轮邮箱为空或开关关闭，之后开启也不会补标。记录首轮邮件数、最后一封、未读状态和缺失正文，再刷新一次核对增量。
3. 完成验收前保持服务器副本。**下载后删除**可能在首轮就删除已完整下载的服务器原件。按天删除从新实例首次完整下载该封邮件时起算，修改天数会影响已有邮件。启用本机删除联动前核实服务商支持 UIDL。缺少 UIDL 时联动失效，下载后删除和按天删除仍可生效。删掉的服务器副本无法靠回退旧卷恢复。

#### 按原始邮件核对导入结果

等待各账号同步完成，先找出已同步的邮件。在**设置 → 本地文件夹**创建目标文件夹，分批导入缺失的 `.mbox` 和 `.eml`。将本机已发送快照导入专用的本地归档文件夹，保留与原账号和「已发送」的对应关系。导入只创建本地邮件，不会重建发件队列或上传到服务器的「已发送」。

| 来源、文件夹与批次 | 原邮件数 | 导出跳过 | 已同步 | 导入成功 | 重复 | 失败 | 目标总数 | 差异原因与处理 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 例 · POP3 本地留存，第 1 批 | 2 | 0 | 0 | 2 | 0 | 0 | 2 | 已核对最后一封和附件 |
| 例 · 同一封原文再次导入空文件夹 B | 1 | 0 | 0 | 0 | 1 | 0 | 0 | 已在本地文件夹 A 打开核对 |

同一本地账号下，导入按每封原始 MIME 的 SHA-256 跨本地文件夹去重。先导入 A 再导入 B，字节相同的邮件会计为重复，B 中不会新增副本。记录实际存放位置和原文件夹对应关系。仅 `Message-ID` 相同而字节不同的邮件仍可能分别导入。在线账号已同步的副本需另行比对。逐批核对实际能打开的邮件，分别追查导出跳过和导入失败。

### 7. 验收、切换和回退

核对邮箱、文件夹、标签、规则、签名、邮件数量、附件、提醒、收发、登录与 MCP 权限。确认每项差异都有解释后，再开放新站点。只让一个实例处理同一邮箱的收发任务。需要恢复 POP3 自动删信时，先核对备份和删除范围，再逐账号启用。

#### 回退前保存切换后的增量

1. 冻结新实例的写入和收发，导出新增常规邮件，另存草稿，记录发件队列和待写回操作。单封和文件夹导出都会遗漏本机已发送副本。逐账号清点这些副本，在已登录浏览器的 `/api/v1/auth/session` 中只记录 `data.instanceId`。
2. 停止新实例，完整备份新卷、配套主密钥和部署配置。只读挂载停机备份副本。将下方 `INSTANCE_UUID` 换成刚记录的实例 ID，运行第 4 步的脚本。它会打开 `mail/mailx-<uuid>.sqlite3`，核对 `host_binding`，从 `mail/blobs/` 提取快照及配套信封。若缺少 SHM，按第 4 步对另一个可写副本中原名的数据库执行恢复。

   ```sh
   python3 export-sent.py /new-backup/mail /private/rollback-sent INSTANCE_UUID
   ```

3. 按账号、接受时间、Message-ID 和快照 SHA-256，将完整清单与切换前清单、常规导出及服务商的已发送邮件比对。逐封确认增量和投递结果，核实差异后再用原镜像、原配置、完整旧卷及配套密钥启动旧实例。保持出站限制，验证登录、代理和 POP3 策略。按第 6 步只补入缺失的邮件，另存信封，核对数量和附件后再恢复收发与访问。

#### 停机时恢复新实例的主人登录

如已注册的单主人实例需要重置本地登录，先停机并备份。使用该实例的部署目录、同版镜像、原卷、运行用户和配套主密钥，在可信终端运行一次性维护容器。以下命令默认使用当前目录的 `compose.yml`，请按实际配置和登录邮箱替换。

```sh
docker compose stop mailx
docker compose run --rm --no-deps mailx reset-owner --email owner@example.com
```

命令会撤销 Web 会话、重置本地密码并启用两步验证。成功后妥善保存临时密码和恢复码，用新密钥配置验证器，再执行 `docker compose start mailx`，登录并更换临时密码。此命令仅用于已注册的单主人卷。
