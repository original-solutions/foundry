/// <reference types="node" />
import { render } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { ComponentType } from "react";
import { describe, expect, it } from "vitest";
import * as icons from "./icons";

const exportsDir = join(import.meta.dirname, "..", "..", "..", "docs", "specs", "flow-board");
const EXPORTS = ["pipeline-v1.html", "peek-v1.html"];

const ICONS: Record<string, keyof typeof icons> = {
  factory: "LucideFactory",
  search: "LucideSearch",
  plus: "LucidePlus",
  sparkles: "LucideSparkles",
  x: "LucideX",
  loader: "LucideLoader",
  terminal: "LucideTerminal",
  "square-terminal": "LucideSquareTerminal",
  "maximize-2": "LucideMaximize2",
  square: "LucideSquare",
};

const drawn = EXPORTS.flatMap((file) =>
  [...new DOMParser().parseFromString(readFileSync(join(exportsDir, file), "utf8"), "text/html").querySelectorAll("svg[data-icon-name]")].map(
    (svg) => ({ file, name: svg.getAttribute("data-icon-name") ?? "", svg }),
  ),
);

function markup(node: Element): string {
  const attrs = [...node.attributes]
    .filter((a) => a.name !== "style" && !a.name.startsWith("data-"))
    .map((a) => `${a.name}="${a.value}"`)
    .sort();
  const children = [...node.children].map(markup).join("");
  return `<${node.localName} ${attrs.join(" ")}>${children}</${node.localName}>`;
}

function children(svg: Element): string {
  return [...svg.children].map(markup).join("");
}

describe("the Flow icons", () => {
  it("are every icon the two exports draw, one component each", () => {
    expect([...new Set(drawn.map((d) => d.name))].sort()).toEqual(Object.keys(ICONS).sort());
    expect(Object.keys(icons).sort()).toEqual(Object.values(ICONS).sort());
  });

  for (const { file, name, svg } of drawn) {
    it(`${ICONS[name]} draws ${file}'s ${name} icon`, () => {
      const Icon = icons[ICONS[name]] as ComponentType<{ className?: string }>;
      const { container } = render(<Icon className="size-4 flow-icon-probe" />);
      const rendered = container.querySelector("svg");
      expect(rendered).not.toBeNull();
      expect(container.children).toHaveLength(1);
      expect(rendered?.getAttribute("viewBox")).toBe(svg.getAttribute("viewBox"));
      expect(children(rendered!)).toBe(children(svg));
      expect(children(rendered!)).not.toBe("");
      expect(rendered?.getAttribute("aria-hidden")).toBe("true");
      expect(rendered?.getAttribute("class")).toBe("size-4 flow-icon-probe");
      expect(rendered?.hasAttribute("width")).toBe(false);
      expect(rendered?.hasAttribute("height")).toBe(false);
    });
  }
});
