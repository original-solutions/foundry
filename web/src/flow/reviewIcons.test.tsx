/// <reference types="node" />
import { render } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import * as icons from "./reviewIcons";

const frames = ["flow-running-dark.html", "flow-finished-dark.html"].map((name) => readFileSync(join(import.meta.dirname, "..", "..", "..", "docs", "specs", "review-gate", name), "utf8")).join("\n");

describe("the review's icons", () => {
  it.each(Object.entries(icons))("%s is the drawing in the frames", (_name, Icon) => {
    const { container } = render(<Icon />);
    const drawn = container.querySelector("path")!.getAttribute("d")!;
    expect(drawn.length).toBeGreaterThan(50);
    expect(frames).toContain(`d="${drawn}"`);
  });
});
