import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCommands } from "./commands";
import appCss from "./index.css?raw";
import { jumpKey } from "./JumpPalette";
import { SettingsAppearance } from "./SettingsAppearance";
import { setTheme } from "./theme";
import { pageProps, renderApp } from "./test-utils";

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete document.documentElement.dataset.theme;
  Reflect.deleteProperty(document, "startViewTransition");
  document.documentElement.removeAttribute("style");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function ThemeCommandTitle() {
  const commands = useCommands({ screen: "settings", onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn() });
  return <output aria-label="theme command">{commands.find((c) => c.key === "theme")?.title}</output>;
}

describe("SettingsAppearance theme help", () => {
  beforeEach(() => setTheme("dark"));

  it("names the jump palette's command for the theme it would switch to", () => {
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.getByText(`Kept in this browser. Switch to light theme in the jump palette (${jumpKey}) sets the same choice.`)).toBeDefined();
    expect(screen.queryByText(/toggle beside the workspaces list/)).toBeNull();
  });

  it("says the Flow board and the top bar stay dark while the light theme is on, and not while dark is", () => {
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.queryByText("The Flow board and the top bar stay dark in the light theme.")).toBeNull();
    cleanup();
    setTheme("light");
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.getByText("The Flow board and the top bar stay dark in the light theme.")).toBeDefined();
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

  it("follows the theme in use", () => {
    setTheme("light");
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.getByText(`Kept in this browser. Switch to dark theme in the jump palette (${jumpKey}) sets the same choice.`)).toBeDefined();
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

  it.each(["dark", "light"] as const)("names the command the jump palette lists while the theme is %s", async (now) => {
    setTheme(now);
    await renderApp(
      <>
        <ThemeCommandTitle />
        <SettingsAppearance {...pageProps()} />
      </>,
    );
    const title = (await screen.findByLabelText("theme command")).textContent ?? "";
    expect(title).toMatch(/^Switch to \w+ theme$/);
    expect(screen.getByText(`Kept in this browser. ${title} in the jump palette (${jumpKey}) sets the same choice.`)).toBeDefined();
  });
});
