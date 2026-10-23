# G Research Cockpit v1.1.3 Windows 安装、运行与环境配置指南

> 项目目录示例：`D:\Research-Cockpit`  
> 数据目录示例：`E:\G-Research-Workspace-Data`  
> 平台：Windows 10/11 64 位  
> 技术栈：Tauri 2 + React 19 + TypeScript + Rust + SQLite

本文覆盖两种场景：

1. **普通使用者**：使用已经构建好的 Windows 安装包；
2. **开发/维护者**：从源码安装 Node、Rust、MSVC、OCR 工具并运行项目。

---

# 1. 普通使用者：安装包方式

如果已经拿到 `.exe` / `.msi` 安装包：

1. 双击安装包；
2. 按 Windows 安装向导完成安装；
3. 首次启动 G Research Cockpit；
4. 选择数据目录；
5. 点击“开始使用”。

推荐数据目录：

```text
E:\G-Research-Workspace-Data
```

建议：

- 使用普通用户权限运行；
- 不建议右键“以管理员身份运行”；
- 数据目录放在空间充足的本地磁盘；
- 不要把主数据目录放入 OneDrive 等实时同步目录。

如果只使用普通文字 PDF，不需要额外安装 OCR 工具。  
如果要识别扫描 PDF，需要额外安装 Poppler 和 Tesseract，见本文后面章节。

---

# 2. 开发者：源码目录

本文统一假设源码为：

```text
D:\Research-Cockpit
```

进入后应直接看到：

```text
package.json
package-lock.json
src\
src-tauri\
scripts\
docs\
README.md
```

不要多套一层目录。

---

# 3. 必需软件

| 软件 | 用途 | 是否必须 |
|---|---|---:|
| Visual Studio 2022 Build Tools | MSVC/linker/Windows SDK | 源码构建必须 |
| Rust stable-msvc | Tauri Rust 后端 | 源码构建必须 |
| Node.js >= 22.13 | React/TypeScript/Vite/Tauri CLI | 源码构建必须 |
| npm | JS 依赖 | 源码构建必须 |
| WebView2 Runtime | Tauri UI | 运行必须 |
| Python 3 | `validate_project.py` | 完整验证必须 |
| Poppler | 扫描 PDF 转图片 | OCR 功能必须 |
| Tesseract OCR | 扫描 PDF OCR | OCR 功能必须 |
| Git | 版本管理 | 建议 |

当前项目声明：

```text
Node >= 22.13.0
npm package manager 11.12.1
pdfjs-dist 6.2.108
Rust package minimum rust-version 1.77.2
```

项目曾使用 Node 24.x / npm 11.x / Rust stable-msvc 完整验证。

---

# 4. 安装 Visual Studio Build Tools

打开 Visual Studio Installer，安装：

```text
Desktop development with C++
使用 C++ 的桌面开发
```

至少包含：

- MSVC x64/x86 build tools；
- Windows 10/11 SDK。

安装后建议重启 Windows。

如果 Rust 链接时报 `link.exe`、Windows SDK 或 C++ build tools 错误，优先回到 Visual Studio Installer 修复该工作负荷。

---

# 5. 安装 Rust

安装 `rustup-init.exe`，使用默认 stable 工具链。

重新打开 PowerShell：

```powershell
rustup -V
rustc -V
cargo -V
rustc -vV
```

确认 host 为：

```text
x86_64-pc-windows-msvc
```

如果不是：

```powershell
rustup toolchain install stable-x86_64-pc-windows-msvc
rustup default stable-x86_64-pc-windows-msvc
```

安装格式与 Clippy：

```powershell
rustup component add rustfmt clippy
```

---

# 6. 安装 Node.js / npm

安装满足项目要求的 Node.js 64 位版本。

验证：

```powershell
node -v
npm -v
```

如果你使用项目当前机器中的自定义 Node 路径，可以按现有方式：

```powershell
D:\Studies\nodejs\npm.cmd -v
```

---

# 7. WebView2 Runtime

Windows 10/11 通常已经存在 WebView2 Runtime。

