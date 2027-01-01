import { useRouterState } from "@tanstack/react-router";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { emptyState, type MachineView } from "./fleet";
import { AWAY_SINCE } from "./generated/limits";
import type { AwayKind, AwaySettings } from "./generated/wire";
import { browserZone } from "./scheduleApi";
import { SettingsAway } from "./SettingsAway";
import type { PageProps } from "./SettingsRow";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const TITLES = ["Session waiting for you", "Session stuck", "Session failed", "Run stuck", "Run needs info", "Scheduled session over its limit"];
const EVERY: AwayKind[] = ["session_waiting", "session_stuck", "session_failed", "run_stuck", "run_needs_info", "scheduled_over_limit"];
const SAVED: AwaySettings = { digest_at: "06:45", zone: "Asia/Tokyo", notify: ["session_failed", "run_stuck"] };

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const time = () => screen.getByLabelText("Send at", { selector: "input" }) as HTMLInputElement;
const zone = () => screen.getByLabelText("Zone", { selector: "input" }) as HTMLInputElement;
const kind = (title: string) => screen.getByRole("checkbox", { name: title }) as HTMLInputElement;
const checked = () => (screen.getAllByRole("checkbox") as HTMLInputElement[]).filter((box) => box.checked).map((box) => box.labels![0].textContent);
const track = (box: HTMLElement) => box.parentElement!.querySelector<HTMLElement>("[data-switch-track]")!;
const onPhone = () => vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, media: query }));
const row = (el: HTMLElement) => el.closest("[data-row]") as HTMLElement;
const change = (label: string) => within(bar()!).getByRole("listitem", { name: label }).textContent;
const save = () => act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
const posted = (calls: { method: string; body: unknown }[]) => calls.filter((c) => c.method === "POST");
const machine = (id: string, over: Partial<MachineView> = {}): MachineView => ({ id, name: id, listed: true, status: "online", sample: { update_refused: null, version: null, update_ready: null }, workspaces: [], ...over });

async function show(away: AwaySettings | undefined, { holds = () => undefined, answers = [], ...over }: Partial<PageProps> & { holds?: (machine: string) => boolean | undefined; answers?: Response[] } = {}) {
  const { calls } = fakeDaemon({}, ...answers);
  const state = { ...emptyState, synced: true, settings: settings(away ? { away } : {}) };
  await renderApp(<SettingsAway {...pageProps({ state, ...over })} holds={holds} />);
  await screen.findByRole("heading", { name: "When nobody is watching" });
  return calls;
}

