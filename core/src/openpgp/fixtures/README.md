# OpenPGP 测试数据

这些文件全部由 GnuPG 2.4 在临时密钥环中生成，只用于测试，不属于任何真实身份（地址均为 `example.com`）。修改或重新生成后，用 `cargo test -p mailx-core --lib openpgp` 核对。

| 文件 | 内容 |
| --- | --- |
| `gnupg-rsa-public.asc` | RSA-3072 签名 / 认证主密钥与 RSA-3072 加密子密钥，均在创建两年后到期；用户 ID 带自签名和另一把 Ed25519 密钥的第三方认证 |
| `gnupg-rsa-secret.asc` | 同一密钥的私钥，口令为 `gpg test passphrase` |
| `gnupg-rsa-fingerprint.txt` | 该密钥的指纹 |
| `pgp-mime-signed.eml` | Thunderbird 式 PGP/MIME 邮件：加密实体带受保护主题 `Quarterly numbers`、正文与附件 `notes.txt`，由该密钥签名并加密给它 |
| `pgp-mime-other-recipient.eml` | 同一实体，只加密给另一把不导入的密钥 |
| `other-recipient-key-id.txt` | 那把密钥加密子密钥的密钥 ID |
| `inline-encrypted.eml` | 纯文本正文中的内联 PGP 块（只加密、不签名），块前后各有一行文字 |
| `signed-mime.eml` | RFC 3156 `multipart/signed`，由该密钥签名，不加密 |
| `cleartext-signed.eml` | 只含明文签名块的纯文本邮件（含需要去转义的 `- ` 行） |
| `pgp-mime-signed-inner.eml` | 先签名（`multipart/signed`）后加密、加密层内没有内嵌签名的 PGP/MIME 邮件 |

## 重新生成密钥

```sh
export GNUPGHOME="$(mktemp -d)"
gpg --batch --pinentry-mode loopback --passphrase 'gpg test passphrase' \
  --quick-gen-key 'GnuPG Test <GnuPG-Test@example.com>' rsa3072 sign 2y
FPR=$(gpg --list-keys --with-colons gnupg-test@example.com | awk -F: '/^fpr/{print $10; exit}')
gpg --batch --pinentry-mode loopback --passphrase 'gpg test passphrase' --quick-add-key "$FPR" rsa3072 encr 2y
gpg --batch --pinentry-mode loopback --passphrase '' --quick-gen-key 'Signer <signer@example.com>' ed25519 cert,sign never
SFPR=$(gpg --list-keys --with-colons signer@example.com | awk -F: '/^fpr/{print $10; exit}')
gpg --batch --pinentry-mode loopback --passphrase '' -u "$SFPR" --quick-sign-key "$FPR"
gpg --armor --export "$FPR" > gnupg-rsa-public.asc
gpg --batch --pinentry-mode loopback --passphrase 'gpg test passphrase' --armor --export-secret-keys "$FPR" > gnupg-rsa-secret.asc
echo "$FPR" > gnupg-rsa-fingerprint.txt
```

## 重新生成邮件

`generate-messages.sh` 用上面的私钥生成全部六封邮件与 `other-recipient-key-id.txt`。生成后把 `.eml` 转为 LF 行尾（仓库按 `.gitattributes` 保存 LF），使本地测试与 CI 读到相同的字节：

```sh
bash generate-messages.sh .
for f in *.eml; do tr -d '\r' < "$f" > "$f.tmp" && mv "$f.tmp" "$f"; done
```

## 用 GnuPG 检查 MailX 生成的邮件

`compose_tests.rs` 中的 `writes_gnupg_interop_samples_when_asked` 在设置 `MAILX_GPG_INTEROP_DIR` 时，用测试私钥生成一封只签名、一封签名并加密的邮件并写入该目录：

```sh
export MAILX_GPG_INTEROP_DIR="$(mktemp -d)"   # Windows 上用 Windows 路径
cargo test -p mailx-core --lib openpgp::compose_tests::writes_gnupg_interop_samples_when_asked
export GNUPGHOME="$(mktemp -d)"
gpg --batch --pinentry-mode loopback --passphrase 'gpg test passphrase' --import gnupg-rsa-secret.asc
gpg --verify "$MAILX_GPG_INTEROP_DIR/signed-part.asc" "$MAILX_GPG_INTEROP_DIR/signed-part.txt"
gpg --batch --pinentry-mode loopback --passphrase 'gpg test passphrase' --decrypt "$MAILX_GPG_INTEROP_DIR/encrypted.asc"
```

两条命令都应报告 `Good signature`，解密结果为带 `protected-headers="v1"` 与受保护主题的 MIME 实体。
