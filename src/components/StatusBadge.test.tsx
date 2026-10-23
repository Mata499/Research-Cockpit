import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { StatusBadge } from "./StatusBadge";

describe("StatusBadge", () => {
  it("maps known statuses to Chinese labels", () => {
    render(<StatusBadge status="blocked" />);
    expect(screen.getByText("已阻塞")).toHaveClass("status--blocked");
  });

  it("falls back to the raw status", () => {
    render(<StatusBadge status="custom" />);
    expect(screen.getByText("custom")).toHaveClass("status--custom");
  });
});
