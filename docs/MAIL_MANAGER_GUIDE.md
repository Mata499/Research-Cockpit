# G Research Cockpit v1.1.4 邮件管家配置与使用指南

> 邮件模式：本地接收/阅读 + IMAP 增量同步 + OAuth2/授权码凭据  
> 数据安全：敏感凭据通过 Windows Credential Manager 保存，不应明文写入普通业务字段

邮件管家用于把科研相关邮箱集中到科研驾驶舱中查看和管理。它不是邮件服务器，删除本地账号不会删除服务器上的真实邮箱账号和邮件。

---

# 1. 支持的账号类型

当前界面提供以下主要类型：

- QQ 邮箱；
- 网易 163 邮箱；
- Gmail；
- Outlook / Microsoft 365；
- 自定义 IMAP。

不同邮箱服务商的认证方式不同：

- QQ / 163 常用“授权码”，不是网页登录密码；
- Gmail / Outlook 可使用 OAuth2 配置；
- 自建/学校/单位邮箱通常使用自定义 IMAP。

---

# 2. 添加邮箱账号

入口：

```text
邮件管家 → 添加邮箱账号
```

通用步骤：

1. 选择服务商；
2. 输入邮箱地址；
3. 根据服务商填写授权码、密码或 OAuth2 参数；
4. 检查 IMAP 主机、端口和 TLS；
5. 保存并测试连接；
6. 连接成功后执行首次同步。

如果测试失败，不要连续盲目重试，应先检查邮箱服务商是否已经开启 IMAP、授权码是否正确、OAuth Client ID 是否匹配。

---

# 3. QQ 邮箱

推荐参数：

```text
IMAP 主机：imap.qq.com
端口：993
加密：TLS
用户名：完整 QQ 邮箱地址
凭据：QQ 邮箱授权码
```

操作步骤：

1. 登录 QQ 邮箱网页版；
2. 在邮箱设置中开启 IMAP/SMTP 服务；
3. 按 QQ 邮箱要求生成授权码；
4. 回到 G Research Cockpit；
5. 邮件管家 → 添加账号 → QQ；
6. 输入完整邮箱地址；
7. 输入授权码；
8. 保存并连接；
9. 开始同步。

注意：授权码不是 QQ 登录密码。

---

# 4. 网易 163 邮箱

推荐参数：

```text
IMAP 主机：imap.163.com
端口：993
加密：TLS
用户名：完整 163 邮箱地址
凭据：客户端授权密码/授权码
```

操作步骤：

1. 登录 163 邮箱网页版；
2. 开启 IMAP/SMTP 服务；
3. 生成客户端授权密码；
4. 在 G Research Cockpit 添加 163 账号；
5. 使用完整邮箱地址作为用户名；
6. 使用授权码而不是网页登录密码；
7. 测试连接并同步。

---

# 5. Gmail

当前 Gmail 配置支持 OAuth2 场景，需要用户自己提供可用的 Google OAuth Client ID。

默认 IMAP：

```text
imap.gmail.com
993
TLS
```

一般步骤：

1. 准备 Google OAuth Desktop/Public Client；
2. 获取 Client ID；
3. 在邮件管家添加 Gmail；
4. 输入 Gmail 地址；
5. 输入 OAuth Client ID；
6. 按应用流程完成 Google 授权；
7. 保存账号；
8. 测试/同步。

如果 Google 拒绝授权，应检查：

- Client ID 类型是否适合桌面/公开客户端；
- OAuth consent 配置；
- 账号是否允许该应用；
- 网络是否能访问 Google 登录和 IMAP 服务。

应用不会自动替用户生成 Google OAuth Client ID。

---

# 6. Outlook / Microsoft 365

默认 IMAP：

```text
outlook.office365.com
993
TLS
```

OAuth2 常见参数包括：

- 邮箱地址；
- Client ID；
- Tenant；
- OAuth 授权结果。

Tenant 可按账户/组织需求配置，通用个人场景常使用 `common`。

如果是学校/单位 Microsoft 365，管理员策略可能限制第三方 OAuth 或 IMAP，需要由单位管理员授权。

---

# 7. 自定义 IMAP

适用于学校邮箱、实验室邮箱、单位邮箱和自建域名邮箱。

需要准备：

- 邮箱地址；
- 登录用户名；
- IMAP 主机；
- IMAP 端口；
- TLS/加密方式；
- 密码/授权码。

典型安全配置：

```text
端口：993
TLS：开启
```

如果单位提供的是其他端口，以服务商文档为准。

---

# 8. 首次同步

首次同步不一定一次拉取整个多年邮箱历史。应用提供初始同步数量和历史同步数量设置，以控制时间和本地空间。

操作步骤：

1. 选择账号；
2. 点击同步；
3. 查看同步状态；
4. 首批完成后即可阅读；
5. 如需要更早邮件，执行“同步更多历史”。

