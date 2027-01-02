import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import appCss from "./index.css?raw";
import { jumpKey } from "./JumpPalette";
import { SettingsAppearance } from "./SettingsAppearance";
import { setTheme } from "./theme";
import { pageProps } from "./test-utils";

afterEach(() => {
  cleanup();
  setTheme("system");
  localStorage.clear();
  delete document.documentElement.dataset.theme;
  Reflect.deleteProperty(document, "startViewTransition");
  document.documentElement.removeAttribute("style");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("SettingsAppearance theme help", () => {
  beforeEach(() => setTheme("dark"));

  it("is the section Theme, and says the jump palette switches it too", () => {
    render(<SettingsAppearance {...pageProps()} />);
    const section = screen.getByRole("region", { name: "Theme" });
    expect(within(section).getByText(`Also switchable from the jump palette (${jumpKey}).`)).toBeDefined();
    expect(within(section).getByRole("radiogroup", { name: "Theme" })).toBeDefined();
    expect(screen.queryByText(/Kept in this browser/)).toBeNull();
  });

  it.each(["dark", "light", "system"] as const)("never says the Flow board and the top bar stay dark, with the %s theme chosen", (theme) => {
    setTheme(theme);
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.queryByText(/stay dark/)).toBeNull();
  });

  it("moves the theme with the arrow keys and keeps one tab stop, as a radio group does", () => {
    render(<SettingsAppearance {...pageProps()} />);
    const dark = screen.getByRole("radio", { name: "Dark" });
    expect(dark.tabIndex).toBe(0);
    expect(screen.getByRole("radio", { name: "Light" }).tabIndex).toBe(-1);
    fireEvent.keyDown(dark, { key: "ArrowRight" });
    const light = screen.getByRole("radio", { name: "Light" });
    expect(light.getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(light);
    fireEvent.keyDown(light, { key: "ArrowLeft" });
    expect(screen.getByRole("radio", { name: "Dark" }).getAttribute("aria-checked")).toBe("true");
  });

  it("draws each choice as a preview of Foundry in that theme's own colours", () => {
    render(<SettingsAppearance {...pageProps()} />);
    for (const [name, look] of [
      ["Dark", "dark"],
      ["Light", "light"],
    ] as const) {
      const card = screen.getByRole("radio", { name });
      const preview = card.querySelector(`[data-look="${look}"]`);
      expect(preview, name).not.toBeNull();
      expect(preview?.getAttribute("aria-hidden")).toBe("true");
      expect(preview?.querySelector('[class*="bg-(--set-bg)"]'), name).not.toBeNull();
    }
  });

  it.each(["dark", "light"] as const)("gives the %s preview the settings colours that theme defines", (look) => {
    const start = appCss.indexOf(`[data-look="${look}"],\n${look === "dark" ? ":root" : ':root[data-theme="light"]'} {\n  --set-bg`);
    expect(start).toBeGreaterThan(-1);
    expect(appCss.slice(start, appCss.indexOf("}", start))).toMatch(/--set-accent:/);
  });

  it("opens the chosen theme from the card that was picked, and plays nothing for the theme in use", () => {
    const transition = vi.fn((swap: () => void) => swap());
    Object.assign(document, { startViewTransition: transition });
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query }));
    render(<SettingsAppearance {...pageProps()} />);
    const light = screen.getByRole("radio", { name: "Light" });
    vi.spyOn(light, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 400, y: 120, width: 300, height: 200 }));

    fireEvent.click(screen.getByRole("radio", { name: "Dark" }));
    expect(transition).not.toHaveBeenCalled();

    fireEvent.click(light);
    expect(transition).toHaveBeenCalledTimes(1);
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(document.documentElement.style.getPropertyValue("--reveal-x")).toBe("550px");
    expect(document.documentElement.style.getPropertyValue("--reveal-y")).toBe("220px");
    expect(screen.getByRole("radio", { name: "Light" }).getAttribute("aria-checked")).toBe("true");
  });

  it("switches at once, with no reveal, when the browser asks for reduced motion", () => {
    const transition = vi.fn((swap: () => void) => swap());
    Object.assign(document, { startViewTransition: transition });
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(prefers-reduced-motion: reduce)", media: query }));
    render(<SettingsAppearance {...pageProps()} />);
    fireEvent.click(screen.getByRole("radio", { name: "Light" }));
    expect(transition).not.toHaveBeenCalled();
    expect(document.documentElement.dataset.theme).toBe("light");
  });
});

describe("SettingsAppearance System choice", () => {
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

  const radios = () => screen.getAllByRole("radio");
  const checked = () => radios().filter((r) => r.getAttribute("aria-checked") === "true").map((r) => r.getAttribute("aria-label"));

  it("offers Dark, Light and System in that order, and checks the choice rather than the theme shown", () => {
    device(true);
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.getByRole("radiogroup", { name: "Theme" })).toBeDefined();
    expect(radios().map((r) => r.getAttribute("aria-label"))).toEqual(["Dark", "Light", "System"]);
    expect(checked()).toEqual(["System"]);
    expect(screen.getByRole("radio", { name: "System" }).tabIndex).toBe(0);
  });

  it("sets the three choices in one row at every width, and leaves the pictures out below 720px", () => {
    render(<SettingsAppearance {...pageProps()} />);
    const group = screen.getByRole("radiogroup", { name: "Theme" });
    expect(group.className.split(" ")).toEqual(expect.arrayContaining(["grid", "grid-cols-3"]));
    for (const radio of radios()) expect([...radio.querySelectorAll("[data-look]")].filter((picture) => picture.closest(".max-\\[720px\\]\\:hidden") === null)).toEqual([]);
  });

  it("draws the System card as half Light and half Dark, whichever theme is on and whatever the device asks for", () => {
    for (const light of [true, false]) {
      device(light);
      setTheme(light ? "dark" : "light");
      const { unmount } = render(<SettingsAppearance {...pageProps()} />);
      const halves = screen.getByRole("radio", { name: "System" }).querySelectorAll("[data-look]");
      expect([...halves].map((half) => half.getAttribute("data-look"))).toEqual(["light", "dark"]);
      unmount();
    }
  });

  it("picks System with the reveal, and picking it again does nothing", () => {
    device(true);
    setTheme("dark");
    const transition = vi.fn((swap: () => void) => swap());
    Object.assign(document, { startViewTransition: transition });
    render(<SettingsAppearance {...pageProps()} />);
    const system = screen.getByRole("radio", { name: "System" });
    vi.spyOn(system, "getBoundingClientRect").mockReturnValue(DOMRect.fromRect({ x: 600, y: 100, width: 200, height: 100 }));

    fireEvent.click(system);
    expect(transition).toHaveBeenCalledTimes(1);
    expect(document.documentElement.style.getPropertyValue("--reveal-x")).toBe("700px");
    expect(localStorage.getItem("foundry.theme")).toBe("system");
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(checked()).toEqual(["System"]);

    fireEvent.click(screen.getByRole("radio", { name: "System" }));
    expect(transition).toHaveBeenCalledTimes(1);
  });

  it("says which way the device is while System is checked, and follows it", () => {
    const screenSetting = device(false);
    setTheme("system");
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.getByText("Follows this device, which is dark now.")).toBeDefined();
    screenSetting.turn(true);
    expect(screen.getByText("Follows this device, which is light now.")).toBeDefined();
    expect(screen.queryByText("Follows this device, which is dark now.")).toBeNull();
  });

  it.each(["dark", "light"] as const)("shows no device line while %s is checked", (choice) => {
    device(true);
    setTheme(choice);
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.queryByText(/^Follows this device/)).toBeNull();
  });
});
