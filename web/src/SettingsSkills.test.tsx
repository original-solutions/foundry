import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { LESSONS_SINCE } from "./generated/limits";
import type { HeldLesson } from "./generated/rest";
import type { HubSkill } from "./generated/wire";
import { SettingsSkills } from "./SettingsSkills";
import { settings } from "./test-fixtures";
import { json, pageProps, renderApp } from "./test-utils";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const view = (id: string, name: string, acting = false): MachineView => ({ id, name, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });

const MAC = view("m1", "Mac");
const VPS = view("m2", "VPS");
const PI = view("m3", "Pi");

const hubSkill = (name: string, description = `First line of ${name}\nsecond line`, alias?: string): HubSkill => ({ name, description, ...(alias && { alias }) });

const machineHeld = (extra: Partial<MachineHeld> = {}): MachineHeld => ({ logins: [], skill: false, default: null, gateway: null, vims: null, ...extra });

const withHub = (skills: HubSkill[], extra: Partial<MachineHeld> = {}) => machineHeld({ hub: skills, ...extra });

const held = (n: number, skillName: string, text: string, extra: Partial<HeldLesson> = {}): HeldLesson => ({
  id: n.toString(16).padStart(32, "0"),
  skill: skillName,
  text,
  session: "11111111-1111-4111-8111-111111111111",
  project: "p1",
  project_name: "demo",
  at: Date.UTC(2026, 10, 30, 12),
  exported: false,
  ...extra,
});

type Sent = { url: string; method: string };

function lessonServer(lessons: HeldLesson[]) {
  const sent: Sent[] = [];
  let now = [...lessons];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const method = init.method ?? "GET";
      sent.push({ url, method });
      if (url === "/api/lessons" && method === "GET") return json(200, { lessons: now });
      const removed = /^\/api\/lessons\/([0-9a-f]{32})\/remove$/.exec(url);
      if (removed && method === "POST") {
        now = now.filter((l) => l.id !== removed[1]);
        return new Response(null, { status: 204 });
      }
      throw new Error(`unexpected request ${method} ${url}`);
    }),
  );
  return {
    sent,
    posts: () => sent.filter((s) => s.method === "POST"),
    reads: () => sent.filter((s) => s.method === "GET").length,
  };
}

async function open(heldBy: Record<string, MachineHeld>, machines: MachineView[] = [MAC, VPS]) {
  const state = { ...emptyState, synced: true, settings: settings(), held: heldBy };
  return renderApp(<SettingsSkills {...pageProps({ state, machines })} />);
}

const rowOf = (name: string) => screen.getByRole("listitem", { name });
const shownNames = () => within(screen.getByRole("list", { name: "Library" })).queryAllByRole("listitem").filter((li) => li.hasAttribute("data-skill")).map((li) => li.getAttribute("aria-label"));

