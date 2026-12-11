import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { BoardIcon, MachinesIcon, TimelineIcon } from "./icons";

afterEach(cleanup);

describe("navigation icons", () => {
  it.each([
    ["MachinesIcon", MachinesIcon],
    ["BoardIcon", BoardIcon],
    ["TimelineIcon", TimelineIcon],
  ])("%s draws a small svg that a screen reader skips", (_, Icon) => {
    const { container } = render(<Icon />);
    const svg = container.querySelector("svg")!;
    expect(svg.getAttribute("aria-hidden")).toBe("true");
    expect(svg.getAttribute("class")).toBe("size-3.5");
    expect(svg.getAttribute("viewBox")).toBe("0 0 16 16");
  });
});
