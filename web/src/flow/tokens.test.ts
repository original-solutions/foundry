// @vitest-environment node
/// <reference types="node" />
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const flowDir = import.meta.dirname;
const fontsDir = join(flowDir, "..", "fonts");
const css = readFileSync(join(flowDir, "flow.css"), "utf8");
const versionsText = readFileSync(join(fontsDir, "VERSIONS"), "utf8");

const SPEC_TOKENS: Record<string, string> = {
  "flow-bg": "#0E0F11",
  "flow-card": "#15171A",
  "flow-raised": "#1C1F23",
  "flow-border": "#26292E",
  "flow-text": "#ECEDEE",
  "flow-muted": "#8B9099",
  "flow-dim": "#5D626B",
  "flow-term": "#08090A",
  "flow-term-text": "#C9CDD3",
  "flow-term-dim": "#6B717B",
  "flow-ok": "#6FD39B",
  "flow-warn": "#F2B44B",
  "flow-err": "#F0605A",
  "flow-err-line": "#F0605A55",
  "flow-accent": "#C8F060",
  "flow-on-accent": "#0E0F11",
  "flow-accent-wash": "#C8F06008",
  "flow-accent-line": "#C8F06033",
  "flow-shadow": "#00000099",
  "flow-term-ok": "#6FD39B",
  "flow-accent-text": "#C8F060",
};

const RELEASES: Record<string, { tag: string; url: string }> = {
  Inter: { tag: "v4.1", url: "https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip" },
  "JetBrains Mono": {
    tag: "v2.304",
    url: "https://github.com/JetBrains/JetBrainsMono/releases/download/v2.304/JetBrainsMono-2.304.zip",
  },
};

const SPEC_FACES = ["Inter 400", "Inter 500", "Inter 600", "JetBrains Mono 400", "JetBrains Mono 600"];

function blocks(source: string, selector: string): string[] {
  const found: string[] = [];
  let at = source.indexOf(selector);
  while (at >= 0) {
    const open = source.indexOf("{", at);
    const close = source.indexOf("}", open);
    found.push(source.slice(open + 1, close));
    at = source.indexOf(selector, close);
  }
  return found;
}

function declarations(block: string): Map<string, string> {
  return new Map([...block.matchAll(/([-a-z]+)\s*:\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}

type Pinned = { file: string; family: string; weight: string; tag: string; url: string; sha256: string };

function pinned(text: string): Pinned[] {
  return text
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => {
      const words = line.trim().split(/\s+/);
      const [sha, url, tag, weight] = words.slice(-4).reverse();
      return {
        file: words[0],
        family: words.slice(1, -4).join(" "),
        weight,
        tag,
        url,
        sha256: sha.replace(/^sha256:/, ""),
      };
    });
}

function faces(source: string) {
  return blocks(source, "@font-face").map((block) => {
    const d = declarations(block);
    return {
      family: (d.get("font-family") ?? "").replace(/^["']|["']$/g, ""),
      weight: d.get("font-weight") ?? "",
      src: d.get("src") ?? "",
      display: d.get("font-display") ?? "",
    };
  });
}

describe("the Flow colour tokens", () => {
  it("are the spec's twenty-one tokens on :root, names and values exact", () => {
    const roots = blocks(css, ":root {");
    expect(roots).toHaveLength(1);
    const tokens = Object.fromEntries(
      [...declarations(roots[0])].filter(([name]) => name.startsWith("--flow-")).map(([name, value]) => [name.slice(2), value]),
    );
    expect(tokens).toEqual(SPEC_TOKENS);
    expect(Object.keys(tokens)).toHaveLength(21);
  });
});

describe("the Flow fonts", () => {
  const declared = faces(css);
  const versions = pinned(versionsText);

  it("declares Inter 400, 500 and 600 and JetBrains Mono 400 and 600, each blocking on its local woff2", () => {
    expect(declared.map((f) => `${f.family} ${f.weight}`).sort()).toEqual(SPEC_FACES);
    for (const face of declared) {
      expect(face.src).toMatch(/^url\("\.\.\/fonts\/[^"/]+\.woff2"\) format\("woff2"\)$/);
      expect(face.display).toBe("block");
    }
  });

  it("pins one line per woff2 in VERSIONS, each a file a face names with that face's family and weight", () => {
    expect(versions).toHaveLength(5);
    for (const face of declared) {
      const file = /\.\.\/fonts\/([^"]+)"/.exec(face.src)?.[1];
      const line = versions.find((v) => v.file === file);
      expect(line, `${face.family} ${face.weight}`).toBeDefined();
      expect(`${line?.family} ${line?.weight}`).toBe(`${face.family} ${face.weight}`);
    }
  });

  it("records where each file came from and its sha256, and the file on disk has that hash", () => {
    expect(new Set(versions.map((v) => v.file)).size).toBe(5);
    for (const v of versions) {
      expect(v.file).toMatch(/\.woff2$/);
      expect({ tag: v.tag, url: v.url }, v.file).toEqual(RELEASES[v.family]);
      expect(v.sha256).toMatch(/^[0-9a-f]{64}$/);
      const path = join(fontsDir, v.file);
      expect(existsSync(path), v.file).toBe(true);
      expect(createHash("sha256").update(readFileSync(path)).digest("hex"), v.file).toBe(v.sha256);
    }
  });

  it("ships each family's licence beside the fonts", () => {
    for (const licence of ["OFL-Inter.txt", "OFL-JetBrainsMono.txt"]) {
      expect(readFileSync(join(fontsDir, licence), "utf8")).toContain("SIL OPEN FONT LICENSE");
    }
  });
});
