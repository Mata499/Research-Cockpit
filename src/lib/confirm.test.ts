import { describe, expect, it } from "vitest";
import { requestConfirm, settleConfirm, subscribeConfirm } from "./confirm";

describe("confirmation queue", () => {
  it("keeps a request until the host subscribes instead of opening a browser dialog", async () => {
    const pending = requestConfirm({ message: "确认测试" });
    let observed = "";
    const unsubscribe = subscribeConfirm((request) => {
      observed = request?.message ?? "";
    });

    expect(observed).toBe("确认测试");
    settleConfirm(true);
    await expect(pending).resolves.toBe(true);
    unsubscribe();
  });
});
