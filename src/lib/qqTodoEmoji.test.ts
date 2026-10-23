import { describe, expect, it } from "vitest";
import { formatQqEventTitle, parseQqEventTitle } from "./qqTodoEmoji";

describe("QQ VEVENT Todo emoji mapping", () => {
  it("recognizes QQ task status without keeping the marker in the edit field", () => {
    expect(parseQqEventTitle("⭕ 完成建模设计")).toEqual({ kind: "todo", title: "完成建模设计" });
    expect(parseQqEventTitle("✔️ 确定复刻材料")).toEqual({ kind: "done", title: "确定复刻材料" });
    expect(parseQqEventTitle("✅精读Science")).toEqual({ kind: "done", title: "精读Science" });
    expect(parseQqEventTitle("项目⭕展示")).toEqual({ kind: "event", title: "项目⭕展示" });
  });
  it("builds compatible titles, without double prefixes on creation or editing", () => {
    expect(formatQqEventTitle("todo", "购买材料")).toBe("⭕ 购买材料");
    expect(formatQqEventTitle("done", "⭕ 购买材料")).toBe("✔️ 购买材料");
    expect(formatQqEventTitle("event", "✔️ 购买材料")).toBe("购买材料");
    expect(formatQqEventTitle("todo", "⭕ 八点购物")).toBe("⭕ 八点购物");
    expect(formatQqEventTitle("event", "普通会议")).toBe("普通会议");
  });
  it("keeps a malformed empty marker visible until user provides a title", () => {
    expect(formatQqEventTitle("todo", "  ")).toBe("");
    expect(formatQqEventTitle("todo", "⭕")).toBe("");
  });
});