邮件同步使用 UID/游标做增量处理，避免每次都从头重新下载全部邮件。

---

# 9. 同步单个账号 / 全部账号

## 单账号

1. 在邮件管家选择目标账号；
2. 点击“同步”；
3. 等待完成。

## 全部账号

点击“同步全部”后，应用会按账号级并发约束执行同步，不允许同一个账号同时启动多个冲突同步任务。

---

# 10. 取消同步

同步过程中可以点击取消。

取消后：

- 当前任务会停止；
- 已成功提交的增量不会无故丢失；
- 账号状态会恢复，不应长期停留在 `syncing`。

如果取消发生在自动重试等待阶段，等待也会被取消。

---

# 11. 网络错误自动重试

当前只针对**瞬态网络错误**进行有限重试，例如：

- timeout；
- connection reset；
- connection closed；
- temporary unavailable；
- 网络中断；
- DNS/主机临时不可用。

策略为有限指数退避：

```text
第一次失败 → 等待约 1 秒
第二次失败 → 等待约 2 秒
第三次仍失败 → 正常报告错误
```

认证类错误不会盲目重试，例如：

- password invalid；
- login failed；
- OAuth invalid；
- credential error；
- 认证失败。

这类问题需要先修正凭据。

---

# 12. 邮件列表与文件夹

邮件管家支持按账号和邮箱文件夹浏览，例如：

- 收件箱；
- 已发送；
- 草稿/其他服务器文件夹（取决于服务器返回）；
- 统一收件箱视图。

列表采用分页/有界加载，不需要一次把几万封邮件全部渲染出来。

---

# 13. 搜索与筛选

可以使用邮件页面的搜索和筛选定位邮件。

常见用途：

- 搜作者/发件人；
- 搜主题；
- 找投稿系统邮件；
- 找导师/编辑部往来；
- 查看星标邮件。

全局顶部搜索也会索引部分本地邮件信息，但复杂邮件筛选优先在邮件管家中操作。

---

# 14. 阅读邮件

点击邮件后进入阅读区。

常见行为：

- 阅读未读邮件后更新已读状态；
- 查看主题、发件人、收件人和时间；
- 查看解析后的正文；
- 查看附件；
- 根据设置控制远程图片。

邮件正文会进行安全处理，远程图片默认不应无限制自动加载。

---

# 15. 远程图片

邮件中的远程图片可能带来隐私追踪。

设置位置：

```text
邮件管家设置 / 邮件同步设置 → 允许远程图片
```

如果不需要营销邮件图片，建议保持关闭。

---

# 16. 星标与已读状态

邮件支持本地/服务器相关的星标和已读操作。

当服务器写回失败时，应用会提示，而不是静默假装远端已经更新。

---

# 17. 附件

邮件附件采用本地受管存储。

常见操作：

- 下载/保存附件；
- 使用系统程序打开；
- 打开附件所在文件夹。

附件落盘使用安全写入策略，避免大附件直接塞进大型 Base64 JSON。

---

# 18. 背景同步设置

设置中可配置：

- 是否启用后台同步；
- 同步间隔（分钟）；
- 是否通知新邮件；
- 是否允许远程图片；
- 首次同步数量；
- 每次“同步更多历史”的数量。

说明：

> 当前后台同步依赖 G Research Cockpit 进程仍在运行。

如果完全退出应用，后台同步不会像 Windows 服务一样继续永久运行。

---

# 19. 新邮件通知

当后台同步检测到新邮件并且通知设置开启时，可以：

- 写入应用内通知；
- 在 Windows 权限允许的情况下显示系统通知。

点击通知可回到相关邮件页面。

---

# 20. 删除邮箱账号

删除账号时，应用删除的是 G Research Cockpit 中的：

- 账号配置；
- 本地同步缓存；
- 相关本地凭据引用。

**不会删除邮箱服务器中的真实邮件。**

如果还需要撤销 OAuth 权限，应到 Google/Microsoft 账户安全页面撤销对应应用授权。

---

# 21. 凭据安全

敏感信息使用 Windows Credential Manager 保存。

不要把以下内容写进项目文档、截图或公开日志：

- 邮箱授权码；
- 密码；
- OAuth token；
- Client Secret；
- 恢复码。

导出脱敏诊断时也会排除这些内容。

---

# 22. 常见问题

## 22.1 QQ/163 一直认证失败

优先检查是不是误用了网页登录密码。通常应使用邮箱服务商生成的“授权码/客户端授权密码”。

## 22.2 Gmail 提示 OAuth 配置错误

G Research Cockpit 不会替你自动创建 Google OAuth Client ID。检查自己的 Google OAuth 客户端配置。

## 22.3 能同步 QQ，但 163 不行

不同服务商的 IMAP 开启状态和授权码是独立的。分别检查 163 的 IMAP 服务、授权密码、账号保护策略。

