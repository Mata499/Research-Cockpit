# G Research Cockpit v1.1.4 源码 发布检查清单

> 当前基线：v1.1.4 源码 / 应用版本 1.1.4 / SQLite migration 001–040  
> 本清单按用户当前决策：**不把压力测试作为发布必做项。**  
> 重点是代码门禁、安装构建和基础功能冒烟检查。

---

# 1. 源码与依赖

- [ ] `package-lock.json` 存在；
- [ ] `src-tauri/Cargo.lock` 存在；
- [ ] `pdfjs-dist` 锁定为 `6.2.108`；
- [ ] migration 001–038 全部存在并注册；
- [ ] 发布源码不包含用户数据库、邮箱授权码、OAuth token、私钥或 `.env` 敏感内容；
- [ ] 当前 README / docs 与实际功能一致。
- [ ] 邮件远程图片默认阻止，用户可单封临时显示或在设置中显式开启；
- [ ] `assetProtocol.scope` 不使用全盘通配符，运行时仅授权当前数据根目录；

- [ ] `package.json` / `package-lock.json` / `Cargo.toml` / `Cargo.lock` / `tauri.conf.json` 的应用版本均为 `1.1.4`；

---

# 2. 完整代码门禁

```powershell
cargo fmt --manifest-path .\src-tauri\Cargo.toml -- --check
cargo clippy --manifest-path .\src-tauri\Cargo.toml --all-targets --all-features -- -D warnings
cargo test --manifest-path .\src-tauri\Cargo.toml
# 发布机设置 GRC_PDF_REGRESSION_DIR；最终 -BuildInstaller 验证会强制执行真实 PDF 回归集
D:\Studies\nodejs\npm.cmd run typecheck
D:\Studies\nodejs\npm.cmd run build
python .\scripts\validate_project.py
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\run_e1_validation.ps1 -ProjectRoot "D:\Research-Cockpit"
python .\scripts\audit_query_plans.py
python .\scripts\release_check.py
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\run_v1_1_release_validation.ps1 -ProjectRoot "D:\Research-Cockpit"
```

如本次明确不运行私有真实 PDF 回归集、但仍需构建安装包，使用：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\run_v1_1_release_validation.ps1 -ProjectRoot "D:\Research-Cockpit" -BuildInstaller -SkipPdfRegression
```

- [ ] 所有命令退出代码 0；
- [ ] `validate_project.py` 显示 `VALIDATION PASSED`；
- [ ] Vite 只有允许的性能 warning，没有 TypeScript/build error；
- [ ] `run_e1_validation.ps1` 不会在验证前自动改写源码。

---

# 3. Windows 安装包与 Release 产物

最终构建统一执行：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File ".\scripts\build_windows_release.ps1" -ProjectRoot "D:\Research-Cockpit"
```

构建后应得到：

```text
dist\release\v1.1.4\
├─ *.exe / *.msi
├─ release-manifest.json
└─ SHA256SUMS.txt
```

独立复核：

```powershell
python ".\scripts\verify_release_artifacts.py" --project-root "D:\Research-Cockpit" --release-dir "D:\Research-Cockpit\dist\release\v1.1.4"
```

- [ ] 最终构建入口退出代码 0；
- [ ] `RELEASE ARTIFACT VERIFICATION PASSED`；
- [ ] 至少存在一个 `.exe` 或 `.msi` Windows installer；
- [ ] manifest 中文件大小与实际文件一致；
- [ ] manifest SHA-256 与实际文件一致；
- [ ] `SHA256SUMS.txt` 与 manifest 完全一致；
- [ ] Release 目录没有混入旧版本或未登记文件；
- [ ] manifest 不包含开发机 `sourceRoot` / 用户名 / 本机绝对源码路径。
- [ ] 合并后的 `frontendDist` 是包含 `index.html` 的相对目录；禁止 Windows 盘符路径或 URL。
- [ ] 关闭开发服务器并暂时移开隔离前端输出后，交付程序仍能实际打开首页和设置；保存原生窗口截图并恢复目录。
- [ ] 未固定侧栏在导航选择后收起，固定模式及键盘导航行为正常。

## 安装后首次启动

- [ ] 在未运行开发版程序的情况下安装；
- [ ] 安装完成后应用可以正常启动；
- [ ] 首次启动能够正确创建/读取数据目录；
- [ ] 首页、设置、知识库、PDF 阅读至少各打开一次，无白屏；
- [ ] 退出后 `g-research-cockpit.exe` 进程正常结束。

## 升级安装

使用一个已有 v1.0/v1.1 测试数据目录做升级冒烟：

- [ ] 升级安装不触发外置数据目录删除；
- [ ] 原科研项目、PDF、个人文件、邮件配置仍可读取；
- [ ] 数据库自动升级到 schema 38 后 `integrity_check` 正常；
- [ ] PDF 高亮/笔记/书签状态仍能读取和定位；
- [ ] 升级后可正常再次退出和启动。

## 保留用户数据卸载

- [ ] 卸载时不选择删除用户数据；
- [ ] 外置数据目录仍完整存在；
- [ ] 重新安装后可以重新使用原数据目录。

## 删除用户数据卸载

只使用**专门的测试数据目录**进行一次冒烟，不要用真实科研数据：

- [ ] 卸载界面明确选择删除应用数据；
- [ ] update/升级模式不会执行删除数据 hook；
- [ ] 清理脚本拒绝磁盘根目录和受保护用户目录；
- [ ] 清理脚本仅删除能识别为 G Research Cockpit 数据根目录的路径；
- [ ] 测试数据目录删除成功后，其他目录不受影响。

