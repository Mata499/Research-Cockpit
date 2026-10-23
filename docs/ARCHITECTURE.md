# G Research Cockpit v1.1 当前技术架构

> 技术栈固定：Tauri 2 + React 19 + TypeScript + Rust + SQLite  
> 当前数据库迁移：038  
> 架构目标：本地优先、文件数据安全、桌面交互、可恢复操作

---

# 1. 总体分层

```text
React 19 + TypeScript
        │
        │ Tauri invoke / event
        ▼
Rust Commands
        │
        ▼
领域 Services
文件 / PDF / OCR / 邮件 / 备份 / 恢复 / 导出 / 诊断 / journal
        │
        ├────────► 本地受管文件系统
        │
        ▼
r2d2 + rusqlite
        │
        ▼
SQLite WAL / FTS5
```

前端负责交互和状态展示，不直接执行 SQL，也不直接实现受管文件事务。

---

# 2. 前端层

主要技术：

- React 19；
- TypeScript；
- React Router；
- Zustand；
- Vite；
- Tauri JS API；
- pdfjs-dist 6.2.108。

职责：

- 主导航和页面；
- 模态框、右键菜单、tooltip；
- 文件拖拽和选择器交互；
- 异步 Tauri command 调用；
- stale request / 页面卸载防护；
- PDF Editor UI；
- 全局快捷键和桌面行为；
- Error Boundary。

PDF Editor 采用动态加载，避免主应用启动时同步加载完整 pdf.js。

---

# 3. Rust Command 层

Command 层负责：

- 参数验证；
- 路径和 ID 边界控制；
- 从前端接收任务；
- 把阻塞文件/PDF/邮件工作放到合适的后台任务；
- 调用领域 service；
- 返回明确错误。

典型领域：

- projects；
- files；
- personal_files；
- competitions；
- knowledge；
- pdf_reader；
- mail；
- workflow；
- settings/export 等。

---

# 4. SQLite

数据库使用 `rusqlite + r2d2`。

当前 migration：

```text
001 ... 038
```

关键领域包括：

- 科研项目、阶段、任务；
- 实验记录；
- 项目受管文件和文件版本；
- 动态项目文件分类；
- 竞赛项目、竞赛文件夹、竞赛文件、竞赛代码版本；
- 个人文件夹、个人文件、个人文件版本；
- 文献、文献文件夹、摘要、笔记、知识卡片、项目关联；
- PDF 阅读状态、书签、批注、页面文本/OCR 索引；
- Todo、日历、日复盘、快速记录、成果；
- 邮件账号、文件夹、消息、附件、同步状态；
- 回收站、通知、导出、备份、日志和设置。

数据库采用 WAL 等 SQLite 能力，并使用 FTS 支持部分全文索引。

---

# 5. 文件系统

用户选择本地数据根目录。

概念结构：

```text
<data-root>/
├─ database / g_research_cockpit.db
├─ projects/
├─ knowledge/
├─ personal-files/
├─ competition-files/
├─ mail/
├─ backups/
├─ exports/
├─ trash/
└─ cache/
```

数据库记录和物理文件共同构成业务数据。

所有用户输入的文件名/目录名必须经过：

- Windows 非法字符验证；
- 安全组件验证；
- 受管根目录限制；
- 路径规范化；
- 目录穿越防护。

---

# 6. 文件操作安全模型

关键文件操作采用：

```text
prepare journal
→ staged / copying
→ 物理文件提交
→ SQLite 提交
→ finalize journal
```

异常退出后由启动恢复读取 journal，并根据磁盘和数据库状态完成或回滚。

当前涉及：

- 受管项目文件；
- 个人文件；
- 竞赛文件；
- 回收站；
- 整文件夹导入；
- 历史版本恢复。

---

# 7. 历史版本

三个文件域支持最近 3 个内容版本：

```text
managed project file
personal file
competition code file
```

历史版本物理快照保存在受管数据目录内，并由数据库版本表引用。

竞赛证书不进入内容版本机制。

---

# 8. 回收站

删除受保护实体时，不直接永久删除原文件，而是：

```text
业务实体快照
+
物理资源移动到 trash
+
trash_items
```

恢复时重新建立实体和关系。永久清空才删除对应物理资源。

支持文件历史的实体在删除/恢复时同时保护版本快照。

---

# 9. PDF Editor 架构

```text
pdf.js loading task / worker
        ↓
PDFDocumentProxy
        ↓
可见页窗口
        ├─ Canvas
        ├─ Text Layer
        ├─ Annotation Layer
        ├─ Persistent Highlight Layer
        └─ OCR Text Layer（扫描页）
```

资源控制：

- 可见页 ± overscan；
- renderTask cancel；
- Text/Annotation layer 销毁；
- Canvas backing store 清零；
- `page.cleanup()`；
- Worker/loading task 生命周期；
- Canvas 像素预算；
- 重型页面渲染并发限制；
- 缩略图虚拟化和有界缓存。

批注几何以页面坐标保存，不依赖屏幕像素。

---

# 10. 扫描 PDF OCR

后端使用本地：

```text
pdftoppm
→ 页面图像
→ Tesseract TSV
→ OCR 文字 + 词级坐标
```

坐标缓存位于可重建缓存目录。PDF 内容变化时缓存签名失效。

前端只在没有可靠原生 Text Layer 的页面叠加 OCR Text Layer。

---

# 11. 邮件架构

邮件同步主要包括：

```text
账号配置
→ Windows Credential Manager 读取凭据
→ IMAP/OAuth2
→ 增量 UID 游标
→ MIME 解析
→ SQLite 元数据
→ .eml spool / attachment files
```

可靠性：

- taskId/cancel；
- 账号级互斥；
- 有界超时；
- 瞬态网络有限指数退避；
- 认证错误不盲目重试；
- 大正文/附件不使用大型 Base64 JSON 传输。

---

# 12. 备份与恢复

完整备份包含数据库和受管文件目录。

恢复使用 staged/保护性流程，避免直接破坏当前数据后才发现备份不可用。

数据目录迁移同样复制受管数据，而不是只修改设置字段。

---

# 13. 诊断与日志

诊断中心可以检查：

- schema；
- 受管文件路径；
- 历史版本路径；
- 个人/竞赛文件路径等。

脱敏诊断导出只输出必要的版本/健康/运行日志信息，并过滤凭据、正文和真实数据根目录。

---

# 14. 安全边界

- 本地单用户模式；
- 前端不持有数据库写权限；
- 密码/授权码/OAuth token 不进入普通 SQLite 明文字段；
- PDF 批注不修改原 PDF；
- 当前知识库通过 Zotero 本地 API 缓存元数据，PDF 原件与分类由 Zotero 管理；原 GRC 文献数据及阅读工作流保留；
- 普通文件区域不使用扩展名白名单；
- Windows 管理员拖拽限制由操作系统安全模型决定。

## 当前知识库与迁移来源

`ZoteroKnowledgePage` 是主知识库入口，并按需加载 `KnowledgePage` 导出的知识卡片管理器。后者及其识别/预览依赖不能按文件名视为废弃。Zotero 缓存、文库身份和项目关联分别由 037/038 迁移维护；诊断与脚本统一读取 `db::LATEST_SCHEMA_VERSION`。
