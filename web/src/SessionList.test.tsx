import { useRef, useState } from "react";
import { act, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { pulse } from "./alerts";
import { fleet, withFactory, type MachineView } from "./fleet";
import { needing } from "./needing";
import { SessionList, useSessionsList } from "./SessionList";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { renderApp } from "./test-utils";

describe("SessionList and the factory", () => {
  it("says what a held-up run is stuck on in place of its failed session's state, under needs you, with the whole reason on hover", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const machines = withFactory(
      fleet([sample(ME, 1), workspace(ME, "w2", "fac/1027-2"), terminal(ME, "t2", "w2"), session(ME, "s2", "w2", "t2", "failed")], settings()),
      factoryStatus("p1", {}, { "o__r__1027__2": { kind: "stuck", workspaces: ["w2"], reason } }),
    );
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    const needs = screen.getByRole("group", { name: "Needs you" });
    const row = within(needs).getByRole("link", { name: `fac/1027-2 / opus: Failed — Stuck · ${reason}` });
    const label = within(row).getByText("Stuck · gate red: make check…");
    expect(label.getAttribute("title")).toBe(`Failed — Stuck · ${reason}`);
    expect(within(row).queryByText("Ended")).toBeNull();
  });

  it("reads one number for what needs you: needing, the tab's pulse and the Needs you group, with a held-up run that has nothing to answer left out", async () => {
    const machines = withFactory(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fac/1-1"),
          terminal(ME, "t1", "w1"),
          session(ME, "s1", "w1", "t1", "waiting_for_you"),
          workspace(ME, "w2", "fac/2-1"),
          workspace(ME, "w3", "by hand"),
          terminal(ME, "t3", "w3"),
          session(ME, "s3", "w3", "t3", "waiting_for_you"),
        ],
        settings(),
      ),
      factoryStatus("p1", {}, { o__r__1__1: { kind: "stuck", workspaces: ["w1"] }, o__r__2__1: { kind: "needs_info", workspaces: ["w2"] } }),
    );
    expect(needing(machines)).toHaveLength(2);
    expect(pulse(machines).needYou).toBe(2);
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(within(screen.getByRole("group", { name: "Needs you" })).getAllByRole("link")).toHaveLength(2);
  });

  it("leaves a live building run's waiting terminal out of the Needs you group, as it is out of needing and the pulse", async () => {
    const machines = withFactory(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fac/1-1"),
          terminal(ME, "t1", "w1"),
          session(ME, "s1", "w1", "t1", "waiting_for_you"),
          workspace(ME, "w3", "by hand"),
          terminal(ME, "t3", "w3"),
          session(ME, "s3", "w3", "t3", "waiting_for_you"),
        ],
        settings(),
      ),
      factoryStatus("p1", { o__r__1__1: ["w1"] }),
    );
    expect(needing(machines)).toHaveLength(1);
    expect(pulse(machines).needYou).toBe(1);
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(within(screen.getByRole("group", { name: "Needs you" })).getAllByRole("link")).toHaveLength(1);
  });

  it("reads the same 2 with a third held-up run whose only terminal needs nothing", async () => {
    const machines = withFactory(
      fleet(
        [
          sample(ME, 1),
          workspace(ME, "w1", "fac/1-1"),
          terminal(ME, "t1", "w1"),
          session(ME, "s1", "w1", "t1", "waiting_for_you"),
          workspace(ME, "w2", "fac/2-1"),
          workspace(ME, "w3", "by hand"),
          terminal(ME, "t3", "w3"),
          session(ME, "s3", "w3", "t3", "waiting_for_you"),
          workspace(ME, "w4", "fac/4-1"),
          terminal(ME, "t4", "w4"),
          session(ME, "s4", "w4", "t4", "idle"),
        ],
        settings(),
      ),
      factoryStatus("p1", {}, { o__r__1__1: { kind: "stuck", workspaces: ["w1"] }, o__r__2__1: { kind: "needs_info", workspaces: ["w2"] }, o__r__4__1: { kind: "stuck", workspaces: ["w4"] } }),
    );
    expect(needing(machines)).toHaveLength(2);
    expect(pulse(machines).needYou).toBe(2);
    await renderApp(<SessionList machines={machines} docked focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(within(screen.getByRole("group", { name: "Needs you" })).getAllByRole("link")).toHaveLength(2);
  });
});

