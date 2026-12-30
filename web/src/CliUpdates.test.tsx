import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, MachineHeld, UiMessage } from "./api";
import { CliUpdates, forgetCliUpdates, MachineCliUpdates, UNSEEN_FOR } from "./CliUpdates";
import { applyBatch, emptyState, fleet } from "./fleet";
import { ME, OTHER, sample, settings } from "./test-fixtures";
import { json } from "./test-utils";

type Entry = NonNullable<MachineHeld["cli_updates"]>[number];
type Held = Record<string, MachineHeld>;

const GONE = "machine-gone";

const two = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
});

const codex: Entry = { provider: "codex", installed: "0.179.0", latest: "0.180.0" };
const claude: Entry = { provider: "claude", installed: "2.1.0", latest: "2.2.0" };
const grok: Entry = { provider: "grok", installed: "0.4.0", latest: "0.5.0" };

const oldRecord = (): MachineHeld => JSON.parse('{"logins":[],"skill":true,"default":null,"gateway":null,"vims":null}') as MachineHeld;
const holding = (...cli_updates: Entry[]): MachineHeld => ({ ...oldRecord(), ...(cli_updates.length > 0 && { cli_updates }) });

const calls: { url: string; method?: string; body: unknown; answer: (r: Response) => void; drop: () => void }[] = [];

const machinesOf = (online: string[], records: AnyRecord[] = [sample(ME, 1), sample(OTHER, 1)]) => fleet(records, two, {}, online);

function show(held: Held, online = [ME, OTHER], records?: AnyRecord[]) {
  const page = (h: Held, on: string[]) => <CliUpdates machines={machinesOf(on, records)} held={h} />;
  const view = render(page(held, online));
  return { ...view, update: (next: Held, on = online) => view.rerender(page(next, on)) };
}

const section = () => screen.getByRole("region", { name: "Update agent CLIs" });
const rows = () => within(section()).queryAllByRole("listitem");
const row = (name: string) => within(section()).getByRole("listitem", { name });
const box = (name: string) => within(row(name)).queryByRole<HTMLInputElement>("checkbox");
const press = () => fireEvent.click(within(section()).getByRole("button", { name: "Update" }));
const sendButton = () => within(section()).queryByRole<HTMLButtonElement>("button", { name: "Update" });
const answer = (i: number, r: Response) => act(async () => calls[i].answer(r));
const started = () => new Response(null, { status: 202 });

beforeEach(() => {
  calls.length = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(
      (url: string, init?: RequestInit) =>
        new Promise<Response>((answer, reject) => {
          calls.push({ url, method: init?.method, body: JSON.parse(String(init?.body)), answer, drop: () => reject(new TypeError("dropped")) });
          init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
        }),
    ),
  );
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  forgetCliUpdates();
});