---

# 4. 基础导航冒烟检查

逐个进入：

- [ ] 首页；
- [ ] 邮件管家；
- [ ] 科研项目；
- [ ] 竞赛项目；
- [ ] 个人文件；
- [ ] 知识库；
- [ ] 日历；
- [ ] 成果墙；
- [ ] 快速记录；
- [ ] 日复盘；
- [ ] 回收站；
- [ ] 设置。

检查没有白屏、页面错位或无法返回。

---

# 5. 科研项目基础检查

- [ ] 创建科研项目；
- [ ] 阶段和权重可以编辑；
- [ ] 新建任务；
- [ ] 修改任务状态；
- [ ] 新建实验记录；
- [ ] 项目文件新增分类/文件夹；
- [ ] 导入文件；
- [ ] 打开/所在位置/复制副本/重命名/移动；
- [ ] 删除进入回收站；
- [ ] 历史版本可打开并恢复。

---

# 6. 竞赛项目与个人文件

## 竞赛项目

- [ ] 仅填写名称即可创建；
- [ ] 不要求关联科研项目；
- [ ] 代码区可新建多级目录；
- [ ] 可导入整个代码文件夹；
- [ ] 代码文件支持完整操作和 3 版本历史；
- [ ] 证书可上传/打开/定位/复制副本/重命名/删除；
- [ ] 证书不显示 3 版本历史。

## 个人文件

- [ ] 多文件导入；
- [ ] 整文件夹导入；
- [ ] 多级文件夹；
- [ ] 文件和文件夹定位；
- [ ] 文件复制副本；
- [ ] 重命名/移动/删除；
- [ ] 3 版本历史；
- [ ] 回收站恢复。

---

# 7. 知识库与 PDF

## 知识库

- [ ] 非 PDF 文件不会被作为文献导入；
- [ ] PDF 导入识别页正常；
- [ ] 原文预览可切换前五页、放大，并在关闭后清理临时图片；
- [ ] 修正 DOI/题目/作者后可重新联网校验，手工填写的非空字段不会被覆盖；
- [ ] 中文题录匹配、缺失字段补全、DOI 查询失败回退及候选歧义保护正常；
- [ ] 标题、作者、年份、期刊、DOI、摘要、关键词可人工校正；
- [ ] 文件夹新建/重命名/移动/删除/定位正常；
- [ ] 摘要、笔记、知识卡片可编辑；
- [ ] 文献可关联科研项目。

## PDF Editor

- [ ] 打开文字型 PDF；
- [ ] 连续/单页；
- [ ] 页码跳转；
- [ ] 缩放、适宽、适页、旋转；
- [ ] 搜索并跳转；
- [ ] 缩略图；
- [ ] 原位选字右键高亮；
- [ ] 高亮改色/删除；
- [ ] 左侧缩略图；
- [ ] Ctrl + 鼠标滚轮缩放；
- [ ] 统一“标注”面板（书签 / 重点 / 摘录 / 笔记）；
- [ ] 标注点击精确跳转原文；
- [ ] 标注筛选/排序；
- [ ] 批量追加文献笔记；
- [ ] 合并知识卡片；
- [ ] Markdown 导出。

如本机安装了 OCR：

- [ ] 扫描 PDF OCR 索引；
- [ ] OCR 搜索；
- [ ] 扫描页原位选字/高亮。

---

# 8. 邮件基础检查

如果有测试邮箱：

- [ ] 添加账号；
- [ ] 测试连接；
- [ ] 同步；
- [ ] 取消同步；
- [ ] 阅读邮件；
- [ ] 星标/已读；
- [ ] 附件下载/打开；
- [ ] 同步更多历史；
- [ ] 删除本地账号不会影响服务器邮件。

不要求为了发布强制配置所有服务商账号。

---

# 9. 数据安全基础检查

- [ ] 创建一次完整备份；
- [ ] 备份记录可见；
- [ ] 回收站恢复一个测试文件；
- [ ] 历史版本恢复一个测试文件；
- [ ] 诊断中心健康检查可运行；
- [ ] 脱敏诊断文件可以生成。

数据目录迁移、恢复备份、删除全部数据都属于破坏性操作；如果当前用户明确不需要重复验证，可不作为每次发布前必做项，但应保留正式备份。

---

# 10. 文档检查

- [ ] `README.md` 导航准确；
- [ ] `docs/USER_MANUAL.md` 与界面一致；
- [ ] `docs/PDF_EDITOR_GUIDE.md` 与 PDF 当前能力一致；
- [ ] `docs/MAIL_MANAGER_GUIDE.md` 没有把授权码写成网页登录密码；
- [ ] `docs/DATA_SAFETY_AND_RECOVERY.md` 明确“导出 ≠ 备份”；
- [ ] `docs/KNOWN_ISSUES.md` 只写真实限制，不保留已经修复的问题。

---

# 11. 当前不要求的项目

根据当前发布决策，以下不是 v1.1.4 源码 的强制发布门槛：

- 1000–5000 文件人工压力测试；
- 1000 PDF 压力测试；
- 500–1500 页长时间内存压力测试；
- 连续运行 1 小时以上；
- 所有 DPI / 多屏组合穷举测试。

以后如需要做性能专项，可另行建立性能基线，不影响当前 v1.1.4 源码 的功能和代码基线。
