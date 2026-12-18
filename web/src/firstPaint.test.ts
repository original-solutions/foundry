import { afterEach, describe, expect, it, vi } from "vitest";
import page from "../index.html?raw";
import { storedTheme } from "./theme";

const head = new DOMParser().parseFromString(page, "text/html").head;
const inline = [...head.querySelectorAll("script")].filter((script) => !script.hasAttribute("src") && !script.hasAttribute("type"));

function runInline() {
  new Function(inline[0].textContent ?? "")();
}

function device(light: boolean | undefined) {
  if (light === undefined) {
    vi.stubGlobal("matchMedia", undefined);
    return;
  }
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(prefers-color-scheme: light)" && light, media: query }));
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
  delete document.documentElement.dataset.theme;
});

describe("the theme before the first paint", () => {
  it("is set by one classic inline script at the head's start, before any stylesheet or module script, with no comment", () => {
    expect(inline).toHaveLength(1);
    const script = inline[0];
    const before = [...head.children].slice(0, [...head.children].indexOf(script));
    expect(before.some((el) => el.matches('link[rel="stylesheet"], style, script'))).toBe(false);
    expect(script.textContent).not.toMatch(/\/\/|\/\*/);
  });

  const kept = ["dark", "light", "system", "blue", null] as const;
  const devices = [
    ["a dark device", false],
    ["a light device", true],
    ["no matchMedia", undefined],
  ] as const;

  for (const [name, light] of devices) {
    it.each(kept)(`gives storedTheme()'s answer for %s stored on ${name}`, (value) => {
      device(light);
      if (value !== null) localStorage.setItem("foundry.theme", value);
      runInline();
      expect(document.documentElement.dataset.theme).toBe(storedTheme());
    });

    it(`gives storedTheme()'s answer when the store throws on read on ${name}`, () => {
      device(light);
      localStorage.setItem("foundry.theme", "light");
      vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
        throw new Error("blocked");
      });
      runInline();
      expect(document.documentElement.dataset.theme).toBe(storedTheme());
    });
  }
});
