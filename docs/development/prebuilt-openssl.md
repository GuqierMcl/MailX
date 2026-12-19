# 预构建 OpenSSL，加速 CI 与打包

S/MIME 通过 `openssl = { features = ["vendored"] }` 使用 OpenSSL。vendored 会在
首次编译时从 C 源码构建 OpenSSL（openssl-src，目前 `3.6.1` / `300.6.1`），
冷缓存下每个平台耗时约 8–30 分钟，是 Rust 任务超时与打包缓慢的主因。

OpenSSL 的构建结果是一个确定性的 *install 前缀*（`include/` + `lib/libssl.a`、
`libcrypto.a`），只取决于 openssl-src 版本与目标平台。本方案把它构建一次并缓存，
后续让 openssl-sys 直接复用，从而跳过 C 编译。

## 工作方式

- `scripts/prebuilt-openssl.sh`：计算缓存键、从一次 vendored 构建中抓取 install
  前缀并校验、输出供 openssl-sys 使用的环境变量。
  - 缓存键：`mailx-openssl-v1-<平台>-<openssl-src 版本>`，例如
    `mailx-openssl-v1-windows-x64-msvc-300.6.1-3.6.3`。`Cargo.lock` 中版本变化
    时键随之变化，自动构建新前缀。
  - 平台由 `RUNNER_OS` / `RUNNER_ARCH` 推断；前缀缓存在工作区的
    `.mailx-openssl/<平台>/`（已被 gitignore）。
- `.github/actions/prebuilt-openssl`：可复用步骤，两种模式：
  - `restore`（CI、打包）：只读取共享缓存；命中则写入
    `OPENSSL_NO_VENDOR=1`、`OPENSSL_STATIC=1`、`OPENSSL_DIR=<前缀>`，让
    openssl-sys 跳过 vendored；未命中则静默回退到原 vendored 构建，行为与
    本方案引入前一致。
  - `build`（预热）：缓存未命中时编译一次、抓取并保存前缀。
- `.github/workflows/prebuilt-openssl.yml`：预热工作流，矩阵覆盖 6 个平台
  （Linux x64/ARM64、macOS x64/ARM64、Windows x64/ARM64）。在默认分支的
  `Cargo.lock` 或脚本变化时自动运行，也可在 Actions 页手动 `Run workflow`。

缓存保存在默认分支，Pull Request 能恢复基分支缓存但不能写入，因此所有 PR 都
受益且不会把共享缓存挤出配额。

## 首次启用

1. 在默认分支（`main` 或 `master`）上运行一次 **Prebuilt OpenSSL** 工作流
   （手动触发即可）。它会为 6 个平台各构建并保存一份前缀。
2. 之后 CI 与各平台打包会自动恢复匹配的前缀；日志出现
   `Using cached OpenSSL prefix; openssl-sys vendored C build skipped.` 即表示命中。
3. 升级 openssl-src 后，重新运行一次预热工作流生成新键对应的前缀。

## 正确性边界

- **平台隔离**：缓存键含平台，避免把 x64 的前缀用在 ARM64，或把 MSVC 的用在 GNU。
- **版本隔离**：`verify` 比对 `opensslv.h` 里的版本与 `Cargo.lock`，不符即视为未命中。
- **iOS 交叉编译**：CI 的 macOS 任务里，全局 `OPENSSL_NO_VENDOR=1` 会让 iOS 目标
  误用 host 前缀。`Check mobile-ffi iOS targets` 步骤用
  `AARCH64_APPLE_IOS_OPENSSL_NO_VENDOR=0`（及 simulator 同名变量）强制 iOS 目标
  继续 vendored；openssl-sys 的目标前缀变量优先于全局变量。
- **Linux 容器打包**：`linux-appimage.yml` 与 `release.yml` 的 Linux 构建发生在
  ubuntu:22.04 容器中。仓库被以同路径挂载进容器，`scripts/build-linux-installers.sh`
  在检测到已恢复的前缀时把 `OPENSSL_*` 透传进容器，链接由容器内 gcc 完成。

## 验证

- 校验前缀：`bash scripts/prebuilt-openssl.sh verify <前缀目录>`
- 查看环境变量：`bash scripts/prebuilt-openssl.sh export-shell <前缀目录>`
- 预热工作流跑通后，CI 日志应不再出现 `Compiling openssl-src`，各平台 Rust
  任务与打包耗时显著下降。
