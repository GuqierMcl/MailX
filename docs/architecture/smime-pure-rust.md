# S/MIME 3.2 纯 Rust 迁移方案（方案 5）

状态：**规划中** · 本文档描述把 S/MIME 从 vendored OpenSSL 迁移到纯 Rust CMS / PKIX 生态的实施路径，替换原先的 `openssl` + `mailx-smime-ffi` 实现。

关联：上游 PR #630 的评审意见（纯 Rust 依赖边界、`BodySource` 宿主隔离正文协议、企业 PKI 复杂度、主线优先级），以及 [`openpgp.md`](openpgp.md) 已确立的同一条选型约定。

## 1. 为什么要迁移

原实现（PR #630）依赖 `openssl`（`vendored` 特性）与独立的 `crates/smime-ffi` FFI crate。它与项目既有约定冲突：

| 约定 | 来源 | 原实现 |
| --- | --- | --- |
| `mailx-core` 保持纯安全 Rust、零原生 C 编译链 | `docs/architecture/openpgp.md` §2 | vendored OpenSSL C 编译链 |
| 工作区 `unsafe_code = "forbid"` | `core/Cargo.toml` lints | 需要单独 crate 放行 `unsafe` |
| 移动端（iOS / Android）交叉编译不引入原生工具链 | `core/src/mail/` 宿主无关约束 | 每个平台都要编 OpenSSL |
| CI 时长可控 | `.github/workflows/ci.yml` | macOS 交叉检查 iOS 目标易超时 |

对照 OpenPGP：它用纯 Rust 的 rPGP（crate `pgp`，关闭默认特性以免引入 bzip2 的 C 依赖）实现了完全同构的能力——密钥管理、发信保护、解密内容仅驻留内存、隔离正文阅读。S/MIME 应走同一条路。

## 2. 依赖替换

移除：

```toml
# core/Cargo.toml
openssl = { version = "0.10", features = ["vendored"] }
mailx-smime-ffi = { path = "../crates/smime-ffi" }
```

引入（全部纯 Rust）：

| crate | 用途 | 版本取向 |
| --- | --- | --- |
| `cms` | RFC 5652 / 3274 CMS 结构编解码（SignedData / EnvelopedData） | 稳定版 0.2.x（`der` 0.7 一代）；0.3.0 仍是 RC，不引入 |
| `x509-cert` | X.509 证书解析、链结构 | 与 `cms` 同代（0.2.x） |
| `x509-verify` | 证书签名验证（含 CRL / OCSP 扩展） | 0.4.x |
| `pkcs8` | PKCS#8 私钥解析，PKCS#5v2 口令加密（AES-256-CBC + PBKDF2 / scrypt） | 0.10.x，特性 `alloc` + `encryption` + `pkcs5` + `pem` |
| `pkcs12` | PFX / P12 解析 | 与 `pkcs8` 同代 |
| `rsa` | RSA 签名（PKCS#1 v1.5）与密钥传输（OAEP / PKCS#1 v1.5） | 0.9.x |
| `ecdsa` + `p256` / `p384` | ECDSA 签名与 ECDH | 视算法支持范围 |
| `aes` + `cbc` | 内容加密 AES-128/256-CBC | `aes` 0.8 / `cbc` 0.1 |
| `sha2` | 摘要 SHA-256 / 384 / 512 | 0.10（已在依赖树） |
| `pem-rfc7468` | PEM 编解码 | 0.7 |
| `const-oid` | OID 常量 | 0.9（已在依赖树） |

**版本一致性是硬约束。** RustCrypto 存在两代不互通的类型系统：`der` 0.7 + `x509-cert` 0.2 + `cms` 0.2 与 `der` 0.8 + `x509-cert` 0.3 + `cms` 0.3(rc)。整套必须锁定在**同一代**，否则类型无法互相传递。当前选稳定代（`der` 0.7 一族），待 `cms` 0.3 正式发布且 `x509-ocsp` 补齐后再整体升级。

**规模参考。** 社区已有先例：`nresare/digital-membership` PR #36 用 `x509-cert` + `rsa` + `cms` 替换 vendored OpenSSL 完成 detached CMS 签名，并用 `openssl smime -verify` 做外部交叉验证。可作为实现路径与测试策略的参照。

## 3. 模块改造映射

原 `core/src/smime/`（1,588 行）逐文件对应：

| 原文件 | 职责 | 纯 Rust 方案 |
| --- | --- | --- |
| `certificate.rs` | PEM / DER / PFX 加载、链、SAN/CN 邮箱、用途、有效期、公私钥匹配 | `x509-cert` 解析 + `pkcs8` / `pkcs12` 私钥；有效期用 `chrono` 比较；邮箱提取走 SAN（`rfc822Name`）与 CN 回退 |
| `cms.rs` | CMS SignedData / EnvelopedData 签名与加密 | `cms` crate 组装 SignedData / EnvelopedData；签名值由 `rsa` / `ecdsa` 计算；内容加密由 `aes` + `cbc` |
| `mime.rs` | 保留被签名实体原始字节，生成 `multipart/signed` 与 `application/pkcs7-mime` | **不变**（纯 MIME 逻辑，无 OpenSSL 依赖） |
| `compose.rs` | 先签名、再整体加密 | **不变** |
| `message.rs` | 验签、解密、解密后验签 | `cms` 解析 + `x509-verify` 验证 + `aes`/`cbc` 解密 |
| `types.rs` | DTO | **不变** |

`crates/smime-ffi` 整个删除；工作区 `unsafe_code = "forbid"` 无需例外。

