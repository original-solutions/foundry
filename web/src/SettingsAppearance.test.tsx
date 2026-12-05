import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { jumpKey } from "./JumpPalette";
import { SettingsAppearance } from "./SettingsAppearance";
import { setTheme } from "./theme";
import { pageProps } from "./test-utils";

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete document.documentElement.dataset.theme;
});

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
});
