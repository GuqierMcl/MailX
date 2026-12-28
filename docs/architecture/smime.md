# S/MIME 3.2（RFC 5751）

状态：**Implemented（代码与自动测试；跨客户端互操作和实机证据以对应 PR / CI 为准）**。

## 边界与模块

S/MIME 保护邮件内容，与 SMTP / IMAP 的传输层 TLS 相互独立。`core/src/smime/` 包含共享 DTO、X.509 / PKCS#12 加载、CMS、MIME 构造、发送保护和读取验证；`accounts/smime.rs` 负责按发件人与接收者选择本地证书；`app/smime.rs` 提供导入、删除、公开证书导出和内存解密服务。整套实现为纯安全 Rust，不引入 OpenSSL 或任何原生 C 编译链；`mailx-core` 继续遵守工作区的 `unsafe_code = "forbid"`。选型理由与迁移路径见 `docs/architecture/smime-pure-rust.md`。

- `certificate.rs`：PEM、DER、PFX/P12 的纯 Rust 解析（`x509-cert` / `pkcs8` / `pkcs5`），证书链、SAN / CN 邮箱、用途、有效期和公私钥匹配。
- `key.rs`：`RsaPrivateKey` 与 P-256 / P-384 ECDSA 私钥的统一枚举；通过 `signature` trait 为 CMS builder 提供单一签名器。
- `pfx.rs`：PKCS#12 的 PBES2 / PBKDF2 解密、MAC 校验与 SafeBag 遍历；RC2 / RC4 等旧算法明确拒绝。
- `cms.rs`：基于 `cms` crate 的 CMS SignedData / EnvelopedData 构建，签名与验签、加密与解密均使用 RustCrypto。
- `mime.rs`：保留被签名实体的原始字节，生成 `multipart/signed` 与 `application/pkcs7-mime`。
- `compose.rs`：先签名、再整体加密；所有 To / Cc / Bcc 与发送者都作为加密接收者。
- `message.rs`：验签、解密、解密后验签；返回净化 HTML、纯文本和传输解码后的附件。

## 发送队列

`QueueSendRequest.smime` 与 `openpgp` 互斥。选项进入 outbox 的幂等 canonical JSON；`freeze()` 在写入最终 MIME blob 前完成保护。重试只发送已冻结字节，不重新签名或加密。加密时 outbox 预览为空。任一接收者缺少有效证书或发送者身份不匹配时，整个入队操作失败，不降级明文。

签名并加密的顺序为：原始 MIME → detached SignedData → EnvelopedData。加密接收者包含所有显式接收者、自动密送和发送者，因此 Sent 本机副本可解密。摘要支持 SHA-256 / SHA-384 / SHA-512，内容加密支持 AES-128-CBC / AES-256-CBC。签名算法由私钥类型决定。

## 证书与秘密

迁移 76 创建 `smime_certificates`（上游占用 74 / 75 后顺延）。SQLite 保存公开证书链、邮箱、用途标记、PKCS#5 v2 加密的 PKCS#8 私钥 BLOB 与 `private_key_ref`；随机私钥保护密码只存入既有 SecretStore。导入密码仅用于当次解析，不保存。删除证书时先删数据库行，再删除对应 SecretStore 项；插入失败时回滚刚写入的秘密。

公开个人证书允许无私钥导入，用于接收者加密；CA 必须开启“受信任 CA”且不能携带私钥。私钥和密码没有读取 RPC，公开导出只返回 PEM 证书链。导入文件内容以 base64 传输，后端不打开页面指定的任意路径，单文件上限 8 MiB，证书链上限 16。

## 验证与信任

验签先用 `rsa` / `p256` / `p384` 的验签器证明 CMS 签名数学有效（RFC 5652 § 5.4 的 signed-attributes SET OF 编码），再沿内嵌证书链逐级验证签名，直到命中信任锚。信任库合并 `rustls-native-certs` 读取的操作系统原生证书和用户导入的 CA。结果区分有效、过期 / 尚未生效、不受信任、用途或邮箱不匹配、无效、不支持；不把“跳过链验证”报告为成功。

当前版本不进行在线 OCSP / CRL 吊销检查。用户需确认 CA 配置和证书有效期；这不等于证明证书未被签发者撤销。

## 阅读优先与数据生命周期

`smime_process_message` 在 `spawn_blocking` 内读取完整原始 MIME，并在 `diagnostics::addon` 边界执行不可信 CMS / MIME 解析。失败返回固定错误，原始缓存邮件继续显示。明文、净化 HTML 和附件只存在于一次性 RPC 结果与前端查询中，不写 SQLite、不建立索引、不进入搜索、翻译、摘要或 AI。前端查询使用 `gcTime: 0`；HTML 在无脚本、无同源权限的 iframe 中显示，远程图片由后端净化器移除。

## 依赖

全部为纯 Rust，桌面 / 移动端 / 服务端共享同一套密码学栈，不引入 vendored OpenSSL 或 C 编译链：

- `cms`（`builder`）：CMS SignedData / EnvelopedData 的 ASN.1 结构与构建器；验签与解密由 `core/src/smime/cms.rs` 实现。
- `x509-cert` / `const-oid` / `spki`：X.509 证书与扩展解析；`der` 0.7 一代与 CMS / PKCS#8 类型互通。
- `pkcs8` / `pkcs5` / `pkcs12`：私钥（含加密）与 PKCS#12 结构；PBES2 / PBKDF2 由 `pkcs5` 处理。
- `rsa` / `ecdsa` / `p256` / `p384` / `signature` / `sha1` / `sha2` / `hmac`：签名、验签、密钥传输与 MAC。
- `rustls-native-certs`：读取各操作系统原生信任库，与用户导入的 CA 合并。
- 既有 `base64`、`zeroize`、`getrandom`、`uuid`、`mail-parser` 继续复用。

CI 不再需要预构建 OpenSSL 缓存；`prebuilt-openssl.yml`、对应 composite action 与相关环境变量已移除。

## 测试与互操作

`core/src/smime/tests.rs` 覆盖 PEM / PFX、错误密码、公私钥匹配、三种保护模式、篡改、自定义 CA、系统信任库下的不受信任状态和过期证书。`scripts/generate-smime-test-certs.sh` 生成一次性夹具；默认密码 `mailx-test-only` 只供测试，不得用于生产。`scripts/verify-smime-interop.sh` 用 OpenSSL CLI 验证由 MailX 生成的 MIME。
