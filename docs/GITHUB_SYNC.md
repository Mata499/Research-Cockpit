# 用 Git 管理这个项目

> 远端仓库：<https://github.com/Mata499/Research-Cockpit>（**私有**）
> 默认分支：`main`　本地已设置为跟踪 `origin/main`

## 1. 日常改动怎么同步

改完代码后，二选一：

**方式 A：一条命令（推荐）**

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sync-to-github.ps1 "fix: 修复邮件撰写正文回填"
```

脚本会先列出改动，再 `git add -A` / `commit` / `push`。不写说明时用时间戳当提交信息。
它不会强制推送，也不会改写历史。

> 本机只装了 Windows PowerShell 5.1（没有 PowerShell 7 的 `pwsh`），所以上面用 `powershell`；
> 若你的环境有 `pwsh`，把开头换成 `pwsh` 即可，参数相同。
> 在仓库根目录下也可以直接 `.\scripts\sync-to-github.ps1 "说明"`（当前执行策略为 RemoteSigned，本地脚本可直接运行）。
> 脚本内容刻意只用 ASCII：PowerShell 5.1 会把无 BOM 的 `.ps1` 当 ANSI 读，中文提示会导致解析失败。

**方式 B：手写三条命令**

```powershell
git add -A
git commit -m "fix: 修复邮件撰写正文回填"
git push
```

只想存档、暂时不发布时，执行到 `git commit` 即可，之后再 `git push`。

## 2. 什么会被提交，什么不会

`.gitignore` 已排除以下内容，正常情况下不需要手动处理：

| 排除项 | 原因 |
| --- | --- |
| `node_modules/`、`dist/`、`.vite/` | 依赖与前端构建产物 |
| `src-tauri/target/` | Rust 编译产物（数 GB） |
| `*.db`、`*.db-wal`、`*.db-shm` | SQLite 数据库文件 |
| `.env` | 本地环境变量 |
| `artifacts/`、`build-diagnostics/`、`benchmark-data/` | 发布包与诊断产物 |
| `*.bak`、`Thumbs.db`、`.DS_Store` | 临时/系统文件 |

**关键一点：你的真实科研数据（项目、文献、邮件、附件）在数据目录里，位于本仓库之外**，
例如默认的 `文档\G-Research-Workspace-Data`，因此不会被提交。

## 3. 当前被跟踪的内容概况

- 约 262 个文件、约 4.5 MB
- 最大单文件约 0.23 MB（`src/app.css`），远低于 GitHub 的单文件上限
- `.workbuddy/memory/` 里的开发过程笔记目前**也在版本控制内**；如果以后把仓库改为公开，
  建议先把它加入 `.gitignore` 并从历史中移除

## 4. 常用检查

```powershell
git status -sb          # 当前分支与改动
git log --oneline -10   # 最近提交
git remote -v           # 远端地址
```

## 5. 如果推送被拒

通常是与远端分叉（例如在网页上直接改过文件）：

```powershell
git pull --rebase origin main
git push
```

## 6. 提交前建议跑的门禁

```powershell
npm run typecheck
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

> 注意：`npm run check:rust` 里的 `cargo fmt --check` 目前会失败在
> `calendar_sync.rs`、`planning.rs`、`caldav.rs` 三个历史文件上（与功能无关，是格式问题）。
> 想恢复这条门禁，先对这三个文件执行一次 `cargo fmt`。
