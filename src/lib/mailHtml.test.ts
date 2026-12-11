import { describe, expect, it } from "vitest";
import { mailHtmlDocument, mailHtmlHasRemoteImages } from "./mailHtml";

describe("mail HTML remote-image privacy", () => {
  it("detects remote image placeholders and legacy remote img tags", () => {
    expect(mailHtmlHasRemoteImages('<span data-remote-src="https://tracker.test/pixel.png">blocked</span>')).toBe(true);
    expect(mailHtmlHasRemoteImages('<img src="https://tracker.test/pixel.png">')).toBe(true);
    expect(mailHtmlHasRemoteImages('<img src="data:image/png;base64,AAAA">')).toBe(false);
  });

  it("blocks remote images by default, including legacy cached HTML", () => {
    const output = mailHtmlDocument('<p>Hello</p><img src="https://tracker.test/pixel.png">', "light", false);
    expect(output).toContain("[远程图片已阻止]");
    expect(output).toContain('data-remote-src="https://tracker.test/pixel.png"');
    expect(output).not.toContain('<img src="https://tracker.test/pixel.png"');
    expect(output).toContain("img-src data:;");
  });

  it("restores remote images only when explicitly allowed", () => {
    const output = mailHtmlDocument('<span data-remote-src="//cdn.test/image.png">[远程图片已阻止]</span>', "dark", true);
    expect(output).toContain('<img src="https://cdn.test/image.png"');
    expect(output).toContain("img-src data: https: http:;");
  });

  it("keeps strict script-free CSP and hidden overflow for parent measurement", () => {
    const output = mailHtmlDocument("<p>Hello</p>", "light", false);
    expect(output).not.toContain("<script");
    expect(output).not.toContain("script-src");
    expect(output).toContain("default-src 'none'");
    expect(output).toContain("overflow:hidden");
  });
});
