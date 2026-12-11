import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { BoardIcon, MachinesIcon, TimelineIcon } from "./icons";

afterEach(cleanup);

describe("navigation icons", () => {
  it.each([
    ["MachinesIcon", MachinesIcon],
    ["BoardIcon", BoardIcon],
    ["TimelineIcon", TimelineIcon],
  ])("%s draws an svg that a screen reader skips", (_, Icon) => {
    const { container } = render(<Icon />);
    const svg = container.querySelector("svg")!;
    expect(svg.getAttribute("aria-hidden")).toBe("true");
    expect(svg.childElementCount).toBeGreaterThan(0);
  });

  it("draws a different glyph for each", () => {
    const drawn = [MachinesIcon, BoardIcon, TimelineIcon].map((Icon) => render(<Icon />).container.innerHTML);
    expect(new Set(drawn).size).toBe(3);
  });
});
