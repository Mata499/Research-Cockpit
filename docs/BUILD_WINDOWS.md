# G Research Cockpit v1.1 Windows 开发、验证与 Release 构建指南

> 项目路径：`D:\Research-Cockpit`  
> 技术栈：Tauri 2 + React 19 + TypeScript + Rust + SQLite  
> 当前数据库：migration 038

---

# 1. 环境要求

推荐环境：

- Windows 10/11 64 位；
- Node.js >= 22.13（当前项目曾验证 Node 24.x）；
- npm 与 `package-lock.json` 兼容；
- Rust stable `x86_64-pc-windows-msvc`；
- `rustfmt`、`clippy`；
- Visual Studio 2022 Build Tools，包含“使用 C++ 的桌面开发”；
- Windows 10/11 SDK；
- Microsoft Edge WebView2 Runtime；
- Python 3，用于项目验证脚本；
- 扫描 PDF OCR 需要 Poppler `pdftoppm` 和 Tesseract。

项目 npm 已锁定：

```text
pdfjs-dist = 6.2.108
```

---

# 2. 安装依赖

进入项目：

```powershell
cd "D:\Research-Cockpit"
```

首次或 `package-lock.json` 变化后：

```powershell
D:\Studies\nodejs\npm.cmd install
```

如果你的 Node/npm 在 PATH 中，也可以：

```powershell
npm install
```

Rust 依赖由 Cargo 自动处理。

---

# 3. 开发运行

推荐运行真正的 Tauri 桌面环境：

```powershell
D:\Studies\nodejs\npm.cmd run tauri:dev
```

不要只用 `npm run dev` 判断桌面功能是否正常，因为浏览器模式不能完整验证：

- Rust command；
- SQLite；
- 原生文件系统；
- Windows Explorer 定位；
- 原生拖拽；
- Windows Credential Manager；
- 通知等桌面能力。

---

# 4. 前端验证

## TypeScript

```powershell
D:\Studies\nodejs\npm.cmd run typecheck
```

## Production build

```powershell
D:\Studies\nodejs\npm.cmd run build
```

Vite 如果提示大型 chunk，首先看命令是否成功退出。PDF.js Worker/Editor 本身较大，当前编辑器已经按需加载，chunk 警告不等于构建失败。

---

# 5. Rust 验证

## rustfmt

```powershell
cargo fmt `
  --manifest-path ".\src-tauri\Cargo.toml" `
  -- `
  --check
```

`--check` 只检查格式，不自动改写源码。

需要本地自动格式化时可单独执行：

```powershell
cargo fmt --manifest-path ".\src-tauri\Cargo.toml"
```

修改后仍应重新执行 `--check`。

## Clippy 严格检查

```powershell
cargo clippy `
  --manifest-path ".\src-tauri\Cargo.toml" `
  --all-targets `
  --all-features `
  -- `
  -D warnings
```

## Rust 完整测试

```powershell
cargo test `
  --manifest-path ".\src-tauri\Cargo.toml"
```

---

# 6. 项目静态验证

```powershell
python ".\scripts\validate_project.py"
```

正常结果：

```text
VALIDATION PASSED
```

验证脚本检查项目结构、迁移接线、关键功能命令、PDF Editor、文件历史、邮件等当前基线。

---

# 7. 完整验证脚本

```powershell
powershell `
  -NoProfile `
  -ExecutionPolicy Bypass `
  -File ".\scripts\run_e1_validation.ps1" `
  -ProjectRoot "D:\Research-Cockpit"
```

当前脚本应执行检查型门禁，不应先自动格式化源码再掩盖格式问题。

---

# 8. 推荐统一门禁顺序

```powershell
cd "D:\Research-Cockpit"

cargo fmt --manifest-path ".\src-tauri\Cargo.toml" -- --check
cargo clippy --manifest-path ".\src-tauri\Cargo.toml" --all-targets --all-features -- -D warnings
cargo test --manifest-path ".\src-tauri\Cargo.toml"
D:\Studies\nodejs\npm.cmd run typecheck
D:\Studies\nodejs\npm.cmd run build
python ".\scripts\validate_project.py"
powershell -NoProfile -ExecutionPolicy Bypass -File ".\scripts\run_e1_validation.ps1" -ProjectRoot "D:\Research-Cockpit"
```

---

# 9. 最终 Windows Release 构建

正式 v1.1 Release 不再建议直接把 `npm run tauri:build` 的目录当作最终交付目录。统一使用：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File ".\scripts\build_windows_release.ps1" -ProjectRoot "D:\Research-Cockpit"
```

