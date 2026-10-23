# G Research Cockpit

面向个人科研工作的 Windows 本地桌面应用，使用 Tauri 2、React 19、TypeScript、Rust 和 SQLite。

当前源码版本为 **1.1.3**，数据库迁移为 **001–038**，文档核对日期为 **2026-10-19**。版本来源是 `package.json`、`src-tauri/tauri.conf.json` 和 `src-tauri/src/db/mod.rs` 中的 `LATEST_SCHEMA_VERSION`。本次 1.1.3 包含三批维护、侧栏自动收起及原生启动修复，发布状态见 [原生启动修复与发布记录](artifacts/frontend-startup-fix-20261019/启动修复与发布.md)。此前三批维护汇总见 [维护报告](artifacts/release-1.1.1-20261019/最终维护与发布报告.md)。

主导航包括：首页、邮件管家、科研项目、竞赛项目、个人文件、知识库、日历、成果墙、快速记录、日复盘、回收站和设置。

- 科研项目管理阶段、任务、实验、受管文件和文献关联。
- 知识库缓存 Zotero 本地元数据并管理项目关联；PDF 原件由 Zotero 管理。“全部知识卡片”可管理独立卡片，搜索结果也能打开对应卡片。
- 存量 GRC 文献与应用内 PDF 阅读器保留，可从已有项目文献关联进入。批注和知识卡片保存于 GRC，不改写原 PDF。
- 邮件、日历、快速记录、日复盘和成果记录支持日常科研流程。
- 数据目录、回收站、三版本历史、完整备份、恢复、业务导出与诊断承担数据维护。

## 开发与验证

安装 Node.js（项目要求 >=22.22.0）、Rust 和 Windows 构建工具后：

```powershell
npm ci
npm run tauri:dev
```

常用检查：

```powershell
npm run typecheck
npm test
npm run build
python scripts/validate_project.py
npm run check:rust
```

运行前应先阅读 [Windows 构建指南](docs/BUILD_WINDOWS.md)。安装包生成与校验流程见其中的 Release 章节。

## 文档与目录

- [文档中心](docs/README.md)：操作手册、功能速查、PDF、邮件、数据安全与构建说明。
- `src/`：当前前端；`src-tauri/src/`：后端；`src-tauri/migrations/`：完整历史迁移；`scripts/`：仍使用的维护工具。
- `artifacts/release-1.1.1-20261019/`：此前三批维护报告、当时的验证记录及清理清单。
- `dist/release/v1.1.3/`：本次 Windows 安装包及 SHA-256 清单。
- `dist/portable/v1.1.3/g-research-cockpit.exe`：本次免安装运行程序。
- `artifacts/frontend-startup-fix-20261019/`：当前启动修复、构建及原生界面验证记录。
- `artifacts/sidebar-fix-20261019/`：此前侧栏修复记录；1.1.2 交付已撤回。
- 旧安装包、历史归档、修改前快照和旧审计材料按用户要求在新包验证后删除。

`node_modules/`、`dist/` 和 `src-tauri/target/` 有各自的依赖或构建用途。不要按目录名称直接删除数据、发布安装包或 Office 空白模板。
