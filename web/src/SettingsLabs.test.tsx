import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useLocation } from "@tanstack/react-router";
import { forgetExperiments } from "./experiments";
import { forgetColumn, inView } from "./flow/columnInView";
import { filledLinkButton, linkButton } from "./Modal";
import { SettingsLabs } from "./SettingsLabs";
import { pageProps, renderApp } from "./test-utils";

const Path = () => <output aria-label="path">{useLocation().pathname}</output>;

const show = (path = "/settings/labs") =>
  renderApp(
    <>
      <SettingsLabs {...pageProps()} />
      <Path />
    </>,
    path,
  );

const card = () => screen.getByRole("region", { name: "What this unlocks" });
const toggle = () => screen.getByRole<HTMLInputElement>("switch", { name: "What this unlocks" });
const open = () => within(card()).getByRole("link", { name: "Open Up next" });

beforeEach(() => {
  localStorage.clear();
  forgetExperiments();
  forgetColumn();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the Labs page", () => {
  it("says what Labs is, how many experiments are on, and whom a choice reaches", async () => {
    await show();
    const page = screen.getByRole("region", { name: "Labs" });
    expect(within(page).getByRole("heading", { level: 2 }).textContent).toBe("Labs");
    expect(within(page).getByText("Try new features in this browser. Every experiment starts off and can be turned off at any time.")).toBeDefined();
    expect(within(page).getByText("0 of 1 enabled")).toBeDefined();
    expect(within(page).getByText("Your choice applies only to this browser. Other people and machines keep their own settings.")).toBeDefined();
  });

  it("offers What this unlocks, off by default", async () => {
    await show();
    expect(within(card()).getByText("UP NEXT")).toBeDefined();
    expect(within(card()).getByText("See which waiting issues can start when a task finishes. This won’t change priorities or queue order.")).toBeDefined();
    expect(toggle().checked).toBe(false);
    expect(within(card()).getByText("Off")).toBeDefined();
    expect(within(card()).getByText("Off by default")).toBeDefined();
    expect(within(card()).getByText("Turn on to see the issue names below each blocker in Up next.")).toBeDefined();
  });

  it("turns on at once, in this browser and with no request", async () => {
    const fetched = vi.fn();
    vi.stubGlobal("fetch", fetched);
    await show();
    fireEvent.click(toggle());
    expect(localStorage.getItem("foundry.labs")).toBe('{"unlocks":true}');
    expect(toggle().checked).toBe(true);
    expect(screen.getByText("1 of 1 enabled")).toBeDefined();
    expect(within(card()).getByText("On")).toBeDefined();
    expect(within(card()).getByText("Preview enabled")).toBeDefined();
    expect(within(card()).getByText("Open Up next to see the issue names below each blocker.")).toBeDefined();
    expect(within(card()).queryByText("Off by default")).toBeNull();
    fireEvent.click(toggle());
    expect(screen.getByText("0 of 1 enabled")).toBeDefined();
    expect(fetched).not.toHaveBeenCalled();
  });

  it("still turns on when the browser refuses storage", async () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("refused", "SecurityError");
    });
    await show();
    fireEvent.click(toggle());
    expect(screen.getByText("1 of 1 enabled")).toBeDefined();
  });

  it("draws the sample hidden from screen readers, behind one sentence", async () => {
    await show();
    expect(within(card()).getByText("PREVIEW")).toBeDefined();
    const drawing = card().querySelector("[data-drawing]")!;
    expect(drawing.getAttribute("aria-hidden")).toBe("true");
    for (const text of ["#2411", "API reference access rules", "Up next", "After #2411", "When #2411 finishes", "#2424", "Publish the API reference", "#2427", "Test guest access"]) expect(drawing.textContent).toContain(text);
    expect(within(card()).getByText("Sample: when #2411 API reference access rules finishes, #2424 Publish the API reference and #2427 Test guest access are ready next.")).toBeDefined();
  });

  it("draws what is ready next in the Personal colour while off and in green while on, and Up next in the Personal colour always", async () => {
    await show();
    const lines = () => card().querySelector("[data-drawing-lines]")!.className;
    const upNext = () => within(card()).getByText("Up next").className;
    expect(lines()).toContain("text-(--set-personal)");
    expect(upNext()).toContain("text-(--set-personal)");
    fireEvent.click(toggle());
    expect(lines()).toContain("text-(--set-ok-text)");
    expect(lines()).not.toContain("--set-personal");
    expect(upNext()).toContain("text-(--set-personal)");
  });

  it("turns the switch and its words green while on", async () => {
    await show();
    const track = () => card().querySelector("[data-switch-track]")!.className;
    expect(track()).toContain("border-(--set-dim)");
    fireEvent.click(toggle());
    expect(track()).toContain("border-(--set-ok-text)");
    expect(within(card()).getByText("On").className).toContain("text-(--set-ok-text)");
    expect(within(card()).getByText("Preview enabled").className).toContain("text-(--set-ok-text)");
  });

  it("outlines Open Up next while off and fills it while on", async () => {
    await show();
    expect(open().className).toContain(linkButton);
    expect(open().className).not.toContain("bg-(--set-accent)");
    fireEvent.click(toggle());
    expect(open().className).toContain(filledLinkButton);
    expect(open().className).toContain("bg-(--set-accent)");
  });

  it("opens Flow at Up next, where a phone otherwise opens on another column", async () => {
    await show();
    expect(inView(["merge", "next"])).toBe("merge");
    fireEvent.click(open());
    await waitFor(() => expect(screen.getByLabelText("path").textContent).toBe("/"));
    expect(inView(["merge", "next"])).toBe("next");
    expect(inView(["merge", "next", "building"])).toBe("next");
  });

  it("lands on the switch from Jump to", async () => {
    await show("/settings/labs#unlocks");
    await waitFor(() => expect(document.activeElement).toBe(toggle()));
  });
});
