# G Research Cockpit v1.1.4 文档中心

> 更新时间：2026-10-19  
> 当前产品基线：**v1.1.4 源码基线**  
> 当前数据库：**migration 001–040**

本目录分为“用户使用”“数据安全”“开发维护”三类文档。日常使用优先阅读用户操作手册；只有在安装、迁移、备份、构建或排错时再查维护文档。

## 1. 用户使用文档

| 文档 | 适用场景 |
|---|---|
| [USER_MANUAL.md](./USER_MANUAL.md) | **完整用户操作手册**。从首次启动到首页、邮件、科研项目、竞赛项目、个人文件、知识库、PDF、日历、成果墙、快速记录、日复盘、回收站、设置，逐模块写明操作步骤 |
| [FEATURE_REFERENCE.md](./FEATURE_REFERENCE.md) | 功能速查表、文件操作能力矩阵、快捷键和模块边界 |
| [PDF_EDITOR_GUIDE.md](./PDF_EDITOR_GUIDE.md) | PDF.js 阅读器、搜索、缩略图、高亮、书签、批注、OCR 坐标层、批量科研联动的详细说明 |
| [MAIL_MANAGER_GUIDE.md](./MAIL_MANAGER_GUIDE.md) | QQ、163、自定义 IMAP、Gmail / Outlook OAuth2 配置、同步、附件、星标和安全说明 |
| [DATA_SAFETY_AND_RECOVERY.md](./DATA_SAFETY_AND_RECOVERY.md) | 数据目录、三版本历史、回收站、备份恢复、数据迁移、清空数据和故障恢复 |
| [G_Research_Cockpit_Windows_Installation_Guide.md](./G_Research_Cockpit_Windows_Installation_Guide.md) | Windows 全新电脑安装、Node/Rust/MSVC/WebView2、Poppler/Tesseract 与运行步骤 |

## 2. 当前产品与工程状态

| 文档 | 用途 |
|---|---|
| [PRODUCT_BASELINE_V3.md](./PRODUCT_BASELINE_V3.md) | 当前有效产品范围、导航和模块边界 |
| [IMPLEMENTATION_STATUS_CURRENT.md](./IMPLEMENTATION_STATUS_CURRENT.md) | 当前源码能力、当前数据库和工程状态 |
| [KNOWN_ISSUES.md](./KNOWN_ISSUES.md) | 当前已知限制、设计边界和使用注意事项 |
| [ARCHITECTURE.md](./ARCHITECTURE.md) | React/Tauri/Rust/SQLite、文件系统、PDF、邮件与 journal 架构 |

## 3. 开发、构建和发布

| 文档 | 用途 |
|---|---|
| [BUILD_WINDOWS.md](./BUILD_WINDOWS.md) | 开发运行、类型检查、Rust 门禁、Tauri 构建 |
| [RELEASE_CHECKLIST.md](./RELEASE_CHECKLIST.md) | 当前版本发布前代码门禁和基础功能冒烟检查；**不要求压力测试** |
| [DOCUMENT_POLICY.md](./DOCUMENT_POLICY.md) | 当前文档保留、归档和历史资料规则 |

当前主知识库使用 Zotero 元数据与独立知识卡片；存量 GRC 文献与应用内 PDF 工作流保留。文档反映源码，v1.1.4 已包含 1.1.3 的三批维护与侧栏修复，并叠加数据安全与邮件修复；发布记录保存在仓库外的本地 `artifacts/` 目录（不纳入版本控制）。

## 4. 维护与清理记录

旧阶段文档、历史源码归档、修改前快照及旧审计材料按用户要求清理。三批维护的完成内容与验证范围保存在仓库外的本地最终报告里（`artifacts/` 未纳入版本控制）。

当前判断顺序为：当前源码与 migration 001–040、用户手册、产品基线与实现状态、构建和数据安全文档。

## 5. 推荐阅读顺序

第一次使用：

```text
Windows 安装指南
→ USER_MANUAL 首次启动
→ 首页 / 科研项目 / 知识库
→ PDF_EDITOR_GUIDE
→ DATA_SAFETY_AND_RECOVERY
```

开发维护：

```text
ARCHITECTURE
→ BUILD_WINDOWS
→ IMPLEMENTATION_STATUS_CURRENT
→ RELEASE_CHECKLIST
```

最新原生启动修复与发布验证记录保存在仓库外的本地 `artifacts/frontend-startup-fix-20261019/` 目录（不纳入版本控制）。
