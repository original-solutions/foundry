import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { EffortPicker } from "./EffortPicker";

const select = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Effort" });
const options = () => [...select().options].map((o) => [o.value, o.textContent]);

describe("EffortPicker", () => {
  it("is a select of the known efforts with the stored one chosen", () => {
    render(<EffortPicker aria-label="Effort" value="xhigh" onChange={vi.fn()} />);
    expect(select().tagName).toBe("SELECT");
    expect(options()).toEqual([
      ["low", "low"],
      ["medium", "medium"],
      ["high", "high"],
      ["xhigh", "xhigh"],
      ["max", "max"],
    ]);
    expect(select().value).toBe("xhigh");
  });

  it("shows a stored effort outside the list as its own option, marked not a known effort", () => {
    render(<EffortPicker aria-label="Effort" value="hihg" onChange={vi.fn()} />);
    expect(options()).toEqual([
      ["low", "low"],
      ["medium", "medium"],
      ["high", "high"],
      ["xhigh", "xhigh"],
      ["max", "max"],
      ["hihg", "hihg (not a known effort)"],
    ]);
    expect(select().value).toBe("hihg");
  });

  it("reads auto with no effort, and offers no auto once one is held", () => {
    const { rerender } = render(<EffortPicker aria-label="Effort" onChange={vi.fn()} />);
    expect(select().value).toBe("");
    expect(options()[0]).toEqual(["", "auto"]);
    rerender(<EffortPicker aria-label="Effort" value="low" onChange={vi.fn()} />);
    expect(options().map(([value]) => value)).not.toContain("");
  });

  it("hands up the effort picked", () => {
    const onChange = vi.fn();
    render(<EffortPicker aria-label="Effort" value="high" onChange={onChange} />);
    fireEvent.change(select(), { target: { value: "max" } });
    expect(onChange).toHaveBeenCalledWith("max");
  });

  it("passes its id, class and disabled to the select", () => {
    render(<EffortPicker id="effort-x" className="pick" disabled aria-label="Effort" value="high" onChange={vi.fn()} />);
    expect(select().id).toBe("effort-x");
    expect(select().className.split(" ")).toContain("pick");
    expect(select().disabled).toBe(true);
  });
});
