import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useCommands } from "./commands";
import { jumpKey } from "./JumpPalette";
import { SettingsAppearance } from "./SettingsAppearance";
import { setTheme } from "./theme";
import { pageProps, renderApp } from "./test-utils";

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete document.documentElement.dataset.theme;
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

  it("moves the theme with the arrow keys and keeps one tab stop, as a radio group does", async () => {
    render(<SettingsAppearance {...pageProps()} />);
    const dark = screen.getByRole("radio", { name: "Dark" });
    act(() => dark.focus());
    expect(dark.tabIndex).toBe(0);
    expect(screen.getByRole("radio", { name: "Light" }).tabIndex).toBe(-1);
    fireEvent.keyDown(dark, { key: "ArrowRight" });
    const light = screen.getByRole("radio", { name: "Light" });
    await waitFor(() => expect(light.getAttribute("aria-checked")).toBe("true"));
    expect(document.activeElement).toBe(light);
    expect(light.tabIndex).toBe(0);
    expect(dark.tabIndex).toBe(-1);
    fireEvent.keyDown(light, { key: "ArrowLeft" });
    await waitFor(() => expect(screen.getByRole("radio", { name: "Dark" }).getAttribute("aria-checked")).toBe("true"));
  });

  it("follows the theme in use", () => {
    setTheme("light");
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.getByText(`Kept in this browser. Switch to dark theme in the jump palette (${jumpKey}) sets the same choice.`)).toBeDefined();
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