## 22.4 网络断了一下是否要手动重新点同步

瞬态网络错误会有限自动重试；重试仍失败后再手动同步即可。

## 22.5 删除账号会不会把服务器邮件删掉

不会。删除账号针对本地配置和缓存。

## 22.6 邮件附件占空间怎么办

附件属于本地数据的一部分。需要清理时应通过邮件/应用数据管理逻辑进行，不建议直接在受管目录中随机删除文件。

## 高级搜索（Increment 06）

邮件列表搜索框支持普通关键词与字段条件组合，搜索结果继续按会话聚合。普通关键词会通过 SQLite FTS5 检索主题、发件人、收件人、正文、预览和附件名；1–2 个字符的短词自动回退到本地字段匹配。

常用语法：

- `from:alice@example.com`：发件人姓名或邮箱；
- `to:lab@example.com`：收件人；
- `cc:team@example.com`：抄送；
- `subject:"grant proposal"`：主题，可用引号包住含空格的值；
- `attachment:.pdf` 或 `filename:proposal`：附件名；
- `has:attachment` / `has:noattachment`：是否有附件；
- `is:unread` / `is:read`：阅读状态；
- `is:starred` / `is:unstarred`：星标状态；
- `after:2026-08-01` / `before:2026-08-23`：收信日期范围（包含边界日期）。

条件之间按 AND 组合。例如：

`from:nature.com subject:review has:attachment after:2026-01-01`

列表工具栏的“筛选”按钮提供可视化高级筛选面板；按 Enter 或应用高级筛选后会记录最近搜索。FTS 索引是可重建派生数据，邮件正文与附件元数据仍以业务表为准。

## Compose productivity (Increment 07)

- Each mail account can keep an independent rich-text signature. Select an account in Mail, open **邮件签名**, then choose whether the signature is inserted for new mail, replies, and forwards.
- Recipient fields suggest addresses learned from recent local mail history. Suggestions are local-only and are ranked by interaction frequency and recency.
- To / CC / BCC are normalized and deduplicated across groups before SMTP submission.
- Forwarding a message attempts to download and copy the original message attachments into the local forward draft automatically. Attachments that cannot be fetched are reported without discarding the draft.
- Local files can be dragged into an open Compose window to add them as attachments; the file picker remains available as a fallback.
- Before sending, Compose warns about empty subjects/bodies, duplicate recipients, large recipient groups, and text that mentions attachments while no attachment is present.
- Duplicate draft attachments with the same file name and byte size are not added twice.

## Conversation timeline (Increment 08)

- The reading pane now displays a conversation as a chronological timeline instead of a horizontal `1 / 2 / 3` message switcher.
- The selected/latest message opens by default. Historical messages stay collapsed until clicked; **展开全部** and **收起历史** control the whole conversation.
- Clicking an expanded/collapsed message makes it the current message for reply/reply-all/forward. Reply buttons are also available inside each expanded message card.
- Conversation-level actions can mark every canonical message read/unread, add/remove stars, archive the eligible Inbox messages, move the conversation to Trash, restore Trash members, or permanently delete Trash members. These commands reuse the existing background IMAP/action queues.
- Single-message actions remain available for the current message, so conversation actions do not remove fine-grained control.
- Attachments from the entire conversation are summarized once above the timeline while each expanded message still keeps its own attachment controls.
- Known quoted-history containers such as Gmail quotes and `blockquote[type="cite"]` are collapsed inside rendered HTML and can be expanded on demand.
- No database migration is required; The current application uses schema 38 with the existing `thread_key`, message flags, and persistent action queue.

## Desktop notifications and quiet hours (Increment 09A)

- Background mail sync can create durable in-app notifications and Windows desktop notifications for newly discovered mail after the account has completed at least one previous sync. The first historical sync is intentionally silent to avoid a notification flood.
- Notification preferences live under **同步与通知设置**. The master switch controls new-mail notifications, while **仅通知收件箱** and **仅通知未读邮件** narrow the candidate set.
- Per-account checkboxes let individual mail accounts opt out of new-mail notifications without disabling sync for that account. Newly added accounts default to notifications enabled.
- Quiet hours suppress only the Windows popup. The durable in-app notification remains available from the top-bar notification center. Quiet hours support overnight ranges such as `22:00 → 08:00`; identical start/end values mean all-day quiet mode.
- When several messages arrive in one background sync, the app sends up to four individual message notifications and then one summary notification instead of flooding Windows with a large batch.
- Clicking an individual mail notification routes directly to `/mail?message=<id>`, so Mail opens the corresponding message/thread. Summary notifications open the Mail workspace.
- Mail desktop delivery is triggered immediately after the `mail-background-sync-finished` event when the frontend is running; the existing 60-second reminder poll remains as a durable fallback.
- No database migration is required. The current application uses schema 38 and stores preferences in `app_settings`.
