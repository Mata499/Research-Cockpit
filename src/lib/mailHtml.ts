function isRemoteImageSource(source: string) {
  const normalized = source.trim().toLowerCase();
  return normalized.startsWith("https://") || normalized.startsWith("http://") || normalized.startsWith("//");
}

function normalizedRemoteImageSource(source: string) {
  return source.startsWith("//") ? `https:${source}` : source;
}

function blockedRemoteImage(parsed: Document, source: string) {
  const placeholder = parsed.createElement("span");
  placeholder.className = "mail-remote-image-blocked";
  placeholder.dataset.remoteSrc = normalizedRemoteImageSource(source);
  placeholder.textContent = "[远程图片已阻止]";
  return placeholder;
}

export function mailHtmlHasRemoteImages(html: string) {
  const parser = new DOMParser();
  const parsed = parser.parseFromString(html, "text/html");
  if (parsed.querySelector("[data-remote-src]")) return true;
  return [...parsed.querySelectorAll<HTMLImageElement>("img[src]")]
    .some((image) => isRemoteImageSource(image.getAttribute("src") ?? ""));
}

export function mailHtmlDocument(
  html: string,
  theme: "light" | "dark",
  allowRemoteImages: boolean,
  resizeToken?: string,
) {
  const parser = new DOMParser();
  const parsed = parser.parseFromString(html, "text/html");

  // Compatibility for mail cached before remote-image blocking was introduced.
  parsed.querySelectorAll<HTMLImageElement>("img[src]").forEach((image) => {
    const source = image.getAttribute("src") ?? "";
    if (!isRemoteImageSource(source)) return;
    if (!allowRemoteImages) {
      image.replaceWith(blockedRemoteImage(parsed, source));
      return;
    }
    image.loading = "lazy";
    image.referrerPolicy = "no-referrer";
  });

  parsed.querySelectorAll<HTMLElement>("[data-remote-src]").forEach((placeholder) => {
    const source = placeholder.dataset.remoteSrc;
    if (!source || !allowRemoteImages) return;
    const image = parsed.createElement("img");
    image.src = normalizedRemoteImageSource(source);
    image.alt = "邮件图片";
    image.loading = "lazy";
    image.referrerPolicy = "no-referrer";
    placeholder.replaceWith(image);
  });

  const quoteSelectors = [
    ".gmail_quote",
    "blockquote",
    ".protonmail_quote",
    ".yahoo_quoted",
    "#appendonsend",
  ];
  parsed.querySelectorAll<HTMLElement>(quoteSelectors.join(",")).forEach((quote) => {
    if (quote.closest("details[data-grc-quoted-history]")) return;
    const details = parsed.createElement("details");
    details.dataset.grcQuotedHistory = "true";
    details.className = "grc-quoted-history";
    const summary = parsed.createElement("summary");
    summary.textContent = "显示引用的历史邮件";
    quote.replaceWith(details);
    details.append(summary, quote);
  });

  const palette = theme === "dark"
    ? { text: "#ebefec", link: "#98b4c2", muted: "#9da8a3", border: "#3a413e" }
    : { text: "#2d312f", link: "#4e7086", muted: "#6f7773", border: "#d9dfdc" };
  const imageSources = allowRemoteImages ? "data: https: http:" : "data:";
  const safeResizeToken = resizeToken?.replace(/[^A-Za-z0-9_-]/g, "") ?? "";
  const resizeCsp = safeResizeToken ? `; script-src 'nonce-${safeResizeToken}'` : "";
  const resizeScript = safeResizeToken
    ? `<script nonce="${safeResizeToken}">(()=>{const token=${JSON.stringify(safeResizeToken)};let frame=0;const report=()=>{cancelAnimationFrame(frame);frame=requestAnimationFrame(()=>{const body=document.body;if(!body)return;const rect=body.getBoundingClientRect();const overflow=body.scrollHeight>window.innerHeight+1?body.scrollHeight:0;const height=Math.max(Math.ceil(rect.height),body.offsetHeight,overflow);parent.postMessage({type:"grc-mail-frame-height",token,height},"*")})};new ResizeObserver(report).observe(document.documentElement);new MutationObserver(report).observe(document.body,{subtree:true,childList:true,attributes:true});window.addEventListener("load",report);if(document.fonts&&document.fonts.ready)document.fonts.ready.then(report);document.querySelectorAll("img").forEach((image)=>{image.addEventListener("load",report);image.addEventListener("error",report)});report()})();</script>`
    : "";
  return `<!doctype html><html><head><meta charset="utf-8"><base target="_blank"><meta name="color-scheme" content="${theme}"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src ${imageSources}; style-src 'unsafe-inline'; font-src data:; connect-src 'none'; frame-src 'none'${resizeCsp}"><style>html,body{background:transparent;overflow:hidden}body{font:14px/1.7 -apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;margin:0;padding:14px 4px 8px;color:${palette.text};overflow-wrap:anywhere}img{max-width:100%;height:auto}table{max-width:100%}a{color:${palette.link}}.mail-remote-image-blocked{display:inline-block;padding:3px 7px;border:1px solid ${palette.border};border-radius:5px;color:${palette.muted};font-size:12px}.mail-image-blocked{color:${palette.muted};font-size:12px}.grc-quoted-history{margin:14px 0 0;border-top:1px solid ${palette.border};padding-top:8px}.grc-quoted-history>summary{cursor:pointer;color:${palette.muted};font-size:12px;user-select:none}.grc-quoted-history>summary:hover{color:${palette.link}}</style></head><body>${parsed.body.innerHTML}${resizeScript}</body></html>`;
}
