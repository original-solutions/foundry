import { useRouterState } from "@tanstack/react-router";
import { fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useCommands } from "./commands";
import type { Needing } from "./needing";
import { renderApp } from "./test-utils";
import { setTheme } from "./theme";

type Screen = Parameters<typeof useCommands>[0]["screen"];

/** Every command the palette offers on `screen`, as buttons that run it, with the path the router is on. */
function Palette({ screen: on }: { screen: Screen }) {
  const commands = useCommands({ screen: on, onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn(), onSessions: vi.fn() });
  const path = useRouterState({ select: (s) => s.location.pathname });
  return (
    <>
      <output aria-label="path">{path}</output>
      {commands.map((c) => (
        <button key={c.key} onClick={c.run}>
          {c.title}
          {c.hint ? ` (${c.hint})` : ""}
        </button>
      ))}
    </>
  );
}

afterEach(() => {
  localStorage.clear();
  delete document.documentElement.dataset.theme;
});

function Abouts({ next }: { next: Needing }) {
  const commands = useCommands({ screen: "board", next: { next, others: 0 }, onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn(), onSessions: vi.fn() });
  return <p>{commands.find((c) => c.key === "next")?.about}</p>;
}

describe("useCommands", () => {
  it("says a held-up factory run's whole reason in the next-that-needs-you command, not its cut label", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const next: Needing = { terminal: "t1", workspace: "fac/1027-2", name: "opus", glyph: "done", label: "Stuck · gate red: make check…", fullLabel: `Stuck · ${reason}` };
    await renderApp(<Abouts next={next} />);
    expect(await screen.findByText(`fac/1027-2 / opus: Stuck · ${reason}.`)).toBeDefined();
  });

  it("offers Sessions on every screen with the key that opens it, runs it, and no longer offers the sidebar", async () => {
    const run = vi.fn();
    function Offered({ on }: { on: Screen }) {
      const commands = useCommands({ screen: on, onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn(), onSessions: run });
      return (
        <>
          {commands.map((c) => (
            <button key={c.key} onClick={c.run}>
              {c.title}
              {c.keys ? ` | ${c.keys}` : ""}
              {c.title === "Sessions" ? ` | ${c.about}` : ""}
            </button>
          ))}
        </>
      );
    }
    for (const on of ["terminal", "board", "shipping", "timeline", "machines", "factory", "settings"] as const) {
      const { unmount } = await renderApp(<Offered on={on} />);
      const sessions = await screen.findByRole("button", { name: /^Sessions \| (⌘B|Ctrl B) \| / });
      expect(sessions.textContent).toMatch(/Every terminal in the fleet by state/);
      expect(screen.queryByRole("button", { name: /sidebar/i })).toBeNull();
      unmount();
    }
    const { unmount } = await renderApp(<Offered on="board" />);
    fireEvent.click(await screen.findByRole("button", { name: /^Sessions \|/ }));
    expect(run).toHaveBeenCalledOnce();
    unmount();
  });

  it("offers the open terminal's workspace's changes, so typing \"changes\" finds them", async () => {
    const open = vi.fn();
    function Changes() {
      const commands = useCommands({ screen: "terminal", onNext: vi.fn(), onCreate: vi.fn(), onKeys: vi.fn(), onSessions: vi.fn(), changes: { workspace: "fix login", open } });
      const found = commands.find((c) => c.key === "changes");
      return <button onClick={found?.run}>{found ? `${found.title} | ${found.group}` : "none"}</button>;
    }
    await renderApp(<Changes />);
    const button = await screen.findByRole("button", { name: "Changes in fix login | Do" });
    button.click();
    expect(open).toHaveBeenCalled();
  });

  it.each([
    ["Board", "/"],
    ["Shipping", "/shipping"],
    ["Timeline", "/timeline"],
    ["Machines", "/machines"],
    ["Factory", "/factory"],
    ["Settings", "/settings"],
  ])("goes to %s at %s", async (title, to) => {
    await renderApp(<Palette screen="terminal" />, "/terminals/x");
    fireEvent.click(await screen.findByRole("button", { name: title }));
    expect((await screen.findByLabelText("path")).textContent).toBe(to);
  });

  it("offers the views in the order of the top bar and the lens links, Shipping included", async () => {
    await renderApp(<Palette screen="terminal" />);
    const titles = (await screen.findAllByRole("button")).map((b) => b.textContent);
    expect(titles.slice(0, 6)).toEqual(["Board", "Shipping", "Timeline", "Machines", "Factory", "Settings"]);
  });

  it.each([
    ["board", "Board"],
    ["shipping", "Shipping"],
    ["timeline", "Timeline"],
    ["machines", "Machines"],
    ["factory", "Factory"],
    ["settings", "Settings"],
  ] as const)("says Here on %s alone when that is the screen", async (on, title) => {
    await renderApp(<Palette screen={on} />);
    const hinted = (await screen.findAllByRole("button")).filter((b) => b.textContent?.endsWith("(Here)")).map((b) => b.textContent);
    expect(hinted).toEqual([`${title} (Here)`]);
  });

  it("says Here nowhere on a terminal", async () => {
    await renderApp(<Palette screen="terminal" />);
    expect((await screen.findAllByRole("button")).filter((b) => b.textContent?.includes("(Here)"))).toEqual([]);
  });

  it("offers to switch to the light theme while dark, and flips it, then offers the dark one", async () => {
    setTheme("dark");
    await renderApp(<Palette screen="board" />);
    fireEvent.click(await screen.findByRole("button", { name: "Switch to light theme" }));
    expect(document.documentElement.dataset.theme).toBe("light");
    expect(localStorage.getItem("foundry.theme")).toBe("light");
    expect(screen.queryByRole("button", { name: "Switch to light theme" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Switch to dark theme" }));
    expect(document.documentElement.dataset.theme).toBe("dark");
  });
});
