// @vitest-environment node
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, posix } from "node:path";
import { describe, expect, it } from "vitest";

const root = join(import.meta.dirname, "..");
const read = (path: string) => readFileSync(join(root, path), "utf8");
const markdown = (dir: string): string[] =>
  readdirSync(join(root, dir), { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? markdown(`${dir}${e.name}/`) : e.name.endsWith(".md") ? [`${dir}${e.name}`] : [],
  );
const pages: Record<string, string> = Object.fromEntries(["README.md", ...markdown("docs/")].map((p) => [p, read(p)]));
const images = readdirSync(join(root, "docs/guide/images")).map((name) => `docs/guide/images/${name}`);

const GUIDE = "docs/guide/";
const guidePages = Object.keys(pages).filter((p) => p.startsWith(GUIDE) && !p.slice(GUIDE.length).includes("/"));
const RUNBOOKS = "docs/runbooks/onboarding/";
const runbookPages = Object.keys(pages).filter((p) => p.startsWith(RUNBOOKS) && !p.slice(RUNBOOKS.length).includes("/"));

function resolve(from: string, target: string): string {
  const parts = from.split("/").slice(0, -1);
  for (const part of target.split("/")) {
    if (part === "..") parts.pop();
    else if (part !== ".") parts.push(part);
  }
  return parts.join("/");
}

function slug(heading: string): string {
  return heading
    .trim()
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .replace(/\s/g, "-");
}

function anchors(markdown: string): Set<string> {
  const found = new Set<string>();
  for (const line of markdown.replace(/```[\s\S]*?```/g, "").split("\n")) {
    const heading = /^#{1,6}\s+(.*)$/.exec(line);
    if (!heading) continue;
    const base = slug(heading[1]);
    let name = base;
    for (let n = 1; found.has(name); n++) name = `${base}-${n}`;
    found.add(name);
  }
  return found;
}

function links(markdown: string): { image: boolean; alt: string; target: string }[] {
  const text = markdown.replace(/```[\s\S]*?```/g, "").replace(/`[^`\n]*`/g, "");
  return [...text.matchAll(/(!?)\[([^\]]*)\]\(([^)\s]+)\)/g)].map((m) => ({ image: m[1] === "!", alt: m[2], target: m[3] }));
}

function expectLinksResolve(page: string) {
  for (const { target } of links(pages[page]).filter((l) => !l.image && !/^[a-z]+:/.test(l.target))) {
    const [file, anchor] = target.split("#");
    const path = file ? resolve(page, file) : page;
    if (!path.endsWith(".md")) continue;
    expect(Object.keys(pages), `${page} links ${target}`).toContain(path);
    if (anchor) expect([...anchors(pages[path])], `${page} links ${target}`).toContain(anchor);
  }
}

describe("the user guide", () => {
  it("has pages", () => {
    expect(guidePages.length).toBeGreaterThan(0);
  });

  it.each(guidePages)("%s: every image exists and says what it shows", (page) => {
    for (const { alt, target } of links(pages[page]).filter((l) => l.image)) {
      expect(images, `${page} shows ${target}`).toContain(resolve(page, target));
      expect(alt.trim(), `${page}: ${target} has alt text`).not.toBe("");
    }
  });

  it("uses every image it holds", () => {
    const shown = new Set(guidePages.flatMap((page) => links(pages[page]).filter((l) => l.image).map((l) => resolve(page, l.target))));
    expect(images.filter((image) => !shown.has(image))).toEqual([]);
  });

  it.each(guidePages)("%s: every link to a page or heading resolves", expectLinksResolve);
});

describe("the onboarding runbooks", () => {
  const journeys = [
    `${RUNBOOKS}j1-claude-subscription-mac-web.md`,
    `${RUNBOOKS}j2-claude-console-linux-cli.md`,
    `${RUNBOOKS}j3-claude-console-mac-and-linux-web.md`,
  ];

  it("are the README and one runbook per journey", () => {
    expect([...runbookPages].sort()).toEqual([`${RUNBOOKS}README.md`, ...journeys].sort());
  });

  it.each(runbookPages)("%s: every link to a page or heading resolves", expectLinksResolve);

  it("README links every runbook", () => {
    const linked = links(pages[`${RUNBOOKS}README.md`] ?? "").map((l) => resolve(`${RUNBOOKS}README.md`, l.target.split("#")[0]));
    for (const journey of journeys) expect(linked, journey).toContain(journey);
  });

  it.each(journeys)("%s: opens with Status and Before you start, runs C1 to C9 in order and ends with Record", (journey) => {
    const text = pages[journey] ?? "";
    const headings = text
      .split("\n")
      .filter((line) => /^##\s/.test(line))
      .map((line) => line.replace(/^##\s+/, ""));
    expect(text.split("\n").find((line) => line.trim() !== "" && !line.startsWith("#")), journey).toMatch(/^Status: outline/);
    const checks = headings.filter((h) => /^C\d\b/.test(h)).map((h) => h.slice(0, 2));
    expect(headings[0], journey).toBe("Before you start");
    expect(checks, journey).toEqual(["C1", "C2", "C3", "C4", "C5", "C6", "C7", "C8", "C9"]);
    expect(headings.at(-1), journey).toBe("Record");
    expect(text.match(/^Passes when: /gm)?.length, journey).toBe(9);
  });

  const SPEC = "docs/specs/onboarding-personas.md";
  const fromSpec = posix.relative(RUNBOOKS, posix.dirname(SPEC));
  const specChecks: Record<string, string> = Object.fromEntries(
    (pages[SPEC] ?? "")
      .split("\n")
      .map((line) => /^\|\s*(C\d)\s*\|[^|]*\|(.*)\|\s*$/.exec(line))
      .filter((m): m is RegExpExecArray => m !== null)
      .map((m) => [m[1], m[2].trim().replace(/\]\((?![a-z]+:|#)([^)\s]+)\)/g, `](${fromSpec}/$1)`)]),
  );

  it("the spec names C1 to C9", () => {
    expect(Object.keys(specChecks)).toEqual(["C1", "C2", "C3", "C4", "C5", "C6", "C7", "C8", "C9"]);
  });

  it.each(journeys)("%s: each check's Passes when line is the spec's, word for word", (journey) => {
    const sections = (pages[journey] ?? "").split(/^## /m).slice(1);
    for (const [id, passes] of Object.entries(specChecks)) {
      const section = sections.find((s) => s.startsWith(`${id} `)) ?? "";
      const lines = section.split("\n").filter((line) => line.startsWith("Passes when: "));
      expect(lines, `${journey} ${id}`).toEqual([`Passes when: ${passes}`]);
    }
  });

  it.each(runbookPages)("%s: names no part of the private setup", (page) => {
    expect(pages[page]).not.toMatch(/cliproxyapi|vims|review-gate/i);
  });
});

describe("the credential rotation runbook", () => {
  const RUNBOOK = "docs/runbooks/credential-rotation.md";
  const providerNames = /const providerNames\b[^=]*=\s*\{([^}]*)\}/.exec(read("web/src/accounts.ts"))?.[1] ?? "";
  const names = [...providerNames.matchAll(/:\s*"([^"]+)"/g)].map((m) => m[1]);
  const headings = (pages[RUNBOOK] ?? "").split("\n").filter((line) => line.startsWith("## "));

  it("every link to a page or heading resolves", () => expectLinksResolve(RUNBOOK));

  it("finds the provider names in accounts.ts", () => {
    expect(names.length).toBeGreaterThan(0);
  });

  it.each(names)("has a section for a %s sign-in", (name) => {
    expect(headings.filter((h) => h.includes(name) && h.includes("sign-in")), headings.join("\n")).not.toEqual([]);
  });
});

describe("build status", () => {
  const STATUS = "docs/specs/README.md";
  const indexes = ["README.md", STATUS];
  const text = (path: string) => (existsSync(join(root, path)) ? read(path) : "");
  const specs = readdirSync(join(root, "docs/specs"))
    .filter((name) => name.endsWith(".md") && name !== "README.md" && !name.endsWith("-plan.md"))
    .map((name) => `docs/specs/${name}`);

  it.each(indexes)("%s exists", (page) => {
    expect(existsSync(join(root, page)), page).toBe(true);
  });

  it.each(indexes)("%s: every link to a page or heading resolves", (page) => {
    for (const { target } of links(text(page)).filter((l) => !l.image && !/^[a-z]+:/.test(l.target))) {
      const [file, anchor] = target.split("#");
      const path = file ? resolve(page, file) : page;
      if (!path.endsWith(".md")) continue;
      expect(existsSync(join(root, path)), `${page} links ${target}`).toBe(true);
      if (anchor) expect([...anchors(read(path))], `${page} links ${target}`).toContain(anchor);
    }
  });

  it.each(indexes)("%s: every repo path it names exists", (page) => {
    const prose = text(page).replace(/```[\s\S]*?```/g, "");
    const named = [...prose.matchAll(/`([^`\n]+)`/g)].map((m) => m[1]).filter((p) => /^(docs|crates|web)\//.test(p));
    for (const path of named) expect(existsSync(join(root, path)), `${page} names ${path}`).toBe(true);
  });

  it("lists every spec once, with a status and a plan", () => {
    const rows = text(STATUS)
      .split("\n")
      .filter((line) => /^\|\s*\[/.test(line))
      .map((line) => line.split("|").slice(1, -1).map((cell) => cell.trim()));
    const listed = rows.map(([spec]) => resolve(STATUS, /\]\(([^)]+)\)/.exec(spec)?.[1] ?? ""));
    expect([...listed].sort()).toEqual([...specs].sort());
    for (const [spec, status, plan, code] of rows) {
      expect(["draft", "approved", "building", "built"], spec).toContain(status);
      const planTarget = /\]\(([^)]+)\)/.exec(plan)?.[1];
      if (planTarget) expect(planTarget, spec).toMatch(/-plan\.md$/);
      else expect(plan, spec).toBe("none");
      const paths = [...(code ?? "").matchAll(/`([^`]+)`/g)].map((m) => m[1]);
      expect(paths.length, spec).toBeGreaterThan(0);
      for (const path of paths) expect(existsSync(join(root, path)), `${spec} names ${path}`).toBe(true);
    }
    const plans = readdirSync(join(root, "docs/specs"))
      .filter((name) => name.endsWith("-plan.md"))
      .map((name) => `docs/specs/${name}`);
    const linkedPlans = new Set(rows.map(([, , plan]) => resolve(STATUS, /\]\(([^)]+)\)/.exec(plan)?.[1] ?? "")));
    expect(plans.filter((plan) => !linkedPlans.has(plan))).toEqual([]);
  });

  it("no page under docs/specs/ says nothing of it is built", () => {
    const stale = Object.keys(pages)
      .filter((page) => page.startsWith("docs/specs/"))
      .flatMap((page) =>
        pages[page]
          .split("\n")
          .filter((line) => /Nothing.*is built/.test(line))
          .map((line) => `${page}: ${line}`),
      );
    expect(stale).toEqual([]);
  });

  it.each(specs)("%s: its status line points to the build status table", (spec) => {
    const status = read(spec)
      .split("\n")
      .find((line) => line.startsWith("Status:"));
    expect(status, spec).toContain("See [docs/specs/README.md](README.md) for build status.");
    expect(status, spec).not.toMatch(/Nothing.*is built/);
  });
});
