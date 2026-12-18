import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import tailwindTheme from "tailwindcss/theme.css?raw";
import appCss from "./index.css?raw";
import { ThemeButton } from "./ThemeButton";
import { SettingsAppearance } from "./SettingsAppearance";
import { applyTheme, flippedShade, setTheme, storedTheme, useTheme, useThemeChoice, type ThemeChoice } from "./theme";
import { pageProps } from "./test-utils";

const sources = import.meta.glob(["./**/*.tsx", "./**/*.ts", "!./**/*.test.*"], { query: "?raw", import: "default", eager: true }) as Record<string, string>;

function colours(css: string): Map<string, string> {
  return new Map([...css.matchAll(/--color-([a-z]+-\d+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
}

function rule(css: string, selector: string): string {
  const start = css.indexOf(`${selector} {`);
  if (start < 0) return "";
  return css.slice(start, css.indexOf("}", start));
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  setTheme("system");
  localStorage.clear();
  delete document.documentElement.dataset.theme;
});

function device(light: boolean) {
  const heard = new Set<() => void>();
  const now = { light };
  vi.stubGlobal("matchMedia", (query: string) => ({
    get matches() {
      return query === "(prefers-color-scheme: light)" && now.light;
    },
    media: query,
    addEventListener: (_type: string, listener: () => void) => heard.add(listener),
    removeEventListener: (_type: string, listener: () => void) => heard.delete(listener),
  }));
  return {
    turn(to: boolean) {
      now.light = to;
      act(() => {
        for (const listener of heard) listener();
      });
    },
  };
}

describe("the light theme's palette", () => {
  const dark = colours(tailwindTheme);
  const light = colours(rule(appCss, ':root[data-theme="light"]'));

  it("mirrors each shade across the scale: 50 and 950 swap, 500 stays", () => {
    expect(flippedShade(50)).toBe(950);
    expect(flippedShade(950)).toBe(50);
    expect(flippedShade(300)).toBe(700);
    expect(flippedShade(500)).toBe(500);
  });

  it("gives every colour the UI uses its mirrored shade from Tailwind's palette", () => {
    const used = new Set<string>();
    for (const text of Object.values(sources)) {
      for (const m of text.matchAll(/\b(?:bg|text|border|ring|fill|stroke|from|to|via|outline|shadow|divide|caret|accent|decoration|placeholder)-([a-z]+)-(\d{2,3})\b/g)) {
        used.add(m[1]);
      }
    }
    expect(used.size).toBeGreaterThan(3);
    expect(dark.size).toBeGreaterThan(200);
    for (const hue of used) {
      for (const shade of [50, 100, 200, 300, 400, 500, 600, 700, 800, 900, 950]) {
        const name = `${hue}-${shade}`;
        expect(light.get(name), name).toBe(dark.get(`${hue}-${flippedShade(shade)}`));
      }
    }
  });

  it("keeps the terminal well dark: black is not remapped", () => {
    expect(light.has("black")).toBe(false);
    expect(rule(appCss, ':root[data-theme="light"]')).toContain("color-scheme: light");
  });
});

describe("the theme choice", () => {
  it("shows light with nothing stored on a light device", () => {
    device(true);
    expect(storedTheme()).toBe("light");
  });

  it("shows dark with nothing stored on a dark device", () => {
    device(false);
    expect(storedTheme()).toBe("dark");
  });

  it("shows a stored dark on a light device", () => {
    device(true);
    localStorage.setItem("foundry.theme", "dark");
    expect(storedTheme()).toBe("dark");
  });

  it("shows dark for System where the browser has no matchMedia", () => {
    vi.stubGlobal("matchMedia", undefined);
    localStorage.setItem("foundry.theme", "system");
    expect(storedTheme()).toBe("dark");
  });

  it.each([
    ["nothing stored", "system", null],
    ["a stored system", "system", "system"],
    ["a stored dark", "dark", "dark"],
    ["a stored light", "light", "light"],
    ["any other value", "system", "blue"],
  ] as const)("reads %s as the choice %s", (_name, choice: ThemeChoice, kept) => {
    device(true);
    if (kept !== null) localStorage.setItem("foundry.theme", kept);
    function Shows() {
      return <output data-testid="choice">{useThemeChoice()}</output>;
    }
    render(<Shows />);
    expect(screen.getByTestId("choice").textContent).toBe(choice);
    expect(storedTheme()).toBe(choice === "dark" ? "dark" : "light");
  });

  it("reads an unreadable store as System", () => {
    device(true);
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    function Shows() {
      return <output data-testid="choice">{useThemeChoice()}</output>;
    }
    render(<Shows />);
    expect(screen.getByTestId("choice").textContent).toBe("system");
    expect(storedTheme()).toBe("light");
  });

  it("keeps System and the theme it shows apart, and stores the choice", () => {
    device(true);
    function Shows() {
      return (
        <>
          <output data-testid="choice">{useThemeChoice()}</output>
          <output data-testid="theme">{useTheme()}</output>
        </>
      );
    }
    render(<Shows />);
    act(() => setTheme("dark"));
    expect(screen.getByTestId("choice").textContent).toBe("dark");
    expect(screen.getByTestId("theme").textContent).toBe("dark");
    act(() => setTheme("system"));
    expect(localStorage.getItem("foundry.theme")).toBe("system");
    expect(screen.getByTestId("choice").textContent).toBe("system");
    expect(screen.getByTestId("theme").textContent).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
  });

  it("flips from the top-bar button to an explicit theme, which ends System", () => {
    device(true);
    render(<ThemeButton />);
    fireEvent.click(screen.getByRole("button", { name: "Switch to dark theme" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(localStorage.getItem("foundry.theme")).toBe("dark");
    expect(storedTheme()).toBe("dark");

    fireEvent.click(screen.getByRole("button", { name: "Switch to light theme" }));
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(localStorage.getItem("foundry.theme")).toBe("light");
  });

  it("starts from the stored choice", () => {
    localStorage.setItem("foundry.theme", "light");
    applyTheme(storedTheme());
    render(<ThemeButton />);
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(screen.getByRole("button", { name: "Switch to dark theme" })).toBeTruthy();
  });

  it("still switches when the browser blocks storage", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(storedTheme()).toBe("dark");
    render(<ThemeButton />);
    fireEvent.click(screen.getByRole("button", { name: "Switch to light theme" }));
    expect(document.documentElement.dataset.theme).toBe("light");
  });
});

describe("the shared theme state", () => {
  beforeEach(() => setTheme("dark"));

  it("shows a change made in one place in the other at once", () => {
    function Both() {
      return (
        <>
          <ThemeButton />
          <SettingsAppearance {...pageProps()} />
        </>
      );
    }
    render(<Both />);
    const dark = () => screen.getByRole("radio", { name: "Dark" });
    const light = () => screen.getByRole("radio", { name: "Light" });
    expect(dark().getAttribute("aria-checked")).toBe("true");

    fireEvent.click(screen.getByRole("button", { name: "Switch to light theme" }));
    expect(light().getAttribute("aria-checked")).toBe("true");
    expect(document.documentElement.dataset.theme).toBe("light");

    fireEvent.click(dark());
    expect(screen.getByRole("button", { name: "Switch to light theme" })).toBeDefined();
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(localStorage.getItem("foundry.theme")).toBe("dark");
  });

  it("setTheme applies, keeps and tells every user of useTheme", () => {
    function Shows() {
      return <output data-testid="theme">{useTheme()}</output>;
    }
    render(<Shows />);
    expect(screen.getByTestId("theme").textContent).toBe("dark");
    act(() => setTheme("light"));
    expect(screen.getByTestId("theme").textContent).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(storedTheme()).toBe("light");
  });

  it("shows the pick of this page when storage is full but still readable", () => {
    function Shows() {
      return <output data-testid="theme">{useTheme()}</output>;
    }
    localStorage.setItem("foundry.theme", "dark");
    render(<Shows />);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    act(() => setTheme("light"));
    expect(screen.getByTestId("theme").textContent).toBe("light");
    expect(document.documentElement.dataset.theme).toBe("light");
    act(() => setTheme("dark"));
    expect(screen.getByTestId("theme").textContent).toBe("dark");
  });

  it("keeps System on this page when storage is full and dark is stored, and follows the device", () => {
    function Shows() {
      return (
        <output data-testid="theme">
          {useThemeChoice()} {useTheme()}
        </output>
      );
    }
    localStorage.setItem("foundry.theme", "dark");
    const screenSetting = device(true);
    render(<Shows />);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    act(() => setTheme("system"));
    expect(localStorage.getItem("foundry.theme")).toBe("dark");
    expect(screen.getByTestId("theme").textContent).toBe("system light");
    expect(document.documentElement.dataset.theme).toBe("light");

    screenSetting.turn(false);
    expect(screen.getByTestId("theme").textContent).toBe("system dark");
    expect(document.documentElement.dataset.theme).toBe("dark");
  });
});

describe("following the device", () => {
  function Shows() {
    renders.count += 1;
    return <output data-testid="theme">{useTheme()}</output>;
  }
  const renders = { count: 0 };
  beforeEach(() => {
    renders.count = 0;
  });

  it("changes data-theme and every user of useTheme while the choice is System", () => {
    const screenSetting = device(false);
    setTheme("system");
    render(
      <>
        <Shows />
        <ThemeButton />
      </>,
    );
    expect(screen.getByTestId("theme").textContent).toBe("dark");
    expect(document.documentElement.dataset.theme).toBe("dark");

    screenSetting.turn(true);
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(screen.getByTestId("theme").textContent).toBe("light");
    expect(screen.getByRole("button", { name: "Switch to dark theme" })).toBeDefined();

    screenSetting.turn(false);
    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(screen.getByTestId("theme").textContent).toBe("dark");
  });

  it.each(["dark", "light"] as const)("does nothing while the choice is %s", (choice) => {
    const screenSetting = device(choice === "dark");
    setTheme(choice);
    render(<Shows />);
    const before = renders.count;

    screenSetting.turn(choice !== "dark");
    expect(document.documentElement.dataset.theme).toBe(choice);
    expect(screen.getByTestId("theme").textContent).toBe(choice);
    expect(renders.count).toBe(before);
  });
});