describe("SettingsSkills hub rows", () => {
  it("shows one row per hub name across every machine, with the machines that have it", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("review"), hubSkill("lint")]), m2: withHub([hubSkill("lint")]) });
    expect(shownNames()).toEqual(["lint", "review"]);
    expect(rowOf("lint").textContent).toContain("Mac, VPS");
    expect(rowOf("review").textContent).toContain("Mac only");
    expect(rowOf("review").textContent).not.toContain("VPS");
  });

  it("takes the description from the first machine that has one", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("lint", "")]), m2: withHub([hubSkill("lint", "Lints the change")]) });
    expect(rowOf("lint").textContent).toContain("Lints the change");
    cleanup();
    lessonServer([]);
    await open({ m1: withHub([hubSkill("lint", "From the Mac")]), m2: withHub([hubSkill("lint", "From the VPS")]) });
    expect(rowOf("lint").textContent).toContain("From the Mac");
    expect(rowOf("lint").textContent).not.toContain("From the VPS");
  });

  it("shows the first description line until a find is typed", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("alpha")]) });
    expect(rowOf("alpha").textContent).toContain("First line of alpha");
    expect(rowOf("alpha").textContent).not.toContain("second line");
  });

  it("says each machine with no skills hub under the list", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("alpha")]), m2: machineHeld(), m3: machineHeld() }, [MAC, VPS, PI]);
    expect(screen.getByText("VPS has no skills hub.")).toBeDefined();
    expect(screen.getByText("Pi has no skills hub.")).toBeDefined();
    expect(screen.queryByText("Mac has no skills hub.")).toBeNull();
  });

  it("says each machine that skips a folder, with its names", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("alpha")], { skipped: ["Upper", "snake_case"] }), m2: withHub([], { skipped: ["Bad"] }) });
    expect(screen.getByText("Mac skips Upper, snake_case: a skill name is lowercase letters, digits and hyphens.")).toBeDefined();
    expect(screen.getByText("VPS skips Bad: a skill name is lowercase letters, digits and hyphens.")).toBeDefined();
  });

  it("shows no skipped line when no machine skips a folder", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("alpha")]) });
    expect(screen.queryByText(/skips/)).toBeNull();
  });

  it("copies /<name>", async () => {
    lessonServer([]);
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await open({ m1: withHub([hubSkill("alpha")]) });
    expect(rowOf("alpha").textContent).toContain("/alpha");
    fireEvent.click(screen.getByRole("button", { name: "Copy /alpha" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("/alpha"));
    expect(await screen.findByRole("button", { name: "Copied /alpha" })).toBeDefined();
  });

  it("offers to copy again two seconds after a copy", async () => {
    lessonServer([]);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async () => {} } });
    await open({ m1: withHub([hubSkill("alpha")]) });
    vi.useFakeTimers();
    try {
      await act(async () => fireEvent.click(screen.getByRole("button", { name: "Copy /alpha" })));
      act(() => void vi.advanceTimersByTime(1999));
      expect(screen.getByRole("button", { name: "Copied /alpha" })).toBeDefined();
      act(() => void vi.advanceTimersByTime(1));
      expect(screen.getByRole("button", { name: "Copy /alpha" })).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("selects the command and says to copy it by hand when the clipboard is refused", async () => {
    lessonServer([]);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => Promise.reject(new DOMException("denied", "NotAllowedError"))) } });
    await open({ m1: withHub([hubSkill("alpha")]) });
    fireEvent.click(screen.getByRole("button", { name: "Copy /alpha" }));
    await waitFor(() => expect(rowOf("alpha").textContent).toContain("Selected: press Ctrl+C or ⌘C to copy it."));
    expect(window.getSelection()?.toString()).toBe("/alpha");
  });

  it("has none of what MS13 and MS14 take away", async () => {
    lessonServer([held(1, "alpha", "- a"), held(2, "alpha", "- b", { exported: true })]);
    await open({ m1: withHub([hubSkill("alpha"), hubSkill("beta")]) });
    await screen.findByText(/2 new lessons in 1 skill\./);
    for (const name of [/Add skills/, /^Import/, /^Remove/, /Write/, /Download/]) expect(screen.queryByRole("button", { name })).toBeNull();
    expect(screen.queryByText(/Duplicate name/)).toBeNull();
    expect(screen.queryByText(/\/foundry:/)).toBeNull();
    expect(screen.queryByText(/written, waiting for upload/)).toBeNull();
    expect(within(rowOf("beta")).getAllByRole("button").map((b) => b.textContent)).toEqual(["Copy"]);
  });

  it("says so when no machine has a skill", async () => {
    lessonServer([]);
    await open({ m1: machineHeld() });
    expect(screen.queryByRole("list", { name: "Library" })).toBeNull();
    expect(screen.queryByRole("searchbox", { name: "Find a skill" })).toBeNull();
    expect(screen.getByText("Mac has no skills hub.")).toBeDefined();
  });
});

