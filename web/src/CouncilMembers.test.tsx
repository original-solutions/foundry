import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FactoryOverview } from "./api";
import { emptyState, type FleetState, type MachineView } from "./fleet";
import { COUNCIL_MEMBERS_SINCE, EFFORTS } from "./generated/limits";
import type { CouncilMembers as Checked, CouncilQuestion } from "./generated/rest";
import type { AccountRecord, CouncilSeat, CouncilSettings } from "./generated/wire";
import { SettingsCouncil } from "./SettingsCouncil";
import { ME, settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Reply } from "./test-utils";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const READY = "Ready for questions";
const VOTES = "Council can already vote on questions.";
const THIS_ACCOUNT = "Only models available on this account are listed.";
const MACHINE_WIDE = "Models offered by the Grok accounts on this account's machines are listed.";
const overview: FactoryOverview = { settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 3, max_gates: 2, model: "opus", effort: "high" }, projects: [] };
const account = (provider: "claude" | "codex", identity: string, email: string, owner = ME): AccountRecord => ({ id: `${owner}-${identity}`, owner, provider, identity, email, directory: "/d", status: "ok", kind: "api_key" }) as unknown as AccountRecord;
const accounts = [account("claude", "c-work", "work@example.com"), account("codex", "x-work", "codex@example.com"), account("codex", "x-home", "home@example.com", "other")];
const held = {
  [ME]: { agents: [{ provider: "codex", models: [{ model: "gpt-5.4", efforts: ["medium", "high"] }] }] },
  other: { agents: [{ provider: "codex", models: [{ model: "gpt-6-mini", efforts: ["low"] }] }] },
} as unknown as FleetState["held"];

const claude: CouncilSeat = { account: "c-work" };
const codex: CouncilSeat = { account: "x-work", codex: { model: "gpt-5.4", effort: "high" } };

async function show(council: CouncilSettings, routes: Record<string, Reply> = {}, more: Partial<FleetState> = {}, machines: MachineView[] = []) {
  let stored = council;
  const daemon = fakeDaemon({
    "GET /api/factory": () => json(200, overview),
    "POST /api/council/settings": (init) => {
      stored = { ...stored, ...(JSON.parse(String(init.body)) as CouncilSettings) };
      return json(200, { settings: stored });
    },
    ...routes,
  });
  const first = { ...emptyState, synced: true, accounts, held, settings: settings({ council }), ...more };
  let hear: (state: FleetState) => void = () => undefined;
  const Page = () => {
    const [state, setState] = useState<FleetState>(first);
    hear = setState;
    return <SettingsCouncil {...pageProps({ state, machines })} />;
  };
  const view = await renderApp(<Page />);
  await screen.findByRole("heading", { name: "Council" });
  return { ...daemon, view, hearState: (now: Partial<FleetState>) => act(async () => hear({ ...first, ...now })), savedElsewhere: (next: CouncilSettings) => act(async () => hear({ ...first, settings: settings({ seq: 2, council: next }) })), posts: () => daemon.reads.filter((c) => c.method === "POST").map((c) => c.body) };
}

const roster = () => screen.getByRole("list", { name: "Voting members", hidden: true });
const members = () => within(roster()).queryAllByRole("listitem", { hidden: true });
const member = (n: number) => within(members()[n - 1]!);
const pick = (within_: ReturnType<typeof within>, label: string) => within_.getByLabelText(label) as HTMLSelectElement;
const shownIn = (select: HTMLSelectElement) => select.options[select.selectedIndex]?.textContent;
const choose = (select: HTMLElement, value: string) => act(async () => fireEvent.change(select, { target: { value } }));
const click = (el: HTMLElement) => act(async () => fireEvent.click(el));
const openAdd = async () => {
  await click(screen.getByRole("button", { name: "Add member" }));
  return within(screen.getByRole("dialog", { name: "Add member" }));
};
const example = () => screen.queryByText("Should the demo seed keep the original bill amounts?");

