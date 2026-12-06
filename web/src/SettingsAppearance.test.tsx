import { cleanup, render, screen } from "@testing-library/react";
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
  const commands = useCommands({ screen: "settings", onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn(), onSessions: vi.fn() });
  return <output aria-label="theme command">{commands.find((c) => c.key === "theme")?.title}</output>;
}

describe("SettingsAppearance theme help", () => {
  beforeEach(() => setTheme("dark"));

  it("names the jump palette's command for the theme it would switch to", () => {
    render(<SettingsAppearance {...pageProps()} />);
    expect(screen.getByText(`Kept in this browser. Switch to light theme in the jump palette (${jumpKey}) sets the same choice.`)).toBeDefined();
    expect(screen.queryByText(/toggle beside the workspaces list/)).toBeNull();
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
