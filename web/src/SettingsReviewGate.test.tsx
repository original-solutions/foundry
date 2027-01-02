import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Project, ProjectFactory } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { REVIEW_PERSONAS_SINCE } from "./generated/limits";
import type { CouncilGate } from "./generated/wire";
import { gateView } from "./review-gate-fixtures";
import { questionOf } from "./reviewGateApi";
import { SettingsReviewGate } from "./SettingsReviewGate";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, pageProps, renderApp, type Reply } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const WARNING = "Every review depends on this text. An edit can let bad changes merge or stop reviews from finishing. If it breaks, reset it.";

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const change = (label: string) => within(bar()!).getByRole("listitem", { name: label }).textContent;
const save = () => act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ })));
const row = (name: string) => screen.getByRole("button", { name: new RegExp(`^${name}`) });
const item = (name: string) => row(name).closest("[data-row]") as HTMLElement;
const open = (name: string) => fireEvent.click(row(name));
const box = (name: string) => screen.getByRole<HTMLTextAreaElement>("textbox", { name: `${name} prompt` });
const type = (name: string, value: string) => fireEvent.change(box(name), { target: { value } });
const personaSwitch = (name: string) => screen.getByRole<HTMLInputElement>("switch", { name });
const posted = (sent: { method: string; body: unknown }[]) => sent.filter((c) => c.method === "POST").map((c) => c.body);
const reset = (name: string) => within(item(name)).getByRole<HTMLButtonElement>("button", { name: "Reset to default" });

interface Shown {
  view?: ReturnType<typeof gateView>;
  read?: Reply;
  save?: Reply;
  projects?: Project[];
  factories?: Record<string, ProjectFactory>;
  configs?: Record<string, Reply>;
  machines?: MachineView[];
  protocols?: Record<string, number>;
}

async function show({ view = gateView(), read = () => json(200, view), save = () => json(200, view), projects = [], factories = {}, configs = {}, machines = [], protocols }: Shown = {}) {
  const daemon = fakeDaemon({
    "GET /api/review-gate/settings": read,
    "POST /api/review-gate/settings": save,
    ...Object.fromEntries(Object.entries(configs).map(([id, reply]) => [`GET /api/projects/${id}/factory-config`, reply])),
  });
  let put: (next: { shown?: boolean; seq?: number; protocols?: Record<string, number>; factories?: Record<string, ProjectFactory>; gate?: CouncilGate }) => void;
  function Shell() {
    const [now, setNow] = useState<{ shown: boolean; seq: number; protocols?: Record<string, number>; factories: Record<string, ProjectFactory>; gate?: CouncilGate }>({ shown: true, seq: 1, protocols, factories });
    put = (next) => setNow((was) => ({ ...was, ...next }));
    const state = { ...emptyState, synced: true, settings: { ...settings({ projects, project_factory: now.factories, ...(now.gate && { council: { gate: now.gate } }) }), seq: now.seq }, ...(now.protocols && { protocols: now.protocols, protocol: REVIEW_PERSONAS_SINCE }) };
    return now.shown && <SettingsReviewGate {...pageProps({ state, machines, here: "me" })} />;
  }
  await renderApp(<Shell />);
  await screen.findByRole("heading", { name: "Review Gate" });
  return { ...daemon, put: (next: Parameters<typeof put>[0]) => act(async () => put(next)) };
}

async function ready(shown: Shown = {}) {
  const daemon = await show(shown);
  await screen.findByRole("heading", { name: "Personas" });
  return daemon;
}