function machines() {
  const records = [
    sample(ME, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1", "running"),
    session(ME, "s1", "w1", "t1", "working", { model: "opus" }),
    terminal(ME, "t2", "w1", "running"),
    workspace(ME, "w2", "many"),
    ...Array.from({ length: 8 }, (_, i) => terminal(ME, `m${i}`, "w2", "running")),
    workspace(OTHER, "w3", "on the laptop"),
    terminal(OTHER, "t3", "w3", "running"),
    session(OTHER, "s3", "w3", "t3", "waiting_for_you", { model: "opus" }),
  ];
  return fleet(records, settings({ machines: [{ id: ME, name: "studio", address: "" }, { id: OTHER, name: "laptop", address: "" }] }));
}

/** The list as the app holds it: a Sessions button, a main pane, and the list while it is open. */
function Held({ machines, selected }: { machines: MachineView[]; selected?: string }) {
  const button = useRef<HTMLButtonElement>(null);
  const list = useSessionsList(selected, button);
  return (
    <>
      <button ref={button} type="button" aria-expanded={list.open} onClick={list.toggle}>
        Sessions
      </button>
      <main>pane</main>
      {list.open && <SessionList machines={machines} selected={selected} docked={list.docked} focus={list.asked} onDock={list.dock} onPick={list.pick} />}
    </>
  );
}

describe("SessionList", () => {
  afterEach(() => localStorage.clear());
  const button = () => screen.getByRole("button", { name: "Sessions" });
  const list = () => screen.queryByRole("region", { name: "Sessions" });
  const labels = (group: string) => within(within(list()!).getByRole("group", { name: group })).getAllByRole("link").map((l) => l.getAttribute("aria-label"));

  it("opens as one list grouped by state, most urgent first, each a link to its terminal", async () => {
    await renderApp(<Held machines={machines()} selected="t2" />);
    expect(list()).toBeNull();
    fireEvent.click(button());

    expect(button().getAttribute("aria-expanded")).toBe("true");
    expect(within(list()!).getAllByRole("group").map((g) => g.getAttribute("aria-label"))).toEqual(["Needs you", "Working", "Ready"]);
    expect(labels("Needs you")).toEqual(["on the laptop / opus: Needs you"]);
    expect(labels("Working")).toEqual(["fix login / opus: Working"]);
    expect(labels("Ready")).toHaveLength(9);
    const open = within(list()!).getByRole("link", { name: "fix login / shell: Open" });
    expect(open.getAttribute("href")).toBe("/terminals/t2");
    expect(open.getAttribute("aria-current")).toBe("true");
    // A row says which machine it is on when there is more than one.
    expect(within(list()!).getByRole("link", { name: "on the laptop / opus: Needs you" }).textContent).toMatch(/laptop/);
  });

  it("says which project each session is for, as the board's card does", async () => {
    await renderApp(<Held machines={machines()} />);
    fireEvent.click(button());

    const row = within(list()!).getByRole("link", { name: "fix login / opus: Working" });
    expect(row.textContent).toMatch(/demo·fix login/);
  });

  it("says a live factory run's stuck session is quiet, as the board does", async () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "stuck")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    await renderApp(<Held machines={run} />);
    fireEvent.click(button());

    expect(labels("Working")).toEqual(["fac 162 / opus: Quiet 10+ min"]);
  });

  it("names a factory run's row by its project and issue, leaving out the workspace name that repeats the issue", async () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac 162"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w1"] }));
    await renderApp(<Held machines={run} />);
    fireEvent.click(button());

    const row = within(list()!).getByRole("link", { name: "fac 162 / opus: Working" });
    expect(row.textContent).toMatch(/demo#162/);
    expect(row.textContent).not.toMatch(/fac 162/);
  });

  it("closes when a session is picked, on Escape with the focus back on its button, or from its button", async () => {
    await renderApp(<Held machines={machines()} />);

    fireEvent.click(button());
    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    expect(list()).toBeNull();

    fireEvent.click(button());
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(list()).toBeNull();
    expect(document.activeElement).toBe(button());

    fireEvent.click(button());
    fireEvent.click(button());
    expect(list()).toBeNull();
  });

  it("closes on a press in the main pane, and when another terminal opens", async () => {
    function Opening() {
      const [selected, open] = useState("t1");
      return (
        <>
          <button type="button" onClick={() => open("t2")}>
            Open another
          </button>
          <Held machines={machines()} selected={selected} />
        </>
      );
    }
    await renderApp(<Opening />);
    fireEvent.click(button());
    fireEvent.pointerDown(screen.getByRole("main"));
    expect(list()).toBeNull();

    fireEvent.click(button());
    expect(list()).not.toBeNull();
    // Another terminal opens, as from a row's menu: the list goes, and stays gone when the first comes back.
    fireEvent.click(screen.getByRole("button", { name: "Open another" }));
    expect(list()).toBeNull();
    expect(button().getAttribute("aria-expanded")).toBe("false");
  });

  it("docks, where a pick and Escape leave it open, and keeps it docked next time", async () => {
    const { unmount } = await renderApp(<Held machines={machines()} />);
    fireEvent.click(button());
    expect(within(list()!).queryByRole("button", { name: "Dock beside the rail" })).toBeNull();
    fireEvent.click(within(list()!).getByRole("button", { name: "Dock beside the page" }));
    expect(localStorage.getItem("foundry.sessions")).toBe("docked");

    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    fireEvent.keyDown(document.body, { key: "Escape" });
    fireEvent.pointerDown(screen.getByRole("main"));
    expect(list()).not.toBeNull();
    unmount();

    await renderApp(<Held machines={machines()} />);
    expect(list()).not.toBeNull();
    fireEvent.click(within(list()!).getByRole("button", { name: "Undock" }));
    expect(localStorage.getItem("foundry.sessions")).toBe("flyout");
    fireEvent.click(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    expect(list()).toBeNull();
  });

  it("leaves the focus where it is when a docked list shows by itself, and takes it when opened from its button", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    await renderApp(<Held machines={machines()} selected="t2" />);

    expect(list()).not.toBeNull();
    expect(document.activeElement).toBe(document.body);

    fireEvent.click(button());
    expect(list()).toBeNull();
    fireEvent.click(button());
    expect(document.activeElement).toBe(within(list()!).getByRole("link", { name: "fix login / shell: Open" }));
  });

  it("leaves the focus where the person put it when the fleet updates after the list opened", async () => {
    function Updating() {
      const [selected, setSelected] = useState("t2");
      return (
        <>
          <button type="button" onClick={() => setSelected("t1")}>
            Update
          </button>
          <SessionList machines={machines()} selected={selected} docked={false} focus onDock={vi.fn()} onPick={vi.fn()} />
        </>
      );
    }
    await renderApp(<Updating />);
    expect(document.activeElement).toBe(screen.getByRole("link", { name: "fix login / shell: Open" }));
    const update = screen.getByRole("button", { name: "Update" });
    act(() => update.focus());
    fireEvent.click(update);
    expect(document.activeElement).toBe(update);
  });

  it("is one Tab stop, on the open terminal's row or else the first, which moves with the focus", async () => {
    localStorage.setItem("foundry.sessions", "docked");
    const { unmount } = await renderApp(<Held machines={machines()} selected="t2" />);
    const stops = () => within(list()!).getAllByRole("link").filter((l) => l.tabIndex === 0).map((l) => l.getAttribute("aria-label"));

    expect(stops()).toEqual(["fix login / shell: Open"]);
    fireEvent.focus(within(list()!).getByRole("link", { name: "fix login / opus: Working" }));
    expect(stops()).toEqual(["fix login / opus: Working"]);
    unmount();

    await renderApp(<Held machines={machines()} />);
    expect(stops()).toEqual(["on the laptop / opus: Needs you"]);
  });

  it("walks the list with the arrows from the session that is open", async () => {
    await renderApp(<Held machines={machines()} selected="t2" />);
    fireEvent.click(button());

    const links = within(list()!).getAllByRole("link");
    expect(document.activeElement).toBe(links[2]);
    fireEvent.keyDown(links[2], { key: "ArrowUp" });
    expect(document.activeElement).toBe(links[1]);
    fireEvent.keyDown(links[1], { key: "End" });
    expect(document.activeElement).toBe(links.at(-1));
    fireEvent.keyDown(links.at(-1)!, { key: "Home" });
    expect(document.activeElement).toBe(links[0]);
  });

  it("has no Dock toggle when it is a page of its own, the phone's, and keeps the list as it is otherwise", async () => {
    await renderApp(<SessionList machines={machines()} page docked={false} focus={false} onDock={vi.fn()} onPick={vi.fn()} />);
    expect(list()).not.toBeNull();
    expect(screen.queryByRole("button", { name: /Dock|Undock/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /close/i })).toBeNull();
    expect(labels("Needs you")).toEqual(["on the laptop / opus: Needs you"]);
  });
});