describe("away", () => {
  describe("the section", () => {
    it("shows 07:30 in the browser's zone and all six kinds checked while it was never saved, with no bar", async () => {
      await show(undefined);
      expect(screen.getByText("These choices apply to every machine and browser.")).toBeDefined();
      expect(screen.getByRole("link", { name: "This browser →" }).getAttribute("href")).toBe("/settings/browser");
      expect(time().type).toBe("time");
      expect(time().className).not.toContain("color-scheme");
      expect(time().value).toBe("07:30");
      expect(zone().value).toBe(browserZone());
      expect(checked()).toEqual(TITLES);
      expect(bar()).toBeNull();
    });

    it("shows the saved time, zone and kinds", async () => {
      await show(SAVED);
      expect(time().value).toBe("06:45");
      expect(zone().value).toBe("Asia/Tokyo");
      expect(checked()).toEqual(["Session failed", "Run stuck"]);
    });

    it("keeps every box unchecked when the saved value sends no kind", async () => {
      await show({ ...SAVED, notify: [] });
      expect(checked()).toEqual([]);
    });

    it("says which sessions each kind covers, on the kind itself", async () => {
      await show(undefined);
      const covers = TITLES.map((title) => document.getElementById(kind(title).getAttribute("aria-describedby")!)?.textContent);
      expect(covers).toEqual(["Scheduled sessions", "Scheduled sessions", "Scheduled sessions", "All projects", "All projects", "All projects"]);
      expect(screen.getByText("Session notifications apply to scheduled sessions only.")).toBeDefined();
    });
  });

  it("names the boxes as one group", async () => {
    await show(undefined);
    expect(within(screen.getByRole("group", { name: "Send to the webhook" })).getAllByRole("checkbox")).toHaveLength(TITLES.length);
  });

  describe("saving", () => {
    it("puts each edit in the bar, posts the whole value and keeps the answer", async () => {
      const answer: AwaySettings = { digest_at: "08:15", zone: "Asia/Tokyo", notify: ["session_failed", "scheduled_over_limit"] };
      const calls = await show(SAVED, { answers: [json(200, { settings: answer })] });
      fireEvent.change(time(), { target: { value: "08:15" } });
      fireEvent.click(kind("Run stuck"));
      fireEvent.click(kind("Scheduled session over its limit"));
      expect(change("Morning digest at")).toContain("Morning digest at 06:45 → 08:15");
      expect(change("Run stuck")).toContain("Run stuck on → off");
      expect(change("Scheduled session over its limit")).toContain("Scheduled session over its limit off → on");
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0]).toMatchObject({ url: "/api/away/settings" });
      expect(posted(calls)[0].body).toEqual(answer);
      await waitFor(() => expect(bar()).toBeNull());
      expect(time().value).toBe("08:15");
      expect(checked()).toEqual(["Session failed", "Scheduled session over its limit"]);
    });

    it("posts the defaults it shows with the one edit when it was never saved", async () => {
      const calls = await show(undefined, { answers: [json(200, { settings: { digest_at: "07:30", zone: "Europe/London", notify: EVERY } })] });
      fireEvent.change(zone(), { target: { value: "Europe/London" } });
      expect(change("Zone")).toContain(`Zone ${browserZone()} → Europe/London`);
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ digest_at: "07:30", zone: "Europe/London", notify: EVERY });
    });

    it("discards an edit back to the saved value", async () => {
      await show(SAVED);
      fireEvent.click(kind("Run stuck"));
      fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" }));
      expect(bar()).toBeNull();
      expect(checked()).toEqual(["Session failed", "Run stuck"]);
    });

    it.each([
      ["digest_at", "the digest time is HH:MM, 00:00 to 23:59", () => time()],
      ["zone", 'zone "Mars" is not a time zone this build knows', () => zone()],
      ["notify", '"run_stuck" is not a kind the webhook can send', () => kind("Run stuck")],
    ])("shows a refusal naming %s on its row and keeps the edit in the bar", async (field, message, control) => {
      await show(SAVED, { answers: [json(422, { error: message, field })] });
      fireEvent.change(zone(), { target: { value: "Mars" } });
      await save();
      const said = await screen.findAllByText(message);
      expect(said.some((el) => row(control()).contains(el))).toBe(true);
      expect(said.some((el) => bar()!.contains(el))).toBe(true);
      expect(zone().value).toBe("Mars");
    });

    it.each([
      ["zone", () => fireEvent.change(zone(), { target: { value: "Europe/London" } }), () => zone()],
      ["notify", () => fireEvent.click(kind("Session stuck")), () => kind("Session stuck")],
    ])("drops the %s refusal from its row once that row is edited, and not before", async (field, edit, control) => {
      await show(SAVED, { answers: [json(422, { error: "refused", field })] });
      fireEvent.change(zone(), { target: { value: "Mars" } });
      await save();
      expect(row(control()).textContent).toContain("refused");
      fireEvent.change(time(), { target: { value: "08:15" } });
      expect(row(control()).textContent).toContain("refused");
      edit();
      expect(row(control()).textContent).not.toContain("refused");
    });
  });

  describe("unattended work", () => {
    describe("never saved", () => {
      const turnOn = () => screen.queryByRole("button", { name: "Turn on" }) as HTMLButtonElement | null;
      const off = "Nothing is sent to a webhook until you turn this on.";

      it("says nothing is sent yet, and Turn on posts what is shown", async () => {
        const shown: AwaySettings = { digest_at: "07:30", zone: browserZone(), notify: EVERY };
        const calls = await show(undefined, { answers: [json(200, { settings: shown })] });
        expect(screen.getByText(off)).toBeDefined();
        await act(async () => fireEvent.click(turnOn()!));
        expect(posted(calls)).toHaveLength(1);
        expect(posted(calls)[0]).toMatchObject({ url: "/api/away/settings", body: shown });
        expect(screen.queryByText(off)).toBeNull();
        expect(turnOn()).toBeNull();
        expect(bar()).toBeNull();
      });

      it("leaves Turn on out once the settings were saved, even with no kind chosen", async () => {
        await show({ ...SAVED, notify: [] });
        expect(screen.queryByText(off)).toBeNull();
        expect(turnOn()).toBeNull();
      });

      it("does not say so before the settings have been read", async () => {
        await show(undefined, { state: { ...emptyState, settings: settings({}) } });
        expect(screen.queryByText(off)).toBeNull();
        expect(turnOn()).toBeNull();
      });

      it("leaves the saving to the bar while there is an edit in it", async () => {
        await show(undefined);
        fireEvent.click(kind("Run stuck"));
        expect(screen.getByText(off)).toBeDefined();
        expect(turnOn()).toBeNull();
        fireEvent.click(kind("Run stuck"));
        expect(turnOn()).not.toBeNull();
      });

      it.each([
        ["on no row", {}],
        ["on the zone's row", { field: "zone" }],
      ])("shows why it was not turned on, %s, and can be tried again", async (_, field) => {
        await show(undefined, { answers: [json(422, { error: "not a time zone", ...field })] });
        await act(async () => fireEvent.click(turnOn()!));
        expect(screen.getAllByText("not a time zone")).toHaveLength(1);
        expect(row(zone()).textContent?.includes("not a time zone")).toBe("field" in field);
        expect(screen.getByText(off)).toBeDefined();
        expect(turnOn()!.disabled).toBe(false);
      });
    });
  });

  describe("changed elsewhere", () => {
    let incoming: (next: { seq: number; away: AwaySettings }) => void = () => {};
    function Harness() {
      const [held, set] = useState({ seq: 1, away: SAVED });
      useEffect(() => {
        incoming = set;
      }, []);
      const state = { ...emptyState, synced: true, settings: settings(held) };
      return <SettingsAway {...pageProps({ state })} holds={() => undefined} />;
    }

    it("marks an edit whose value moved and asks for a look, and lets an untouched kind follow", async () => {
      const { calls } = fakeDaemon({}, json(200, { settings: { ...SAVED, digest_at: "08:15", notify: [] } }));
      await renderApp(<Harness />);
      await screen.findByRole("heading", { name: "When nobody is watching" });
      fireEvent.change(time(), { target: { value: "08:15" } });
      act(() => incoming({ seq: 2, away: { ...SAVED, digest_at: "09:00", notify: [] } }));
      expect(checked()).toEqual([]);
      expect(row(time()).getAttribute("data-moved")).toBe("true");
      expect(row(time()).textContent).toContain("This changed elsewhere, to 09:00, since you edited it.");
      fireEvent.click(within(bar()!).getByRole("button", { name: "Look again" }));
      await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
      expect(posted(calls)).toEqual([]);
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(1));
      expect(posted(calls)[0].body).toEqual({ ...SAVED, digest_at: "08:15", notify: [] });
    });

    it("follows a newer fleet value after its own save, and the next edit posts on top of it", async () => {
      const elsewhere: AwaySettings = { digest_at: "09:00", zone: "Europe/London", notify: ["session_stuck"] };
      const mine: AwaySettings = { ...SAVED, digest_at: "08:15" };
      const { calls } = fakeDaemon({}, json(200, { settings: mine }), json(200, { settings: { ...elsewhere, notify: ["session_stuck", "run_stuck"] } }));
      await renderApp(<Harness />);
      await screen.findByRole("heading", { name: "When nobody is watching" });
      fireEvent.change(time(), { target: { value: "08:15" } });
      await save();
      await waitFor(() => expect(bar()).toBeNull());
      expect(time().value).toBe("08:15");

      act(() => incoming({ seq: 2, away: elsewhere }));
      expect(time().value).toBe("09:00");
      expect(zone().value).toBe("Europe/London");
      expect(checked()).toEqual(["Session stuck"]);
      expect(bar()).toBeNull();

      fireEvent.click(kind("Run stuck"));
      await save();
      await waitFor(() => expect(posted(calls)).toHaveLength(2));
      expect(posted(calls).map((c) => c.body)).toEqual([mine, { ...elsewhere, notify: ["session_stuck", "run_stuck"] }]);
    });
  });

  describe("leaving", () => {
    const path = () => screen.getByRole("status", { name: "Path" }).textContent;
    function Path() {
      return <output aria-label="Path">{useRouterState({ select: (s) => s.location.pathname })}</output>;
    }
    async function withWayOut() {
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      const state = { ...emptyState, synced: true, settings: settings({ away: SAVED }) };
      await renderApp(
        <>
          <Path />
          <SettingsAway {...pageProps({ state, machines: [machine("id-a", { name: "alder", rank: 1 })] })} holds={() => true} />
        </>,
      );
      await screen.findByRole("heading", { name: "When nobody is watching" });
      return confirm;
    }
    const leave = () => fireEvent.click(screen.getByRole("link", { name: "Manage alder" }));
    afterEach(() => vi.restoreAllMocks());

    it("asks before leaving with an unsaved edit, and Cancel stays with the edit", async () => {
      const confirm = await withWayOut();
      const here = path();
      fireEvent.change(time(), { target: { value: "08:15" } });
      leave();
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      expect(path()).toBe(here);
      expect(time().value).toBe("08:15");
    });

    it("asks before leaving by This browser with an unsaved edit, and goes once the edit is let go", async () => {
      const confirm = await withWayOut();
      const here = path();
      fireEvent.change(time(), { target: { value: "08:15" } });
      const back = () => fireEvent.click(screen.getByRole("link", { name: "This browser →" }));
      back();
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      expect(path()).toBe(here);
      expect(time().value).toBe("08:15");
      confirm.mockReturnValue(true);
      back();
      await waitFor(() => expect(path()).toBe("/settings/browser"));
    });

    it("leaves without asking when nothing was edited", async () => {
      const confirm = await withWayOut();
      leave();
      await waitFor(() => expect(path()).toBe("/settings/machines/id-a"));
      expect(confirm).not.toHaveBeenCalled();
    });
  });

  describe("the machines", () => {
    const held: Record<string, boolean | undefined> = { "id-a": true, "id-b": true, "id-c": false, "id-d": undefined, "id-e": false, "id-f": true };
    const named = (id: string, name: string, over: Partial<MachineView> = {}) => machine(id, { name, ...over });
    const five = [named("id-b", "birch", { rank: 2 }), named("id-f", "fir"), named("id-e", "elm", { rank: 5 }), named("id-a", "alder", { rank: 3, acting: true }), named("id-d", "dogwood", { rank: 4 }), named("id-c", "cedar", { rank: 1 })];
    const list = () => screen.getByRole("list", { name: "Webhook on each machine" });
    const lines = () => within(list()).getAllByRole("listitem").filter((line) => within(line).queryByRole("link") !== null);
    const others = () => screen.getByRole("button", { name: /^Machines/ });

    it("shows the coordinator, then a machine with no webhook, and counts the rest", async () => {
      await show(undefined, { machines: five, holds: (id) => held[id] });
      expect(lines().map((line) => [within(line).getByText(/^(Set|Not set|Unknown)$/).textContent, within(line).getByRole("link").getAttribute("aria-label"), within(line).getByRole("link").getAttribute("href")])).toEqual([
        ["Set", "Manage alder", "/settings/machines/id-a"],
        ["Not set", "Set webhook on cedar", "/settings/machines/id-c"],
      ]);
      expect(within(list()).getByText("1 without a webhook · 1 unknown · 1 set")).toBeDefined();
      expect(others().getAttribute("aria-expanded")).toBe("false");
    });

    it("opens every other ranked machine on Other machines, those with no webhook first, and closes them again", async () => {
      await show(undefined, { machines: five, holds: (id) => held[id] });
      fireEvent.click(others());
      expect(others().getAttribute("aria-expanded")).toBe("true");
      expect(lines().map((line) => within(line).getByRole("link").getAttribute("aria-label"))).toEqual(["Manage alder", "Set webhook on cedar", "Set webhook on elm", "Manage dogwood", "Manage birch"]);
      expect(list().textContent).not.toContain("fir");
      fireEvent.click(others());
      expect(lines()).toHaveLength(2);
    });

    it("has no Other machines while every machine is already on the list", async () => {
      await show(undefined, { machines: five.filter((m) => ["id-a", "id-c"].includes(m.id)), holds: (id) => held[id] });
      expect(lines()).toHaveLength(2);
      expect(screen.queryByText("Other machines")).toBeNull();
    });

    it("still opens the other machines while the settings are locked", async () => {
      await show(undefined, { machines: five, holds: (id) => held[id], state: { ...emptyState, synced: true, settings: settings({ away: SAVED }), protocol: AWAY_SINCE, protocols: { "id-a": AWAY_SINCE - 1 } }, here: "id-b" });
      expect(time().matches(":disabled")).toBe(true);
      expect(others().matches(":disabled")).toBe(false);
      fireEvent.click(others());
      expect(lines()).toHaveLength(5);
    });

    it("counts the rest on the button itself on a phone, and opens them from it", async () => {
      onPhone();
      await show(undefined, { machines: five, holds: (id) => held[id] });
      expect(others().textContent).toBe("Machines1 not set · 1 unknown · 1 set");
      expect(lines()).toHaveLength(2);
      fireEvent.click(others());
      expect(others().getAttribute("aria-expanded")).toBe("true");
      const links = lines().map((line) => within(line).getByRole("link"));
      expect(links.map((link) => [link.getAttribute("aria-label"), link.textContent, link.getAttribute("href")])).toEqual([
        ["Manage alder", "Set", "/settings/machines/id-a"],
        ["Set webhook on cedar", "Set webhook", "/settings/machines/id-c"],
        ["Set webhook on elm", "Set webhook", "/settings/machines/id-e"],
        ["Manage dogwood", "Unknown", "/settings/machines/id-d"],
        ["Manage birch", "Set", "/settings/machines/id-b"],
      ]);
    });

    it("says each machine's state outside its link on a phone, where the link's name leaves it out", async () => {
      onPhone();
      await show(undefined, { machines: five, holds: (id) => held[id] });
      fireEvent.click(others());
      const states = lines().map((line) => within(line).getAllByText(/^(Set|Not set|Unknown)$/).filter((el) => el.closest("a") === null).map((el) => el.textContent));
      expect(states).toEqual([["Set"], ["Not set"], ["Not set"], ["Unknown"], ["Set"]]);
    });
  });

  it("puts the digest, what is sent and where it goes in one card each", async () => {
    await show(undefined);
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Morning digest", "Send to the webhook", "Webhook destinations"]);
    expect(within(screen.getByRole("group", { name: "Morning digest" })).getByLabelText("Zone", { selector: "input" })).toBe(zone());
  });

  it("uses the phone's shorter words on a phone, with every box still named in full for a screen reader", async () => {
    onPhone();
    await show(undefined, { machines: [machine("id-a", { name: "alder", rank: 1 })], holds: () => true });
    expect(screen.getByText("These choices apply to all machines and browsers.")).toBeDefined();
    expect(screen.getByText("Session alerts apply to scheduled sessions only.")).toBeDefined();
    expect(screen.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual(["Morning digest", "Send to the webhook", "Destinations"]);
    expect(screen.getByText("Over the time limit")).toBeDefined();
    expect(screen.getAllByRole("checkbox")).toHaveLength(TITLES.length);
    for (const title of TITLES) expect(kind(title).checked).toBe(true);
    expect(screen.getByRole("link", { name: "Manage alder" })).toBeDefined();
  });

  describe("access", () => {
    const PEER = "machine-2";
    const reason = `A notification setting can be edited once the acting coordinator speaks protocol ${AWAY_SINCE}`;
    const behind = (speaks: number, saved = true) =>
      show(undefined, {
        state: { ...emptyState, synced: true, settings: settings(saved ? { away: SAVED } : {}), protocol: AWAY_SINCE, protocols: { [PEER]: speaks } },
        machines: [machine("machine-1", { rank: 1 }), machine(PEER, { rank: 2, acting: true })],
        here: "machine-1",
      });

    it("locks every control, says why once and takes no edit when the acting coordinator is too old", async () => {
      const calls = await behind(AWAY_SINCE - 1);
      expect(screen.getAllByText(reason)).toHaveLength(1);
      for (const control of [time(), zone(), ...TITLES.map(kind)]) expect(control.matches(":disabled")).toBe(true);
      for (const box of TITLES.map(kind)) expect(track(box).className).toContain("opacity-40");
      fireEvent.change(time(), { target: { value: "08:15" } });
      expect(bar()).toBeNull();
      expect(posted(calls)).toEqual([]);
      expect(screen.getAllByRole("link")).toHaveLength(3);
    });

    describe("unattended work", () => {
      it("locks Turn on with them while the settings were never saved", async () => {
        const calls = await behind(AWAY_SINCE - 1, false);
        const button = screen.getByRole("button", { name: "Turn on" });
        expect(button.matches(":disabled")).toBe(true);
        fireEvent.click(button);
        expect(posted(calls)).toEqual([]);
      });
    });

    it("leaves the controls open when the acting coordinator speaks the settings' protocol", async () => {
      await behind(AWAY_SINCE);
      expect(screen.queryByText(reason)).toBeNull();
      for (const control of [time(), zone(), ...TITLES.map(kind)]) expect(control.matches(":disabled")).toBe(false);
      for (const box of TITLES.map(kind)) expect(track(box).className).not.toContain("opacity-40");
    });

    describe("a coordinator change before Save", () => {
      const TOO_OLD = AWAY_SINCE - 1;
      const mine: AwaySettings = { ...SAVED, digest_at: "08:15" };
      const saveButton = () => within(bar()!).getByRole("button", { name: "Save 1 change" }) as HTMLButtonElement;

      async function acting(...answers: (Response | Promise<Response>)[]) {
        const { calls } = fakeDaemon({}, ...answers);
        let set: (next: { speaks: number; away: AwaySettings }) => void = () => {};
        function Page() {
          const [now, setNow] = useState({ speaks: AWAY_SINCE, away: SAVED });
          useEffect(() => {
            set = setNow;
          }, []);
          const [seq] = useState(1);
          const state = { ...emptyState, synced: true, settings: { ...settings({ away: now.away }), seq }, protocol: AWAY_SINCE, protocols: { [PEER]: now.speaks } };
          return <SettingsAway {...pageProps({ state, machines: [machine("machine-1", { rank: 1 }), machine(PEER, { rank: 2, acting: true })], here: "machine-1" })} holds={() => undefined} />;
        }
        await renderApp(<Page />);
        await screen.findByRole("heading", { name: "When nobody is watching" });
        return { calls, speaks: (speaks: number, away = SAVED) => act(async () => set({ speaks, away })) };
      }

      it("keeps the edit but cannot save it while the coordinator is too old, and saves it once when support is back", async () => {
        const { calls, speaks } = await acting(json(200, { settings: mine }));
        const input = time();
        fireEvent.change(input, { target: { value: "08:15" } });
        await speaks(TOO_OLD);
        expect(time()).toBe(input);
        expect(input.value).toBe("08:15");
        for (const control of [time(), zone(), ...TITLES.map(kind)]) expect(control.matches(":disabled")).toBe(true);
        expect(change("Morning digest at")).toContain("06:45 → 08:15");
        expect(within(bar()!).getByText(reason)).toBeDefined();
        expect(saveButton().disabled).toBe(true);
        await save();
        expect(posted(calls)).toEqual([]);

        await speaks(AWAY_SINCE);
        expect(screen.queryByText(reason)).toBeNull();
        expect(time().value).toBe("08:15");
        await save();
        await waitFor(() => expect(bar()).toBeNull());
        expect(posted(calls).map((c) => c.body)).toEqual([mine]);
        expect(time().value).toBe("08:15");
      });

      it("discards the edit while locked and sends nothing, then or later", async () => {
        const { calls, speaks } = await acting();
        fireEvent.change(time(), { target: { value: "08:15" } });
        await speaks(TOO_OLD);
        await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" })));
        expect(bar()).toBeNull();
        expect(time().value).toBe("06:45");
        expect(time().matches(":disabled")).toBe(true);
        await speaks(AWAY_SINCE);
        expect(bar()).toBeNull();
        expect(time().value).toBe("06:45");
        expect(posted(calls)).toEqual([]);
      });

      it("still asks before leaving while the edit is locked", async () => {
        const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
        const { speaks } = await acting();
        fireEvent.change(time(), { target: { value: "08:15" } });
        await speaks(TOO_OLD);
        fireEvent.click(screen.getByRole("link", { name: "Manage machine-1" }));
        await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
        expect(time().value).toBe("08:15");
        confirm.mockRestore();
      });

      it("settles a save that was in flight when the lock came, and keeps the edit made meanwhile", async () => {
        let answer: (response: Response) => void = () => {};
        const answered: AwaySettings = { ...SAVED, digest_at: "08:16" };
        const { calls, speaks } = await acting(new Promise<Response>((resolve) => (answer = resolve)), json(200, { settings: { ...answered, zone: "Europe/London" } }));
        fireEvent.change(time(), { target: { value: "08:15" } });
        await save();
        fireEvent.change(zone(), { target: { value: "Europe/London" } });
        await speaks(TOO_OLD);
        await act(async () => answer(json(200, { settings: answered })));
        expect(time().value).toBe("08:16");
        expect(zone().value).toBe("Europe/London");
        expect(within(bar()!).getAllByRole("listitem")).toHaveLength(1);
        expect(saveButton().disabled).toBe(true);

        await speaks(AWAY_SINCE);
        await save();
        await waitFor(() => expect(bar()).toBeNull());
        expect(posted(calls).map((c) => c.body)).toEqual([mine, { ...answered, zone: "Europe/London" }]);
      });

      it("measures an edit made again during a save from the value that save landed", async () => {
        let answer: (response: Response) => void = () => {};
        await acting(new Promise<Response>((resolve) => (answer = resolve)));
        fireEvent.change(time(), { target: { value: "08:15" } });
        await save();
        fireEvent.change(time(), { target: { value: "09:00" } });
        await act(async () => answer(json(200, { settings: { ...SAVED, digest_at: "08:16" } })));
        expect(change("Morning digest at")).toContain("08:16 → 09:00");
        expect(saveButton().disabled).toBe(false);
      });

      it("drops an edit put back during a save that is then refused, so a later change elsewhere shows", async () => {
        let answer: (response: Response) => void = () => {};
        const { speaks } = await acting(new Promise<Response>((resolve) => (answer = resolve)));
        fireEvent.change(time(), { target: { value: "08:15" } });
        await save();
        fireEvent.change(time(), { target: { value: "06:45" } });
        await act(async () => answer(json(422, { error: "not a time", field: "digest_at" })));
        await speaks(AWAY_SINCE, { ...SAVED, digest_at: "09:00" });
        expect(time().value).toBe("09:00");
        expect(bar()).toBeNull();
      });

      it("clears a refusal from its field when the same edit is saved again", async () => {
        await acting(json(422, { error: "not a time", field: "digest_at" }), json(200, { settings: mine }));
        fireEvent.change(time(), { target: { value: "08:15" } });
        await save();
        expect(row(time()).textContent).toContain("not a time");
        await save();
        await waitFor(() => expect(bar()).toBeNull());
        expect(row(time()).textContent).not.toContain("not a time");
      });

      it("keeps a refusal beside its field while locked, and Discard clears it", async () => {
        const { calls, speaks } = await acting(json(422, { error: "not a time", field: "digest_at" }));
        fireEvent.change(time(), { target: { value: "08:15" } });
        await save();
        expect(row(time()).textContent).toContain("not a time");
        await speaks(TOO_OLD);
        expect(row(time()).textContent).toContain("not a time");
        expect(within(bar()!).getByRole("alert").textContent).toContain("not a time");
        await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: "Discard" })));
        expect(row(time()).textContent).not.toContain("not a time");
        expect(posted(calls)).toHaveLength(1);
      });
    });
  });
});
