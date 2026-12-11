import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ConfirmHost } from "./ConfirmHost";
import { requestConfirm } from "../lib/confirm";

describe("ConfirmHost keyboard safety", () => {
  it("does not override Enter to confirm while the Cancel button is focused", async () => {
    render(<ConfirmHost />);
    let pending!: Promise<boolean>;
    act(() => {
      pending = requestConfirm({
        title: "删除确认",
        message: "确定永久删除吗？",
        confirmLabel: "删除",
        cancelLabel: "取消",
        danger: true,
      });
    });

    const cancelButton = await screen.findByRole("button", { name: "取消" });
    cancelButton.focus();
    fireEvent.keyDown(cancelButton, { key: "Enter" });
    // Enter on the Cancel button must not silently confirm; Escape cancels cleanly.
    fireEvent.keyDown(document, { key: "Escape" });
    await expect(pending).resolves.toBe(false);
  });
});