describe("SettingsSkills find", () => {
  const findField = () => screen.getByRole("searchbox", { name: "Find a skill" }) as HTMLInputElement;
  const type = (text: string) => fireEvent.change(findField(), { target: { value: text } });
  const three = () => ({
    m1: withHub([
      hubSkill("release-notes", "Write release notes from the merged pull requests\nsince the last tag."),
      hubSkill("accessibility-pass", "Check a page against WCAG 2.2 AA."),
      hubSkill("api-changelog", "Keep the public API changelog in step with handler changes."),
    ]),
  });

  it("counts the skills while nothing is typed", async () => {
    lessonServer([]);
    await open(three());
    expect(screen.getByRole("status", { name: "Skills shown" }).textContent).toBe("3 skills");
    expect(shownNames()).toEqual(["accessibility-pass", "api-changelog", "release-notes"]);
  });

  it("keeps the skills whose name or description holds every word, and marks the words", async () => {
    lessonServer([]);
    await open(three());
    type("CHANGE");
    expect(shownNames()).toEqual(["api-changelog"]);
    expect(screen.getByRole("status", { name: "Skills shown" }).textContent).toBe("1 of 3 skills");
    type("notes tag");
    expect(shownNames()).toEqual(["release-notes"]);
    expect(rowOf("release-notes").textContent).toContain("since the last tag.");
    expect([...rowOf("release-notes").querySelectorAll("mark")].map((m) => m.textContent)).toEqual(["notes", "notes", "tag"]);
  });

  it("says so when no skill matches, and Clear brings every skill back", async () => {
    lessonServer([]);
    await open(three());
    type("deploy");
    expect(screen.getByText('No skill matches "deploy".')).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Clear the find" }));
    expect(shownNames()).toHaveLength(3);
  });

  it("keeps skills with new lessons first among the ones found", async () => {
    lessonServer([held(1, "release-notes", "- a")]);
    await open(three());
    await waitFor(() => expect(shownNames()[0]).toBe("release-notes"));
    type("e");
    expect(shownNames()).toEqual(["release-notes", "accessibility-pass", "api-changelog"]);
  });
});

describe("SettingsSkills drawn rows", () => {
  it("puts the skill with the most new lessons first, and orders equal ones by name", async () => {
    lessonServer([held(1, "lint", "- a"), held(2, "review", "- b"), held(3, "review", "- c"), held(4, "deploy", "- d")]);
    await open({ m1: withHub([hubSkill("alpha"), hubSkill("deploy"), hubSkill("lint"), hubSkill("review")]) });
    await waitFor(() => expect(shownNames()).toEqual(["review", "deploy", "lint", "alpha"]));
  });

  it("counts one new lesson in the singular and two in the plural", async () => {
    lessonServer([held(1, "lint", "- a"), held(2, "review", "- b"), held(3, "review", "- c")]);
    await open({ m1: withHub([hubSkill("lint"), hubSkill("review")]) });
    await waitFor(() => expect(within(rowOf("lint")).getByTestId("skill-new").textContent).toBe("1 new lesson"));
    expect(within(rowOf("review")).getByTestId("skill-new").textContent).toBe("2 new lessons");
  });

  it("brings every skill back on Escape, and leaves Escape alone while nothing is typed", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("alpha"), hubSkill("beta")]) });
    const find = screen.getByRole("searchbox", { name: "Find a skill" }) as HTMLInputElement;
    fireEvent.change(find, { target: { value: "alpha" } });
    expect(shownNames()).toEqual(["alpha"]);
    expect(fireEvent.keyDown(find, { key: "Escape" })).toBe(false);
    expect(find.value).toBe("");
    expect(shownNames()).toEqual(["alpha", "beta"]);
    expect(fireEvent.keyDown(find, { key: "Escape" })).toBe(true);
  });

  it("says a skill has no new lessons only once the lessons are read", async () => {
    let answer: (response: Response) => void = () => {};
    vi.stubGlobal(
      "fetch",
      vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))),
    );
    await open({ m1: withHub([hubSkill("alpha")]) });
    expect(rowOf("alpha").textContent).not.toContain("No new lessons");
    await act(async () => answer(json(200, { lessons: [] })));
    await waitFor(() => expect(rowOf("alpha").textContent).toContain("No new lessons"));
  });

  it("says Claude sessions, not every session, use the skills of their own machine", async () => {
    lessonServer([]);
    await open({ m1: withHub([hubSkill("alpha")]) });
    expect(screen.getByText("Named by slash command. Claude sessions use their own machine's skills.")).toBeDefined();
  });
});

