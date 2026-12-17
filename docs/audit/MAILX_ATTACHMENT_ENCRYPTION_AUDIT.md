# 附件加密（OpenPGP）审计

状态：**审计完成** · 专项：MAILX-ATTACHMENT-OPEN-02

依据：`docs/architecture/openpgp.md`、`core/src/app/openpgp/decrypt.rs`、`core/src/app/openpgp/body.rs`、`core/src/openpgp/message.rs`、`desktop/src/commands.rs`、`docs/guides/{zh-CN,en}/privacy.md`。

## 1. 支持范围

| 形态 | 阅读 | 附件解密 |
| --- | --- | --- |
| PGP/MIME（`multipart/encrypted`，RFC 3156） | 支持，解密后用 `render::render` 解析与净化 | **支持**，逐附件按 `index` 解密 |
| 内联 PGP（正文里的 `BEGIN PGP MESSAGE` 块） | 支持，只显示解密后的文本 | **不支持**，数据模型里没有独立附件 |
| 只签名（`multipart/signed` / 明文签名） | 支持，校验签名 | 不涉及加密，附件按普通附件读取 |

内联 PGP 的不支持不是实现缺陷：`present()` 对内联只产出 `text`，`attachments` 恒为空；`openpgp_attachment_blocking` 开头就要求 `encrypted.kind == PgpMime`，否则返回 `NotFound`。因此附件直接打开在内联场景只能是「受限场景」，必须给出明确提示，不能假装成功。

## 2. 现有专用解密 API

```rust
// core/src/app/openpgp/decrypt.rs:60
pub async fn openpgp_decrypted_attachment(
    &self,
    email_id: String,
    index: u32,
) -> Result<AttachmentFile, AppError>
```

契约仍然有效，实际行为（`openpgp_attachment_blocking`，解密.rs:71–104）：

1. `openpgp_open(email_id)` 重新从本机原始邮件解密；未加密、仅签名、缺私钥都返回 `NotFound`。
2. 只接受 `OpenPgpEncryptionKind::PgpMime`。
3. `index` 必须命中 `rendered.parts` 中 `part_index == index` 且 `!is_inline` 的部分；`application/pgp-signature` 部分在列表阶段就被排除。
4. 文件名经 `safe_file_name` 清洗；`size` 取解密后字节长度。
5. 返回 `AttachmentFile { info, bytes }`，与普通附件同构——这是本专项复用它的关键前提。

## 3. 解密链路与安全性质

审计确认（均在 `core/src/app/openpgp/decrypt.rs`）：

| 项 | 事实 |
| --- | --- |
| 私钥口令获取 | `service.openpgp_decryption_material()` 取行，`secret_store().get(&secret_ref)` 取口令；口令缺失（钥匙串不可用/未解锁）是**可操作的错误**，不会静默跳过 |
| 解密授权 | 只使用已存储、且 `recipients.includes(&key)` 匹配的私钥；无匹配私钥返回 `NoSecretKey` |
| 完整性验证 | `crate::openpgp::message::decrypt` 内部完成；`docs/architecture/openpgp.md` 明确只接受带完整性保护的数据（SEIPD v1 MDC 或 v2/AEAD），旧式 SED 一律拒绝；完整性校验读完即判定，失败整体失败，**不返回部分明文** |
| 签名 | 解密后按已存公钥校验，并与发件地址比对（`compare_sender`） |
| 内存生命周期 | 明文只存在于返回值；`Opened` 是一次性构造、立即消费 |
| 持久化解密缓存 | **不存在**。不写数据库、正文缓存、全文索引；前端查询 `gcTime: 0`，关闭邮件即丢弃 |
| 失败边界 | 解析攻击者可控的 PKESK 明文在 `diagnostics::addon` 边界内，panic 只让这封邮件失败 |
| 原始邮件一致性 | 解密前后各取一次 `body_stamp`，不一致即 `NotFound`，避免把旧密文解出的内容当成当前邮件 |

## 4. 本专项对明文落盘的影响

这是必须写清楚的新增边界：

