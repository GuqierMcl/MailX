# 初始架构选型记录

状态：**Accepted / Proposed 并存**。这里使用 ADR 保存当前判断与取舍；各记录分别注明已采用与仍待讨论的部分，不是不可更改的长期决策。

| 记录 | 初始建议 | 状态 |
| --- | --- | --- |
| [0001](0001-shared-core-and-hosts.md) | 合并 core / infra，顶级目录、桌面先行、服务器随后 | Accepted，桌面与共享核心已实现，服务器决策见 0006 |
| [0002](0002-stack-and-storage.md) | Rust / Tauri、React + Vite + shadcn、rusqlite 与 ts-rs | 基础选型、IMAP / SMTP、FTS5 与 blob 存储已落地；OAuth 等仍规划 |
| [0003](0003-ai-and-agent-boundaries.md) | 内置 Rust AI 与受限 MCP Server | Proposed，能力范围与接入方式由 0004 修订 |
| [0004](0004-shared-tool-layer.md) | 内置 Agent 与本地 / 远程 MCP 共用工具层，工具集按入口相交 | Accepted，本地 MCP、内置助手与远程 MCP 共用工具层 |
| [0005](0005-builtin-agent-loop.md) | 内置 AI 自建流式客户端与智能体循环，不引入 rig / genai 等框架 | Proposed，尚无实现 |
| [0006](0006-server-multi-client-backend.md) | Server 作为浏览器与远程 MCP 的多客户端后端 | Accepted，Web 认证、租户隔离、独立正文源与远程 MCP 已实现 |
| [0007](0007-wal-read-snapshot-pool.md) | 单写入服务配合有界只读 SQLite WAL 快照连接池（`ReadServicePool`） | Accepted，已实现 |

这些记录可以在早期直接修订。若后续已有实现或公开讨论需要保留历史，再将旧记录标记 Superseded 并链接新方案；不要求每次探索都创建新 ADR，也不因偏离启动愿景额外设置审批。实际实现状态在相应架构文档维护。