## 4. 补齐 BodySource 宿主隔离正文协议

这是原实现的**实质缺陷**，不只是复杂度问题。原实现只有 `core/src/app/smime.rs`（证书管理 + `smime_process_message`），**没有解密正文进入阅读区的路径**，因此完全没有复用 `core/src/mail/body_source.rs` 的 `BodySource`。

OpenPGP 已经做对了：`core/src/app/openpgp/body.rs` 提供 `OpenPgpBodyBinding`，`BodySource` 有 `OpenPgp` 变体，解密后的 HTML 走隔离正文、仅驻留内存、不落库、不进全文索引与 AI、不拉远程图片。

S/MIME 需要照搬这套模式：

1. 新增 `core/src/app/smime/body.rs`，定义 `SmimeBodyBinding`（镜像 `OpenPgpBodyBinding` 字段与生命周期）。
2. `BodySource` 枚举新增 `Smime` 变体，并在三个方法上分支：
   - `document()` → `core.smime_body_document(binding)`
   - `links()` → `core.smime_body_links(binding)`
   - `release_remote_images()` → 对 `Smime` 不释放远程图片（与 `OpenPgp` 一致，解密内容永不拉远程图片）
3. `core/src/app/smime/` 目录从 `app/smime.rs` 单文件拆分为模块目录，与 `app/openpgp/` 对齐。
4. 前端阅读岛沿用 OpenPGP 的解密正文渲染路径，接入 `Smime` 变体，保持单滚动流、深色模式适配、`cid:` 内嵌图片与外链打开确认一致。

## 5. 信任与验证

原实现用 `X509StoreContext` 做链验证。纯 Rust 方案：

- 信任库来源保持不变：系统路径证书（`rustls-native-certs` 已在依赖树）+ 用户导入的 CA（`smime_certificates` 表中 `trust_ca = 1`）。
- 链验证用 `x509-verify`；注意 `x509-verify` 只做**签名数学验证**，信任决策（链是否通向受信 CA、是否过期、是否吊销、用途与邮箱是否匹配）必须由 MailX 自己实现，不能把"签名有效"等同于"可信"。
- 验签结果分类沿用现有语义：有效、过期 / 尚未生效、不受信任、用途或邮箱不匹配、无效、不支持；**不把"跳过链验证"报告为成功**。

## 6. 企业 PKI 分期

按维护人指出的复杂度拆成三期，不在一版堆叠：

| 期 | 内容 |
| --- | --- |
| 一 | 中级签发 CA 链信任校验；`application/pkcs7-mime; smime-type=signed-data`（opaque 签名）兼容 |
| 二 | 同邮箱签名 / 加密双证书分离（一个身份两张证书） |
| 三 | 证书吊销状态（CRL / OCSP）策略与企业部署场景 |

## 7. 互操作测试策略

纯 Rust 实现的正确性不能自证，需要外部参照：

1. **单元测试**：用 `rcgen` 之类在测试内生成证书与私钥（不依赖外部 fixture 文件），覆盖签发、验签、加密、解密、错误分支。
2. **外部交叉验证**：用 `openssl smime -sign` / `-verify` / `-encrypt` / `-decrypt` 命令双向校验生成物与解析物。OpenSSL 仅作为 **CI 验证工具**出现，不进入运行时依赖树。
3. **保留现有互操作脚本**：`scripts/generate-smime-test-certs.sh` 与 `scripts/verify-smime-interop.sh` 改造为纯 Rust 生成 + OpenSSL 双向校验。
4. **固定测试向量**：用 OpenSSL 生成一组固定的 SignedData / EnvelopedData 样本，作为回归基线入库，防止实现漂移。

## 8. 迁移步骤

1. 在 `feat/support-smime-rust` 上新增纯 Rust 密码层（`core/src/smime/crypto/`），先用固定向量测通签 / 验 / 加 / 解。
2. 用 `cms` + `x509-cert` 重写 `certificate.rs`，替换 `certificate.rs` 的 OpenSSL 实现。
3. 重写 `cms.rs` 与 `message.rs`。
4. 补齐 `BodySource::Smime` 与 `app/smime/` 模块拆分，接入阅读区。
5. 删除 `crates/smime-ffi` 与 `openssl` 依赖，恢复工作区 `unsafe_code = "forbid"` 的统一约束。
6. 迁移互操作测试脚本，补固定测试向量。
7. 更新 `docs/architecture/smime.md`（依赖章节改为纯 Rust 选型说明，状态改为"已实现（纯 Rust）"）。

## 9. 风险

| 风险 | 应对 |
| --- | --- |
| `cms` crate 的签名 / 加密组装 API 不完整 | 先做最小可用原型验证 API 覆盖度；必要时参考 `cryptographic-message-syntax`（MPL-2.0，许可需评估）或自建最小 ASN.1 层 |
| RustCrypto 两代类型不互通 | 全程锁定 `der` 0.7 一代；升级单独作为独立任务 |
| 证书链验证能力弱于 OpenSSL | 信任决策自建；用固定测试向量 + 外部交叉验证兜底 |
| `rsa` 的 OAEP / PKCS#1 v1.5 差异 | 两种密钥传输算法都要覆盖，参照 `rsa` crate 的 `Oaep` 与 `Pkcs1v15` 两种加密 API |
| 许可 | `cms` / `x509-cert` / `pkcs8` 等为 MIT 或 Apache-2.0，与项目一致；若引入 MPL-2.0 的 `cryptographic-message-syntax` 需单独评估 |
| 工作量与风险显著高于原实现 | 分期交付；每期独立可评审、可回退 |
