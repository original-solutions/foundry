import { screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { pulse } from "./alerts";
import { fleet, withFactory } from "./fleet";
import { needing } from "./needing";
import { SessionList } from "./SessionList";
import { factoryStatus, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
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
