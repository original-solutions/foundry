import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { directorWork, type DirectorThreadEntry } from "./api";
import { DirectorPage } from "./DirectorPage";
import type { DirectorReplyEntry, DirectorThreadList, DirectorWorkShown } from "./generated/rest";
import { ME, OTHER } from "./test-fixtures";
import { fakeDaemon, json, renderApp, type Routes } from "./test-utils";

const REASONING = "Claude Code does not record the model's hidden reasoning, so nothing is shown as thinking.";
const machines = [
  { id: ME, name: "studio" },
  { id: OTHER, name: "laptop" },
];
const at = "2026-12-20T09:05:00Z";
const asked = "3f0c1f4e-6f0b-4d6e-9d62-5a9d3c1f2b10";

type Event = Extract<DirectorThreadEntry, { kind: "event" }>;

const event = (seq: number, extra: Partial<Event> = {}): Event => ({ kind: "event", stamp: { seq, by: ME }, at, event: { kind: "draft_made" }, text: `text of ${seq}`, ...extra });
const summary = (seq: number): DirectorThreadEntry => ({
  kind: "summary",
  stamp: { seq, by: ME },
  at,
  text: "Two drafts went out this week.",
  learnings: [{ project: "p1", project_name: "foundry", text: "Name the port in the answer.", events: ["The port was missing."], saved: false }],
});

const threadOf = (...entries: DirectorThreadEntry[]): Routes => ({ "GET /api/director/thread": () => json(200, { entries, paused: false } satisfies DirectorThreadList) });
const workIs = (status: number, body: DirectorWorkShown | { error: string; reason?: string }): Routes => ({ "POST /api/machines/:id/director/work": () => json(status, body) });

async function openPage(routes: Routes, fleet: Parameters<typeof DirectorPage>[0]["machines"] = machines) {
  const daemon = fakeDaemon(routes);
  const view = await renderApp(<DirectorPage machines={fleet} connected />, "/director");
  return { ...daemon, ...view };
}

const said = (seq: number, id: string, text: string): DirectorThreadEntry => ({ kind: "message", stamp: { seq, by: ME }, at, id, text });
const replyTo = (seq: number, id: string, text: string, answer: { state: "answered"; text: string } | { state: "failed"; reason: string }): DirectorThreadEntry => ({ kind: "reply", stamp: { seq, by: ME }, at, message: id, asked: text, ...answer });
const threadIs = (list: Partial<DirectorThreadList>): Routes => ({ "GET /api/director/thread": () => json(200, { entries: [], paused: false, ...list } satisfies DirectorThreadList) });
const sentAs = (id: string): Routes => ({ "POST /api/director/messages": () => json(200, { id }) });
const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message to the Director" });
const type = (text: string) => fireEvent.change(box(), { target: { value: text } });
const send = () => screen.getByRole<HTMLButtonElement>("button", { name: "Send" });
const posted = (reads: { method: string; url: string; body?: unknown }[]) => reads.filter((read) => read.method === "POST");

const entries = async () => (await screen.findAllByRole("listitem")).map((item) => item.textContent ?? "");
const showWork = async () => fireEvent.click(await screen.findByRole("button", { name: "Show work" }));

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("DirectorPage thread", () => {
  it("shows the entries in the order the daemon answers, a summary in its place, whatever their dates say", async () => {
    await openPage(threadOf(event(1, { at: "2026-12-22T09:05:00Z" }), summary(2), event(3, { at: "2026-12-19T09:05:00Z" })));
    const shown = (await screen.findAllByRole("article")).map((item) => item.textContent ?? "");
    expect(shown).toHaveLength(3);
    expect(shown[0]).toContain("text of 1");
    expect(shown[1]).toContain("Summary");
    expect(shown[1]).toContain("Two drafts went out this week.");
    expect(shown[2]).toContain("text of 3");
    expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("Director");
  });

  it("names each entry's project, issue, run and date when it has them, and none when it does not", async () => {
    await openPage(threadOf(event(1, { project: "p1", project_name: "foundry", issue: 1992, run: "acme__foundry__1992__2" }), event(2)));
    const [first, second] = await screen.findAllByRole("listitem");
    expect(within(first).getByText("foundry")).toBeDefined();
    expect(within(first).getByText("#1992")).toBeDefined();
    expect(within(first).getByText("run 2")).toBeDefined();
    expect(first.querySelector("time")?.getAttribute("datetime")).toBe(at);
    expect(first.querySelector("time")?.textContent).toMatch(/20 Dec 2026/);
    expect(second.textContent).not.toMatch(/foundry|#|run/);
  });

  it("names a project that was removed, and a run whose id does not read, without losing the entry", async () => {
    await openPage(threadOf(event(1, { project: "p9", run: "odd", at: "once" })));
    const [only] = await screen.findAllByRole("listitem");
    expect(within(only).getByText("a removed project")).toBeDefined();
    expect(within(only).getByText("run odd")).toBeDefined();
    expect(within(only).getByText("once")).toBeDefined();
  });

  it.each([
    [{ kind: "draft_made" }, "Draft made"],
    [{ kind: "draft_edited" }, "Draft edited"],
    [{ kind: "draft_sent" }, "Draft sent"],
    [{ kind: "draft_left" }, "Draft left"],
    [{ kind: "draft_refused" }, "Draft refused"],
    [{ kind: "ruling_asked" }, "Ruling asked"],
    [{ kind: "ruling_saved" }, "Ruling saved"],
    [{ kind: "ruling_ended" }, "Ruling ended"],
    [{ kind: "ruling_ended", answer: "before_post" }, "Ruling ended: stopped before any post"],
    [{ kind: "ruling_ended", answer: "posting" }, "Ruling ended: a post had already begun"],
    [{ kind: "ruling_ended", answer: "finished" }, "Ruling ended: finished"],
    [{ kind: "ruling_ended", answer: "unknown" }, "Ruling ended"],
    [{ kind: "conversation_rebuilt", reason: "Claude Code compacted it" }, "Conversation rebuilt: Claude Code compacted it"],
    [{ kind: "unknown" }, "An event a newer Foundry wrote"],
  ] satisfies [Event["event"], string][])("says what happened for %j", async (what, words) => {
    await openPage(threadOf(event(1, { event: what })));
    expect((await screen.findByRole("heading", { level: 2 })).textContent).toBe(words);
  });

  it("shows a reply with the message it answers, a failed one with its reason, and one it cannot read", async () => {
    const reply = { kind: "reply", at, message: asked, asked: "Why was 12 refused?" } as const;
    await openPage(
      threadOf(
        { kind: "message", stamp: { seq: 1, by: ME }, at, id: asked, text: "Why was 12 refused?" },
        { ...reply, stamp: { seq: 2, by: ME }, state: "answered", text: "It named no port." },
        { ...reply, stamp: { seq: 3, by: ME }, state: "failed", reason: "no slot was free" },
        { ...reply, stamp: { seq: 4, by: ME }, state: "unknown" },
      ),
    );
    const [message, answered, failed, unknown] = await screen.findAllByRole("listitem");
    expect(message.textContent).toContain("Message to the Director");
    expect(within(answered).getByText("Why was 12 refused?").tagName).toBe("BLOCKQUOTE");
    expect(within(answered).getByText("It named no port.")).toBeDefined();
    expect(within(failed).getByText("The reply failed: no slot was free")).toBeDefined();
    expect(within(unknown).getByText("A newer Foundry wrote this reply, and this one cannot read it.")).toBeDefined();
  });

  it("says Director and never arbiter", async () => {
    const { container } = await openPage(threadOf(event(1, { event: { kind: "ruling_saved" } }), summary(2)));
    await entries();
    expect(container.textContent).not.toMatch(/arbiter/i);
  });

  it("says when the thread is empty", async () => {
    await openPage(threadOf());
    expect(await screen.findByText("Nothing here yet. The Director's drafts and rulings show here as they happen.")).toBeDefined();
    expect(screen.queryByRole("list")).toBeNull();
  });

  it("says why the thread could not be read, and does not call it empty", async () => {
    await openPage({ "GET /api/director/thread": () => json(500, { error: "the store is locked" }) });
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the Director's thread: the store is locked.");
    expect(screen.queryByText(/Nothing here yet/)).toBeNull();
  });

  it("reads the thread again every 30 seconds, and keeps the entries it has when a read fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { answer } = await openPage(threadOf(event(1)));
    await screen.findByText("text of 1");
    answer("GET /api/director/thread", () => json(200, { entries: [event(1), event(2)], paused: false } satisfies DirectorThreadList));
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect(await screen.findByText("text of 2")).toBeDefined();
    answer("GET /api/director/thread", () => json(500, { error: "the store is locked" }));
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect((await screen.findByRole("alert")).textContent).toContain("the store is locked");
    expect(screen.getByText("text of 2")).toBeDefined();
  });

  it.each([{}, { entries: null }, { entries: { 0: event(9) } }])("says the thread could not be read when the answer holds no list of entries, as in %j, and keeps the ones it has", async (odd) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { answer } = await openPage(threadOf(event(1)));
    await screen.findByText("text of 1");
    answer("GET /api/director/thread", () => json(200, odd));
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the Director's thread: the answer was not a thread.");
    expect(screen.getByText("text of 1")).toBeDefined();
    expect(screen.queryByText(/Nothing here yet/)).toBeNull();
  });
});

