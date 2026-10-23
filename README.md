# G Research Cockpit

> 本地优先的科研工作台：项目、文献、邮件、日历与复盘，在一个窗口里闭环。

面向研究生与科研人员的 Windows 桌面应用。所有数据留在本机，不需要注册云端账号，也不把你的研究资料交给第三方服务。

---

## 它解决什么

科研工作通常散落在文件夹、邮件、Zotero、日历和一堆 Markdown 笔记里。G Research Cockpit 把这些环节收进同一个桌面应用，并且始终把**真实文件**放在一个你完全掌控的数据目录中——应用只是索引和整理它们。

## 功能

### 科研项目
项目阶段、任务与依赖、实验记录、受管文件、文献关联、进度汇总。文件按项目目录物理存放，支持历史版本与外部修改监控。

### 知识库与文献
缓存 Zotero 本地元数据并管理项目关联，PDF 原件仍由 Zotero 管理；存量文献可用内置 PDF 阅读器打开，批注、书签与阅读进度保存在应用数据库，不改写原 PDF。

### 邮件管家
多账号 IMAP 收信、SMTP 发信，支持 OAuth2（Gmail / Outlook）与授权码登录。会话聚合、附件下载与归档到个人文件、后台定时同步、桌面通知；远程图片默认可控，可对单封邮件临时放行。

### 日历与待办
本地日程、待办与日复盘，QQ 日历 / CalDAV 双向同步（含待办完成状态回写）。

### 数据安全
回收站（保留期内可恢复）、三版本历史、完整备份与恢复、业务数据导出、系统健康检查与脱敏诊断导出。备份与恢复走 staged 流程，恢复失败会自动回滚。

## 技术栈

| 层 | 技术 |
| --- | --- |
| 桌面外壳 | Tauri 2 |
| 前端 | React 19 + TypeScript + Vite + zustand + react-router |
| 后端 | Rust（rusqlite、reqwest、zip、lopdf） |
| 存储 | SQLite（WAL、外键约束、追加式迁移 001–040） |

## 快速开始

需要 Node.js ≥ 22.22.0、Rust 工具链与 Windows 构建工具。

```powershell
npm ci
npm run tauri:dev
```

构建安装包：

```powershell
npm run tauri:build
```

更完整的工具链与环境说明见 [Windows 构建指南](docs/BUILD_WINDOWS.md)。

## 数据与隐私

- **数据目录由你指定**，默认在“文档\G-Research-Workspace-Data”，与源码仓库完全分离。
- 邮箱密码与 OAuth 令牌存放在 **Windows 凭据管理器**，不写进数据库，也不进仓库。
- 仓库的 `.gitignore` 排除了数据库文件、构建产物与本地环境变量；真实科研数据不会出现在版本库里。
- 文件解析（PDF、邮件 MIME、压缩包）都在本地完成，只有 Crossref 查询与日历/邮件同步会访问网络。

## 质量与验证

```powershell
npm run typecheck                                     # 前端类型
npm test                                              # 前端单元测试
cargo test --manifest-path src-tauri/Cargo.toml       # 后端测试
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
npm run build                                         # 前端生产构建
```

`npm run check:rust` 里的 `cargo fmt --check` 目前会在 `calendar_sync.rs`、`planning.rs`、`caldav.rs` 三个历史文件上失败（纯格式问题，与功能无关）；对这三个文件执行一次 `cargo fmt` 即可恢复该门禁。

## 文档

- [文档中心](docs/README.md)
- [用户手册](docs/USER_MANUAL.md) · [功能速查](docs/FEATURE_REFERENCE.md)
- [架构说明](docs/ARCHITECTURE.md) · [数据安全与恢复](docs/DATA_SAFETY_AND_RECOVERY.md)
- [邮件管家指南](docs/MAIL_MANAGER_GUIDE.md) · [PDF 编辑器指南](docs/PDF_EDITOR_GUIDE.md)
- [已知问题与边界](docs/KNOWN_ISSUES.md) · [Windows 构建](docs/BUILD_WINDOWS.md)
- [Git 同步流程](docs/GITHUB_SYNC.md)

## 目录结构

```text
src/                    前端（页面、组件、lib、store、hooks）
src-tauri/src/          Rust 后端（commands、services、db、state）
src-tauri/migrations/   SQLite 追加式迁移 001–040
src-tauri/capabilities/ Tauri 权限与窗口能力
docs/                   用户手册、架构、数据安全、构建与发布文档
scripts/                构建、校验与维护脚本
```

## 版本

当前源码版本 **1.1.3**，数据库 schema **001–040**。变更记录见 [CHANGELOG](CHANGELOG.md)。
