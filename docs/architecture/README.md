# 架构文档

状态：**桌面与 Web 宿主、本地与远程 MCP 已有实现** · 账号、同步与 IDLE、隔离阅读、本地全文搜索、整理邮件、富文本发信、附件与内嵌图片、邮件翻译、应用内更新及中英文界面已有实现。各功能的真实服务商与平台证据见[验证指引](../development/validation.md)；这些方案可由后续设计修订或替换。

| 文档 | 主要问题 |
| --- | --- |
| [总览](overview.md) | 模块如何划分，代码放在哪里，依赖指向哪里 |
| [自建 Exchange](exchange-ews.md) | 独立 EWS 账号、自动发现、NTLMv2、身份映射与共用收发队列 |
| [账号配置](account-configuration.md) | 账号、认证、路由、凭证恢复和操作生命周期 |
| [凭据保险库](secret-vault.md) | macOS 上把所有密码合并为单个系统凭据条目（已实现，其他平台不变） |
| [端到端加密同步与备份](e2ee-sync.md) | Proposed：Layer 1 跨设备 E2EE 同步（WebDAV / S3 / GitHub Gist / Gitee）、HLC + 90 天墓碑、离线 `.mailxbak`、静默防抖调度与「设置 → 同步与备份」 |
| [OpenPGP](openpgp.md) | 已实现（仅自动测试）：生成、导入、在线查找、改有效期、备份、吊销密钥与私钥保护；阅读时在内存中解密、隔离显示解密后的 HTML 并检查三种签名；加密 / 签名发送 |
| [应用内更新](updater.md) | 检查、下载、验签安装、退出时更新与发版规则 |
| [桌面生命周期](desktop-lifecycle.md) | 关窗、后台与托盘、安全退出、登录自动启动与静默启动 |
| [数据库迁移与启动](database-migrations.md) | Implemented：版本化迁移、v1 兼容和业务启动准入 |
| [同步与发信](mail-sync.md) | 账号生命周期、增量同步、断网恢复与防重复发送 |
| [移动邮件到文件夹](mail-move.md) | 移动到服务器文件夹的本地先行、`COPYUID` 改键与兜底规则；第一期已实现 |
| [验证码识别](verification-codes.md) | core 本地规则识别、歧义结果、MIME 预算、开发探测与原生通知复制；平台交互待验 |
| [日程与待办识别](action-items.md) | Proposed：L0 .ics / L1 本地正文高亮 / L2 内置 AI 提取、统一编辑确认、本机状态持久化与分阶段系统日历/待办写入 |
| [邮箱服务商兼容层](provider-compatibility.md) | 主干接口与服务商模块边界、服务商识别、已发送副本身份与对账 |
| [邮箱别名](identities.md) | 第一期已实现（仅自动测试）：账号的多个发件地址、回复时自动匹配、发信与 MCP 规则及分期 |
| [写信与发送](sending.md) | 富文本草稿、写信窗口、附件与内嵌图片、SMTP 队列与已发送副本 |
| [存储与搜索](storage-search.md) | 数据身份、表结构、缓存、全文索引和一致性备份 |
| [本地优先邮件数据模型演进](local-first-mail-model.md) | Proposed：读路径去游标耦合、离线所有权与 Blob 保护、本机容器、`.eml` 导入导出与 POP3 数据底座 |
| [阅读优先](reading-first.md) | Implemented：附加功能出错只影响自己，前后端兜底、钩子隔离、日志与测试要求 |
| [网络与安全](network-security.md) | 代理、OAuth、密钥、HTML、日志和外部数据访问 |
| [远程图片调研与优化](remote-image-loading.md) | Implemented：外部项目证据、图片兼容、代理信任策略；真实代理矩阵待补 |
| [工具层与调用入口](agent-tools.md) | 共享工具、授权和结果整形；本地 MCP、内置助手与远程 MCP 共用工具层 |
| [AI 交互界面](ai-chat-ui.md) | Proposed：自建的 AI 共用构件、各入口形态、动效时长与缓动、流式与长对话的性能要求 |
| [内置 AI 工具权限](ai-permissions.md) | Proposed：内置 AI 与 MCP 能力对齐；读取与整理直接执行、整理可撤销，发信默认每次确认，需要确认时由 core 暂停运行等待主窗口回应 |
| [整理邮件工具](mail-organize-tools.md) | MCP 标记、归档、同步刷新与打开草稿，查询增强、事件和精确撤销 |
| [发送与附件工具](mail-send-tools.md) | MCP 直接发信、发送结果与取消、草稿附件增删 |
| [Web 服务器宿主](web-server.md) | 单实例运行时、主人认证、正文隔离、远程 MCP 与出站策略 |
| [移动端宿主](mobile.md) | Accepted：Expo React Native + C-ABI 薄桥复用 core、隔离 WebView 正文、系统凭据库、Android OpenSSL 根证书注入与移动生命周期；待实施 |
| [桌面与 Web](desktop-web.md) | 两种宿主、前端数据流、进程生命周期和部署 |
| [界面设计语言](ui-design.md) | 画布与浮动岛屿、无分割线、自有外壳组件、标题栏插槽与命令面板 |
| [移动端界面设计语言](mobile-ui-design.md) | iOS 液态玻璃与 Android 扁平控件双端原语、按钮纯图标/纯短文本二选一、单手悬浮操作舱与轻量动效 |
| [「此刻」页面](now-page.md) | 第一期 Implemented（无 AI，仅自动测试与浏览器预览）；AI 部分 Proposed：占满主岛的问候与概览页，本地统计为底、AI 概述与对话为可选增强，动效与分期 |
| [邮件翻译](translation.md) | Implemented（仅自动测试）：打开邮件后经用户选定的翻译服务保留版式翻译，数据披露与同意、分段回写的安全不变量、专用网络路由、本机缓存与限额 |
| [AI 服务商与模型配置](ai-providers.md) | Implemented（仅自动测试）：连接模型服务商、内置服务商表、models.dev 目录、模型列表与测试调用、图标和密钥保存；尚无功能使用模型 |
| [中英文文本适配](internationalization.md) | Implemented：界面、错误、语言设置、多窗口同步及 Rust 文本；三平台体验待验，区域格式化 Planned |

接口结构以[应用契约](../contracts/app-api.md)与 [MCP 契约](../contracts/mcp.md)为入口；模型执行另见 [AI Runtime](../ai-runtime/README.md)，两者共用的工具层见[工具层与调用入口](agent-tools.md)。