describe("CliUpdates", () => {
  describe("the rows", () => {
    it("has one ticked row per entry of each listed machine, with the machine, the CLI's name and both versions", () => {
      show({ [ME]: holding(claude, codex), [OTHER]: holding(grok) });
      expect(within(section()).getByText("Each CLI picked runs its own update command on its machine. Foundry does not restart, and running sessions keep going.")).toBeDefined();
      expect(rows().map((r) => r.getAttribute("aria-label"))).toEqual(["studio Claude Code", "studio Codex", "laptop Grok"]);
      expect(rows().map((r) => within(r).getByRole<HTMLInputElement>("checkbox").checked)).toEqual([true, true, true]);
      const text = row("studio Codex").textContent;
      expect(text).toContain("studio");
      expect(text).toContain("Codex");
      expect(text).toContain("0.179.0 → 0.180.0");
      expect(within(section()).queryByText(/Every agent CLI is up to date/)).toBeNull();
    });

    it("says every CLI is up to date, with no button, when no machine has an entry", () => {
      show({ [ME]: holding(), [OTHER]: holding() });
      expect(within(section()).getByText("Every agent CLI is up to date, as far as each machine has checked.")).toBeDefined();
      expect(within(section()).queryAllByRole("checkbox")).toEqual([]);
      expect(sendButton()).toBeNull();
    });

    it("shows no row for a record written before the field, nor for a machine with no record", () => {
      show({ [ME]: oldRecord() });
      expect(within(section()).queryAllByRole("checkbox")).toEqual([]);
      expect(within(section()).getByText("Every agent CLI is up to date, as far as each machine has checked.")).toBeDefined();
    });

    it("leaves out a removed machine, and a CLI this Foundry does not know", () => {
      show({ [GONE]: holding(codex), [ME]: holding({ ...grok, provider: "unknown" }) }, [ME, OTHER, GONE], [sample(ME, 1), sample(OTHER, 1), sample(GONE, 1)]);
      expect(machinesOf([ME], [sample(GONE, 1)]).map((m) => m.id)).toContain(GONE);
      expect(within(section()).queryAllByRole("checkbox")).toEqual([]);
    });

    it("shows an offline machine's row as Offline, neither ticked nor tickable nor sent", () => {
      show({ [ME]: holding(codex), [OTHER]: holding({ ...codex, failed: "exit 1" }) }, [ME]);
      expect(row("laptop Codex").textContent).toContain("Offline");
      expect(row("laptop Codex").textContent).not.toContain("exit 1");
      expect(box("laptop Codex")?.checked).toBe(false);
      expect(box("laptop Codex")?.disabled).toBe(true);
      press();
      expect(calls.map((c) => c.url)).toEqual([`/api/machines/${ME}/cli-update`]);
    });

    it("has nothing to press when every row is offline or unticked", () => {
      const view = show({ [OTHER]: holding(codex) }, [ME]);
      expect(sendButton()?.disabled).toBe(true);
      view.update({ [OTHER]: holding(codex) }, [ME, OTHER]);
      expect(sendButton()?.disabled).toBe(false);
      fireEvent.click(box("laptop Codex")!);
      expect(sendButton()?.disabled).toBe(true);
    });
  });

  describe("sending", () => {
    it("sends every ticked row at once, the machine serving the page included, and nothing for an unticked one", () => {
      show({ [ME]: holding(claude, codex), [OTHER]: holding(codex, grok) });
      fireEvent.click(box("studio Claude Code")!);
      press();
      expect(calls.map(({ url, method, body }) => ({ url, method, body }))).toEqual([
        { url: `/api/machines/${ME}/cli-update`, method: "POST", body: { provider: "codex" } },
        { url: `/api/machines/${OTHER}/cli-update`, method: "POST", body: { provider: "codex" } },
        { url: `/api/machines/${OTHER}/cli-update`, method: "POST", body: { provider: "grok" } },
      ]);
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(row("studio Claude Code").textContent).not.toContain("Sending…");
    });

    it("goes from an entry through the click, a 202 and a running record to Up to date", async () => {
      const view = show({ [ME]: holding(codex) });
      press();
      expect(row("studio Codex").textContent).toContain("Sending…");
      await answer(0, started());
      expect(row("studio Codex").textContent).toContain("Updating…");
      expect(row("studio Codex").textContent).not.toContain("Sending…");
      view.update({ [ME]: holding({ ...codex, running: true }) });
      expect(row("studio Codex").textContent).toContain("Updating…");
      view.update({ [ME]: holding() });
      expect(row("studio Codex").textContent).toContain("Up to date");
      expect(row("studio Codex").textContent).not.toContain("Updating…");
      expect(box("studio Codex")).toBeNull();
      expect(sendButton()).toBeNull();
    });

    it("says Sent, outcome unknown after a 504 and after a dropped connection", async () => {
      show({ [ME]: holding(codex), [OTHER]: holding(codex) });
      press();
      await answer(0, json(504, { error: "no answer from studio" }));
      await act(async () => calls[1].drop());
      expect(row("studio Codex").textContent).toContain("Sent, outcome unknown");
      expect(row("laptop Codex").textContent).toContain("Sent, outcome unknown");
      expect([box("studio Codex")?.disabled, box("laptop Codex")?.disabled]).toEqual([false, false]);
      press();
      expect(calls).toHaveLength(4);
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(row("laptop Codex").textContent).toContain("Sending…");
    });

    it.each([
      ["Sent, outcome unknown", 504],
      ["Failed: already running", 409],
      ["Not sent: already running", 503],
    ])("does not say %s of a later version that was never sent", async (words, status) => {
      const view = show({ [ME]: holding(codex) });
      press();
      await answer(0, json(status, { error: "already running" }));
      expect(row("studio Codex").textContent).toContain(words);
      view.unmount();
      show({ [ME]: holding({ ...codex, installed: "0.180.0", latest: "0.181.0" }) });
      expect(row("studio Codex").textContent).toBe("studioCodex0.180.0 → 0.181.0");
      expect(sendButton()?.disabled).toBe(false);
    });

    it("takes a minute with no answer as a dropped connection", async () => {
      vi.useFakeTimers();
      show({ [ME]: holding(codex) });
      press();
      await act(() => vi.advanceTimersByTimeAsync(59_000));
      expect(row("studio Codex").textContent).toContain("Sending…");
      await act(() => vi.advanceTimersByTimeAsync(1_000));
      expect(row("studio Codex").textContent).toContain("Sent, outcome unknown");
    });

    it("says why after a 503 and after any other answer, and lets those rows go out again", async () => {
      show({ [ME]: holding(codex), [OTHER]: holding(codex) });
      press();
      await answer(0, json(503, { error: "studio is not connected" }));
      await answer(1, json(409, { error: "codex has no update to install" }));
      expect(row("studio Codex").textContent).toContain("Not sent: studio is not connected");
      expect(row("laptop Codex").textContent).toContain("Failed: codex has no update to install");
      expect(box("studio Codex")?.disabled).toBe(false);
      press();
      expect(calls).toHaveLength(4);
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(row("studio Codex").textContent).not.toContain("Not sent");
    });

    it.each([
      { change: "a newer version", entry: { ...codex, latest: "0.181.0" } },
      { change: "a step on the way", entry: { ...codex, installed: "0.179.5" } },
    ])("stops saying Updating… once the record shows $change, and can be sent again", async ({ entry }) => {
      const view = show({ [ME]: holding(codex) });
      press();
      await answer(0, started());
      view.update({ [ME]: holding(entry) });
      expect(row("studio Codex").textContent).not.toContain("Updating…");
      expect(sendButton()?.disabled).toBe(false);
    });

    it("keeps Up to date on a row whose machine then goes offline", async () => {
      const view = show({ [ME]: holding(codex) });
      press();
      await answer(0, started());
      view.update({ [ME]: holding() });
      view.update({ [ME]: holding() }, [OTHER]);
      expect(row("studio Codex").textContent).toContain("Up to date");
      expect(row("studio Codex").textContent).not.toContain("Offline");
    });

    it("drops the row of a machine removed after its call was sent", () => {
      const held = { [ME]: holding(codex) };
      const view = render(<CliUpdates machines={machinesOf([ME, OTHER])} held={held} />);
      press();
      const removed = machinesOf([ME, OTHER]).map((m) => (m.id === ME ? { ...m, listed: false } : m));
      view.rerender(<CliUpdates machines={removed} held={held} />);
      expect(within(section()).queryByRole("listitem", { name: "studio Codex" })).toBeNull();
    });

    it("cannot send a row that is going out, was just started, or is running", async () => {
      const view = show({ [ME]: holding(codex) });
      const locked = () => [box("studio Codex")?.disabled, sendButton()?.disabled];
      press();
      expect(locked()).toEqual([true, true]);
      await answer(0, started());
      expect(locked()).toEqual([true, true]);
      view.update({ [ME]: holding({ ...codex, running: true }) });
      expect(locked()).toEqual([true, true]);
      expect(calls).toHaveLength(1);
    });

    it("keeps Sending… when a newer version comes out before the call answers", () => {
      const view = show({ [ME]: holding(codex) });
      press();
      view.update({ [ME]: holding({ ...codex, latest: "0.181.0" }) });
      expect(row("studio Codex").textContent).toContain("0.179.0 → 0.181.0");
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(box("studio Codex")?.disabled).toBe(true);
    });

    it("sends only the rows that are not already updating", () => {
      show({ [ME]: holding({ ...claude, running: true }, codex) });
      expect(row("studio Claude Code").textContent).toContain("Updating…");
      press();
      expect(calls.map((c) => c.body)).toEqual([{ provider: "codex" }]);
    });
  });

  describe("a failed update", () => {
    const failed: Entry = { ...codex, failed: "npm exited 1" };

    it("shows the record's failure, ticked and ready to send again", () => {
      show({ [ME]: holding(failed) });
      expect(row("studio Codex").textContent).toContain("npm exited 1");
      expect(box("studio Codex")?.checked).toBe(true);
      expect(sendButton()?.disabled).toBe(false);
    });

    it("does not show an earlier failure as the result of the call just sent", async () => {
      show({ [ME]: holding(failed) });
      press();
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(row("studio Codex").textContent).not.toContain("npm exited 1");
      await answer(0, started());
      expect(row("studio Codex").textContent).toContain("Updating…");
      expect(row("studio Codex").textContent).not.toContain("npm exited 1");
    });

    it("keeps an earlier failure back after a call that never reached the machine", async () => {
      show({ [ME]: holding(failed) });
      press();
      await answer(0, json(503, { error: "studio is not connected" }));
      expect(row("studio Codex").textContent).toContain("Not sent: studio is not connected");
      expect(row("studio Codex").textContent).not.toContain("npm exited 1");
    });

    it("shows the same words again once the record ran and failed again, and can be sent again", async () => {
      const view = show({ [ME]: holding(failed) });
      press();
      await answer(0, started());
      view.update({ [ME]: holding({ ...codex, running: true }) });
      view.update({ [ME]: holding(failed) });
      expect(row("studio Codex").textContent).toContain("npm exited 1");
      expect(row("studio Codex").textContent).not.toContain("Updating…");
      press();
      expect(calls).toHaveLength(2);
    });

    it("shows the same words again when the only change seen was that it ran", async () => {
      const running: Entry = { ...failed, running: true };
      const view = show({ [ME]: holding(failed) });
      press();
      await answer(0, started());
      view.update({ [ME]: holding(running) });
      expect(row("studio Codex").textContent).toContain("Updating…");
      view.update({ [ME]: holding(failed) });
      expect(row("studio Codex").textContent).toContain("npm exited 1");
      expect(sendButton()?.disabled).toBe(false);
    });

    it("shows a failure that came before the answer, and keeps it when the 202 lands", async () => {
      const view = show({ [ME]: holding(codex) });
      press();
      view.update({ [ME]: holding(failed) });
      expect(row("studio Codex").textContent).toContain("npm exited 1");
      await answer(0, started());
      expect(row("studio Codex").textContent).toContain("npm exited 1");
    });

    it("does not let a late answer to an earlier call change a row sent again", async () => {
      const view = show({ [ME]: holding(codex) });
      press();
      view.update({ [ME]: holding(failed) });
      press();
      expect(calls).toHaveLength(2);
      await answer(0, json(500, { error: "too late" }));
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(row("studio Codex").textContent).not.toContain("too late");
    });
  });

  describe("a retry that fails in the same words as the try before", () => {
    const failed = () => holding({ ...codex, failed: "npm exited 1" });
    const snapshot = (held: Held): UiMessage => ({ type: "state", protocol: 1, records: [], settings: two, online: [ME, OTHER], held });
    const changed = (held: MachineHeld): UiMessage => ({ type: "held", protocol: 1, machine: ME, held });

    function connected() {
      let state = applyBatch(emptyState, [snapshot({ [ME]: failed() })]);
      const view = show(state.held);
      return (...messages: UiMessage[]) => {
        state = applyBatch(state, messages);
        view.update(state.held);
      };
    }

    const readsFailed = () => {
      expect(row("studio Codex").textContent).toContain("npm exited 1");
      expect(row("studio Codex").textContent).not.toContain("Updating…");
      expect(sendButton()?.disabled).toBe(false);
    };

    const readsUpdating = () => {
      expect(row("studio Codex").textContent).toContain("Updating…");
      expect(row("studio Codex").textContent).not.toContain("npm exited 1");
      expect(box("studio Codex")?.disabled).toBe(true);
    };

    it("shows the failure, ready to send again, when the page reconnects after missing the run", async () => {
      const receive = connected();
      press();
      await answer(0, started());
      readsUpdating();
      receive(snapshot({ [ME]: failed() }));
      readsFailed();
      press();
      expect(calls).toHaveLength(2);
      await answer(1, started());
      readsUpdating();
    });

    it("shows it when the run's start and end arrive together", async () => {
      const receive = connected();
      press();
      await answer(0, started());
      receive(changed(holding({ ...codex, running: true })), changed(failed()), changed({ ...failed(), skill: false }));
      readsFailed();
    });

    it("keeps the earlier failure back while something else in the machine's record changes", async () => {
      const receive = connected();
      press();
      await answer(0, started());
      receive(changed({ ...failed(), skill: false }));
      readsUpdating();
      receive(changed(holding({ ...codex, failed: "npm exited 1" }, { ...grok, running: true })), changed(holding({ ...codex, failed: "npm exited 1" }, grok)));
      readsUpdating();
      receive(changed(holding({ ...codex, running: true })));
      receive(changed(failed()));
      readsFailed();
    });

    const waits = (ms: number) => act(async () => void vi.advanceTimersByTime(ms));

    it("shows it when no message follows the 202, once a run would have been seen", async () => {
      vi.useFakeTimers();
      const receive = connected();
      press();
      await waits(UNSEEN_FOR);
      expect(row("studio Codex").textContent).toContain("Sending…");
      await answer(0, started());
      await waits(UNSEEN_FOR - 1);
      readsUpdating();
      await waits(1);
      readsFailed();
      receive(changed(holding({ ...codex, running: true })));
      readsUpdating();
      receive(changed(failed()));
      readsFailed();
    });

    it("does not let an earlier call's wait end a later one's", async () => {
      vi.useFakeTimers();
      const receive = connected();
      press();
      await answer(0, started());
      receive(snapshot({ [ME]: failed() }));
      await waits(UNSEEN_FOR - 1);
      press();
      await answer(1, started());
      await waits(UNSEEN_FOR - 1);
      readsUpdating();
      await waits(1);
      readsFailed();
    });

    it("keeps Not sent however long the page waits", async () => {
      vi.useFakeTimers();
      connected();
      press();
      await answer(0, json(503, { error: "studio is not connected" }));
      await waits(UNSEEN_FOR);
      expect(row("studio Codex").textContent).toContain("Not sent: studio is not connected");
      expect(row("studio Codex").textContent).not.toContain("npm exited 1");
    });

    it("keeps Updating… on a first try, whose every end changes the entry", async () => {
      vi.useFakeTimers();
      show({ [ME]: holding(codex) });
      press();
      await answer(0, started());
      await waits(UNSEEN_FOR);
      readsUpdating();
    });

    it("keeps Sending… across a reconnect until the call answers", async () => {
      const receive = connected();
      press();
      receive(snapshot({ [ME]: failed() }));
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(sendButton()?.disabled).toBe(true);
      await answer(0, started());
      readsFailed();
    });

    it("keeps Not sent across a reconnect", async () => {
      const receive = connected();
      press();
      await answer(0, json(503, { error: "studio is not connected" }));
      receive(snapshot({ [ME]: failed() }));
      expect(row("studio Codex").textContent).toContain("Not sent: studio is not connected");
      expect(row("studio Codex").textContent).not.toContain("npm exited 1");
    });
  });

  describe("leaving the page", () => {
    it("drops an Up to date row", async () => {
      const view = show({ [ME]: holding(codex) });
      press();
      await answer(0, started());
      view.update({ [ME]: holding() });
      expect(row("studio Codex").textContent).toContain("Up to date");
      view.unmount();
      show({ [ME]: holding() });
      expect(within(section()).queryByText("Up to date")).toBeNull();
      expect(within(section()).getByText("Every agent CLI is up to date, as far as each machine has checked.")).toBeDefined();
    });

    it("keeps a call that is still out, so the row cannot be sent twice", () => {
      const held = { [ME]: holding(codex) };
      const view = show(held);
      press();
      view.unmount();
      show(held);
      expect(row("studio Codex").textContent).toContain("Sending…");
      expect(sendButton()?.disabled).toBe(true);
    });

    it("shows a failure recorded while the page was away, in the same words as the one before the call", async () => {
      const before = { [ME]: holding({ ...codex, failed: "npm exited 1" }) };
      const view = show(before);
      press();
      await answer(0, started());
      view.unmount();
      const same = show(before);
      expect(row("studio Codex").textContent).toContain("Updating…");
      same.unmount();
      show({ [ME]: holding({ ...codex, failed: "npm exited 1" }) });
      expect(row("studio Codex").textContent).toContain("npm exited 1");
      expect(sendButton()?.disabled).toBe(false);
    });

    const pageOf = (id: string, held: Held) => render(<MachineCliUpdates machine={machinesOf([ME, OTHER]).find((m) => m.id === id)!} held={held} />);

    it("says Up to date once, on its own page, when the update went through while another machine's page was open", async () => {
      const mine = pageOf(ME, { [ME]: holding(codex), [OTHER]: holding(grok) });
      fireEvent.click(screen.getByRole("button", { name: "Update Codex" }));
      await answer(0, started());
      mine.unmount();
      const after = { [ME]: holding(), [OTHER]: holding(grok) };
      pageOf(OTHER, after).unmount();
      const back = pageOf(ME, after);
      expect(screen.getByRole("listitem", { name: "studio Codex" }).textContent).toContain("Up to date");
      back.unmount();
      pageOf(ME, after);
      expect(screen.queryByRole("listitem", { name: "studio Codex" })).toBeNull();
    });

    it("still shows that failure when another machine's page was open in between", async () => {
      const failed = () => holding({ ...codex, failed: "npm exited 1" });
      const before = { [ME]: failed(), [OTHER]: holding(grok) };
      const mine = pageOf(ME, before);
      fireEvent.click(screen.getByRole("button", { name: "Update Codex" }));
      await answer(0, started());
      mine.unmount();
      pageOf(OTHER, before).unmount();
      pageOf(ME, { ...before, [ME]: failed() });
      expect(screen.getByRole("listitem", { name: "studio Codex" }).textContent).toContain("npm exited 1");
    });
  });

  it("does not take a machine's missing record for a CLI that is up to date", async () => {
    const view = show({ [ME]: holding(codex) });
    press();
    await answer(0, started());
    view.update({});
    expect(within(section()).queryByText("Up to date")).toBeNull();
    view.update({ [ME]: holding(codex) });
    expect(row("studio Codex").textContent).toContain("Updating…");
  });
});

describe("MachineCliUpdates", () => {
  it("shows that machine's rows alone, each sent by its own Update button", () => {
    const held = { [ME]: holding(claude, codex), [OTHER]: holding(grok) };
    render(<MachineCliUpdates machine={machinesOf([ME, OTHER]).find((m) => m.id === ME)!} held={held} />);
    expect(screen.getAllByRole("listitem").map((r) => r.getAttribute("aria-label"))).toEqual(["studio Claude Code", "studio Codex"]);
    expect(screen.queryAllByRole("checkbox")).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Update Codex" }));
    expect(calls.map(({ url, body }) => ({ url, body }))).toEqual([{ url: `/api/machines/${ME}/cli-update`, body: { provider: "codex" } }]);
    expect(screen.getByRole("listitem", { name: "studio Codex" }).textContent).toContain("Sending…");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Update Codex" }).disabled).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Update Claude Code" }).disabled).toBe(false);
  });
});
