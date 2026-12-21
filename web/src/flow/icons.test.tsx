/// <reference types="node" />
import { render } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import type { ComponentType } from "react";
import { describe, expect, it } from "vitest";
import * as icons from "./icons";

const exportsDir = join(import.meta.dirname, "..", "..", "..", "docs", "specs", "flow-board");
const EXPORTS = ["pipeline-v4.html", "peek-v5.html"];

const ICONS: Record<string, keyof typeof icons> = {
  factory: "LucideFactory",
  search: "LucideSearch",
  plus: "LucidePlus",
  x: "LucideX",
  loader: "LucideLoader",
  terminal: "LucideTerminal",
  "square-terminal": "LucideSquareTerminal",
  "maximize-2": "LucideMaximize2",
  square: "LucideSquare",
  "git-merge": "LucideGitMerge",
  "file-diff": "LucideFileDiff",
  archive: "LucideArchive",
  list: "LucideList",
  pencil: "LucidePencil",
  "circle-stop": "LucideCircleStop",
  "external-link": "LucideExternalLink",
  copy: "LucideCopy",
  "chevron-down": "LucideChevronDown",
};

const SIZED: Record<string, keyof typeof icons> = {
  "plus 0 0 13 13": "LucidePlus13",
  "square-terminal 0 0 13 13": "LucideSquareTerminal13",
};

const PHONE_EXPORTS = ["mobile-quiet-v1.html", "mobile-needs-you-v1.html", "mobile-blocked-v1.html"];

const PHONE: Record<string, keyof typeof icons> = {
  lock: "LucideLock",
  "chevron-right": "LucideChevronRight",
  "chevron-left": "LucideChevronLeft",
  "git-merge": "LucideGitMerge",
};

const EXTRA = ["GithubMark", "LucideSparkles", "LucideGitPullRequestArrow"];

const RESIZED: Record<string, { layer: string; fill: string }> = {
  "loader 0 0 12 12": { layer: "Activity Loader", fill: "#c8f060" },
  "git-merge 0 0 14 14": { layer: "git-merge icon", fill: "#0e0f11" },
};

const OCTICON_MARK_GITHUB =
  "M8 0c4.42 0 8 3.58 8 8a8.013 8.013 0 0 1-5.45 7.59c-.4.08-.55-.17-.55-.38 0-.27.01-1.13.01-2.2 0-.75-.25-1.23-.54-1.48 1.78-.2 3.65-.88 3.65-3.95 0-.88-.31-1.59-.82-2.15.08-.2.36-1.02-.08-2.12 0 0-.67-.22-2.2.82-.64-.18-1.32-.27-2-.27-.68 0-1.36.09-2 .27-1.53-1.03-2.2-.82-2.2-.82-.44 1.1-.16 1.92-.08 2.12-.51.56-.82 1.28-.82 2.15 0 3.06 1.86 3.75 3.64 3.95-.23.2-.44.55-.51 1.07-.46.21-1.61.55-2.33-.66-.15-.24-.6-.83-1.23-.82-.67.01-.27.38.01.53.34.19.73.9.82 1.13.16.45.68 1.31 2.69.94 0 .67.01 1.3.01 1.49 0 .21-.15.45-.55.38A7.995 7.995 0 0 1 0 8c0-4.42 3.58-8 8-8Z";

const drawn = EXPORTS.flatMap((file) =>
  [...new DOMParser().parseFromString(readFileSync(join(exportsDir, file), "utf8"), "text/html").querySelectorAll("svg[data-icon-name]")].map(
    (svg) => {
      const name = svg.getAttribute("data-icon-name") ?? "";
      const key = `${name} ${svg.getAttribute("viewBox")}`;
      return { file, name, svg, resized: RESIZED[key], component: SIZED[key] ?? ICONS[name] };
    },
  ),
);