describe("the council's members", () => {
  it("lists each member with its agent and account, model and effort, above the review seats", async () => {
    await show({ members: [claude, codex] });
    expect(members()).toHaveLength(2);
    expect(shownIn(pick(member(1), "Agent & account"))).toBe("Claude · work@example.com");
    await waitFor(() => expect(member(1).getByLabelText("Model").textContent).toBe("Factory (opus)"));
    expect(shownIn(pick(member(1), "Effort"))).toBe("Factory (high)");
    expect(shownIn(pick(member(2), "Agent & account"))).toBe("Codex · codex@example.com");
    expect(pick(member(2), "Model").value).toBe("gpt-5.4");
    expect(pick(member(2), "Effort").value).toBe("high");
    expect(screen.getByText("2 voting members · 2 providers")).toBeDefined();
    expect(screen.getByText("Members vote independently on each question sent to Council. The decision goes back to whoever asked.")).toBeDefined();
    const seats = screen.getByRole("region", { name: "Review seats", description: /^Read-only sessions review each pull request/ });
    expect(roster().compareDocumentPosition(seats) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("starts empty", async () => {
    await show({});
    expect(members()).toHaveLength(0);
    expect(screen.getByText("No voting members yet.")).toBeDefined();
    expect(screen.getByText("0 voting members · 0 providers")).toBeDefined();
  });

  it("says the members are ready for questions, and offers no shadow review settings", async () => {
    await show({ members: [claude, codex] });
    expect(await screen.findByRole("heading", { name: READY })).toBeDefined();
    expect(screen.getByText(`Enable shadow reviews alongside Review Gate. ${VOTES}`)).toBeDefined();
    expect(screen.queryByText(/Members saved|Shadow review settings/)).toBeNull();
  });

  it("says what the daemon finds missing, in its words", async () => {
    const missing = "The council cannot answer questions: it needs two members on different models.";
    await show({ members: [claude] }, { "GET /api/council/members": () => json(200, { missing }) });
    expect(await screen.findByRole("heading", { name: missing })).toBeDefined();
    expect(screen.getByText("1 voting member · 1 provider")).toBeDefined();
    expect(screen.queryByText(new RegExp(`${READY}|${VOTES}`))).toBeNull();
  });

  it("says so when it cannot learn what is missing", async () => {
    await show({ members: [claude] }, { "GET /api/council/members": () => json(500, { error: "no" }) });
    expect(await screen.findByRole("heading", { name: "Foundry could not check the members." })).toBeDefined();
  });

  it("does not call the gate off while it is on", async () => {
    await show({ members: [claude, codex], gate: "advises" });
    expect(screen.getByText("Council Review Gate advises")).toBeDefined();
    expect(screen.queryByText("Council Review Gate is off")).toBeNull();
  });

  describe("when a project has a gate of its own", () => {
    const projects = [
      { id: "p1", name: "shop" },
      { id: "p2", name: "blog" },
      { id: "p3", name: "docs" },
    ] as unknown as FleetState["settings"]["projects"];
    const own = (council: CouncilSettings, gates: Record<string, string>) => {
      const project_factory = Object.fromEntries(Object.entries(gates).map(([id, council_gate]) => [id, { on: true, logins: ["bot"], paused: false, priority: "normal", council_gate }])) as FleetState["settings"]["project_factory"];
      return show(council, {}, { settings: settings({ council, projects, project_factory }) });
    };
    const gate = () => within(screen.getByRole("region", { name: "Council Review Gate" }));

    it("names each project that differs from the default", async () => {
      await own({ members: [claude, codex] }, { p1: "advises", p2: "decides", p3: "off" });
      expect(gate().getByText("Council Review Gate is off by default")).toBeDefined();
      expect(gate().getByText(/^On shop it advises\. On blog it decides\. Enable shadow reviews/)).toBeDefined();
      expect(gate().queryByText(/docs/)).toBeNull();
    });

    it("names a project that is off while the default advises", async () => {
      await own({ members: [claude, codex], gate: "advises" }, { p1: "advises", p2: "off" });
      expect(gate().getByText("Council Review Gate advises by default")).toBeDefined();
      expect(gate().getByText(/^On blog it is off\./)).toBeDefined();
      expect(gate().queryByText(/shop/)).toBeNull();
    });

    it("says so on a phone", async () => {
      vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 358 } as DOMRect);
      await own({ members: [claude, codex] }, { p1: "advises" });
      expect(gate().getByText("Off by default")).toBeDefined();
      expect(gate().getByText("On shop it advises.")).toBeDefined();
    });
  });

  it("adds a member from the dialog, sends only the members, and shows the saved notice in place of the example", async () => {
    const { posts } = await show({ members: [{}] });
    expect(example()).not.toBeNull();
    const dialog = await openAdd();
    expect(dialog.getByText("This member votes on every question sent to Council.")).toBeDefined();
    await choose(pick(dialog, "Agent & connected account"), "codex|x-work");
    expect(dialog.getByText("Model on Codex · codex@example.com")).toBeDefined();
    await choose(pick(dialog, "Model on Codex · codex@example.com"), "gpt-5.4");
    await choose(pick(dialog, "Effort"), "high");
    await click(dialog.getByRole("button", { name: "Add member" }));
    expect(posts()).toEqual([{ members: [{ account: "" }, { account: "x-work", codex: { model: "gpt-5.4", effort: "high" } }] }]);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(members()).toHaveLength(2);
    expect(screen.getByRole("status").textContent).toBe("Codex · codex@example.com will vote on the next question sent to Council.");
    expect(example()).toBeNull();
  });

  it("shows the example again once the page is opened again", async () => {
    const { view } = await show({ members: [claude, codex] });
    await choose(pick(member(1), "Effort"), "low");
    expect(example()).toBeNull();
    view.unmount();
    await show({ members: [claude, codex] });
    expect(example()).not.toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("lists only the models the chosen account's machines report", async () => {
    await show({});
    const dialog = await openAdd();
    await choose(pick(dialog, "Agent & connected account"), "codex|x-home");
    const models = [...pick(dialog, "Model on Codex · home@example.com").options].map((o) => o.textContent);
    expect(models).toEqual(["Choose a model", "gpt-6-mini"]);
  });

  it.each([
    ["codex|x-work", "Choose a Codex model and an effort for this member."],
    ["grok|", "Choose a Grok model and an effort for this member."],
  ])("refuses %s with no model or effort, and sends nothing", async (value, message) => {
    const { posts } = await show({});
    const dialog = await openAdd();
    await choose(pick(dialog, "Agent & connected account"), value);
    await click(dialog.getByRole("button", { name: "Add member" }));
    expect(dialog.getByRole("alert").textContent).toBe(message);
    expect(posts()).toEqual([]);
  });

  it("keeps the dialog open with the daemon's refusal", async () => {
    await show({}, { "POST /api/council/settings": () => json(422, { error: "No such account.", field: "members_0_account" }) });
    const dialog = await openAdd();
    await click(dialog.getByRole("button", { name: "Add member" }));
    expect(dialog.getByRole("alert").textContent).toBe("No such account.");
    expect(members()).toHaveLength(0);
  });

  it("saves an edited row, leaving the others as they were", async () => {
    const { posts } = await show({ members: [claude, { ...codex, agent: undefined }] });
    await choose(pick(member(2), "Effort"), "medium");
    expect(posts()).toEqual([{ members: [claude, { account: "x-work", codex: { model: "gpt-5.4", effort: "medium" } }] }]);
    expect(screen.getByRole("status").textContent).toBe("Codex · codex@example.com will vote on the next question sent to Council.");
  });

  it("clears the account when the agent changes, and waits for a model and an effort before it saves", async () => {
    const { posts } = await show({ members: [claude] });
    await choose(pick(member(1), "Agent & account"), "codex|");
    expect(member(1).getByText("Choose a Codex model and an effort for this member.")).toBeDefined();
    await choose(pick(member(1), "Model"), "gpt-5.4");
    expect(posts()).toEqual([]);
    await choose(pick(member(1), "Effort"), "high");
    expect(posts()).toEqual([{ members: [{ account: "", codex: { model: "gpt-5.4", effort: "high" } }] }]);
  });

  it("keeps the model and effort when only the account changes", async () => {
    const { posts } = await show({ members: [codex] });
    await choose(pick(member(1), "Agent & account"), "codex|");
    expect(posts()).toEqual([{ members: [{ account: "", codex: { model: "gpt-5.4", effort: "high" } }] }]);
  });

  it("asks for an effort again when the new model does not offer the one it had", async () => {
    const two = { [ME]: { agents: [{ provider: "codex", models: [{ model: "gpt-5.4", efforts: ["medium", "high"] }, { model: "gpt-6-mini", efforts: ["low"] }] }] } } as unknown as FleetState["held"];
    const { posts } = await show({ members: [codex] }, {}, { held: two });
    await choose(pick(member(1), "Model"), "gpt-6-mini");
    expect(pick(member(1), "Effort").value).toBe("");
    expect(posts()).toEqual([]);
    await choose(pick(member(1), "Effort"), "low");
    expect(posts()).toEqual([{ members: [{ account: "x-work", codex: { model: "gpt-6-mini", effort: "low" } }] }]);
  });

  it("gives a Claude member a model of its own, and the factory's again", async () => {
    const { posts } = await show({ members: [claude] });
    await click(member(1).getByLabelText("Model"));
    await click(within(screen.getByTestId("model-picker-popover")).getByRole("button", { name: "sonnet" }));
    expect(posts()).toEqual([{ members: [{ account: "c-work", model: "sonnet" }] }]);
    await click(member(1).getByLabelText("Model"));
    await click(within(screen.getByTestId("model-picker-popover")).getByRole("button", { name: "Factory (opus)" }));
    expect(posts()[1]).toEqual({ members: [{ account: "c-work" }] });
    expect(screen.queryByTestId("model-picker-popover")).toBeNull();
  });

  it("removes a member, and the saved notice goes", async () => {
    const { posts } = await show({ members: [claude, codex] });
    await choose(pick(member(1), "Effort"), "low");
    await click(member(2).getByRole("button", { name: "Remove Codex · codex@example.com" }));
    expect(posts()[1]).toEqual({ members: [{ account: "c-work", effort: "low" }] });
    expect(members()).toHaveLength(1);
    expect(example()).not.toBeNull();
  });

  it("keeps an unfinished edit with its member when one above it is removed", async () => {
    await show({ members: [claude, codex, { model: "sonnet" }] });
    await choose(pick(member(2), "Agent & account"), "grok|");
    await click(member(1).getByRole("button", { name: "Remove Claude · work@example.com" }));
    expect(members()).toHaveLength(2);
    expect(pick(member(1), "Agent & account").value).toBe("grok|");
    expect(pick(member(2), "Agent & account").value).toBe("claude|");
  });

  it("shows a refused edit under its row", async () => {
    await show({ members: [claude, codex] }, { "POST /api/council/settings": () => json(422, { error: "These members changed in a newer version of this page. Reload it.", field: "members" }) });
    await click(member(1).getByRole("button", { name: "Remove Claude · work@example.com" }));
    expect(member(1).getByRole("alert").textContent).toBe("These members changed in a newer version of this page. Reload it.");
    expect(members()).toHaveLength(2);
  });

  it("puts a refused edit back to the stored value beside the daemon's words, and keeps it there", async () => {
    let refuse = true;
    const { posts } = await show(
      { members: [claude, codex] },
      { "POST /api/council/settings": (init) => (refuse ? json(422, { error: "Not now.", field: "members" }) : json(200, { settings: JSON.parse(String(init.body)) })) },
    );
    await choose(pick(member(2), "Effort"), "medium");
    expect(member(2).getByRole("alert").textContent).toBe("Not now.");
    expect(pick(member(2), "Effort").value).toBe("high");
    refuse = false;
    await choose(pick(member(1), "Effort"), "low");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(pick(member(2), "Effort").value).toBe("high");
    expect(posts()[1]).toEqual({ members: [{ account: "c-work", effort: "low" }, codex] });
  });

  it("adds a Grok member on a model typed by hand", async () => {
    const { posts } = await show({});
    const dialog = await openAdd();
    await choose(pick(dialog, "Agent & connected account"), "grok|");
    const model = dialog.getByLabelText("Model on Grok");
    await act(async () => {
      fireEvent.change(model, { target: { value: " grok-4.5 " } });
      fireEvent.blur(model);
    });
    await choose(pick(dialog, "Effort"), "high");
    await click(dialog.getByRole("button", { name: "Add member" }));
    expect(posts()).toEqual([{ members: [{ account: "", agent: { provider: "grok", model: "grok-4.5", effort: "high" } }] }]);
    expect(shownIn(pick(member(1), "Agent & account"))).toBe("Grok");
    expect((member(1).getByLabelText("Model") as HTMLInputElement).value).toBe("grok-4.5");
  });

  describe("on Grok accounts whose machines report models", () => {
    const grokOn = (identity: string, owner: string) => ({ ...account("codex", identity, identity, owner), provider: "grok" }) as AccountRecord;
    const more = {
      accounts: [grokOn("g-work", ME), grokOn("g-lab", "other")],
      held: {
        [ME]: { agents: [{ provider: "grok", models: [{ model: "grok-4.7" }, { model: "grok-4.5" }] }] },
        other: { agents: [{ provider: "grok", models: [{ model: "grok-4.6" }] }] },
      } as unknown as FleetState["held"],
    };
    const offered = (select: HTMLSelectElement) => [...select.options].map((o) => o.textContent);

    it("says the listed models are of the Grok accounts on the account's machines, not of this account", async () => {
      await show({}, {}, { accounts: [...more.accounts, ...accounts], held: { ...more.held, other: held.other! } });
      const dialog = await openAdd();
      await choose(pick(dialog, "Agent & connected account"), "grok|g-work");
      expect(dialog.getByText(MACHINE_WIDE)).toBeDefined();
      expect(dialog.queryByText(THIS_ACCOUNT)).toBeNull();
      await choose(pick(dialog, "Agent & connected account"), "codex|x-home");
      expect(dialog.getByText(THIS_ACCOUNT)).toBeDefined();
      expect(dialog.queryByText(MACHINE_WIDE)).toBeNull();
    });

    it("offers the models of the machine that holds the account, and every effort", async () => {
      const { posts } = await show({}, {}, more);
      const dialog = await openAdd();
      await choose(pick(dialog, "Agent & connected account"), "grok|g-lab");
      expect(offered(pick(dialog, "Model on Grok · g-lab"))).toEqual(["Choose a model", "grok-4.6"]);
      await choose(pick(dialog, "Agent & connected account"), "grok|g-work");
      expect(offered(pick(dialog, "Model on Grok · g-work"))).toEqual(["Choose a model", "grok-4.7", "grok-4.5"]);
      await choose(pick(dialog, "Model on Grok · g-work"), "grok-4.5");
      expect([...pick(dialog, "Effort").options].map((o) => o.value).filter(Boolean)).toEqual([...EFFORTS]);
      await choose(pick(dialog, "Effort"), "max");
      await click(dialog.getByRole("button", { name: "Add member" }));
      expect(posts()).toEqual([{ members: [{ account: "g-work", agent: { provider: "grok", model: "grok-4.5", effort: "max" } }] }]);
    });

    it("keeps a stored model that is not in the list, also on save", async () => {
      const { posts } = await show({ members: [{ account: "g-work", agent: { provider: "grok", model: "grok-next", effort: "high" } }] }, {}, more);
      expect(pick(member(1), "Model").value).toBe("grok-next");
      expect(offered(pick(member(1), "Model"))).toEqual(["Choose a model", "grok-4.7", "grok-4.5", "grok-next"]);
      await choose(pick(member(1), "Effort"), "low");
      expect(posts()).toEqual([{ members: [{ account: "g-work", agent: { provider: "grok", model: "grok-next", effort: "low" } }] }]);
    });
  });

  it("clears the model and effort when the new account's machines lack the model", async () => {
    const { posts } = await show({ members: [codex] });
    await choose(pick(member(1), "Agent & account"), "codex|x-home");
    expect(pick(member(1), "Agent & account").value).toBe("codex|x-home");
    expect(pick(member(1), "Model").value).toBe("");
    expect(pick(member(1), "Effort").value).toBe("");
    expect(member(1).getByText("Choose a Codex model and an effort for this member.")).toBeDefined();
    expect(posts()).toEqual([]);
  });

  it("holds every other edit while a save is on its way, then builds the next one on it", async () => {
    let answer: () => void = () => undefined;
    let held = true;
    const { posts } = await show(
      { members: [claude, codex] },
      {
        "POST /api/council/settings": (init) => {
          const reply = json(200, { settings: JSON.parse(String(init.body)) });
          return held ? new Promise<Response>((done) => (answer = () => done(reply))) : reply;
        },
      },
    );
    const controls = () => [pick(member(2), "Agent & account"), pick(member(2), "Model"), pick(member(2), "Effort"), ...screen.getAllByRole("button", { name: /^Remove (Claude|Codex) · / }), screen.getByRole("button", { name: "Add member" })];
    await choose(pick(member(1), "Effort"), "low");
    expect(controls()).toHaveLength(6);
    expect(controls().every((control) => control.matches(":disabled"))).toBe(true);
    expect(posts()).toHaveLength(1);
    held = false;
    await act(async () => answer());
    expect(controls().some((control) => control.matches(":disabled"))).toBe(false);
    await choose(pick(member(2), "Effort"), "medium");
    expect(posts()[1]).toEqual({ members: [{ account: "c-work", effort: "low" }, { account: "x-work", codex: { model: "gpt-5.4", effort: "medium" } }] });
  });

  it("drops a row's unfinished edit when its member changes elsewhere, and keeps one whose member did not", async () => {
    const { posts, savedElsewhere } = await show({ members: [claude, codex] });
    await choose(pick(member(1), "Agent & account"), "codex|");
    await choose(pick(member(2), "Agent & account"), "grok|");
    await savedElsewhere({ members: [{ model: "sonnet" }, codex] });
    expect(pick(member(1), "Agent & account").value).toBe("claude|");
    expect(member(1).getByLabelText("Model").textContent).toBe("sonnet");
    expect(member(1).queryByText("Choose a Codex model and an effort for this member.")).toBeNull();
    expect(pick(member(2), "Agent & account").value).toBe("grok|");
    expect(member(2).getByText("Choose a Grok model and an effort for this member.")).toBeDefined();
    expect(posts()).toEqual([]);
  });

  it("does not add a member twice when a save nobody answered was stored", async () => {
    const { posts, savedElsewhere } = await show({ members: [codex] }, { "POST /api/council/settings": () => json(504, { error: "The coordinator did not answer." }) });
    const dialog = await openAdd();
    await click(dialog.getByRole("button", { name: "Add member" }));
    expect(dialog.getByRole("alert").textContent).toBe("The coordinator did not answer.");
    await savedElsewhere({ members: [codex, { account: "" }] });
    await click(dialog.getByRole("button", { name: "Add member" }));
    expect(dialog.getByRole("alert").textContent).toBe("The members changed since you opened this. Close it and check the list.");
    expect(posts()).toHaveLength(1);
    await click(dialog.getByRole("button", { name: "Cancel" }));
    await click((await openAdd()).getByRole("button", { name: "Add member" }));
    expect(posts()[1]).toEqual({ members: [codex, { account: "" }, { account: "" }] });
  });

  it("does not put a failed removal under the member that took the removed one's row", async () => {
    const { savedElsewhere } = await show({ members: [claude, codex, { model: "sonnet" }] }, { "POST /api/council/settings": () => json(504, { error: "The coordinator did not answer." }) });
    await click(member(2).getByRole("button", { name: "Remove Codex · codex@example.com" }));
    expect(member(2).getByRole("alert").textContent).toBe("The coordinator did not answer.");
    await savedElsewhere({ members: [claude, { model: "sonnet" }] });
    expect(pick(member(2), "Agent & account").value).toBe("claude|");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("asks again what is missing when an agent can no longer run, and not for a fact it does not read", async () => {
    const { reads, hearState } = await show({ members: [claude, codex] });
    await screen.findByRole("heading", { name: READY });
    const asked = () => reads.filter((c) => c.url === "/api/council/members").length;
    const before = asked();
    const on = held[ME]!;
    await hearState({ held: { ...held, [ME]: { ...on, cli_updates: [], hub: [], skipped: ["x"] } } });
    expect(asked()).toBe(before);
    await hearState({ held: { ...held, [ME]: { ...on, agents: [{ ...on.agents![0]!, seat: { can: false, why: "Codex is too old." } }] } } });
    await waitFor(() => expect(asked()).toBe(before + 1));
    await hearState({ accounts: [] });
    await waitFor(() => expect(asked()).toBe(before + 2));
  });

  it.each<[string, object]>([
    ["sandbox", { sandbox: false }],
    ["sandbox reason", { sandbox_reason: "No bwrap." }],
    ["Claude Code", { claude: { version: "1.0.0" } }],
    ["unnamed Claude login", { claude_unnamed: true }],
    ["gateway", { gateway: { key: true, management: false } }],
    ["session keys", { session_keys: { mode: "issued" } }],
  ])("asks again what is missing when a machine's %s changes", async (_, fact) => {
    const { reads, hearState } = await show({ members: [claude, codex] });
    await screen.findByRole("heading", { name: READY });
    const asked = () => reads.filter((c) => c.url === "/api/council/members").length;
    const before = asked();
    await hearState({ held: { ...held, [ME]: { ...held[ME]!, ...fact } } });
    await waitFor(() => expect(asked()).toBe(before + 1));
  });

  it("offers no account that is turned off, and still names one a member holds", async () => {
    const off = { providers: { codex: { disabled: ["x-home"] } } } as unknown as FleetState["settings"]["accounts"];
    const council = { members: [{ account: "x-home", codex: { model: "gpt-6-mini", effort: "low" } } satisfies CouncilSeat] };
    await show(council, {}, { settings: settings({ council, accounts: off }) });
    expect(shownIn(pick(member(1), "Agent & account"))).toBe("Codex · home@example.com");
    const offered = [...pick(await openAdd(), "Agent & connected account").options].map((o) => o.value);
    expect(offered).toContain("codex|x-work");
    expect(offered).not.toContain("codex|x-home");
  });

  it("says when a stored effort is not one the agent has", async () => {
    await show({ members: [{ account: "x-work", codex: { model: "gpt-5.4", effort: "huge" as "high" } }] });
    expect(shownIn(pick(member(1), "Effort"))).toBe("huge (not a known effort)");
  });

  it("still names an account the fleet no longer holds", async () => {
    await show({ members: [{ account: "gone" }] });
    expect(shownIn(pick(member(1), "Agent & account"))).toBe("Claude · gone");
  });

  it("locks the members while the coordinator cannot hold them, and leaves the seats open", async () => {
    const acting = { id: "other", name: "other", listed: true, status: "online", acting: true, workspaces: [] } as unknown as MachineView;
    await show({ members: [claude] }, {}, { protocols: { other: COUNCIL_MEMBERS_SINCE - 1 } }, [acting]);
    expect((screen.getByRole("button", { name: "Add member" }) as HTMLButtonElement).disabled).toBe(true);
    expect(pick(member(1), "Effort").matches(":disabled")).toBe(true);
    expect(screen.getByText(`A council member can be edited once the acting coordinator speaks protocol ${COUNCIL_MEMBERS_SINCE}`)).toBeDefined();
    expect((screen.getByRole("button", { name: "Add seat" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("asks again what is missing once a member is saved", async () => {
    const { reads } = await show({ members: [claude, codex] });
    await screen.findByRole("heading", { name: READY });
    const asked = () => reads.filter((c) => c.url === "/api/council/members").length;
    const before = asked();
    await click(member(2).getByRole("button", { name: "Remove Codex · codex@example.com" }));
    await waitFor(() => expect(asked()).toBe(before + 1));
  });

  it("keeps what it last knew on the page while it asks again", async () => {
    let asked = 0;
    await show({ members: [claude, codex] }, { "GET /api/council/members": () => (asked++ === 0 ? json(200, {}) : new Promise<Response>(() => undefined)) });
    await screen.findByRole("heading", { name: READY });
    await choose(pick(member(2), "Effort"), "medium");
    await waitFor(() => expect(asked).toBe(2));
    expect(screen.getByRole("heading", { name: READY })).toBeDefined();
  });

  describe("on a narrow screen", () => {
    const narrow = () => vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width: 358 } as DOMRect);

    it("lists the members as rows that open the same dialog to edit and remove", async () => {
      narrow();
      const { posts } = await show({ members: [claude, codex] });
      expect(screen.queryByLabelText("Agent & account")).toBeNull();
      await click(screen.getByRole("button", { name: /^Edit Codex · codex@example.com/ }));
      const dialog = within(screen.getByRole("dialog", { name: "Edit member" }));
      await choose(pick(dialog, "Effort"), "medium");
      await click(dialog.getByRole("button", { name: "Save member" }));
      expect(posts()).toEqual([{ members: [claude, { account: "x-work", codex: { model: "gpt-5.4", effort: "medium" } }] }]);
      await click(screen.getByRole("button", { name: /^Edit Claude/ }));
      await click(screen.getByRole("button", { name: "Remove member" }));
      expect(posts()[1]).toEqual({ members: [{ account: "x-work", codex: { model: "gpt-5.4", effort: "medium" } }] });
      expect(screen.queryByRole("dialog")).toBeNull();
    });

    it("locks the members while the coordinator cannot hold them", async () => {
      narrow();
      const acting = { id: "other", name: "other", listed: true, status: "online", acting: true, workspaces: [] } as unknown as MachineView;
      await show({ members: [claude] }, {}, { protocols: { other: COUNCIL_MEMBERS_SINCE - 1 } }, [acting]);
      for (const name of [/^Edit Claude/, "Add member"]) expect(screen.getByRole("button", { name }).matches(":disabled")).toBe(true);
      expect(screen.getByText(`A council member can be edited once the acting coordinator speaks protocol ${COUNCIL_MEMBERS_SINCE}`)).toBeDefined();
    });

    it("does not remove a second copy of a member when a removal nobody answered was stored", async () => {
      narrow();
      const { posts, savedElsewhere } = await show({ members: [claude, claude] }, { "POST /api/council/settings": () => json(504, { error: "The coordinator did not answer." }) });
      await click(screen.getAllByRole("button", { name: /^Edit Claude/ })[0]!);
      await click(screen.getByRole("button", { name: "Remove member" }));
      await savedElsewhere({ members: [claude] });
      await click(screen.getByRole("button", { name: "Remove member" }));
      expect(screen.getByRole("alert").textContent).toBe("The members changed since you opened this. Close it and check the list.");
      expect(posts()).toHaveLength(1);
    });

    it("refuses to save over a member that changed elsewhere while its dialog was open", async () => {
      narrow();
      const { posts, savedElsewhere } = await show({ members: [claude, codex] });
      await click(screen.getByRole("button", { name: /^Edit Claude/ }));
      await savedElsewhere({ members: [codex, claude] });
      const dialog = within(screen.getByRole("dialog", { name: "Edit member" }));
      for (const name of ["Save member", "Remove member"]) {
        await click(dialog.getByRole("button", { name }));
        expect(dialog.getByRole("alert").textContent).toBe("This member changed elsewhere. Close this and open it again.");
      }
      expect(posts()).toEqual([]);
    });
  });
});

describe("the newest decision", () => {
  const newest = {
    question: "Is #12 still wanted?",
    choices: ["Close it", "Keep it"],
    project_name: "shop",
    issue: 12,
    state: "done",
    votes: [
      { member: "Member 01", provider: "claude", model: "opus", choice: 1, why: "The page is gone." },
      { member: "Member 02", provider: "codex", model: "gpt-5.4", choice: 1, why: "Nothing links to it." },
    ],
    decided: 1,
  } satisfies CouncilQuestion;
  const asks = (newest: CouncilQuestion): Record<string, Reply> => ({ "GET /api/council/members": () => json(200, { newest } satisfies Checked) });
  const shown = async () => within(await screen.findByRole("region", { name: "Newest decision" }));
  const votes = async () => (await shown()).getAllByRole("listitem").map((line) => line.textContent);

  it.each([1100, 358])("takes the example's place, with each member's model, choice and reason, at %i pixels", async (width) => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({ width } as DOMRect);
    await show({ members: [claude, codex] }, asks(newest));
    const panel = await shown();
    expect(example()).toBeNull();
    expect(panel.getByText("Is #12 still wanted?")).toBeDefined();
    expect(panel.getByText("Director · shop · #12")).toBeDefined();
    expect(await votes()).toEqual(["Member 01Claude · opus1. Close itThe page is gone.", "Member 02Codex · gpt-5.41. Close itNothing links to it."]);
    expect(panel.getByText("Council decision").parentElement?.textContent).toBe("Council decisionClose itAll 2 members chose it.");
  });

  it("says there is no decision and why when the members split, one of them choosing the person", async () => {
    const reason = "The council did not agree.";
    await show({ members: [claude, codex] }, asks({ ...newest, decided: undefined, state: "refused", reason, votes: [newest.votes[0]!, { ...newest.votes[1]!, choice: undefined }] }));
    expect((await votes())[1]).toBe("Member 02Codex · gpt-5.4The personNothing links to it.");
    expect((await shown()).getByText("Council decision").parentElement?.textContent).toBe(`Council decisionNo decision${reason}`);
  });

  it("says the members are voting while a question has no result", async () => {
    await show({ members: [claude, codex] }, asks({ ...newest, decided: undefined, votes: [], project_name: undefined, issue: undefined, state: "asked" }));
    const panel = await shown();
    expect(panel.getByText("The members are voting.")).toBeDefined();
    expect(panel.getByText("Director")).toBeDefined();
    expect(panel.queryByRole("list")).toBeNull();
  });

  it("stands back while the saved notice shows, and returns when a member is removed", async () => {
    await show({ members: [claude, codex] }, asks(newest));
    await shown();
    const dialog = await openAdd();
    await click(dialog.getByRole("button", { name: "Add member" }));
    expect(screen.getByRole("status").textContent).toMatch(/will vote on the next question sent to Council\.$/);
    expect(screen.queryByRole("region", { name: "Newest decision" })).toBeNull();
    await click(screen.getAllByRole("button", { name: /^Remove / })[0]!);
    await shown();
  });

  it("is read again every 30 seconds", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      let now: Checked = {};
      await show({ members: [claude, codex] }, { "GET /api/council/members": () => json(200, now) });
      expect(example()).not.toBeNull();
      now = { newest };
      await act(() => vi.advanceTimersByTimeAsync(31_000));
      await shown();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("review seats beside the members", () => {
  const saveSeats = () => click(within(screen.getByRole("region", { name: "Unsaved changes" })).getByRole("button", { name: /^Save/ }));
  const seats: CouncilSettings["seats"] = [
    { lens: "correctness", account: "c-work" },
    { lens: "intent", codex: { model: "gpt-5.4", effort: "high" } },
  ];

  it("sends the account each stored seat names with the seats", async () => {
    const { posts } = await show({ seats, members: [claude] });
    await choose(within(screen.getByRole("region", { name: "Correctness" })).getByLabelText("Effort"), "low");
    await saveSeats();
    expect(posts()).toEqual([
      {
        seats: [
          { lens: "correctness", effort: "low", account: "c-work" },
          { lens: "intent", codex: { model: "gpt-5.4", effort: "high" }, account: "" },
        ],
      },
    ]);
  });

  it("sends each keyed seat's account with the seats", async () => {
    const { posts } = await show({ intent: { account: "c-work" } });
    await choose(within(screen.getByRole("region", { name: "Correctness" })).getByLabelText("Effort"), "low");
    await saveSeats();
    expect(posts()).toEqual([{ correctness: { effort: "low", account: "" }, shipping_risk: { account: "" }, intent: { account: "c-work" } }]);
  });

  it("keeps a waiting seat edit while a member is saved, then saves the seats alone", async () => {
    const { posts } = await show({ members: [claude] });
    const effort = () => pick(within(screen.getByRole("region", { name: "Correctness" })), "Effort");
    await choose(effort(), "low");
    await choose(pick(member(1), "Effort"), "medium");
    expect(posts()).toEqual([{ members: [{ account: "c-work", effort: "medium" }] }]);
    expect(within(screen.getByRole("region", { name: "Unsaved changes" })).getByText(/Correctness/)).toBeDefined();
    expect(effort().value).toBe("low");
    await saveSeats();
    expect(Object.keys(posts()[1] as object).sort()).toEqual(["correctness", "intent", "shipping_risk"]);
    expect(pick(member(1), "Effort").value).toBe("medium");
    expect(effort().value).toBe("low");
    expect(screen.queryByRole("region", { name: "Unsaved changes" })).toBeNull();
  });

  it("keeps the account of a seat on an agent this build does not open", async () => {
    const agent = { provider: "antigravity", model: "gemini-3-pro" } as const;
    const { posts } = await show({ seats: [{ lens: "correctness" }, { lens: "intent", agent, account: "g-work" }] });
    await choose(within(screen.getByRole("region", { name: "Correctness" })).getByLabelText("Effort"), "low");
    await saveSeats();
    expect((posts()[0] as { seats: unknown[] }).seats[1]).toEqual({ lens: "intent", agent, account: "g-work" });
  });

  it("drops a seat's account when its agent changes", async () => {
    const { posts } = await show({ seats });
    const seat = within(screen.getByRole("region", { name: "Correctness" }));
    await choose(seat.getByLabelText("Agent"), "codex");
    await choose(seat.getByLabelText("Codex model"), "gpt-5.4");
    await choose(seat.getByLabelText("Codex effort"), "medium");
    await saveSeats();
    expect((posts()[0] as { seats: unknown[] }).seats[0]).toEqual({ lens: "correctness", codex: { model: "gpt-5.4", effort: "medium" }, account: "" });
  });
});
