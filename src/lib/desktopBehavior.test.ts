import { describe, expect, it, vi } from "vitest";
import {
  editableSelectionText,
  findEditableTarget,
  getDesktopShortcutAction,
  replaceEditableSelection,
  selectAllEditable,
} from "./desktopBehavior";

describe("desktop behavior utilities", () => {
  it("finds text and email editors but ignores non-text controls", () => {
    document.body.innerHTML = '<div><input id="text" value="abc"><input id="email" type="email" value="a@b.com"><input id="check" type="checkbox"></div>';
    expect(findEditableTarget(document.getElementById("text"))).toBeInstanceOf(HTMLInputElement);
    expect(findEditableTarget(document.getElementById("email"))).toBeInstanceOf(HTMLInputElement);
    expect(findEditableTarget(document.getElementById("check"))).toBeNull();
  });

  it("classifies browser-only shortcuts without blocking normal editing shortcuts", () => {
    expect(getDesktopShortcutAction({ key: "F5", ctrlKey: false, metaKey: false, shiftKey: false, altKey: false })).toBe("block");
    expect(getDesktopShortcutAction({ key: "r", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false })).toBe("block");
    expect(getDesktopShortcutAction({ key: "s", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false })).toBe("save");
    expect(getDesktopShortcutAction({ key: "f", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false })).toBe("find");
    expect(getDesktopShortcutAction({ key: "c", ctrlKey: true, metaKey: false, shiftKey: false, altKey: false })).toBeNull();
  });

  it("replaces a selected range and emits an input event", () => {
    const input = document.createElement("input");
    input.value = "research cockpit";
    document.body.append(input);
    input.setSelectionRange(9, 16);
    const listener = vi.fn();
    input.addEventListener("input", listener);

    expect(replaceEditableSelection(input, "desk")).toBe(true);
    expect(input.value).toBe("research desk");
    expect(input.selectionStart).toBe(13);
    expect(listener).toHaveBeenCalledOnce();
  });

  it("reads and selects text in a text control", () => {
    const textarea = document.createElement("textarea");
    textarea.value = "abcdef";
    document.body.append(textarea);
    textarea.setSelectionRange(1, 4);
    expect(editableSelectionText(textarea)).toBe("bcd");
    selectAllEditable(textarea);
    expect(textarea.selectionStart).toBe(0);
    expect(textarea.selectionEnd).toBe(6);
  });
});
