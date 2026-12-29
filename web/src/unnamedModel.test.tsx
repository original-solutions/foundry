import { cleanup, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type AnyRecord, machineQuery } from "./api";
import { apply, emptyState, fleet, type MachineView, rows } from "./fleet";
import { JumpPalette } from "./JumpPalette";
import { SendBar } from "./LineNotes";
import { modelName } from "./modelName";
import type { Note } from "./notes";
import { TabStrip } from "./TabStrip";
import { ME, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

type Named = Parameters<typeof modelName>[0];

const by = (provider: string | undefined, record: AnyRecord, extra: Record<string, unknown> = {}) => ({ ...record, body: { ...record.body, ...(provider && { provider }), ...extra } }) as AnyRecord;

function seen(records: AnyRecord[]): MachineView[] {
  const shared = settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }], projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] });
  const state = apply(emptyState, { type: "state", protocol: 1, records, settings: shared, online: [ME] });
  return fleet(state.records, state.settings, {}, state.online);
}

const live = (...providers: (string | undefined)[]): AnyRecord[] => [
  workspace(ME, "w1", "fix login"),
  ...providers.flatMap((provider, i) => [terminal(ME, `t${i}`, "w1", "running", { version: i + 1 }), by(provider, session(ME, `s${i}`, "w1", `t${i}`, "idle", { model: "", version: i + 1 }))]),
];

const gone = (provider: string | undefined, extra: Record<string, unknown> = {}): AnyRecord[] => [
  workspace(ME, "w1", "fix login"),
  terminal(ME, "t0", "w1", "exited", { deleted: true }),
  by(provider, session(ME, "s0", "w1", "t0", "finished", { model: "", since: Date.now() - 60_000 }), extra),
];

async function palette(machines: MachineView[]) {
  const view = await renderApp(<JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} />);
  view.client.setQueryData(machineQuery.queryKey, ME);
  const dialog = await screen.findByRole("dialog", { name: "Jump to" });
  return { dialog, input: within(dialog).getByRole("combobox") };
}

const options = (dialog: HTMLElement) => within(within(dialog).getByRole("listbox")).getAllByRole("option").map((o) => o.textContent);

beforeEach(() => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 768px)", addEventListener: () => {}, removeEventListener: () => {} }));
  fakeDaemon({
    "POST /api/sessions/:id/trail": () => json(200, { steps: [] }),
    "/api/sessions/:id/trail": () => json(200, { steps: [] }),
    "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] }),
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the name of a session on its agent's own default model", () => {
  it.each([
    ["grok", "grok"],
    ["codex", "codex"],
    ["antigravity", "antigravity"],
    ["claude", "claude"],
    [undefined, "claude"],
    ["newcomer", "newcomer"],
  ])("is its provider: %s reads %s", (provider, shown) => {
    expect(modelName({ model: "", provider } as Named)).toBe(shown);
  });

  it("is its model or the version it ran when it has either, whatever its provider", () => {
    expect(modelName({ model: "grok-next", provider: "codex" })).toBe("grok-next");
    expect(modelName({ model: "", ran_model: "claude-opus-5-6", provider: "grok" })).toBe("opus 5.6");
    expect(modelName({ model: "", ran_model: "grok-4.6", provider: "grok" })).toBe("grok-4.6");
  });

  it("is numbered when two such sessions of one provider share a workspace, and not across providers", () => {
    const [w] = seen(live("grok", "codex", "grok", undefined))[0].workspaces;
    expect(rows(w).map((r) => r.name)).toEqual(["grok 1", "codex", "grok 2", "claude"]);
    expect(w.sessions.map((s) => s.model)).toEqual(["grok", "codex", "grok", "claude"]);
  });
});

describe("a Grok session with no model, from the fleet state to the screen", () => {
  it("is named on its palette row, its preview's heading, its untitled tab and the button that sends it line notes", async () => {
    const machines = seen(live("grok"));
    const [machine] = machines;
    const [w] = machine.workspaces;

    const { dialog, input } = await palette(machines);
    expect(options(dialog)[0]).toMatch(/^fix login \/ grok/);
    fireEvent.change(input, { target: { value: "grok" } });
    const peek = await within(dialog).findByRole("region", { name: "Preview of fix login / grok" });
    expect(within(peek).getByRole("heading", { name: "fix login / grok" })).toBeDefined();
    cleanup();

    await renderApp(withFleet(<TabStrip workspace={w} machine={machine} active="t0" changed={new Set()} />, { machines }));
    const tab = screen.getByRole("tab", { name: /^grok/ });
    expect(tab.getAttribute("title")).toBe("fix login / grok: Ready");
    cleanup();

    const note: Note = { id: 1, path: "a.ts", side: "new", line: 1, code: "x", body: "why" };
    await renderApp(<SendBar notes={[note]} sessions={w.sessions} onSent={() => {}} />);
    expect(screen.getByRole("button", { name: "Send 1 comment to grok" })).toBeDefined();
  });
});

describe("an ended session with no model", () => {
  it.each([
    ["grok", "grok"],
    [undefined, "claude"],
  ])("run by %s reads %s as its workspace's ended session", (provider, shown) => {
    expect(seen(gone(provider))[0].workspaces[0].ended).toMatchObject({ model: shown, state: "finished" });
  });

  it("is named by its provider on its palette row and in its preview", async () => {
    const { dialog, input } = await palette(seen(gone("grok", { conversation: "c0", name: "auth spike" })));
    fireEvent.change(input, { target: { value: "auth spike" } });
    expect(options(dialog)[0]).toMatch(/^auth spikefix login · grok/);
    const peek = await within(dialog).findByRole("region", { name: "Preview of auth spike" });
    expect(within(peek).getByText(/^A grok session\. You can resume it until .+\.$/)).toBeDefined();
  });
});
