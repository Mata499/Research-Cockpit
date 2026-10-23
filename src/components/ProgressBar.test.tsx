import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ProgressBar } from "./ProgressBar";

describe("ProgressBar", () => {
  it("clamps values above 100", () => {
    const { container } = render(<ProgressBar value={125} label="项目进度" />);
    expect(screen.getByText("100%")).toBeInTheDocument();
    expect(container.querySelector<HTMLSpanElement>(".progress > span")?.style.width).toBe("100%");
  });

  it("handles invalid and negative values", () => {
    const { container, rerender } = render(<ProgressBar value={Number.NaN} label="进度" />);
    expect(screen.getByText("0%")).toBeInTheDocument();
    expect(container.querySelector<HTMLSpanElement>(".progress > span")?.style.width).toBe("0%");

    rerender(<ProgressBar value={-10} label="进度" />);
    expect(screen.getByText("0%")).toBeInTheDocument();
  });
});
