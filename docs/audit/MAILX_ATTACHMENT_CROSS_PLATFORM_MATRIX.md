# 附件打开与本地存储跨平台矩阵

状态：**审计完成，实测待 Phase 8 填写** · 专项：MAILX-ATTACHMENT-OPEN-02

## 1. 项目实际支持范围

依据 `desktop/tauri.conf.json`、`.github/workflows/{ci,release,linux-appimage}.yml`：

| 平台 | 架构 | 构建环境 | 产物 |
| --- | --- | --- | --- |
| macOS | arm64 | `macos-26` | `.app`、`.dmg`（已签名、公证） |
| macOS | x86_64 | `macos-26-intel` | `.app`、`.dmg` |
| Windows | x86_64 | `windows-2025` | NSIS 安装包（currentUser） |
| Windows | aarch64 | `windows-11-arm` | NSIS 安装包 |
| Linux | x86_64 | `ubuntu-24.04`，在 Ubuntu 22.04 容器内构建 | `deb`、`rpm`、`AppImage` |
| Linux | aarch64 | `ubuntu-24.04-arm` | `deb`、`rpm`、`AppImage` |

- Linux 最低依赖 `libc6 >= 2.35`，即 Ubuntu 22.04 及之后。
- 本专项不缩小任何平台支持范围。

## 2. CI 覆盖

`.github/workflows/ci.yml` 的 `rust` 作业矩阵：

| 运行器 | 何时跑 | PR 默认执行的测试 |
| --- | --- | --- |
| `ubuntu-24.04` | 只要 Rust 代码变化 | 全量测试 |
| `macos-26` | `desktop_matrix` 或 `mobile_ios` 为真 | 平台相关改动时全量；否则只 clippy |
| `windows-2025` | 仅 `desktop_matrix` 为真 | 平台相关改动时全量；否则只 clippy |
| `windows-11-arm` | 仅 `desktop_matrix` 为真 | 同上 |

本专项改动 `desktop/` 与共享 Rust，属于平台相关改动，四个运行器都会执行全量 Rust 测试；前端作业覆盖 `typecheck`、`lint`、`frontend:test` 与打包构建。

**注意**：CI 只能证明「编译通过 + 自动测试通过」，不能替代真实桌面行为验证。

## 3. 平台能力矩阵（设计目标）

| 能力 | macOS | Windows | Linux | 归属 |
| --- | --- | --- | --- | --- |
| 用系统默认应用打开 | `open`（经 opener 插件） | Shell 关联（`ShellExecute`） | `xdg-open` 等桌面关联 | 宿主适配层 |
| 应用数据目录 | `~/Library/Application Support` | `%APPDATA%` | `$XDG_DATA_HOME` 或 `~/.local/share` | 已有 `desktop/src/storage_location.rs` |
| 附件副本目录 | `<data_dir>/opened-attachments` | 同左 | 同左 | 统一业务核心 |
| 只读保护 | POSIX 权限位（`chmod 0444`），必要时评估 ACL | 只读属性（FILE_ATTRIBUTE_READONLY），必要时评估 NTFS ACL | POSIX 权限位 | 宿主适配层 |
| 清理自身只读副本 | 删除目录即可（父目录可写） | 需先清除只读属性再删除 | 删除目录即可 | 宿主适配层 |
| 打开中文件的删除 | 通常成功（引用计数未归零时延后释放） | 通常失败（共享模式） | 取决于是否 `unlink` 已打开文件 | 统一逻辑 + 平台差异 |
| 符号链接 | 支持；`symlink_metadata` 可识别 | 创建需特权，但仍需防御 | 支持 | 统一逻辑 |
| 可执行格式识别 | Mach-O（`0xFEEDFACE`/`0xFEEDFACF`/`0xCAFEBABE`） | PE（`MZ`）、`.exe/.msi/.bat/.cmd/.ps1` | ELF（`\x7fELF`）、`.sh`、`.desktop` | 统一逻辑（按三种格式的并集判定，不按宿主分支） |
| 文本脚本 | `#!` 与 `.command/.sh` | `.bat/.cmd/.ps1` | `#!` 与 `.sh` | 统一逻辑 |
| 非 ASCII / 空格路径 | 支持 | 支持 | 支持 | 统一逻辑（不做路径拼接假设） |

设计约束：

- 业务核心（身份、存储、生命周期、清理、风险判定、设置）不出现 `cfg(target_os)` 分支。
- 平台差异只出现在宿主适配层的三个小函数：设为只读、清除只读、删除（失败可跳过）。
- 风险判定取三平台可执行格式的并集，避免「同一附件在不同平台结论不同」的隐性分支。

## 4. 平台行为差异与已知限制

| 项 | 差异 | 本专项处理 |
| --- | --- | --- |
| 只读语义 | POSIX 权限位只约束「写」；Windows 只读属性是可被程序忽略的提示 | 明确定位为「防误操作」，不宣传为安全机制 |
| 只读与删除 | POSIX 下可删只读文件（父目录可写）；Windows 下需先清属性 | 清理前统一尝试清除只读位，失败则跳过 |
| 文件占用 | Windows 独占打开会导致重命名/删除失败；Unix 通常不阻塞删除 | 替换失败不删旧文件，改用版本化临时副本或本次打开失败 |
| 默认应用缺失 | `open` 与 Shell 关联都会报错，Linux 无 `xdg-open` 时直接失败 | 统一映射为可读错误，不暴露路径 |
| ARM64 | 两个 Windows、两个 Linux、两个 macOS 架构 | 无架构相关代码，逻辑一致 |

## 5. 实测矩阵（Phase 8 填写）

本表初始状态必须如实反映：只有 macOS 可人工验证，其余为 CI 自动测试。

| 场景 | macOS arm64 | macOS x64 | Windows x64 | Windows arm64 | Linux x64 | Linux arm64 |
| --- | --- | --- | --- | --- | --- | --- |
| 普通附件直接打开（PDF/图片/Office） | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 不同邮件同名附件隔离 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 同一附件重复打开复用副本 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 只读保护生效 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 只读副本被 MailX 清理 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 文件被外部程序占用时替换 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 过期自动清理 / 手动清理 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 可执行附件确认与取消 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 无默认应用时的错误提示 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| 中文 / 空格路径 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |
| OpenPGP 附件直接打开 | 待测 | 待测 | 未验证 | 未验证 | 未验证 | 未验证 |

填写规则：

- 「通过」只写真实人工验证的结果，并附操作方式与观察到的现象。
- CI 编译或自动测试通过写「自动测试通过（未做人工验证）」，不得写成平台验收通过。
- 当前开发机为 macOS，Windows 与 Linux 无本地运行环境，交付报告必须保留这一未验证项。

## 6. 平台适配实现计划

| 模块 | 内容 |
| --- | --- |
| `core`（统一业务核心） | 附件身份与目录键、文件名安全、生命周期记录、清理判定、风险判定、设置结构与校验 |
| `desktop/src/attachment_open.rs`（新增，宿主适配） | 受控目录解析、只读设置/清除、原子写入、占用失败处理、系统默认应用打开、按平台删除 |
| `desktop/src/commands.rs` | IPC 边界：参数校验、授权、调用核心取字节、调用服务落盘与打开 |
| 前端 | 打开入口、风险确认对话框、附件存储设置分区、占用与清理操作 |

## 7. 结论

- 三平台范围明确且不缩减；差异集中在少量宿主函数中。
- 真实功能验收目前只有 macOS 可做，Windows/Linux 只能依赖 CI 自动测试，交付时必须如实标注。
