import { describe, expect, it } from "vitest";
import { locateQueryVariants } from "./locateQuery";

describe("locateQueryVariants", () => {
  it.each([
    ["我的实验数据文件在哪", ["我的实验数据文件在哪", "实验数据文件", "实验数据"]],
    ["个人文件里的简历", ["个人文件里的简历", "简历"]],
    ["竞赛代码放哪了", ["竞赛代码放哪了", "竞赛代码"]],
    ["请问我的 Report.Final.PDF 在哪里？", ["请问我的 Report.Final.PDF 在哪里？", "Report.Final.PDF"]],
    ["  Report.Final.PDF  ", ["Report.Final.PDF"]],
    ["C++ study_notes.tar.gz", ["C++ study_notes.tar.gz"]],
    ["知识卡片", ["知识卡片"]],
    ["在哪里", ["在哪里"]],
    ["   ", []],
  ])("preserves exact words and conservatively simplifies %s", (raw, expected) => {
    expect(locateQueryVariants(raw)).toEqual(expected);
  });
});