如果应用启动空白、提示 WebView2 缺失或安装包要求安装 WebView2，可从 Microsoft 官方 WebView2 Runtime 安装器安装/修复。

---

# 8. 安装项目 npm 依赖

```powershell
cd "D:\Research-Cockpit"
D:\Studies\nodejs\npm.cmd install
```

或者 npm 已在 PATH：

```powershell
npm install
```

验证 PDF.js：

```powershell
D:\Studies\nodejs\npm.cmd ls pdfjs-dist --depth=0
```

应包含：

```text
pdfjs-dist@6.2.108
```

不要随意删除 `package-lock.json`。

---

# 9. 开发运行

```powershell
cd "D:\Research-Cockpit"
D:\Studies\nodejs\npm.cmd run tauri:dev
```

首次 Rust 编译可能比较慢；后续增量编译会快很多。

只运行：

```powershell
npm run dev
```

只能用于 Web 前端布局预览，不能完整验证本地文件、SQLite、邮件凭据和 Tauri command。

---

# 10. 首次启动配置

第一次真正运行 Tauri 应用：

1. 选择数据目录；
2. 建议使用单独的本地目录；
3. 点击开始使用；
4. 应用初始化 SQLite migration 001–025；
5. 进入首页。

数据目录不要与源码目录混在一起。

---

# 11. 安装 Poppler

扫描 PDF OCR 需要 `pdftoppm`。

安装 Windows 版 Poppler 后，把包含 `pdftoppm.exe` 的 `bin` 目录加入系统或用户 PATH。

重新打开 PowerShell：

```powershell
pdftoppm -v
```

能显示版本信息即成功。

如果不使用扫描 PDF OCR，这一步可以跳过。

---

# 12. 安装 Tesseract OCR

安装 Windows Tesseract OCR，并把安装目录加入 PATH。

验证：

```powershell
tesseract --version
```

如需中英文论文识别，安装时确保有相应语言数据。实际 OCR 可用语言取决于本机 Tesseract `tessdata` 配置。

查看语言：

```powershell
tesseract --list-langs
```

---

# 13. 验证扫描 PDF OCR

环境完成后：

1. 启动 G Research Cockpit；
2. 知识库导入一篇扫描 PDF；
3. 打开 PDF Editor；
4. 建立 OCR 索引；
5. 搜索扫描文字；
6. 尝试在扫描页面原位置选中文字并高亮。

如果 `pdftoppm` 或 `tesseract` 不在 PATH，OCR 会失败，但普通 PDF 阅读不受影响。

---

# 14. 完整代码门禁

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

当前版本的实际门禁执行结果见 [最终维护与发布报告](../artifacts/release-1.1.1-20261019/最终维护与发布报告.md)。

---

# 15. 生成 Windows 安装包

```powershell
D:\Studies\nodejs\npm.cmd run tauri:build
```

成功后在 Tauri build/bundle 输出目录查看 installer。

---

# 16. 日常运行建议

- 使用普通权限；
- 不要管理员运行后再期待普通 Explorer 拖拽一定有效；
- 重要节点使用应用内完整备份；
- 不直接手工改受管文件目录结构；
- PDF OCR 工具升级后如识别异常，可清理可重建 OCR 缓存后重试；
- 邮箱授权码/OAuth 凭据不要写进源码或截图。

---

# 17. 常见问题

## `npm run build` 找不到 pdfjs-dist

```powershell
D:\Studies\nodejs\npm.cmd install
D:\Studies\nodejs\npm.cmd ls pdfjs-dist --depth=0
```

## `cargo fmt --check` 输出 Diff

执行：

```powershell
cargo fmt --manifest-path ".\src-tauri\Cargo.toml"
```

再重新运行 `--check`。

## 拖拽不工作

确认没有以管理员权限运行应用。也可以直接使用“选择文件/导入文件夹”。

## 扫描 PDF OCR 失败

```powershell
pdftoppm -v
tesseract --version
```

两条命令都必须可执行。

## 邮箱登录失败

QQ/163 优先检查授权码；Gmail/Outlook 检查 OAuth Client ID/组织策略。