该入口会依次执行：

1. Windows 构建环境检查；
2. 检查 `g-research-cockpit.exe` 是否仍在运行；
3. 将旧 bundle 和已有 Release 移到 `artifacts/release-staging/`，避开前端构建清空 `dist/`；新包校验前保留旧包，不触碰用户数据目录；
4. 运行完整 v1.1 Release Candidate 门禁；
5. 执行真实 Tauri Windows installer build；
6. 把当前构建的 EXE/MSI/ZIP 收敛到 `dist\release\v1.1.3`；
7. 生成 `release-manifest.json` 和 `SHA256SUMS.txt`；
8. 独立重新计算文件大小和 SHA-256，确认交付目录没有混入未登记文件。

成功后可根据保留策略清理 `artifacts/release-staging/`。失败时旧包仍在该目录，本脚本不会自动删除。

若未配置私有真实 PDF 语料而本次只需生成安装包，可增加 `-SkipPdfRegression`；此时真实 PDF/OCR 语料回归须在交付报告中明确列为未验证。

如首次环境需要严格按锁文件重新安装依赖，可增加：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File ".\scripts\build_windows_release.ps1" -ProjectRoot "D:\Research-Cockpit" -InstallDependencies
```

只复核已经生成的 Release 目录：

```powershell
python ".\scripts\verify_release_artifacts.py" --project-root "D:\Research-Cockpit" --release-dir "D:\Research-Cockpit\dist\release\v1.1.3"
```

正常结果应为：

```text
RELEASE ARTIFACT VERIFICATION PASSED
```

`release-manifest.json` 不再写入本机源码绝对路径，避免把开发机用户名或目录结构带入可分发的发布清单。

`build.frontendDist` 必须使用相对于 `src-tauri` 的目录路径，并包含 `index.html`。禁止写入 `D:\...` 一类 Windows 盘符绝对路径：当前 Tauri 会将其识别为 URL，导致资源未嵌入。发布构建由 `build.rs` 检查合并后的配置；开发与测试模式允许使用 `devUrl`。

生成安装包、退出代码为 0 和哈希一致仍需配合实际原生启动验收：关闭开发服务器，暂时移开隔离的前端输出目录，直接运行交付的免安装程序，确认首页和设置正常显示，导航点击后侧栏按预期收起。保存实际窗口截图，随后恢复前端输出目录。此次已完成的验证见 [1.1.3 启动修复记录](../artifacts/frontend-startup-fix-20261019/启动修复与发布.md)。

---

# 10. OCR 工具验证

如果需要扫描 PDF OCR：

```powershell
pdftoppm -v
tesseract --version
```

两者都应能在当前终端直接执行。

如果找不到命令，检查环境变量 PATH。

---

# 11. 常见构建问题

## 找不到 `pdfjs-dist`

确认：

```powershell
D:\Studies\nodejs\npm.cmd install
D:\Studies\nodejs\npm.cmd ls pdfjs-dist --depth=0
```

应看到：

```text
pdfjs-dist@6.2.108
```

## `cargo fmt --check` 有 Diff

这是格式检查失败，不是逻辑失败。执行：

```powershell
cargo fmt --manifest-path ".\src-tauri\Cargo.toml"
```

然后再次 `--check`，并确认格式化没有混入意外逻辑修改。

## `cl` / linker 问题

检查 Visual Studio Build Tools 和 Windows SDK，必要时在 Visual Studio Installer 中修复“使用 C++ 的桌面开发”。

## WebView2 问题

安装/修复 Microsoft Edge WebView2 Runtime。

---

# 12. 锁文件规则

必须保留：

```text
package-lock.json
src-tauri\Cargo.lock
```

不要随意删除锁文件来“解决”依赖问题，因为这会引入无法预测的依赖升级。