describe("DirectorPage work", () => {
  it("offers work only on an entry that has some, and asks for none until a person does", async () => {
    const { reads } = await openPage(threadOf(event(1), event(2, { work: OTHER })));
    const [without, having] = await screen.findAllByRole("listitem");
    expect(within(without).queryByRole("button")).toBeNull();
    expect(within(having).getByRole("button", { name: "Show work" }).getAttribute("aria-expanded")).toBe("false");
    expect(reads.filter((read) => read.method === "POST")).toEqual([]);
  });

  it("offers a reply's work when the reply has some, and asks for it by the reply's own stamp", async () => {
    const reply = { kind: "reply", at, message: asked, asked: "Why was 12 refused?" } as const;
    const { reads } = await openPage({
      ...threadOf(
        { ...reply, stamp: { seq: 2, by: ME }, state: "answered", text: "It named no port." },
        { ...reply, stamp: { seq: 3, by: ME }, state: "answered", text: "It named no host.", work: OTHER },
        { ...reply, stamp: { seq: 4, by: ME }, state: "failed", reason: "no slot was free", work: OTHER },
      ),
      ...workIs(200, { state: "kept", steps: [{ kind: "call", line: "Read docs/specs/P1-core.md" }] }),
    });
    const [without, answered, failed] = await screen.findAllByRole("listitem");
    expect(within(without).queryByRole("button")).toBeNull();
    expect(within(failed).getByRole("button", { name: "Show work" })).toBeDefined();
    fireEvent.click(within(answered).getByRole("button", { name: "Show work" }));
    expect(await within(answered).findByText("Read docs/specs/P1-core.md")).toBeDefined();
    expect(within(failed).queryByRole("region", { name: "Work" })).toBeNull();
    expect(reads.filter((read) => read.method === "POST")).toEqual([{ url: `/api/machines/${OTHER}/director/work`, method: "POST", body: { stamp: { seq: 3, by: ME } } }]);
  });

  it("asks the machine that ran the session by the entry's stamp, and shows what it wrote, a line for each tool call, and the reasoning line", async () => {
    const { reads } = await openPage({
      ...threadOf(event(7, { work: OTHER })),
      ...workIs(200, { state: "kept", steps: [{ kind: "said", text: "I will read the spec." }, { kind: "call", line: "Read docs/specs/P1-core.md" }, { kind: "call", line: "Grep DIRECTOR" }] }),
    });
    await showWork();
    await screen.findByText("I will read the spec.");
    const work = screen.getByRole("region", { name: "Work" });
    expect([...work.querySelectorAll("p")].map((line) => line.textContent)).toEqual(["I will read the spec.", "Read docs/specs/P1-core.md", "Grep DIRECTOR", REASONING]);
    expect(reads.filter((read) => read.method === "POST")).toEqual([{ url: `/api/machines/${OTHER}/director/work`, method: "POST", body: { stamp: { seq: 7, by: ME } } }]);
  });

  it("says so when the session wrote nothing, with the reasoning line", async () => {
    await openPage({ ...threadOf(event(1, { work: OTHER })), ...workIs(200, { state: "kept", steps: [] }) });
    await showWork();
    expect(await screen.findByText("The session wrote nothing and called no tool.")).toBeDefined();
    expect(screen.getByText(REASONING)).toBeDefined();
  });

  it("says the work is no longer kept when the machine answers that the file is gone", async () => {
    await openPage({ ...threadOf(event(1, { work: OTHER })), ...workIs(200, { state: "gone" }) });
    await showWork();
    expect(await screen.findByText("This work is no longer kept.")).toBeDefined();
    expect(screen.queryByText(REASONING)).toBeNull();
  });

  it.each(["laptop is offline", "the link to laptop is down", `machine ${OTHER} is not in the machine list`])("says the machine is offline when the carry answers %s", async (error) => {
    await openPage({ ...threadOf(event(1, { work: OTHER })), ...workIs(503, { error, reason: "offline" }) });
    await showWork();
    expect(await screen.findByText("This work is on laptop, which is offline.")).toBeDefined();
  });

  it("says offline of a machine the fleet no longer lists, without its id", async () => {
    await openPage({ ...threadOf(event(1, { work: "machine-9" })), ...workIs(503, { error: "machine machine-9 is not in the machine list", reason: "offline" }) });
    await showWork();
    expect(await screen.findByText("This work is on a machine that is offline.")).toBeDefined();
  });

  it("does not call a machine offline when it runs an older Foundry or the read failed", async () => {
    const { answer } = await openPage({ ...threadOf(event(1, { work: OTHER })), ...workIs(503, { error: "laptop runs an older Foundry, which cannot take this call" }) });
    await showWork();
    expect((await screen.findByRole("alert")).textContent).toBe("Could not show this work: laptop runs an older Foundry, which cannot take this call.");
    answer("POST /api/machines/:id/director/work", () => json(504, { error: "the link to laptop went down before it answered" }));
    fireEvent.click(screen.getByRole("button", { name: "Hide work" }));
    await showWork();
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("went down before it answered"));
    expect(screen.queryByText(/which is offline/)).toBeNull();
  });

  it("says the machine needs an update when it does not carry the call", async () => {
    const { answer } = await openPage({ ...threadOf(event(1, { work: OTHER }), event(2, { work: "machine-9" })), ...workIs(400, { error: "the other machine does not take this request", reason: "not_carried" }) });
    const [known, unlisted] = await screen.findAllByRole("listitem");
    fireEvent.click(within(known).getByRole("button", { name: "Show work" }));
    expect(await screen.findByText("This work is on laptop, which runs an older Foundry. Update it to see this work.")).toBeDefined();
    fireEvent.click(within(unlisted).getByRole("button", { name: "Show work" }));
    expect(await screen.findByText("This work is on a machine that runs an older Foundry. Update it to see this work.")).toBeDefined();
    expect(screen.queryByRole("alert")).toBeNull();
    answer("POST /api/machines/:id/director/work", () => json(400, { error: "the body is wrong", reason: "bad_stamp" }));
    fireEvent.click(within(unlisted).getByRole("button", { name: "Hide work" }));
    fireEvent.click(within(unlisted).getByRole("button", { name: "Show work" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Could not show this work: the body is wrong.");
  });

  it.each([{}, { state: "kept" }, { state: "kept", steps: "none" }, { state: "later", steps: [] }])("says the work could not be shown when the answer is not work, as in %j", async (odd) => {
    await openPage({ ...threadOf(event(1, { work: OTHER })), "POST /api/machines/:id/director/work": () => json(200, odd) });
    await showWork();
    expect((await screen.findByRole("alert")).textContent).toBe("Could not show this work: the answer was not a session's work.");
    expect(screen.queryByText(REASONING)).toBeNull();
  });

  it.each([
    ["is not work", () => json(200, {})],
    ["says an older Foundry runs there now", () => json(400, { error: "laptop runs an older Foundry", reason: "not_carried" })],
  ])("keeps the work it has read when a later answer %s", async (_, later) => {
    const { answer, client } = await openPage({ ...threadOf(event(1, { work: OTHER })), ...workIs(200, { state: "kept", steps: [{ kind: "said", text: "I will read the spec." }] }) });
    await showWork();
    await screen.findByText("I will read the spec.");
    answer("POST /api/machines/:id/director/work", later);
    fireEvent.click(screen.getByRole("button", { name: "Hide work" }));
    await showWork();
    await waitFor(() => expect(client.getQueryCache().find({ queryKey: ["director-work"], exact: false })?.state.status).toBe("error"));
    expect(screen.getByText("I will read the spec.")).toBeDefined();
  });

  it("shows one entry's work at a time, and hides it again", async () => {
    await openPage({ ...threadOf(event(1, { work: OTHER }), event(1, { stamp: { seq: 1, by: OTHER }, work: ME })), "POST /api/machines/:id/director/work": (_, url) => json(200, { state: "kept", steps: [{ kind: "said", text: `from ${url}` }] } satisfies DirectorWorkShown) });
    const [first, second] = await screen.findAllByRole("listitem");
    fireEvent.click(within(first).getByRole("button"));
    expect(await within(first).findByText(`from /api/machines/${OTHER}/director/work`)).toBeDefined();
    fireEvent.click(within(second).getByRole("button"));
    expect(await within(second).findByText(`from /api/machines/${ME}/director/work`)).toBeDefined();
    expect(screen.getAllByRole("region", { name: "Work" })).toHaveLength(1);
    fireEvent.click(within(second).getByRole("button", { name: "Hide work" }));
    expect(screen.queryByRole("region", { name: "Work" })).toBeNull();
  });

  it("keeps the work it has read when it is opened again and the machine has gone offline", async () => {
    const { answer, client } = await openPage({ ...threadOf(event(1, { work: OTHER })), ...workIs(200, { state: "kept", steps: [{ kind: "said", text: "I will read the spec." }] }) });
    await showWork();
    await screen.findByText("I will read the spec.");
    answer("POST /api/machines/:id/director/work", () => json(503, { error: "laptop is offline", reason: "offline" }));
    fireEvent.click(screen.getByRole("button", { name: "Hide work" }));
    await showWork();
    await waitFor(() => expect(client.getQueryCache().find({ queryKey: ["director-work"], exact: false })?.state.status).toBe("error"));
    expect(screen.getByText("I will read the spec.")).toBeDefined();
    expect(screen.queryByText(/which is offline/)).toBeNull();
  });

  it("stops asking when the work is hidden before it arrives", async () => {
    let asked: AbortSignal | null | undefined;
    await openPage({
      ...threadOf(event(1, { work: OTHER })),
      "POST /api/machines/:id/director/work": (init) => {
        asked = init.signal;
        return new Promise<Response>(() => {});
      },
    });
    await showWork();
    expect(await screen.findByText("Reading the work…")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Hide work" }));
    await waitFor(() => expect(asked?.aborted).toBe(true));
  });
});

describe("DirectorPage conversation", () => {
  const again = "7c1d0c5e-2b7f-4f0e-8f43-0a4b8e0f6a11";

  it("sends what a person writes, empties the box and reads the thread again", async () => {
    const { reads, answer } = await openPage({ ...threadOf(event(1)), ...sentAs(asked) });
    await screen.findByText("text of 1");
    expect(screen.getByText("The Director answers and acts here. It never merges or changes settings.")).toBeDefined();
    expect(send().disabled).toBe(true);
    type("Why was 12 refused?");
    answer("GET /api/director/thread", threadOf(event(1), said(2, asked, "Why was 12 refused?"))["GET /api/director/thread"]);
    fireEvent.click(send());
    expect(await screen.findByRole("heading", { level: 2, name: "Message to the Director" })).toBeDefined();
    expect(posted(reads)).toEqual([{ url: "/api/director/messages", method: "POST", body: { text: "Why was 12 refused?" } }]);
    expect(box().value).toBe("");
  });

  it("puts the box under the thread", async () => {
    await openPage(threadOf(event(1)));
    const list = await screen.findByRole("list");
    expect(list.compareDocumentPosition(box()) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it.each(["{Meta}", "{Control}"])("sends on %s and Enter, and only a new line on Enter alone", async (held) => {
    const { reads } = await openPage({ ...threadOf(), ...sentAs(asked) });
    type("Why?");
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(posted(reads)).toEqual([]);
    fireEvent.keyDown(box(), { key: "Enter", metaKey: held === "{Meta}", ctrlKey: held === "{Control}" });
    await waitFor(() => expect(posted(reads)).toHaveLength(1));
  });

  it("does not send a blank message", async () => {
    const { reads } = await openPage({ ...threadOf(), ...sentAs(asked) });
    type("  \n ");
    expect(send().disabled).toBe(true);
    fireEvent.keyDown(box(), { key: "Enter", metaKey: true });
    expect(posted(reads)).toEqual([]);
  });

  it("takes 8,000 characters, counted as the daemon counts them, and says so past that without sending or cutting", async () => {
    const { reads } = await openPage({ ...threadOf(), ...sentAs(asked) });
    type("\u{1F44D}".repeat(8000));
    expect(send().disabled).toBe(false);
    expect(screen.queryByText(/at most 8,000 characters/)).toBeNull();
    type("x".repeat(8001));
    expect(screen.getByText("A message is at most 8,000 characters. This one has 8,001.")).toBeDefined();
    expect(send().disabled).toBe(true);
    expect(box().getAttribute("aria-invalid")).toBe("true");
    fireEvent.keyDown(box(), { key: "Enter", ctrlKey: true });
    expect(posted(reads)).toEqual([]);
    expect(box().value).toHaveLength(8001);
  });

  it("says the Director cannot be reached and keeps the text in the box, until it is sent", async () => {
    const { answer } = await openPage({ ...threadOf(), "POST /api/director/messages": () => json(503, { error: "The Director cannot be reached. Your message was not sent" }) });
    type("Why was 12 refused?");
    fireEvent.click(send());
    expect((await screen.findByRole("alert")).textContent).toBe("The Director cannot be reached. Your message was not sent");
    expect(box().value).toBe("Why was 12 refused?");
    answer("POST /api/director/messages", () => json(200, { id: asked }));
    fireEvent.click(send());
    await waitFor(() => expect(box().value).toBe(""));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps what a person types while the message before it is on its way, and sends that one once", async () => {
    let done: (answer: Response) => void = () => {};
    const { reads } = await openPage({ ...threadOf(), "POST /api/director/messages": () => new Promise<Response>((resolve) => (done = resolve)) });
    type("First");
    fireEvent.click(send());
    await waitFor(() => expect(send().disabled).toBe(true));
    fireEvent.keyDown(box(), { key: "Enter", metaKey: true });
    type("First and more");
    await act(async () => done(json(200, { id: asked })));
    await waitFor(() => expect(send().disabled).toBe(false));
    expect(box().value).toBe("First and more");
    expect(posted(reads)).toHaveLength(1);
  });

  it("says the Director is replying on the message being answered, and that a later one waits", async () => {
    await openPage(threadIs({ entries: [said(1, asked, "Why?"), said(2, again, "And then?")], replying: asked }));
    const [first, second] = await screen.findAllByRole("listitem");
    expect(within(first).getByText("The Director is replying")).toBeDefined();
    expect(within(second).getByText("Waiting for a reply")).toBeDefined();
    expect(within(second).queryByText("The Director is replying")).toBeNull();
  });

  it("says why a message waits when no machine can take it, and says neither once it is settled", async () => {
    await openPage(
      threadIs({
        entries: [said(1, asked, "Why?"), replyTo(2, asked, "Why?", { state: "failed", reason: "no reply in 10 minutes" }), said(3, again, "And then?")],
        held: "every machine that can take it is paused",
      }),
    );
    const [settled, , waiting] = await screen.findAllByRole("listitem");
    expect(settled.textContent).not.toMatch(/Waiting|replying/);
    expect(within(waiting).getByText("Waiting for a reply: every machine that can take it is paused")).toBeDefined();
  });

  it("reads the thread every 3 seconds while a message has no reply, and every 30 once it has", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { answer, reads } = await openPage(threadIs({ entries: [said(1, asked, "Why?")], replying: asked }));
    await screen.findByText("The Director is replying");
    answer("GET /api/director/thread", threadIs({ entries: [said(1, asked, "Why?"), replyTo(2, asked, "Why?", { state: "answered", text: "No port." })] })["GET /api/director/thread"]);
    await act(() => vi.advanceTimersByTimeAsync(3000));
    expect(await screen.findByText("No port.")).toBeDefined();
    const before = reads.length;
    await act(() => vi.advanceTimersByTimeAsync(20_000));
    expect(reads).toHaveLength(before);
  });

  it("sends a failed reply's message again as a new one, and leaves the failed one as it was", async () => {
    const failed = [said(1, asked, "Why was 12\nrefused?"), replyTo(2, asked, "Why was 12\nrefused?", { state: "failed", reason: "the session exited" })];
    const { reads, answer } = await openPage({ ...threadOf(...failed, said(3, again, "Else?"), replyTo(4, again, "Else?", { state: "answered", text: "No." })), ...sentAs(again) });
    type("half written");
    await screen.findByText("The reply failed: the session exited");
    expect(screen.getAllByRole("button", { name: "Send again" })).toHaveLength(1);
    answer("GET /api/director/thread", threadOf(...failed, said(5, again, "Why was 12\nrefused?"))["GET /api/director/thread"]);
    fireEvent.click(screen.getByRole("button", { name: "Send again" }));
    expect(await screen.findByText("Waiting for a reply")).toBeDefined();
    expect(posted(reads)).toEqual([{ url: "/api/director/messages", method: "POST", body: { text: "Why was 12\nrefused?" } }]);
    expect(screen.getByText("The reply failed: the session exited")).toBeDefined();
    expect(box().value).toBe("half written");
  });

  it("says why a failed reply's message could not be sent again, on that reply", async () => {
    await openPage({ ...threadOf(said(1, asked, "Why?"), replyTo(2, asked, "Why?", { state: "failed", reason: "the session exited" })), "POST /api/director/messages": () => json(503, { error: "The Director cannot be reached. Your message was not sent" }) });
    fireEvent.click(await screen.findByRole("button", { name: "Send again" }));
    const [, failed] = screen.getAllByRole("listitem");
    expect((await within(failed).findByRole("alert")).textContent).toBe("The Director cannot be reached. Your message was not sent");
  });

  it("says the Director is paused and the hand-off waits, only while Run the Director is off, and still takes a message", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { answer } = await openPage(threadIs({ paused: true }));
    const line = "The Director is paused. It still answers here. The hand-off waits until Run the Director is on.";
    expect(await screen.findByText(line)).toBeDefined();
    type("Why?");
    expect(send().disabled).toBe(false);
    answer("GET /api/director/thread", threadIs({})["GET /api/director/thread"]);
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    await waitFor(() => expect(screen.queryByText(line)).toBeNull());
  });

  it("shows the proposed learnings on the newest summary only, wherever it stands in the thread", async () => {
    await openPage(threadOf(summary(1), summary(2), event(3)));
    await screen.findByText("text of 3");
    const shown = screen.getAllByRole("article");
    expect(within(shown[0]).queryByText("Name the port in the answer.")).toBeNull();
    expect(within(shown[1]).getByText("Name the port in the answer.")).toBeDefined();
    expect(within(shown[1]).getByText("The port was missing.")).toBeDefined();
    expect(screen.getAllByRole("region", { name: "Proposed learnings" })).toHaveLength(1);
  });

  it("links to the conversation's terminal when there is one, and to none when there is not", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { answer } = await openPage(threadIs({ conversation: { machine: OTHER, workspace: "w1", terminal: "t1", session: "s1" } }));
    expect((await screen.findByRole("link", { name: "Open the conversation's terminal" })).getAttribute("href")).toBe("/terminals/t1");
    answer("GET /api/director/thread", threadIs({})["GET /api/director/thread"]);
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    await waitFor(() => expect(screen.queryByRole("link")).toBeNull());
  });
});

describe("directorWork", () => {
  it("gives up after 30 seconds, before the daemon's own carry does, and says so", async () => {
    vi.useFakeTimers();
    fakeDaemon({ "POST /api/machines/:id/director/work": (init) => new Promise((_, reject) => init.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")))) });
    const said = directorWork(OTHER, { seq: 1, by: ME }).catch((error: Error) => error.message);
    await act(() => vi.advanceTimersByTimeAsync(29_999));
    expect(vi.getTimerCount()).toBe(1);
    await act(() => vi.advanceTimersByTimeAsync(1));
    expect(await said).toBe("no answer in 30 s");
  });

  it("leaves no timer behind once it is answered", async () => {
    vi.useFakeTimers();
    fakeDaemon({ "POST /api/machines/:id/director/work": () => json(200, { state: "gone" }) });
    expect(await directorWork(OTHER, { seq: 1, by: ME })).toEqual({ state: "gone" });
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("DirectorPage reply formatting", () => {
  const marked = "Is **12** `held`?\n- one";

  it("shows an answered reply's bold, code, lists, headings and paragraphs as elements, with no marker characters left", async () => {
    const text = "# What waits on you\n\nTwo runs wait on **you**:\n- **#12** needs `cargo fmt`\n- **#14** is stuck\n\n1. Answer #12\n2. Retry #14\n\nThat is all.";
    await openPage(threadOf(said(1, asked, "What waits on me?"), replyTo(2, asked, "What waits on me?", { state: "answered", text })));
    const answered = (await screen.findAllByRole("article"))[1];
    expect(within(answered).getByRole("heading", { level: 3 }).textContent).toBe("What waits on you");
    expect(Array.from(answered.querySelectorAll("strong")).map((element) => element.textContent)).toEqual(["you", "#12", "#14"]);
    expect(Array.from(answered.querySelectorAll("code")).map((element) => element.textContent)).toEqual(["cargo fmt"]);
    expect(Array.from(answered.querySelectorAll("ul > li")).map((element) => element.textContent)).toEqual(["#12 needs cargo fmt", "#14 is stuck"]);
    expect(Array.from(answered.querySelectorAll("ol > li")).map((element) => element.textContent)).toEqual(["Answer #12", "Retry #14"]);
    expect(Array.from(answered.querySelectorAll("p")).map((element) => element.textContent)).toEqual(["Two runs wait on you:", "That is all."]);
    const reply = answered.querySelector("blockquote")?.nextElementSibling;
    expect(reply?.textContent).not.toMatch(/\*\*|`/);
    for (const block of Array.from(reply?.querySelectorAll("p, h3, li") ?? [])) expect(block.textContent).not.toMatch(/^(#+ |- |\d+\. )/m);
  });

  it("shows HTML, a javascript link and an unclosed bold in a reply as the text the Director wrote, with no element made from them", async () => {
    const text = "See <img src=x onerror=alert(1)> and [a](javascript:alert(1)) and **unclosed";
    await openPage(threadOf(replyTo(2, asked, "Why?", { state: "answered", text })));
    const answered = await screen.findByRole("article");
    expect(answered.querySelectorAll("img, a, script, strong")).toHaveLength(0);
    expect(within(answered).getByText(text)).toBeDefined();
  });

  it("shows a person's message, the quoted question, event text and a failed reply's reason exactly as typed", async () => {
    await openPage(
      threadOf(
        said(1, asked, marked),
        replyTo(2, asked, marked, { state: "answered", text: "Plain." }),
        replyTo(3, asked, marked, { state: "failed", reason: "**no** `slot`" }),
        event(4, { text: marked }),
      ),
    );
    const [message, answered, failed, happened] = await screen.findAllByRole("article");
    expect(within(message).getByText(marked, { normalizer: (shown) => shown })).toBeDefined();
    expect(within(answered).getByText(marked, { normalizer: (shown) => shown }).tagName).toBe("BLOCKQUOTE");
    expect(within(failed).getByText("The reply failed: **no** `slot`")).toBeDefined();
    expect(within(happened).getByText(marked, { normalizer: (shown) => shown })).toBeDefined();
    for (const article of [message, failed, happened]) expect(article.querySelectorAll("strong, code, ul, ol")).toHaveLength(0);
    expect(answered.querySelector("blockquote")?.querySelectorAll("strong, code, ul, ol")).toHaveLength(0);
  });
});

describe("DirectorPage actions", () => {
  const run = (issue: number, attempt = 1) => `acme__foundry__${issue}__${attempt}`;
  const acted = (extra: Pick<DirectorReplyEntry, "actions" | "left" | "follow_up">, seq = 2): DirectorThreadEntry => ({ ...replyTo(seq, asked, "Unblock them.", { state: "answered", text: `Reply ${seq}.` }), ...extra }) as DirectorThreadEntry;
  const lines = async () => within(await screen.findByRole("list", { name: "Actions" })).getAllByRole("listitem");

  it("shows each action under the reply with what it did, its link and its state, in the reply's order", async () => {
    await openPage(
      threadOf(
        said(1, asked, "Unblock them."),
        acted({
          actions: [
            { act: { do: "retry", run: run(12, 2) }, state: "done" },
            { act: { do: "resume", run: run(13), message: "Use port 7000." }, state: "asked" },
            { act: { do: "answer", run: run(14), answers: [{ id: "F1", kind: "fix", text: "Bound the loop." }] }, state: "refused", reason: "The question is closed." },
            { act: { do: "stop", run: run(15) }, state: "unknown", reason: "The machine did not answer." },
            { act: { do: "label", repo: "acme/foundry", issue: 16, label: "factory:ready" }, state: "done" },
          ],
        }),
      ),
    );
    const shown = await lines();
    expect(shown.map((line) => line.textContent)).toEqual([
      "Retryacme/foundry#12, run 2Done",
      "Resumeacme/foundry#13, run 1DoingUse port 7000.",
      "Send answeracme/foundry#14, run 1Refused: The question is closed.F1: Bound the loop.",
      "Stopacme/foundry#15, run 1Not known: The machine did not answer.",
      "Label factory:readyacme/foundry#16Done",
    ]);
    const links = shown.map((line) => within(line).getByRole("link").getAttribute("href"));
    expect(links[0]).toBe(`/?card=${run(12, 2)}`);
    expect(links[4]).toBe("https://github.com/acme/foundry/issues/16");
  });

  it("shows a message to a session with a link to its terminal, what was sent, and the session's answer", async () => {
    const [live, gone] = ["5b1f0c7e-0000-4000-8000-000000000001", "7c2a1d8f-0000-4000-8000-000000000002"];
    await openPage(
      threadOf(
        said(1, asked, "Ask them."),
        acted({
          actions: [
            { act: { do: "message", session: live, text: "Which port?", answer: true }, result: "Port **7000**.\n\nIt is `free`.", state: "done" },
            { act: { do: "message", session: gone, text: "Go on." }, state: "refused", reason: "No live session has that id." },
          ],
        }),
      ),
      [{ id: OTHER, name: "laptop", workspaces: [{ sessions: [{ id: live, name: "Fix the port", terminal: "t9" }] }] }],
    );
    const shown = await lines();
    expect(shown.map((line) => line.textContent)).toEqual(["Message a sessionFix the portDoneWhich port?Port 7000.It is free.", "Message a session7c2a1d8fRefused: No live session has that id.Go on."]);
    expect(within(shown[0]).getByRole("link").getAttribute("href")).toBe("/terminals/t9");
    const answer = within(shown[0]).getByRole("blockquote", { name: "The session's answer" });
    expect(answer.querySelector("strong")?.textContent).toBe("7000");
    expect(answer.querySelector("code")?.textContent).toBe("free");
    expect(within(shown[1]).queryByRole("link")).toBeNull();
    expect(within(shown[1]).queryByRole("blockquote")).toBeNull();
  });

  it("shows a comment's text, and a close's reason with the issues it named and released as links", async () => {
    const close = (issue: number) => ({ do: "close", repo: "acme/foundry", issue }) as const;
    await openPage(
      threadOf(
        said(1, asked, "Close the older one."),
        acted({
          actions: [
            { act: { do: "comment", repo: "acme/foundry", issue: 12, text: "Use the old name." }, state: "done" },
            { act: { ...close(13), reason: "duplicate", other: "acme/foundry#9" }, state: "done", releases: ["acme/foundry#20", "acme/web#21", "acme/web ISS-3"] },
            { act: { ...close(14), reason: "replaced", other: "acme/web#4", why: "It does both." }, state: "refused", reason: "A run of the issue is live." },
            { act: { ...close(15), reason: "not_needed", why: "The page is gone." }, state: "asked" },
            { act: { ...close(16), reason: "other", why: "A later word." }, state: "done" },
          ],
        }),
      ),
    );
    const shown = await lines();
    expect(shown.map((line) => line.textContent)).toEqual([
      "Comment onacme/foundry#12DoneUse the old name.",
      "Closeacme/foundry#13Doneduplicate of acme/foundry#9It was blocking acme/foundry#20, acme/web#21, acme/web ISS-3",
      "Closeacme/foundry#14Refused: A run of the issue is live.replaced by acme/web#4It does both.",
      "Closeacme/foundry#15Doingnot neededThe page is gone.",
      "Closeacme/foundry#16DoneA later word.",
    ]);
    const links = (at: number) =>
      within(shown[at])
        .getAllByRole("link")
        .map((link) => link.getAttribute("href"));
    expect(links(0)).toEqual(["https://github.com/acme/foundry/issues/12"]);
    expect(links(1)).toEqual(["foundry/issues/13", "foundry/issues/9", "foundry/issues/20", "web/issues/21"].map((path) => `https://github.com/acme/${path}`));
  });

  it("shows a note to the merge queue with its project, its words and the Release Manager's whole reply", async () => {
    const note = { do: "queue_note" as const, repo: "acme/foundry", note: "#5 first, please." };
    const reply = `#5 is first now.\n${"It was ready. ".repeat(30)}Done.`;
    await openPage(
      threadOf(
        said(1, asked, "Ask for #5 first."),
        acted({
          actions: [
            { act: note, state: "done", result: reply },
            { act: note, state: "unknown", reason: "The Release Manager did not reply to the note." },
          ],
        }),
      ),
    );
    const shown = await lines();
    expect(shown.map((line) => line.textContent)).toEqual([
      `Note to the merge queueacme/foundryDone#5 first, please.Release Manager: ${reply}`,
      "Note to the merge queueacme/foundryNot known: The Release Manager did not reply to the note.#5 first, please.",
    ]);
    expect(within(shown[0]).getByText(/^Release Manager:/).className).not.toContain("line-clamp");
  });

  it("names an issue with a prefixed key by that key, with no link to GitHub", async () => {
    await openPage(
      threadOf(
        said(1, asked, "Unblock them."),
        acted({
          actions: [
            { act: { do: "label", repo: "acme/foundry", issue: "ISS-16", label: "factory:ready" }, state: "done" },
            { act: { do: "stop", run: "acme__foundry__ISS-17__1" }, state: "done" },
          ],
        }),
      ),
    );
    const shown = await lines();
    expect(shown.map((line) => line.textContent)).toEqual(["Label factory:readyacme/foundry ISS-16Done", "Stopacme/foundry ISS-17, run 1Done"]);
    expect(within(shown[0]).queryByRole("link")).toBeNull();
  });

  it("names an action it was not given, and one a newer Foundry wrote, with no link", async () => {
    await openPage(
      threadOf(
        said(1, asked, "Unblock them."),
        acted({
          actions: [
            { act: { do: "not_taken", name: "merge", reason: "The Director has no such action." }, state: "refused", reason: "The Director has no such action." },
            { act: { do: "unknown" }, state: "later" },
          ],
        }),
      ),
    );
    const shown = await lines();
    expect(shown.map((line) => line.textContent)).toEqual(["mergeRefused: The Director has no such action.", "An action a newer Foundry wroteNot known: a newer Foundry wrote the result"]);
    expect(shown.flatMap((line) => within(line).queryAllByRole("link"))).toEqual([]);
  });

  it.each([
    [1, "The Director does the first 20 actions of a message. 1 action is left."],
    [5, "The Director does the first 20 actions of a message. 5 actions are left."],
  ])("says how many are left past the first 20: %i", async (left, words) => {
    await openPage(threadOf(said(1, asked, "Unblock them."), acted({ actions: [{ act: { do: "stop", run: run(12) }, state: "done" }], left })));
    expect(await screen.findByText(words)).toBeDefined();
  });

  it("shows no actions and nothing left under a reply that had none", async () => {
    await openPage(threadOf(said(1, asked, "Unblock them."), acted({})));
    await screen.findByText("Reply 2.");
    expect(screen.queryByRole("list", { name: "Actions" })).toBeNull();
    expect(screen.queryByText(/left\.$/)).toBeNull();
  });

  it("titles the turn that says what the actions did as its own reply", async () => {
    await openPage(threadOf(said(1, asked, "Unblock them."), acted({}), acted({ follow_up: true }, 3)));
    expect((await screen.findAllByRole("heading", { level: 2 })).map((title) => title.textContent)).toEqual(["Message to the Director", "The Director's reply", "What the Director's actions did"]);
  });

  const refused = { act: { do: "stop" as const, run: run(12) }, state: "refused" as const, reason: "It ended." };
  it.each([
    ["an action is being done", [acted({ actions: [{ act: { do: "stop", run: run(12) }, state: "asked" }] })], true],
    ["a refused action waits for the turn that tells it", [acted({ actions: [refused] })], true],
    ["that turn has come", [acted({ actions: [refused] }), acted({ follow_up: true, actions: [refused] }, 3)], false],
    ["every action is done", [acted({ actions: [{ act: { do: "stop", run: run(12) }, state: "done" }] })], false],
  ] satisfies [string, DirectorThreadEntry[], boolean][])("reads the thread every 3 seconds only while something is to come: %s", async (_, replies, fast) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { reads } = await openPage(threadOf(said(1, asked, "Unblock them."), ...replies));
    await screen.findByText("Reply 2.");
    const before = reads.length;
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(reads.length > before).toBe(fast);
  });
});

describe("DirectorPage council", () => {
  const council = {
    do: "council" as const,
    question: "Is #12 still wanted?",
    choices: ["Close it", "Keep it"],
    leaning: 1,
    why: "The page is gone.",
    issues: [{ repo: "acme/foundry", issue: 12 }],
    runs: ["acme__foundry__13__2"],
  };
  const votes = [
    { member: "Member 01", provider: "claude" as const, model: "opus", choice: 1, why: "Nothing uses it." },
    { member: "Member 02", provider: "codex" as const, model: "gpt-5.4", why: "Only they know." },
  ];
  const agreed = { act: council, state: "done" as const, council: { votes: [votes[0]!, { ...votes[1]!, choice: 1 }], decided: 1 } };
  const split = { act: council, state: "refused" as const, reason: "The council did not agree.", council: { votes } };
  const acted = (seq: number, extra: Pick<DirectorReplyEntry, "actions" | "follow_up" | "decision">): DirectorThreadEntry => ({ ...replyTo(seq, asked, "Tidy up.", { state: "answered", text: `Reply ${seq}.` }), ...extra }) as DirectorThreadEntry;
  const asking = async () => within(within(await screen.findByRole("list", { name: "Actions" })).getByRole("listitem", { name: "Ask the council" }));

  it("shows the question, its choices, the Director's leaning and what it is about", async () => {
    await openPage(threadOf(said(1, asked, "Tidy up."), acted(2, { actions: [{ act: council, state: "asked" }] })));
    const line = await asking();
    expect(line.getByText("Is #12 still wanted?")).toBeDefined();
    expect(within(line.getByRole("list", { name: "Choices" })).getAllByRole("listitem").map((choice) => choice.textContent)).toEqual(["1. Close it", "2. Keep it"]);
    expect(line.getByText("The Director leans to: Close it. The page is gone.")).toBeDefined();
    expect(line.getAllByRole("link").map((link) => [link.textContent, link.getAttribute("href")])).toEqual([
      ["acme/foundry#12", "https://github.com/acme/foundry/issues/12"],
      ["acme/foundry#13, run 2", "/?card=acme__foundry__13__2"],
    ]);
    expect(line.queryByRole("list", { name: "Votes" })).toBeNull();
  });

  it("shows each member's model, choice and reason, and what the council decided", async () => {
    await openPage(threadOf(said(1, asked, "Tidy up."), acted(2, { actions: [agreed] })));
    const line = await asking();
    expect(within(line.getByRole("list", { name: "Votes" })).getAllByRole("listitem").map((vote) => vote.textContent)).toEqual(["Member 01Claude · opus1. Close itNothing uses it.", "Member 02Codex · gpt-5.41. Close itOnly they know."]);
    expect(line.getByText("The council decided: 1. Close it")).toBeDefined();
  });

  it("shows a split's choices and reasons, with no decision", async () => {
    await openPage(threadOf(said(1, asked, "Tidy up."), acted(2, { actions: [split] })));
    const line = await asking();
    expect(line.getByText("Refused: The council did not agree.")).toBeDefined();
    expect(within(line.getByRole("list", { name: "Votes" })).getAllByRole("listitem")[1]!.textContent).toBe("Member 02Codex · gpt-5.4The personOnly they know.");
    expect(line.queryByText(/The council decided/)).toBeNull();
  });

  it("gives a comment that was not posted in its own words, not the Release Manager's", async () => {
    const result = "The council's decision was not posted on #12: GitHub did not answer.";
    await openPage(threadOf(said(1, asked, "Tidy up."), acted(2, { actions: [{ ...agreed, result }] })));
    expect((await asking()).getByText(result)).toBeDefined();
    expect(screen.queryByText(/Release Manager/)).toBeNull();
  });

  const other = { ...agreed, act: { ...council, question: "Is #13 still wanted?" } };
  const decision = (seq: number, index: number) => ({ reply: { seq, by: ME }, index });

  it("titles the turn that acts on a decision with its question, and the one that says what it did", async () => {
    const replies = [acted(2, { actions: [agreed, other] }), acted(3, { decision: decision(2, 0) }), acted(4, { decision: decision(2, 1) }), acted(5, { decision: decision(2, 1), follow_up: true }), acted(6, { decision: decision(99, 0) })];
    await openPage(threadOf(said(1, asked, "Tidy up."), ...replies));
    expect((await screen.findAllByRole("heading", { level: 2 })).slice(1).map((title) => title.textContent)).toEqual([
      "The Director's reply",
      "What the Director did with the council's decision on: Is #12 still wanted?",
      "What the Director did with the council's decision on: Is #13 still wanted?",
      "What the Director's actions did",
      "What the Director did with the council's decision",
    ]);
  });

  it.each([
    ["the council has decided and the Director has not acted on it", [acted(2, { actions: [agreed] })], true],
    ["the Director has acted on it", [acted(2, { actions: [agreed] }), acted(3, { decision: decision(2, 0) })], false],
    ["the Director has acted on one of two decisions", [acted(2, { actions: [agreed, other] }), acted(3, { decision: decision(2, 0) })], true],
    ["the Director has acted on both decisions", [acted(2, { actions: [agreed, other] }), acted(3, { decision: decision(2, 0) }), acted(4, { decision: decision(2, 1) })], false],
  ] satisfies [string, DirectorThreadEntry[], boolean][])("reads the thread every 3 seconds only while something is to come: %s", async (_, replies, fast) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const { reads } = await openPage(threadOf(said(1, asked, "Tidy up."), ...replies));
    await screen.findByText("Reply 2.");
    const before = reads.length;
    await act(() => vi.advanceTimersByTimeAsync(7000));
    expect(reads.length > before).toBe(fast);
  });

  describe("a disputed finding the Director was unsure about", () => {
    const ruling = { ...council, question: "Does the finding stand?", choices: ["The finding stands", "The finding is wrong"], leaning: 0, why: "The spec says nothing.", commit: "4f1c2d3e4a5b60718293a4b5c6d7e8f901234567" };
    const saved = (actions: DirectorReplyEntry["actions"]) => threadOf(event(1, { event: { kind: "ruling_saved" }, actions }));

    it("shows the question, each member's model, choice and reason, and the ruling on the event", async () => {
      await openPage(saved([{ ...agreed, act: ruling, council: { votes: [{ ...votes[0]!, choice: 2 }], decided: 2 } }]));
      expect(await screen.findByRole("heading", { name: "Ruling saved" })).toBeDefined();
      const line = await asking();
      expect(line.getByText("Does the finding stand?")).toBeDefined();
      expect(line.getByText("The Director was unsure: The spec says nothing.")).toBeDefined();
      expect(line.queryByText(/leans to/)).toBeNull();
      expect(within(line.getByRole("list", { name: "Votes" })).getByRole("listitem").textContent).toBe("Member 01Claude · opus2. The finding is wrongNothing uses it.");
      expect(line.getByText("The council decided: 2. The finding is wrong")).toBeDefined();
    });

    it.each([
      ["votes", [{ act: ruling, state: "asked" as const }], true],
      ["has decided", [{ ...agreed, act: ruling }], false],
      ["did not agree", [{ ...split, act: ruling }], false],
    ] satisfies [string, NonNullable<DirectorReplyEntry["actions"]>, boolean][])("reads the thread every 3 seconds only while the council %s", async (_, actions, fast) => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      const { reads } = await openPage(saved(actions));
      await asking();
      const before = reads.length;
      await act(() => vi.advanceTimersByTimeAsync(7000));
      expect(reads.length > before).toBe(fast);
    });
  });
});
