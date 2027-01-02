// @vitest-environment node
/// <reference types="node" />
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { cssBlocks, cssDeclarations } from "./test-css";

const flowDir = import.meta.dirname;
const css = readFileSync(join(flowDir, "flow.css"), "utf8");
const icons = readFileSync(join(flowDir, "icons.tsx"), "utf8");

const DARK_SELECTOR = '[data-look="dark"],\n:root {';
const LIGHT_SELECTOR = '[data-look="light"],\n:root[data-theme="light"] {';
const TERMINAL = ["--flow-term", "--flow-term-text", "--flow-term-dim", "--flow-term-ok"];

const LIGHT: Record<string, string> = {
  "--flow-bg": "#F5F6F7",
  "--flow-card": "#FFFFFF",
  "--flow-raised": "#EDEFF2",
  "--flow-border": "#E0E3E8",
  "--flow-text": "#111316",
  "--flow-muted": "#5A616C",
  "--flow-dim": "#878E99",
  "--flow-ok": "#1E9A59",
  "--flow-warn": "#B5771A",
  "--flow-err": "#D13B36",
  "--flow-accent": "#9DD12A",
  "--flow-on-accent": "#0E0F11",
  "--flow-accent-wash": "#9DD12A14",
  "--flow-shadow": "#0E0F1126",
  "--flow-err-line": "#D13B3655",
  "--flow-accent-line": "#5C8A0C55",
  "--flow-accent-text": "#50780A",
  "--flow-chip-1": "#B2305B",
  "--flow-chip-2": "#107365",
  "--flow-chip-3": "#4A7319",
  "--flow-chip-4": "#6A4FD0",
  "--flow-chip-5": "#2D5FC0",
  "--flow-chip-1-fill": "#E8618C26",
  "--flow-chip-2-fill": "#3CC6B426",
  "--flow-chip-3-fill": "#9BD35A26",
  "--flow-chip-4-fill": "#B49CFF26",
  "--flow-chip-5-fill": "#5B8DEF26",
};

function block(selector: string): Map<string, string> {
  const [found] = cssBlocks(css, selector);
  return new Map([...cssDeclarations(found ?? "")].filter(([name]) => name.startsWith("--flow-")));
}

const dark = block(DARK_SELECTOR);
const light = block(LIGHT_SELECTOR);

type Rgba = [number, number, number, number];

function rgba(hex: string): Rgba {
  const h = hex.replace("#", "");
  const byte = (i: number) => parseInt(h.slice(i, i + 2), 16) / 255;
  return [byte(0), byte(2), byte(4), h.length === 8 ? byte(6) : 1];
}

function over(top: Rgba, under: Rgba): Rgba {
  const a = top[3];
  return [top[0] * a + under[0] * (1 - a), top[1] * a + under[1] * (1 - a), top[2] * a + under[2] * (1 - a), 1];
}

function luminance([r, g, b]: Rgba): number {
  const lin = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function contrast(fore: Rgba, back: Rgba): number {
  const solid = over(back, rgba("#FFFFFF"));
  const [a, b] = [luminance(over(fore, solid)), luminance(solid)];
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

function lightToken(name: string): Rgba {
  const value = light.get(name);
  expect(value, name).toBeDefined();
  return rgba(value as string);
}

describe("the light Flow tokens", () => {
  it("declare the dark block for the dark preview and :root, and the light block for the light preview and the light theme, each preview first", () => {
    expect(css).toContain(DARK_SELECTOR);
    expect(css).toContain(LIGHT_SELECTOR);
    expect(css.indexOf(LIGHT_SELECTOR)).toBeGreaterThan(css.indexOf(DARK_SELECTOR));
    expect(dark.size).toBeGreaterThan(0);
    expect(light.size).toBeGreaterThan(0);
  });

  it("give every --flow-* colour on :root a light value, except the four terminal tokens, which keep one", () => {
    const missing = [...dark.keys()].filter((name) => !TERMINAL.includes(name) && !light.has(name));
    expect(missing).toEqual([]);
    for (const name of TERMINAL) {
      expect(dark.has(name), name).toBe(true);
      expect(light.has(name), name).toBe(false);
    }
  });

  it("are the issue's light values, the chip fills declared again with their :root values", () => {
    expect(Object.fromEntries(light)).toEqual(LIGHT);
    for (const n of [1, 2, 3, 4, 5]) expect(light.get(`--flow-chip-${n}-fill`)).toBe(dark.get(`--flow-chip-${n}-fill`));
  });

  it("add flow-accent-text, #C8F060 in the dark block", () => {
    expect(dark.get("--flow-accent-text")).toBe("#C8F060");
  });
});

describe("the light Flow contrast", () => {
  const grounds = ["--flow-bg", "--flow-card", "--flow-raised"];

  it("keeps text, muted and accent-text at 4.5 or more on bg, card and raised", () => {
    for (const fore of ["--flow-text", "--flow-muted", "--flow-accent-text"])
      for (const back of grounds) expect(contrast(lightToken(fore), lightToken(back)), `${fore} on ${back}`).toBeGreaterThanOrEqual(4.5);
  });

  it("keeps ok, warn, err and dim at 3 or more on card", () => {
    for (const fore of ["--flow-ok", "--flow-warn", "--flow-err", "--flow-dim"])
      expect(contrast(lightToken(fore), lightToken("--flow-card")), fore).toBeGreaterThanOrEqual(3);
  });

  it("keeps each chip at 4.5 or more on its fill laid over bg, card and raised", () => {
    for (const n of [1, 2, 3, 4, 5])
      for (const back of grounds) {
        const fill = over(lightToken(`--flow-chip-${n}-fill`), lightToken(back));
        expect(contrast(lightToken(`--flow-chip-${n}`), fill), `chip ${n} on ${back}`).toBeGreaterThanOrEqual(4.5);
      }
  });
});

describe("the Flow icon colour overrides", () => {
  it("fill the spinner and the accent icon with flow-accent-text and the warn icon with flow-warn", () => {
    expect(css).toMatch(/\.flow-activity-spin path \{\s*fill: var\(--flow-accent-text\);\s*\}/);
    expect(css).toMatch(/\.flow-accent-icon path \{\s*fill: var\(--flow-accent-text\);\s*\}/);
    expect(css).toMatch(/\.flow-warn-icon path \{\s*fill: var\(--flow-warn\);\s*\}/);
  });

  it("keep, in the dark block, the hex each icon draws in icons.tsx", () => {
    expect(icons).toContain('fill="#c8f060"');
    expect(icons).toContain('fill="#f2b44b"');
    expect(dark.get("--flow-accent-text")?.toLowerCase()).toBe("#c8f060");
    expect(dark.get("--flow-warn")?.toLowerCase()).toBe("#f2b44b");
  });
});

describe("project chips shared with Settings", () => {
  const settings = readFileSync(join(flowDir, "..", "index.css"), "utf8");

  it("draws the five dark project colours the same in Flow and Settings", () => {
    const first = (sheet: string, name: string) => new RegExp(`${name}: (#[0-9A-F]{6});`).exec(sheet)?.[1];
    for (const n of [1, 2, 3, 4, 5]) {
      const flow = first(css, `--flow-chip-${n}`);
      expect(flow).toBeDefined();
      expect(first(settings, `--set-project-${n}`), `project ${n}`).toBe(flow);
    }
  });
});
