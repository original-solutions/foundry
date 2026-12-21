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

  describe("council", () => {
    it("labels the empty option with unset, and offers it even while an effort is held, so a held effort can be cleared", () => {
      const onChange = vi.fn();
      const { rerender } = render(<EffortPicker aria-label="Effort" unset="Factory's (high)" onChange={onChange} />);
      expect(select().value).toBe("");
      expect(options()[0]).toEqual(["", "Factory's (high)"]);
      rerender(<EffortPicker aria-label="Effort" unset="Factory's (high)" value="low" onChange={onChange} />);
      expect(options()).toEqual([
        ["", "Factory's (high)"],
        ["low", "low"],
        ["medium", "medium"],
        ["high", "high"],
        ["xhigh", "xhigh"],
        ["max", "max"],
      ]);
      expect(select().value).toBe("low");
      fireEvent.change(select(), { target: { value: "" } });
      expect(onChange).toHaveBeenCalledWith("");
    });

    it("keeps auto as the empty option's label with no unset", () => {
      render(<EffortPicker aria-label="Effort" onChange={vi.fn()} />);
      expect(options()[0]).toEqual(["", "auto"]);
    });
  });

  it("hands up the effort picked", () => {
    const onChange = vi.fn();
    render(<EffortPicker aria-label="Effort" value="high" onChange={onChange} />);
    fireEvent.change(select(), { target: { value: "max" } });
    expect(onChange).toHaveBeenCalledWith("max");
  });

  it("passes its id and disabled to the select, and its class to the box around it", () => {
    render(<EffortPicker id="effort-x" className="pick" disabled aria-label="Effort" value="high" onChange={vi.fn()} />);
    expect(select().id).toBe("effort-x");
    expect(select().className.split(" ")).not.toContain("pick");
    expect(select().parentElement!.className.split(" ")).toContain("pick");
    expect(select().disabled).toBe(true);
  });

  describe("its own box and arrow", () => {
    const classes = (el: Element | null | undefined) => (el?.getAttribute("class") ?? "").split(" ");

    it("draws the select bare inside its box, with the muted chevron in flow at the box's right edge, as the reference lays it out", () => {
      render(<EffortPicker aria-label="Effort" value="high" onChange={vi.fn()} />);
      const box = select().parentElement!;
      expect(classes(box)).toEqual(expect.arrayContaining(["flex", "items-center"]));
      expect(classes(box)).not.toContain("relative");
      expect(classes(select())).toEqual(expect.arrayContaining(["appearance-none", "bg-transparent", "w-full", "pr-8"]));
      const arrow = box.querySelector("svg");
      expect(arrow).not.toBeNull();
      expect(arrow!.previousElementSibling).toBe(select());
      expect(classes(arrow)).toEqual(expect.arrayContaining(["pointer-events-none", "-ml-6", "mr-2.5", "text-(--set-muted)"]));
      expect(classes(arrow)).not.toContain("absolute");
    });

    it("leaves the select's height and padding to its box, so the text sits where New session's reference puts it", () => {
      render(<EffortPicker aria-label="Effort" value="high" onChange={vi.fn()} className="h-8 py-1" />);
      expect(classes(select()).filter((name) => /^(p[ytb]|h)-/.test(name) && name !== "h-full")).toEqual([]);
      expect(classes(select().parentElement)).toEqual(expect.arrayContaining(["h-8", "py-1"]));
    });

    it("dims its box while disabled or while a change is unanswered, and not otherwise", () => {
      const { rerender } = render(<EffortPicker aria-label="Effort" value="high" onChange={vi.fn()} />);
      expect(classes(select().parentElement)).not.toContain("opacity-50");
      rerender(<EffortPicker aria-label="Effort" value="high" disabled onChange={vi.fn()} />);
      expect(classes(select().parentElement)).toContain("opacity-50");
      rerender(<EffortPicker aria-label="Effort" value="high" aria-disabled onChange={vi.fn()} />);
      expect(classes(select().parentElement)).toContain("opacity-50");
    });
  });
});
