import { fireEvent, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState } from "./fleet";
import { SettingsBrowser } from "./SettingsBrowser";
import { settings } from "./test-fixtures";
import { fakeDaemon, pageProps, renderApp } from "./test-utils";
import { setTheme } from "./theme";

afterEach(() => {
  setTheme("system");
  localStorage.clear();
  vi.unstubAllGlobals();
});

describe("SettingsBrowser", () => {
  const onKeys = vi.fn();
  async function show() {
    const { calls } = fakeDaemon({});
    await renderApp(<SettingsBrowser {...pageProps({ state: { ...emptyState, synced: true, settings: settings() }, onKeys })} />);
    return calls;
  }

  it("is the page This browser, with Notifications, Theme and Keyboard in that order", async () => {
    await show();
    const page = screen.getByRole("region", { name: "This browser" });
    expect(within(page).getByRole("heading", { level: 2 }).textContent).toBe("This browser");
    expect(within(page).getByText("Kept here only. Other browsers and other people keep their own.")).toBeDefined();
    expect(within(page).getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Notifications", "Theme", "Keyboard"]);
  });

  it("takes a theme the moment it is chosen, with nothing to save and nothing sent", async () => {
    const calls = await show();
    fireEvent.click(screen.getByRole("radio", { name: "Light" }));
    expect(localStorage.getItem("foundry.theme")).toBe("light");
    expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
    expect(calls.filter((c) => c.method === "POST")).toEqual([]);
  });

  it("says what each key does in the page's words", async () => {
    await show();
    const keyboard = within(screen.getByRole("region", { name: "Keyboard" }));
    for (const words of ["Jump to anything, or give Claude a new task", "Next terminal that needs you", "Open a terminal beside this one", "Find in the open terminal", "Settings", "Close what's on top", "Every key, in a sheet"]) expect(keyboard.getByText(words)).toBeDefined();
  });

  it("passes on the sheet of every key to All shortcuts", async () => {
    await show();
    fireEvent.click(screen.getByRole("button", { name: "All shortcuts →" }));
    expect(onKeys).toHaveBeenCalledTimes(1);
  });
});
