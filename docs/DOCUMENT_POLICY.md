# G Research Cockpit 文档管理规则

> 当前有效产品基线：v1.1.4 源码基线  
> 原则：**当前文档只描述当前源码事实；历史阶段资料只用于追溯。**

---

# 1. 根目录

长期保留：

```text
README.md
CHANGELOG.md
```

`CHANGELOG.md` 持续记录各版本变更，与根 README 一起长期保留；阶段性 Hotfix 和临时验证报告仍按历史资料管理。

根 README 只负责：

- 产品简介；
- 主导航；
- 主要能力；
- 文档入口；
- 最基本的运行/验证命令。

不要把阶段 Hotfix、增量覆盖说明长期堆在根目录。

---

# 2. docs 当前有效文档

## 用户文档

```text
README.md
USER_MANUAL.md
FEATURE_REFERENCE.md
PDF_EDITOR_GUIDE.md
MAIL_MANAGER_GUIDE.md
DATA_SAFETY_AND_RECOVERY.md
G_Research_Cockpit_Windows_Installation_Guide.md
```

## 产品/工程文档

```text
PRODUCT_BASELINE_V3.md
IMPLEMENTATION_STATUS_CURRENT.md
KNOWN_ISSUES.md
ARCHITECTURE.md
```

## 构建/发布文档

```text
BUILD_WINDOWS.md
RELEASE_CHECKLIST.md
DOCUMENT_POLICY.md
```

---

# 3. 历史资料

旧 PRD、阶段交付说明、Hotfix、旧验证报告、历史源码归档和修改前快照已按用户要求清理。保留当前有效源码、用户与工程文档，以及本次最终维护报告。数据库 migration 001–040 是升级所需源码，必须完整保留。

---

# 4. 信息优先级

发生冲突时：

```text
当前源码 + migration 001–040
        ↓
USER_MANUAL / FEATURE_REFERENCE
        ↓
当前产品基线 / 实现状态
        ↓
ARCHITECTURE / BUILD / 数据安全文档
        ↓
最终维护与发布记录
```

---

# 5. 每次功能修改后的文档同步规则

如果后续修改了：

- 主导航；
- 页面字段；
- 文件操作；
- PDF 操作；
- 邮箱设置；
- 数据安全行为；
- 数据库迁移；
- 快捷键；
- 构建命令；

至少检查并更新：

```text
README.md
docs/USER_MANUAL.md
docs/FEATURE_REFERENCE.md
docs/IMPLEMENTATION_STATUS_CURRENT.md
```

然后按具体领域同步 PDF/邮件/数据安全/架构文档。

---

# 6. 不要在当前文档里保留已修复问题

例如某功能已经完成，就不要继续在 `KNOWN_ISSUES.md` 写“尚未实现”。

如果只是历史上曾经出错，应在维护报告中说明处理结果，不再作为当前用户限制。

---

# 7. 文档语言

- 用户文档：中文为主；
- 命令、路径、协议名、代码符号保持原始英文；
- 操作步骤使用实际界面名称；
- 不把未实现能力写成计划承诺；
- 对系统限制、需要外部工具的能力必须明确说明。

## 本次维护记录

本次最终报告位于 `artifacts/release-1.1.1-20261019/`。旧归档和快照按用户要求删除；后续如需保留新的归档，应采用独立目录并明确日期与用途。常规源码快照继续排除根 `archive/`。

当前迁移范围为 001–040，以 `src-tauri/src/db/mod.rs::LATEST_SCHEMA_VERSION` 与迁移目录为准。
