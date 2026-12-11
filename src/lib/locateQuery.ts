const LOCATION_PREFIX = /^(?:请问|请帮我|帮我|我想找|我想知道|我想问|告诉我|查找|搜索|找一下|找找|找)?(?:我的|我)?/u;
const LOCATION_SUFFIX = /(?:\s*(?:放在哪里|存在哪里|存在哪儿|在什么地方|在哪个位置|在哪里|在哪儿|放哪儿|存在哪|放哪了|放哪|在哪|的位置|呢|吗|？|\?)\s*)+$/u;
const CONTAINER_PREFIX = /^(?:科研项目|项目文件|个人文件|竞赛文件|竞赛代码|竞赛证书|竞赛项目|知识卡片|知识库|文献库|文献|任务)(?:里面的|里面|中的|中|里的|里|的)\s*/u;

/** Keep exact wording first, then try only a conservative fixed-question variant. */
export function locateQueryVariants(raw: string): string[] {
  const exact = raw.trim();
  if (!exact) return [];

  const simplified = exact
    .replace(LOCATION_PREFIX, "")
    .replace(LOCATION_SUFFIX, "")
    .trim()
    .replace(CONTAINER_PREFIX, "")
    .trim();

  const variants = simplified && simplified !== exact ? [exact, simplified] : [exact];
  if (variants.length > 1) {
    const withoutFileLabel = simplified.replace(/(?:文件夹|文件)$/u, "").trim();
    if (withoutFileLabel.length >= 2 && !variants.includes(withoutFileLabel)) variants.push(withoutFileLabel);
  }
  return variants;
}
