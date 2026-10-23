/**
 * 可执行类附件扩展名。
 *
 * 与 `src-tauri/src/commands/mail.rs` 里的 `RISKY_ATTACHMENT_EXTENSIONS` 保持一致：
 * 后端是最后一道闸门，这里只负责在打开前给用户一次明确的确认。
 */
const RISKY_EXTENSIONS = new Set([
  "bat",
  "cmd",
  "com",
  "exe",
  "hta",
  "js",
  "jse",
  "lnk",
  "msi",
  "ps1",
  "scr",
  "vbs",
]);

/**
 * 返回附件名对应的危险扩展名，安全时返回 null。
 *
 * 按 Windows 的解析规则先去掉结尾的点和空格，避免 `invoice.exe `、
 * `invoice.exe.` 这类名字绕过检查。
 */
export function riskyAttachmentExtension(name: string): string | null {
  const normalized = name.trim().replace(/[. ]+$/, "");
  const match = /\.([A-Za-z0-9]+)$/.exec(normalized);
  if (!match) return null;
  const extension = match[1].toLowerCase();
  return RISKY_EXTENSIONS.has(extension) ? extension : null;
}