describe("the Review Gate page", () => {
  it("has the header, the built-in switch, the personas in order and the two shared texts folded at the foot", async () => {
    await ready();
    expect(screen.getByText("Each persona reads every pull request with its own question. All of them run at the same time.")).toBeDefined();
    expect(screen.getByText("Foundry reviews pull requests itself. Off uses the review-gate checkout on each machine.")).toBeDefined();
    expect(screen.getByText("10 of 11 on")).toBeDefined();
    expect(within(screen.getByRole("list", { name: "Personas" })).getAllByRole("switch").map((one) => one.getAttribute("aria-label"))).toEqual(gateView().personas.map((one) => one.name));
    expect(personaSwitch("Test integrity").checked).toBe(false);
    expect(personaSwitch("Security").checked).toBe(true);
    for (const name of ["Shared rules", "Checker"]) expect(row(name).getAttribute("aria-expanded")).toBe("false");
    expect(row("Security").compareDocumentPosition(row("Shared rules")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByText("Every persona gets these after its own prompt.")).toBeDefined();
    expect(screen.getByText("Joins duplicate findings and drops the ones it can show are wrong.")).toBeDefined();
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(bar()).toBeNull();
  });

  it("warns over the shared rules and over the checker, and not over a persona", async () => {
    await ready();
    open("Security");
    expect(screen.queryByText(WARNING)).toBeNull();
    for (const name of ["Shared rules", "Checker"]) {
      open(name);
      const warning = within(item(name)).getByText(WARNING);
      expect(warning.compareDocumentPosition(box(name)) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(box(name).getAttribute("aria-describedby")?.split(" ")).toContain(warning.id);
    }
  });

  it("shows a persona's question and marks only an edited prompt", async () => {
    await ready({ view: gateView({ edited: { security: "Look twice.\n**Who gets in?**" } }) });
    expect(within(item("Security")).getByText("Who gets in?")).toBeDefined();
    expect(within(item("Security")).getByText("Edited")).toBeDefined();
    expect(screen.getAllByText("Edited")).toHaveLength(1);
  });

  it("opens a row to its prompt, and closes it again", async () => {
    await ready();
    open("Security");
    expect(row("Security").getAttribute("aria-expanded")).toBe("true");
    const text = box("Security");
    expect(text.value).toBe(gateView().personas.find((one) => one.id === "security")!.prompt);
    expect(document.getElementById(row("Security").getAttribute("aria-controls")!)!.contains(text)).toBe(true);
    expect(reset("Security").disabled).toBe(true);
    open("Security");
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("sends switches and edits from the review bar, and only what changed", async () => {
    const after = gateView({ off: ["security"], edited: { security: "**New?**", shared: "Be kind." } });
    const daemon = await ready({ save: () => json(200, after) });
    fireEvent.click(personaSwitch("Security"));
    fireEvent.click(personaSwitch("Test integrity"));
    open("Security");
    type("Security", "**New?**");
    open("Shared rules");
    type("Shared rules", "Be kind.");
    expect(change("Security")).toMatch(/on.*off/);
    expect(change("Security prompt")).toMatch(/default.*edited, 8 characters/);
    expect(change("Shared rules")).toMatch(/default.*edited, 8 characters/);
    expect(within(item("Security")).getByText("New?")).toBeDefined();
    await save();
    expect(posted(daemon.reads)).toEqual([{ personas: { security: { on: false, prompt: "**New?**" }, "test-integrity": { on: true } }, shared: "Be kind." }]);
    await waitFor(() => expect(bar()).toBeNull());
    expect(box("Security").value).toBe("**New?**");
    expect(personaSwitch("Security").checked).toBe(false);
    expect(screen.getAllByText("Edited")).toHaveLength(2);
  });

  it("resets a prompt to its default by sending null, and hands the keyboard to the box", async () => {
    const daemon = await ready({ view: gateView({ edited: { security: "Mine", checker: "Mine too" } }), save: () => json(200, gateView()) });
    open("Security");
    fireEvent.click(reset("Security"));
    expect(document.activeElement).toBe(box("Security"));
    expect(box("Security").value).toBe(gateView().personas.find((one) => one.id === "security")!.default_prompt);
    open("Checker");
    fireEvent.click(reset("Checker"));
    expect(screen.queryByText("Edited")).toBeNull();
    await save();
    expect(posted(daemon.reads)).toEqual([{ personas: { security: { prompt: null } }, checker: null }]);
  });

  it("keeps a space typed at the end of a prompt without calling it a change", async () => {
    await ready();
    open("Security");
    const typed = `${box("Security").value} `;
    type("Security", typed);
    expect(box("Security").value).toBe(typed);
    expect(bar()).toBeNull();
    expect(screen.queryByText("Edited")).toBeNull();
  });

  it.each([
    ["an empty prompt", "Security", "personas.security.prompt", "", "This needs a prompt."],
    ["a prompt over 16 KB", "Security", "personas.security.prompt", "x".repeat(17_000), "A prompt can be 16 KB at most."],
    ["empty shared rules", "Shared rules", "shared", " ", "This needs a prompt."],
    ["a checker over 16 KB", "Checker", "checker", "y".repeat(17_000), "A prompt can be 16 KB at most."],
  ])("shows the refusal of %s on its row and keeps the text", async (_, name, field, text, error) => {
    await ready({ save: () => json(422, { error, field }) });
    open(name);
    type(name, text);
    open(name);
    await save();
    expect(box(name).value).toBe(text);
    expect(within(item(name)).getByText(error)).toBeDefined();
    expect(box(name).getAttribute("aria-invalid")).toBe("true");
    expect(within(bar()!).getByRole("alert").textContent).toContain(error);
    type(name, "Better.");
    expect(within(item(name)).queryByText(error)).toBeNull();
  });

  it("shows the refusal to switch the last persona off", async () => {
    const others = gateView().personas.map((one) => one.id);
    await ready({ view: gateView({ off: others.filter((id) => id !== "security") }), save: () => json(422, { error: "Keep at least one persona on.", field: "personas.security.on" }) });
    fireEvent.click(personaSwitch("Security"));
    await save();
    expect(within(item("Security")).getByText("Keep at least one persona on.")).toBeDefined();
    expect(personaSwitch("Security").checked).toBe(false);
  });

  it("drops the last persona's refusal once another persona is switched on", async () => {
    const others = gateView().personas.map((one) => one.id);
    await ready({ view: gateView({ off: others.filter((id) => id !== "security") }), save: () => json(422, { error: "Keep at least one persona on.", field: "personas.security.on" }) });
    fireEvent.click(personaSwitch("Security"));
    await save();
    fireEvent.click(personaSwitch("Test integrity"));
    expect(screen.queryByText("Keep at least one persona on.")).toBeNull();
  });

  it("locks the built-in switch with its reason while the daemon refuses to turn it on", async () => {
    const why = "peer runs an older Foundry, which cannot run the built-in review.";
    await ready({ view: gateView({ built_in_refused: why }) });
    const built = personaSwitch("Built-in review");
    expect(built.disabled).toBe(true);
    expect(built.checked).toBe(false);
    expect(built.getAttribute("aria-describedby")).toBe(screen.getByText(why).id);
  });

  it("lets a person turn the built-in review on where the daemon refuses nothing", async () => {
    const daemon = await ready({ save: () => json(200, gateView({ built_in: true })) });
    const built = personaSwitch("Built-in review");
    expect(built.disabled).toBe(false);
    expect(built.checked).toBe(false);
    expect(built.getAttribute("aria-describedby")).toBeNull();
    fireEvent.click(built);
    await save();
    expect(posted(daemon.reads)).toEqual([{ built_in: true }]);
    expect(personaSwitch("Built-in review").checked).toBe(true);
  });

  it("lets a person turn the built-in review off where it is on", async () => {
    const daemon = await ready({ view: gateView({ built_in: true }), save: () => json(200, gateView()) });
    fireEvent.click(personaSwitch("Built-in review"));
    await save();
    expect(posted(daemon.reads)).toEqual([{ built_in: false }]);
  });
});

describe("when the settings change elsewhere", () => {
  const MOVED = "This changed elsewhere since you edited it.";

  it("frees the built-in switch and keeps an edit once the machine that blocked it is updated", async () => {
    const why = "peer runs an older Foundry, which cannot run the built-in review.";
    const daemon = await ready({ view: gateView({ built_in_refused: why }), protocols: { me: REVIEW_PERSONAS_SINCE, peer: 1 } });
    open("Security");
    type("Security", "Mine.");
    daemon.answer("GET /api/review-gate/settings", () => json(200, gateView()));
    await daemon.put({ protocols: { me: REVIEW_PERSONAS_SINCE, peer: REVIEW_PERSONAS_SINCE } });
    await waitFor(() => expect(personaSwitch("Built-in review").disabled).toBe(false));
    expect(screen.queryByText(why)).toBeNull();
    expect(box("Security").value).toBe("Mine.");
  });

  it("marks the edited row, keeps its text and asks for a look before it saves", async () => {
    const theirs = gateView({ edited: { shared: "Theirs.", checker: "Their checker." } });
    const daemon = await ready({ save: () => json(200, theirs) });
    open("Shared rules");
    open("Checker");
    type("Shared rules", "Mine.");
    daemon.answer("GET /api/review-gate/settings", () => json(200, theirs));
    await daemon.put({ seq: 2 });
    expect(await within(item("Shared rules")).findByText(MOVED)).toBeDefined();
    expect(item("Shared rules").hasAttribute("data-moved")).toBe(true);
    expect(box("Shared rules").value).toBe("Mine.");
    expect(box("Checker").value).toBe("Their checker.");
    expect(within(item("Checker")).queryByText(MOVED)).toBeNull();
    await act(async () => fireEvent.click(within(bar()!).getByRole("button", { name: "Look again" })));
    expect(posted(daemon.reads)).toEqual([]);
    await save();
    expect(posted(daemon.reads)).toEqual([{ shared: "Mine." }]);
  });

  it("keeps the page and its edits when the new read fails, and reads again on demand", async () => {
    const daemon = await ready();
    open("Security");
    type("Security", "Mine.");
    daemon.answer("GET /api/review-gate/settings", () => json(500, { error: "disk is gone" }));
    await daemon.put({ seq: 2 });
    expect((await screen.findByRole("alert")).textContent).toContain("disk is gone");
    expect(box("Security").value).toBe("Mine.");
    expect(change("Security prompt")).toMatch(/default.*edited, 5 characters/);
    daemon.answer("GET /api/review-gate/settings", () => json(200, gateView({ edited: { checker: "Theirs." } })));
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await within(item("Checker")).findByText("Edited")).toBeDefined();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(box("Security").value).toBe("Mine.");
  });

  it("does not save over settings it could not read again, until a read and a look", async () => {
    const theirs = gateView({ edited: { shared: "Theirs." } });
    const daemon = await ready({ save: () => json(200, gateView({ edited: { shared: "Mine." } })) });
    const saveButton = () => within(bar()!).getByRole<HTMLButtonElement>("button", { name: /^(Save|Look again)/ });
    open("Shared rules");
    type("Shared rules", "Mine.");
    daemon.answer("GET /api/review-gate/settings", () => json(500, { error: "disk is gone" }));
    await daemon.put({ seq: 2 });
    const reason = await within(bar()!).findByText("These settings could not be read again. Press Try again at the top of the page before you save.");
    expect(saveButton().disabled).toBe(true);
    expect(saveButton().getAttribute("aria-describedby")).toBe(reason.id);
    await save();
    expect(posted(daemon.reads)).toEqual([]);
    type("Shared rules", "Mine!");
    expect(box("Shared rules").value).toBe("Mine!");

    let answer: (reply: Response) => void = () => {};
    daemon.answer("GET /api/review-gate/settings", () => new Promise<Response>((resolve) => (answer = resolve)));
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await within(bar()!).findByText("Reading these settings again…")).toBeDefined();
    expect(saveButton().disabled).toBe(true);
    await act(async () => answer(await json(200, theirs)));
    expect(await within(item("Shared rules")).findByText(MOVED)).toBeDefined();
    expect(saveButton().textContent).toBe("Look again");
    await act(async () => fireEvent.click(saveButton()));
    expect(posted(daemon.reads)).toEqual([]);
    await save();
    expect(posted(daemon.reads)).toEqual([{ shared: "Mine!" }]);
  });
});

describe("the projects the council replaced it for", () => {
  const project = (id: string): Project => ({ id, name: `name-${id}`, repo: `https://github.com/o/${id}` });
  const factory = (extra: Partial<ProjectFactory> = {}): ProjectFactory => ({ on: true, logins: [], paused: false, priority: "normal", ...extra }) as ProjectFactory;
  const config = (review: string) => () => json(200, { text: "", head: "h", branch: "main", errors: [], review });
  const panel = () => screen.queryByRole("region", { name: "Replaced by Council" });

  it("names each one, from its gate in effect", async () => {
    await ready({
      projects: ["a", "b", "c"].map(project),
      factories: { a: factory(), b: factory({ council_gate: "decides" }), c: factory() },
      configs: { a: config("council"), b: config("review-gate"), c: config("shadow") },
    });
    await waitFor(() => expect(panel()).not.toBeNull());
    expect(within(panel()!).getAllByRole("link").map((one) => one.textContent)).toEqual(["name-a"]);
  });

  it("leaves out a project the factory does not watch", async () => {
    await ready({ projects: [project("a"), project("b")], factories: { a: factory({ on: false, council_gate: "decides" }), b: factory() }, configs: { b: config("council") } });
    await waitFor(() => expect(panel()).not.toBeNull());
    expect(within(panel()!).getAllByRole("link").map((one) => one.textContent)).toEqual(["name-b"]);
  });

  it("asks before a link out loses an edit, and not when nothing is edited", async () => {
    const confirm = vi.fn(() => false);
    vi.stubGlobal("confirm", confirm);
    await ready({ projects: [project("a")], factories: { a: factory() }, configs: { a: config("council") } });
    const link = await screen.findByRole("link", { name: "name-a" });
    fireEvent.click(personaSwitch("Security"));
    await act(async () => fireEvent.click(link));
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(bar()).not.toBeNull();
    fireEvent.click(personaSwitch("Security"));
    await act(async () => fireEvent.click(link));
    expect(confirm).toHaveBeenCalledTimes(1);
  });

  it("asks for each project's config once across visits, and again when its council setting changes", async () => {
    const daemon = await ready({ projects: [project("a"), project("b")], factories: { a: factory(), b: factory() }, configs: { a: config("council"), b: config("review-gate") } });
    const asked = () => daemon.reads.flatMap(({ url }) => /projects\/(.)\/factory-config/.exec(url)?.[1] ?? []);
    await screen.findByRole("link", { name: "name-a" });
    await daemon.put({ shown: false });
    expect(panel()).toBeNull();
    await daemon.put({ shown: true });
    expect(await screen.findByRole("link", { name: "name-a" })).toBeDefined();
    await act(async () => {});
    expect(asked()).toEqual(["a", "b"]);
    await daemon.put({ factories: { a: factory(), b: factory({ council_gate: "decides" }) } });
    await waitFor(() => expect(asked()).toEqual(["a", "b", "b"]));
  });

  it("has no panel when the council decides nowhere", async () => {
    const daemon = await ready({ projects: [project("a")], factories: { a: factory() }, configs: { a: config("review-gate") } });
    await waitFor(() => expect(daemon.reads.some(({ url }) => url.includes("factory-config"))).toBe(true));
    await act(async () => {});
    expect(panel()).toBeNull();
    expect(screen.queryByText(/Could not check/)).toBeNull();
  });

  it("says nothing of a project whose config is missing or does not load", async () => {
    const without = (error: string) => () => json(200, { text: "", head: "h", branch: "main", errors: [{ message: error }] });
    const daemon = await ready({
      projects: ["a", "b", "c"].map(project),
      factories: { a: factory(), b: factory(), c: factory() },
      configs: { a: without("the .dw/config.yml on main is missing"), b: without("bad yaml"), c: () => json(409, { error: "no" }) },
    });
    expect(await screen.findByText("Could not check which review decides for name-c.")).toBeDefined();
    expect(daemon.reads.filter(({ url }) => url.includes("factory-config"))).toHaveLength(3);
    expect(panel()).toBeNull();
  });

  it("asks again when the fleet's council gate changes, for a project that follows it", async () => {
    const daemon = await ready({ projects: [project("a"), project("b")], factories: { a: factory(), b: factory({ council_gate: "advises" }) }, configs: { a: config("review-gate"), b: config("shadow") } });
    const asked = () => daemon.reads.flatMap(({ url }) => /projects\/(.)\/factory-config/.exec(url)?.[1] ?? []);
    await waitFor(() => expect(asked()).toEqual(["a", "b"]));
    daemon.answer("GET /api/projects/a/factory-config", config("council"));
    await daemon.put({ gate: "decides" });
    expect(await screen.findByRole("link", { name: "name-a" })).toBeDefined();
    expect(asked()).toEqual(["a", "b", "a"]);
  });

  it("uses the stored answer when a project's config cannot be read, and says so when there is none", async () => {
    const fails = () => json(409, { error: "no" });
    await ready({ projects: [project("a"), project("b")], factories: { a: factory({ council_gate: "decides" }), b: factory() }, configs: { a: fails, b: fails } });
    await waitFor(() => expect(panel()).not.toBeNull());
    expect(within(panel()!).getAllByRole("link").map((one) => one.textContent)).toEqual(["name-a"]);
    expect(await screen.findByText("Could not check which review decides for name-b.")).toBeDefined();
  });
});

describe("when it cannot be edited or read", () => {
  it("says it is loading until the daemon answers", async () => {
    await show({ read: () => new Promise<Response>(() => {}) });
    expect(screen.getByRole("status").textContent).toBe("Loading the personas…");
    expect(screen.queryByRole("switch")).toBeNull();
  });

  it("shows why the read failed, and reads again on demand", async () => {
    let fail = true;
    await show({ read: () => (fail ? json(500, { error: "disk is gone" }) : json(200, gateView())) });
    expect((await screen.findByRole("alert")).textContent).toContain("disk is gone");
    fail = false;
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("heading", { name: "Personas" })).toBeDefined();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("locks every control with the reason while the coordinator is too old, and still opens the prompts", async () => {
    const acting = { id: "peer", name: "peer", listed: true, status: "online", acting: true, sample: {} } as unknown as MachineView;
    await ready({ view: gateView({ built_in: true, edited: { security: "Mine" } }), machines: [acting], protocols: { peer: REVIEW_PERSONAS_SINCE - 1 } });
    expect(screen.getByText(`A review gate setting can be edited once the acting coordinator speaks protocol ${REVIEW_PERSONAS_SINCE}`)).toBeDefined();
    for (const one of screen.getAllByRole<HTMLInputElement>("switch")) expect(one.disabled).toBe(true);
    open("Security");
    expect(box("Security").readOnly).toBe(true);
    expect(reset("Security").disabled).toBe(true);
  });
});

describe("questionOf", () => {
  it.each([
    ["**First?**\nmore", "First?"],
    ["# Security\n\n**Who gets in?**\n**Second?**", "Who gets in?"],
    ["\n  Plain first line \nmore", "Plain first line"],
    ["A **bold** word\nmore", "A **bold** word"],
    ["", ""],
  ])("reads %j as %j", (prompt, question) => expect(questionOf(prompt)).toBe(question));
});