describe("SettingsSkills lessons band", () => {
  const COMMAND = "foundryd lessons write-here on";
  const NONE = "No machine writes lessons yet. To have them written to your skills automatically, run this once on the machine that holds your skills source:";
  const THEN = "From then on, that machine adds each new lesson to the skill's references/field-lessons.md by itself. It never commits.";
  const copyButton = () => within(band()).getByRole("button");
  const noWriter = async () => {
    lessonServer([held(1, "review", "- a")]);
    await open({ m1: withHub([hubSkill("review")]), m2: machineHeld() });
    await screen.findByText(/1 new lesson in 1 skill\./);
  };
  const band = () => screen.getByRole("region", { name: "Lessons" });

  it("names the one machine that writes them", async () => {
    lessonServer([held(1, "review", "- a"), held(2, "review", "- b"), held(3, "lint", "- c")]);
    await open({ m1: withHub([hubSkill("review"), hubSkill("lint")], { writes_lessons: true }), m2: withHub([hubSkill("lint")]) });
    await screen.findByText(/3 new lessons in 2 skills\./);
    expect(band().textContent).toBe("3 new lessons in 2 skills. Mac writes them to its skills folders.");
  });

  it("says no machine writes them, and how to turn it on", async () => {
    await noWriter();
    expect(within(band()).getByText("1 new lesson in 1 skill.")).toBeDefined();
    expect(within(band()).getByText(NONE)).toBeDefined();
    expect(within(band()).getByText(COMMAND).tagName).toBe("CODE");
    expect(copyButton().textContent).toBe("Copy");
    expect(copyButton().getAttribute("aria-label")).toBe(`Copy ${COMMAND}`);
    expect(within(band()).getByText(THEN)).toBeDefined();
    expect(band().textContent).toBe(`1 new lesson in 1 skill. ${NONE}${COMMAND}Copy${THEN}`);
  });

  it("copies exactly the command, and reads Copied for two seconds", async () => {
    const written: string[] = [];
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async (text: string) => void written.push(text) } });
    await noWriter();
    vi.useFakeTimers();
    try {
      await act(async () => fireEvent.click(copyButton()));
      expect(written).toEqual(["foundryd lessons write-here on"]);
      act(() => void vi.advanceTimersByTime(1999));
      expect(copyButton().textContent).toBe("Copied");
      expect(copyButton().getAttribute("aria-label")).toBe(`Copied ${COMMAND}`);
      act(() => void vi.advanceTimersByTime(1));
      expect(copyButton().textContent).toBe("Copy");
    } finally {
      vi.useRealTimers();
    }
  });

  it("selects the command and says to copy it by hand when the clipboard is refused", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async () => Promise.reject(new DOMException("denied", "NotAllowedError")) } });
    await noWriter();
    expect(band().textContent).not.toContain("Selected:");
    fireEvent.click(copyButton());
    expect(await within(band()).findByText("Selected: press Ctrl+C or ⌘C to copy it.")).toBeDefined();
    expect(window.getSelection()?.toString()).toBe(COMMAND);
    expect(copyButton().textContent).toBe("Copy");
  });

  it("offers no command while a machine writes them", async () => {
    lessonServer([held(1, "review", "- a")]);
    await open({ m1: withHub([hubSkill("review")], { writes_lessons: true }) });
    await screen.findByText(/1 new lesson in 1 skill\./);
    expect(within(band()).queryByRole("button")).toBeNull();
    expect(screen.queryByText(COMMAND)).toBeNull();
  });

  it("names both machines when two write them", async () => {
    lessonServer([held(1, "review", "- a")]);
    await open({ m1: withHub([hubSkill("review")], { writes_lessons: true }), m2: withHub([hubSkill("review")], { writes_lessons: true }) });
    await screen.findByText(/1 new lesson in 1 skill\./);
    expect(band().textContent).toBe("1 new lesson in 1 skill. Mac and VPS both write lessons. Turn it off on one.");
  });

  it("says all, not both, when three machines write them, and that one should keep it on", async () => {
    lessonServer([held(1, "review", "- a")]);
    const on = { writes_lessons: true };
    await open({ m1: withHub([hubSkill("review")], on), m2: withHub([hubSkill("review")], on), m3: withHub([hubSkill("review")], on) }, [MAC, VPS, PI]);
    await screen.findByText(/1 new lesson in 1 skill\./);
    expect(band().textContent).toBe("1 new lesson in 1 skill. Mac, VPS and Pi all write lessons. Leave it on for one.");
  });

  it("shows no band when no lesson is held", async () => {
    const server = lessonServer([]);
    await open({ m1: withHub([hubSkill("review")]) });
    await waitFor(() => expect(server.reads()).toBe(1));
    expect(screen.queryByRole("region", { name: "Lessons" })).toBeNull();
    expect(screen.queryByText(/new lessons? in/)).toBeNull();
  });

  it("counts a lesson P6 marked exported like any other held lesson", async () => {
    lessonServer([held(1, "review", "- a", { exported: true })]);
    await open({ m1: withHub([hubSkill("review")]) });
    await screen.findByText(/1 new lesson in 1 skill\./);
    expect(rowOf("review").textContent).toContain("1 new lesson");
  });

  it("counts a new lesson whose skill no machine's hub holds, and lists it on a row of its own", async () => {
    lessonServer([held(1, "gone", "- a"), held(2, "review", "- b")]);
    await open({ m1: withHub([hubSkill("review")], { writes_lessons: true }) });
    expect(await screen.findByText(/2 new lessons in 2 skills\./)).toBeDefined();
    expect(rowOf("review").textContent).toContain("1 new lesson");
    expect(shownNames()).toEqual(["gone", "review"]);
    expect(rowOf("gone").textContent).toContain("1 new lesson");
    expect(rowOf("gone").textContent).not.toContain("only");
  });

  it("shows a lesson for a skill's alias on that skill's row", async () => {
    lessonServer([held(1, "build", "- a")]);
    await open({ m1: withHub([hubSkill("factory-build", "Builds", "build")], { writes_lessons: true }) });
    await screen.findByText(/1 new lesson in 1 skill\./);
    expect(rowOf("factory-build").textContent).toContain("1 new lesson");
    expect(shownNames()).toEqual(["factory-build"]);
  });

  it("says so when the lessons cannot be read", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => json(500, { error: "the store is locked" })),
    );
    await open({ m1: withHub([hubSkill("review")]) });
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the lessons: the store is locked");
    expect(rowOf("review").textContent).not.toContain("No new lessons");
  });

  it("reads the list again when the settings change", async () => {
    const server = lessonServer([]);
    function Harness() {
      const [seq, setSeq] = useState(1);
      const state = { ...emptyState, synced: true, settings: settings({ seq }), held: { m1: withHub([hubSkill("review")]) } };
      return (
        <>
          <button type="button" onClick={() => setSeq((n) => n + 1)}>
            Settings change
          </button>
          <SettingsSkills {...pageProps({ state, machines: [MAC] })} />
        </>
      );
    }
    await renderApp(<Harness />);
    await waitFor(() => expect(server.reads()).toBe(1));
    fireEvent.click(screen.getByRole("button", { name: "Settings change" }));
    await waitFor(() => expect(server.reads()).toBe(2));
  });
});