- 现状：OpenPGP 明文**从不出现在磁盘上**（除用户主动「保存附件」到自选目录）。
- 本专项：直接打开必须把解密后的字节写到本地副本目录，**这是 MailX 首次在自有数据目录中长期保留加密邮件的明文附件**。
- 因此必须满足：
  1. 首次使用时明确告知用户，并在附件存储设置里常驻说明。
  2. 自动清理默认开启、默认 30 天保留；用户关闭自动清理即意味着明文副本长期保留，必须显式提示。
  3. 明文副本只写入附件存储目录，**不得**进入正文缓存、全文索引、翻译/AI 缓存、诊断日志或 MCP 输出。
  4. 日志不得包含附件明文、私钥口令或密钥内容。
  5. 解密失败或完整性校验失败时**不得产生任何明文文件**（含临时文件）。
- 与既有隐私文档的关系见 §6，需要在中英文隐私说明中单列一条，且不能与「磁盘加密」「TLS」「钥匙串」混为一谈。

## 5. 附件身份与解密附件

- 普通附件身份：`<emailId>:<partIndex>`，`partIndex` 是**外层** MIME 实体序号。
- 解密附件身份：`index` 是**解密后内层实体**的 `part_index`。两者数值空间不同，语义不同，可能在同一封邮件里同时出现（外层 `encrypted.asc` 的序号与内层附件序号会重叠）。
- 结论：解密附件必须使用独立命名空间，例如目录键 `d<index>` 与普通附件 `p<partIndex>` 分开；不能把 `decryptedIndex` 当成普通 `attachmentId`，也不能共用一个目录键。
- 同一封邮件里两个内层附件同名、不同邮件内层附件同名，都靠 `emailId` + 独立键隔离。

## 6. 隐私与文档现状

`docs/guides/zh-CN/privacy.md:12` 已说明：邮件、草稿、附件保存在本机，**MailX 不会另外加密这些文件**，建议设置登录密码。`en` 版对应位置一致。

`docs/architecture/openpgp.md:75` 明确解密「按需、只在内存」，这在本专项后需要补一句限定：用户主动直接打开加密附件时，会在 MailX 数据目录留下解密后的明文副本，受附件存储的清理策略约束。

现有隐私说明没有区分下列五种机制，交付文档需要补一张表说明各自作用范围：

1. 邮件传输 TLS。
2. OpenPGP 内容加密。
3. 系统钥匙串保护账户口令。
4. 本地附件副本的明文存储。
5. FileVault / BitLocker 等系统磁盘加密。

## 7. 与「保存附件」路径的对照

`desktop/src/commands.rs` 的 `AttachmentArgs::Decrypted { emailId, decryptedIndex, prompt }` 已存在，`attachments_save` 走 `openpgp_decrypted_attachment`，写到用户自选目录。直接打开应复用同一 API，只在落点（受控目录）、生命周期（自动清理）与打开方式（系统默认程序）上不同。两条路径必须共用同一套字节获取逻辑，避免出现「保存走核心、打开走另一套」的分叉。

## 8. 加密专项必须覆盖的测试

| 场景 | 期望 |
| --- | --- |
| 正常 PGP/MIME 附件直接打开 | 明文副本落盘、系统打开、目录键与普通附件不冲突 |
| 错误口令 / 钥匙串锁定 | 返回可操作错误，不落任何文件 |
| 解密失败 / 完整性校验失败 | 不落任何文件，含 `.part` 临时文件 |
| 解密附件同名隔离 | 不同邮件、不同内层附件同名不覆盖 |
| 重复打开 | 复用同一路径，最后成功打开时间更新 |
| 自动清理 | 过期清理只删本功能目录，未过期不删 |
| 明文副本只读保护 | 开启后副本只读，MailX 自身仍可清理 |
| 用户取消 | 不落盘、不调用系统打开 |
| 内联 PGP | 明确的「不支持附件打开」提示，不绕过现有解密机制 |

## 9. 结论

- 现有解密 API **可直接复用**，无需改动 OpenPGP 核心，也不需要新增解密缓存。
- 本专项唯一的实质安全扩张是「明文副本落盘」，其边界、告知与清理必须在设计与实现中一次性说清。
- 内联 PGP 只能给受限提示，这是现有数据模型的真实上限，不得在文档中写成「支持」。