const phoneDrawn = PHONE_EXPORTS.flatMap((file) =>
  [...new DOMParser().parseFromString(readFileSync(join(exportsDir, file), "utf8"), "text/html").querySelectorAll("svg[data-icon-name]")]
    .map((svg) => ({ file, name: svg.getAttribute("data-icon-name") ?? "", svg }))
    .filter((d) => d.name in PHONE),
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
    expect(Object.keys(icons).sort()).toEqual([...new Set([...Object.values(ICONS), ...Object.values(SIZED), ...Object.values(PHONE), ...EXTRA])].sort());
  });

  it("include the lock, both chevrons and the merge the phone exports draw", () => {
    expect([...new Set(phoneDrawn.map((d) => d.name))].sort()).toEqual(Object.keys(PHONE).sort());
  });

  for (const { file, name, svg } of phoneDrawn) {
    it(`${PHONE[name]} draws ${file}'s ${name} icon`, () => {
      const Icon = icons[PHONE[name]] as ComponentType<{ className?: string }>;
      const { container } = render(<Icon className="size-4 flow-icon-probe" />);
      const rendered = container.querySelector("svg");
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

  for (const { file, name, svg, resized } of drawn.filter((d) => d.resized !== undefined)) {
    it(`${ICONS[name]} stands in for ${file}'s ${svg.getAttribute("viewBox")} ${name} icon, which only the ${resized.layer} layer draws`, () => {
      expect(svg.getAttribute("data-pencil-name")).toBe(resized.layer);
      expect([...svg.querySelectorAll("path")].map((path) => path.getAttribute("fill"))).toEqual([resized.fill]);
      const Icon = icons[ICONS[name]] as ComponentType<{ className?: string }>;
      const { container } = render(<Icon className="size-3" />);
      expect(container.querySelector("svg")?.getAttribute("viewBox")).not.toBe(svg.getAttribute("viewBox"));
    });
  }

  for (const { file, name, svg, component } of drawn.filter((d) => d.resized === undefined)) {
    it(`${component} draws ${file}'s ${svg.getAttribute("viewBox")} ${name} icon`, () => {
      const Icon = icons[component] as ComponentType<{ className?: string }>;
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

  it("GithubMark draws Primer's 16px mark-github octicon in flow-muted", () => {
    const { container } = render(<icons.GithubMark className="size-3" />);
    const svg = container.querySelector("svg");
    expect(container.children).toHaveLength(1);
    expect(svg?.getAttribute("viewBox")).toBe("0 0 16 16");
    expect(svg?.getAttribute("aria-hidden")).toBe("true");
    expect(svg?.getAttribute("class")).toBe("size-3");
    expect(svg?.hasAttribute("width")).toBe(false);
    const paths = svg?.querySelectorAll("path") ?? [];
    expect(paths).toHaveLength(1);
    expect(paths[0].getAttribute("d")).toBe(OCTICON_MARK_GITHUB);
    expect(paths[0].getAttribute("fill")).toBe("#8b9099");
  });

  it("LucideGitPullRequestArrow draws Lucide's git-pull-request-arrow in the current colour", () => {
    const { container } = render(<icons.LucideGitPullRequestArrow className="size-3" />);
    const svg = container.querySelector("svg");
    expect(container.children).toHaveLength(1);
    expect(svg?.getAttribute("viewBox")).toBe("0 0 24 24");
    expect(svg?.getAttribute("aria-hidden")).toBe("true");
    expect(svg?.getAttribute("class")).toBe("size-3");
    expect(svg?.getAttribute("stroke")).toBe("currentColor");
    expect(svg?.getAttribute("fill")).toBe("none");
    expect(svg?.hasAttribute("width")).toBe(false);
    expect(children(svg!)).toBe(
      [
        '<circle cx="5" cy="6" r="3"></circle>',
        '<path d="M5 9v12"></path>',
        '<circle cx="19" cy="18" r="3"></circle>',
        '<path d="m15 9-3-3 3-3"></path>',
        '<path d="M12 6h5a2 2 0 0 1 2 2v7"></path>',
      ].join(""),
    );
  });
});