describe("SettingsSkills lesson list", () => {
  it("lists an open row's new lessons with project and date", async () => {
    lessonServer([held(1, "review", "- fresh"), held(2, "review", "- other", { project_name: null, project: null })]);
    await open({ m1: withHub([hubSkill("review")]) });
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const items = within(screen.getByRole("list", { name: "New lessons" })).getAllByRole("listitem");
    expect(items[0]!.textContent).toContain("- fresh");
    expect(items[0]!.textContent).toContain("demo");
    expect(items[0]!.textContent).toContain(new Date(Date.UTC(2026, 10, 30, 12)).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" }));
    expect(items[1]!.textContent).toContain("no project");
  });

  it("shows the first three lines of a lesson, Show all expands it and Show less folds it", async () => {
    lessonServer([held(1, "review", "- one\n  two\n  three\n  four")]);
    await open({ m1: withHub([hubSkill("review")]) });
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    expect(item.textContent).toContain("three");
    expect(item.textContent).not.toContain("four");
    fireEvent.click(within(item).getByRole("button", { name: "Show all" }));
    expect(item.textContent).toContain("four");
    fireEvent.click(within(item).getByRole("button", { name: "Show less" }));
    expect(item.textContent).not.toContain("four");
  });

  it("discards a lesson only after a confirm, then reads the list again", async () => {
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open({ m1: withHub([hubSkill("review")]) });
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
    expect(server.posts()).toHaveLength(0);
    const before = server.reads();
    fireEvent.click(within(item).getByRole("button", { name: "Discard lesson" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(server.posts()[0]!.url).toBe(`/api/lessons/${held(1, "review", "").id}/remove`);
    await waitFor(() => expect(server.reads()).toBeGreaterThan(before));
    await waitFor(() => expect(screen.queryByRole("list", { name: "New lessons" })).toBeNull());
  });

  it("discards a lesson whose skill no machine's hub holds", async () => {
    const server = lessonServer([held(1, "gone", "- old")]);
    await open({ m1: machineHeld() });
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for gone" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
    fireEvent.click(within(item).getByRole("button", { name: "Discard lesson" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(server.posts()[0]!.url).toBe(`/api/lessons/${held(1, "gone", "").id}/remove`);
  });

  it("discards a lesson P6 marked exported", async () => {
    const server = lessonServer([held(1, "review", "- old", { exported: true })]);
    await open({ m1: withHub([hubSkill("review")]) });
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
    fireEvent.click(within(item).getByRole("button", { name: "Discard lesson" }));
    await waitFor(() => expect(server.posts()).toHaveLength(1));
    expect(server.posts()[0]!.url).toBe(`/api/lessons/${held(1, "review", "").id}/remove`);
  });

  it("backs out of a discard with Cancel", async () => {
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open({ m1: withHub([hubSkill("review")]) });
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
    fireEvent.click(within(item).getByRole("button", { name: "Cancel" }));
    expect(within(item).getByRole("button", { name: "Discard" })).toBeDefined();
    expect(server.posts()).toHaveLength(0);
  });

  it("shows the daemon's message when a discard is refused", async () => {
    const server = lessonServer([held(1, "review", "- fresh")]);
    await open({ m1: withHub([hubSkill("review")]) });
    vi.mocked(fetch).mockImplementationOnce(async () => json(404, { error: "no such lesson" }));
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    const item = within(screen.getByRole("list", { name: "New lessons" })).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "Discard" }));
    fireEvent.click(within(item).getByRole("button", { name: "Discard lesson" }));
    expect((await within(item).findByRole("alert")).textContent).toBe("no such lesson");
    expect(server.posts()).toHaveLength(0);
  });
});

describe("SettingsSkills setting access", () => {
  const PEER = "machine-2";
  const lessonReason = `A lesson can be edited once the acting coordinator speaks protocol ${LESSONS_SINCE}`;

  it("disables Discard with the lesson reason while the acting coordinator is too old, and a click sends nothing", async () => {
    const server = lessonServer([held(1, "review", "- a")]);
    const state = { ...emptyState, synced: true, settings: settings(), held: { m1: withHub([hubSkill("review")]) }, protocol: 33, protocols: { [PEER]: LESSONS_SINCE - 1 } };
    await renderApp(<SettingsSkills {...pageProps({ state, machines: [view("m1", "Mac"), view(PEER, PEER, true)], here: "m1" })} />);
    await screen.findByText(/1 new lesson in 1 skill\./);
    expect(within(rowOf("review")).getByText(lessonReason)).toBeDefined();
    fireEvent.click(within(rowOf("review")).getByRole("button", { name: "Show lessons for review" }));
    const discard = within(screen.getByRole("list", { name: "New lessons" })).getByRole("button", { name: "Discard" }) as HTMLButtonElement;
    expect(discard.disabled).toBe(true);
    fireEvent.click(discard);
    expect(server.posts()).toEqual([]);
  });

  it("turns off a Discard lesson already open once the acting coordinator turns too old", async () => {
    let lower: () => void = () => {};
    function Shifting() {
      const [coordinator, setCoordinator] = useState(LESSONS_SINCE);
      useEffect(() => {
        lower = () => setCoordinator(LESSONS_SINCE - 1);
      }, []);
      const state = { ...emptyState, synced: true, settings: settings(), held: { m1: withHub([hubSkill("review")]) }, protocol: 33, protocols: { [PEER]: coordinator } };
      return <SettingsSkills {...pageProps({ state, machines: [view("m1", "Mac"), view(PEER, PEER, true)], here: "m1" })} />;
    }
    const server = lessonServer([held(1, "review", "- a")]);
    await renderApp(<Shifting />);
    fireEvent.click(await screen.findByRole("button", { name: "Show lessons for review" }));
    fireEvent.click(within(screen.getByRole("list", { name: "New lessons" })).getByRole("button", { name: "Discard" }));
    expect((screen.getByRole("button", { name: "Discard lesson" }) as HTMLButtonElement).disabled).toBe(false);
    act(() => lower());
    const discardLesson = screen.getByRole("button", { name: "Discard lesson" }) as HTMLButtonElement;
    expect(discardLesson.disabled).toBe(true);
    fireEvent.click(discardLesson);
    expect(server.posts()).toEqual([]);
  });
});
